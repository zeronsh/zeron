package workflow

import "core:fmt"
import "core:mem"
import "core:sync"
import "core:time"
import "libs:rivet"

Step_Options :: struct {
	max_retries:        Maybe(int),
	retry_backoff_base: Maybe(time.Duration),
	retry_backoff_max:  Maybe(time.Duration),
	timeout:            Maybe(time.Duration),
	retry_on_timeout:   bool,
	ephemeral:          bool,
}

step :: proc(wf: ^Workflow, name: string, body: proc(ctx: ^rivet.Context, data: $D) -> ($R, rivet.Error), data: D, options := Step_Options{}, allocator := context.allocator) -> (result: R, err: Error) {
	Closure :: struct {
		body: proc(ctx: ^rivet.Context, data: D) -> (R, rivet.Error),
		data: D,
	}
	invoke :: proc(payload: rawptr, ctx: ^rivet.Context) -> (output: Maybe([]byte), err: rivet.Error) {
		closure := (^Closure)(payload)
		value := closure.body(ctx, closure.data) or_return
		return encode_output(value)
	}
	closure := Closure{body = body, data = data}
	output := run_step(wf, name, {invoke = invoke, payload = &closure, size = size_of(Closure)}, nil, options) or_return
	return decode_output(output, R, allocator)
}

step_with_rollback :: proc(wf: ^Workflow, name: string, body: proc(ctx: ^rivet.Context, data: $D) -> ($R, rivet.Error), rollback: proc(ctx: ^rivet.Context, output: R, data: D) -> rivet.Error, data: D, options := Step_Options{}, allocator := context.allocator) -> (result: R, err: Error) {
	Closure :: struct {
		body:     proc(ctx: ^rivet.Context, data: D) -> (R, rivet.Error),
		rollback: proc(ctx: ^rivet.Context, output: R, data: D) -> rivet.Error,
		data:     D,
	}
	invoke :: proc(payload: rawptr, ctx: ^rivet.Context) -> (output: Maybe([]byte), err: rivet.Error) {
		closure := (^Closure)(payload)
		value := closure.body(ctx, closure.data) or_return
		return encode_output(value)
	}
	compensate :: proc(payload: rawptr, ctx: ^rivet.Context, output: Maybe([]byte)) -> rivet.Error {
		closure := (^Closure)(payload)
		value: R
		if bytes, present := output.?; present {
			rivet.decode_value(bytes, &value) or_return
		}
		return closure.rollback(ctx, value, closure.data)
	}
	closure := Closure{body = body, rollback = rollback, data = data}
	spec := Rollback_Spec{invoke = compensate, payload = &closure, size = size_of(Closure)}
	output := run_step(wf, name, {invoke = invoke, payload = &closure, size = size_of(Closure)}, &spec, options) or_return
	return decode_output(output, R, allocator)
}

try_step :: proc(wf: ^Workflow, name: string, body: proc(ctx: ^rivet.Context, data: $D) -> ($R, rivet.Error), data: D, options := Step_Options{}, catch := DEFAULT_STEP_CATCH, allocator := context.allocator) -> (result: R, failure: Maybe(Failure), err: Error) {
	result, err = step(wf, name, body, data, options, allocator)
	if caught, is_caught := catch_step_failure(err, catch).?; is_caught {
		return {}, caught, nil
	}
	return
}

@(private)
Body_Spec :: struct {
	invoke:  Body_Invoke,
	payload: rawptr,
	size:    int,
}

@(private)
Rollback_Spec :: struct {
	invoke:  proc(payload: rawptr, ctx: ^rivet.Context, output: Maybe([]byte)) -> rivet.Error,
	payload: rawptr,
	size:    int,
}

@(private)
Step_Plan :: struct {
	limits:  Step_Limits,
	entry:   ^Entry,
	attempt: int,
	output:  Maybe([]byte),
	settled: bool,
}

@(private)
Step_Limits :: struct {
	max_retries:      int,
	backoff_base_ms:  i64,
	backoff_max_ms:   i64,
	timeout:          time.Duration,
	retry_on_timeout: bool,
	ephemeral:        bool,
}

