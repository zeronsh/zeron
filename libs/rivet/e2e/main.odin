package main

import "core:fmt"
import "core:log"
import "core:os"
import "core:strings"
import "core:sync"
import "core:thread"
import "core:time"
import "libs:http"
import "libs:rivet"
import "libs:websocket"

Probe :: struct {}

Probe_Input :: struct {
	label: string,
}

Probe_Params :: struct {
	token: string,
}

Vars :: struct {
	wake:       i64,
	started_ms: i64,
}

Row :: struct {
	id:    i64,
	label: string,
	score: f64,
}

Sql_Summary :: struct {
	rows:  i64,
	total: f64,
	last:  string,
}

Stats :: struct {
	wakes:       i64,
	creates:     i64,
	sleeps:      i64,
	fired:       i64,
	cron_fires:  i64,
	connects:    i64,
	disconnects: i64,
	timer_hits:  i64,
	task_hits:   i64,
	vars_wake:   i64,
	label:       string,
	last_kind:   string,
}

Schedule_Probe :: struct {
	listed:    int,
	found:     bool,
	cancelled: bool,
	remaining: int,
}

Cron_Probe :: struct {
	crons:         int,
	minutely_next: i64,
	bad_zone_code: string,
	bad_interval:  string,
}

Cron_Status :: struct {
	history: int,
	result:  string,
	next:    i64,
}

Failure_Detail :: struct {
	reason: string,
}

Ping :: struct {
	n:   i64,
	who: string,
}

Seen :: struct {
	pings:     i64,
	last_ping: i64,
	from_vip:  i64,
	others:    i64,
	secrets:   i64,
	forbidden: i64,
}

probe :: rivet.Actor(Probe, Probe_Input, Probe_Params){name = "probe"}

stats :: rivet.Action(Probe, rivet.None, Stats){name = "stats"}
sql_probe :: rivet.Action(Probe, Row, Sql_Summary){name = "sqlProbe"}
tx_probe :: rivet.Action(Probe, rivet.None, i64){name = "txProbe"}
schedule_fire :: rivet.Action(Probe, i64, string){name = "scheduleFire"}
schedule_probe :: rivet.Action(Probe, rivet.None, Schedule_Probe){name = "scheduleProbe"}
fire :: rivet.Action(Probe, rivet.None, i64){name = "fire"}
cron_probe :: rivet.Action(Probe, rivet.None, Cron_Probe){name = "cronProbe"}
cron_status :: rivet.Action(Probe, rivet.None, Cron_Status){name = "cronStatus"}
cron_tick :: rivet.Action(Probe, rivet.None, i64){name = "cronTick"}
fail :: rivet.Action(Probe, rivet.None, bool){name = "fail"}
crash :: rivet.Action(Probe, rivet.None, bool){name = "crash"}
slow :: rivet.Action(Probe, i64, bool){name = "slow"}
decorated :: rivet.Action(Probe, rivet.None, string){name = "decorated"}
go_to_sleep :: rivet.Action(Probe, rivet.None, bool){name = "goToSleep"}
start_task :: rivet.Action(Probe, i64, bool){name = "startTask"}
start_timer :: rivet.Action(Probe, i64, bool){name = "startTimer"}
whoami :: rivet.Action(Probe, rivet.None, string){name = "whoami"}
self_destroy :: rivet.Action(Probe, rivet.None, bool){name = "selfDestroy"}
ping :: rivet.Action(Probe, i64, i64){name = "ping"}

pinged :: rivet.Event(Probe, Ping){name = "pinged"}
secret :: rivet.Event(Probe, Ping){name = "secret"}

Count_Row :: struct {
	value: i64,
}

Label_Row :: struct {
	label: string,
}

