package rivet

import "base:runtime"
import "core:crypto"
import "core:encoding/base64"
import "core:encoding/endian"
import "core:log"
import "core:mem/virtual"
import "core:sync"
import "libs:bare"
import "libs:rivet/protocol"

@(private)
INTERNAL_SCHEMA_VERSION :: 2

@(private)
FORK_STATE_VERSION :: u16(1)

@(private)
Fork_Link_Record :: struct {
	actor_id:  string,
	key:       Maybe(string),
	forked_at: i64,
}

@(private)
Fork_State_Record :: struct {
	applied_fork_id: Maybe([]byte),
	chain:           []Fork_Link_Record,
}

@(private)
Startup_Row :: struct {
	has_initialized: Maybe(i64),
	input:           []byte,
}

@(private)
Runtime_Row :: struct {
	last_pushed_alarm: Maybe(i64),
	inspector_token:   Maybe(string),
}

@(private)
Meta_Row :: struct {
	value: []byte,
}

@(private)
run_job :: proc(instance: ^Instance, job: Job) {
	arena: virtual.Arena
	if virtual.arena_init_growing(&arena) != nil {
		discard_job(job)
		return
	}
	defer virtual.arena_destroy(&arena)
	context.allocator = virtual.arena_allocator(&arena)
	context.temp_allocator = context.allocator

	switch value in job {
	case Start_Job:
		start_instance(instance, value)
	case Stop_Job:
		begin_grace(instance, value)
	case Finalize_Job:
		finalize_instance(instance, value)
	case ^Tunnel_Request:
		run_request(instance, value)
	case Socket_Open_Job:
		run_socket_open(instance, value)
	case Socket_Message_Job:
		run_socket_message(instance, value)
	case Socket_Close_Job:
		run_socket_close(instance, value)
	case Alarm_Job:
		run_alarm(instance)
	case Closure_Job:
		run_closure(instance, value)
	}
}

@(private)
phase_of :: proc(instance: ^Instance) -> Phase {
	sync.mutex_lock(&instance.envoy.mutex)
	defer sync.mutex_unlock(&instance.envoy.mutex)
	return instance.phase
}

@(private)
accepting :: proc(instance: ^Instance) -> bool {
	phase := phase_of(instance)
	return phase == .Running || phase == .Grace
}

@(private)
begin_dispatch :: proc(instance: ^Instance, ctx: ^Context, dispatch: ^Dispatch, timeout_ms: int, hook: string, reply: Dispatch_Reply) {
	dispatch^ = {deadline_ms = now_ms() + i64(timeout_ms), timeout_ms = timeout_ms, hook = hook, reply = reply}
	ctx.dispatch = dispatch
	sync.mutex_lock(&instance.envoy.mutex)
	instance.dispatch = dispatch
	sync.mutex_unlock(&instance.envoy.mutex)
	wake(instance.envoy)
}

@(private)
end_dispatch :: proc(instance: ^Instance, ctx: ^Context, dispatch: ^Dispatch) -> (owned: bool) {
	sync.mutex_lock(&instance.envoy.mutex)
	if instance.dispatch == dispatch {
		instance.dispatch = nil
	}
	sync.mutex_unlock(&instance.envoy.mutex)
	ctx.dispatch = nil
	return claim(dispatch)
}

@(private)
claim :: proc(dispatch: ^Dispatch) -> bool {
	_, claimed := sync.atomic_compare_exchange_strong(&dispatch.claimed, false, true)
	return claimed
}

@(private)
run_hook :: proc(instance: ^Instance, ctx: ^Context, hook: string, timeout_ms: int, call: proc(instance: ^Instance, ctx: ^Context) -> Error) -> Error {
	dispatch: Dispatch
	begin_dispatch(instance, ctx, &dispatch, timeout_ms, hook, Lifecycle_Reply{})
	err := call(instance, ctx)
	if !end_dispatch(instance, ctx, &dispatch) {
		return Remote_Error{status = 500, group = "actor", code = "callback_timed_out", message = "callback timed out"}
	}
	return err
}

