package rivet

import "base:runtime"
import "core:encoding/cbor"
import "core:encoding/json"
import "core:encoding/uuid"
import "core:log"
import "core:mem/virtual"
import "core:net"
import "core:strconv"
import "core:strings"
import "core:sync"
import "core:unicode/utf8"
import "libs:bare"
import "libs:http"
import "libs:rivet/protocol"

Conn_Kind :: enum {
	Connect,
	Raw,
	Http,
	Inspector,
}

Conn :: struct {
	id:            string,
	kind:          Conn_Kind,
	encoding:      Encoding,
	params:        []byte,
	request:       http.Request,
	user_data:     rawptr,
	instance:      ^Instance,
	key:           Tunnel_Key,
	arena:         virtual.Arena,
	subscriptions: map[string]struct{},
	buffered:      [dynamic][]byte,
	setup_error:   Maybe(Remote_Error),
	connected:     bool,
	initialized:   bool,
	closed:        bool,
	released:      bool,
}

conn_params :: proc(conn: ^Conn, $T: typeid, allocator := context.allocator) -> (params: T, err: Error) {
	decode_value(conn.params, &params, allocator) or_return
	return params, nil
}

subscribed :: proc(conn: ^Conn, event: string) -> bool {
	return event in conn.subscriptions
}

send :: proc(conn: ^Conn, event: Event($Tag, $Payload), payload: Payload) -> Error {
	args := encode_args(payload, context.temp_allocator) or_return
	instance := conn.instance
	if !on_mailbox(instance) {
		return post_conn_event(instance, conn.id, event.name, args)
	}
	send_event_to_conn(conn, event.name, args)
	return nil
}

broadcast :: proc(ctx: ^Context, event: Event($Tag, $Payload), payload: Payload) -> Error {
	args := encode_args(payload, context.temp_allocator) or_return
	instance := ctx.instance
	if !on_mailbox(instance) {
		return post_conn_event(instance, "", event.name, args)
	}
	broadcast_raw(instance, event.name, args)
	return nil
}

