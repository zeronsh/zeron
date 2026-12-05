package workflow

import "base:runtime"
import "core:strings"
import "core:sync"
import "core:thread"
import "core:time"

Branch :: struct($D: typeid, $R: typeid) {
	name: string,
	run:  proc(wf: ^Workflow, data: D) -> (R, Error),
}

join :: proc(wf: ^Workflow, name: string, branches: []Branch($D, $R), data: D, allocator := context.allocator) -> (results: []R, err: Error) {
	Closure :: struct {
		run:  proc(wf: ^Workflow, data: D) -> (R, Error),
		data: D,
	}
	invoke :: proc(payload: rawptr, wf: ^Workflow) -> (output: Maybe([]byte), err: Error) {
		closure := (^Closure)(payload)
		value := closure.run(wf, closure.data) or_return
		encoded, encode_err := encode_output(value)
		if encode_err != nil {
			return nil, fail("branch output could not be encoded", encode_err)
		}
		return encoded, nil
	}
	closures := make([]Closure, len(branches), context.temp_allocator)
	specs := make([]Branch_Spec, len(branches), context.temp_allocator)
	for branch, index in branches {
		closures[index] = {run = branch.run, data = data}
		specs[index] = {name = branch.name, invoke = invoke, payload = &closures[index]}
	}
	outputs := run_join(wf, name, specs) or_return
	results = make([]R, len(branches), allocator)
	for output, index in outputs {
		results[index] = decode_output(output, R, allocator) or_return
	}
	return results, nil
}

race :: proc(wf: ^Workflow, name: string, branches: []Branch($D, $R), data: D, allocator := context.allocator) -> (winner: int, value: R, err: Error) {
	Closure :: struct {
		run:  proc(wf: ^Workflow, data: D) -> (R, Error),
		data: D,
	}
	invoke :: proc(payload: rawptr, wf: ^Workflow) -> (output: Maybe([]byte), err: Error) {
		closure := (^Closure)(payload)
		value := closure.run(wf, closure.data) or_return
		encoded, encode_err := encode_output(value)
		if encode_err != nil {
			return nil, fail("branch output could not be encoded", encode_err)
		}
		return encoded, nil
	}
	closures := make([]Closure, len(branches), context.temp_allocator)
	specs := make([]Branch_Spec, len(branches), context.temp_allocator)
	for branch, index in branches {
		closures[index] = {run = branch.run, data = data}
		specs[index] = {name = branch.name, invoke = invoke, payload = &closures[index]}
	}
	output: Maybe([]byte)
	winner, output = run_race(wf, name, specs) or_return
	value = decode_output(output, R, allocator) or_return
	return winner, value, nil
}

@(private)
Branch_Spec :: struct {
	name:    string,
	invoke:  proc(payload: rawptr, wf: ^Workflow) -> (output: Maybe([]byte), err: Error),
	payload: rawptr,
}

@(private)
Branch_Task :: struct {
	parent:    ^Workflow,
	spec:      ^Branch_Spec,
	index:     int,
	location:  []Path_Segment,
	key:       string,
	cancel:    ^Cancel,
	allocator: runtime.Allocator,
	output:    Maybe([]byte),
	err:       Error,
	finish:    proc(task: ^Branch_Task),
	owner:     rawptr,
	worker:    ^thread.Thread,
}

@(private)
run_branch :: proc(task: ^Branch_Task) {
	scope := scope_open(task.parent.scope)
	if scope == nil {
		task.err = Failure{kind = .Storage, message = "out of memory"}
		task.finish(task)
		return
	}
	output, err := run_branch_in(task, scope)
	task.output = clone_maybe_bytes(output, task.allocator)
	task.err = clone_error(err, task.allocator)
	scope_release(scope)
	task.finish(task)
}