@(private)
start_instance :: proc(instance: ^Instance, job: Start_Job) {
	if phase_of(instance) != .Starting {
		return
	}
	ctx := instance.ctx
	if err := start_sequence(instance, &ctx, job); err != nil {
		message := error_string(err)
		log.errorf("rivet: %s %s failed to start: %s", instance.ctx.name, instance.ctx.actor_id, message)
		sync.mutex_lock(&instance.envoy.mutex)
		stop_locked(instance, .Error, message)
		sync.mutex_unlock(&instance.envoy.mutex)
		return
	}
	sync.mutex_lock(&instance.envoy.mutex)
	started := instance.phase == .Starting
	if started {
		instance.phase = .Running
		queue_event_locked(instance, protocol.Event_Actor_State_Update{state = protocol.Actor_State_Running{}})
	}
	sync.mutex_unlock(&instance.envoy.mutex)
	wake(instance.envoy)
	if !started {
		return
	}
	log.infof("rivet: started %s %s generation %d", ctx.name, ctx.actor_id, ctx.generation)
	start_run_handler(instance)
}

@(private)
start_sequence :: proc(instance: ^Instance, ctx: ^Context, job: Start_Job) -> Error {
	definition := instance.definition
	hooks := &definition.hooks
	ensure_internal_schema(ctx) or_return

	startup, _ := sql_query_one(ctx, Startup_Row, "SELECT has_initialized, input FROM _rivet_actor WHERE id = 1") or_return
	runtime_row, has_runtime := sql_query_one(ctx, Runtime_Row, "SELECT last_pushed_alarm, inspector_token FROM _rivet_runtime WHERE id = 1") or_return
	if !has_runtime {
		sql_execute(ctx, "INSERT OR IGNORE INTO _rivet_runtime (id, last_pushed_alarm, inspector_token, queue_next_id) VALUES (1, NULL, NULL, 0)") or_return
	}
	initialized, _ := startup.has_initialized.?
	is_new := initialized == 0

	fork_state := load_fork_state(ctx) or_return
	instance.ctx.fork_chain = fork_chain_from_record(fork_state, virtual.arena_allocator(&instance.arena))
	ctx.fork_chain = instance.ctx.fork_chain

	if hooks.on_migrate != nil {
		migrate :: proc(ctx: ^Context, is_new: bool) -> Error {
			return ctx.instance.definition.hooks.on_migrate(ctx, is_new)
		}
		dispatch: Dispatch
		begin_dispatch(instance, ctx, &dispatch, definition.options.on_migrate_timeout_ms, "onMigrate", Lifecycle_Reply{})
		err := sql_transaction(ctx, migrate, is_new)
		if !end_dispatch(instance, ctx, &dispatch) {
			return Remote_Error{status = 500, group = "actor", code = "callback_timed_out", message = "callback `onMigrate` timed out"}
		}
		if err != nil {
			return err
		}
	}

	if is_new {
		if hooks.on_create != nil {
			dispatch: Dispatch
			begin_dispatch(instance, ctx, &dispatch, CREATE_TIMEOUT_MS, "onCreate", Lifecycle_Reply{})
			err := hooks.on_create(hooks.data, ctx, instance.input)
			if !end_dispatch(instance, ctx, &dispatch) {
				return Remote_Error{status = 500, group = "actor", code = "callback_timed_out", message = "callback `onCreate` timed out"}
			}
			if err != nil {
				return err
			}
		}
		input: Sql_Value
		if len(instance.input) > 0 {
			input = instance.input
		}
		sql_execute(ctx, "INSERT INTO _rivet_actor (id, has_initialized, input) VALUES (1, 1, ?) ON CONFLICT (id) DO UPDATE SET has_initialized = 1, input = excluded.input", input) or_return
	} else if len(startup.input) > 0 && len(instance.input) == 0 {
		instance.input = slice_clone(startup.input, virtual.arena_allocator(&instance.arena))
	}

	if virtual.arena_init_growing(&instance.vars_arena) != nil {
		return .Failed
	}
	instance.vars = alloc_vars(definition, virtual.arena_allocator(&instance.vars_arena))
	if hooks.create_vars != nil {
		create_vars :: proc(instance: ^Instance, ctx: ^Context) -> Error {
			context.allocator = virtual.arena_allocator(&instance.vars_arena)
			return instance.definition.hooks.create_vars(ctx, instance.vars)
		}
		run_hook(instance, ctx, "createVars", definition.options.create_vars_timeout_ms, create_vars) or_return
	}

	if fork, forking := instance.pending_fork.?; forking {
		applied, has_applied := fork_state.applied_fork_id.?
		if !has_applied || string(applied) != string(fork.fork_id) {
			if hooks.on_fork != nil {
				call_fork :: proc(instance: ^Instance, ctx: ^Context) -> Error {
					fork := instance.pending_fork.?
					return instance.definition.hooks.on_fork(ctx, instance.vars, {actor_id = fork.actor_id, key = fork.key, forked_at = fork.forked_at, input = fork.input})
				}
				run_hook(instance, ctx, "onFork", CREATE_TIMEOUT_MS, call_fork) or_return
			}
			save_fork_state(ctx, fork_state, fork) or_return
			instance.ctx.fork_chain = append_fork_link(instance.ctx.fork_chain, fork, virtual.arena_allocator(&instance.arena))
			ctx.fork_chain = instance.ctx.fork_chain
		}
	}

	if hooks.on_wake != nil {
		call_wake :: proc(instance: ^Instance, ctx: ^Context) -> Error {
			return instance.definition.hooks.on_wake(ctx, instance.vars)
		}
		run_hook(instance, ctx, "onWake", WAKE_TIMEOUT_MS, call_wake) or_return
	}

	token, has_token := runtime_row.inspector_token.?
	if !has_token || token == "" || instance.pending_fork != nil {
		token = new_inspector_token(virtual.arena_allocator(&instance.arena))
		sql_execute(ctx, "UPDATE _rivet_runtime SET inspector_token = ? WHERE id = 1", token) or_return
	} else {
		token = clone_string(token, virtual.arena_allocator(&instance.arena))
	}
	instance.inspector_token = token
	inspector_mirror_token(instance)

	init_alarms(ctx) or_return
	return nil
}

