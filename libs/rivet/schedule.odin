package rivet

import "base:runtime"
import "core:encoding/endian"
import "core:encoding/uuid"
import "core:fmt"
import "core:log"
import "core:strings"
import "core:sync"
import "core:time"
import "libs:rivet/cron"
import "libs:rivet/protocol"

Schedule_Info :: struct {
	id:     string,
	action: string,
	args:   []byte,
	run_at: i64,
}

Cron_Kind :: enum {
	Cron,
	Every,
}

Cron_Info :: struct {
	name:        string,
	action:      string,
	args:        []byte,
	next_run_at: i64,
	last_run_at: Maybe(i64),
	max_history: int,
	kind:        Cron_Kind,
	expression:  string,
	timezone:    string,
	interval_ms: i64,
}

Cron_Result :: enum {
	Running,
	Ok,
	Error,
	Skipped,
}

Cron_Fire :: struct {
	action:         string,
	scheduled_at:   i64,
	fired_at:       i64,
	finished_at:    Maybe(i64),
	result:         Cron_Result,
	error_group:    string,
	error_code:     string,
	error_message:  string,
	error_metadata: []byte,
}

DEFAULT_CRON_HISTORY :: 100
MAX_CRON_HISTORY :: 1000
MIN_CRON_INTERVAL_MS :: 5000

@(private)
KIND_AT :: 0
@(private)
KIND_CRON :: 1
@(private)
KIND_EVERY :: 2
@(private)
CRON_ID_PREFIX :: "cron:"
@(private)
CLAIM_BATCH :: 128
@(private)
MAX_ACTOR_HISTORY :: 10_000
@(private)
HISTORY_PRUNE_EVERY :: 100

@(private)
Schedule_Row :: struct {
	event_id:        string,
	trigger_at:      i64,
	action:          string,
	args:            []byte,
	kind:            i64,
	cron_expression: Maybe(string),
	timezone:        Maybe(string),
	interval_ms:     Maybe(i64),
	last_started_at: Maybe(i64),
	max_history:     i64,
}

@(private)
SCHEDULE_COLUMNS :: "event_id, trigger_at, action, args, kind, cron_expression, timezone, interval_ms, last_started_at, max_history"

schedule_at :: proc(ctx: ^Context, action: Action($Tag, $Args, $Result), at_ms: i64, args: Args, allocator := context.allocator) -> (id: string, err: Error) {
	encoded := encode_args(args, context.temp_allocator) or_return
	return schedule_raw(ctx, action.name, at_ms, encoded, allocator)
}

schedule_after :: proc(ctx: ^Context, action: Action($Tag, $Args, $Result), delay: time.Duration, args: Args, allocator := context.allocator) -> (id: string, err: Error) {
	if delay < 0 {
		return "", Remote_Error{status = 400, group = "schedule", code = "invalid_delay", message = "Schedule delay must not be negative."}
	}
	encoded := encode_args(args, context.temp_allocator) or_return
	return schedule_raw(ctx, action.name, now_ms() + i64(time.duration_milliseconds(delay)), encoded, allocator)
}

schedule_cancel :: proc(ctx: ^Context, id: string) -> (cancelled: bool, err: Error) {
	result := sql_execute(ctx, "DELETE FROM _rivet_schedule_events WHERE event_id = ? AND kind = ?", id, i64(KIND_AT), allocator = context.temp_allocator) or_return
	if result.changes > 0 {
		sync_alarm(ctx) or_return
	}
	return result.changes > 0, nil
}

schedule_get :: proc(ctx: ^Context, id: string, allocator := context.allocator) -> (info: Schedule_Info, found: bool, err: Error) {
	row: Schedule_Row
	row, found = sql_query_one(ctx, Schedule_Row, "SELECT " + SCHEDULE_COLUMNS + " FROM _rivet_schedule_events WHERE event_id = ? AND kind = ?", id, i64(KIND_AT), allocator = allocator) or_return
	if !found {
		return {}, false, nil
	}
	return schedule_info(row), true, nil
}

schedule_list :: proc(ctx: ^Context, allocator := context.allocator) -> (schedules: []Schedule_Info, err: Error) {
	rows := sql_query(ctx, Schedule_Row, "SELECT " + SCHEDULE_COLUMNS + " FROM _rivet_schedule_events WHERE kind = ? ORDER BY trigger_at, event_id", i64(KIND_AT), allocator = allocator) or_return
	schedules = make([]Schedule_Info, len(rows), allocator)
	for row, index in rows {
		schedules[index] = schedule_info(row)
	}
	return schedules, nil
}

