package rivet

import "core:bytes"
import "core:encoding/json"
import "core:os"
import "core:reflect"
import "core:testing"

@(private = "file")
V6 :: Inspector_Wire{version = 6}
@(private = "file")
V5 :: Inspector_Wire{version = 5}
@(private = "file")
V4 :: Inspector_Wire{version = 4}
@(private = "file")
LEGACY :: Inspector_Wire{version = 5, embedded = true}

@(private = "file")
INIT := Inspector_Init {
	v5 = {
		v4 = {
			connections = {{id = "c1", details = {0xA0}}},
			state = []byte{0xF6},
			rpcs = {"increment", "get"},
			is_database_enabled = true,
			queue_size = 3,
			is_workflow_enabled = true,
		},
		tab_config = {{id = "custom", label = "Custom"}, {id = "queue", hidden = true}},
	},
	schedules = {
		{id = "nightly", name = "nightly", kind = "cron", action = "tick", args = {0x81, 0x01}, next_run_at = 1_700_000_000_000, expression = "0 0 * * *", timezone = "UTC", max_history = 100},
		{id = "once", kind = "at", action = "ping", args = {0x80}, next_run_at = 5},
	},
}

@(private = "file")
TO_SERVER := [?]Inspector_To_Server {
	Inspector_Patch_State_Request{state = {0xA1, 0x61, 'a', 0x01}},
	Inspector_State_Request{id = 1},
	Inspector_Connections_Request{id = 2},
	Inspector_Action_Request{id = 300, name = "increment", args = {0x81, 0x05}},
	Inspector_Rpcs_List_Request{id = 4},
	Inspector_Trace_Query_Request{id = 5, start_ms = 10, end_ms = 20, limit = 1000},
	Inspector_Queue_Request{id = 6, limit = 50},
	Inspector_Workflow_History_Request{id = 7},
	Inspector_Workflow_Replay_Request{id = 8, entry_id = "step-1"},
	Inspector_Database_Schema_Request{id = 9},
	Inspector_Database_Table_Rows_Request{id = 10, table = "users", limit = 500, offset = 20},
	Inspector_Schedules_Request{id = 11},
	Inspector_Schedule_History_Request{id = 12, schedule_id = "nightly", limit = 25},
	Inspector_Schedule_Delete_Request{id = 13, schedule_id = "once", kind = "at"},
}

@(private = "file")
TO_CLIENT := [?]Inspector_To_Client {
	Inspector_State_Response{rid = 1, state = []byte{0x01}, is_state_enabled = true},
	Inspector_Connections_Response{rid = 2, connections = {{id = "c1", details = {0xA0}}, {id = "c2"}}},
	Inspector_Action_Response{rid = 3, output = {0x18, 0x2A}},
	Inspector_Connections_Updated{connections = {{id = "c3", details = {0xF6}}}},
	Inspector_Queue_Updated{queue_size = 7},
	Inspector_State_Updated{state = {0xF5}},
	Inspector_Workflow_History_Updated{history = {0x00, 0x01}},
	Inspector_Schedules_Updated{schedules = {{id = "a", kind = "every", action = "b", args = {0x80}, next_run_at = 9, interval_ms = 5000, max_history = 0}}},
	Inspector_Rpcs_List_Response{rid = 9, rpcs = {"a", "b"}},
	Inspector_Trace_Query_Response{rid = 10},
	Inspector_Queue_Response{rid = 11, status = {size = 1, max_size = 1000, messages = {{id = 1, name = "jobs", created_at_ms = 99}}, truncated = true}},
	Inspector_Workflow_History_Response{rid = 12, history = []byte{0x02}, is_workflow_enabled = true},
	Inspector_Workflow_Replay_Response{rid = 13},
	Inspector_Schedules_Response{rid = 14, schedules = {{id = "nightly", name = "nightly", kind = "cron", action = "tick", args = {0x81, 0x01}, next_run_at = 1_700_000_000_000, last_run_at = 1_699_999_000_000, expression = "0 0 * * *", timezone = "UTC", max_history = 100}}},
	Inspector_Schedule_History_Response{rid = 15, schedule_id = "nightly", history = {{action = "tick", scheduled_at = 100, fired_at = 101, finished_at = 150, result = "error", error = Inspector_Schedule_Error{group = "user", code = "boom", message = "it broke", metadata = []byte{0xF6}}}, {action = "tick", result = "running"}}},
	Inspector_Schedule_Delete_Response{rid = 16, schedule_id = "nightly", deleted = true},
	Inspector_Error_Message{message = "action_not_found: Action `x` was not found."},
	Inspector_Init{v5 = {v4 = {rpcs = {"a"}, is_database_enabled = true}, tab_config = {{id = "queue", hidden = true}}}, schedules = {{id = "once", kind = "at", action = "ping", args = {0x80}, next_run_at = 5}}},
	Inspector_Database_Schema_Response{rid = 18, schema = {0xA1, 0x66, 't', 'a', 'b', 'l', 'e', 's', 0x80}},
	Inspector_Database_Table_Rows_Response{rid = 19, result = {0x80}},
}

