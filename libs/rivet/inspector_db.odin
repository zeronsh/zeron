package rivet

import "core:encoding/cbor"
import "core:encoding/endian"
import "core:encoding/json"
import "core:fmt"
import "core:math"
import "core:slice"
import "core:strconv"
import "core:strings"

@(private)
CBOR_FALSE_BYTE :: u8(0xF4)
@(private)
CBOR_TRUE_BYTE :: u8(0xF5)
@(private)
CBOR_NULL_BYTE :: u8(0xF6)

@(private)
inspector_database_schema :: proc(ctx: ^Context, allocator := context.allocator) -> (schema: []byte, err: Error) {
	Table_Row :: struct {
		name: string,
		kind: string `sql:"type"`,
	}
	tables := sql_query(ctx, Table_Row, "SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '__drizzle_%' ORDER BY name", allocator = context.temp_allocator) or_return
	results: []Sql_Result
	if len(tables) > 0 {
		statements := make([]Statement, len(tables) * 3, context.temp_allocator)
		for table, index in tables {
			quoted := inspector_quote_identifier(table.name)
			statements[index * 3] = {sql = strings.concatenate({"PRAGMA table_info(", quoted, ")"}, context.temp_allocator)}
			statements[index * 3 + 1] = {sql = strings.concatenate({"PRAGMA foreign_key_list(", quoted, ")"}, context.temp_allocator)}
			statements[index * 3 + 2] = {sql = strings.concatenate({"SELECT COUNT(*) AS count FROM ", quoted}, context.temp_allocator)}
		}
		results = sql_batch(ctx, statements, context.temp_allocator) or_return
		if len(results) != len(statements) {
			return nil, .Decode_Failed
		}
	}
	buffer := make([dynamic]byte, 0, 256, allocator)
	write_cbor_header(&buffer, 5, 1)
	write_cbor_text(&buffer, "tables")
	write_cbor_header(&buffer, 4, u64(len(tables)))
	for table, index in tables {
		write_cbor_header(&buffer, 5, 4)
		write_cbor_text(&buffer, "table")
		write_cbor_header(&buffer, 5, 3)
		write_cbor_text(&buffer, "schema")
		write_cbor_text(&buffer, "main")
		write_cbor_text(&buffer, "name")
		write_cbor_text(&buffer, table.name)
		write_cbor_text(&buffer, "type")
		write_cbor_text(&buffer, table.kind if table.kind != "" else "table")
		write_cbor_text(&buffer, "columns")
		inspector_write_cbor_rows(&buffer, results[index * 3])
		write_cbor_text(&buffer, "foreignKeys")
		inspector_write_cbor_rows(&buffer, results[index * 3 + 1])
		write_cbor_text(&buffer, "records")
		records: u64
		if counted := results[index * 3 + 2]; len(counted.rows) > 0 && len(counted.rows[0]) > 0 {
			if count, is_integer := counted.rows[0][0].(i64); is_integer && count > 0 {
				records = u64(count)
			}
		}
		write_cbor_header(&buffer, 0, records)
	}
	return buffer[:], nil
}

@(private)
inspector_database_rows :: proc(ctx: ^Context, table: string, limit: u32, offset: u32, allocator := context.allocator) -> (rows: []byte, err: Error) {
	sql := strings.concatenate({"SELECT * FROM ", inspector_quote_identifier(table), " LIMIT ? OFFSET ?"}, context.temp_allocator)
	result := sql_execute(ctx, sql, i64(min(limit, INSPECTOR_MAX_ROW_LIMIT)), i64(offset), allocator = context.temp_allocator) or_return
	buffer := make([dynamic]byte, 0, 256, allocator)
	inspector_write_cbor_rows(&buffer, result)
	return buffer[:], nil
}

@(private)
inspector_database_execute :: proc(ctx: ^Context, sql: string, args: json.Array, properties: json.Value, allocator := context.allocator) -> (rows: []byte, err: Error) {
	if strings.trim_space(sql) == "" {
		return nil, inspector_invalid_inspector_request("sql", "must be non-empty")
	}
	if len(args) > 0 && properties != nil {
		return nil, inspector_invalid_inspector_request("parameters", "use either args or properties, not both")
	}
	params: []Sql_Value
	if properties != nil {
		params = inspector_bind_params(sql, properties) or_return
	} else if len(args) > 0 {
		params = inspector_bind_params(sql, args) or_return
	}
	result := sql_execute(ctx, sql, ..params, allocator = context.temp_allocator) or_return
	buffer := make([dynamic]byte, 0, 256, allocator)
	inspector_write_cbor_rows(&buffer, result)
	return buffer[:], nil
}