schedule_args :: proc(info: Schedule_Info, $Args: typeid, allocator := context.allocator) -> (args: Args, err: Error) {
	decode_args(info.args, &args, allocator) or_return
	return args, nil
}

cron_set :: proc(ctx: ^Context, name: string, expression: string, action: Action($Tag, $Args, $Result), args: Args, timezone := "UTC", max_history := DEFAULT_CRON_HISTORY) -> Error {
	validate_cron_name(name) or_return
	validate_max_history(max_history) or_return
	parsed, valid := cron.parse(expression)
	if !valid {
		return Remote_Error{status = 400, group = "schedule", code = "invalid_cron_expression", message = fmt.aprintf("Cron expression is invalid: %s", expression, allocator = context.temp_allocator)}
	}
	zone := cached_zone(timezone) or_return
	encoded := encode_args(args, context.temp_allocator) or_return
	existing, exists := load_recurring(ctx, name) or_return
	now := now_ms()
	trigger_at: i64
	if exists && existing.kind == KIND_CRON && existing.cron_expression == expression && existing.timezone == timezone {
		trigger_at = existing.trigger_at
	} else {
		next, found := cron.next_after(&parsed, zone, now)
		if !found {
			return Remote_Error{status = 400, group = "schedule", code = "invalid_cron_expression", message = fmt.aprintf("Cron expression is invalid: %s never matches", expression, allocator = context.temp_allocator)}
		}
		trigger_at = next
	}
	return upsert_recurring(ctx, name, exists, trigger_at, action.name, encoded, KIND_CRON, expression, timezone, nil, max_history)
}

cron_every :: proc(ctx: ^Context, name: string, interval: time.Duration, action: Action($Tag, $Args, $Result), args: Args, max_history := DEFAULT_CRON_HISTORY) -> Error {
	validate_cron_name(name) or_return
	validate_max_history(max_history) or_return
	interval_ms := i64(time.duration_milliseconds(interval))
	if interval_ms < MIN_CRON_INTERVAL_MS {
		return Remote_Error{status = 400, group = "schedule", code = "invalid_interval", message = fmt.aprintf("Schedule interval must be at least %d ms; received %d ms.", MIN_CRON_INTERVAL_MS, interval_ms, allocator = context.temp_allocator)}
	}
	encoded := encode_args(args, context.temp_allocator) or_return
	existing, exists := load_recurring(ctx, name) or_return
	trigger_at: i64
	existing_interval, has_interval := existing.interval_ms.?
	if exists && existing.kind == KIND_EVERY && has_interval && existing_interval == interval_ms {
		trigger_at = existing.trigger_at
	} else {
		trigger_at = now_ms() + interval_ms
	}
	return upsert_recurring(ctx, name, exists, trigger_at, action.name, encoded, KIND_EVERY, nil, nil, interval_ms, max_history)
}

cron_get :: proc(ctx: ^Context, name: string, allocator := context.allocator) -> (info: Cron_Info, found: bool, err: Error) {
	row: Schedule_Row
	row, found = sql_query_one(ctx, Schedule_Row, "SELECT " + SCHEDULE_COLUMNS + " FROM _rivet_schedule_events WHERE event_id = ? AND kind != ?", cron_id(name), i64(KIND_AT), allocator = allocator) or_return
	if !found {
		return {}, false, nil
	}
	return cron_info(row), true, nil
}

cron_list :: proc(ctx: ^Context, allocator := context.allocator) -> (crons: []Cron_Info, err: Error) {
	rows := sql_query(ctx, Schedule_Row, "SELECT " + SCHEDULE_COLUMNS + " FROM _rivet_schedule_events WHERE kind != ? ORDER BY trigger_at, event_id", i64(KIND_AT), allocator = allocator) or_return
	crons = make([]Cron_Info, len(rows), allocator)
	for row, index in rows {
		crons[index] = cron_info(row)
	}
	return crons, nil
}