@(private)
run_branch_in :: proc(task: ^Branch_Task, scope: ^Scope) -> (output: Maybe([]byte), err: Error) {
	context.allocator = scope_allocator(scope)
	child := child_scope(task.parent, task.location, task.key, scope, task.cancel)
	output = task.spec.invoke(task.spec.payload, &child) or_return
	validate_complete(&child) or_return
	return
}

@(private)
branch_thread :: proc(arg: rawptr) {
	run_branch((^Branch_Task)(arg))
}

@(private)
Join_State :: struct {
	entry:   ^Entry,
	yield:   Maybe(i64),
	control: Error,
}

@(private)
run_join :: proc(wf: ^Workflow, name: string, specs: []Branch_Spec) -> (outputs: []Maybe([]byte), err: Error) {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	runner := wf.runner
	outputs = make([]Maybe([]byte), len(specs))
	failed := make([dynamic]string)
	tasks := make([dynamic]^Branch_Task)
	state := Join_State{}
	plan_join(wf, name, specs, outputs, &failed, &tasks, &state) or_return

	for task, index in tasks {
		task.owner = &state
		task.finish = finish_join_branch
		if index < len(tasks) - 1 {
			task.worker = start_thread(branch_thread, task)
		}
	}
	if len(tasks) > 0 {
		run_branch(tasks[len(tasks) - 1])
	}
	for task in tasks {
		if task.worker != nil {
			finish_thread(task.worker)
		}
	}

	{
		sync.mutex_guard(&runner.lock)
		flush(runner) or_return
	}
	if state.control != nil {
		return nil, state.control
	}
	record := state.entry.kind.(Join_Record)
	pending := false
	for branch in record.branches {
		if branch.status == .Pending || branch.status == .Running {
			pending = true
		}
	}
	for task in tasks {
		if task.err == nil {
			outputs[task.index] = task.output
		} else if failure, is_failure := task.err.(Failure); is_failure && !is_control(failure) {
			append(&failed, task.spec.name)
		}
	}
	if pending {
		deadline, has_yield := state.yield.?
		if !has_yield {
			return nil, fail("Join has pending branches without a scheduler yield")
		}
		return nil, Suspend{reason = .Sleep, deadline = deadline}
	}
	if len(failed) > 0 {
		return nil, Failure{kind = .Join, name = name, message = strings.concatenate({"Join failed: ", strings.join(failed[:], ", ")})}
	}
	return outputs, nil
}

@(private)
plan_join :: proc(wf: ^Workflow, name: string, specs: []Branch_Spec, outputs: []Maybe([]byte), failed: ^[dynamic]string, tasks: ^[dynamic]^Branch_Task, state: ^Join_State) -> Error {
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	if existing == nil && runner.mode == .Rollback {
		return Suspend{reason = .Rollback_Stop}
	}
	entry := existing
	if existing != nil {
		if _, is_join := existing.kind.(Join_Record); !is_join {
			return type_mismatch("join", name, key, existing.kind)
		}
	} else {
		branches := make([]Branch_Record, len(specs), store.allocator)
		for spec, index in specs {
			branches[index] = {name = clone_string(spec.name, store.allocator), status = .Pending}
		}
		entry = new_entry(store, location, key, Join_Record{branches = branches})
		flush(runner) or_return
	}
	state.entry = entry
	record := &entry.kind.(Join_Record)
	if runner.mode == .Rollback {
		for branch in record.branches {
			if branch.status != .Completed {
				return Suspend{reason = .Rollback_Stop}
			}
		}
	}
	for &spec, index in specs {
		status := find_branch(record.branches, spec.name)
		if status == nil {
			return missing_branch("join", spec.name, name)
		}
		branch_location, branch_key := branch_place(wf, location, key, spec.name)
		switch status.status {
		case .Completed:
			mark_settled(runner, branch_location)
			outputs[index] = clone_maybe_bytes(status.output, context.allocator)
		case .Failed:
			mark_settled(runner, branch_location)
			append(failed, spec.name)
		case .Pending, .Running, .Cancelled:
			status.status = .Running
			free_maybe_string(&status.error, store.allocator)
			entry.dirty = true
			task := new(Branch_Task)
			task^ = {parent = wf, spec = &spec, index = index, location = branch_location, key = branch_key, cancel = wf.cancel, allocator = context.allocator}
			append(tasks, task)
		}
	}
	return nil
}

