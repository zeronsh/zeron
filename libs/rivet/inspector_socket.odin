package rivet

import "base:runtime"
import "core:fmt"
import "core:log"
import "core:mem/virtual"
import "core:strconv"
import "libs:rivet/protocol"

@(private)
Inspector_Socket :: struct {
	wire: Inspector_Wire,
}

@(private)
Inspector_Topic :: enum {
	Connections,
	Schedules,
}

@(private)
inspector_open :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn) {
	wire, supported := inspector_wire_from_query(conn.request.query)
	if !supported {
		inspector_refuse(instance, conn, 1002, "inspector.invalid_protocol_version")
		return
	}
	if !inspector_authorized(instance, inspector_socket_token(conn.request.headers)) {
		inspector_refuse(instance, conn, 1008, "inspector.unauthorized")
		return
	}
	send_tunnel(instance.envoy, conn.key, protocol.To_Rivet_Web_Socket_Open{can_hibernate = false})
	init, init_err := inspector_init(instance, ctx)
	frame, encoded := inspector_encode_to_client(init, wire, context.temp_allocator)
	if init_err != nil || !encoded {
		if init_err != nil {
			log.errorf("rivet: %s %s inspector init failed: %s", instance.ctx.name, instance.ctx.actor_id, error_string(init_err))
		}
		close_conn_with(conn, 1011, "inspector.init_error")
		append(&instance.conns, conn)
		return
	}
	send_tunnel(instance.envoy, conn.key, protocol.To_Rivet_Web_Socket_Message{data = frame, binary = true})
	conn.user_data = new_clone(Inspector_Socket{wire = wire}, virtual.arena_allocator(&conn.arena))
	conn.initialized = true
	conn.connected = true
	inject_at(&instance.conns, 0, conn)
}

@(private)
inspector_message :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn, data: []byte, binary: bool) {
	socket := (^Inspector_Socket)(conn.user_data)
	if socket == nil {
		return
	}
	reply := inspector_handle(instance, ctx, conn.key, data, socket.wire)
	inspector_send(conn, reply)
}

@(private)
inspector_close :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn) {}

@(private)
inspector_connections_changed :: proc(instance: ^Instance) {
	inspector_publish(instance, .Connections)
}

@(private)
inspector_schedules_changed :: proc(instance: ^Instance) {
	inspector_publish(instance, .Schedules)
}

@(private)
inspector_wire_from_query :: proc(query: string) -> (wire: Inspector_Wire, supported: bool) {
	text, found := inspector_query_value(query, "protocol_version")
	if !found {
		return {version = INSPECTOR_LEGACY_VERSION, embedded = true}, true
	}
	version, parsed := strconv.parse_u64_of_base(text, 10)
	if !parsed || version > u64(max(u16)) || !inspector_version_supported(u16(version)) {
		return {}, false
	}
	return {version = u16(version)}, true
}

@(private)
inspector_init :: proc(instance: ^Instance, ctx: ^Context, allocator := context.allocator) -> (init: Inspector_Init, err: Error) {
	init.connections = inspector_wire_connections(instance, allocator)
	init.rpcs = instance.definition.action_list[:]
	init.is_database_enabled = true
	init.schedules = inspector_schedules(ctx, allocator) or_return
	return init, nil
}

@(private)
inspector_handle :: proc(instance: ^Instance, ctx: ^Context, key: Tunnel_Key, data: []byte, wire: Inspector_Wire) -> Inspector_To_Client {
	message, decoded := inspector_decode_to_server(data, wire)
	if !decoded {
		return Inspector_Error_Message{message = "failed to decode inspector message"}
	}
	switch request in message {
	case Inspector_Patch_State_Request:
		return inspector_error_reply(inspector_state_not_enabled())
	case Inspector_State_Request:
		return Inspector_State_Response{rid = request.id}
	case Inspector_Connections_Request:
		return Inspector_Connections_Response{rid = request.id, connections = inspector_wire_connections(instance)}
	case Inspector_Action_Request:
		output, err := inspector_call_action(instance, ctx, key, request.name, request.args)
		if err != nil {
			return inspector_error_reply(err)
		}
		return Inspector_Action_Response{rid = request.id, output = output}
	case Inspector_Rpcs_List_Request:
		return Inspector_Rpcs_List_Response{rid = request.id, rpcs = instance.definition.action_list[:]}
	case Inspector_Trace_Query_Request:
		return Inspector_Trace_Query_Response{rid = request.id, payload = {}}
	case Inspector_Queue_Request:
		return Inspector_Queue_Response{rid = request.id, status = {max_size = INSPECTOR_MAX_QUEUE_SIZE}}
	case Inspector_Workflow_History_Request:
		return Inspector_Workflow_History_Response{rid = request.id}
	case Inspector_Workflow_Replay_Request:
		return Inspector_Workflow_Replay_Response{rid = request.id}
	case Inspector_Database_Schema_Request:
		schema, err := inspector_database_schema(ctx)
		if err != nil {
			return inspector_error_reply(err)
		}
		return Inspector_Database_Schema_Response{rid = request.id, schema = schema}
	case Inspector_Database_Table_Rows_Request:
		limit := u32(min(request.limit, u64(max(u32))))
		offset := u32(min(request.offset, u64(max(u32))))
		rows, err := inspector_database_rows(ctx, request.table, limit, offset)
		if err != nil {
			return inspector_error_reply(err)
		}
		return Inspector_Database_Table_Rows_Response{rid = request.id, result = rows}
	case Inspector_Schedules_Request:
		schedules, err := inspector_schedules(ctx)
		if err != nil {
			return inspector_error_reply(err)
		}
		return Inspector_Schedules_Response{rid = request.id, schedules = schedules}
	case Inspector_Schedule_History_Request:
		history, err := inspector_schedule_history(ctx, request.schedule_id, request.limit)
		if err != nil {
			return inspector_error_reply(err)
		}
		return Inspector_Schedule_History_Response{rid = request.id, schedule_id = request.schedule_id, history = history}
	case Inspector_Schedule_Delete_Request:
		deleted, err := inspector_delete_schedule(ctx, request.schedule_id, request.kind)
		if err != nil {
			return inspector_error_reply(err)
		}
		return Inspector_Schedule_Delete_Response{rid = request.id, schedule_id = request.schedule_id, deleted = deleted}
	}
	return Inspector_Error_Message{message = "failed to decode inspector message"}
}