disconnect :: proc(conn: ^Conn, reason := "") {
	if conn.closed {
		return
	}
	conn.closed = true
	envoy := conn.instance.envoy
	if conn.kind == .Http {
		return
	}
	close := protocol.To_Rivet_Web_Socket_Close{code = 1000}
	if reason != "" {
		close.reason = reason
	}
	sync.mutex_lock(&envoy.mutex)
	send_tunnel_locked(envoy, conn.key, close)
	delete_key(&envoy.sockets, conn.key)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

conns :: proc(ctx: ^Context, allocator := context.allocator) -> []^Conn {
	instance := ctx.instance
	result := make([dynamic]^Conn, 0, len(instance.conns), allocator)
	for conn in instance.conns {
		if conn.connected && !conn.closed && conn.kind != .Inspector {
			append(&result, conn)
		}
	}
	return result[:]
}

socket_send :: proc(conn: ^Conn, data: []byte, binary := true) {
	if conn.closed || conn.kind != .Raw {
		return
	}
	send_tunnel(conn.instance.envoy, conn.key, protocol.To_Rivet_Web_Socket_Message{data = data, binary = binary})
}

socket_send_text :: proc(conn: ^Conn, text: string) {
	socket_send(conn, transmute([]byte)text, false)
}

socket_close :: proc(conn: ^Conn, code: u16 = 1000, reason := "") {
	if conn.closed {
		return
	}
	conn.closed = true
	envoy := conn.instance.envoy
	close := protocol.To_Rivet_Web_Socket_Close{code = code}
	if reason != "" {
		close.reason = reason
	}
	sync.mutex_lock(&envoy.mutex)
	send_tunnel_locked(envoy, conn.key, close)
	delete_key(&envoy.sockets, conn.key)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
Conn_Event :: struct {
	conn_id: string,
	name:    string,
	args:    []byte,
}

@(private)
post_conn_event :: proc(instance: ^Instance, conn_id: string, name: string, args: []byte) -> Error {
	heap := runtime.heap_allocator()
	invoke :: proc(ctx: ^Context, vars: rawptr, closure: rawptr) {
		event := (^Conn_Event)(closure)
		instance := ctx.instance
		if event.conn_id == "" {
			broadcast_raw(instance, event.name, event.args)
			return
		}
		for conn in instance.conns {
			if conn.id == event.conn_id {
				send_event_to_conn(conn, event.name, event.args)
				return
			}
		}
	}
	release :: proc(closure: rawptr) {
		heap := runtime.heap_allocator()
		event := (^Conn_Event)(closure)
		delete(event.conn_id, heap)
		delete(event.name, heap)
		delete(event.args, heap)
		free(event, heap)
	}
	event := new_clone(Conn_Event{conn_id = strings.clone(conn_id, heap), name = strings.clone(name, heap), args = slice_clone(args, heap)}, heap)
	call := Closure_Call{vars_type = instance.definition.vars_type, invoke = invoke, release = release, closure = event}
	if !post_closure({envoy = instance.envoy, serial = instance.serial}, call) {
		return Transport_Error.Closed
	}
	return nil
}

@(private)
broadcast_raw :: proc(instance: ^Instance, name: string, args: []byte) {
	for conn in instance.conns {
		if conn.kind == .Connect && conn.connected && !conn.closed && name in conn.subscriptions {
			send_event_to_conn(conn, name, args)
		}
	}
}

@(private)
send_event_to_conn :: proc(conn: ^Conn, name: string, args: []byte) {
	if conn.closed || conn.kind != .Connect {
		return
	}
	frame, err := encode_event_frame(conn.encoding, name, args, context.temp_allocator)
	if err != nil {
		log.warnf("rivet: event %s could not be encoded for connection %s", name, conn.id)
		return
	}
	if len(frame) > conn.instance.definition.options.max_outgoing_message_size {
		close_conn_with(conn, 1011, "message.outgoing_too_long")
		return
	}
	if !conn.initialized {
		append(&conn.buffered, slice_clone(frame, virtual.arena_allocator(&conn.arena)))
		return
	}
	send_conn_frame(conn.instance.envoy, conn.key, conn.encoding, frame)
}

@(private)
close_conn_with :: proc(conn: ^Conn, code: u16, reason: string) {
	if conn.closed {
		return
	}
	conn.closed = true
	envoy := conn.instance.envoy
	sync.mutex_lock(&envoy.mutex)
	send_tunnel_locked(envoy, conn.key, protocol.To_Rivet_Web_Socket_Close{code = code, reason = reason})
	delete_key(&envoy.sockets, conn.key)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
send_conn_frame :: proc(envoy: ^Envoy, key: Tunnel_Key, encoding: Encoding, frame: []byte) {
	sync.mutex_lock(&envoy.mutex)
	send_conn_frame_locked(envoy, key, encoding, frame)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
send_conn_frame_locked :: proc(envoy: ^Envoy, key: Tunnel_Key, encoding: Encoding, frame: []byte) {
	send_tunnel_locked(envoy, key, protocol.To_Rivet_Web_Socket_Message{data = frame, binary = encoding != .Json})
}

@(private)
new_conn :: proc(kind: Conn_Kind, key: Tunnel_Key, instance: ^Instance, method: string, path: string, headers: map[string]string) -> ^Conn {
	heap := runtime.heap_allocator()
	conn := new(Conn, heap)
	_ = virtual.arena_init_growing(&conn.arena)
	allocator := virtual.arena_allocator(&conn.arena)
	conn.kind = kind
	conn.key = key
	conn.instance = instance
	conn.id = uuid.to_string_allocated(uuid.generate_v4(), allocator)
	target_path, query := http.split_target(path)
	conn.request = {
		method  = strings.clone(method, allocator),
		path    = strings.clone(target_path, allocator),
		query   = strings.clone(query, allocator),
		headers = make(map[string]string, allocator),
	}
	for name, value in headers {
		conn.request.headers[strings.to_lower(name, allocator)] = strings.clone(value, allocator)
	}
	conn.subscriptions = make(map[string]struct{}, allocator)
	conn.buffered = make([dynamic][]byte, allocator)
	conn.params = slice_clone(CBOR_NULL, allocator)
	return conn
}

@(private)
free_conn :: proc(conn: ^Conn) {
	if conn == nil {
		return
	}
	virtual.arena_destroy(&conn.arena)
	free(conn, runtime.heap_allocator())
}

@(private)
parse_socket_protocols :: proc(conn: ^Conn) {
	allocator := virtual.arena_allocator(&conn.arena)
	header := conn.request.headers["sec-websocket-protocol"]
	encoding_seen := false
	params_seen := false
	for entry in strings.split_iterator(&header, ",") {
		value := strings.trim_space(entry)
		switch {
		case !encoding_seen && strings.has_prefix(value, "rivet_encoding."):
			encoding_seen = true
			switch value[len("rivet_encoding."):] {
			case "json":
				conn.encoding = .Json
			case "cbor":
				conn.encoding = .Cbor
			case "bare":
				conn.encoding = .Bare
			case:
				conn.setup_error = Remote_Error{group = "actor", code = "unsupported_websocket_encoding", message = "unsupported websocket encoding"}
			}
		case !params_seen && strings.has_prefix(value, "rivet_conn_params."):
			params_seen = true
			raw := value[len("rivet_conn_params."):]
			plus_free, _ := strings.replace_all(raw, "+", " ", context.temp_allocator)
			decoded, ok := net.percent_decode(plus_free, context.temp_allocator)
			if !ok {
				conn.setup_error = Remote_Error{group = "actor", code = "invalid_request", message = "Server Error"}
				continue
			}
			params, err := json_text_to_cbor(transmute([]byte)decoded, allocator)
			if err != nil {
				conn.setup_error = Remote_Error{group = "actor", code = "invalid_request", message = "Server Error"}
				continue
			}
			conn.params = params
		}
	}
}

@(private)
http_conn_params :: proc(conn: ^Conn) -> Error {
	header, present := conn.request.headers["x-rivet-conn-params"]
	if !present {
		return nil
	}
	params, err := json_text_to_cbor(transmute([]byte)header, virtual.arena_allocator(&conn.arena))
	if err != nil {
		return Remote_Error{status = 400, group = "actor", code = "invalid_request", message = "x-rivet-conn-params is not valid JSON"}
	}
	conn.params = params
	return nil
}

@(private)
connect_conn :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn, reply: Dispatch_Reply) -> (err: Error, owned: bool) {
	hooks := &instance.definition.hooks
	options := &instance.definition.options
	dispatch: Dispatch
	begin_dispatch(instance, ctx, &dispatch, options.on_before_connect_timeout_ms + options.on_connect_timeout_ms, "onConnect", reply)
	ctx.conn = conn
	if hooks.on_before_connect != nil {
		err = hooks.on_before_connect(hooks.data, ctx, instance.vars, conn.params)
	}
	if err == nil {
		append(&instance.conns, conn)
		sync.atomic_add(&instance.conn_count, 1)
		conn.connected = true
		inspector_connections_changed(instance)
		if hooks.on_connect != nil {
			if connect_err := hooks.on_connect(ctx, instance.vars, conn); connect_err != nil {
				err = connect_err
				remove_conn(instance, conn)
			}
		}
	}
	owned = end_dispatch(instance, ctx, &dispatch)
	if !owned && conn.connected {
		remove_conn(instance, conn)
	}
	return err, owned
}

@(private)
remove_conn :: proc(instance: ^Instance, conn: ^Conn) {
	for candidate, index in instance.conns {
		if candidate == conn {
			ordered_remove(&instance.conns, index)
			if conn.kind != .Inspector {
				sync.atomic_sub(&instance.conn_count, 1)
				inspector_connections_changed(instance)
			}
			break
		}
	}
	conn.connected = false
	clear(&conn.subscriptions)
}

@(private)
release_conn :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn) {
	if conn.released {
		return
	}
	conn.released = true
	was_connected := conn.connected
	remove_conn(instance, conn)
	if was_connected && conn.kind != .Inspector {
		if handler := instance.definition.hooks.on_disconnect; handler != nil {
			disconnect_ctx := ctx^
			disconnect_ctx.conn = conn
			handler(&disconnect_ctx, instance.vars, conn)
		}
	}
	free_conn(conn)
}

@(private)
sweep_conns :: proc(instance: ^Instance, ctx: ^Context) {
	for {
		found: ^Conn
		for conn in instance.conns {
			if conn.closed {
				found = conn
				break
			}
		}
		if found == nil {
			return
		}
		release_conn(instance, ctx, found)
	}
}

@(private)
disconnect_all :: proc(instance: ^Instance, ctx: ^Context, reason: string) {
	for conn in instance.conns {
		if conn.closed {
			continue
		}
		switch conn.kind {
		case .Connect, .Inspector:
			disconnect(conn, reason)
		case .Raw, .Http:
			conn.closed = true
		}
	}
	sweep_conns(instance, ctx)
}

@(private)
reject_conn :: proc(conn: ^Conn, err: Remote_Error) {
	envoy := conn.instance.envoy
	sync.mutex_lock(&envoy.mutex)
	if conn.kind == .Connect {
		send_conn_frame_locked(envoy, conn.key, conn.encoding, encode_error_frame(conn.encoding, err, nil, context.temp_allocator))
	}
	reason := strings.concatenate({err.group, ".", err.code}, context.temp_allocator)
	send_tunnel_locked(envoy, conn.key, protocol.To_Rivet_Web_Socket_Close{code = 1011, reason = reason})
	delete_key(&envoy.sockets, conn.key)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
	conn.closed = true
}

@(private)
run_socket_open :: proc(instance: ^Instance, job: Socket_Open_Job) {
	conn := job.conn
	envoy := instance.envoy
	if !accepting(instance) {
		sync.mutex_lock(&envoy.mutex)
		send_tunnel_locked(envoy, conn.key, protocol.To_Rivet_Web_Socket_Close{code = 1013, reason = "Actor Stopping"})
		delete_key(&envoy.sockets, conn.key)
		sync.mutex_unlock(&envoy.mutex)
		wake(envoy)
		free_conn(conn)
		return
	}
	if setup, failed := conn.setup_error.?; failed {
		code: u16 = 1003 if setup.code == "unsupported_websocket_encoding" else 1011
		reason := "actor.unsupported_websocket_encoding" if code == 1003 else "Server Error"
		sync.mutex_lock(&envoy.mutex)
		send_tunnel_locked(envoy, conn.key, protocol.To_Rivet_Web_Socket_Close{code = code, reason = reason})
		delete_key(&envoy.sockets, conn.key)
		sync.mutex_unlock(&envoy.mutex)
		wake(envoy)
		free_conn(conn)
		return
	}
	ctx := instance.ctx
	ctx.request = &conn.request
	if conn.kind == .Inspector {
		inspector_open(instance, &ctx, conn)
		sweep_conns(instance, &ctx)
		return
	}
	err, owned := connect_conn(instance, &ctx, conn, Conn_Reject_Reply{key = conn.key, encoding = conn.encoding})
	if !owned {
		free_conn(conn)
		return
	}
	send_tunnel(envoy, conn.key, protocol.To_Rivet_Web_Socket_Open{can_hibernate = false})
	if err != nil {
		remote := as_remote_unmasked(err)
		remote.actor = actor_specifier(instance)
		reject_conn(conn, remote)
		free_conn(conn)
		return
	}
	switch conn.kind {
	case .Connect:
		frame, frame_err := encode_init_frame(conn.encoding, instance.ctx.actor_id, conn.id, context.temp_allocator)
		if frame_err != nil {
			close_conn_with(conn, 1011, "actor.init_error")
			break
		}
		send_conn_frame(envoy, conn.key, conn.encoding, frame)
		conn.initialized = true
		for buffered in conn.buffered {
			send_conn_frame(envoy, conn.key, conn.encoding, buffered)
		}
		clear(&conn.buffered)
	case .Raw:
		conn.initialized = true
		if handler := instance.definition.hooks.on_websocket; handler != nil {
			if socket_err := handler(&ctx, instance.vars, conn); socket_err != nil {
				remote := as_remote_unmasked(socket_err)
				close_conn_with(conn, 1011, strings.concatenate({remote.group, ".", remote.code}, context.temp_allocator))
			}
		}
	case .Http, .Inspector:
	}
	sweep_conns(instance, &ctx)
}

@(private)
find_conn :: proc(instance: ^Instance, key: Tunnel_Key) -> ^Conn {
	for conn in instance.conns {
		if conn.key == key && conn.kind != .Http {
			return conn
		}
	}
	return nil
}

@(private)
run_socket_message :: proc(instance: ^Instance, job: Socket_Message_Job) {
	defer delete(job.data, runtime.heap_allocator())
	conn := find_conn(instance, job.key)
	if conn == nil || conn.closed || !accepting(instance) {
		return
	}
	ctx := instance.ctx
	ctx.conn = conn
	defer sweep_conns(instance, &ctx)
	switch conn.kind {
	case .Connect:
		if len(job.data) > instance.definition.options.max_incoming_message_size {
			close_conn_with(conn, 1011, "message.incoming_too_long")
			return
		}
		message, ok := decode_to_server(conn.encoding, job.data)
		if !ok {
			close_conn_with(conn, 1011, "actor.invalid_request")
			return
		}
		switch request in message {
		case To_Server_Action:
			handle_conn_action(instance, &ctx, conn, request)
		case To_Server_Subscription:
			handle_subscription(instance, &ctx, conn, request)
		}
	case .Raw:
		if !job.binary && !utf8.valid_string(string(job.data)) {
			close_conn_with(conn, 1007, "message.invalid_utf8")
			return
		}
		if handler := instance.definition.hooks.on_socket_message; handler != nil {
			handler(&ctx, instance.vars, conn, job.data, job.binary)
		}
	case .Inspector:
		inspector_message(instance, &ctx, conn, job.data, job.binary)
	case .Http:
	}
}

@(private)
run_socket_close :: proc(instance: ^Instance, job: Socket_Close_Job) {
	defer delete(job.reason, runtime.heap_allocator())
	conn := find_conn(instance, job.key)
	if conn == nil {
		return
	}
	ctx := instance.ctx
	ctx.conn = conn
	if !conn.closed && conn.kind == .Raw {
		if handler := instance.definition.hooks.on_socket_close; handler != nil {
			handler(&ctx, instance.vars, conn, job.code, job.reason)
		}
	}
	if conn.kind == .Inspector {
		inspector_close(instance, &ctx, conn)
	}
	conn.closed = true
	sweep_conns(instance, &ctx)
}

@(private)
handle_conn_action :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn, request: To_Server_Action) {
	output, err, owned := invoke_action(instance, ctx, request.name, request.args, Conn_Action_Reply{key = conn.key, encoding = conn.encoding, action_id = request.id})
	if !owned || conn.closed {
		return
	}
	frame: []byte
	if err != nil {
		remote := masked(as_remote(err))
		remote.actor = actor_specifier(instance)
		frame = encode_error_frame(conn.encoding, remote, request.id, context.temp_allocator)
	} else {
		encoded, encode_err := encode_action_response_frame(conn.encoding, request.id, output, context.temp_allocator)
		if encode_err != nil {
			close_conn_with(conn, 1011, "actor.send_failed")
			return
		}
		frame = encoded
	}
	if len(frame) > instance.definition.options.max_outgoing_message_size {
		too_long := Remote_Error{group = "message", code = "outgoing_too_long", message = "Outgoing message too long", actor = actor_specifier(instance)}
		frame = encode_error_frame(conn.encoding, too_long, request.id, context.temp_allocator)
		if len(frame) > instance.definition.options.max_outgoing_message_size {
			close_conn_with(conn, 1011, "message.outgoing_too_long")
			return
		}
	}
	send_conn_frame(instance.envoy, conn.key, conn.encoding, frame)
}

@(private)
handle_subscription :: proc(instance: ^Instance, ctx: ^Context, conn: ^Conn, request: To_Server_Subscription) {
	if !request.subscribe {
		if request.event_name in conn.subscriptions {
			delete_key(&conn.subscriptions, request.event_name)
		}
		return
	}
	if guard, guarded := instance.definition.guards[request.event_name]; guarded {
		if !guard.invoke(guard.handler, ctx, instance.vars, conn) {
			close_conn_with(conn, 1011, "auth.forbidden")
			return
		}
	}
	conn.subscriptions[strings.clone(request.event_name, virtual.arena_allocator(&conn.arena))] = {}
}

@(private)
invoke_action :: proc(instance: ^Instance, ctx: ^Context, name: string, args: []byte, reply: Dispatch_Reply) -> (output: []byte, err: Error, owned: bool) {
	entry, found := instance.definition.actions[name]
	if !found {
		message := strings.concatenate({"Action `", name, "` was not found."}, context.temp_allocator)
		return nil, Remote_Error{status = 404, group = "actor", code = "action_not_found", message = message}, true
	}
	timeout := instance.definition.options.action_timeout_ms
	dispatch: Dispatch
	begin_dispatch(instance, ctx, &dispatch, timeout, "", reply)
	output, err = entry.invoke(entry.handler, ctx, instance.vars, args, context.allocator)
	if err == nil && instance.definition.hooks.on_before_action_response != nil && !sync.atomic_load(&dispatch.claimed) {
		sync.mutex_lock(&instance.envoy.mutex)
		dispatch.deadline_ms = now_ms() + i64(timeout)
		sync.mutex_unlock(&instance.envoy.mutex)
		output, err = instance.definition.hooks.on_before_action_response(ctx, instance.vars, name, output)
	}
	owned = end_dispatch(instance, ctx, &dispatch)
	if err != nil {
		if _, is_remote := err.(Remote_Error); !is_remote {
			log.errorf("rivet: %s.%s failed: %s", instance.ctx.name, name, error_string(err))
		}
	}
	return output, err, owned
}

@(private)
as_remote_unmasked :: proc(err: Error) -> Remote_Error {
	#partial switch value in err {
	case Remote_Error:
		return value
	}
	return {group = "core", code = "internal_error", message = error_string(err)}
}