cron_delete :: proc(ctx: ^Context, name: string) -> (deleted: bool, err: Error) {
	id := cron_id(name)
	statements := []Statement {
		{sql = "DELETE FROM _rivet_schedule_history WHERE schedule_id = ? AND EXISTS (SELECT 1 FROM _rivet_schedule_events WHERE event_id = ? AND kind != ?)", params = sql_params(id, id, i64(KIND_AT))},
		{sql = "DELETE FROM _rivet_schedule_events WHERE event_id = ? AND kind != ?", params = sql_params(id, i64(KIND_AT))},
	}
	results := sql_batch(ctx, statements, context.temp_allocator) or_return
	deleted = len(results) == 2 && results[1].changes > 0
	if deleted {
		sync_alarm(ctx) or_return
	}
	return deleted, nil
}

cron_history :: proc(ctx: ^Context, name: string, limit := 20, allocator := context.allocator) -> (fires: []Cron_Fire, err: Error) {
	if limit < 1 || limit > MAX_CRON_HISTORY {
		return nil, Remote_Error{status = 400, group = "schedule", code = "invalid_max_history", message = fmt.aprintf("Schedule maxHistory must be between 1 and %d; received %d.", MAX_CRON_HISTORY, limit, allocator = context.temp_allocator)}
	}
	History_Row :: struct {
		action:         string,
		scheduled_at:   i64,
		fired_at:       i64,
		finished_at:    Maybe(i64),
		result:         i64,
		error_group:    Maybe(string),
		error_code:     Maybe(string),
		error_message:  Maybe(string),
		error_metadata: []byte,
	}
	rows := sql_query(ctx, History_Row, "SELECT action, scheduled_at, fired_at, finished_at, result, error_group, error_code, error_message, error_metadata FROM _rivet_schedule_history WHERE schedule_id = ? ORDER BY fired_at DESC, id DESC LIMIT ?", cron_id(name), i64(limit), allocator = allocator) or_return
	fires = make([]Cron_Fire, len(rows), allocator)
	for row, index in rows {
		fires[index] = {
			action         = row.action,
			scheduled_at   = row.scheduled_at,
			fired_at       = row.fired_at,
			finished_at    = row.finished_at,
			result         = Cron_Result(clamp(row.result, 0, 3)),
			error_group    = row.error_group.? or_else "",
			error_code     = row.error_code.? or_else "",
			error_message  = row.error_message.? or_else "",
			error_metadata = row.error_metadata,
		}
	}
	return fires, nil
}

@(private)
sql_params :: proc(values: ..Sql_Value) -> []Sql_Value {
	params := make([]Sql_Value, len(values), context.temp_allocator)
	copy(params, values)
	return params
}

@(private)
schedule_info :: proc(row: Schedule_Row) -> Schedule_Info {
	return {id = row.event_id, action = row.action, args = row.args, run_at = row.trigger_at}
}

@(private)
cron_info :: proc(row: Schedule_Row) -> Cron_Info {
	info := Cron_Info {
		name        = strings.trim_prefix(row.event_id, CRON_ID_PREFIX),
		action      = row.action,
		args        = row.args,
		next_run_at = row.trigger_at,
		last_run_at = row.last_started_at,
		max_history = int(row.max_history),
		kind        = .Cron if row.kind == KIND_CRON else .Every,
		expression  = row.cron_expression.? or_else "",
		timezone    = row.timezone.? or_else "",
		interval_ms = row.interval_ms.? or_else 0,
	}
	return info
}

@(private)
cron_id :: proc(name: string) -> string {
	return strings.concatenate({CRON_ID_PREFIX, name}, context.temp_allocator)
}

@(private)
validate_cron_name :: proc(name: string) -> Error {
	if name == "" {
		return Remote_Error{status = 400, group = "schedule", code = "invalid_name", message = "Schedule name is invalid: name must not be empty"}
	}
	if len(name) > 128 {
		return Remote_Error{status = 400, group = "schedule", code = "invalid_name", message = "Schedule name is invalid: name must be at most 128 bytes"}
	}
	return nil
}

@(private)
validate_max_history :: proc(max_history: int) -> Error {
	if max_history < 0 || max_history > MAX_CRON_HISTORY {
		return Remote_Error{status = 400, group = "schedule", code = "invalid_max_history", message = fmt.aprintf("Schedule maxHistory must be between 0 and %d; received %d.", MAX_CRON_HISTORY, max_history, allocator = context.temp_allocator)}
	}
	return nil
}