register :: proc(registry: ^rivet.Registry) {
	definition := rivet.register(
		registry,
		probe,
		Vars,
		{
			on_migrate = on_migrate,
			on_create = on_create,
			create_vars = create_vars,
			on_wake = on_wake,
			on_sleep = on_sleep,
			on_before_connect = on_before_connect,
			on_connect = on_connect,
			on_disconnect = on_disconnect,
			on_before_action_response = on_before_action_response,
			on_request = on_request,
			on_websocket = on_websocket,
			on_socket_message = on_socket_message,
		},
		{sleep_timeout_ms = 3_000, action_timeout_ms = 2_000, display_name = "Probe", icon = "flask"},
	)
	rivet.implement(definition, stats, on_stats)
	rivet.implement(definition, sql_probe, on_sql_probe)
	rivet.implement(definition, tx_probe, on_tx_probe)
	rivet.implement(definition, schedule_fire, on_schedule_fire)
	rivet.implement(definition, schedule_probe, on_schedule_probe)
	rivet.implement(definition, fire, on_fire)
	rivet.implement(definition, cron_probe, on_cron_probe)
	rivet.implement(definition, cron_status, on_cron_status)
	rivet.implement(definition, cron_tick, on_cron_tick)
	rivet.implement(definition, fail, proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (bool, rivet.Error) {
		return false, rivet.user_error_with("probe_failed", "this action always fails", Failure_Detail{reason = "nope"})
	})
	rivet.implement(definition, crash, proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (bool, rivet.Error) {
		return false, rivet.Remote_Error{group = "probe", code = "secret", message = "hidden detail"}
	})
	rivet.implement(definition, slow, proc(ctx: ^rivet.Context, vars: ^Vars, ms: i64) -> (bool, rivet.Error) {
		time.sleep(time.Duration(ms) * time.Millisecond)
		return !rivet.aborted(ctx), nil
	})
	rivet.implement(definition, decorated, proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (string, rivet.Error) {
		return "plain", nil
	})
	rivet.implement(definition, go_to_sleep, proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (bool, rivet.Error) {
		rivet.sleep(ctx)
		return true, nil
	})
	rivet.implement(definition, start_task, on_start_task)
	rivet.implement(definition, start_timer, on_start_timer)
	rivet.implement(definition, whoami, proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (token: string, err: rivet.Error) {
		if ctx.conn == nil {
			return "none", nil
		}
		params := rivet.conn_params(ctx.conn, Probe_Params) or_return
		return params.token, nil
	})
	rivet.implement(definition, ping, proc(ctx: ^rivet.Context, vars: ^Vars, n: i64) -> (result: i64, err: rivet.Error) {
		who := "none"
		if ctx.conn != nil {
			params := rivet.conn_params(ctx.conn, Probe_Params) or_return
			who = params.token
		}
		rivet.broadcast(ctx, pinged, {n = n, who = who}) or_return
		rivet.broadcast(ctx, secret, {n = n, who = who}) or_return
		return n, nil
	})
	rivet.guard(definition, secret, proc(ctx: ^rivet.Context, vars: ^Vars, conn: ^rivet.Conn) -> bool {
		params, err := rivet.conn_params(conn, Probe_Params)
		return err == nil && params.token == "vip"
	})
	rivet.implement(definition, self_destroy, proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (bool, rivet.Error) {
		rivet.destroy_actor(ctx)
		return true, nil
	})
}

bump :: proc(ctx: ^rivet.Context, name: string, by: i64 = 1) -> (value: i64, err: rivet.Error) {
	row, _ := rivet.sql_query_one(ctx, Count_Row, "INSERT INTO counters (name, value) VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET value = value + excluded.value RETURNING value", name, by) or_return
	return row.value, nil
}

counter :: proc(ctx: ^rivet.Context, name: string) -> i64 {
	row, _, _ := rivet.sql_query_one(ctx, Count_Row, "SELECT value FROM counters WHERE name = ?", name)
	return row.value
}

