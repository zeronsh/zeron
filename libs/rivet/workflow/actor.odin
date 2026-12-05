package workflow

import "base:runtime"
import "core:strings"
import "core:time"
import "libs:rivet"

@(private)
SQL_BATCH_ROWS :: 128
@(private)
SQL_BATCH_BYTES :: 512 * 1024

Actor_Driver :: struct {
	task: ^rivet.Task,
}

run :: proc(task: ^rivet.Task, body: Body, options := Options{}) {
	state := Actor_Driver{task = task}
	driver := actor_driver(&state)
	run_live(&driver, body, options)
}

handler :: proc($body: Body) -> proc(task: ^rivet.Task) {
	return proc(task: ^rivet.Task) {
		run(task, body)
	}
}

actor_driver :: proc(state: ^Actor_Driver) -> Driver {
	return {
		data = state,
		ctx = &state.task.ctx,
		workflow_id = state.task.ctx.actor_id,
		load = actor_load,
		write = actor_write,
		remove = actor_remove,
		set_wake_at = actor_set_wake_at,
		now = actor_now,
		wait_until = actor_wait_until,
		aborted = actor_aborted,
		spawn = actor_spawn,
	}
}

@(private)
actor_ctx :: proc(data: rawptr) -> ^rivet.Context {
	return &(^Actor_Driver)(data).task.ctx
}

@(private)
actor_load :: proc(data: rawptr, allocator: runtime.Allocator) -> ([]Row, rivet.Error) {
	Kv_Row :: struct {
		key:   []byte,
		value: []byte,
	}
	lower := STORAGE_PREFIX
	upper := STORAGE_PREFIX
	upper[1] += 1
	stored, err := rivet.sql_query(actor_ctx(data), Kv_Row, "SELECT key, value FROM _rivet_wf_kv WHERE key >= ? AND key < ? ORDER BY key ASC", lower[:], upper[:], allocator = allocator)
	if err != nil {
		return nil, err
	}
	rows := make([dynamic]Row, 0, len(stored), allocator)
	for row in stored {
		if len(row.key) > len(STORAGE_PREFIX) {
			append(&rows, Row{key = row.key[len(STORAGE_PREFIX):], value = row.value})
		}
	}
	return rows[:], nil
}

@(private)
actor_write :: proc(data: rawptr, rows: []Row) -> rivet.Error {
	statements := make([dynamic]rivet.Statement, context.temp_allocator)
	start := 0
	bytes := 0
	for row, index in rows {
		size := len(STORAGE_PREFIX) + len(row.key) + len(row.value)
		if index > start && (index - start >= SQL_BATCH_ROWS || bytes + size > SQL_BATCH_BYTES) {
			append(&statements, upsert_statement(rows[start:index]))
			start = index
			bytes = 0
		}
		bytes += size
	}
	if start < len(rows) {
		append(&statements, upsert_statement(rows[start:]))
	}
	ctx := actor_ctx(data)
	if len(statements) == 1 {
		statement := statements[0]
		_, err := rivet.sql_execute(ctx, statement.sql, ..statement.params, allocator = context.temp_allocator)
		return err
	}
	return rivet.sql_transaction(ctx, proc(ctx: ^rivet.Context, statements: []rivet.Statement) -> rivet.Error {
		for statement in statements {
			rivet.sql_execute(ctx, statement.sql, ..statement.params, allocator = context.temp_allocator) or_return
		}
		return nil
	}, statements[:])
}

@(private)
upsert_statement :: proc(rows: []Row) -> rivet.Statement {
	builder := strings.builder_make(context.temp_allocator)
	strings.write_string(&builder, "INSERT INTO _rivet_wf_kv (key, value) VALUES ")
	params := make([]rivet.Sql_Value, len(rows) * 2, context.temp_allocator)
	for row, index in rows {
		if index > 0 {
			strings.write_string(&builder, ", ")
		}
		strings.write_string(&builder, "(?, ?)")
		params[index * 2] = prefixed(row.key)
		params[index * 2 + 1] = row.value
	}
	strings.write_string(&builder, " ON CONFLICT(key) DO UPDATE SET value = excluded.value")
	return {sql = strings.to_string(builder), params = params}
}

@(private)
actor_remove :: proc(data: rawptr, removal: Removal) -> rivet.Error {
	statements := make([dynamic]rivet.Statement, context.temp_allocator)
	for start := 0; start < len(removal.keys); start += SQL_BATCH_ROWS {
		chunk := removal.keys[start:min(start + SQL_BATCH_ROWS, len(removal.keys))]
		builder := strings.builder_make(context.temp_allocator)
		strings.write_string(&builder, "DELETE FROM _rivet_wf_kv WHERE key IN (")
		params := make([]rivet.Sql_Value, len(chunk), context.temp_allocator)
		for key, index in chunk {
			if index > 0 {
				strings.write_string(&builder, ", ")
			}
			strings.write_byte(&builder, '?')
			params[index] = prefixed(key)
		}
		strings.write_byte(&builder, ')')
		append(&statements, rivet.Statement{sql = strings.to_string(builder), params = params})
	}
	for range in removal.ranges {
		params := make([]rivet.Sql_Value, 2, context.temp_allocator)
		params[0] = prefixed(range.start)
		params[1] = prefixed(range.end)
		append(&statements, rivet.Statement{sql = "DELETE FROM _rivet_wf_kv WHERE key >= ? AND key < ?", params = params})
	}
	if len(statements) == 0 {
		return nil
	}
	_, err := rivet.sql_batch(actor_ctx(data), statements[:], context.temp_allocator)
	return err
}

@(private)
prefixed :: proc(key: []byte) -> rivet.Sql_Value {
	prefix := STORAGE_PREFIX
	full := make([]byte, len(prefix) + len(key), context.temp_allocator)
	copy(full, prefix[:])
	copy(full[len(prefix):], key)
	return full
}

@(private)
actor_set_wake_at :: proc(data: rawptr, wake_at: Maybe(i64)) -> rivet.Error {
	return rivet.set_run_wake_at(actor_ctx(data), wake_at)
}

@(private)
actor_now :: proc(data: rawptr) -> i64 {
	return wall_ms()
}

@(private)
actor_wait_until :: proc(data: rawptr, deadline: i64, release: bool) -> Wait_Result {
	task := (^Actor_Driver)(data).task
	remaining := deadline - wall_ms()
	if remaining <= 0 {
		return .Aborted if rivet.task_aborted(task) else .Elapsed
	}
	if release && time.Duration(remaining) * time.Millisecond > rivet.sleep_timeout(&task.ctx) {
		return .Released
	}
	return .Elapsed if rivet.task_wait(task, time.Duration(remaining) * time.Millisecond) else .Aborted
}

@(private)
actor_aborted :: proc(data: rawptr) -> bool {
	return rivet.task_aborted((^Actor_Driver)(data).task)
}

@(private)
actor_spawn :: proc(data: rawptr, job: Job) -> bool {
	return rivet.spawn(actor_ctx(data), proc(task: ^rivet.Task, job: Job) {
		job.run(&task.ctx, job.arg)
	}, job, .Keep_Awake)
}