@(private)
To_Server_Action :: struct {
	id:   u64,
	name: string,
	args: []byte,
}

@(private)
To_Server_Subscription :: struct {
	event_name: string,
	subscribe:  bool,
}

@(private)
To_Server :: union {
	To_Server_Action,
	To_Server_Subscription,
}

@(private)
bare_read_data :: proc(reader: ^bare.Reader) -> (data: []byte, ok: bool) {
	length, length_err := bare.read_uvarint(reader)
	if length_err != nil {
		return nil, false
	}
	bytes, bytes_err := bare.read_bytes(reader, int(length))
	return bytes, bytes_err == nil
}

@(private)
bare_read_string :: proc(reader: ^bare.Reader) -> (text: string, ok: bool) {
	data := bare_read_data(reader) or_return
	return string(data), true
}

@(private)
decode_to_server :: proc(encoding: Encoding, data: []byte) -> (message: To_Server, ok: bool) {
	switch encoding {
	case .Bare:
		if len(data) < 3 {
			return nil, false
		}
		reader := bare.Reader{data = data[2:]}
		tag, tag_err := bare.read_uvarint(&reader)
		if tag_err != nil {
			return nil, false
		}
		switch tag {
		case 0:
			id, id_err := bare.read_uvarint(&reader)
			name, name_ok := bare_read_string(&reader)
			args, args_ok := bare_read_data(&reader)
			if id_err != nil || !name_ok || !args_ok {
				return nil, false
			}
			return To_Server_Action{id = id, name = name, args = args}, true
		case 1:
			name, name_ok := bare_read_string(&reader)
			flag, flag_err := bare.read_bytes(&reader, 1)
			if !name_ok || flag_err != nil || flag[0] > 1 {
				return nil, false
			}
			return To_Server_Subscription{event_name = name, subscribe = flag[0] == 1}, true
		}
		return nil, false
	case .Json:
		parsed, parse_err := json.parse(data, parse_integers = true)
		if parse_err != nil {
			return nil, false
		}
		root, is_root := parsed.(json.Object)
		body, is_body := root["body"].(json.Object)
		if !is_root || !is_body {
			return nil, false
		}
		val, is_val := body["val"].(json.Object)
		if !is_val {
			return nil, false
		}
		switch json_string(body["tag"]) {
		case "ActionRequest":
			id := json_action_id(val["id"]) or_return
			name, is_name := val["name"].(json.String)
			if !is_name {
				return nil, false
			}
			args, args_err := json_to_cbor(val["args"])
			if args_err != nil {
				return nil, false
			}
			return To_Server_Action{id = id, name = string(name), args = args}, true
		case "SubscriptionRequest":
			name, is_name := val["eventName"].(json.String)
			subscribe, is_bool := val["subscribe"].(json.Boolean)
			if !is_name || !is_bool {
				return nil, false
			}
			return To_Server_Subscription{event_name = string(name), subscribe = bool(subscribe)}, true
		}
		return nil, false
	case .Cbor:
		decoded, decode_err := cbor.decode(string(data))
		if decode_err != nil {
			return nil, false
		}
		body := cbor_map_get(decoded, "body") or_return
		tag := cbor_map_get(body, "tag") or_return
		val := cbor_map_get(body, "val") or_return
		switch cbor_text(tag) {
		case "ActionRequest":
			id_value := cbor_map_get(val, "id") or_return
			id := cbor_unsigned(id_value) or_return
			name := cbor_text(cbor_map_get(val, "name") or_return)
			args_value, _ := cbor_map_get(val, "args")
			if args_value == nil {
				args_value = cbor.Nil{}
			}
			args, encode_err := cbor.encode(args_value)
			if encode_err != nil {
				return nil, false
			}
			return To_Server_Action{id = id, name = name, args = args}, true
		case "SubscriptionRequest":
			name := cbor_text(cbor_map_get(val, "eventName") or_return)
			subscribe_value := cbor_map_get(val, "subscribe") or_return
			subscribe, is_bool := subscribe_value.(bool)
			if !is_bool {
				return nil, false
			}
			return To_Server_Subscription{event_name = name, subscribe = subscribe}, true
		}
	}
	return nil, false
}