@(private)
ensure_internal_schema :: proc(ctx: ^Context) -> Error {
	Probe :: struct {
		found: i64,
	}
	_, has_schema := sql_query_one(ctx, Probe, "SELECT 1 AS found FROM sqlite_schema WHERE type = 'table' AND name = '_rivet_meta'") or_return
	if has_schema {
		version_row, found := sql_query_one(ctx, Meta_Row, "SELECT value FROM _rivet_meta WHERE key = 'schema_version'") or_return
		version: i64
		if found && len(version_row.value) == 8 {
			version, _ = endian.get_i64(version_row.value, .Little)
		}
		if version > INTERNAL_SCHEMA_VERSION {
			return Remote_Error{status = 500, group = "actor", code = "internal_error", message = "actor sqlite internal schema version is newer than supported"}
		}
		if version == INTERNAL_SCHEMA_VERSION {
			return nil
		}
		statements := make([dynamic]Statement, context.temp_allocator)
		if version < 1 {
			for sql in SCHEMA_V1 {
				append(&statements, Statement{sql = sql})
			}
		}
		for sql in SCHEMA_V2 {
			append(&statements, Statement{sql = sql})
		}
		append(&statements, schema_version_statement())
		_ = sql_batch(ctx, statements[:]) or_return
		return nil
	}
	statements := make([dynamic]Statement, context.temp_allocator)
	append(&statements, Statement{sql = CREATE_META_TABLE})
	for sql in SCHEMA_FRESH {
		append(&statements, Statement{sql = sql})
	}
	append(&statements, schema_version_statement())
	_ = sql_batch(ctx, statements[:]) or_return
	return nil
}

@(private)
schema_version_statement :: proc() -> Statement {
	bytes := make([]byte, 8, context.temp_allocator)
	endian.put_i64(bytes, .Little, INTERNAL_SCHEMA_VERSION)
	params := make([]Sql_Value, 2, context.temp_allocator)
	params[0] = "schema_version"
	params[1] = bytes
	return {sql = "INSERT INTO _rivet_meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", params = params}
}

