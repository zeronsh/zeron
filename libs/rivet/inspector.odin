package rivet

import "core:crypto"
import "core:encoding/json"
import "core:fmt"
import "core:log"
import "core:net"
import "core:os"
import "core:slice"
import "core:strings"
import "libs:http"
import "libs:rivet/protocol"

@(private)
INSPECTOR_TOKEN_ENV :: "_RIVET_TEST_INSPECTOR_TOKEN"
@(private)
INSPECTOR_TOKEN_SUBPROTOCOL :: "rivet_inspector_token."
@(private)
INSPECTOR_TOKEN_KV_KEY :: u8(0x03)
@(private)
INSPECTOR_DEFAULT_ROW_LIMIT :: 100
@(private)
INSPECTOR_MAX_ROW_LIMIT :: 500
@(private)
INSPECTOR_DEFAULT_QUEUE_LIMIT :: 100
@(private)
INSPECTOR_MAX_QUEUE_SIZE :: 1000

@(private)
handle_inspector_request :: proc(instance: ^Instance, ctx: ^Context, request: ^http.Request, response: ^http.Response) -> (replied: bool) {
	path := request.path
	method := request.method
	if method == "GET" {
		switch {
		case path == "/inspector/tab.css" || path == "/inspector/ui" || strings.has_prefix(path, "/inspector/ui/"):
			inspector_respond_error(response, {status = 404, group = "inspector", code = "ui_asset_not_found", message = "Inspector UI asset was not found in the embedded bundle"})
			response.headers["cache-control"] = "no-cache"
			return false
		case strings.has_prefix(path, "/inspector/custom-tabs/"):
			inspector_respond_error(response, {status = 404, group = "inspector", code = "custom_tab_not_found", message = "Inspector custom tab id was not registered on this actor"})
			return false
		}
	}
	if !inspector_authorized(instance, inspector_bearer(request.headers["authorization"])) {
		inspector_respond_error(response, inspector_unauthorized())
		return false
	}
	switch {
	case method == "GET" && path == "/inspector/state":
		inspector_respond_json(response, 200, `{"state":null,"isStateEnabled":false}`)
	case method == "PATCH" && path == "/inspector/state":
		if _, failure := inspector_parse_body(request); failure != nil {
			inspector_respond_error(response, failure.?)
			return false
		}
		inspector_respond_error(response, inspector_failure(inspector_state_not_enabled()))
	case method == "GET" && path == "/inspector/connections":
		builder := strings.builder_make()
		strings.write_string(&builder, `{"connections":`)
		inspector_write_connections_json(&builder, instance)
		strings.write_byte(&builder, '}')
		inspector_respond_json(response, 200, strings.to_string(builder))
	case method == "GET" && path == "/inspector/rpcs":
		builder := strings.builder_make()
		strings.write_string(&builder, `{"rpcs":`)
		inspector_write_rpcs_json(&builder, instance)
		strings.write_byte(&builder, '}')
		inspector_respond_json(response, 200, strings.to_string(builder))
	case method == "POST" && strings.has_prefix(path, "/inspector/action/"):
		inspector_http_action(instance, ctx, request, response)
	case method == "GET" && path == "/inspector/queue":
		if _, failure := inspector_u32_param(request.query, "limit", INSPECTOR_DEFAULT_QUEUE_LIMIT); failure != nil {
			inspector_respond_error(response, failure.?)
			return false
		}
		inspector_respond_json(response, 200, fmt.tprintf(`{{"size":0,"maxSize":%d,"truncated":false,"messages":[]}}`, INSPECTOR_MAX_QUEUE_SIZE))
	case method == "DELETE" && path == "/inspector/queue":
		inspector_respond_json(response, 200, `{}`)
	case method == "GET" && path == "/inspector/workflow-history":
		inspector_respond_json(response, 200, `{"history":null,"isWorkflowEnabled":false}`)
	case method == "POST" && path == "/inspector/workflow/replay":
		body, failure := inspector_parse_body(request)
		if failure != nil {
			inspector_respond_error(response, failure.?)
			return false
		}
		if _, entry_ok := inspector_optional_string_field(body, "entryId"); !entry_ok {
			inspector_respond_error(response, inspector_invalid_body("invalid type for `entryId`, expected a string"))
			return false
		}
		inspector_respond_json(response, 200, `{"history":null,"isWorkflowEnabled":false}`)
	case method == "GET" && path == "/inspector/traces":
		inspector_respond_json(response, 200, `{"otlp":[],"clamped":false}`)
	case method == "GET" && path == "/inspector/database/schema":
		schema, err := inspector_database_schema(ctx)
		if err != nil {
			inspector_respond_error(response, inspector_failure(err))
			return false
		}
		inspector_respond_wrapped(response, "schema", schema)
	case method == "GET" && path == "/inspector/database/rows":
		inspector_http_rows(ctx, request, response)
	case method == "POST" && path == "/inspector/database/execute":
		inspector_http_execute(ctx, request, response)
	case method == "GET" && path == "/inspector/summary":
		builder := strings.builder_make()
		strings.write_string(&builder, `{"state":null,"isStateEnabled":false,"connections":`)
		inspector_write_connections_json(&builder, instance)
		strings.write_string(&builder, `,"rpcs":`)
		inspector_write_rpcs_json(&builder, instance)
		strings.write_string(&builder, `,"queueSize":0,"isDatabaseEnabled":true,"isWorkflowEnabled":false,"workflowHistory":null}`)
		inspector_respond_json(response, 200, strings.to_string(builder))
	case:
		inspector_respond_error(response, {status = 404, group = "actor", code = "not_found", message = "Inspector route was not found"})
	}
	return false
}