@(private)
zone_cache: struct {
	mutex: sync.Mutex,
	zones: map[string]^cron.Zone,
}

@(private)
cached_zone :: proc(name: string) -> (zone: ^cron.Zone, err: Error) {
	sync.mutex_lock(&zone_cache.mutex)
	defer sync.mutex_unlock(&zone_cache.mutex)
	heap := runtime.heap_allocator()
	if zone_cache.zones == nil {
		zone_cache.zones = make(map[string]^cron.Zone, heap)
	}
	if cached, found := zone_cache.zones[name]; found {
		return cached, nil
	}
	loaded, ok := cron.load_zone(name, heap)
	if !ok {
		return nil, Remote_Error{status = 400, group = "schedule", code = "invalid_timezone", message = fmt.aprintf("Schedule timezone '%s' is invalid.", name, allocator = context.temp_allocator)}
	}
	zone = new_clone(loaded, heap)
	zone_cache.zones[strings.clone(name, heap)] = zone
	return zone, nil
}

@(private)
schedule_raw :: proc(ctx: ^Context, action: string, at_ms: i64, args: []byte, allocator: runtime.Allocator) -> (id: string, err: Error) {
	sync.recursive_mutex_lock(&ctx.instance.db_mutex)
	defer sync.recursive_mutex_unlock(&ctx.instance.db_mutex)
	ensure_schedule_capacity(ctx) or_return
	id = uuid.to_string_allocated(uuid.generate_v4(), allocator)
	sql_execute(ctx, "INSERT INTO _rivet_schedule_events (" + SCHEDULE_COLUMNS + ") VALUES (?, ?, ?, ?, ?, NULL, NULL, NULL, NULL, 0)", id, max(at_ms, 0), action, args, i64(KIND_AT), allocator = context.temp_allocator) or_return
	sync_alarm(ctx) or_return
	return id, nil
}

@(private)
ensure_schedule_capacity :: proc(ctx: ^Context) -> Error {
	Count :: struct {
		count: i64,
	}
	row, _ := sql_query_one(ctx, Count, "SELECT COUNT(*) AS count FROM _rivet_schedule_events", allocator = context.temp_allocator) or_return
	maximum := ctx.instance.definition.options.max_schedules
	if row.count >= i64(maximum) {
		return Remote_Error{status = 400, group = "schedule", code = "max_schedules_exceeded", message = fmt.aprintf("Actor has reached its limit of %d pending schedules.", maximum, allocator = context.temp_allocator)}
	}
	return nil
}

@(private)
load_recurring :: proc(ctx: ^Context, name: string) -> (row: Schedule_Row, found: bool, err: Error) {
	return sql_query_one(ctx, Schedule_Row, "SELECT " + SCHEDULE_COLUMNS + " FROM _rivet_schedule_events WHERE event_id = ? AND kind != ?", cron_id(name), i64(KIND_AT), allocator = context.temp_allocator)
}

@(private)
upsert_recurring :: proc(ctx: ^Context, name: string, exists: bool, trigger_at: i64, action: string, args: []byte, kind: i64, expression: Sql_Value, timezone: Sql_Value, interval_ms: Sql_Value, max_history: int) -> Error {
	sync.recursive_mutex_lock(&ctx.instance.db_mutex)
	defer sync.recursive_mutex_unlock(&ctx.instance.db_mutex)
	if !exists {
		ensure_schedule_capacity(ctx) or_return
	}
	id := cron_id(name)
	statements := []Statement {
		{
			sql = "INSERT INTO _rivet_schedule_events (" + SCHEDULE_COLUMNS + ") VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?) ON CONFLICT(event_id) DO UPDATE SET trigger_at = excluded.trigger_at, action = excluded.action, args = excluded.args, kind = excluded.kind, cron_expression = excluded.cron_expression, timezone = excluded.timezone, interval_ms = excluded.interval_ms, max_history = excluded.max_history",
			params = sql_params(id, trigger_at, action, args, kind, expression, timezone, interval_ms, i64(max_history)),
		},
		prune_history_statement(id, max_history),
	}
	_ = sql_batch(ctx, statements, context.temp_allocator) or_return
	return sync_alarm(ctx)
}