@(private)
load_fork_state :: proc(ctx: ^Context) -> (record: Fork_State_Record, err: Error) {
	row, found := sql_query_one(ctx, Meta_Row, "SELECT value FROM _rivet_meta WHERE key = 'fork_state'") or_return
	if !found || len(row.value) < 2 {
		return {}, nil
	}
	version, _ := endian.get_u16(row.value[:2], .Little)
	if version != FORK_STATE_VERSION {
		return {}, Remote_Error{status = 500, group = "actor", code = "internal_error", message = "unsupported fork state version"}
	}
	if bare.unmarshal(row.value[2:], &record) != nil {
		return {}, .Decode_Failed
	}
	return record, nil
}

@(private)
save_fork_state :: proc(ctx: ^Context, previous: Fork_State_Record, fork: Pending_Fork) -> Error {
	chain := make([]Fork_Link_Record, len(previous.chain) + 1, context.temp_allocator)
	copy(chain, previous.chain)
	link := Fork_Link_Record{actor_id = fork.actor_id, forked_at = fork.forked_at}
	if len(fork.key) > 0 {
		link.key = slash_key(fork.key, context.temp_allocator)
	}
	chain[len(previous.chain)] = link
	record := Fork_State_Record{applied_fork_id = fork.fork_id, chain = chain}
	body, encode_err := bare.marshal(record, context.temp_allocator)
	if encode_err != nil {
		return .Encode_Failed
	}
	value := make([]byte, len(body) + 2, context.temp_allocator)
	endian.put_u16(value[:2], .Little, FORK_STATE_VERSION)
	copy(value[2:], body)
	_ = sql_execute(ctx, "INSERT INTO _rivet_meta (key, value) VALUES ('fork_state', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", value) or_return
	return nil
}

@(private)
fork_chain_from_record :: proc(record: Fork_State_Record, allocator: runtime.Allocator) -> []Fork_Link {
	chain := make([]Fork_Link, len(record.chain), allocator)
	for link, index in record.chain {
		chain[index] = {actor_id = clone_string(link.actor_id, allocator), forked_at = link.forked_at}
		if key, has_key := link.key.?; has_key {
			chain[index].key = parse_slash_key(key, allocator)
		}
	}
	return chain
}

@(private)
append_fork_link :: proc(chain: []Fork_Link, fork: Pending_Fork, allocator: runtime.Allocator) -> []Fork_Link {
	result := make([]Fork_Link, len(chain) + 1, allocator)
	copy(result, chain)
	result[len(chain)] = {actor_id = fork.actor_id, key = fork.key, forked_at = fork.forked_at}
	return result
}

@(private)
new_inspector_token :: proc(allocator: runtime.Allocator) -> string {
	bytes: [32]byte
	crypto.rand_bytes(bytes[:])
	return base64.encode(bytes[:], base64.ENC_URL_TABLE, allocator, {.No_Padding})
}

@(private)
clone_string :: proc(text: string, allocator: runtime.Allocator) -> string {
	return string(slice_clone(transmute([]byte)text, allocator))
}

@(private)
begin_grace :: proc(instance: ^Instance, job: Stop_Job) {
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	if instance.phase != .Running {
		phase := instance.phase
		if phase == .Starting {
			stop_locked(instance, .Ok, "")
		}
		sync.mutex_unlock(&envoy.mutex)
		return
	}
	instance.phase = .Grace
	instance.stop_kind = job.kind
	instance.grace_deadline_ms = now_ms() + i64(instance.definition.options.sleep_grace_period_ms)
	instance.alarm_posted = true
	signal_abort(instance)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)

	ctx := instance.ctx
	reason := "actor.destroyed" if job.kind == .Destroy else ""
	disconnect_all(instance, &ctx, reason)
	hooks := &instance.definition.hooks
	switch job.kind {
	case .Sleep:
		if hooks.on_sleep != nil {
			hooks.on_sleep(&ctx, instance.vars)
		}
	case .Destroy:
		if hooks.on_destroy != nil {
			hooks.on_destroy(&ctx, instance.vars)
		}
	}
	log.infof("rivet: %s %s entering %v grace", ctx.name, ctx.actor_id, job.kind)
}