@(private)
finish_join_branch :: proc(task: ^Branch_Task) {
	state := (^Join_State)(task.owner)
	runner := task.parent.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	status := find_branch(state.entry.kind.(Join_Record).branches, task.spec.name)
	state.entry.dirty = true
	switch value in task.err {
	case nil:
		status.status = .Completed
		set_maybe_bytes(&status.output, task.output, store.allocator)
		free_maybe_string(&status.error, store.allocator)
		return
	case Suspend:
		if value.reason == .Sleep || value.reason == .Retry {
			if current, has_current := state.yield.?; !has_current || value.deadline < current {
				state.yield = value.deadline
			}
			status.status = .Running
			free_maybe_string(&status.error, store.allocator)
			return
		}
	case Failure:
	}
	if is_control(task.err) {
		state.control = pick_control(state.control, task.err)
		status.status = .Running
		free_maybe_string(&status.error, store.allocator)
		return
	}
	status.status = .Failed
	free_maybe_bytes(&status.output, store.allocator)
	set_maybe_string(&status.error, error_text(task.err, context.temp_allocator), store.allocator)
}

@(private)
branch_place :: proc(wf: ^Workflow, location: []Path_Segment, key: string, name: string) -> (branch_location: []Path_Segment, branch_key: string) {
	allocator := scope_allocator(wf.scope)
	index := register_name(&wf.runner.store, name)
	branch_location = make([]Path_Segment, len(location) + 1, allocator)
	copy(branch_location, location)
	branch_location[len(location)] = index
	return branch_location, child_key(key, name, allocator)
}

@(private)
Race_State :: struct {
	entry:      ^Entry,
	location:   []Path_Segment,
	key:        string,
	cancel:     Cancel,
	has_winner: bool,
	winner:     int,
	output:     Maybe([]byte),
	control:    Error,
	running:    int,
	yielded:    map[int]i64,
	failures:   [dynamic]string,
	version:    u64,
	workers:    [dynamic]^thread.Thread,
}

@(private)
run_race :: proc(wf: ^Workflow, name: string, specs: []Branch_Spec) -> (winner: int, output: Maybe([]byte), err: Error) {
	begin_entry(wf) or_return
	defer end_entry(wf)
	claim_name(wf, name) or_return
	runner := wf.runner
	state := Race_State {
		cancel   = {parent = wf.cancel},
		yielded  = make(map[int]i64),
		failures = make([dynamic]string),
		workers  = make([dynamic]^thread.Thread),
	}
	tasks := make([]^Branch_Task, len(specs))
	settled: bool
	settled, winner, output = plan_race(wf, name, specs, tasks, &state) or_return
	if settled {
		return winner, output, nil
	}

	for task in tasks {
		if task != nil {
			start_race_branch(&state, task)
		}
	}
	scheduled_wake: Maybe(i64)
	driver := runner.driver
	for {
		version := sync.atomic_load(&state.version)
		restart := make([dynamic]^Branch_Task, context.temp_allocator)
		wake_at: Maybe(i64)
		running: int
		{
			sync.mutex_guard(&runner.lock)
			running = state.running
			can_wake := state.control == nil && !is_cancelled(&state.cancel) && !driver.aborted(driver.data)
			if can_wake {
				now := now_ms(runner)
				for index, deadline in state.yielded {
					if deadline <= now {
						append(&restart, tasks[index])
					}
				}
				for task in restart {
					delete_key(&state.yielded, task.index)
				}
				for _, deadline in state.yielded {
					if current, has_current := wake_at.?; !has_current || deadline < current {
						wake_at = deadline
					}
				}
			}
		}
		for task in restart {
			start_race_branch(&state, task)
		}
		if len(restart) > 0 {
			continue
		}
		if running == 0 {
			break
		}
		wait := IDLE_WAIT
		if deadline, has_deadline := wake_at.?; has_deadline {
			if scheduled, has_scheduled := scheduled_wake.?; !has_scheduled || scheduled != deadline {
				scheduled_wake = deadline
				if wake_err := driver.set_wake_at(driver.data, deadline); wake_err != nil {
					sync.mutex_guard(&runner.lock)
					state.control = pick_control(state.control, storage_failure(wake_err))
				}
				continue
			}
			wait = min(wait, duration_from_ms(deadline - now_ms(runner)))
		}
		wait = min(wait, ABORT_POLL)
		signal := runner.signal
		sync.mutex_lock(&signal.mutex)
		if sync.atomic_load(&state.version) == version {
			sync.cond_wait_with_timeout(&signal.cond, &signal.mutex, wait)
		}
		sync.mutex_unlock(&signal.mutex)
	}
	for worker in state.workers {
		finish_thread(worker)
	}
	return conclude_race(wf, name, specs, tasks, &state)
}