@(private)
inspector_bind_params :: proc(sql: string, value: json.Value) -> (params: []Sql_Value, err: Error) {
	#partial switch variant in value {
	case json.Null:
		return nil, nil
	case json.Array:
		params = make([]Sql_Value, len(variant), context.temp_allocator)
		for item, index in variant {
			params[index] = inspector_bind_value(item) or_return
		}
		return params, nil
	case json.Object:
		names := inspector_named_parameters(sql)
		if len(names) == 0 {
			keys := make([]string, len(variant), context.temp_allocator)
			index := 0
			for key in variant {
				keys[index] = key
				index += 1
			}
			slice.sort(keys)
			params = make([]Sql_Value, len(keys), context.temp_allocator)
			for key, position in keys {
				params[position] = inspector_bind_value(variant[key]) or_return
			}
			return params, nil
		}
		params = make([]Sql_Value, len(names), context.temp_allocator)
		for name, position in names {
			found, has := inspector_named_binding(variant, name)
			if !has {
				return nil, inspector_invalid_bind(name, "missing parameter")
			}
			params[position] = inspector_bind_value(found) or_return
		}
		return params, nil
	}
	return nil, inspector_invalid_bind("params", fmt.tprintf("expected array or object, got %s", inspector_json_type_name(value)))
}

@(private = "file")
inspector_bind_value :: proc(value: json.Value) -> (bound: Sql_Value, err: Error) {
	#partial switch variant in value {
	case json.Null:
		return nil, nil
	case json.Boolean:
		return i64(1) if variant else i64(0), nil
	case json.Integer:
		return i64(variant), nil
	case json.Float:
		return f64(variant), nil
	case json.String:
		return string(variant), nil
	}
	return nil, inspector_invalid_bind("value", fmt.tprintf("unsupported type %s", inspector_json_type_name(value)))
}

@(private = "file")
inspector_named_binding :: proc(object: json.Object, name: string) -> (value: json.Value, found: bool) {
	if direct, has := object[name]; has {
		return direct, true
	}
	bare_name := name[1:]
	if plain, has := object[bare_name]; has {
		return plain, true
	}
	for prefix in ([]string{":", "@", "$"}) {
		if prefixed, has := object[strings.concatenate({prefix, bare_name}, context.temp_allocator)]; has {
			return prefixed, true
		}
	}
	return nil, false
}

@(private)
inspector_named_parameters :: proc(sql: string) -> []string {
	names := make([dynamic]string, context.temp_allocator)
	index := 0
	for index < len(sql) {
		character := sql[index]
		if character != ':' && character != '@' && character != '$' {
			index += 1
			continue
		}
		start := index
		index += 1
		if index >= len(sql) || !inspector_parameter_start(sql[index]) {
			continue
		}
		index += 1
		for index < len(sql) && (inspector_parameter_start(sql[index]) || (sql[index] >= '0' && sql[index] <= '9')) {
			index += 1
		}
		name := sql[start:index]
		if !slice.contains(names[:], name) {
			append(&names, name)
		}
	}
	return names[:]
}

@(private = "file")
inspector_parameter_start :: proc(character: u8) -> bool {
	return character == '_' || (character >= 'a' && character <= 'z') || (character >= 'A' && character <= 'Z')
}

@(private = "file")
inspector_json_type_name :: proc(value: json.Value) -> string {
	switch _ in value {
	case json.Null:
		return "null"
	case json.Boolean:
		return "boolean"
	case json.Integer, json.Float:
		return "number"
	case json.String:
		return "string"
	case json.Array:
		return "array"
	case json.Object:
		return "object"
	}
	return "null"
}

@(private = "file")
inspector_invalid_bind :: proc(name, reason: string) -> Error {
	return Remote_Error{status = 500, group = "sqlite", code = "invalid_bind_parameter", message = fmt.tprintf("Invalid SQLite bind parameter %s: %s", name, reason)}
}

@(private = "file")
inspector_invalid_inspector_request :: proc(field, reason: string) -> Error {
	return Remote_Error{status = 400, group = "inspector", code = "invalid_request", message = fmt.tprintf("Invalid inspector request %s: %s", field, reason)}
}

@(private)
inspector_quote_identifier :: proc(identifier: string) -> string {
	escaped, _ := strings.replace_all(identifier, `"`, `""`, context.temp_allocator)
	return strings.concatenate({`"`, escaped, `"`}, context.temp_allocator)
}

