package workflow

import "base:runtime"
import "core:strings"
import "core:sync"
import "core:testing"
import "core:time"
import "libs:rivet"

@(private = "file")
load_store :: proc(memory: ^Memory_Driver) -> ^Store {
	store := new(Store, context.temp_allocator)
	store_init(store, context.temp_allocator)
	assert(store_load(store, memory_snapshot(memory, context.temp_allocator)))
	return store
}

@(private = "file")
fails_left: int
@(private = "file")
retry_events: [dynamic]Step_Error_Event
@(private = "file")
retry_messages: [dynamic]string
@(private = "file")
retry_mutex: sync.Mutex

@(private = "file")
retry_flow :: proc(wf: ^Workflow) -> Error {
	body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		if sync.atomic_sub(&fails_left, 1) > 0 {
			return 0, rivet.user_error("nope", "not yet")
		}
		return 5, nil
	}
	value := step(wf, "flaky", body, rivet.None{}, Step_Options{timeout = 0}) or_return
	if value != 5 {
		return fail("wrong value")
	}
	return nil
}

@(test)
step_retries_with_backoff_and_reports_events :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	fails_left = 2
	options := Options {
		on_error = proc(ctx: ^rivet.Context, event: Error_Event) {
			sync.mutex_guard(&retry_mutex)
			if step_event, is_step := event.(Step_Error_Event); is_step {
				step_event.workflow_id = ""
				step_event.step = ""
				step_event.error = {}
				append(&retry_events, step_event)
				append(&retry_messages, strings.clone(event.(Step_Error_Event).error.message))
			}
		},
	}
	defer {
		delete(retry_events)
		for message in retry_messages {
			delete(message, runtime.heap_allocator())
		}
		delete(retry_messages)
	}

	first := execute(&driver, retry_flow, options, context.temp_allocator)
	testing.expect_value(t, first.state, State.Sleeping)
	wake, has_wake := first.wake_at.?
	testing.expect(t, has_wake)
	store := load_store(&memory)
	metadata := store.metadata[store.entries["flaky"].id]
	testing.expect_value(t, metadata.attempts, 1)
	testing.expect_value(t, metadata.status, Entry_Status.Failed)
	testing.expect_value(t, wake - i64(metadata.last_attempt_at), 200)
	testing.expect_value(t, memory.wake_at.? or_else 0, wake)

	early := execute(&driver, retry_flow, options, context.temp_allocator)
	testing.expect_value(t, early.state, State.Sleeping)
	testing.expect_value(t, early.wake_at.? or_else 0, wake)

	run_live(&driver, retry_flow, options)
	store = load_store(&memory)
	testing.expect_value(t, store.state, State.Completed)
	metadata = store.metadata[store.entries["flaky"].id]
	testing.expect_value(t, metadata.attempts, 3)
	testing.expect_value(t, metadata.status, Entry_Status.Completed)
	testing.expect(t, memory.wake_at == nil)

	testing.expect_value(t, len(retry_events), 2)
	if len(retry_events) == 2 {
		testing.expect(t, retry_events[0].will_retry && retry_events[1].will_retry)
		testing.expect_value(t, retry_events[0].attempt, 1)
		testing.expect_value(t, retry_events[1].retry_delay.? or_else 0, 400 * time.Millisecond)
		testing.expect_value(t, retry_events[0].remaining_retries, 3)
		testing.expect_value(t, retry_messages[0], "user.nope: not yet")
	}
}

@(private = "file")
compensations: [dynamic]string
@(private = "file")
compensation_mutex: sync.Mutex
@(private = "file")
refund_failures: int

