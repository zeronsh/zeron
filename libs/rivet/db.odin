package rivet

import "base:intrinsics"
import "base:runtime"
import "core:encoding/endian"
import "core:reflect"
import "core:strings"
import "core:sync"
import "libs:rivet/protocol"

Sql_Value :: union {
	i64,
	f64,
	string,
	[]byte,
	bool,
}

Sql_Result :: struct {
	columns:            []string,
	rows:               [][]Sql_Value,
	changes:            i64,
	last_insert_row_id: Maybe(i64),
}

Statement :: struct {
	sql:    string,
	params: []Sql_Value,
}

sql_exec :: proc(ctx: ^Context, sql: string) -> Error {
	instance := ctx.instance
	sync.recursive_mutex_lock(&instance.db_mutex)
	defer sync.recursive_mutex_unlock(&instance.db_mutex)
	request := protocol.To_Rivet_Sqlite_Exec_Request {
		data = {namespace_id = instance.envoy.config.namespace, actor_id = instance.ctx.actor_id, generation = u64(instance.ctx.generation), sql = sql},
	}
	message := protocol.To_Rivet(request)
	response := round_trip(instance.envoy, &message, &(&message.(protocol.To_Rivet_Sqlite_Exec_Request)).request_id) or_return
	result, ok := response.(protocol.To_Envoy_Sqlite_Exec_Response)
	if !ok {
		return .Decode_Failed
	}
	if failure, failed := result.data.(protocol.Sqlite_Error_Response); failed {
		return sql_error(failure)
	}
	return nil
}

sql_execute :: proc(ctx: ^Context, sql: string, params: ..Sql_Value, allocator := context.allocator) -> (result: Sql_Result, err: Error) {
	instance := ctx.instance
	sync.recursive_mutex_lock(&instance.db_mutex)
	defer sync.recursive_mutex_unlock(&instance.db_mutex)
	request := protocol.To_Rivet_Sqlite_Execute_Request {
		data = {namespace_id = instance.envoy.config.namespace, actor_id = instance.ctx.actor_id, generation = u64(instance.ctx.generation), sql = sql},
	}
	if len(params) > 0 {
		request.data.params = to_sqlite_values(params)
	}
	message := protocol.To_Rivet(request)
	response := round_trip(instance.envoy, &message, &(&message.(protocol.To_Rivet_Sqlite_Execute_Request)).request_id) or_return
	wrapped, ok := response.(protocol.To_Envoy_Sqlite_Execute_Response)
	if !ok {
		return {}, .Decode_Failed
	}
	switch value in wrapped.data {
	case protocol.Sqlite_Execute_Ok:
		return from_execute_result(value.result, allocator), nil
	case protocol.Sqlite_Error_Response:
		return {}, sql_error(value)
	}
	return {}, .Decode_Failed
}

sql_query :: proc(ctx: ^Context, $T: typeid, sql: string, params: ..Sql_Value, allocator := context.allocator) -> (rows: []T, err: Error) where intrinsics.type_is_struct(T) {
	result := sql_execute(ctx, sql, ..params, allocator = allocator) or_return
	return rows_as(T, result, allocator)
}

sql_query_one :: proc(ctx: ^Context, $T: typeid, sql: string, params: ..Sql_Value, allocator := context.allocator) -> (row: T, found: bool, err: Error) where intrinsics.type_is_struct(T) {
	rows := sql_query(ctx, T, sql, ..params, allocator = allocator) or_return
	if len(rows) == 0 {
		return {}, false, nil
	}
	return rows[0], true, nil
}