@(private)
inspector_write_cbor_rows :: proc(buffer: ^[dynamic]byte, result: Sql_Result) {
	names := make([dynamic]string, 0, len(result.columns), context.temp_allocator)
	sources := make([dynamic]int, 0, len(result.columns), context.temp_allocator)
	for column, index in result.columns {
		position, found := slice.linear_search(names[:], column)
		if found {
			sources[position] = index
		} else {
			append(&names, column)
			append(&sources, index)
		}
	}
	write_cbor_header(buffer, 4, u64(len(result.rows)))
	for row in result.rows {
		write_cbor_header(buffer, 5, u64(len(names)))
		for name, position in names {
			write_cbor_text(buffer, name)
			source := sources[position]
			inspector_write_cbor_sql(buffer, row[source] if source < len(row) else nil)
		}
	}
}

@(private)
inspector_write_cbor_sql :: proc(buffer: ^[dynamic]byte, value: Sql_Value) {
	switch variant in value {
	case nil:
		append(buffer, CBOR_NULL_BYTE)
	case i64:
		if variant >= 0 {
			write_cbor_header(buffer, 0, u64(variant))
		} else {
			write_cbor_header(buffer, 1, u64(-(variant + 1)))
		}
	case f64:
		bits: [8]byte
		endian.put_f64(bits[:], .Big, variant)
		append(buffer, 0xFB)
		append(buffer, ..bits[:])
	case string:
		write_cbor_text(buffer, variant)
	case []byte:
		write_cbor_header(buffer, 4, u64(len(variant)))
		for item in variant {
			write_cbor_header(buffer, 0, u64(item))
		}
	case bool:
		append(buffer, CBOR_TRUE_BYTE if variant else CBOR_FALSE_BYTE)
	}
}

@(private)
inspector_json_from_cbor :: proc(data: []byte, allocator := context.allocator) -> (text: string, ok: bool) {
	if len(data) == 0 {
		return "null", true
	}
	value, decode_err := cbor.decode(string(data), allocator = context.temp_allocator)
	if decode_err != nil {
		return "", false
	}
	builder := strings.builder_make(allocator)
	if !inspector_write_json(&builder, value) {
		strings.builder_destroy(&builder)
		return "", false
	}
	return strings.to_string(builder), true
}

@(private)
inspector_write_json_or_null :: proc(builder: ^strings.Builder, data: []byte) {
	text, ok := inspector_json_from_cbor(data, context.temp_allocator)
	strings.write_string(builder, text if ok else "null")
}

@(private = "file")
inspector_write_json :: proc(builder: ^strings.Builder, value: cbor.Value) -> bool {
	switch variant in value {
	case u8:
		strings.write_u64(builder, u64(variant))
	case u16:
		strings.write_u64(builder, u64(variant))
	case u32:
		strings.write_u64(builder, u64(variant))
	case u64:
		strings.write_u64(builder, variant)
	case cbor.Negative_U8:
		strings.write_i64(builder, -1 - i64(variant))
	case cbor.Negative_U16:
		strings.write_i64(builder, -1 - i64(variant))
	case cbor.Negative_U32:
		strings.write_i64(builder, -1 - i64(variant))
	case cbor.Negative_U64:
		fmt.sbprint(builder, -1 - i128(variant))
	case ^cbor.Text:
		write_json_string(builder, variant^)
	case ^cbor.Array:
		strings.write_byte(builder, '[')
		for item, index in variant {
			if index > 0 {
				strings.write_byte(builder, ',')
			}
			inspector_write_json(builder, item) or_return
		}
		strings.write_byte(builder, ']')
	case ^cbor.Map:
		strings.write_byte(builder, '{')
		for entry, index in variant {
			key, is_text := entry.key.(^cbor.Text)
			if !is_text {
				return false
			}
			if index > 0 {
				strings.write_byte(builder, ',')
			}
			write_json_string(builder, key^)
			strings.write_byte(builder, ':')
			inspector_write_json(builder, entry.value) or_return
		}
		strings.write_byte(builder, '}')
	case ^cbor.Tag:
		return inspector_write_json(builder, variant.value)
	case f16:
		inspector_write_json_float(builder, f64(variant))
	case f32:
		inspector_write_json_float(builder, f64(variant))
	case f64:
		inspector_write_json_float(builder, variant)
	case bool:
		strings.write_string(builder, "true" if variant else "false")
	case cbor.Nil, cbor.Undefined:
		strings.write_string(builder, "null")
	case ^cbor.Bytes, cbor.Simple:
		return false
	case:
		strings.write_string(builder, "null")
	}
	return true
}

@(private = "file")
inspector_write_json_float :: proc(builder: ^strings.Builder, value: f64) {
	if math.is_nan(value) || math.is_inf(value) {
		strings.write_string(builder, "null")
		return
	}
	buffer: [64]byte
	strings.write_string(builder, strings.trim_prefix(strconv.write_float(buffer[:], value, 'g', -1, 64), "+"))
}
