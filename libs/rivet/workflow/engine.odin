package workflow

import "base:runtime"
import "core:log"
import "core:mem/virtual"
import "core:sync"
import "core:time"
import "libs:rivet"

DEFAULT_MAX_RETRIES :: 3
DEFAULT_RETRY_BACKOFF_BASE :: 100 * time.Millisecond
DEFAULT_RETRY_BACKOFF_MAX :: 30 * time.Second
DEFAULT_STEP_TIMEOUT :: 30 * time.Second
DEFAULT_LOOP_HISTORY_PRUNE_INTERVAL :: 20
WORKER_POLL_INTERVAL_MS :: 100
MAX_VALUE_SIZE :: 256 * 1024

Body :: proc(wf: ^Workflow) -> Error

Options :: struct {
	on_error: proc(ctx: ^rivet.Context, event: Error_Event),
}

Outcome :: struct {
	state:   State,
	wake_at: Maybe(i64),
	err:     Error,
}

Workflow :: struct {
	runner:      ^Runner,
	location:    []Path_Segment,
	key:         string,
	cancel:      ^Cancel,
	scope:       ^Scope,
	used:        map[string]struct {},
	in_progress: bool,
	checkpoint:  bool,
}

@(private)
Mode :: enum {
	Forward,
	Rollback,
}

@(private)
Rollback_Action :: struct {
	entry_id: string,
	name:     string,
	output:   Maybe([]byte),
	invoke:   proc(payload: rawptr, ctx: ^rivet.Context, output: Maybe([]byte)) -> rivet.Error,
	payload:  []byte,
}

@(private)
Runner :: struct {
	driver:  ^Driver,
	options: Options,
	store:   Store,
	lock:    sync.Mutex,
	visited: map[string]struct {},
	mode:    Mode,
	actions: [dynamic]Rollback_Action,
	signal:  ^Signal,
	scratch: virtual.Arena,
}

evicted :: proc(wf: ^Workflow) -> bool {
	return wf.runner.driver.aborted(wf.runner.driver.data) || is_cancelled(wf.cancel)
}

workflow_id :: proc(wf: ^Workflow) -> string {
	return wf.runner.driver.workflow_id
}

execute :: proc(driver: ^Driver, body: Body, options := Options{}, allocator := context.allocator) -> (outcome: Outcome) {
	heap := runtime.heap_allocator()
	runner := Runner {
		driver  = driver,
		options = options,
		visited = make(map[string]struct {}, heap),
		actions = make([dynamic]Rollback_Action, heap),
		signal  = signal_new(),
	}
	store_init(&runner.store, heap)
	root_scope := scope_open(nil)
	if root_scope == nil || virtual.arena_init_growing(&runner.scratch) != nil {
		scope_release(root_scope)
		destroy_runner(&runner)
		return {state = .Pending, err = Failure{kind = .Storage, message = "out of memory"}}
	}
	defer {
		destroy_runner(&runner)
		scope_release(root_scope)
	}
	context.allocator = scope_allocator(root_scope)

	outcome = execute_pass(&runner, root_scope, body)
	outcome.err = clone_error(outcome.err, allocator)
	return outcome
}

run_live :: proc(driver: ^Driver, body: Body, options := Options{}) {
	storage_attempt := 0
	for {
		outcome := execute(driver, body, options, context.temp_allocator)
		if failure, failed := outcome.err.(Failure); failed && failure.kind == .Storage {
			log.warnf("workflow: storage failed, retrying: %s", failure.message)
			delay := min(i64(1000) << uint(min(storage_attempt, 5)), 30_000)
			storage_attempt += 1
			if driver.wait_until(driver.data, driver.now(driver.data) + delay, false) != .Elapsed {
				return
			}
			continue
		}
		switch outcome.state {
		case .Sleeping:
			deadline, has_deadline := outcome.wake_at.?
			if !has_deadline {
				return
			}
			switch driver.wait_until(driver.data, deadline, true) {
			case .Elapsed:
				storage_attempt = 0
				continue
			case .Aborted, .Released:
				return
			}
		case .Failed:
			report_failure(outcome.err)
			return
		case .Pending, .Running, .Rolling_Back, .Completed, .Cancelled:
		}
		report_failure(outcome.err)
		return
	}
}