on_migrate :: proc(ctx: ^rivet.Context, is_new: bool) -> rivet.Error {
	rivet.sql_exec(ctx, "CREATE TABLE IF NOT EXISTS counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS input (id INTEGER PRIMARY KEY CHECK (id = 1), label TEXT NOT NULL); CREATE TABLE IF NOT EXISTS rows (id INTEGER PRIMARY KEY, label TEXT NOT NULL, score REAL NOT NULL); CREATE TABLE IF NOT EXISTS tx_rows (id INTEGER PRIMARY KEY); CREATE TABLE IF NOT EXISTS facts (name TEXT PRIMARY KEY, value TEXT NOT NULL)") or_return
	return nil
}

on_create :: proc(ctx: ^rivet.Context, input: Probe_Input) -> rivet.Error {
	_ = rivet.sql_execute(ctx, "INSERT INTO input (id, label) VALUES (1, ?)", input.label) or_return
	_ = bump(ctx, "creates") or_return
	return nil
}

create_vars :: proc(ctx: ^rivet.Context, vars: ^Vars) -> rivet.Error {
	vars.started_ms = time.to_unix_nanoseconds(time.now()) / 1_000_000
	return nil
}

on_wake :: proc(ctx: ^rivet.Context, vars: ^Vars) -> rivet.Error {
	vars.wake = bump(ctx, "wakes") or_return
	return nil
}

on_sleep :: proc(ctx: ^rivet.Context, vars: ^Vars) {
	_, _ = bump(ctx, "sleeps")
}

on_before_connect :: proc(ctx: ^rivet.Context, vars: ^Vars, params: Probe_Params) -> rivet.Error {
	if params.token == "deny" {
		return rivet.forbidden("token denied")
	}
	return nil
}

on_connect :: proc(ctx: ^rivet.Context, vars: ^Vars, conn: ^rivet.Conn) -> rivet.Error {
	_ = bump(ctx, "connects") or_return
	return nil
}

on_disconnect :: proc(ctx: ^rivet.Context, vars: ^Vars, conn: ^rivet.Conn) {
	_, _ = bump(ctx, "disconnects")
}

on_before_action_response :: proc(ctx: ^rivet.Context, vars: ^Vars, action: string, output: []byte) -> ([]byte, rivet.Error) {
	if action != decorated.name {
		return output, nil
	}
	return rivet.encode_value("decorated!")
}

on_stats :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (result: Stats, err: rivet.Error) {
	label, _ := rivet.sql_query_one(ctx, Label_Row, "SELECT label FROM input WHERE id = 1") or_return
	kind, _ := rivet.sql_query_one(ctx, Label_Row, "SELECT value AS label FROM facts WHERE name = 'last_kind'") or_return
	return {
			wakes = counter(ctx, "wakes"),
			creates = counter(ctx, "creates"),
			sleeps = counter(ctx, "sleeps"),
			fired = counter(ctx, "fired"),
			cron_fires = counter(ctx, "cron_fires"),
			connects = counter(ctx, "connects"),
			disconnects = counter(ctx, "disconnects"),
			timer_hits = counter(ctx, "timer_hits"),
			task_hits = counter(ctx, "task_hits"),
			vars_wake = vars.wake,
			label = label.label,
			last_kind = kind.label,
		},
		nil
}

on_sql_probe :: proc(ctx: ^rivet.Context, vars: ^Vars, args: Row) -> (summary: Sql_Summary, err: rivet.Error) {
	_ = rivet.sql_execute(ctx, "INSERT INTO rows (id, label, score) VALUES (?, ?, ?)", args.id, args.label, args.score) or_return
	rows := rivet.sql_query(ctx, Row, "SELECT id, label, score FROM rows ORDER BY id") or_return
	summary.rows = i64(len(rows))
	for row in rows {
		summary.total += row.score
		summary.last = row.label
	}
	return summary, nil
}