@(private)
plan_race :: proc(wf: ^Workflow, name: string, specs: []Branch_Spec, tasks: []^Branch_Task, state: ^Race_State) -> (settled: bool, winner: int, output: Maybe([]byte), err: Error) {
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	if existing == nil && runner.mode == .Rollback {
		return false, 0, nil, Suspend{reason = .Rollback_Stop}
	}
	entry := existing
	if existing != nil {
		record, is_race := existing.kind.(Race_Record)
		if !is_race {
			return false, 0, nil, type_mismatch("race", name, key, existing.kind)
		}
		if winner_name, has_winner := record.winner.?; has_winner {
			mark_settled(runner, location)
			for spec, index in specs {
				if spec.name == winner_name {
					winning: Maybe([]byte)
					if status := find_branch(record.branches, winner_name); status != nil {
						winning = clone_maybe_bytes(status.output, context.allocator)
					}
					return true, index, winning, nil
				}
			}
			return false, 0, nil, missing_branch("race", winner_name, name)
		}
		if runner.mode == .Rollback {
			return false, 0, nil, Suspend{reason = .Rollback_Stop}
		}
	} else {
		branches := make([]Branch_Record, len(specs), store.allocator)
		for spec, index in specs {
			branches[index] = {name = clone_string(spec.name, store.allocator), status = .Pending}
		}
		entry = new_entry(store, location, key, Race_Record{branches = branches})
		flush(runner) or_return
	}
	state.entry = entry
	state.location = location
	state.key = key
	record := &entry.kind.(Race_Record)
	for spec, index in specs {
		status := find_branch(record.branches, spec.name)
		if status == nil {
			return false, 0, nil, missing_branch("race", spec.name, name)
		}
		if status.status == .Failed {
			append(&state.failures, spec.name)
		}
		if status.status == .Completed && !state.has_winner {
			state.has_winner = true
			state.winner = index
			state.output = clone_maybe_bytes(status.output, context.allocator)
		}
	}
	if state.has_winner {
		mark_settled(runner, location)
		return true, state.winner, state.output, nil
	}
	for &spec, index in specs {
		status := find_branch(record.branches, spec.name)
		branch_location, branch_key := branch_place(wf, location, key, spec.name)
		if status.status != .Pending && status.status != .Running {
			mark_settled(runner, branch_location)
			continue
		}
		status.status = .Running
		free_maybe_string(&status.error, store.allocator)
		entry.dirty = true
		task := new(Branch_Task)
		task^ = {parent = wf, spec = &spec, index = index, location = branch_location, key = branch_key, cancel = &state.cancel, allocator = context.allocator, owner = state, finish = finish_race_branch}
		tasks[index] = task
	}
	return false, 0, nil, nil
}