@(private)
report_failure :: proc(err: Error) {
	failure, failed := err.(Failure)
	if !failed {
		return
	}
	#partial switch failure.kind {
	case .Critical, .Timeout, .Exhausted, .Rollback, .Join, .Race:
		log.warnf("workflow failed and will sleep until woken: %s", error_text(err, context.temp_allocator))
	case:
		log.errorf("workflow run failed: %s", error_text(err, context.temp_allocator))
	}
}

@(private)
destroy_runner :: proc(runner: ^Runner) {
	heap := runtime.heap_allocator()
	for key in runner.visited {
		delete(key, heap)
	}
	delete(runner.visited)
	for &action in runner.actions {
		free_action(&action)
	}
	delete(runner.actions)
	store_destroy(&runner.store)
	signal_release(runner.signal)
	virtual.arena_destroy(&runner.scratch)
}

@(private)
free_action :: proc(action: ^Rollback_Action) {
	heap := runtime.heap_allocator()
	delete(action.entry_id, heap)
	delete(action.name, heap)
	free_maybe_bytes(&action.output, heap)
	delete(action.payload, heap)
}

@(private)
execute_pass :: proc(runner: ^Runner, root_scope: ^Scope, body: Body) -> Outcome {
	driver := runner.driver
	store := &runner.store
	rows, load_err := driver.load(driver.data, virtual.arena_allocator(&runner.scratch))
	if load_err != nil {
		return {state = store.state, err = storage_failure(load_err)}
	}
	loaded := store_load(store, rows)
	free_all(virtual.arena_allocator(&runner.scratch))
	if !loaded {
		return {state = store.state, err = Failure{kind = .Corrupt_History, message = "workflow history could not be decoded"}}
	}
	if store.state == .Cancelled {
		return {state = .Cancelled}
	}

	if store.state == .Rolling_Back {
		if err := execute_rollback(runner, root_scope, body); err != nil {
			return {state = store.state, err = rollback_outcome_error(err)}
		}
		sync.mutex_lock(&runner.lock)
		store.state = .Failed
		flush_err := flush(runner)
		sync.mutex_unlock(&runner.lock)
		if flush_err != nil {
			return {state = .Rolling_Back, err = flush_err}
		}
		info := store.error.? or_else Error_Info{name = "Error", message = "Workflow failed"}
		return {state = .Failed, err = Failure{kind = .Error, name = info.name, message = info.message, reported = true}}
	}

	root := Workflow {
		runner = runner,
		scope  = root_scope,
	}
	store.state = .Running
	err := body(&root)

	sync.mutex_lock(&runner.lock)
	if err == nil {
		store.state = .Completed
		flush_err := flush(runner)
		sync.mutex_unlock(&runner.lock)
		if flush_err != nil {
			return {state = .Running, err = flush_err}
		}
		if wake_err := driver.set_wake_at(driver.data, nil); wake_err != nil {
			return {state = .Completed, err = storage_failure(wake_err)}
		}
		return {state = .Completed}
	}

	switch value in err {
	case Suspend:
		switch value.reason {
		case .Sleep, .Retry:
			store.state = .Sleeping
			flush_err := flush(runner)
			sync.mutex_unlock(&runner.lock)
			if flush_err != nil {
				return {state = .Running, err = flush_err}
			}
			if wake_err := driver.set_wake_at(driver.data, value.deadline); wake_err != nil {
				return {state = .Sleeping, err = storage_failure(wake_err)}
			}
			return {state = .Sleeping, wake_at = value.deadline}
		case .Evicted, .Rollback_Stop:
			flush_err := flush(runner)
			sync.mutex_unlock(&runner.lock)
			return {state = store.state, err = flush_err}
		}
	case Failure:
		#partial switch value.kind {
		case .Storage, .Corrupt_History:
			sync.mutex_unlock(&runner.lock)
			return {state = store.state, err = err}
		case .Missing_Rollback_Checkpoint:
			store.state = .Failed
			set_store_error(store, error_info(err))
			flush_err := flush(runner)
			sync.mutex_unlock(&runner.lock)
			if flush_err != nil {
				return {state = .Running, err = flush_err}
			}
			if !value.reported {
				notify(runner, Workflow_Error_Event{workflow_id = driver.workflow_id, error = error_info(err)})
			}
			return {state = .Failed, err = err}
		}
	}

	set_store_error(store, error_info(err))
	store.state = .Rolling_Back
	flush_err := flush(runner)
	sync.mutex_unlock(&runner.lock)
	if flush_err != nil {
		return {state = .Running, err = flush_err}
	}
	if rollback_err := execute_rollback(runner, root_scope, body); rollback_err != nil {
		return {state = store.state, err = rollback_outcome_error(rollback_err)}
	}
	sync.mutex_lock(&runner.lock)
	store.state = .Failed
	flush_err = flush(runner)
	sync.mutex_unlock(&runner.lock)
	if flush_err != nil {
		return {state = .Rolling_Back, err = flush_err}
	}
	failure := err.(Failure) or_else Failure{kind = .Error, message = "workflow failed"}
	if !failure.reported {
		notify(runner, Workflow_Error_Event{workflow_id = driver.workflow_id, error = error_info(err)})
		failure.reported = true
	}
	return {state = .Failed, err = failure}
}