@(private)
prune_history_statement :: proc(id: string, max_history: int) -> Statement {
	return {
		sql = "DELETE FROM _rivet_schedule_history WHERE schedule_id = ? AND id NOT IN (SELECT id FROM _rivet_schedule_history WHERE schedule_id = ? ORDER BY fired_at DESC, id DESC LIMIT ?)",
		params = sql_params(id, id, i64(max_history)),
	}
}

@(private)
init_alarms :: proc(ctx: ^Context) -> Error {
	_ = sql_execute(ctx, "UPDATE _rivet_schedule_history SET finished_at = ?, result = 2, error_group = 'schedule', error_code = 'interrupted', error_message = 'Scheduled action was interrupted before completion.', error_metadata = NULL WHERE result = 0", now_ms(), allocator = context.temp_allocator) or_return
	load_run_wake_at(ctx) or_return
	return sync_alarm(ctx, force = true)
}

@(private)
RUN_WAKE_AT_KEY :: "run_wake_at"
@(private)
RUN_WAKE_AT_VERSION :: u16(1)

set_run_wake_at :: proc(ctx: ^Context, wake_at: Maybe(i64)) -> Error {
	sync.recursive_mutex_lock(&ctx.instance.db_mutex)
	defer sync.recursive_mutex_unlock(&ctx.instance.db_mutex)
	persist_run_wake_at(ctx, wake_at) or_return
	return sync_alarm(ctx)
}

sleep_timeout :: proc(ctx: ^Context) -> time.Duration {
	return time.Duration(ctx.instance.definition.options.sleep_timeout_ms) * time.Millisecond
}

@(private)
load_run_wake_at :: proc(ctx: ^Context) -> Error {
	row, found := sql_query_one(ctx, Meta_Row, "SELECT value FROM _rivet_meta WHERE key = '" + RUN_WAKE_AT_KEY + "'", allocator = context.temp_allocator) or_return
	wake_at: i64
	if found && len(row.value) == 11 && row.value[2] == 1 {
		if version, _ := endian.get_u16(row.value[:2], .Little); version == RUN_WAKE_AT_VERSION {
			wake_at, _ = endian.get_i64(row.value[3:], .Little)
		}
	}
	instance := ctx.instance
	sync.mutex_lock(&instance.envoy.mutex)
	instance.run_wake_at = wake_at
	sync.mutex_unlock(&instance.envoy.mutex)
	return nil
}

@(private)
persist_run_wake_at :: proc(ctx: ^Context, wake_at: Maybe(i64)) -> Error {
	value, has_value := wake_at.?
	payload := make([]byte, 11 if has_value else 3, context.temp_allocator)
	endian.put_u16(payload[:2], .Little, RUN_WAKE_AT_VERSION)
	if has_value {
		payload[2] = 1
		endian.put_i64(payload[3:], .Little, value)
	}
	_ = sql_execute(ctx, "INSERT INTO _rivet_meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", RUN_WAKE_AT_KEY, payload, allocator = context.temp_allocator) or_return
	instance := ctx.instance
	sync.mutex_lock(&instance.envoy.mutex)
	instance.run_wake_at = value if has_value else 0
	sync.mutex_unlock(&instance.envoy.mutex)
	return nil
}

@(private)
consume_run_wake :: proc(instance: ^Instance) {
	if phase_of(instance) != .Running {
		return
	}
	ctx := instance.ctx
	sync.recursive_mutex_lock(&instance.db_mutex)
	sync.mutex_lock(&instance.envoy.mutex)
	wake_at := instance.run_wake_at
	sync.mutex_unlock(&instance.envoy.mutex)
	if wake_at == 0 || wake_at > now_ms() {
		sync.recursive_mutex_unlock(&instance.db_mutex)
		return
	}
	err := persist_run_wake_at(&ctx, nil)
	sync.recursive_mutex_unlock(&instance.db_mutex)
	if err != nil {
		log.errorf("rivet: %s %s failed to clear run wake: %s", ctx.name, ctx.actor_id, error_string(err))
		return
	}
	start_run_handler(instance)
}