@(private)
start_race_branch :: proc(state: ^Race_State, task: ^Branch_Task) {
	runner := task.parent.runner
	{
		sync.mutex_guard(&runner.lock)
		state.running += 1
		task.output = nil
		task.err = nil
	}
	worker := start_thread(branch_thread, task)
	sync.mutex_guard(&runner.lock)
	append(&state.workers, worker)
}

@(private)
finish_race_branch :: proc(task: ^Branch_Task) {
	state := (^Race_State)(task.owner)
	runner := task.parent.runner
	store := &runner.store
	defer {
		sync.atomic_add(&state.version, 1)
		signal_broadcast(runner.signal)
	}
	sync.mutex_guard(&runner.lock)
	state.running -= 1
	status := find_branch(state.entry.kind.(Race_Record).branches, task.spec.name)
	state.entry.dirty = true
	if task.err == nil {
		status.status = .Completed
		set_maybe_bytes(&status.output, task.output, store.allocator)
		free_maybe_string(&status.error, store.allocator)
		if state.has_winner || state.control != nil {
			return
		}
		state.has_winner = true
		state.winner = task.index
		state.output = task.output
		record := &state.entry.kind.(Race_Record)
		set_maybe_string(&record.winner, task.spec.name, store.allocator)
		sync.atomic_store(&state.cancel.cancelled, true)
		return
	}
	suspend, is_suspend := task.err.(Suspend)
	if state.has_winner {
		if is_suspend {
			status.status = .Cancelled
		}
		return
	}
	if is_suspend && (suspend.reason == .Sleep || suspend.reason == .Retry) {
		state.yielded[task.index] = suspend.deadline
		status.status = .Running
		free_maybe_string(&status.error, store.allocator)
		return
	}
	if is_control(task.err) {
		state.control = pick_control(state.control, task.err)
		status.status = .Running
		free_maybe_string(&status.error, store.allocator)
		return
	}
	status.status = .Failed
	free_maybe_bytes(&status.output, store.allocator)
	set_maybe_string(&status.error, error_text(task.err, context.temp_allocator), store.allocator)
	append(&state.failures, task.spec.name)
}

@(private)
conclude_race :: proc(wf: ^Workflow, name: string, specs: []Branch_Spec, tasks: []^Branch_Task, state: ^Race_State) -> (winner: int, output: Maybe([]byte), err: Error) {
	runner := wf.runner
	sync.mutex_guard(&runner.lock)
	if !state.has_winner && is_cancelled(&state.cancel) {
		state.control = pick_control(state.control, Suspend{reason = .Evicted})
	}
	if state.control != nil {
		flush(runner) or_return
		return 0, nil, state.control
	}
	record := &state.entry.kind.(Race_Record)
	if !state.has_winner {
		pending := false
		for branch in record.branches {
			if branch.status == .Pending || branch.status == .Running {
				pending = true
			}
		}
		if pending {
			flush(runner) or_return
			yield: Maybe(i64)
			for _, deadline in state.yielded {
				if current, has_current := yield.?; !has_current || deadline < current {
					yield = deadline
				}
			}
			deadline, has_yield := yield.?
			if !has_yield {
				return 0, nil, fail("Race has pending branches without a scheduler yield")
			}
			return 0, nil, Suspend{reason = .Sleep, deadline = deadline}
		}
		flush(runner) or_return
		return 0, nil, Failure{kind = .Race, name = name, message = "All branches failed"}
	}
	removal := new_removal(runner)
	for spec, index in specs {
		if index == state.winner {
			continue
		}
		if index in state.yielded {
			if status := find_branch(record.branches, spec.name); status != nil {
				status.status = .Cancelled
				state.entry.dirty = true
			}
		}
		branch_location, _ := branch_place(wf, state.location, state.key, spec.name)
		take_prefix(runner, branch_location, removal)
	}
	flush(runner, removal) or_return
	return state.winner, state.output, nil
}

@(private)
duration_from_ms :: proc(ms: i64) -> time.Duration {
	return time.Duration(max(ms, 0)) * time.Millisecond
}