@(private = "file")
inspector_http_action :: proc(instance: ^Instance, ctx: ^Context, request: ^http.Request, response: ^http.Response) {
	name := request.path[len("/inspector/action/"):]
	body, failure := inspector_parse_body(request)
	if failure != nil {
		inspector_respond_error(response, failure.?)
		return
	}
	args, args_ok := inspector_array_field(body, "args")
	if !args_ok {
		inspector_respond_error(response, inspector_invalid_body("invalid type for `args`, expected a sequence"))
		return
	}
	properties, has_properties := inspector_optional_field(body, "properties")
	if len(args) > 0 && has_properties {
		inspector_respond_json(response, 400, `{"error":"use either args or properties, not both"}`)
		return
	}
	if has_properties {
		if _, is_object := properties.(json.Object); !is_object {
			inspector_respond_json(response, 400, `{"error":"properties must be an object"}`)
			return
		}
		args = make(json.Array, 1)
		args[0] = properties
	}
	encoded, encode_err := json_to_cbor(args)
	if encode_err != nil {
		inspector_respond_error(response, inspector_failure(encode_err))
		return
	}
	output, err := inspector_call_action(instance, ctx, ctx.exchange.tunnel.key, name, encoded)
	if err != nil {
		remote := masked(as_remote(err))
		remote.status = 404 if remote.code == "action_not_found" else 500
		inspector_respond_error(response, remote)
		return
	}
	inspector_respond_wrapped(response, "output", output)
}

@(private = "file")
inspector_http_rows :: proc(ctx: ^Context, request: ^http.Request, response: ^http.Response) {
	table, has_table := inspector_query_value(request.query, "table")
	if !has_table {
		inspector_respond_error(response, inspector_invalid_request("Missing required query parameter `table`"))
		return
	}
	limit, limit_failure := inspector_u32_param(request.query, "limit", INSPECTOR_DEFAULT_ROW_LIMIT)
	if limit_failure != nil {
		inspector_respond_error(response, limit_failure.?)
		return
	}
	offset, offset_failure := inspector_u32_param(request.query, "offset", 0)
	if offset_failure != nil {
		inspector_respond_error(response, offset_failure.?)
		return
	}
	rows, err := inspector_database_rows(ctx, table, limit, offset)
	if err != nil {
		inspector_respond_error(response, inspector_failure(err))
		return
	}
	inspector_respond_wrapped(response, "rows", rows)
}