@(test)
inspector_to_server_round_trips :: proc(t: ^testing.T) {
	messages := TO_SERVER[:]
	testing.expect_value(t, len(messages), 14)
	for message, index in messages {
		frame, encoded := inspector_encode_to_server(message, V6, context.temp_allocator)
		testing.expectf(t, encoded, "message %d did not encode", index)
		decoded, ok := inspector_decode_to_server(frame, V6, context.temp_allocator)
		testing.expectf(t, ok, "message %d did not decode", index)
		testing.expect_value(t, reflect.get_union_variant_raw_tag(decoded), i64(index))
		again, _ := inspector_encode_to_server(decoded, V6, context.temp_allocator)
		testing.expectf(t, bytes.equal(frame, again), "message %d changed across a round trip", index)
		testing.expect(t, frame[0] == u8(index))
	}
}

@(test)
inspector_to_client_round_trips :: proc(t: ^testing.T) {
	messages := TO_CLIENT[:]
	testing.expect_value(t, len(messages), 20)
	for message, index in messages {
		frame, encoded := inspector_encode_to_client(message, V6, context.temp_allocator)
		testing.expectf(t, encoded, "message %d did not encode", index)
		testing.expect(t, frame[0] == u8(index))
		decoded, ok := inspector_decode_to_client(frame, V6, context.temp_allocator)
		testing.expectf(t, ok, "message %d did not decode", index)
		testing.expect_value(t, reflect.get_union_variant_raw_tag(decoded), i64(index))
		again, _ := inspector_encode_to_client(decoded, V6, context.temp_allocator)
		testing.expectf(t, bytes.equal(frame, again), "message %d changed across a round trip", index)
	}
	init_frame, _ := inspector_encode_to_client(INIT, V6, context.temp_allocator)
	decoded, _ := inspector_decode_to_client(init_frame, V6, context.temp_allocator)
	init := decoded.(Inspector_Init)
	testing.expect_value(t, len(init.schedules), 2)
	testing.expect_value(t, init.schedules[0].expression.? or_else "", "0 0 * * *")
	testing.expect_value(t, init.schedules[1].name, nil)
	testing.expect_value(t, init.tab_config[1].hidden, true)
	testing.expect_value(t, init.rpcs[1], "get")
}