@(private)
json_action_id :: proc(value: json.Value) -> (id: u64, ok: bool) {
	#partial switch variant in value {
	case json.Integer:
		return u64(variant), variant >= 0
	case json.Float:
		return u64(variant), variant >= 0
	case json.Array:
		if len(variant) == 2 && json_string(variant[0]) == "$BigInt" {
			return strconv.parse_u64(json_string(variant[1]))
		}
	}
	return 0, false
}

@(private)
cbor_unsigned :: proc(value: cbor.Value) -> (result: u64, ok: bool) {
	#partial switch variant in value {
	case u8:
		return u64(variant), true
	case u16:
		return u64(variant), true
	case u32:
		return u64(variant), true
	case u64:
		return variant, true
	}
	return 0, false
}

@(private)
encode_init_frame :: proc(encoding: Encoding, actor_id: string, conn_id: string, allocator := context.allocator) -> (frame: []byte, err: Error) {
	switch encoding {
	case .Bare:
		buffer := make([dynamic]byte, 0, 64, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8), 0)
		bare_write_string(&buffer, actor_id)
		bare_write_string(&buffer, conn_id)
		return buffer[:], nil
	case .Cbor:
		buffer := make([dynamic]byte, 0, 64, allocator)
		write_cbor_envelope(&buffer, "Init", 2)
		write_cbor_text(&buffer, "actorId")
		write_cbor_text(&buffer, actor_id)
		write_cbor_text(&buffer, "connectionId")
		write_cbor_text(&buffer, conn_id)
		return buffer[:], nil
	case .Json:
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"body":{"tag":"Init","val":{"actorId":`)
		write_json_string(&builder, actor_id)
		strings.write_string(&builder, `,"connectionId":`)
		write_json_string(&builder, conn_id)
		strings.write_string(&builder, `}}}`)
		return builder.buf[:], nil
	}
	return nil, .Encode_Failed
}

@(private)
encode_event_frame :: proc(encoding: Encoding, name: string, args: []byte, allocator := context.allocator) -> (frame: []byte, err: Error) {
	switch encoding {
	case .Bare:
		buffer := make([dynamic]byte, 0, len(args) + 32, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8), 3)
		bare_write_string(&buffer, name)
		bare.write_uvarint(&buffer, u64(len(args)))
		append(&buffer, ..args)
		return buffer[:], nil
	case .Cbor:
		buffer := make([dynamic]byte, 0, len(args) + 32, allocator)
		write_cbor_envelope(&buffer, "Event", 2)
		write_cbor_text(&buffer, "name")
		write_cbor_text(&buffer, name)
		write_cbor_text(&buffer, "args")
		append(&buffer, ..(args if len(args) > 0 else CBOR_NULL))
		return buffer[:], nil
	case .Json:
		converted := cbor_to_json(args, context.temp_allocator) or_return
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"body":{"tag":"Event","val":{"name":`)
		write_json_string(&builder, name)
		strings.write_string(&builder, `,"args":`)
		strings.write_bytes(&builder, converted)
		strings.write_string(&builder, `}}}`)
		return builder.buf[:], nil
	}
	return nil, .Encode_Failed
}