on_tx_probe :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (count: i64, err: rivet.Error) {
	failing :: proc(ctx: ^rivet.Context, id: i64) -> rivet.Error {
		_ = rivet.sql_execute(ctx, "INSERT INTO tx_rows (id) VALUES (?)", id) or_return
		return rivet.user_error("rollback", "roll this back")
	}
	succeeding :: proc(ctx: ^rivet.Context, id: i64) -> rivet.Error {
		_ = rivet.sql_execute(ctx, "INSERT INTO tx_rows (id) VALUES (?)", id) or_return
		return nil
	}
	if rivet.sql_transaction(ctx, failing, 1) == nil {
		return 0, rivet.user_error("tx", "failing transaction committed")
	}
	rivet.sql_transaction(ctx, succeeding, 2) or_return
	statements := []rivet.Statement{{sql = "INSERT INTO tx_rows (id) VALUES (3)"}, {sql = "INSERT INTO tx_rows (id) VALUES (4)"}}
	_ = rivet.sql_batch(ctx, statements) or_return
	row, _ := rivet.sql_query_one(ctx, Count_Row, "SELECT COUNT(*) AS value FROM tx_rows") or_return
	return row.value, nil
}

on_schedule_fire :: proc(ctx: ^rivet.Context, vars: ^Vars, delay_ms: i64) -> (string, rivet.Error) {
	return rivet.schedule_after(ctx, fire, time.Duration(delay_ms) * time.Millisecond, rivet.None{})
}

on_schedule_probe :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (result: Schedule_Probe, err: rivet.Error) {
	id := rivet.schedule_after(ctx, fire, time.Hour, rivet.None{}) or_return
	listed := rivet.schedule_list(ctx) or_return
	result.listed = len(listed)
	info, found := rivet.schedule_get(ctx, id) or_return
	result.found = found && info.action == fire.name
	result.cancelled = rivet.schedule_cancel(ctx, id) or_return
	remaining := rivet.schedule_list(ctx) or_return
	result.remaining = len(remaining)
	return result, nil
}

on_fire :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (fired: i64, err: rivet.Error) {
	if fire_info, scheduled := ctx.scheduled.?; scheduled {
		_ = rivet.sql_execute(ctx, "INSERT INTO facts (name, value) VALUES ('last_kind', ?) ON CONFLICT (name) DO UPDATE SET value = excluded.value", fmt.tprint(fire_info.kind)) or_return
	}
	return bump(ctx, "fired")
}

on_cron_tick :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (i64, rivet.Error) {
	return bump(ctx, "cron_fires")
}

on_cron_probe :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (result: Cron_Probe, err: rivet.Error) {
	rivet.cron_every(ctx, "tick", 5 * time.Second, cron_tick, rivet.None{}) or_return
	rivet.cron_set(ctx, "minutely", "* * * * *", cron_tick, rivet.None{}, timezone = "America/New_York") or_return
	if zone_err := rivet.cron_set(ctx, "bad", "* * * * *", cron_tick, rivet.None{}, timezone = "Mars/Olympus"); zone_err != nil {
		result.bad_zone_code = zone_err.(rivet.Remote_Error).code
	}
	if interval_err := rivet.cron_every(ctx, "fast", time.Second, cron_tick, rivet.None{}); interval_err != nil {
		result.bad_interval = interval_err.(rivet.Remote_Error).code
	}
	crons := rivet.cron_list(ctx) or_return
	result.crons = len(crons)
	minutely, _ := rivet.cron_get(ctx, "minutely") or_return
	result.minutely_next = minutely.next_run_at
	return result, nil
}

on_cron_status :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (result: Cron_Status, err: rivet.Error) {
	history := rivet.cron_history(ctx, "tick") or_return
	result.history = len(history)
	if len(history) > 0 {
		result.result = fmt.tprint(history[0].result)
	}
	info, _ := rivet.cron_get(ctx, "tick") or_return
	result.next = info.next_run_at
	return result, nil
}

on_start_task :: proc(ctx: ^rivet.Context, vars: ^Vars, delay_ms: i64) -> (bool, rivet.Error) {
	work :: proc(task: ^rivet.Task, delay_ms: i64) {
		if !rivet.task_wait(task, time.Duration(delay_ms) * time.Millisecond) {
			return
		}
		rivet.post(task.ref, proc(ctx: ^rivet.Context, vars: ^Vars, amount: i64) {
			_, _ = bump(ctx, "task_hits", amount)
		}, i64(1))
	}
	return rivet.spawn(ctx, work, delay_ms), nil
}