sql_batch :: proc(ctx: ^Context, statements: []Statement, allocator := context.allocator) -> (results: []Sql_Result, err: Error) {
	instance := ctx.instance
	sync.recursive_mutex_lock(&instance.db_mutex)
	defer sync.recursive_mutex_unlock(&instance.db_mutex)
	batch := make([]protocol.Sqlite_Batch_Statement, len(statements), context.temp_allocator)
	for statement, index in statements {
		batch[index].sql = statement.sql
		if len(statement.params) > 0 {
			batch[index].params = to_sqlite_values(statement.params)
		}
	}
	request := protocol.To_Rivet_Sqlite_Execute_Batch_Request {
		data = {namespace_id = instance.envoy.config.namespace, actor_id = instance.ctx.actor_id, generation = u64(instance.ctx.generation), statements = batch},
	}
	message := protocol.To_Rivet(request)
	response := round_trip(instance.envoy, &message, &(&message.(protocol.To_Rivet_Sqlite_Execute_Batch_Request)).request_id) or_return
	wrapped, ok := response.(protocol.To_Envoy_Sqlite_Execute_Batch_Response)
	if !ok {
		return nil, .Decode_Failed
	}
	switch value in wrapped.data {
	case protocol.Sqlite_Execute_Batch_Ok:
		results = make([]Sql_Result, len(value.results), allocator)
		for item, index in value.results {
			results[index] = from_execute_result(item, allocator)
		}
		return results, nil
	case protocol.Sqlite_Error_Response:
		return nil, sql_error(value)
	}
	return nil, .Decode_Failed
}

sql_transaction :: proc(ctx: ^Context, body: proc(ctx: ^Context, data: $Data) -> Error, data: Data) -> Error {
	instance := ctx.instance
	sync.recursive_mutex_lock(&instance.db_mutex)
	defer sync.recursive_mutex_unlock(&instance.db_mutex)
	depth := instance.transaction_depth
	instance.transaction_depth += 1
	defer instance.transaction_depth -= 1
	savepoint := strings.concatenate({"rivet_tx_", digits(depth)}, context.temp_allocator)
	if depth == 0 {
		sql_exec(ctx, "BEGIN IMMEDIATE") or_return
	} else {
		sql_exec(ctx, strings.concatenate({"SAVEPOINT ", savepoint}, context.temp_allocator)) or_return
	}
	if err := body(ctx, data); err != nil {
		if depth == 0 {
			_ = sql_exec(ctx, "ROLLBACK")
		} else {
			_ = sql_exec(ctx, strings.concatenate({"ROLLBACK TO ", savepoint, "; RELEASE ", savepoint}, context.temp_allocator))
		}
		return err
	}
	if depth == 0 {
		if err := sql_exec(ctx, "COMMIT"); err != nil {
			_ = sql_exec(ctx, "ROLLBACK")
			return err
		}
		return nil
	}
	return sql_exec(ctx, strings.concatenate({"RELEASE ", savepoint}, context.temp_allocator))
}

rows_as :: proc($T: typeid, result: Sql_Result, allocator := context.allocator) -> (rows: []T, err: Error) where intrinsics.type_is_struct(T) {
	rows = make([]T, len(result.rows), allocator)
	fields := reflect.struct_fields_zipped(T)
	targets := make([]int, len(result.columns), context.temp_allocator)
	for column, column_index in result.columns {
		targets[column_index] = -1
		for field, field_index in fields {
			name := string(reflect.struct_tag_get(field.tag, "sql"))
			if name == "" {
				name = field.name
			}
			if name == column {
				targets[column_index] = field_index
				break
			}
		}
	}
	for row, row_index in result.rows {
		for value, column_index in row {
			field_index := targets[column_index]
			if field_index < 0 {
				continue
			}
			field := fields[field_index]
			target := any{rawptr(uintptr(&rows[row_index]) + field.offset), field.type.id}
			if !assign_sql_value(target, value, allocator) {
				return nil, Remote_Error{status = 500, group = "sqlite", code = "type_mismatch", message = strings.concatenate({"column ", result.columns[column_index], " does not fit field ", field.name}, context.temp_allocator)}
			}
		}
	}
	return rows, nil
}

@(private)
digits :: proc(value: int) -> string {
	buffer := make([]byte, 20, context.temp_allocator)
	index := len(buffer)
	remaining := value
	for {
		index -= 1
		buffer[index] = byte('0' + remaining % 10)
		remaining /= 10
		if remaining == 0 {
			break
		}
	}
	return string(buffer[index:])
}

@(private)
sql_error :: proc(response: protocol.Sqlite_Error_Response) -> Error {
	return Remote_Error{status = 500, group = response.group, code = response.code, message = response.message}
}

@(private)
to_sqlite_values :: proc(values: []Sql_Value) -> []protocol.Sqlite_Value {
	bound := make([]protocol.Sqlite_Value, len(values), context.temp_allocator)
	for value, index in values {
		bound[index] = to_sqlite_value(value)
	}
	return bound
}