@(private)
encode_action_response_frame :: proc(encoding: Encoding, id: u64, output: []byte, allocator := context.allocator) -> (frame: []byte, err: Error) {
	switch encoding {
	case .Bare:
		buffer := make([dynamic]byte, 0, len(output) + 16, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8), 2)
		bare.write_uvarint(&buffer, id)
		bare.write_uvarint(&buffer, u64(len(output)))
		append(&buffer, ..output)
		return buffer[:], nil
	case .Cbor:
		buffer := make([dynamic]byte, 0, len(output) + 48, allocator)
		write_cbor_envelope(&buffer, "ActionResponse", 2)
		write_cbor_text(&buffer, "id")
		write_cbor_u64_full(&buffer, id)
		write_cbor_text(&buffer, "output")
		append(&buffer, ..(output if len(output) > 0 else CBOR_NULL))
		return buffer[:], nil
	case .Json:
		converted := cbor_to_json(output, context.temp_allocator) or_return
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"body":{"tag":"ActionResponse","val":{"id":["$BigInt","`)
		strings.write_u64(&builder, id)
		strings.write_string(&builder, `"],"output":`)
		strings.write_bytes(&builder, converted)
		strings.write_string(&builder, `}}}`)
		return builder.buf[:], nil
	}
	return nil, .Encode_Failed
}

@(private)
encode_error_frame :: proc(encoding: Encoding, err: Remote_Error, action_id: Maybe(u64), allocator := context.allocator) -> []byte {
	switch encoding {
	case .Bare:
		buffer := make([dynamic]byte, 0, 96, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8), 1)
		bare_write_string(&buffer, err.group)
		bare_write_string(&buffer, err.code)
		bare_write_string(&buffer, err.message)
		if len(err.metadata) > 0 {
			append(&buffer, 1)
			bare.write_uvarint(&buffer, u64(len(err.metadata)))
			append(&buffer, ..err.metadata)
		} else {
			append(&buffer, 0)
		}
		if id, has_id := action_id.?; has_id {
			append(&buffer, 1)
			bare.write_uvarint(&buffer, id)
		} else {
			append(&buffer, 0)
		}
		if actor, has_actor := err.actor.?; has_actor {
			append(&buffer, 1)
			bare_write_string(&buffer, actor.actor_id)
			bare.write_uvarint(&buffer, actor.generation)
			if key, has_key := actor.key.?; has_key {
				append(&buffer, 1)
				bare_write_string(&buffer, key)
			} else {
				append(&buffer, 0)
			}
		} else {
			append(&buffer, 0)
		}
		return buffer[:]
	case .Cbor:
		buffer := make([dynamic]byte, 0, 96, allocator)
		count := 4
		if len(err.metadata) > 0 {
			count += 1
		}
		if _, has_actor := err.actor.?; has_actor {
			count += 1
		}
		write_cbor_envelope(&buffer, "Error", count)
		write_cbor_text(&buffer, "group")
		write_cbor_text(&buffer, err.group)
		write_cbor_text(&buffer, "code")
		write_cbor_text(&buffer, err.code)
		write_cbor_text(&buffer, "message")
		write_cbor_text(&buffer, err.message)
		if len(err.metadata) > 0 {
			write_cbor_text(&buffer, "metadata")
			append(&buffer, ..err.metadata)
		}
		if actor, has_actor := err.actor.?; has_actor {
			write_cbor_text(&buffer, "actor")
			write_actor_specifier_cbor(&buffer, actor, full_generation = true)
		}
		write_cbor_text(&buffer, "actionId")
		if id, has_id := action_id.?; has_id {
			write_cbor_u64_full(&buffer, id)
		} else {
			append(&buffer, 0xF6)
		}
		return buffer[:]
	case .Json:
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"body":{"tag":"Error","val":{"group":`)
		write_json_string(&builder, err.group)
		strings.write_string(&builder, `,"code":`)
		write_json_string(&builder, err.code)
		strings.write_string(&builder, `,"message":`)
		write_json_string(&builder, err.message)
		if len(err.metadata) > 0 {
			if converted, convert_err := cbor_to_json(err.metadata, context.temp_allocator); convert_err == nil {
				strings.write_string(&builder, `,"metadata":`)
				strings.write_bytes(&builder, converted)
			}
		}
		if actor, has_actor := err.actor.?; has_actor {
			strings.write_string(&builder, `,"actor":`)
			write_actor_specifier_json(&builder, actor)
		}
		strings.write_string(&builder, `,"actionId":`)
		if id, has_id := action_id.?; has_id {
			strings.write_string(&builder, `["$BigInt","`)
			strings.write_u64(&builder, id)
			strings.write_string(&builder, `"]`)
		} else {
			strings.write_string(&builder, "null")
		}
		strings.write_string(&builder, `}}}`)
		return builder.buf[:]
	}
	return nil
}

@(private)
write_cbor_envelope :: proc(buffer: ^[dynamic]byte, tag: string, fields: int) {
	write_cbor_header(buffer, 5, 1)
	write_cbor_text(buffer, "body")
	write_cbor_header(buffer, 5, 2)
	write_cbor_text(buffer, "tag")
	write_cbor_text(buffer, tag)
	write_cbor_text(buffer, "val")
	write_cbor_header(buffer, 5, u64(fields))
}

@(private)
bare_write_string :: proc(buffer: ^[dynamic]byte, text: string) {
	bare.write_uvarint(buffer, u64(len(text)))
	append(buffer, text)
}