@(private)
rollback_outcome_error :: proc(err: Error) -> Error {
	if suspend, is_suspend := err.(Suspend); is_suspend && suspend.reason == .Evicted {
		return nil
	}
	return err
}

@(private)
execute_rollback :: proc(runner: ^Runner, root_scope: ^Scope, body: Body) -> Error {
	runner.mode = .Rollback
	defer runner.mode = .Forward
	heap := runtime.heap_allocator()
	for key in runner.visited {
		delete(key, heap)
	}
	clear(&runner.visited)
	root := Workflow {
		runner = runner,
		scope  = root_scope,
	}
	traversal := body(&root)
	if suspend, is_suspend := traversal.(Suspend); is_suspend && suspend.reason == .Evicted {
		return traversal
	}
	if failure, is_failure := traversal.(Failure); is_failure && (failure.kind == .Storage || failure.kind == .Corrupt_History) {
		return traversal
	}

	driver := runner.driver
	for index := len(runner.actions) - 1; index >= 0; index -= 1 {
		if driver.aborted(driver.data) {
			return Suspend{reason = .Evicted}
		}
		action := &runner.actions[index]
		sync.mutex_lock(&runner.lock)
		metadata, found := runner.store.metadata[action.entry_id]
		skip := found && metadata.rollback_completed_at != nil
		sync.mutex_unlock(&runner.lock)
		if !found || skip {
			continue
		}

		Payload :: struct {
			invoke:  proc(payload: rawptr, ctx: ^rivet.Context, output: Maybe([]byte)) -> rivet.Error,
			payload: []byte,
			output:  Maybe([]byte),
		}
		invoke :: proc(payload: rawptr, ctx: ^rivet.Context) -> (output: Maybe([]byte), err: rivet.Error) {
			owned := (^Payload)(payload)
			return nil, owned.invoke(raw_data(owned.payload), ctx, owned.output)
		}
		release :: proc(payload: rawptr) {
			owned := (^Payload)(payload)
			heap := runtime.heap_allocator()
			delete(owned.payload, heap)
			free_maybe_bytes(&owned.output, heap)
		}
		payload := Payload {
			invoke  = action.invoke,
			payload = clone_bytes(action.payload, heap),
			output  = clone_maybe_bytes(action.output, heap),
		}
		outcome, _, rollback_err := run_body(&root, invoke, &payload, size_of(Payload), 0, true, release)
		if outcome == .Aborted || outcome == .Unavailable {
			return Suspend{reason = .Evicted}
		}

		sync.mutex_lock(&runner.lock)
		event: Maybe(Rollback_Error_Event)
		if rollback_err == nil {
			metadata.rollback_completed_at = u64(max(driver.now(driver.data), 0))
			free_maybe_string(&metadata.rollback_error, runner.store.allocator)
		} else {
			info := body_error_info(rollback_err, context.allocator)
			set_maybe_string(&metadata.rollback_error, info.message, runner.store.allocator)
			event = Rollback_Error_Event{workflow_id = driver.workflow_id, step = action.name, error = info}
		}
		metadata.dirty = true
		flush_err := flush(runner)
		sync.mutex_unlock(&runner.lock)
		if value, has_event := event.?; has_event {
			notify(runner, value)
		}
		if flush_err != nil {
			return flush_err
		}
		if rollback_err != nil {
			return Failure{kind = .Error, name = action.name, message = event.?.error.message, cause = rollback_err, reported = true}
		}
	}
	return nil
}

