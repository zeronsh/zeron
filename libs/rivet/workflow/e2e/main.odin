package main

import "core:fmt"
import "core:log"
import "core:os"
import "core:thread"
import "core:time"
import "libs:rivet"
import "libs:rivet/workflow"

Flow :: struct {}

Status :: struct {
	first:   i64,
	ticks:   i64,
	left:    i64,
	right:   i64,
	last:    i64,
	last_at: i64,
	wakes:   i64,
	state:   string,
}

Vars :: struct {}

wfprobe :: rivet.Actor(Flow, rivet.None, rivet.None){name = "wfprobe"}
status :: rivet.Action(Flow, rivet.None, Status){name = "status"}

Count :: struct {
	label: string,
	n:     i64,
	at:    i64,
}

State_Row :: struct {
	value: []byte,
}

bump :: proc(ctx: ^rivet.Context, label: string) -> (i64, rivet.Error) {
	now := time.to_unix_nanoseconds(time.now()) / 1_000_000
	_, err := rivet.sql_execute(ctx, "INSERT INTO runs (label, n, at) VALUES (?, 1, ?) ON CONFLICT(label) DO UPDATE SET n = n + 1, at = excluded.at", label, now, allocator = context.temp_allocator)
	return 1, err
}

flow :: proc(wf: ^workflow.Workflow) -> workflow.Error {
	Ticks :: struct {
		i: int,
	}
	tick :: proc(wf: ^workflow.Workflow, state: ^Ticks, _: rivet.None) -> (done: bool, finished: bool, err: workflow.Error) {
		_ = workflow.step(wf, "tick", bump, "tick") or_return
		state.i += 1
		return true, state.i >= 3, nil
	}
	left :: proc(wf: ^workflow.Workflow, _: rivet.None) -> (i64, workflow.Error) {
		return workflow.step(wf, "work", bump, "left")
	}
	right :: proc(wf: ^workflow.Workflow, _: rivet.None) -> (i64, workflow.Error) {
		return workflow.step(wf, "work", bump, "right")
	}
	_ = workflow.step(wf, "first", bump, "first") or_return
	workflow.sleep(wf, "short", 500 * time.Millisecond) or_return
	_ = workflow.loop(wf, "ticks", tick, Ticks{}, rivet.None{}) or_return
	_ = workflow.join(wf, "both", []workflow.Branch(rivet.None, i64){{"left", left}, {"right", right}}, rivet.None{}) or_return
	workflow.sleep(wf, "long", 8 * time.Second) or_return
	_ = workflow.step(wf, "last", bump, "last") or_return
	return nil
}

on_status :: proc(ctx: ^rivet.Context, vars: ^Vars, _: rivet.None) -> (result: Status, err: rivet.Error) {
	rows := rivet.sql_query(ctx, Count, "SELECT label, n, at FROM runs", allocator = context.temp_allocator) or_return
	for row in rows {
		switch row.label {
		case "first":
			result.first = row.n
		case "tick":
			result.ticks = row.n
		case "left":
			result.left = row.n
		case "right":
			result.right = row.n
		case "last":
			result.last = row.n
			result.last_at = row.at
		case "wake":
			result.wakes = row.n
		}
	}
	prefix := workflow.STORAGE_PREFIX
	field := workflow.workflow_field_key(1, context.temp_allocator)
	key := make([]byte, len(prefix) + len(field), context.temp_allocator)
	copy(key, prefix[:])
	copy(key[len(prefix):], field)
	state, found := rivet.sql_query_one(ctx, State_Row, "SELECT value FROM _rivet_wf_kv WHERE key = ?", key, allocator = context.temp_allocator) or_return
	if found {
		result.state = string(state.value)
	}
	return
}

failures := 0

check :: proc(label: string, ok: bool, detail: any) {
	if ok {
		fmt.printfln("PASS %s", label)
	} else {
		failures += 1
		fmt.printfln("FAIL %s: %v", label, detail)
	}
}

main :: proc() {
	context.logger = log.create_console_logger(.Info, {.Level, .Time})
	config, configured := rivet.config_from_env()
	client, _ := rivet.client_from_env()
	if !configured {
		fmt.eprintln("RIVET_ENDPOINT is not set")
		os.exit(2)
	}
	registry: rivet.Registry
	definition := rivet.register(&registry, wfprobe, Vars, {
		on_migrate = proc(ctx: ^rivet.Context, is_new: bool) -> rivet.Error {
			_, err := rivet.sql_execute(ctx, "CREATE TABLE IF NOT EXISTS runs (label TEXT PRIMARY KEY, n INTEGER NOT NULL, at INTEGER NOT NULL)", allocator = context.temp_allocator)
			return err
		},
		on_wake = proc(ctx: ^rivet.Context, vars: ^Vars) -> rivet.Error {
			_, err := bump(ctx, "wake")
			return err
		},
		run = workflow.handler(flow),
	}, {sleep_timeout_ms = 2_000})
	rivet.implement(definition, status, on_status)
	envoy := thread.create_and_start_with_poly_data2(&registry, &config, proc(registry: ^rivet.Registry, config: ^rivet.Config) {
		context.logger = log.create_console_logger(.Info, {.Level, .Time})
		rivet.serve(registry, config^)
	})
	_ = envoy
	time.sleep(2 * time.Second)

	key := fmt.tprintf("wf-%d", time.to_unix_nanoseconds(time.now()))
	handle := rivet.get_or_create(client, wfprobe, key)
	first, first_err := rivet.call(handle, status, {})
	check("actor answers", first_err == nil, first_err)
	parked: Status
	for _ in 0 ..< 40 {
		parked, _ = rivet.call(handle, status, {})
		if parked.state == "sleeping" && parked.right == 1 {
			break
		}
		time.sleep(250 * time.Millisecond)
	}
	check("steps, short sleep, loop and join ran once before the long sleep", parked.first == 1 && parked.ticks == 3 && parked.left == 1 && parked.right == 1 && parked.last == 0, parked)
	check("workflow parked in sleeping state", parked.state == "sleeping", parked.state)

	time.sleep(14 * time.Second)
	asked := time.to_unix_nanoseconds(time.now()) / 1_000_000
	done: Status
	done_err: rivet.Error
	for _ in 0 ..< 20 {
		done, done_err = rivet.call(handle, status, {})
		if done.state == "completed" {
			break
		}
		time.sleep(250 * time.Millisecond)
	}
	check("workflow completed after the alarm", done_err == nil && done.state == "completed" && done.last == 1, done)
	check("the alarm, not the status call, resumed the run", done.last_at > 0 && done.last_at < asked - 1_000, fmt.tprintf("last_at %d asked %d", done.last_at, asked))
	check("actor slept and woke during the long sleep", done.wakes >= 2, done.wakes)
	check("replay ran no step twice", done.first == 1 && done.ticks == 3 && done.left == 1 && done.right == 1, done)

	_ = rivet.destroy(handle)
	fmt.printfln("%d failures", failures)
	os.exit(1 if failures > 0 else 0)
}