@(private)
sync_alarm :: proc(ctx: ^Context, force := false) -> Error {
	Next :: struct {
		next: Maybe(i64),
	}
	instance := ctx.instance
	sync.recursive_mutex_lock(&instance.db_mutex)
	defer sync.recursive_mutex_unlock(&instance.db_mutex)
	row, _ := sql_query_one(ctx, Next, "SELECT MIN(trigger_at) AS next FROM _rivet_schedule_events", allocator = context.temp_allocator) or_return
	next, has_next := row.next.?
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	if wake_at := instance.run_wake_at; wake_at > 0 && (!has_next || wake_at < next) {
		next, has_next = wake_at, true
		row.next = wake_at
	}
	instance.alarm_at = next if has_next else 0
	if instance.phase == .Running {
		instance.alarm_posted = false
	}
	pushed, has_pushed := instance.last_pushed_alarm.?
	changed := force || has_pushed != has_next || pushed != next
	if changed {
		instance.last_pushed_alarm = row.next
		instance.alarm_ever_pushed = true
		queue_event_locked(instance, protocol.Event_Actor_Set_Alarm{alarm_ts = row.next})
	}
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
	if changed {
		value: Sql_Value
		if has_next {
			value = next
		}
		_ = sql_execute(ctx, "UPDATE _rivet_runtime SET last_pushed_alarm = ? WHERE id = 1", value, allocator = context.temp_allocator) or_return
	}
	inspector_schedules_changed(instance)
	return nil
}