on_start_timer :: proc(ctx: ^rivet.Context, vars: ^Vars, delay_ms: i64) -> (bool, rivet.Error) {
	rivet.after(ctx, time.Duration(delay_ms) * time.Millisecond, proc(ctx: ^rivet.Context, vars: ^Vars, amount: i64) {
		_, _ = bump(ctx, "timer_hits", amount)
	}, i64(1))
	return true, nil
}

on_request :: proc(ctx: ^rivet.Context, vars: ^Vars, request: ^http.Request, response: ^http.Response) {
	if request.path == "/stream" {
		headers := make(map[string]string, context.temp_allocator)
		headers["content-type"] = "text/plain"
		stream, ok := rivet.respond_stream(ctx, 200, headers)
		if !ok {
			return
		}
		for index in 0 ..< 3 {
			rivet.stream_write_string(stream, fmt.tprintf("chunk-%d;", index))
		}
		big := make([]byte, 1536 * 1024, context.temp_allocator)
		for &value in big {
			value = 'x'
		}
		rivet.stream_write(stream, big)
		rivet.stream_end(stream)
		return
	}
	http.respond_text(response, 200, fmt.tprintf("%s %s %s", request.method, request.path, string(request.body)))
}

on_websocket :: proc(ctx: ^rivet.Context, vars: ^Vars, conn: ^rivet.Conn) -> rivet.Error {
	rivet.socket_send_text(conn, fmt.tprintf("welcome %s", conn.request.path))
	return nil
}

on_socket_message :: proc(ctx: ^rivet.Context, vars: ^Vars, conn: ^rivet.Conn, data: []byte, binary: bool) {
	for peer in rivet.conns(ctx, context.temp_allocator) {
		if peer.kind == .Raw {
			rivet.socket_send_text(peer, strings.to_upper(string(data), context.temp_allocator))
		}
	}
}

failures := 0

check :: proc(name: string, ok: bool, detail: any = nil) {
	if ok {
		fmt.printfln("PASS %s", name)
	} else {
		fmt.printfln("FAIL %s %v", name, detail)
		failures += 1
	}
}

remote_code :: proc(err: rivet.Error) -> string {
	remote, is_remote := err.(rivet.Remote_Error)
	if !is_remote {
		return rivet.error_string(err)
	}
	return fmt.tprintf("%d %s.%s %s", remote.status, remote.group, remote.code, remote.message)
}

wait_for :: proc(condition: proc(seen: ^Seen) -> bool, seen: ^Seen, timeout_ms: int = 5_000) -> bool {
	deadline := time.tick_now()
	for time.duration_milliseconds(time.tick_since(deadline)) < f64(timeout_ms) {
		if condition(seen) {
			return true
		}
		time.sleep(20 * time.Millisecond)
	}
	return condition(seen)
}