@(test)
inspector_wire_layout_matches_schema :: proc(t: ^testing.T) {
	action, _ := inspector_encode_to_server(Inspector_Action_Request{id = 300, name = "x", args = {0x80}}, V6, context.temp_allocator)
	testing.expect(t, bytes.equal(action, []byte{0x03, 0xAC, 0x02, 0x01, 'x', 0x01, 0x80}))

	replay, _ := inspector_encode_to_server(Inspector_Workflow_Replay_Request{id = 1}, V6, context.temp_allocator)
	testing.expect(t, bytes.equal(replay, []byte{0x08, 0x01, 0x00}))

	failure, _ := inspector_encode_to_client(Inspector_Error_Message{message = "no"}, V6, context.temp_allocator)
	testing.expect(t, bytes.equal(failure, []byte{0x10, 0x02, 'n', 'o'}))

	legacy, _ := inspector_encode_to_client(Inspector_Error_Message{message = "no"}, LEGACY, context.temp_allocator)
	testing.expect(t, bytes.equal(legacy, []byte{0x05, 0x00, 0x0C, 0x02, 'n', 'o'}))

	deleted, _ := inspector_encode_to_client(Inspector_Schedule_Delete_Response{rid = 2, schedule_id = "s", deleted = true}, V6, context.temp_allocator)
	testing.expect(t, bytes.equal(deleted, []byte{0x0F, 0x02, 0x01, 's', 0x01}))

	empty: Inspector_Init
	v6_init, _ := inspector_encode_to_client(empty, V6, context.temp_allocator)
	testing.expect(t, bytes.equal(v6_init, []byte{0x11, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00}))
	v5_init, _ := inspector_encode_to_client(empty, V5, context.temp_allocator)
	testing.expect(t, bytes.equal(v5_init, []byte{0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00}))
	v4_init, _ := inspector_encode_to_client(empty, V4, context.temp_allocator)
	testing.expect(t, bytes.equal(v4_init, []byte{0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00}))

	schedule_frame, _ := inspector_encode_to_client(Inspector_Schedules_Updated{schedules = {{id = "a", kind = "at", action = "b", args = {0x80}, next_run_at = 128}}}, V6, context.temp_allocator)
	testing.expect(t, bytes.equal(schedule_frame, []byte{0x07, 0x01, 0x01, 'a', 0x00, 0x02, 'a', 't', 0x01, 'b', 0x01, 0x80, 0x80, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00}))
}

@(test)
inspector_older_versions_shift_tags :: proc(t: ^testing.T) {
	_, schedules_v5 := inspector_encode_to_client(Inspector_Schedules_Updated{}, V5, context.temp_allocator)
	testing.expect(t, !schedules_v5)
	_, history_v5 := inspector_encode_to_client(Inspector_Schedule_History_Response{}, LEGACY, context.temp_allocator)
	testing.expect(t, !history_v5)

	rows, _ := inspector_encode_to_client(Inspector_Database_Table_Rows_Response{rid = 1, result = {0x80}}, V5, context.temp_allocator)
	testing.expect(t, rows[0] == 0x0F)
	rpcs, _ := inspector_encode_to_client(Inspector_Rpcs_List_Response{rid = 1}, V5, context.temp_allocator)
	testing.expect(t, rpcs[0] == 0x07)

	for message in TO_CLIENT {
		frame, encoded := inspector_encode_to_client(message, LEGACY, context.temp_allocator)
		if !encoded {
			continue
		}
		decoded, ok := inspector_decode_to_client(frame, LEGACY, context.temp_allocator)
		testing.expect(t, ok)
		testing.expect_value(t, reflect.get_union_variant_raw_tag(decoded), reflect.get_union_variant_raw_tag(message))
	}

	v5_init, _ := inspector_encode_to_client(INIT, V5, context.temp_allocator)
	decoded_init, _ := inspector_decode_to_client(v5_init, V5, context.temp_allocator)
	testing.expect_value(t, len(decoded_init.(Inspector_Init).schedules), 0)
	testing.expect_value(t, len(decoded_init.(Inspector_Init).tab_config), 2)

	schedules_request := []byte{0x0B, 0x01}
	_, v6_ok := inspector_decode_to_server(schedules_request, V6, context.temp_allocator)
	testing.expect(t, v6_ok)
	_, v5_ok := inspector_decode_to_server(schedules_request, V5, context.temp_allocator)
	testing.expect(t, !v5_ok)

	embedded := []byte{0x05, 0x00, 0x04, 0x07}
	legacy_request, legacy_ok := inspector_decode_to_server(embedded, LEGACY, context.temp_allocator)
	testing.expect(t, legacy_ok)
	testing.expect_value(t, legacy_request.(Inspector_Rpcs_List_Request).id, u64(7))
	_, too_old := inspector_decode_to_server([]byte{0x03, 0x00, 0x04, 0x07}, LEGACY, context.temp_allocator)
	testing.expect(t, !too_old)
	_, short := inspector_decode_to_server([]byte{0x05}, LEGACY, context.temp_allocator)
	testing.expect(t, !short)
}

