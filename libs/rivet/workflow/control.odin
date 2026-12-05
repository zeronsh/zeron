package workflow

import "core:fmt"
import "core:sync"
import "core:time"
import "libs:rivet"

Loop_Options :: struct {
	history_prune_interval: Maybe(int),
	history_size:           Maybe(int),
}

sleep :: proc(wf: ^Workflow, name: string, duration: time.Duration) -> Error {
	return sleep_until(wf, name, now_ms(wf.runner) + duration_ms(duration))
}

sleep_until :: proc(wf: ^Workflow, name: string, deadline_ms: i64) -> Error {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	entry, deadline, done := plan_sleep(wf, name, deadline_ms) or_return
	if done {
		return nil
	}
	runner := wf.runner
	remaining := deadline - now_ms(runner)
	if remaining >= WORKER_POLL_INTERVAL_MS {
		return Suspend{reason = .Sleep, deadline = deadline}
	}
	if remaining > 0 {
		if runner.driver.wait_until(runner.driver.data, deadline, false) != .Elapsed || evicted(wf) {
			return Suspend{reason = .Evicted}
		}
	}
	sync.mutex_guard(&runner.lock)
	record := &entry.kind.(Sleep_Record)
	record.state = .Completed
	entry.dirty = true
	return flush(runner)
}

@(private)
plan_sleep :: proc(wf: ^Workflow, name: string, requested: i64) -> (entry: ^Entry, deadline: i64, done: bool, err: Error) {
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	if existing != nil {
		record, is_sleep := existing.kind.(Sleep_Record)
		if !is_sleep {
			return nil, 0, false, type_mismatch("sleep", name, key, existing.kind)
		}
		if runner.mode == .Rollback {
			if record.state == .Pending {
				return nil, 0, false, Suspend{reason = .Rollback_Stop}
			}
			return nil, 0, true, nil
		}
		if record.state != .Pending {
			return nil, 0, true, nil
		}
		return existing, i64(record.deadline), false, nil
	}
	if runner.mode == .Rollback {
		return nil, 0, false, Suspend{reason = .Rollback_Stop}
	}
	entry = new_entry(store, location, key, Sleep_Record{deadline = u64(max(requested, 0)), state = .Pending})
	flush(runner) or_return
	return entry, requested, false, nil
}

rollback_checkpoint :: proc(wf: ^Workflow, name: string) -> Error {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	if existing != nil {
		if _, is_checkpoint := existing.kind.(Checkpoint_Record); !is_checkpoint {
			return type_mismatch("rollback checkpoint", name, key, existing.kind)
		}
		wf.checkpoint = true
		return nil
	}
	if runner.mode == .Rollback {
		return diverged("Missing rollback checkpoint \"%s\" at %s", name, key)
	}
	new_entry(store, location, key, Checkpoint_Record{name = clone_string(name, store.allocator)})
	flush(runner) or_return
	wf.checkpoint = true
	return nil
}

removed :: proc(wf: ^Workflow, name: string, original: Entry_Type) -> Error {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	if existing == nil && runner.mode == .Rollback {
		return Suspend{reason = .Rollback_Stop}
	}
	if existing != nil {
		found := entry_type(existing.kind)
		if found != .Removed && found != original {
			return diverged("Expected %s or removed at %s, found %s", ENTRY_TYPE_NAMES[original], key, ENTRY_TYPE_NAMES[found])
		}
		mark_settled(runner, location)
		return nil
	}
	new_entry(store, location, key, Removed_Record{original_type = clone_string(ENTRY_TYPE_NAMES[original], store.allocator), original_name = clone_string(name, store.allocator)})
	return flush(runner)
}

get_version :: proc(wf: ^Workflow, name: string, latest: int) -> (version: int, err: Error) {
	if latest < 1 {
		return 0, Failure{kind = .Error, name = name, message = fmt.aprintf("get_version(\"%s\", %d): latest must be an integer >= 1", name, latest)}
	}
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	if existing == nil && runner.mode == .Rollback {
		return 0, Suspend{reason = .Rollback_Stop}
	}
	if existing != nil {
		record, is_version := existing.kind.(Version_Record)
		if !is_version {
			return 0, diverged("Expected version_check at %s, found %s", key, ENTRY_TYPE_NAMES[entry_type(existing.kind)])
		}
		return int(record.resolved), nil
	}
	resolved := 1 if has_unvisited(wf, key) else latest
	new_entry(store, location, key, Version_Record{resolved = u32(resolved), latest = u32(latest)})
	flush(runner) or_return
	return resolved, nil
}