conn_checks :: proc(handle: rivet.Handle(Probe, Probe_Input, Probe_Params)) {
	seen: Seen
	vip_handle, _ := rivet.with_params(handle, Probe_Params{token = "vip"})
	vip, vip_err := rivet.connect(vip_handle, {}, context.allocator)
	check("actor conn connects", vip_err == nil, vip_err)
	if vip_err != nil {
		return
	}
	defer rivet.dispose(vip)
	rivet.on(vip, pinged, proc(payload: Ping, seen: ^Seen) {
		if payload.who == "vip" {
			sync.atomic_add(&seen.from_vip, 1)
		}
		sync.atomic_store(&seen.last_ping, payload.n)
		sync.atomic_add(&seen.pings, 1)
	}, &seen)
	rivet.on(vip, secret, proc(payload: Ping, seen: ^Seen) {
		sync.atomic_add(&seen.secrets, 1)
	}, &seen)

	plain_handle, _ := rivet.with_params(handle, Probe_Params{token = "abc"})
	plain, plain_err := rivet.connect(plain_handle, {}, context.allocator)
	check("second actor conn connects", plain_err == nil, plain_err)
	if plain_err != nil {
		return
	}
	defer rivet.dispose(plain)
	rivet.on(plain, pinged, proc(payload: Ping, seen: ^Seen) {
		sync.atomic_add(&seen.others, 1)
	}, &seen)

	for _ in 0 ..< 250 {
		if rivet.conn_status(vip) == .Connected && rivet.conn_status(plain) == .Connected {
			break
		}
		time.sleep(20 * time.Millisecond)
	}
	check("actor conns reach connected", rivet.conn_status(vip) == .Connected && rivet.conn_status(plain) == .Connected, fmt.tprint(rivet.conn_status(vip), rivet.conn_status(plain)))

	echoed, call_err := rivet.conn_call(vip, ping, 41)
	check("action over actor conn", call_err == nil && echoed == 41, fmt.tprint(call_err, echoed))
	got := wait_for(proc(seen: ^Seen) -> bool {
		return sync.atomic_load(&seen.pings) >= 1 && sync.atomic_load(&seen.others) >= 1
	}, &seen)
	check("broadcast reaches every subscribed conn", got && sync.atomic_load(&seen.last_ping) == 41 && sync.atomic_load(&seen.from_vip) == 1, seen)
	secrets := wait_for(proc(seen: ^Seen) -> bool { return sync.atomic_load(&seen.secrets) >= 1 }, &seen)
	check("guarded event reaches the allowed conn", secrets && sync.atomic_load(&seen.secrets) == 1, seen.secrets)

	who, who_err := rivet.conn_call(plain, whoami, {})
	check("conn params on the actor conn", who_err == nil && who == "abc", fmt.tprint(who_err, who))
	_, fail_err := rivet.conn_call(vip, fail, {})
	remote, is_remote := fail_err.(rivet.Remote_Error)
	check("user error over actor conn", is_remote && remote.group == "user" && remote.code == "probe_failed", fail_err)

	refused_handle, _ := rivet.with_params(handle, Probe_Params{token = "nobody"})
	refused, refused_err := rivet.connect(refused_handle, {
		on_error = proc(err: rivet.Remote_Error, data: rawptr) {
			if err.code == "forbidden" {
				sync.atomic_add(&(^Seen)(data).forbidden, 1)
			}
		},
		data = &seen,
	}, context.allocator)
	if refused_err == nil {
		rivet.on(refused, secret, proc(payload: Ping, seen: ^Seen) {}, &seen)
		denied := wait_for(proc(seen: ^Seen) -> bool { return sync.atomic_load(&seen.forbidden) >= 1 }, &seen)
		check("guard refusal reaches on_error", denied, seen.forbidden)
		rivet.dispose(refused)
	}
}

INSPECTOR_TOKEN :: "probe-inspector-token"

inspector_checks :: proc(client: rivet.Client, actor_id: string) {
	url := fmt.tprintf("%s/gateway/%s/inspector/summary?rvt-namespace=%s", client.endpoint, actor_id, client.namespace)
	gateway := fmt.tprintf("x-rivet-token: %s", client.token)
	denied, denied_err := http.fetch({method = "GET", url = url, headers = {gateway}, timeout_ms = 10_000})
	check("inspector refuses without a token", denied_err == nil && denied.status == 401, denied.status)
	bearer := fmt.tprintf("authorization: Bearer %s", INSPECTOR_TOKEN)
	summary, summary_err := http.fetch({method = "GET", url = url, headers = {gateway, bearer}, timeout_ms = 10_000})
	body := string(summary.body)
	check("inspector summary over the gateway", summary_err == nil && summary.status == 200 && strings.contains(body, `"rpcs"`) && strings.contains(body, `"ping"`), body)
}

