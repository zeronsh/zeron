package counter

import "libs:rivet"

Vars :: struct {}

Count_Row :: struct {
	count: i64,
}

register :: proc(registry: ^rivet.Registry) {
	definition := rivet.register(registry, actor, Vars, {on_migrate = migrate}, {display_name = "Counter", icon = "calculator"})
	rivet.implement(definition, increment, on_increment)
	rivet.implement(definition, get_count, on_get_count)
	rivet.implement(definition, reset, on_reset)
}

migrate :: proc(ctx: ^rivet.Context, is_new: bool) -> rivet.Error {
	rivet.sql_exec(ctx, "CREATE TABLE IF NOT EXISTS counter (id INTEGER PRIMARY KEY CHECK (id = 1), count INTEGER NOT NULL)") or_return
	_ = rivet.sql_execute(ctx, "INSERT OR IGNORE INTO counter (id, count) VALUES (1, 0)") or_return
	return nil
}

on_increment :: proc(ctx: ^rivet.Context, vars: ^Vars, args: Increment) -> (i64, rivet.Error) {
	return set_count(ctx, "UPDATE counter SET count = count + ? WHERE id = 1 RETURNING count", args.amount)
}

on_get_count :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (count: i64, err: rivet.Error) {
	row, _ := rivet.sql_query_one(ctx, Count_Row, "SELECT count FROM counter WHERE id = 1") or_return
	return row.count, nil
}

on_reset :: proc(ctx: ^rivet.Context, vars: ^Vars, args: rivet.None) -> (i64, rivet.Error) {
	return set_count(ctx, "UPDATE counter SET count = 0 WHERE id = 1 RETURNING count")
}

set_count :: proc(ctx: ^rivet.Context, sql: string, params: ..rivet.Sql_Value) -> (count: i64, err: rivet.Error) {
	row, _ := rivet.sql_query_one(ctx, Count_Row, sql, ..params) or_return
	rivet.broadcast(ctx, count_changed, {count = row.count}) or_return
	return row.count, nil
}