@(private = "file")
saga_flow :: proc(wf: ^Workflow) -> Error {
	reserve :: proc(ctx: ^rivet.Context, item: string) -> (string, rivet.Error) {
		return item, nil
	}
	release :: proc(ctx: ^rivet.Context, output: string, item: string) -> rivet.Error {
		if output == "card" && sync.atomic_sub(&refund_failures, 1) > 0 {
			return rivet.user_error("refund", "refund unavailable")
		}
		sync.mutex_guard(&compensation_mutex)
		append(&compensations, "card" if output == "card" else "seat" if output == "seat" else "?")
		return nil
	}
	explode :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 0, critical("payment declined")
	}
	rollback_checkpoint(wf, "begin") or_return
	_ = step_with_rollback(wf, "hold", reserve, release, "seat") or_return
	_ = step_with_rollback(wf, "charge", reserve, release, "card") or_return
	_ = step(wf, "confirm", explode, rivet.None{}) or_return
	return nil
}

@(test)
critical_failure_runs_compensations_in_reverse :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	compensations = make([dynamic]string, runtime.heap_allocator())
	defer delete(compensations)
	refund_failures = 1

	first := execute(&driver, saga_flow, {}, context.temp_allocator)
	testing.expect_value(t, first.state, State.Rolling_Back)
	store := load_store(&memory)
	testing.expect_value(t, store.state, State.Rolling_Back)
	testing.expect_value(t, len(compensations), 0)
	charge := store.metadata[store.entries["charge"].id]
	testing.expect_value(t, charge.rollback_error.? or_else "", "user.refund: refund unavailable")
	testing.expect(t, charge.rollback_completed_at == nil)
	info := store.error.? or_else Error_Info{}
	testing.expect_value(t, info.name, "CriticalError")
	testing.expect_value(t, info.message, "payment declined")

	second := execute(&driver, saga_flow, {}, context.temp_allocator)
	testing.expect_value(t, second.state, State.Failed)
	failure := second.err.(Failure) or_else Failure{}
	testing.expect_value(t, failure.name, "CriticalError")
	testing.expect_value(t, len(compensations), 2)
	if len(compensations) == 2 {
		testing.expect_value(t, compensations[0], "card")
		testing.expect_value(t, compensations[1], "seat")
	}
	store = load_store(&memory)
	testing.expect_value(t, store.state, State.Failed)
	confirm := store.metadata[store.entries["confirm"].id]
	testing.expect_value(t, confirm.status, Entry_Status.Exhausted)
	testing.expect_value(t, confirm.attempts, 1)
	for name in ([]string{"hold", "charge"}) {
		metadata := store.metadata[store.entries[name].id]
		testing.expect(t, metadata.rollback_completed_at != nil)
	}
}

@(private = "file")
unchecked_flow :: proc(wf: ^Workflow) -> Error {
	body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 1, nil
	}
	undo :: proc(ctx: ^rivet.Context, output: int, _: rivet.None) -> rivet.Error {
		return nil
	}
	_ = step_with_rollback(wf, "a", body, undo, rivet.None{}) or_return
	return nil
}

@(test)
rollback_step_requires_checkpoint :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	outcome := execute(&driver, unchecked_flow, {}, context.temp_allocator)
	testing.expect_value(t, outcome.state, State.Failed)
	failure := outcome.err.(Failure) or_else Failure{}
	testing.expect_value(t, failure.kind, Failure_Kind.Missing_Rollback_Checkpoint)
	store := load_store(&memory)
	testing.expect_value(t, store.state, State.Failed)
	testing.expect_value(t, (store.error.? or_else Error_Info{}).name, "RollbackCheckpointError")
}

@(private = "file")
exhaust_flow :: proc(wf: ^Workflow) -> Error {
	body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 0, rivet.user_error("down", "service down")
	}
	_ = step(wf, "call", body, rivet.None{}, Step_Options{max_retries = 1, timeout = 0}) or_return
	return nil
}