@(private)
finalize_instance :: proc(instance: ^Instance, job: Finalize_Job) {
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	if instance.phase != .Grace {
		sync.mutex_unlock(&envoy.mutex)
		return
	}
	instance.phase = .Finalizing
	kind := instance.stop_kind
	for entry in instance.timers {
		entry.call.release(entry.call.closure)
	}
	clear(&instance.timers)
	sync.mutex_unlock(&envoy.mutex)

	ctx := instance.ctx
	if job.deadline_reached {
		log.warnf("rivet: %s %s grace period ended with work still running", ctx.name, ctx.actor_id)
	}
	switch kind {
	case .Sleep:
		if err := sync_alarm(&ctx, force = false); err != nil {
			log.errorf("rivet: %s %s failed to push alarm: %s", ctx.name, ctx.actor_id, error_string(err))
		}
	case .Destroy:
		clear_alarm(instance)
	}

	sync.mutex_lock(&envoy.mutex)
	stop_locked(instance, .Ok, "")
	sync.mutex_unlock(&envoy.mutex)
	log.infof("rivet: stopped %s %s (%v)", ctx.name, ctx.actor_id, kind)
}

@(private)
run_closure :: proc(instance: ^Instance, job: Closure_Job) {
	defer job.call.release(job.call.closure)
	if !accepting(instance) || instance.vars == nil {
		return
	}
	ctx := instance.ctx
	job.call.invoke(&ctx, instance.vars, job.call.closure)
}

@(private)
CREATE_META_TABLE :: "CREATE TABLE IF NOT EXISTS _rivet_meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT, WITHOUT ROWID"

@(private)
SCHEMA_RUNTIME :: "CREATE TABLE _rivet_runtime (id INTEGER PRIMARY KEY CHECK (id = 1), last_pushed_alarm INTEGER, inspector_token TEXT, queue_next_id INTEGER NOT NULL) STRICT"
@(private)
SCHEMA_ACTOR :: "CREATE TABLE _rivet_actor (id INTEGER PRIMARY KEY CHECK (id = 1), has_initialized INTEGER NOT NULL, input BLOB) STRICT"
@(private)
SCHEMA_ACTOR_STATE :: "CREATE TABLE _rivet_actor_state (id INTEGER PRIMARY KEY CHECK (id = 1), state BLOB NOT NULL) STRICT"
@(private)
SCHEMA_EVENTS_V1 :: "CREATE TABLE _rivet_schedule_events (event_id TEXT PRIMARY KEY, trigger_at INTEGER NOT NULL, action TEXT NOT NULL, args BLOB, kind INTEGER NOT NULL, cron_expression TEXT, timezone TEXT, interval_ms INTEGER, last_started_at INTEGER, max_history INTEGER NOT NULL) STRICT, WITHOUT ROWID"
@(private)
SCHEMA_EVENTS_FRESH :: "CREATE TABLE _rivet_schedule_events (event_id TEXT PRIMARY KEY, trigger_at INTEGER NOT NULL, action TEXT NOT NULL, args BLOB, kind INTEGER NOT NULL, cron_expression TEXT, timezone TEXT, interval_ms INTEGER, last_started_at INTEGER, max_history INTEGER NOT NULL, ray_id TEXT, traceparent TEXT, tracestate TEXT) STRICT, WITHOUT ROWID"
@(private)
SCHEMA_EVENTS_INDEX :: "CREATE INDEX _rivet_schedule_events_trigger_at ON _rivet_schedule_events (trigger_at)"
@(private)
SCHEMA_HISTORY :: "CREATE TABLE _rivet_schedule_history (id INTEGER PRIMARY KEY, schedule_id TEXT NOT NULL, action TEXT NOT NULL, scheduled_at INTEGER NOT NULL, fired_at INTEGER NOT NULL, finished_at INTEGER, result INTEGER NOT NULL, error_group TEXT, error_code TEXT, error_message TEXT, error_metadata BLOB) STRICT"
@(private)
SCHEMA_HISTORY_SCHEDULE :: "CREATE INDEX _rivet_schedule_history_schedule ON _rivet_schedule_history (schedule_id, fired_at DESC, id DESC)"
@(private)
SCHEMA_HISTORY_FIRED :: "CREATE INDEX _rivet_schedule_history_fired_at ON _rivet_schedule_history (fired_at DESC, id DESC)"
@(private)
SCHEMA_HISTORY_RUNNING :: "CREATE INDEX _rivet_schedule_history_running ON _rivet_schedule_history (result) WHERE result = 0"
@(private)
SCHEMA_CONNS :: "CREATE TABLE _rivet_conns (conn_id TEXT PRIMARY KEY, parameters BLOB NOT NULL, gateway_id BLOB NOT NULL, request_id BLOB NOT NULL, request_path TEXT NOT NULL, request_headers BLOB NOT NULL) STRICT, WITHOUT ROWID"
@(private)
SCHEMA_CONN_STATE :: "CREATE TABLE _rivet_conn_state (conn_id TEXT PRIMARY KEY, state BLOB NOT NULL, server_message_index INTEGER NOT NULL, client_message_index INTEGER NOT NULL, subscriptions BLOB NOT NULL) STRICT, WITHOUT ROWID"
@(private)
SCHEMA_QUEUE_V1 :: "CREATE TABLE _rivet_queue (id INTEGER PRIMARY KEY, name TEXT NOT NULL, body BLOB NOT NULL, created_at INTEGER NOT NULL) STRICT"
@(private)
SCHEMA_QUEUE_FRESH :: "CREATE TABLE _rivet_queue (id INTEGER PRIMARY KEY, name TEXT NOT NULL, body BLOB NOT NULL, created_at INTEGER NOT NULL, ray_id TEXT, traceparent TEXT, tracestate TEXT) STRICT"
@(private)
SCHEMA_QUEUE_INDEX :: "CREATE INDEX _rivet_queue_name_id ON _rivet_queue (name, id)"
@(private)
SCHEMA_WF_KV :: "CREATE TABLE _rivet_wf_kv (key BLOB PRIMARY KEY, value BLOB NOT NULL) STRICT, WITHOUT ROWID"
@(private)
SCHEMA_USER_KV :: "CREATE TABLE _rivet_user_kv (key BLOB PRIMARY KEY, value BLOB NOT NULL) STRICT, WITHOUT ROWID"