@(test)
inspector_rejects_malformed_frames :: proc(t: ^testing.T) {
	_, unknown := inspector_decode_to_server([]byte{0x0E, 0x01}, V6, context.temp_allocator)
	testing.expect(t, !unknown)
	_, truncated := inspector_decode_to_server([]byte{0x03, 0x01, 0x05, 'a'}, V6, context.temp_allocator)
	testing.expect(t, !truncated)
	_, bad_bool := inspector_decode_to_server([]byte{0x08, 0x01, 0x02}, V6, context.temp_allocator)
	testing.expect(t, !bad_bool)
	_, empty := inspector_decode_to_server(nil, V6, context.temp_allocator)
	testing.expect(t, !empty)
}

@(test)
inspector_negotiates_versions :: proc(t: ^testing.T) {
	legacy, legacy_ok := inspector_wire_from_query("")
	testing.expect(t, legacy_ok)
	testing.expect_value(t, legacy, Inspector_Wire{version = 5, embedded = true})
	current, current_ok := inspector_wire_from_query("foo=1&protocol_version=6")
	testing.expect(t, current_ok)
	testing.expect_value(t, current, Inspector_Wire{version = 6})
	older, older_ok := inspector_wire_from_query("protocol_version=4")
	testing.expect(t, older_ok)
	testing.expect_value(t, older, Inspector_Wire{version = 4})
	for query in ([]string{"protocol_version=7", "protocol_version=0", "protocol_version=3", "protocol_version=abc", "protocol_version="}) {
		_, ok := inspector_wire_from_query(query)
		testing.expectf(t, !ok, "%s should be refused", query)
	}
}

@(test)
inspector_checks_tokens :: proc(t: ^testing.T) {
	testing.expect_value(t, inspector_bearer("Bearer abc"), "abc")
	testing.expect_value(t, inspector_bearer("  bEaReR \t abc "), "abc ")
	testing.expect_value(t, inspector_bearer("Bearerabc"), "")
	testing.expect_value(t, inspector_bearer("Bearer "), "")
	testing.expect_value(t, inspector_bearer("Basic abc"), "")
	testing.expect_value(t, inspector_bearer(""), "")

	headers := make(map[string]string, context.temp_allocator)
	headers["authorization"] = "Bearer from-header"
	testing.expect_value(t, inspector_socket_token(headers), "from-header")
	headers["sec-websocket-protocol"] = "rivet, rivet_inspector_token.from-protocol , rivet_encoding.bare"
	testing.expect_value(t, inspector_socket_token(headers), "from-protocol")
	headers["sec-websocket-protocol"] = "rivet_inspector_token."
	testing.expect_value(t, inspector_socket_token(headers), "")

	instance: Instance
	instance.inspector_token = "secret-token"
	testing.expect(t, inspector_authorized(&instance, "secret-token"))
	testing.expect(t, !inspector_authorized(&instance, "secret-tokem"))
	testing.expect(t, !inspector_authorized(&instance, "secret"))
	testing.expect(t, !inspector_authorized(&instance, ""))

	missing: Instance
	testing.expect(t, !inspector_authorized(&missing, ""))
	testing.expect(t, !inspector_authorized(&missing, "anything"))

	testing.expect(t, os.set_env(INSPECTOR_TOKEN_ENV, "token") == nil)
	testing.expect(t, inspector_authorized(&instance, "token"))
	testing.expect(t, !inspector_authorized(&instance, "secret-token"))
	testing.expect(t, inspector_authorized(&missing, "token"))
	testing.expect(t, os.unset_env(INSPECTOR_TOKEN_ENV))
	testing.expect(t, inspector_authorized(&instance, "secret-token"))

	unauthorized := inspector_unauthorized()
	testing.expect_value(t, unauthorized.status, 401)
	testing.expect_value(t, inspector_error_json(unauthorized, context.temp_allocator), `{"group":"inspector","code":"unauthorized","message":"Inspector request requires a valid bearer token","metadata":null}`)
}

