package workflow

import "core:encoding/hex"
import "core:slice"
import "core:sync"
import "core:testing"
import "libs:rivet"

@(private = "file")
User :: struct {
	id:   int,
	name: string,
}

@(private = "file")
Sum :: struct {
	i:     int,
	total: int,
}

@(private = "file")
Summary :: struct {
	user:    User,
	count:   int,
	flaky:   string,
	total:   int,
	joined:  [2]string,
	winner:  int,
	raced:   int,
	version: int,
}

@(private = "file")
Probe :: struct {
	calls:       int,
	flaky_calls: int,
	summary:     Summary,
	finished:    bool,
}

@(private = "file")
replay_probe: Probe

@(private = "file")
fresh_probe: Probe

@(private = "file")
probe_for :: proc(ctx: ^rivet.Context) -> ^Probe {
	return &replay_probe if ctx.actor_id == "replay-ts" else &fresh_probe
}

@(private = "file")
counted :: proc(ctx: ^rivet.Context) {
	sync.atomic_add(&probe_for(ctx).calls, 1)
}

@(private = "file")
ts_workflow :: proc(wf: ^Workflow) -> Error {
	fetch :: proc(ctx: ^rivet.Context, _: rivet.None) -> (User, rivet.Error) {
		counted(ctx)
		return {7, "ada"}, nil
	}
	count :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		counted(ctx)
		return 42, nil
	}
	nothing :: proc(ctx: ^rivet.Context, _: rivet.None) -> (rivet.None, rivet.Error) {
		counted(ctx)
		return {}, nil
	}
	flaky :: proc(ctx: ^rivet.Context, _: rivet.None) -> (string, rivet.Error) {
		counted(ctx)
		if sync.atomic_add(&probe_for(ctx).flaky_calls, 1) == 0 {
			return "", rivet.user_error("boom", "boom")
		}
		return "ok", nil
	}
	add :: proc(ctx: ^rivet.Context, i: int) -> (int, rivet.Error) {
		counted(ctx)
		return i * 2, nil
	}
	sum :: proc(wf: ^Workflow, state: ^Sum, _: rivet.None) -> (result: int, done: bool, err: Error) {
		v := step(wf, "add", add, state.i) or_return
		if state.i >= 4 {
			return state.total + v, true, nil
		}
		state^ = {i = state.i + 1, total = state.total + v}
		return 0, false, nil
	}
	text :: proc(ctx: ^rivet.Context, value: string) -> (string, rivet.Error) {
		counted(ctx)
		return value, nil
	}
	left :: proc(wf: ^Workflow, _: rivet.None) -> (string, Error) {
		return step(wf, "l", text, "L")
	}
	right :: proc(wf: ^Workflow, _: rivet.None) -> (string, Error) {
		return step(wf, "r", text, "R")
	}
	one :: proc(ctx: ^rivet.Context, _: rivet.None) -> (int, rivet.Error) {
		counted(ctx)
		return 1, nil
	}
	fast :: proc(wf: ^Workflow, _: rivet.None) -> (int, Error) {
		return step(wf, "f", one, rivet.None{})
	}
	slow :: proc(wf: ^Workflow, _: rivet.None) -> (value: int, err: Error) {
		sleep(wf, "nap", 600_000_000_000) or_return
		return 2, nil
	}

	summary: Summary
	summary.user = step(wf, "fetch", fetch, rivet.None{}) or_return
	summary.count = step(wf, "count", count, rivet.None{}) or_return
	_ = step(wf, "void", nothing, rivet.None{}) or_return
	summary.flaky = step(wf, "flaky", flaky, rivet.None{}) or_return
	rollback_checkpoint(wf, "checkpoint") or_return
	summary.total = loop(wf, "sum", sum, Sum{}, rivet.None{}, Loop_Options{history_prune_interval = 2}) or_return
	joined := join(wf, "both", []Branch(rivet.None, string){{"left", left}, {"right", right}}, rivet.None{}) or_return
	summary.joined = {joined[0], joined[1]}
	summary.winner, summary.raced = race(wf, "first", []Branch(rivet.None, int){{"fast", fast}, {"slow", slow}}, rivet.None{}) or_return
	removed(wf, "old", .Step) or_return
	summary.version = get_version(wf, "v", 2) or_return
	sleep(wf, "rest", 0) or_return

	probe := probe_for(wf.runner.driver.ctx)
	probe.summary = summary
	probe.summary.user.name = "ada" if summary.user.name == "ada" else "?"
	probe.summary.flaky = "ok" if summary.flaky == "ok" else "?"
	probe.summary.joined = {"L" if joined[0] == "L" else "?", "R" if joined[1] == "R" else "?"}
	probe.finished = true
	return nil
}