@(private)
SCHEMA_V1 := [?]string {
	SCHEMA_RUNTIME,
	SCHEMA_ACTOR,
	SCHEMA_ACTOR_STATE,
	SCHEMA_EVENTS_V1,
	SCHEMA_EVENTS_INDEX,
	SCHEMA_HISTORY,
	SCHEMA_HISTORY_SCHEDULE,
	SCHEMA_HISTORY_FIRED,
	SCHEMA_HISTORY_RUNNING,
	SCHEMA_CONNS,
	SCHEMA_CONN_STATE,
	SCHEMA_QUEUE_V1,
	SCHEMA_QUEUE_INDEX,
	SCHEMA_WF_KV,
	SCHEMA_USER_KV,
}

@(private)
SCHEMA_V2 := [?]string {
	"ALTER TABLE _rivet_schedule_events ADD COLUMN ray_id TEXT",
	"ALTER TABLE _rivet_schedule_events ADD COLUMN traceparent TEXT",
	"ALTER TABLE _rivet_schedule_events ADD COLUMN tracestate TEXT",
	"ALTER TABLE _rivet_queue ADD COLUMN ray_id TEXT",
	"ALTER TABLE _rivet_queue ADD COLUMN traceparent TEXT",
	"ALTER TABLE _rivet_queue ADD COLUMN tracestate TEXT",
}

@(private)
SCHEMA_FRESH := [?]string {
	SCHEMA_RUNTIME,
	SCHEMA_ACTOR,
	SCHEMA_ACTOR_STATE,
	SCHEMA_EVENTS_FRESH,
	SCHEMA_EVENTS_INDEX,
	SCHEMA_HISTORY,
	SCHEMA_HISTORY_SCHEDULE,
	SCHEMA_HISTORY_FIRED,
	SCHEMA_HISTORY_RUNNING,
	SCHEMA_CONNS,
	SCHEMA_CONN_STATE,
	SCHEMA_QUEUE_FRESH,
	SCHEMA_QUEUE_INDEX,
	SCHEMA_WF_KV,
	SCHEMA_USER_KV,
}