@(private)
clear_alarm :: proc(instance: ^Instance) {
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	if instance.alarm_ever_pushed {
		instance.last_pushed_alarm = nil
		queue_event_locked(instance, protocol.Event_Actor_Set_Alarm{alarm_ts = nil})
	}
	instance.alarm_at = 0
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
Due_Fire :: struct {
	row:        Schedule_Row,
	history_id: Maybe(i64),
	fire:       Scheduled_Fire,
}

@(private)
run_alarm :: proc(instance: ^Instance) {
	consume_run_wake(instance)
	run_due_schedules(instance)
}

@(private)
run_due_schedules :: proc(instance: ^Instance) {
	if phase_of(instance) != .Running {
		return
	}
	ctx := instance.ctx
	if err := fire_due(instance, &ctx); err != nil {
		log.errorf("rivet: %s %s schedule failed: %s", ctx.name, ctx.actor_id, error_string(err))
	}
	if err := sync_alarm(&ctx); err != nil {
		log.errorf("rivet: %s %s failed to sync alarm: %s", ctx.name, ctx.actor_id, error_string(err))
	}
}

@(private)
fire_due :: proc(instance: ^Instance, ctx: ^Context) -> Error {
	now := now_ms()
	rows := sql_query(ctx, Schedule_Row, "SELECT " + SCHEDULE_COLUMNS + " FROM _rivet_schedule_events WHERE trigger_at <= ? ORDER BY trigger_at, event_id", now) or_return
	if len(rows) == 0 {
		return nil
	}
	fires := make([dynamic]Due_Fire, 0, len(rows))
	claims := make([dynamic]Statement)
	one_shots := make([dynamic]Schedule_Row)
	for row in rows {
		if row.kind == KIND_AT {
			append(&one_shots, row)
		}
	}
	for start := 0; start < len(one_shots); start += CLAIM_BATCH {
		batch := one_shots[start:min(start + CLAIM_BATCH, len(one_shots))]
		builder := strings.builder_make()
		strings.write_string(&builder, "DELETE FROM _rivet_schedule_events WHERE kind = 0 AND (")
		params := make([]Sql_Value, len(batch) * 2)
		for row, index in batch {
			if index > 0 {
				strings.write_string(&builder, " OR ")
			}
			strings.write_string(&builder, "(event_id = ? AND trigger_at = ?)")
			params[index * 2] = row.event_id
			params[index * 2 + 1] = row.trigger_at
		}
		strings.write_string(&builder, ") RETURNING event_id")
		append(&claims, Statement{sql = strings.to_string(builder), params = params})
	}
	claimed := make(map[string]struct{})
	if len(claims) > 0 {
		results := sql_batch(ctx, claims[:]) or_return
		for result in results {
			for row in result.rows {
				if len(row) > 0 {
					if id, is_text := row[0].(string); is_text {
						claimed[id] = {}
					}
				}
			}
		}
	}
	for row in rows {
		if row.kind == KIND_AT {
			if row.event_id not_in claimed {
				continue
			}
			append(&fires, Due_Fire{row = row, fire = {kind = .At, id = row.event_id, scheduled_at = row.trigger_at, fired_at = now}})
			continue
		}
		next := next_trigger(row, now) or_continue
		name := strings.trim_prefix(row.event_id, CRON_ID_PREFIX)
		statements := make([dynamic]Statement)
		append(&statements, Statement{sql = "UPDATE _rivet_schedule_events SET trigger_at = ?, last_started_at = ? WHERE event_id = ?", params = sql_params(next, now, row.event_id)})
		if row.max_history > 0 {
			append(&statements, Statement{sql = "INSERT INTO _rivet_schedule_history (schedule_id, action, scheduled_at, fired_at, finished_at, result) VALUES (?, ?, ?, ?, NULL, 0)", params = sql_params(row.event_id, row.action, row.trigger_at, now)})
		}
		results := sql_batch(ctx, statements[:]) or_return
		fire := Due_Fire{row = row, fire = {kind = .Cron if row.kind == KIND_CRON else .Every, id = name, name = name, scheduled_at = row.trigger_at, fired_at = now}}
		if row.max_history > 0 && len(results) == 2 {
			fire.history_id = results[1].last_insert_row_id
			instance.history_inserts += 1
		}
		append(&fires, fire)
	}
	if len(fires) > 0 {
		_ = sync_alarm(ctx)
	}
	for &due in fires {
		if phase_of(instance) != .Running {
			break
		}
		dispatch_scheduled(instance, ctx, &due)
	}
	if instance.history_inserts >= HISTORY_PRUNE_EVERY {
		instance.history_inserts = 0
		_, _ = sql_execute(ctx, "DELETE FROM _rivet_schedule_history WHERE id NOT IN (SELECT id FROM _rivet_schedule_history ORDER BY fired_at DESC, id DESC LIMIT ?)", i64(MAX_ACTOR_HISTORY - HISTORY_PRUNE_EVERY))
	}
	return nil
}

@(private)
next_trigger :: proc(row: Schedule_Row, now: i64) -> (next: i64, ok: bool) {
	switch row.kind {
	case KIND_CRON:
		expression, has_expression := row.cron_expression.?
		if !has_expression {
			return 0, false
		}
		parsed, valid := cron.parse(expression)
		if !valid {
			return 0, false
		}
		zone, zone_err := cached_zone(row.timezone.? or_else "UTC")
		if zone_err != nil {
			return 0, false
		}
		return cron.next_after(&parsed, zone, now)
	case KIND_EVERY:
		interval, has_interval := row.interval_ms.?
		if !has_interval || interval <= 0 {
			return 0, false
		}
		return row.trigger_at + interval * ((now - row.trigger_at) / interval + 1), true
	}
	return 0, false
}

@(private)
dispatch_scheduled :: proc(instance: ^Instance, base: ^Context, due: ^Due_Fire) {
	ctx := base^
	ctx.scheduled = due.fire
	_, output_err, owned := invoke_action(instance, &ctx, due.row.action, due.row.args, nil)
	if !owned {
		output_err = Remote_Error{status = 408, group = "actor", code = "action_timed_out", message = "Action timed out"}
	}
	if output_err != nil {
		log.warnf("rivet: %s %s scheduled %s failed: %s", ctx.name, ctx.actor_id, due.row.action, error_string(output_err))
	}
	if due.row.kind == KIND_AT {
		return
	}
	remote: Remote_Error
	failed := output_err != nil
	if failed {
		remote = masked(as_remote(output_err))
		if remote.group == "actor" && remote.code == "action_not_found" {
			_, _ = sql_execute(&ctx, "DELETE FROM _rivet_schedule_events WHERE event_id = ? AND kind != ? AND action = ?", due.row.event_id, i64(KIND_AT), due.row.action)
		}
	}
	history_id, has_history := due.history_id.?
	if !has_history {
		return
	}
	metadata: Sql_Value
	group, code, message: Sql_Value
	if failed {
		group, code, message = remote.group, remote.code, remote.message
		if len(remote.metadata) > 0 {
			metadata = remote.metadata
		}
	}
	_, _ = sql_execute(&ctx, "UPDATE _rivet_schedule_history SET finished_at = ?, result = ?, error_group = ?, error_code = ?, error_message = ?, error_metadata = ? WHERE id = ? AND result = 0", now_ms(), i64(2 if failed else 1), group, code, message, metadata, history_id)
	_, _ = sql_execute(&ctx, prune_history_statement(due.row.event_id, int(due.row.max_history)).sql, due.row.event_id, due.row.event_id, due.row.max_history)
}