@(test)
exhausted_step_fails_workflow :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	run_live(&driver, exhaust_flow)
	store := load_store(&memory)
	testing.expect_value(t, store.state, State.Failed)
	metadata := store.metadata[store.entries["call"].id]
	testing.expect_value(t, metadata.attempts, 2)
	testing.expect_value(t, metadata.status, Entry_Status.Exhausted)
	info := store.error.? or_else Error_Info{}
	testing.expect_value(t, info.name, "StepExhaustedError")
	testing.expect_value(t, info.message, "Step \"call\" exhausted retries: Error: user.down: service down")

	again := execute(&driver, exhaust_flow, {}, context.temp_allocator)
	testing.expect_value(t, again.state, State.Failed)
	testing.expect_value(t, (again.err.(Failure) or_else Failure{}).kind, Failure_Kind.Exhausted)
}

@(private = "file")
original_flow :: proc(wf: ^Workflow) -> Error {
	body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 1, nil
	}
	_ = step(wf, "a", body, rivet.None{}) or_return
	return sleep(wf, "wait", time.Hour)
}

@(private = "file")
changed_type_flow :: proc(wf: ^Workflow) -> Error {
	return sleep(wf, "a", time.Hour)
}

@(private = "file")
duplicate_flow :: proc(wf: ^Workflow) -> Error {
	body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 1, nil
	}
	_ = step(wf, "a", body, rivet.None{}) or_return
	_ = step(wf, "a", body, rivet.None{}) or_return
	return nil
}

@(private = "file")
migrated_flow :: proc(wf: ^Workflow) -> Error {
	removed(wf, "a", .Step) or_return
	version := get_version(wf, "shape", 2) or_return
	if version != 1 {
		return fail("expected the old version")
	}
	return sleep(wf, "wait", time.Hour)
}

@(test)
history_divergence_is_detected :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	first := execute(&driver, original_flow, {}, context.temp_allocator)
	testing.expect_value(t, first.state, State.Sleeping)

	changed := execute(&driver, changed_type_flow, {}, context.temp_allocator)
	failure := changed.err.(Failure) or_else Failure{}
	testing.expect_value(t, failure.kind, Failure_Kind.History_Diverged)
	testing.expect_value(t, failure.message, "Expected sleep \"a\" at a, found step")

	fresh: Memory_Driver
	defer memory_destroy(&fresh)
	fresh_driver := memory_driver(&fresh)
	duplicate := execute(&fresh_driver, duplicate_flow, {}, context.temp_allocator)
	testing.expect_value(t, (duplicate.err.(Failure) or_else Failure{}).kind, Failure_Kind.History_Diverged)
}

@(test)
removed_and_get_version_migrate_history :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	first := execute(&driver, original_flow, {}, context.temp_allocator)
	testing.expect_value(t, first.state, State.Sleeping)
	migrated := execute(&driver, migrated_flow, {}, context.temp_allocator)
	testing.expectf(t, migrated.err == nil, "migration failed: %v", migrated.err)
	testing.expect_value(t, migrated.state, State.Sleeping)
	store := load_store(&memory)
	version := store.entries["shape"].kind.(Version_Record)
	testing.expect_value(t, version.resolved, 1)
	testing.expect_value(t, version.latest, 2)
}

@(private = "file")
Countdown :: struct {
	remaining: int,
	seen:      [dynamic]int,
}

@(private = "file")
loop_calls: int
@(private = "file")
loop_pause_at: int

@(private = "file")
pruned_loop_flow :: proc(wf: ^Workflow) -> Error {
	tick :: proc(ctx: ^rivet.Context, n: int) -> (int, rivet.Error) {
		sync.atomic_add(&loop_calls, 1)
		return n, nil
	}
	Counter :: struct {
		n:   int,
		sum: int,
	}
	iterate :: proc(wf: ^Workflow, state: ^Counter, limit: int) -> (total: int, done: bool, err: Error) {
		value := step(wf, "tick", tick, state.n, Step_Options{timeout = 0}) or_return
		if state.n == loop_pause_at {
			sleep(wf, "pause", time.Hour) or_return
		}
		if state.n + 1 >= limit {
			return state.sum + value, true, nil
		}
		state.n += 1
		state.sum += value
		return 0, false, nil
	}
	total := loop(wf, "count", iterate, Counter{}, 50, Loop_Options{history_prune_interval = 10, history_size = 5}) or_return
	if total != 1225 {
		return fail("wrong total")
	}
	return nil
}