try_block :: proc(wf: ^Workflow, name: string, body: proc(wf: ^Workflow, data: $D) -> ($R, Error), data: D, catch := DEFAULT_BLOCK_CATCH) -> (result: R, failure: Maybe(Failure), err: Error) {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	sync.mutex_lock(&wf.runner.lock)
	location, key := locate(wf, name)
	sync.mutex_unlock(&wf.runner.lock)
	block := child_scope(wf, location, key, wf.scope, wf.cancel)
	result, err = body(&block, data)
	if err == nil {
		err = validate_complete(&block)
	}
	if err == nil {
		return
	}
	if caught, is_caught := catch_block_failure(err, catch).?; is_caught {
		return {}, caught, nil
	}
	return {}, nil, err
}

loop :: proc(wf: ^Workflow, name: string, body: proc(wf: ^Workflow, state: ^$S, data: $D) -> ($B, bool, Error), state: S, data: D, options := Loop_Options{}, allocator := context.allocator) -> (result: B, err: Error) {
	Closure :: struct {
		body: proc(wf: ^Workflow, state: ^S, data: D) -> (B, bool, Error),
		data: D,
	}
	iterate :: proc(payload: rawptr, wf: ^Workflow, state_bytes: []byte) -> (next: []byte, output: Maybe([]byte), done: bool, err: Error) {
		closure := (^Closure)(payload)
		state: S
		if rivet.decode_value(state_bytes, &state) != nil {
			return nil, nil, false, diverged("Recorded loop state does not decode as %v", typeid_of(S))
		}
		value, finished := closure.body(wf, &state, closure.data) or_return
		if finished {
			encoded, encode_err := encode_output(value)
			if encode_err != nil {
				return nil, nil, false, fail("loop result could not be encoded", encode_err)
			}
			return nil, encoded, true, nil
		}
		encoded, encode_err := encode_state(state)
		if encode_err != nil {
			return nil, nil, false, fail("loop state could not be encoded", encode_err)
		}
		return encoded, nil, false, nil
	}
	initial, encode_err := encode_state(state, context.temp_allocator)
	if encode_err != nil {
		return {}, fail("loop state could not be encoded", encode_err)
	}
	closure := Closure{body = body, data = data}
	output := run_loop(wf, name, initial, iterate, &closure, options) or_return
	return decode_output(output, B, allocator)
}

@(private)
Loop_Iterate :: proc(payload: rawptr, wf: ^Workflow, state: []byte) -> (next: []byte, output: Maybe([]byte), done: bool, err: Error)

@(private)
Loop_Plan :: struct {
	entry:     ^Entry,
	location:  []Path_Segment,
	key:       string,
	iteration: u32,
	settled:   bool,
	output:    Maybe([]byte),
}

@(private)
run_loop :: proc(wf: ^Workflow, name: string, initial: []byte, iterate: Loop_Iterate, payload: rawptr, options: Loop_Options) -> (output: Maybe([]byte), err: Error) {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	plan := plan_loop(wf, name, initial) or_return
	if plan.settled {
		return plan.output, nil
	}
	runner := wf.runner
	prune_interval := max(options.history_prune_interval.? or_else DEFAULT_LOOP_HISTORY_PRUNE_INTERVAL, 1)
	history_size := max(options.history_size.? or_else prune_interval, 0)
	loop_index := plan.location[len(plan.location) - 1].(u32)
	pruned_up_to: u32 = 0
	iteration := plan.iteration
	outer := context.allocator
	for {
		if evicted(wf) {
			return nil, Suspend{reason = .Evicted}
		}
		scope := scope_open(wf.scope)
		if scope == nil {
			return nil, Failure{kind = .Storage, message = "out of memory"}
		}
		step_output, next_state, done, iteration_err := run_iteration(wf, &plan, scope, loop_index, iteration, iterate, payload)
		if iteration_err != nil {
			err = clone_error(iteration_err, outer)
			scope_release(scope)
			return nil, err
		}
		if done {
			finish_err := finish_loop(runner, &plan, iteration, step_output, history_size, pruned_up_to)
			output = clone_maybe_bytes(step_output, outer)
			scope_release(scope)
			if finish_err != nil {
				return nil, finish_err
			}
			return output, nil
		}
		iteration += 1
		advance_err := advance_loop(runner, &plan, iteration, next_state, prune_interval, history_size, &pruned_up_to)
		scope_release(scope)
		if advance_err != nil {
			return nil, advance_err
		}
	}
}

@(private)
run_iteration :: proc(wf: ^Workflow, plan: ^Loop_Plan, scope: ^Scope, loop_index: u32, iteration: u32, iterate: Loop_Iterate, payload: rawptr) -> (output: Maybe([]byte), next: []byte, done: bool, err: Error) {
	context.allocator = scope_allocator(scope)
	location := make([]Path_Segment, len(plan.location) + 1)
	copy(location, plan.location)
	location[len(plan.location)] = Loop_Marker{loop = loop_index, iteration = iteration}
	key := iteration_key(plan.key, iteration)
	state: []byte
	{
		sync.mutex_guard(&wf.runner.lock)
		state = clone_bytes(plan.entry.kind.(Loop_Record).state, context.allocator)
	}
	child := child_scope(wf, location, key, scope, wf.cancel)
	next, output, done = iterate(payload, &child, state) or_return
	validate_complete(&child) or_return
	return
}