main :: proc() {
	context.logger = log.create_console_logger(.Info, {.Level, .Time})
	os.set_env("_RIVET_TEST_INSPECTOR_TOKEN", INSPECTOR_TOKEN)
	config, configured := rivet.config_from_env()
	client, _ := rivet.client_from_env()
	if !configured {
		fmt.eprintln("RIVET_ENDPOINT is not set")
		os.exit(2)
	}

	registry: rivet.Registry
	register(&registry)
	envoy_thread := thread.create_and_start_with_poly_data2(&registry, &config, proc(registry: ^rivet.Registry, config: ^rivet.Config) {
		context.logger = log.create_console_logger(.Info, {.Level, .Time})
		rivet.serve(registry, config^)
	})
	_ = envoy_thread
	time.sleep(2 * time.Second)

	key := fmt.tprintf("probe-%d", time.to_unix_nanoseconds(time.now()))
	handle, input_err := rivet.with_input(rivet.get_or_create(client, probe, key), Probe_Input{label = "hello"})
	check("typed input encodes", input_err == nil, input_err)

	first, first_err := rivet.call(handle, stats, {})
	check("onCreate ran once with typed input", first_err == nil && first.creates == 1 && first.label == "hello", first)
	check("onWake ran on the first start and vars were built", first.wakes == 1 && first.vars_wake == 1, first)
	check("each HTTP action is a transient connection", first.connects == 1, first)

	summary, sql_err := rivet.call(handle, sql_probe, {id = 1, label = "one", score = 1.5})
	check("sql insert and typed query", sql_err == nil && summary.rows == 1 && summary.total == 1.5 && summary.last == "one", sql_err)
	summary, sql_err = rivet.call(handle, sql_probe, {id = 2, label = "two", score = 2.25})
	check("sql rows persist across actions", sql_err == nil && summary.rows == 2 && summary.total == 3.75, summary)

	tx_count, tx_err := rivet.call(handle, tx_probe, {})
	check("transaction rollback, commit and batch", tx_err == nil && tx_count == 3, remote_code(tx_err) if tx_err != nil else fmt.tprint(tx_count))

	_, fail_err := rivet.call(handle, fail, {})
	detail: Failure_Detail
	has_detail := rivet.error_metadata(fail_err, &detail)
	check("user errors carry code and metadata", remote_code(fail_err) == "400 user.probe_failed this action always fails" && has_detail && detail.reason == "nope", remote_code(fail_err))

	_, crash_err := rivet.call(handle, crash, {})
	check("non-public errors are masked", remote_code(crash_err) == "500 probe.secret An internal error occurred", remote_code(crash_err))

	_, slow_err := rivet.call(handle, slow, 3_000)
	check("action timeout replies 408", remote_code(slow_err) == "408 actor.action_timed_out Action timed out", remote_code(slow_err))

	decorated_value, decorated_err := rivet.call(handle, decorated, {})
	check("onBeforeActionResponse rewrites output", decorated_err == nil && decorated_value == "decorated!", decorated_value)

	_, missing_err := rivet.call(handle, rivet.Action(Probe, rivet.None, bool){name = "nope"}, {})
	check("unknown action is action_not_found", strings.has_prefix(remote_code(missing_err), "404 actor.action_not_found"), remote_code(missing_err))

	with_token, _ := rivet.with_params(handle, Probe_Params{token = "abc"})
	who, who_err := rivet.call(with_token, whoami, {})
	check("connection params reach the action", who_err == nil && who == "abc", who)
	denied, _ := rivet.with_params(handle, Probe_Params{token = "deny"})
	_, denied_err := rivet.call(denied, whoami, {})
	check("onBeforeConnect can refuse", strings.has_prefix(remote_code(denied_err), "403 auth.forbidden"), remote_code(denied_err))

	scheduled, schedule_probe_err := rivet.call(handle, schedule_probe, {})
	check("schedule list/get/cancel", schedule_probe_err == nil && scheduled.listed >= 1 && scheduled.found && scheduled.cancelled && scheduled.remaining == scheduled.listed - 1, scheduled)

	_, schedule_err := rivet.call(handle, schedule_fire, 500)
	check("schedule accepted", schedule_err == nil, schedule_err)
	_, _ = rivet.call(handle, start_timer, 700)
	_, _ = rivet.call(handle, start_task, 900)
	time.sleep(1500 * time.Millisecond)
	running, _ := rivet.call(handle, stats, {})
	check("scheduled action fired while running", running.fired == 1 && running.last_kind == "At", running)
	check("in-memory timer fired", running.timer_hits == 1, running.timer_hits)
	check("keep-awake task posted back", running.task_hits == 1, running.task_hits)

	crons, cron_err := rivet.call(handle, cron_probe, {})
	check("cron set/every/list/get", cron_err == nil && crons.crons == 2 && crons.minutely_next > 0 && crons.minutely_next % 60_000 == 0, crons)
	check("cron validation errors", crons.bad_zone_code == "invalid_timezone" && crons.bad_interval == "invalid_interval", crons)

	response, fetch_err := rivet.fetch(handle, "POST", "/echo?x=1", {"content-type: text/plain"}, transmute([]byte)string("hello"))
	check("raw request handler", fetch_err == nil && response.status == 200 && string(response.body) == "POST /echo hello", string(response.body))
	check("actor headers on responses", response.headers["x-rivet-actor"] != "", response.headers)
	inspector_checks(client, response.headers["x-rivet-actor"])

	streamed, stream_err := rivet.fetch(handle, "GET", "/stream")
	check("streamed response with flow control", stream_err == nil && streamed.status == 200 && strings.has_prefix(string(streamed.body), "chunk-0;chunk-1;chunk-2;") && len(streamed.body) == 24 + 1536 * 1024, len(streamed.body))

	socket_a, dial_err := rivet.connect_websocket(handle, "/chat")
	check("raw websocket opens", dial_err == nil, dial_err)
	if dial_err == nil {
		socket_b, second_err := rivet.connect_websocket(handle, "/chat")
		welcome, read_err := websocket.read(socket_a, 5_000)
		check("raw websocket welcome", read_err == nil && string(welcome.data) == "welcome /websocket/chat", string(welcome.data))
		if second_err == nil {
			_, _ = websocket.read(socket_b, 5_000)
			websocket.write(socket_a, .Text, transmute([]byte)string("ping"))
			echo, echo_err := websocket.read(socket_a, 5_000)
			check("raw websocket echo", echo_err == nil && string(echo.data) == "PING", string(echo.data))
			fanout, fanout_err := websocket.read(socket_b, 5_000)
			check("raw websocket fan-out through conns", fanout_err == nil && string(fanout.data) == "PING", string(fanout.data))
			websocket.close(socket_b)
		}
		websocket.close(socket_a)
	}

	conn_checks(handle)

	cron_state: Cron_Status
	for _ in 0 ..< 40 {
		cron_state, _ = rivet.call(handle, cron_status, {})
		if cron_state.history >= 1 {
			break
		}
		time.sleep(250 * time.Millisecond)
	}
	check("interval cron fired with ok history", cron_state.history >= 1 && cron_state.result == "Ok", cron_state)

	_, _ = rivet.call(handle, go_to_sleep, {})
	time.sleep(3 * time.Second)
	woken, _ := rivet.call(handle, stats, {})
	check("c.sleep() stopped the actor and the next call woke it", woken.sleeps >= 1 && woken.wakes >= 2 && woken.vars_wake == woken.wakes, woken)
	check("onCreate did not rerun on wake", woken.creates == 1, woken.creates)

	_, _ = rivet.call(handle, schedule_fire, 6_000)
	time.sleep(12 * time.Second)
	after, after_err := rivet.call(handle, stats, {})
	check("alarm woke a sleeping actor and fired", after_err == nil && after.fired >= 2 && after.sleeps >= 2, after)

	_, _ = rivet.call(handle, self_destroy, {})
	time.sleep(2 * time.Second)
	_, gone_err := rivet.call(rivet.get(client, probe, key), stats, {})
	check("destroyed actor is gone", gone_err != nil, remote_code(gone_err))

	fmt.printfln("%d failures", failures)
	os.exit(1 if failures > 0 else 0)
}