@(test)
loop_prunes_history_and_resumes :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	memory.release = true
	loop_pause_at = 23

	paused := execute(&driver, pruned_loop_flow, {}, context.temp_allocator)
	testing.expect_value(t, paused.state, State.Sleeping)
	testing.expect_value(t, loop_calls, 24)
	store := load_store(&memory)
	loop_record := store.entries["count"].kind.(Loop_Record)
	testing.expect_value(t, loop_record.iteration, 23)
	testing.expect(t, store.entries["count/~14/tick"] == nil)
	testing.expect(t, store.entries["count/~15/tick"] != nil)
	testing.expect(t, store.entries["count/~23/pause"] != nil)

	memory_advance(&memory, i64(time.Hour / time.Millisecond))
	finished := execute(&driver, pruned_loop_flow, {}, context.temp_allocator)
	testing.expectf(t, finished.err == nil, "resume failed: %v", finished.err)
	testing.expect_value(t, finished.state, State.Completed)
	testing.expect_value(t, loop_calls, 50)
	store = load_store(&memory)
	loop_record = store.entries["count"].kind.(Loop_Record)
	testing.expect_value(t, loop_record.iteration, 49)
	testing.expect(t, loop_record.output != nil)
	kept := 0
	for key in store.entries {
		if len(key) > 6 && key[:6] == "count/" {
			kept += 1
		}
	}
	testing.expect_value(t, kept, 5)
	testing.expect_value(t, len(store.metadata), 6)
}

@(private = "file")
sleep_flow :: proc(wf: ^Workflow) -> Error {
	sleep(wf, "short", 50 * time.Millisecond) or_return
	return sleep(wf, "long", 2 * time.Hour)
}

@(test)
long_sleep_yields_and_resumes_after_release :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	memory.release = true
	start := memory_now(&memory)
	run_live(&driver, sleep_flow)
	store := load_store(&memory)
	testing.expect_value(t, store.state, State.Sleeping)
	short := store.entries["short"].kind.(Sleep_Record)
	testing.expect_value(t, short.state, Sleep_State.Completed)
	long := store.entries["long"].kind.(Sleep_Record)
	testing.expect_value(t, long.state, Sleep_State.Pending)
	wake := memory.wake_at.? or_else 0
	testing.expect(t, wake == i64(long.deadline))
	testing.expect(t, wake - start >= 2 * 3600 * 1000)

	memory.release = false
	run_live(&driver, sleep_flow)
	store = load_store(&memory)
	testing.expect_value(t, store.state, State.Completed)
	testing.expect_value(t, store.entries["long"].kind.(Sleep_Record).state, Sleep_State.Completed)
	testing.expect(t, memory.wake_at == nil)
}

@(private = "file")
join_calls: int

@(private = "file")
join_flow :: proc(wf: ^Workflow) -> Error {
	work :: proc(ctx: ^rivet.Context, n: int) -> (int, rivet.Error) {
		sync.atomic_add(&join_calls, 1)
		time.sleep(20 * time.Millisecond)
		return n * 10, nil
	}
	quick :: proc(wf: ^Workflow, n: int) -> (int, Error) {
		return step(wf, "work", work, n)
	}
	patient :: proc(wf: ^Workflow, n: int) -> (value: int, err: Error) {
		sleep(wf, "wait", time.Hour) or_return
		return step(wf, "work", work, n + 1)
	}
	results := join(wf, "fan", []Branch(int, int){{"quick", quick}, {"patient", patient}, {"other", quick}}, 1) or_return
	if results[0] != 10 || results[1] != 20 || results[2] != 10 {
		return fail("wrong join results")
	}
	return nil
}