@(private = "file")
inspector_http_execute :: proc(ctx: ^Context, request: ^http.Request, response: ^http.Response) {
	body, failure := inspector_parse_body(request)
	if failure != nil {
		inspector_respond_error(response, failure.?)
		return
	}
	sql, sql_ok := inspector_string_field(body, "sql")
	if !sql_ok {
		inspector_respond_error(response, inspector_invalid_body("invalid type for `sql`, expected a string"))
		return
	}
	args, args_ok := inspector_array_field(body, "args")
	if !args_ok {
		inspector_respond_error(response, inspector_invalid_body("invalid type for `args`, expected a sequence"))
		return
	}
	properties, has_properties := inspector_optional_field(body, "properties")
	if !has_properties {
		properties = nil
	}
	rows, err := inspector_database_execute(ctx, sql, args, properties)
	if err != nil {
		inspector_respond_error(response, inspector_failure(err))
		return
	}
	inspector_respond_wrapped(response, "rows", rows)
}

@(private)
inspector_call_action :: proc(instance: ^Instance, ctx: ^Context, key: Tunnel_Key, name: string, args: []byte) -> (output: []byte, err: Error) {
	action_ctx := ctx^
	conn := new_conn(.Http, key, instance, "POST", strings.concatenate({"/inspector/action/", name}, context.temp_allocator), nil)
	connect_err, connect_owned := connect_conn(instance, &action_ctx, conn, nil)
	if !connect_owned {
		free_conn(conn)
		return nil, Remote_Error{status = 500, group = "actor", code = "callback_timed_out", message = "callback `onConnect` timed out"}
	}
	if connect_err != nil {
		free_conn(conn)
		return nil, connect_err
	}
	result, action_err, owned := invoke_action(instance, &action_ctx, name, args, nil)
	conn.closed = true
	if !owned {
		return nil, Remote_Error{status = 408, group = "actor", code = "action_timed_out", message = "Action timed out"}
	}
	return result, action_err
}

@(private)
inspector_authorized :: proc(instance: ^Instance, token: string) -> bool {
	if token == "" {
		return false
	}
	expected := os.get_env(INSPECTOR_TOKEN_ENV, context.temp_allocator)
	if expected == "" {
		expected = instance.inspector_token
	}
	if expected == "" {
		return false
	}
	return crypto.compare_constant_time(transmute([]byte)token, transmute([]byte)expected) == 1
}

@(private)
inspector_bearer :: proc(header: string) -> string {
	value := strings.trim_left_space(header)
	if len(value) < 7 || !strings.equal_fold(value[:6], "bearer") || !strings.is_space(rune(value[6])) {
		return ""
	}
	return strings.trim_left_space(value[6:])
}

@(private)
inspector_socket_token :: proc(headers: map[string]string) -> string {
	protocols := headers["sec-websocket-protocol"]
	for entry in strings.split_iterator(&protocols, ",") {
		value := strings.trim_space(entry)
		if strings.has_prefix(value, INSPECTOR_TOKEN_SUBPROTOCOL) {
			return value[len(INSPECTOR_TOKEN_SUBPROTOCOL):]
		}
	}
	return inspector_bearer(headers["authorization"])
}

@(private)
inspector_mirror_token :: proc(instance: ^Instance) {
	token := instance.inspector_token
	if token == "" || os.get_env(INSPECTOR_TOKEN_ENV, context.temp_allocator) != "" {
		return
	}
	key := []byte{INSPECTOR_TOKEN_KV_KEY}
	current, read_err := inspector_kv(instance, protocol.Kv_Get_Request{keys = []protocol.Kv_Key{key}})
	if read_err == nil {
		if found, is_get := current.(protocol.Kv_Get_Response); is_get {
			for stored, index in found.keys {
				if string(stored) == string(key) && index < len(found.values) && string(found.values[index]) == token {
					return
				}
			}
		}
	}
	if _, err := inspector_kv(instance, protocol.Kv_Put_Request{keys = []protocol.Kv_Key{key}, values = []protocol.Kv_Value{transmute([]byte)token}}); err != nil {
		log.warnf("rivet: %s %s could not mirror the inspector token to KV: %s", instance.ctx.name, instance.ctx.actor_id, error_string(err))
	}
}

@(private = "file")
inspector_kv :: proc(instance: ^Instance, data: protocol.Kv_Request_Data) -> (response: protocol.Kv_Response_Data, err: Error) {
	message := protocol.To_Rivet(protocol.To_Rivet_Kv_Request{actor_id = instance.ctx.actor_id, data = data})
	reply := round_trip(instance.envoy, &message, &(&message.(protocol.To_Rivet_Kv_Request)).request_id) or_return
	wrapped, ok := reply.(protocol.To_Envoy_Kv_Response)
	if !ok {
		return {}, .Decode_Failed
	}
	if failure, failed := wrapped.data.(protocol.Kv_Error_Response); failed {
		return {}, Remote_Error{status = 500, group = "kv", code = "request_failed", message = failure.message}
	}
	return wrapped.data, nil
}