@(private)
run_step :: proc(wf: ^Workflow, name: string, body: Body_Spec, rollback: ^Rollback_Spec, options: Step_Options) -> (output: Maybe([]byte), err: Error) {
	begin_entry(wf) or_return
	defer end_entry(wf)
	limits := Step_Limits {
		max_retries      = options.max_retries.? or_else DEFAULT_MAX_RETRIES,
		backoff_base_ms  = duration_ms(options.retry_backoff_base.? or_else DEFAULT_RETRY_BACKOFF_BASE),
		backoff_max_ms   = duration_ms(options.retry_backoff_max.? or_else DEFAULT_RETRY_BACKOFF_MAX),
		timeout          = options.timeout.? or_else DEFAULT_STEP_TIMEOUT,
		retry_on_timeout = options.retry_on_timeout,
		ephemeral        = options.ephemeral,
	}
	if rollback != nil && !wf.checkpoint {
		return nil, Failure{kind = .Missing_Rollback_Checkpoint, name = name, message = "Rollback requires a checkpoint before any rollback step"}
	}
	claim_name(wf, name) or_return
	plan := plan_step(wf, name, limits, rollback) or_return
	if plan.settled {
		return plan.output, nil
	}

	outcome, produced, body_err := run_body(wf, body.invoke, body.payload, body.size, limits.timeout)
	switch outcome {
	case .Unavailable, .Cancelled, .Aborted:
		return nil, Suspend{reason = .Evicted}
	case .Done, .Timed_Out:
	}
	if outcome == .Done && body_err == nil {
		if bytes, present := produced.?; present && len(bytes) > MAX_VALUE_SIZE {
			body_err = rivet.Remote_Error{status = 500, group = ERROR_GROUP, code = "value_too_large", message = fmt.aprintf("step output is %d bytes, exceeding the %d byte limit", len(bytes), MAX_VALUE_SIZE)}
		} else {
			record_step_success(wf, &plan, produced) or_return
			return produced, nil
		}
	}
	return nil, record_step_failure(wf, name, &plan, outcome == .Timed_Out, body_err)
}

@(private)
plan_step :: proc(wf: ^Workflow, name: string, limits: Step_Limits, rollback: ^Rollback_Spec) -> (plan: Step_Plan, err: Error) {
	runner := wf.runner
	store := &runner.store
	event: Maybe(Step_Error_Event)
	defer if value, has_event := event.?; has_event {
		notify(runner, value)
	}
	sync.mutex_guard(&runner.lock)
	plan.limits = limits
	location, key := locate(wf, name)
	existing := store.entries[key]
	mark_visited(runner, key)
	now := now_ms(runner)

	if runner.mode == .Rollback {
		if existing == nil {
			return plan, Suspend{reason = .Rollback_Stop}
		}
		record, is_step := existing.kind.(Step_Record)
		if !is_step {
			return plan, Suspend{reason = .Rollback_Stop}
		}
		metadata := metadata_for(store, existing, now)
		if metadata.status != .Completed {
			return plan, Suspend{reason = .Rollback_Stop}
		}
		if rollback != nil && metadata.rollback_completed_at == nil {
			heap := store.allocator
			append(&runner.actions, Rollback_Action{
				entry_id = clone_string(existing.id, heap),
				name     = clone_string(name, heap),
				output   = clone_maybe_bytes(record.output, heap),
				invoke   = rollback.invoke,
				payload  = clone_bytes(mem.byte_slice(rollback.payload, rollback.size), heap),
			})
		}
		plan.settled = true
		plan.output = clone_maybe_bytes(record.output, context.allocator)
		return plan, nil
	}

	entry := existing
	if existing != nil {
		record, is_step := existing.kind.(Step_Record)
		if !is_step {
			return plan, type_mismatch("step", name, key, existing.kind)
		}
		metadata := metadata_for(store, existing, now)
		if metadata.status == .Completed || record.output != nil {
			plan.settled = true
			plan.output = clone_maybe_bytes(record.output, context.allocator)
			return plan, nil
		}
		if int(metadata.attempts) > limits.max_retries {
			last := metadata.error.? or_else "unknown error"
			failure := Failure {
				kind     = .Exhausted,
				name     = name,
				message  = fmt.aprintf("Step \"%s\" exhausted retries: %s", name, last),
				attempts = int(metadata.attempts),
				reported = true,
			}
			if metadata.status != .Exhausted {
				metadata.status = .Exhausted
				metadata.dirty = true
				flush(runner) or_return
				event = step_event(runner, name, int(metadata.attempts), limits, false, nil, nil, error_info(failure))
			}
			return plan, failure
		}
		retry_at := i64(metadata.last_attempt_at) + backoff_ms(int(metadata.attempts), limits)
		if now < retry_at {
			return plan, Suspend{reason = .Retry, deadline = retry_at}
		}
	}
	if is_cancelled(wf.cancel) {
		return plan, Suspend{reason = .Evicted}
	}
	if entry == nil {
		entry = new_entry(store, location, key, Step_Record{})
	}
	metadata := metadata_for(store, entry, now)
	metadata.status = .Running
	metadata.attempts += 1
	metadata.last_attempt_at = u64(max(now, 0))
	metadata.dirty = true
	plan.entry = entry
	plan.attempt = int(metadata.attempts)
	return plan, nil
}

@(private)
record_step_success :: proc(wf: ^Workflow, plan: ^Step_Plan, output: Maybe([]byte)) -> Error {
	runner := wf.runner
	store := &runner.store
	sync.mutex_guard(&runner.lock)
	entry := plan.entry
	record := &entry.kind.(Step_Record)
	set_maybe_bytes(&record.output, output, store.allocator)
	entry.dirty = true
	metadata := metadata_for(store, entry, now_ms(runner))
	metadata.status = .Completed
	free_maybe_string(&metadata.error, store.allocator)
	metadata.completed_at = u64(max(now_ms(runner), 0))
	metadata.dirty = true
	if plan.limits.ephemeral {
		return nil
	}
	return flush(runner)
}