@(test)
inspector_maps_errors :: proc(t: ^testing.T) {
	testing.expect_value(t, inspector_error_status("inspector", "unauthorized"), 401)
	testing.expect_value(t, inspector_error_status("actor", "action_timed_out"), 408)
	testing.expect_value(t, inspector_error_status("user", "action_not_found"), 404)
	testing.expect_value(t, inspector_error_status("inspector", "invalid_request"), 400)
	testing.expect_value(t, inspector_error_status("database", "not_enabled"), 400)
	testing.expect_value(t, inspector_error_status("sqlite", "invalid_bind_parameter"), 500)

	hidden := inspector_failure(Remote_Error{group = "sqlite", code = "invalid_bind_parameter", message = "secret"})
	testing.expect_value(t, hidden.status, 500)
	testing.expect_value(t, hidden.message, INTERNAL_MESSAGE)
	shown := inspector_failure(Remote_Error{group = "user", code = "nope", message = "visible"})
	testing.expect_value(t, shown.message, "visible")
	transport := inspector_failure(Transport_Error.Timed_Out)
	testing.expect_value(t, transport.code, "internal_error")

	reply := inspector_error_reply(Remote_Error{group = "actor", code = "action_not_found", message = "Action `x` was not found."})
	testing.expect_value(t, reply.(Inspector_Error_Message).message, "action_not_found: Action `x` was not found.")
}

@(test)
inspector_parses_queries :: proc(t: ^testing.T) {
	table, found := inspector_query_value("limit=5&table=my%20table&x", "table")
	testing.expect(t, found)
	testing.expect_value(t, table, "my table")
	plus, _ := inspector_query_value("table=a+b", "table")
	testing.expect_value(t, plus, "a b")
	_, missing := inspector_query_value("limit=5", "table")
	testing.expect(t, !missing)

	limit, failure := inspector_u32_param("limit=42", "limit", 100)
	testing.expect(t, failure == nil)
	testing.expect_value(t, limit, u32(42))
	fallback, _ := inspector_u32_param("", "limit", 100)
	testing.expect_value(t, fallback, u32(100))
	_, invalid := inspector_u32_param("limit=-1", "limit", 100)
	testing.expect_value(t, invalid.?.message, "Invalid query parameter `limit`: invalid digit found in string")
	testing.expect_value(t, invalid.?.status, 400)
	_, large := inspector_u32_param("offset=4294967296", "offset", 0)
	testing.expect_value(t, large.?.message, "Invalid query parameter `offset`: number too large to fit in target type")
	_, blank := inspector_u32_param("limit=", "limit", 100)
	testing.expect_value(t, blank.?.message, "Invalid query parameter `limit`: cannot parse integer from empty string")
}

@(test)
inspector_converts_cbor_to_json :: proc(t: ^testing.T) {
	ordered, ok := inspector_json_from_cbor([]byte{0xA2, 0x61, 'z', 0x01, 0x61, 'a', 0x82, 0x20, 0xF9, 0x3E, 0x00}, context.temp_allocator)
	testing.expect(t, ok)
	testing.expect_value(t, ordered, `{"z":1,"a":[-1,1.5]}`)
	null_text, _ := inspector_json_from_cbor(nil, context.temp_allocator)
	testing.expect_value(t, null_text, "null")
	tagged, _ := inspector_json_from_cbor([]byte{0xC1, 0x0A}, context.temp_allocator)
	testing.expect_value(t, tagged, "10")
	_, bytes_ok := inspector_json_from_cbor([]byte{0x41, 0x00}, context.temp_allocator)
	testing.expect(t, !bytes_ok)
	_, key_ok := inspector_json_from_cbor([]byte{0xA1, 0x01, 0x02}, context.temp_allocator)
	testing.expect(t, !key_ok)
	_, broken := inspector_json_from_cbor([]byte{0x62, 'a'}, context.temp_allocator)
	testing.expect(t, !broken)
}