@(private)
to_sqlite_value :: proc(value: Sql_Value) -> protocol.Sqlite_Value {
	switch variant in value {
	case i64:
		return protocol.Sqlite_Value_Integer{value = variant}
	case bool:
		return protocol.Sqlite_Value_Integer{value = 1 if variant else 0}
	case f64:
		bits: [8]byte
		endian.put_f64(bits[:], .Big, variant)
		return protocol.Sqlite_Value_Float{value = bits}
	case string:
		return protocol.Sqlite_Value_Text{value = variant}
	case []byte:
		return protocol.Sqlite_Value_Blob{value = variant}
	}
	return protocol.Sqlite_Value_Null{}
}

@(private)
from_sqlite_value :: proc(value: protocol.Sqlite_Value, allocator: runtime.Allocator) -> Sql_Value {
	switch variant in value {
	case protocol.Sqlite_Value_Null:
		return nil
	case protocol.Sqlite_Value_Integer:
		return variant.value
	case protocol.Sqlite_Value_Float:
		bits := variant.value
		decoded, _ := endian.get_f64(bits[:], .Big)
		return decoded
	case protocol.Sqlite_Value_Text:
		return strings.clone(variant.value, allocator)
	case protocol.Sqlite_Value_Blob:
		return slice_clone(variant.value, allocator)
	}
	return nil
}

@(private)
from_execute_result :: proc(result: protocol.Sqlite_Execute_Result, allocator: runtime.Allocator) -> Sql_Result {
	columns := make([]string, len(result.columns), allocator)
	for column, index in result.columns {
		columns[index] = strings.clone(column, allocator)
	}
	rows := make([][]Sql_Value, len(result.rows), allocator)
	for row, row_index in result.rows {
		values := make([]Sql_Value, len(row), allocator)
		for value, index in row {
			values[index] = from_sqlite_value(value, allocator)
		}
		rows[row_index] = values
	}
	return {columns = columns, rows = rows, changes = result.changes, last_insert_row_id = result.last_insert_row_id}
}

@(private)
assign_sql_value :: proc(target: any, value: Sql_Value, allocator: runtime.Allocator) -> bool {
	info := runtime.type_info_base(type_info_of(target.id))
	if maybe, is_maybe := info.variant.(^runtime.Type_Info_Union); is_maybe && len(maybe.variants) == 1 {
		if value == nil {
			return true
		}
		inner := any{target.data, maybe.variants[0].id}
		if !assign_sql_value(inner, value, allocator) {
			return false
		}
		reflect.set_union_variant_typeid(target, maybe.variants[0].id)
		return true
	}
	switch variant in value {
	case nil:
		return true
	case i64:
		if reflect.is_boolean(info) {
			(^bool)(target.data)^ = variant != 0
			return true
		}
		if reflect.is_integer(info) {
			return set_integer(target, variant)
		}
		if reflect.is_float(info) {
			return set_float(target, f64(variant))
		}
	case bool:
		if reflect.is_boolean(info) {
			(^bool)(target.data)^ = variant
			return true
		}
	case f64:
		if reflect.is_float(info) {
			return set_float(target, variant)
		}
	case string:
		if reflect.is_string(info) {
			(^string)(target.data)^ = strings.clone(variant, allocator)
			return true
		}
	case []byte:
		if reflect.is_slice(info) {
			(^[]byte)(target.data)^ = slice_clone(variant, allocator)
			return true
		}
		if reflect.is_string(info) {
			(^string)(target.data)^ = strings.clone(string(variant), allocator)
			return true
		}
	}
	return false
}

@(private)
set_integer :: proc(target: any, value: i64) -> bool {
	switch reflect.size_of_typeid(target.id) {
	case 1:
		(^i8)(target.data)^ = i8(value)
	case 2:
		(^i16)(target.data)^ = i16(value)
	case 4:
		(^i32)(target.data)^ = i32(value)
	case 8:
		(^i64)(target.data)^ = value
	case:
		return false
	}
	return true
}

@(private)
set_float :: proc(target: any, value: f64) -> bool {
	switch reflect.size_of_typeid(target.id) {
	case 4:
		(^f32)(target.data)^ = f32(value)
	case 8:
		(^f64)(target.data)^ = value
	case:
		return false
	}
	return true
}