@(private)
notify :: proc(runner: ^Runner, event: Error_Event) {
	if runner.options.on_error == nil {
		return
	}
	context.allocator = runtime.heap_allocator()
	runner.options.on_error(runner.driver.ctx, event)
}

@(private)
Pending_Removal :: struct {
	keys:   [dynamic][]byte,
	ranges: [dynamic]Key_Range,
}

@(private)
flush :: proc(runner: ^Runner, removal: ^Pending_Removal = nil) -> Error {
	store := &runner.store
	scratch := virtual.arena_allocator(&runner.scratch)
	defer free_all(scratch)
	rows := make([dynamic]Row, scratch)
	dirty_entries := make([dynamic]^Entry, scratch)
	dirty_metadata := make([dynamic]^Metadata, scratch)

	for index in store.flushed_names ..< len(store.names) {
		append(&rows, Row{key = name_key(u32(index), scratch), value = transmute([]byte)store.names[index]})
	}
	for _, entry in store.entries {
		if !entry.dirty {
			continue
		}
		encoded, ok := encode_entry(entry.record, scratch)
		if !ok {
			return Failure{kind = .Corrupt_History, message = "workflow entry could not be encoded"}
		}
		append(&rows, Row{key = history_key(entry.location, scratch), value = encoded})
		append(&dirty_entries, entry)
	}
	for id, metadata in store.metadata {
		if !metadata.dirty {
			continue
		}
		encoded, ok := encode_metadata(metadata.record, scratch)
		if !ok {
			return Failure{kind = .Corrupt_History, message = "workflow entry metadata could not be encoded"}
		}
		append(&rows, Row{key = metadata_key(id, scratch), value = encoded})
		append(&dirty_metadata, metadata)
	}
	if flushed, has_flushed := store.flushed_state.?; !has_flushed || flushed != store.state {
		append(&rows, Row{key = workflow_field_key(FIELD_STATE, scratch), value = transmute([]byte)STATE_NAMES[store.state]})
	}
	error_changed := false
	if current, has_error := store.error.?; has_error {
		flushed, has_flushed := store.flushed_error.?
		if !has_flushed || flushed.name != current.name || flushed.message != current.message {
			encoded, ok := encode_error_info(current, scratch)
			if !ok {
				return Failure{kind = .Corrupt_History, message = "workflow error could not be encoded"}
			}
			append(&rows, Row{key = workflow_field_key(FIELD_ERROR, scratch), value = encoded})
			error_changed = true
		}
	}
	if !store.has_input {
		append(&rows, Row{key = workflow_field_key(FIELD_INPUT, scratch), value = CBOR_UNDEFINED})
	}

	for entry in dirty_entries {
		entry.dirty = false
	}
	for metadata in dirty_metadata {
		metadata.dirty = false
	}
	driver := runner.driver
	if len(rows) > 0 {
		if err := driver.write(driver.data, rows[:]); err != nil {
			for entry in dirty_entries {
				entry.dirty = true
			}
			for metadata in dirty_metadata {
				metadata.dirty = true
			}
			return storage_failure(err)
		}
	}
	if removal != nil && (len(removal.keys) > 0 || len(removal.ranges) > 0) {
		if err := driver.remove(driver.data, {keys = removal.keys[:], ranges = removal.ranges[:]}); err != nil {
			return storage_failure(err)
		}
	}
	store.flushed_names = len(store.names)
	store.flushed_state = store.state
	store.has_input = true
	if error_changed {
		free_error_info(&store.flushed_error, store.allocator)
		store.flushed_error = clone_error_info(store.error.?, store.allocator)
	}
	return nil
}