@(private)
plan_loop :: proc(wf: ^Workflow, name: string, initial: []byte) -> (plan: Loop_Plan, err: Error) {
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	plan.location = location
	plan.key = key
	now := now_ms(runner)
	if existing != nil {
		record, is_loop := existing.kind.(Loop_Record)
		if !is_loop {
			return plan, type_mismatch("loop", name, key, existing.kind)
		}
		metadata := metadata_for(store, existing, now)
		if metadata.status == .Completed || record.output != nil {
			mark_settled(runner, location)
			plan.settled = true
			plan.output = clone_maybe_bytes(record.output, context.allocator)
			return plan, nil
		}
		if runner.mode == .Rollback {
			return plan, Suspend{reason = .Rollback_Stop}
		}
		plan.entry = existing
		plan.iteration = record.iteration
		mark_finished_iterations(runner, location, record.iteration)
	} else {
		if runner.mode == .Rollback {
			return plan, Suspend{reason = .Rollback_Stop}
		}
		plan.entry = new_entry(store, location, key, Loop_Record{state = clone_bytes(initial, store.allocator)})
	}
	metadata := metadata_for(store, plan.entry, now)
	metadata.status = .Running
	free_maybe_string(&metadata.error, store.allocator)
	metadata.dirty = true
	return plan, nil
}

@(private)
finish_loop :: proc(runner: ^Runner, plan: ^Loop_Plan, iteration: u32, output: Maybe([]byte), history_size: int, pruned_up_to: u32) -> Error {
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	entry := plan.entry
	record := &entry.kind.(Loop_Record)
	set_maybe_bytes(&record.output, output, store.allocator)
	record.iteration = iteration
	entry.dirty = true
	metadata := metadata_for(store, entry, now_ms(runner))
	metadata.status = .Completed
	metadata.completed_at = u64(max(now_ms(runner), 0))
	metadata.dirty = true
	removal := collect_pruning(runner, plan.location, iteration + 1, history_size, pruned_up_to)
	return flush(runner, removal)
}

@(private)
advance_loop :: proc(runner: ^Runner, plan: ^Loop_Plan, iteration: u32, state: []byte, prune_interval: int, history_size: int, pruned_up_to: ^u32) -> Error {
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	entry := plan.entry
	record := &entry.kind.(Loop_Record)
	delete(record.state, store.allocator)
	record.state = clone_bytes(state, store.allocator)
	record.iteration = iteration
	entry.dirty = true
	if int(iteration) % prune_interval != 0 {
		return nil
	}
	removal := collect_pruning(runner, plan.location, iteration, history_size, pruned_up_to^)
	pruned_up_to^ = u32(max(0, int(iteration) - history_size))
	return flush(runner, removal)
}

@(private)
collect_pruning :: proc(runner: ^Runner, loop_location: []Path_Segment, current: u32, history_size: int, from: u32) -> ^Pending_Removal {
	if int(current) <= history_size {
		return nil
	}
	keep_from := u32(int(current) - history_size)
	if from >= keep_from {
		return nil
	}
	loop_index := loop_location[len(loop_location) - 1].(u32)
	scratch := runner_scratch(runner)
	removal := new_removal(runner)
	append(&removal.ranges, Key_Range{start = loop_iteration_key(loop_location, loop_index, from, scratch), end = loop_iteration_key(loop_location, loop_index, keep_from, scratch)})
	doomed := make([dynamic]^Entry, scratch)
	for _, entry in runner.store.entries {
		if len(entry.location) <= len(loop_location) || !location_has_prefix(loop_location, entry.location) {
			continue
		}
		marker, is_marker := entry.location[len(loop_location)].(Loop_Marker)
		if is_marker && marker.loop == loop_index && marker.iteration >= from && marker.iteration < keep_from {
			append(&doomed, entry)
		}
	}
	for entry in doomed {
		append(&removal.keys, metadata_key(entry.id, scratch))
		forget_visited(runner, entry.key)
		remove_entry(&runner.store, entry)
	}
	return removal
}

@(private)
catch_block_failure :: proc(err: Error, catch: Block_Catch) -> Maybe(Failure) {
	failure, is_failure := err.(Failure)
	if !is_failure {
		return nil
	}
	kind: Block_Catch_Kind
	#partial switch failure.kind {
	case .Critical, .Timeout, .Exhausted:
		kind = .Step
	case .Rollback:
		kind = .Rollback
	case .Join:
		kind = .Join
	case .Race:
		kind = .Race
	case:
		return nil
	}
	if kind not_in catch {
		return nil
	}
	return failure
}