@(private)
record_step_failure :: proc(wf: ^Workflow, name: string, plan: ^Step_Plan, timed_out: bool, cause: rivet.Error) -> Error {
	runner := wf.runner
	store := &runner.store
	limits := plan.limits
	event: Maybe(Step_Error_Event)
	defer if value, has_event := event.?; has_event {
		notify(runner, value)
	}
	sync.mutex_guard(&runner.lock)
	entry := plan.entry
	info: Error_Info
	if timed_out {
		info = {name = "StepTimeoutError", message = fmt.aprintf("Step \"%s\" timed out after %dms", name, duration_ms(limits.timeout))}
	} else {
		info = body_error_info(cause, context.allocator)
	}
	text := info_text(info, context.allocator)
	record := &entry.kind.(Step_Record)
	set_maybe_string(&record.error, text, store.allocator)
	entry.dirty = true
	metadata := metadata_for(store, entry, now_ms(runner))
	metadata.dirty = true
	set_maybe_string(&metadata.error, text, store.allocator)
	attempt := plan.attempt

	kind := body_error_kind(cause)
	if (timed_out && !limits.retry_on_timeout) || kind != .Plain {
		metadata.status = .Exhausted
		failure := Failure{name = name, message = info.message, attempts = attempt, cause = cause, reported = true}
		switch {
		case timed_out:
			failure.kind = .Timeout
		case kind == .Rollback:
			failure.kind = .Rollback
		case:
			failure.kind = .Critical
		}
		event = step_event(runner, name, attempt, limits, false, nil, nil, info)
		return failure
	}

	if attempt <= limits.max_retries {
		metadata.status = .Failed
		delay := backoff_ms(attempt, limits)
		retry_at := i64(metadata.last_attempt_at) + delay
		event = step_event(runner, name, attempt, limits, true, time.Duration(delay) * time.Millisecond, retry_at, info)
		return Suspend{reason = .Retry, deadline = retry_at}
	}
	metadata.status = .Exhausted
	event = step_event(runner, name, attempt, limits, false, nil, nil, info)
	return Failure {
		kind = .Timeout if timed_out else .Exhausted,
		name = name,
		message = fmt.aprintf("Step \"%s\" exhausted retries: %s", name, text),
		attempts = attempt,
		cause = cause,
		reported = true,
	}
}

@(private)
step_event :: proc(runner: ^Runner, name: string, attempt: int, limits: Step_Limits, will_retry: bool, delay: Maybe(time.Duration), retry_at: Maybe(i64), info: Error_Info) -> Step_Error_Event {
	return {
		workflow_id = runner.driver.workflow_id,
		step = name,
		attempt = attempt,
		max_retries = limits.max_retries,
		remaining_retries = max(0, limits.max_retries - (attempt - 1)),
		will_retry = will_retry,
		retry_delay = delay,
		retry_at = retry_at,
		error = info,
	}
}

@(private)
catch_step_failure :: proc(err: Error, catch: Step_Catch) -> Maybe(Failure) {
	failure, is_failure := err.(Failure)
	if !is_failure {
		return nil
	}
	kind: Step_Catch_Kind
	#partial switch failure.kind {
	case .Critical:
		kind = .Critical
	case .Timeout:
		kind = .Timeout
	case .Exhausted:
		kind = .Exhausted
	case .Rollback:
		kind = .Rollback
	case:
		return nil
	}
	if kind not_in catch {
		return nil
	}
	return failure
}

@(private)
backoff_ms :: proc(attempts: int, limits: Step_Limits) -> i64 {
	if attempts >= 40 {
		return limits.backoff_max_ms
	}
	return min(limits.backoff_max_ms, limits.backoff_base_ms << uint(attempts))
}

@(private)
duration_ms :: proc(duration: time.Duration) -> i64 {
	return i64(duration / time.Millisecond)
}

@(private)
encode_output :: proc(value: $T) -> (output: Maybe([]byte), err: rivet.Error) {
	when size_of(T) == 0 {
		return nil, nil
	} else {
		return rivet.encode_value(value)
	}
}

@(private)
encode_state :: proc(value: $T, allocator := context.allocator) -> (data: []byte, err: rivet.Error) {
	when size_of(T) == 0 {
		return clone_bytes(CBOR_UNDEFINED, allocator), nil
	} else {
		return rivet.encode_value(value, allocator)
	}
}

@(private)
decode_output :: proc(output: Maybe([]byte), $T: typeid, allocator := context.allocator) -> (value: T, err: Error) {
	bytes, present := output.?
	if !present {
		return
	}
	if rivet.decode_value(bytes, &value, allocator) != nil {
		return {}, diverged("Recorded output does not decode as %v", typeid_of(T))
	}
	return
}