@(private)
inspector_unauthorized :: proc() -> Remote_Error {
	return {status = 401, group = "inspector", code = "unauthorized", message = "Inspector request requires a valid bearer token"}
}

@(private)
inspector_state_not_enabled :: proc() -> Error {
	return Remote_Error{status = 400, group = "actor", code = "state_not_enabled", message = "Actor state is not enabled"}
}

@(private)
inspector_failure :: proc(err: Error) -> Remote_Error {
	remote := as_remote(err)
	remote.status = inspector_error_status(remote.group, remote.code)
	if !is_public_error(remote.group, remote.code) {
		remote.message = INTERNAL_MESSAGE
	}
	remote.metadata = nil
	return remote
}

@(private)
inspector_error_status :: proc(group, code: string) -> int {
	switch {
	case code == "unauthorized" && (group == "auth" || group == "inspector"):
		return 401
	case group == "actor" && code == "action_timed_out":
		return 408
	case code == "action_not_found":
		return 404
	case code == "invalid_request", code == "state_not_enabled", group == "database" && code == "not_enabled":
		return 400
	}
	return 500
}

@(private = "file")
inspector_invalid_request :: proc(message: string) -> Remote_Error {
	return {status = 400, group = "actor", code = "invalid_request", message = message}
}

@(private = "file")
inspector_invalid_body :: proc(reason: string) -> Remote_Error {
	return inspector_invalid_request(strings.concatenate({"Invalid inspector JSON body: ", reason}, context.temp_allocator))
}

@(private = "file")
inspector_respond_json :: proc(response: ^http.Response, status: int, body: string) {
	http.respond_json(response, status, transmute([]byte)body)
	response.headers["referrer-policy"] = "no-referrer"
}

@(private)
inspector_error_json :: proc(err: Remote_Error, allocator := context.allocator) -> string {
	builder := strings.builder_make(allocator)
	strings.write_string(&builder, `{"group":`)
	write_json_string(&builder, err.group)
	strings.write_string(&builder, `,"code":`)
	write_json_string(&builder, err.code)
	strings.write_string(&builder, `,"message":`)
	write_json_string(&builder, err.message)
	strings.write_string(&builder, `,"metadata":null}`)
	return strings.to_string(builder)
}

@(private = "file")
inspector_respond_error :: proc(response: ^http.Response, err: Remote_Error) {
	inspector_respond_json(response, err.status, inspector_error_json(err, context.temp_allocator))
}

@(private = "file")
inspector_respond_wrapped :: proc(response: ^http.Response, field: string, value: []byte) {
	builder := strings.builder_make()
	strings.write_string(&builder, `{"`)
	strings.write_string(&builder, field)
	strings.write_string(&builder, `":`)
	inspector_write_json_or_null(&builder, value)
	strings.write_byte(&builder, '}')
	inspector_respond_json(response, 200, strings.to_string(builder))
}

@(private)
inspector_parse_body :: proc(request: ^http.Request) -> (object: json.Object, failure: Maybe(Remote_Error)) {
	value, err := json.parse(request.body, spec = .JSON, parse_integers = true)
	if err != nil {
		return nil, inspector_invalid_body(fmt.tprint(err))
	}
	parsed, is_object := value.(json.Object)
	if !is_object {
		return nil, inspector_invalid_body("expected a JSON object")
	}
	return parsed, nil
}

@(private = "file")
inspector_optional_field :: proc(object: json.Object, name: string) -> (value: json.Value, present: bool) {
	found, has := object[name]
	if !has {
		return nil, false
	}
	if _, is_null := found.(json.Null); is_null {
		return nil, false
	}
	return found, true
}

@(private = "file")
inspector_array_field :: proc(object: json.Object, name: string) -> (items: json.Array, ok: bool) {
	found, has := object[name]
	if !has {
		return nil, true
	}
	array, is_array := found.(json.Array)
	return array, is_array
}