@(test)
join_runs_branches_concurrently_and_merges_yields :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	memory.release = true
	started := time.tick_now()
	first := execute(&driver, join_flow, {}, context.temp_allocator)
	elapsed := time.tick_since(started)
	testing.expect_value(t, first.state, State.Sleeping)
	testing.expect_value(t, join_calls, 2)
	testing.expectf(t, elapsed < 40 * time.Millisecond, "branches ran sequentially: %v", elapsed)
	store := load_store(&memory)
	record := store.entries["fan"].kind.(Join_Record)
	testing.expect_value(t, find_branch(record.branches, "quick").status, Branch_Status.Completed)
	testing.expect_value(t, find_branch(record.branches, "patient").status, Branch_Status.Running)

	memory_advance(&memory, i64(time.Hour / time.Millisecond))
	second := execute(&driver, join_flow, {}, context.temp_allocator)
	testing.expectf(t, second.err == nil, "join resume failed: %v", second.err)
	testing.expect_value(t, second.state, State.Completed)
	testing.expect_value(t, join_calls, 3)
}

@(private = "file")
race_slow_finished: bool

@(private = "file")
race_flow :: proc(wf: ^Workflow) -> Error {
	slow_body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (string, rivet.Error) {
		time.sleep(400 * time.Millisecond)
		sync.atomic_store(&race_slow_finished, true)
		return "slow", nil
	}
	fast_body :: proc(ctx: ^rivet.Context, _: rivet.None) -> (string, rivet.Error) {
		time.sleep(10 * time.Millisecond)
		return "fast", nil
	}
	slow :: proc(wf: ^Workflow, _: rivet.None) -> (string, Error) {
		return step(wf, "work", slow_body, rivet.None{})
	}
	fast :: proc(wf: ^Workflow, _: rivet.None) -> (string, Error) {
		return step(wf, "work", fast_body, rivet.None{})
	}
	winner, value := race(wf, "pick", []Branch(rivet.None, string){{"slow", slow}, {"fast", fast}}, rivet.None{}) or_return
	if winner != 1 || value != "fast" {
		return fail("wrong winner")
	}
	return nil
}

@(test)
race_abandons_losing_step_bodies :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	started := time.tick_now()
	outcome := execute(&driver, race_flow, {}, context.temp_allocator)
	elapsed := time.tick_since(started)
	testing.expectf(t, outcome.err == nil, "race failed: %v", outcome.err)
	testing.expect_value(t, outcome.state, State.Completed)
	testing.expectf(t, elapsed < 300 * time.Millisecond, "race waited for the loser: %v", elapsed)
	testing.expect(t, !sync.atomic_load(&race_slow_finished))
	store := load_store(&memory)
	record := store.entries["pick"].kind.(Race_Record)
	testing.expect_value(t, record.winner.? or_else "", "fast")
	testing.expect(t, store.entries["pick/slow/work"] == nil)
	testing.expect(t, store.entries["pick/fast/work"] != nil)
	for !sync.atomic_load(&race_slow_finished) {
		time.sleep(10 * time.Millisecond)
	}
}

@(private = "file")
timeout_flow :: proc(wf: ^Workflow) -> Error {
	hang :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		time.sleep(300 * time.Millisecond)
		return 1, nil
	}
	_, failure := try_step(wf, "hang", hang, rivet.None{}, Step_Options{timeout = 30 * time.Millisecond}) or_return
	caught, was_caught := failure.?
	if !was_caught || caught.kind != .Timeout || caught.message != "Step \"hang\" timed out after 30ms" {
		return fail("timeout was not caught")
	}
	return nil
}

