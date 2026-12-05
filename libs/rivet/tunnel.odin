package rivet

import "base:runtime"
import "core:fmt"
import "core:mem/virtual"
import "core:net"
import "core:strings"
import "core:sync"
import "libs:http"
import "libs:rivet/protocol"

Stream :: struct {
	envoy:    ^Envoy,
	key:      Tunnel_Key,
	state:    ^Response_Stream,
	finished: bool,
}

@(private)
Exchange :: struct {
	tunnel:   ^Tunnel_Request,
	dispatch: ^Dispatch,
	stream:   ^Stream,
}

respond_stream :: proc(ctx: ^Context, status: int, headers: map[string]string) -> (stream: ^Stream, ok: bool) {
	exchange := ctx.exchange
	if exchange == nil || exchange.stream != nil {
		return nil, false
	}
	if exchange.dispatch != nil && !claim(exchange.dispatch) {
		return nil, false
	}
	instance := ctx.instance
	envoy := instance.envoy
	key := exchange.tunnel.key
	heap := runtime.heap_allocator()
	state := new(Response_Stream, heap)
	state.key = key
	all_headers := make(map[string]string, context.temp_allocator)
	for name, value in headers {
		all_headers[name] = value
	}
	add_actor_headers(instance, &all_headers)
	sync.mutex_lock(&envoy.mutex)
	envoy.streams[key] = state
	send_tunnel_locked(envoy, key, protocol.To_Rivet_Response_Start{status = u16(status), headers = all_headers, stream = true})
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
	stream = new_clone(Stream{envoy = envoy, key = key, state = state}, context.allocator)
	exchange.stream = stream
	return stream, true
}

stream_write :: proc(stream: ^Stream, data: []byte) -> bool {
	if stream.finished {
		return false
	}
	envoy := stream.envoy
	remaining := data
	for len(remaining) > 0 {
		chunk := remaining[:min(len(remaining), STREAM_CHUNK)]
		sync.mutex_lock(&envoy.mutex)
		for !stream.state.aborted && stream.state.sent + u64(len(chunk)) - stream.state.consumed > RESPONSE_WINDOW {
			sync.cond_wait_with_timeout(&stream.state.cond, &envoy.mutex, REQUEST_TIMEOUT)
		}
		if stream.state.aborted {
			sync.mutex_unlock(&envoy.mutex)
			return false
		}
		stream.state.sent += u64(len(chunk))
		send_tunnel_locked(envoy, stream.key, protocol.To_Rivet_Response_Chunk{body = chunk, finish = false})
		sync.mutex_unlock(&envoy.mutex)
		wake(envoy)
		remaining = remaining[len(chunk):]
	}
	return true
}

stream_write_string :: proc(stream: ^Stream, text: string) -> bool {
	return stream_write(stream, transmute([]byte)text)
}

stream_end :: proc(stream: ^Stream) {
	if stream.finished {
		return
	}
	stream.finished = true
	envoy := stream.envoy
	sync.mutex_lock(&envoy.mutex)
	if !stream.state.aborted {
		send_tunnel_locked(envoy, stream.key, protocol.To_Rivet_Response_Chunk{finish = true})
	}
	if current, found := envoy.streams[stream.key]; found && current == stream.state {
		delete_key(&envoy.streams, stream.key)
	}
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
	free(stream.state, runtime.heap_allocator())
	stream.state = nil
}