@(test)
inspector_encodes_rows :: proc(t: ^testing.T) {
	result := Sql_Result {
		columns = {"id", "blob", "id"},
		rows    = {{i64(1), []byte{7, 200}, i64(-2)}, {nil, "x", f64(0.5)}},
	}
	buffer := make([dynamic]byte, context.temp_allocator)
	inspector_write_cbor_rows(&buffer, result)
	text, ok := inspector_json_from_cbor(buffer[:], context.temp_allocator)
	testing.expect(t, ok)
	testing.expect_value(t, text, `[{"id":-2,"blob":[7,200]},{"id":0.5,"blob":"x"}]`)

	conn: Conn
	conn.id = "c1"
	conn.params = []byte{0xA1, 0x61, 'k', 0x01}
	conn.subscriptions = make(map[string]struct{}, context.temp_allocator)
	conn.subscriptions["a"] = {}
	details, _ := inspector_json_from_cbor(inspector_connection_details(&conn, context.temp_allocator), context.temp_allocator)
	testing.expect_value(t, details, `{"type":null,"params":{"k":1},"stateEnabled":true,"state":null,"subscriptions":1,"isHibernatable":false}`)
	conn.params = []byte{0x41, 0x00}
	opaque, _ := inspector_json_from_cbor(inspector_connection_details(&conn, context.temp_allocator), context.temp_allocator)
	testing.expect_value(t, opaque, `{"type":null,"params":null,"stateEnabled":true,"state":null,"subscriptions":1,"isHibernatable":false}`)
}

@(test)
inspector_binds_parameters :: proc(t: ^testing.T) {
	names := inspector_named_parameters("SELECT * FROM t WHERE a = :a AND b = @b2 AND c = $a AND d = :a AND e = ? AND f = :1")
	testing.expect_value(t, len(names), 3)
	testing.expect_value(t, names[0], ":a")
	testing.expect_value(t, names[1], "@b2")
	testing.expect_value(t, names[2], "$a")

	object, _ := json.parse_string(`{":a": 1, "b2": "two", "$a": true}`, spec = .JSON, parse_integers = true, allocator = context.temp_allocator)
	named, named_err := inspector_bind_params("SELECT :a, @b2, $a", object)
	testing.expect(t, named_err == nil)
	testing.expect_value(t, len(named), 3)
	testing.expect_value(t, named[0].(i64), 1)
	testing.expect_value(t, named[1].(string), "two")
	testing.expect_value(t, named[2].(i64), 1)

	sorted, _ := json.parse_string(`{"b": 2.5, "a": null}`, spec = .JSON, parse_integers = true, allocator = context.temp_allocator)
	positional, _ := inspector_bind_params("SELECT ?, ?", sorted)
	testing.expect(t, positional[0] == nil)
	testing.expect_value(t, positional[1].(f64), 2.5)

	missing, _ := json.parse_string(`{"other": 1}`, spec = .JSON, allocator = context.temp_allocator)
	_, missing_err := inspector_bind_params("SELECT :a", missing)
	testing.expect_value(t, missing_err.(Remote_Error).code, "invalid_bind_parameter")

	nested, _ := json.parse_string(`[[1]]`, spec = .JSON, allocator = context.temp_allocator)
	_, nested_err := inspector_bind_params("SELECT ?", nested)
	testing.expect_value(t, nested_err.(Remote_Error).message, "Invalid SQLite bind parameter value: unsupported type array")

	scalar, _ := json.parse_string(`5`, spec = .JSON, allocator = context.temp_allocator)
	_, scalar_err := inspector_bind_params("SELECT ?", scalar)
	testing.expect_value(t, scalar_err.(Remote_Error).message, "Invalid SQLite bind parameter params: expected array or object, got number")

	testing.expect_value(t, inspector_quote_identifier(`we"ird`), `"we""ird"`)
}