@(private = "file")
inspector_string_field :: proc(object: json.Object, name: string) -> (text: string, ok: bool) {
	found, has := object[name]
	if !has {
		return "", true
	}
	value, is_string := found.(json.String)
	return string(value), is_string
}

@(private = "file")
inspector_optional_string_field :: proc(object: json.Object, name: string) -> (text: Maybe(string), ok: bool) {
	found, present := inspector_optional_field(object, name)
	if !present {
		return nil, true
	}
	value, is_string := found.(json.String)
	if !is_string {
		return nil, false
	}
	return string(value), true
}

@(private)
inspector_query_value :: proc(query: string, name: string) -> (value: string, found: bool) {
	rest := query
	for pair in strings.split_iterator(&rest, "&") {
		if pair == "" {
			continue
		}
		key, _, raw := strings.partition(pair, "=")
		if inspector_form_decode(key) == name {
			return inspector_form_decode(raw), true
		}
	}
	return "", false
}

@(private = "file")
inspector_form_decode :: proc(text: string) -> string {
	spaced, _ := strings.replace_all(text, "+", " ", context.temp_allocator)
	decoded, ok := net.percent_decode(spaced, context.temp_allocator)
	return decoded if ok else spaced
}

@(private)
inspector_u32_param :: proc(query: string, name: string, fallback: u32) -> (value: u32, failure: Maybe(Remote_Error)) {
	text, found := inspector_query_value(query, name)
	if !found {
		return fallback, nil
	}
	reason := ""
	digits := strings.trim_prefix(text, "+")
	result: u64
	switch {
	case digits == "":
		reason = "cannot parse integer from empty string"
	case:
		for character in transmute([]byte)digits {
			if character < '0' || character > '9' {
				reason = "invalid digit found in string"
				break
			}
			result = result * 10 + u64(character - '0')
			if result > u64(max(u32)) {
				reason = "number too large to fit in target type"
				break
			}
		}
	}
	if reason != "" {
		return 0, inspector_invalid_request(fmt.tprintf("Invalid query parameter `%s`: %s", name, reason))
	}
	return u32(result), nil
}

@(private)
inspector_listed :: proc(conn: ^Conn) -> bool {
	return conn.kind != .Inspector && conn.connected && !conn.closed
}

@(private)
inspector_connection_details :: proc(conn: ^Conn, allocator := context.allocator) -> []byte {
	buffer := make([dynamic]byte, 0, 96 + len(conn.params), allocator)
	write_cbor_header(&buffer, 5, 6)
	write_cbor_text(&buffer, "type")
	append(&buffer, CBOR_NULL_BYTE)
	write_cbor_text(&buffer, "params")
	if _, valid := inspector_json_from_cbor(conn.params, context.temp_allocator); valid && len(conn.params) > 0 {
		append(&buffer, ..conn.params)
	} else {
		append(&buffer, CBOR_NULL_BYTE)
	}
	write_cbor_text(&buffer, "stateEnabled")
	append(&buffer, CBOR_TRUE_BYTE)
	write_cbor_text(&buffer, "state")
	append(&buffer, CBOR_NULL_BYTE)
	write_cbor_text(&buffer, "subscriptions")
	write_cbor_header(&buffer, 0, u64(len(conn.subscriptions)))
	write_cbor_text(&buffer, "isHibernatable")
	append(&buffer, CBOR_FALSE_BYTE)
	return buffer[:]
}

@(private)
inspector_wire_connections :: proc(instance: ^Instance, allocator := context.allocator) -> []Inspector_Connection {
	connections := make([dynamic]Inspector_Connection, 0, len(instance.conns), allocator)
	for conn in instance.conns {
		if inspector_listed(conn) {
			append(&connections, Inspector_Connection{id = conn.id, details = inspector_connection_details(conn, allocator)})
		}
	}
	return connections[:]
}

@(private = "file")
inspector_write_connections_json :: proc(builder: ^strings.Builder, instance: ^Instance) {
	strings.write_byte(builder, '[')
	first := true
	for conn in instance.conns {
		if !inspector_listed(conn) {
			continue
		}
		if !first {
			strings.write_byte(builder, ',')
		}
		first = false
		strings.write_string(builder, `{"type":null,"id":`)
		write_json_string(builder, conn.id)
		strings.write_string(builder, `,"details":`)
		inspector_write_json_or_null(builder, inspector_connection_details(conn, context.temp_allocator))
		strings.write_byte(builder, '}')
	}
	strings.write_byte(builder, ']')
}