@(private)
handle_tunnel :: proc(envoy: ^Envoy, message: protocol.To_Envoy_Tunnel_Message) {
	key := Tunnel_Key{gateway_id = message.message_id.gateway_id, request_id = message.message_id.request_id}
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	defer wake(envoy)
	switch value in message.message_kind {
	case protocol.To_Envoy_Request_Start:
		instance, code := admit(envoy, value.actor_id, value.actor_generation)
		if instance == nil {
			send_unavailable_locked(envoy, key, code)
			return
		}
		request := new_request(key, instance, value)
		sync.atomic_add(&instance.http_active, 1)
		if body, has_body := value.body.?; has_body {
			append(&request.body, ..body)
		}
		if !value.stream {
			request.dispatched = true
			envoy.requests[key] = request
			push_job(instance, request)
			return
		}
		envoy.requests[key] = request
	case protocol.To_Envoy_Request_Chunk:
		request, ok := envoy.requests[key]
		if !ok || request.dispatched {
			return
		}
		append(&request.body, ..value.body)
		request.consumed += u64(len(value.body))
		if request.consumed - request.acknowledged >= BODY_WINDOW_STEP {
			request.acknowledged = request.consumed
			send_tunnel_locked(envoy, key, protocol.To_Rivet_Request_Body_Window_Update{consumed_bytes = request.consumed})
		}
		if value.finish {
			instance, found := envoy.live[request.serial]
			if !found || instance.phase > .Grace {
				delete_key(&envoy.requests, key)
				if found {
					sync.atomic_sub(&instance.http_active, 1)
				}
				send_unavailable_locked(envoy, key, "envoy.actor_not_found")
				free_request(request)
				return
			}
			request.dispatched = true
			push_job(instance, request)
		}
	case protocol.To_Envoy_Request_Abort, protocol.To_Envoy_Request_Body_Cancel:
		if request, ok := envoy.requests[key]; ok {
			if request.dispatched {
				request.aborted = true
			} else {
				delete_key(&envoy.requests, key)
				if instance, found := envoy.live[request.serial]; found {
					sync.atomic_sub(&instance.http_active, 1)
				}
				free_request(request)
			}
		}
		if stream, ok := envoy.streams[key]; ok {
			stream.aborted = true
			sync.cond_broadcast(&stream.cond)
		}
	case protocol.To_Envoy_Response_Body_Window_Update:
		if stream, ok := envoy.streams[key]; ok {
			stream.consumed = max(stream.consumed, value.consumed_bytes)
			sync.cond_broadcast(&stream.cond)
		}
	case protocol.To_Envoy_Web_Socket_Open:
		instance, code := admit(envoy, value.actor_id, value.actor_generation)
		if instance == nil {
			send_tunnel_locked(envoy, key, protocol.To_Rivet_Web_Socket_Close{code = 1011, reason = code})
			return
		}
		if instance.phase > .Grace {
			send_tunnel_locked(envoy, key, protocol.To_Rivet_Web_Socket_Close{code = 1013, reason = "Actor Stopping"})
			return
		}
		path, _ := http.split_target(value.path)
		kind := Conn_Kind.Raw
		switch {
		case path == "/connect":
			kind = .Connect
		case path == "/inspector/connect":
			kind = .Inspector
		case instance.definition.hooks.on_websocket == nil:
			send_tunnel_locked(envoy, key, protocol.To_Rivet_Web_Socket_Close{code = 1011, reason = "Server Error"})
			return
		}
		conn := new_conn(kind, key, instance, "GET", value.path, value.headers)
		parse_socket_protocols(conn)
		envoy.sockets[key] = instance.serial
		push_job(instance, Socket_Open_Job{conn = conn})
	case protocol.To_Envoy_Web_Socket_Message:
		serial, ok := envoy.sockets[key]
		if !ok {
			return
		}
		if instance, found := envoy.live[serial]; found {
			push_job(instance, Socket_Message_Job{key = key, data = slice_clone(value.data, runtime.heap_allocator()), binary = value.binary})
		}
	case protocol.To_Envoy_Web_Socket_Close:
		serial, ok := envoy.sockets[key]
		if !ok {
			return
		}
		delete_key(&envoy.sockets, key)
		code, _ := value.code.?
		reason, _ := value.reason.?
		if instance, found := envoy.live[serial]; found {
			push_job(instance, Socket_Close_Job{key = key, code = code, reason = strings.clone(reason, runtime.heap_allocator())})
		}
	}
}

@(private)
admit :: proc(envoy: ^Envoy, actor_id: string, generation: Maybe(u32)) -> (instance: ^Instance, code: string) {
	current, found := envoy.instances[actor_id]
	if !found || current.phase > .Grace {
		return nil, "envoy.actor_not_found"
	}
	if expected, has := generation.?; has && expected != current.ctx.generation {
		return nil, "envoy.actor_generation_mismatch"
	}
	return current, ""
}

@(private)
new_request :: proc(key: Tunnel_Key, instance: ^Instance, start: protocol.To_Envoy_Request_Start) -> ^Tunnel_Request {
	request := new(Tunnel_Request, runtime.heap_allocator())
	request.key = key
	request.serial = instance.serial
	_ = virtual.arena_init_growing(&request.arena)
	allocator := virtual.arena_allocator(&request.arena)
	path, query := http.split_target(start.path)
	request.request = {
		method  = strings.clone(start.method, allocator),
		path    = strings.clone(path, allocator),
		query   = strings.clone(query, allocator),
		headers = make(map[string]string, allocator),
	}
	for name, value in start.headers {
		request.request.headers[strings.to_lower(name, allocator)] = strings.clone(value, allocator)
	}
	request.body = make([dynamic]byte, allocator)
	return request
}

@(private)
free_request :: proc(request: ^Tunnel_Request) {
	virtual.arena_destroy(&request.arena)
	free(request, runtime.heap_allocator())
}

@(private)
finish_request :: proc(instance: ^Instance, tunnel: ^Tunnel_Request) {
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	if current, found := envoy.requests[tunnel.key]; found && current == tunnel {
		delete_key(&envoy.requests, tunnel.key)
	}
	sync.mutex_unlock(&envoy.mutex)
	sync.atomic_sub(&instance.http_active, 1)
	sync.atomic_store(&instance.last_active_ms, now_ms())
	free_request(tunnel)
	wake(envoy)
}