@(private)
inspector_error_reply :: proc(err: Error) -> Inspector_To_Client {
	failure := inspector_failure(err)
	return Inspector_Error_Message{message = fmt.tprintf("%s: %s", failure.code, failure.message)}
}

@(private = "file")
inspector_refuse :: proc(instance: ^Instance, conn: ^Conn, code: u16, reason: string) {
	send_tunnel(instance.envoy, conn.key, protocol.To_Rivet_Web_Socket_Open{can_hibernate = false})
	close_conn_with(conn, code, reason)
	append(&instance.conns, conn)
}

@(private = "file")
inspector_watching :: proc(conn: ^Conn, topic: Inspector_Topic) -> bool {
	if !conn.connected || conn.closed || conn.user_data == nil {
		return false
	}
	socket := (^Inspector_Socket)(conn.user_data)
	return topic != .Schedules || socket.wire.version >= INSPECTOR_FIRST_SCHEDULE_VERSION
}

@(private = "file")
inspector_send :: proc(conn: ^Conn, message: Inspector_To_Client) {
	if conn.closed || conn.user_data == nil {
		return
	}
	socket := (^Inspector_Socket)(conn.user_data)
	frame, encoded := inspector_encode_to_client(message, socket.wire, context.temp_allocator)
	if !encoded {
		return
	}
	send_tunnel(conn.instance.envoy, conn.key, protocol.To_Rivet_Web_Socket_Message{data = frame, binary = true})
}

@(private = "file")
inspector_publish :: proc(instance: ^Instance, topic: Inspector_Topic) {
	if !on_mailbox(instance) {
		inspector_post_publish(instance, topic)
		return
	}
	sockets := inspector_sockets(instance)
	watched := false
	for conn in sockets {
		if inspector_watching(conn, topic) {
			watched = true
			break
		}
	}
	if !watched {
		return
	}
	message: Inspector_To_Client
	switch topic {
	case .Connections:
		message = Inspector_Connections_Updated{connections = inspector_wire_connections(instance, context.temp_allocator)}
	case .Schedules:
		ctx := instance.ctx
		schedules, err := inspector_schedules(&ctx, context.temp_allocator)
		if err != nil {
			log.warnf("rivet: %s %s inspector schedules update failed: %s", instance.ctx.name, instance.ctx.actor_id, error_string(err))
			return
		}
		message = Inspector_Schedules_Updated{schedules = schedules}
	}
	for conn in sockets {
		if inspector_watching(conn, topic) {
			inspector_send(conn, message)
		}
	}
}

@(private = "file")
inspector_sockets :: proc(instance: ^Instance) -> []^Conn {
	count := 0
	for conn in instance.conns {
		if conn.kind != .Inspector {
			break
		}
		count += 1
	}
	return instance.conns[:count]
}

@(private = "file")
inspector_post_publish :: proc(instance: ^Instance, topic: Inspector_Topic) {
	invoke :: proc(ctx: ^Context, vars: rawptr, closure: rawptr) {
		inspector_publish(ctx.instance, (^Inspector_Topic)(closure)^)
	}
	release :: proc(closure: rawptr) {
		free(closure, runtime.heap_allocator())
	}
	closure := new_clone(topic, runtime.heap_allocator())
	post_closure({envoy = instance.envoy, serial = instance.serial}, {vars_type = instance.definition.vars_type, invoke = invoke, release = release, closure = closure})
}