@(private = "file")
inspector_write_rpcs_json :: proc(builder: ^strings.Builder, instance: ^Instance) {
	strings.write_byte(builder, '[')
	for name, index in instance.definition.action_list {
		if index > 0 {
			strings.write_byte(builder, ',')
		}
		write_json_string(builder, name)
	}
	strings.write_byte(builder, ']')
}

@(private)
inspector_schedules :: proc(ctx: ^Context, allocator := context.allocator) -> (schedules: []Inspector_Schedule, err: Error) {
	one_shots := schedule_list(ctx, allocator) or_return
	recurring := cron_list(ctx, allocator) or_return
	schedules = make([]Inspector_Schedule, len(one_shots) + len(recurring), allocator)
	for schedule, index in one_shots {
		schedules[index] = {
			id          = schedule.id,
			kind        = "at",
			action      = schedule.action,
			args        = schedule.args,
			next_run_at = inspector_timestamp(schedule.run_at),
		}
	}
	for schedule, index in recurring {
		entry := Inspector_Schedule {
			id          = schedule.name,
			name        = schedule.name,
			kind        = "cron" if schedule.kind == .Cron else "every",
			action      = schedule.action,
			args        = schedule.args,
			next_run_at = inspector_timestamp(schedule.next_run_at),
			max_history = u64(max(schedule.max_history, 0)),
		}
		if last, has_last := schedule.last_run_at.?; has_last {
			entry.last_run_at = inspector_timestamp(last)
		}
		if schedule.expression != "" {
			entry.expression = schedule.expression
		}
		if schedule.timezone != "" {
			entry.timezone = schedule.timezone
		}
		if schedule.kind == .Every {
			entry.interval_ms = inspector_timestamp(schedule.interval_ms)
		}
		schedules[len(one_shots) + index] = entry
	}
	slice.sort_by(schedules, proc(left, right: Inspector_Schedule) -> bool {
		if left.next_run_at != right.next_run_at {
			return left.next_run_at < right.next_run_at
		}
		return left.id < right.id
	})
	return schedules, nil
}

@(private)
inspector_schedule_history :: proc(ctx: ^Context, schedule_id: string, limit: u64, allocator := context.allocator) -> (history: []Inspector_Schedule_Fire, err: Error) {
	fires := cron_history(ctx, schedule_id, int(clamp(limit, 1, MAX_CRON_HISTORY)), allocator) or_return
	history = make([]Inspector_Schedule_Fire, len(fires), allocator)
	for fire, index in fires {
		entry := Inspector_Schedule_Fire {
			action       = fire.action,
			scheduled_at = inspector_timestamp(fire.scheduled_at),
			fired_at     = inspector_timestamp(fire.fired_at),
		}
		if finished, has_finished := fire.finished_at.?; has_finished {
			entry.finished_at = inspector_timestamp(finished)
		}
		switch fire.result {
		case .Running:
			entry.result = "running"
		case .Ok:
			entry.result = "ok"
		case .Error:
			entry.result = "error"
		case .Skipped:
			entry.result = "skipped"
		}
		if fire.error_group != "" || fire.error_code != "" || fire.error_message != "" {
			failure := Inspector_Schedule_Error{group = fire.error_group, code = fire.error_code, message = fire.error_message}
			if len(fire.error_metadata) > 0 {
				failure.metadata = fire.error_metadata
			}
			entry.error = failure
		}
		history[index] = entry
	}
	return history, nil
}

@(private)
inspector_delete_schedule :: proc(ctx: ^Context, schedule_id: string, kind: string) -> (deleted: bool, err: Error) {
	switch kind {
	case "at":
		return schedule_cancel(ctx, schedule_id)
	case "cron", "every":
		return cron_delete(ctx, schedule_id)
	}
	return false, Remote_Error{status = 400, group = "inspector", code = "invalid_request", message = fmt.tprintf("invalid inspector schedule kind %q", kind)}
}

@(private = "file")
inspector_timestamp :: proc(value: i64) -> u64 {
	return u64(max(value, 0))
}