@(private)
send_tunnel :: proc(envoy: ^Envoy, key: Tunnel_Key, kind: protocol.To_Rivet_Tunnel_Message_Kind) {
	sync.mutex_lock(&envoy.mutex)
	send_tunnel_locked(envoy, key, kind)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
send_tunnel_locked :: proc(envoy: ^Envoy, key: Tunnel_Key, kind: protocol.To_Rivet_Tunnel_Message_Kind) {
	enqueue_locked(envoy, protocol.To_Rivet_Tunnel_Message{message_id = {gateway_id = key.gateway_id, request_id = key.request_id}, message_kind = kind})
}

@(private)
send_response_locked :: proc(envoy: ^Envoy, key: Tunnel_Key, status: int, headers: map[string]string, body: []byte) {
	all_headers := make(map[string]string, context.temp_allocator)
	for name, value in headers {
		all_headers[name] = value
	}
	has_body := status >= 200 && status != 204 && status != 304
	if has_body {
		all_headers["content-length"] = fmt.tprint(len(body))
	}
	start := protocol.To_Rivet_Response_Start{status = u16(status), headers = all_headers, stream = false}
	if has_body {
		start.body = body
	}
	send_tunnel_locked(envoy, key, start)
}

@(private)
send_error_response_locked :: proc(envoy: ^Envoy, key: Tunnel_Key, encoding: Encoding, err: Remote_Error) {
	headers := make(map[string]string, context.temp_allocator)
	headers["content-type"] = content_type(encoding)
	if actor, has_actor := err.actor.?; has_actor {
		headers["x-rivet-actor"] = actor.actor_id
		headers["x-rivet-actor-generation"] = fmt.tprint(actor.generation)
		if key_text, has_key := actor.key.?; has_key {
			headers["x-rivet-actor-key"] = key_text
		}
	}
	status := err.status if err.status > 0 else error_status(err.group, err.code)
	send_response_locked(envoy, key, status, headers, error_body(encoding, err, context.temp_allocator))
}

@(private)
send_unavailable_locked :: proc(envoy: ^Envoy, key: Tunnel_Key, code: string) {
	headers := make(map[string]string, context.temp_allocator)
	headers["content-type"] = "application/json"
	headers["x-rivet-error"] = code
	group, _, name := strings.partition(code, ".")
	body := fmt.tprintf(`{{"group":"%s","code":"%s","message":"actor is not running on this envoy"}}`, group, name)
	send_response_locked(envoy, key, 503, headers, transmute([]byte)body)
}

@(private)
add_actor_headers :: proc(instance: ^Instance, headers: ^map[string]string) {
	headers["x-rivet-actor"] = instance.ctx.actor_id
	headers["x-rivet-actor-generation"] = fmt.tprint(instance.ctx.generation)
	if key, has_key := instance.ctx.key_text.?; has_key {
		headers["x-rivet-actor-key"] = key
	}
}

@(private)
run_request :: proc(instance: ^Instance, tunnel: ^Tunnel_Request) {
	defer finish_request(instance, tunnel)
	if sync.atomic_load(&tunnel.aborted) {
		return
	}
	envoy := instance.envoy
	if !accepting(instance) {
		sync.mutex_lock(&envoy.mutex)
		send_unavailable_locked(envoy, tunnel.key, "envoy.actor_not_found")
		sync.mutex_unlock(&envoy.mutex)
		return
	}
	request := &tunnel.request
	request.body = tunnel.body[:]
	exchange := Exchange {
		tunnel = tunnel,
	}
	ctx := instance.ctx
	ctx.request = request
	ctx.exchange = &exchange
	response: http.Response
	http.response_init(&response)
	replied := route_request(instance, &ctx, request, &response)
	if stream := exchange.stream; stream != nil {
		stream_end(stream)
		replied = true
	}
	sweep_conns(instance, &ctx)
	if replied || sync.atomic_load(&tunnel.aborted) {
		return
	}
	add_actor_headers(instance, &response.headers)
	sync.mutex_lock(&envoy.mutex)
	send_response_locked(envoy, tunnel.key, response.status, response.headers, response.body[:])
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
respond_error :: proc(instance: ^Instance, key: Tunnel_Key, encoding: Encoding, err: Remote_Error) {
	remote := err
	remote.actor = actor_specifier(instance)
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	send_error_response_locked(envoy, key, encoding, remote)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
route_request :: proc(instance: ^Instance, ctx: ^Context, request: ^http.Request, response: ^http.Response) -> (replied: bool) {
	path := request.path
	key := ctx.exchange.tunnel.key
	encoding := encoding_from_header(request.headers["x-rivet-encoding"])
	if path == "/request" || strings.has_prefix(path, "/request/") {
		return run_user_request(instance, ctx, request, response)
	}
	if strings.has_prefix(path, "/inspector/") {
		return handle_inspector_request(instance, ctx, request, response)
	}
	if strings.has_prefix(path, "/action/") {
		run_http_action(instance, ctx, request, encoding)
		return true
	}
	switch path {
	case "/metadata", "/health", "/":
		if request.method != "GET" {
			respond_error(instance, key, encoding, {group = "actor", code = "method_not_allowed", message = fmt.tprintf("Method %s is not allowed for %s", request.method, path)})
			return true
		}
		switch path {
		case "/metadata":
			http.respond_json(response, 200, transmute([]byte)string(`{"runtime":"rivetkit","version":"3.1.1","type":"odin"}`))
		case "/health":
			http.respond(response, 200, transmute([]byte)string("ok"), "text/plain; charset=utf-8")
		case:
			http.respond(response, 200, transmute([]byte)string("This is an RivetKit actor.\n\nLearn more at https://rivetkit.org"), "text/plain; charset=utf-8")
		}
		return false
	}
	respond_error(instance, key, encoding, {group = "actor", code = "not_found", message = fmt.tprintf("route `%s` was not found", path)})
	return true
}

@(private)
run_user_request :: proc(instance: ^Instance, ctx: ^Context, request: ^http.Request, response: ^http.Response) -> (replied: bool) {
	handler := instance.definition.hooks.on_request
	key := ctx.exchange.tunnel.key
	if handler == nil {
		respond_error(instance, key, .Json, {group = "actor", code = "not_found", message = "this actor has no request handler"})
		return true
	}
	request.path = request.path[len("/request"):]
	if request.path == "" {
		request.path = "/"
	}
	dispatch: Dispatch
	begin_dispatch(instance, ctx, &dispatch, instance.definition.options.action_timeout_ms, "", Http_Reply{key = key, encoding = .Json})
	ctx.exchange.dispatch = &dispatch
	handler(ctx, instance.vars, request, response)
	ctx.exchange.dispatch = nil
	owned := end_dispatch(instance, ctx, &dispatch)
	if ctx.exchange.stream != nil {
		return true
	}
	return !owned
}

@(private)
run_http_action :: proc(instance: ^Instance, ctx: ^Context, request: ^http.Request, encoding: Encoding) {
	key := ctx.exchange.tunnel.key
	options := &instance.definition.options
	if request.method != "POST" {
		respond_error(instance, key, encoding, {group = "actor", code = "method_not_allowed", message = "actions must be called with POST"})
		return
	}
	segment := request.path[len("/action/"):]
	name, decoded := net.percent_decode(segment, context.temp_allocator)
	if !decoded || segment == "" || strings.contains_rune(segment, '/') {
		respond_error(instance, key, encoding, {group = "actor", code = "not_found", message = fmt.tprintf("route `%s` was not found", request.path)})
		return
	}
	if len(request.body) > options.max_incoming_message_size {
		respond_error(instance, key, encoding, {group = "message", code = "incoming_too_long", message = "Incoming message too long"})
		return
	}
	args, args_err := action_args_from_body(encoding, request.body)
	if args_err != nil {
		respond_error(instance, key, encoding, {group = "actor", code = "invalid_request", message = "the action arguments could not be decoded"})
		return
	}
	conn := new_conn(.Http, key, instance, request.method, request.path, request.headers)
	if params_err := http_conn_params(conn); params_err != nil {
		free_conn(conn)
		respond_error(instance, key, encoding, as_remote(params_err))
		return
	}
	reply := Http_Reply{key = key, encoding = encoding}
	connect_err, connect_owned := connect_conn(instance, ctx, conn, reply)
	if !connect_owned {
		free_conn(conn)
		return
	}
	if connect_err != nil {
		free_conn(conn)
		respond_error(instance, key, encoding, masked(as_remote(connect_err)))
		return
	}
	output, err, owned := invoke_action(instance, ctx, name, args, reply)
	conn.closed = true
	sweep_conns(instance, ctx)
	if !owned {
		return
	}
	if err != nil {
		respond_error(instance, key, encoding, masked(as_remote(err)))
		return
	}
	body, body_err := action_body_from_output(encoding, output)
	if body_err != nil {
		respond_error(instance, key, encoding, as_remote(internal_error()))
		return
	}
	if len(body) > options.max_outgoing_message_size {
		respond_error(instance, key, encoding, {group = "message", code = "outgoing_too_long", message = "Outgoing message too long"})
		return
	}
	headers := make(map[string]string, context.temp_allocator)
	headers["content-type"] = content_type(encoding)
	add_actor_headers(instance, &headers)
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	send_response_locked(envoy, key, 200, headers, body)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}