@(test)
step_timeout_is_critical_and_catchable :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	started := time.tick_now()
	outcome := execute(&driver, timeout_flow, {}, context.temp_allocator)
	testing.expectf(t, outcome.err == nil, "timeout flow failed: %v", outcome.err)
	testing.expect(t, time.tick_since(started) < 250 * time.Millisecond)
	store := load_store(&memory)
	metadata := store.metadata[store.entries["hang"].id]
	testing.expect_value(t, metadata.status, Entry_Status.Exhausted)
	testing.expect_value(t, metadata.attempts, 1)
	time.sleep(350 * time.Millisecond)
}

@(private = "file")
block_flow :: proc(wf: ^Workflow) -> Error {
	broken :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 0, critical("broken")
	}
	inner :: proc(wf: ^Workflow, _: rivet.None) -> (int, Error) {
		return step(wf, "broken", broken, rivet.None{}, Step_Options{timeout = 0})
	}
	_, failure := try_block(wf, "guarded", inner, rivet.None{}) or_return
	caught, was_caught := failure.?
	if !was_caught || caught.kind != .Critical {
		return fail("block failure was not caught")
	}
	_, uncaught, missing := try_block(wf, "strict", inner, rivet.None{}, Block_Catch{.Join})
	if uncaught != nil || missing == nil {
		return fail("block caught a step failure outside its catch set")
	}
	return nil
}

@(test)
try_block_catches_by_kind :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	outcome := execute(&driver, block_flow, {}, context.temp_allocator)
	testing.expectf(t, outcome.err == nil, "block flow failed: %v", outcome.err)
	store := load_store(&memory)
	testing.expect(t, store.entries["guarded/broken"] != nil)
	testing.expect(t, store.entries["strict/broken"] != nil)
}

@(private = "file")
nested_parent: ^Workflow

@(private = "file")
in_progress_flow :: proc(wf: ^Workflow) -> Error {
	one :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 1, nil
	}
	iterate :: proc(inner: ^Workflow, state: ^int, parent: ^Workflow) -> (value: int, done: bool, err: Error) {
		_ = step(parent, "wrong", one, rivet.None{}) or_return
		return 0, true, nil
	}
	_ = loop(wf, "outer", iterate, 0, wf) or_return
	return nil
}

@(test)
entry_in_progress_is_rejected :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	outcome := execute(&driver, in_progress_flow, {}, context.temp_allocator)
	testing.expect_value(t, (outcome.err.(Failure) or_else Failure{}).kind, Failure_Kind.Entry_In_Progress)
}

@(private = "file")
storage_flow :: proc(wf: ^Workflow) -> Error {
	one :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 1, nil
	}
	_ = step(wf, "one", one, rivet.None{}, Step_Options{timeout = 0}) or_return
	return nil
}

@(test)
storage_failures_do_not_fail_the_workflow :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	memory.fail_writes = true
	outcome := execute(&driver, storage_flow, {}, context.temp_allocator)
	testing.expect_value(t, (outcome.err.(Failure) or_else Failure{}).kind, Failure_Kind.Storage)
	testing.expect_value(t, len(memory.rows), 0)
	memory.fail_writes = false
	again := execute(&driver, storage_flow, {}, context.temp_allocator)
	testing.expect_value(t, again.state, State.Completed)
}

@(private = "file")
ephemeral_flow :: proc(wf: ^Workflow) -> Error {
	one :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		return 1, nil
	}
	_ = step(wf, "quiet", one, rivet.None{}, Step_Options{ephemeral = true, timeout = 0}) or_return
	return sleep(wf, "nap", time.Hour)
}

@(test)
ephemeral_step_rides_the_next_flush :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	driver := memory_driver(&memory)
	outcome := execute(&driver, ephemeral_flow, {}, context.temp_allocator)
	testing.expect_value(t, outcome.state, State.Sleeping)
	testing.expect_value(t, memory.writes, 2)
	store := load_store(&memory)
	testing.expect_value(t, store.metadata[store.entries["quiet"].id].status, Entry_Status.Completed)
}