@(private = "file")
EXPECTED :: Summary {
	user    = {7, "ada"},
	count   = 42,
	flaky   = "ok",
	total   = 20,
	joined  = {"L", "R"},
	winner  = 0,
	raced   = 1,
	version = 2,
}

@(private = "file")
unhex :: proc(text: string) -> []byte {
	bytes, err := hex.decode(transmute([]byte)text, context.temp_allocator)
	assert(err == nil)
	return bytes
}

@(private = "file")
history_shape :: proc(rows: []Row, allocator := context.temp_allocator) -> map[string]Entry_Type {
	store: Store
	store_init(&store, allocator)
	assert(store_load(&store, rows))
	shape := make(map[string]Entry_Type, allocator)
	for key, entry in store.entries {
		shape[key] = entry_type(entry.kind)
	}
	return shape
}

@(private = "file")
history_rows :: proc(memory: ^Memory_Driver) -> []Row {
	rows := memory_snapshot(memory, context.temp_allocator)
	kept := make([dynamic]Row, context.temp_allocator)
	for row in rows {
		if string(row.key) != string(workflow_field_key(FIELD_STATE, context.temp_allocator)) {
			append(&kept, row)
		}
	}
	return kept[:]
}

@(test)
replays_typescript_history_without_running_steps :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	memory.ctx.actor_id = "replay-ts"
	probe := &replay_probe
	for row in TS_HISTORY {
		memory_put(&memory, unhex(row[0]), unhex(row[1]))
	}
	before := history_rows(&memory)

	driver := memory_driver(&memory)
	outcome := execute(&driver, ts_workflow, {}, context.temp_allocator)
	testing.expectf(t, outcome.err == nil, "replay failed: %v", outcome.err)
	testing.expect_value(t, outcome.state, State.Completed)
	testing.expect(t, probe.finished)
	testing.expect_value(t, probe.calls, 0)
	testing.expect_value(t, probe.summary, EXPECTED)

	after := history_rows(&memory)
	testing.expect_value(t, len(after), len(before))
	for row, index in before {
		testing.expectf(t, slice.equal(row.key, after[index].key) && slice.equal(row.value, after[index].value), "row %x changed on replay", row.key)
	}
	state, _ := memory_get(&memory, workflow_field_key(FIELD_STATE, context.temp_allocator))
	testing.expect_value(t, string(state), "completed")
}

@(test)
fresh_run_matches_typescript_history_shape :: proc(t: ^testing.T) {
	memory: Memory_Driver
	defer memory_destroy(&memory)
	memory.ctx.actor_id = "fresh-ts"
	probe := &fresh_probe
	driver := memory_driver(&memory)
	run_live(&driver, ts_workflow)
	testing.expect(t, probe.finished)
	testing.expect_value(t, probe.summary, EXPECTED)
	testing.expect_value(t, probe.flaky_calls, 2)

	ts_rows := make([]Row, len(TS_HISTORY), context.temp_allocator)
	for row, index in TS_HISTORY {
		ts_rows[index] = {key = unhex(row[0]), value = unhex(row[1])}
	}
	want := history_shape(ts_rows)
	got := history_shape(memory_snapshot(&memory, context.temp_allocator))
	testing.expect_value(t, len(got), len(want))
	for key, kind in want {
		found, present := got[key]
		testing.expectf(t, present && found == kind, "entry %s: want %v, got %v (present %v)", key, kind, found, present)
	}

	store: Store
	store_init(&store, context.temp_allocator)
	assert(store_load(&store, memory_snapshot(&memory, context.temp_allocator)))
	testing.expect_value(t, store.state, State.Completed)
	flaky := store.entries["flaky"]
	testing.expect_value(t, store.metadata[flaky.id].attempts, 2)
	testing.expect_value(t, flaky.kind.(Step_Record).error.? or_else "", "Error: user.boom: boom")
	race_record := store.entries["first"].kind.(Race_Record)
	testing.expect_value(t, race_record.winner.? or_else "", "fast")
	testing.expect_value(t, find_branch(race_record.branches, "slow").status, Branch_Status.Cancelled)
	testing.expect(t, store.entries["first/slow/nap"] == nil)

	probe.calls = 0
	again := execute(&driver, ts_workflow, {}, context.temp_allocator)
	testing.expect_value(t, again.state, State.Completed)
	testing.expect_value(t, probe.calls, 0)
}
