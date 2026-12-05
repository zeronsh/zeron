package rivet

import "base:runtime"
import "core:encoding/cbor"
import "core:encoding/json"
import "core:fmt"
import "core:log"
import "core:net"
import "core:strings"
import "core:sync"
import "core:sys/posix"
import "core:thread"
import "core:time"
import "libs:bare"
import "libs:websocket"

CONN_OPEN_TIMEOUT_MS :: 20_000
CONN_RETRY_MIN_MS :: 250
CONN_RETRY_MAX_MS :: 30_000

Conn_Status :: enum {
	Idle,
	Connecting,
	Connected,
	Disconnected,
}

Conn_Options :: struct {
	on_status: proc(status: Conn_Status, data: rawptr),
	on_error:  proc(err: Remote_Error, data: rawptr),
	data:      rawptr,
}

Subscription :: distinct u64

Actor_Conn :: struct($Tag: typeid, $Input: typeid, $Params: typeid) {
	session: Conn_Session,
}

connect :: proc(handle: Handle($Tag, $Input, $Params), options: Conn_Options = {}, allocator := context.allocator) -> (conn: ^Actor_Conn(Tag, Input, Params), err: Error) {
	conn = new(Actor_Conn(Tag, Input, Params), allocator)
	if conn == nil {
		return nil, .Failed
	}
	url := conn_gateway_url(handle, context.temp_allocator)
	if !session_open(&conn.session, url, handle.params, handle.client, handle.lookup, options, allocator) {
		free(conn, allocator)
		return nil, .Failed
	}
	return conn, nil
}

conn_call :: proc(conn: ^Actor_Conn($Tag, $Input, $Params), action: Action(Tag, $Args, $Result), args: Args, allocator := context.allocator) -> (result: Result, err: Error) {
	encoded := encode_args(args, context.temp_allocator) or_return
	output := session_call(&conn.session, action.name, encoded, allocator) or_return
	defer delete(output, conn.session.allocator)
	decode_value(output, &result, allocator) or_return
	return result, nil
}

on :: proc(conn: ^Actor_Conn($Tag, $Input, $Params), event: Event(Tag, $Payload), handler: proc(payload: Payload, data: $D), data: D) -> Subscription {
	invoke :: proc(listener: ^Conn_Listener, args: []byte) {
		payload: Payload
		if err := decode_args(args, &payload, context.temp_allocator); err != nil {
			log.warnf("rivet: event %s could not be decoded: %s", listener.name, error_string(err))
			return
		}
		handler := (proc(payload: Payload, data: D))(listener.handler)
		when size_of(D) == 0 {
			handler(payload, D{})
		} else {
			handler(payload, (^D)(listener.data)^)
		}
	}
	box: rawptr
	when size_of(D) > 0 {
		box = new_clone(data, conn.session.allocator)
	}
	return session_on(&conn.session, event.name, invoke, rawptr(handler), box)
}

off :: proc(conn: ^Actor_Conn($Tag, $Input, $Params), subscription: Subscription) {
	session_off(&conn.session, subscription)
}

conn_status :: proc(conn: ^Actor_Conn($Tag, $Input, $Params)) -> Conn_Status {
	sync.mutex_lock(&conn.session.mutex)
	defer sync.mutex_unlock(&conn.session.mutex)
	return conn.session.status
}

dispose :: proc(conn: ^Actor_Conn($Tag, $Input, $Params)) {
	allocator := conn.session.allocator
	session_dispose(&conn.session)
	free(conn, allocator)
}

@(private)
Conn_Session :: struct {
	allocator:        runtime.Allocator,
	logger:           log.Logger,
	encoding:         Encoding,
	lookup:           Lookup,
	timeout_ms:       int,
	options:          Conn_Options,
	url:              string,
	protocols:        []string,
	mutex:            sync.Mutex,
	callers_done:     sync.Cond,
	wake:             [2]posix.FD,
	piped:            bool,
	worker:           ^thread.Thread,
	worker_id:        int,
	status:           Conn_Status,
	disposed:         bool,
	callers:          int,
	open_error:       Maybe(Remote_Error),
	next_action_id:   u64,
	next_listener_id: u64,
	pending:          map[u64]^Conn_Call,
	queue:            [dynamic]Conn_Queued,
	outbox:           [dynamic][]byte,
	listeners:        [dynamic]Conn_Listener,
	retired:          [dynamic]Conn_Listener,
	dispatching:      bool,
}

@(private)
Conn_Call :: struct {
	done:     sync.Sema,
	output:   []byte,
	err:      Error,
	finished: bool,
}

@(private)
Conn_Queued :: struct {
	id:    u64,
	frame: []byte,
}

@(private)
Conn_Listener :: struct {
	id:      u64,
	name:    string,
	invoke:  proc(listener: ^Conn_Listener, args: []byte),
	handler: rawptr,
	data:    rawptr,
}

@(private)
Conn_Fault :: struct {
	remote:     Remote_Error,
	plain:      bool,
	dispatched: bool,
}

@(private)
Attempt_End :: enum {
	Disposed,
	Failed,
	Lost,
}

@(private)
Frame_Step :: enum {
	None,
	Opened,
	Failed,
}

@(private)
conn_gateway_url :: proc(handle: Handle($Tag, $Input, $Params), allocator := context.allocator) -> string {
	url := gateway_url(handle, "/connect", context.temp_allocator)
	token := handle.client.token
	if token == "" {
		return strings.clone(url, allocator)
	}
	encoded_token := net.percent_encode(token, context.temp_allocator)
	if handle.lookup == .Id {
		prefix := strings.concatenate({handle.client.endpoint, "/gateway/", net.percent_encode(handle.id, context.temp_allocator)}, context.temp_allocator)
		if strings.has_prefix(url, prefix) {
			return strings.concatenate({prefix, "@", encoded_token, url[len(prefix):]}, allocator)
		}
	}
	return strings.concatenate({url, "&rvt-token=", encoded_token}, allocator)
}

@(private)
conn_protocols :: proc(encoding: Encoding, params: string, allocator := context.allocator) -> []string {
	protocols := make([dynamic]string, 0, 3, allocator)
	append(&protocols, strings.clone("rivet", allocator))
	append(&protocols, strings.concatenate({"rivet_encoding.", encoding_name(encoding)}, allocator))
	switch strings.trim_space(params) {
	case "", "null", "false", "0", `""`:
	case:
		append(&protocols, strings.concatenate({"rivet_conn_params.", net.percent_encode(params, context.temp_allocator)}, allocator))
	}
	return protocols[:]
}

@(private)
session_open :: proc(session: ^Conn_Session, url: string, params: string, client: Client, lookup: Lookup, options: Conn_Options, allocator: runtime.Allocator) -> bool {
	session.allocator = allocator
	session.logger = context.logger
	session.encoding = client.encoding
	session.lookup = lookup
	session.timeout_ms = client.timeout_ms
	session.options = options
	session.url = strings.clone(url, allocator)
	session.protocols = conn_protocols(client.encoding, params, allocator)
	session.pending = make(map[u64]^Conn_Call, allocator)
	session.queue = make([dynamic]Conn_Queued, allocator)
	session.outbox = make([dynamic][]byte, allocator)
	session.listeners = make([dynamic]Conn_Listener, allocator)
	session.retired = make([dynamic]Conn_Listener, allocator)
	if posix.pipe(&session.wake) != .OK {
		session_release(session)
		return false
	}
	session.piped = true
	posix.fcntl(session.wake[0], .SETFL, posix.O_NONBLOCK)
	posix.fcntl(session.wake[1], .SETFL, posix.O_NONBLOCK)
	session.status = .Connecting
	context.allocator = allocator
	session.worker = thread.create_and_start_with_poly_data(session, session_worker)
	if session.worker == nil {
		session_release(session)
		return false
	}
	return true
}

@(private)
session_release :: proc(session: ^Conn_Session) {
	allocator := session.allocator
	delete(session.url, allocator)
	for protocol in session.protocols {
		delete(protocol, allocator)
	}
	delete(session.protocols, allocator)
	delete(session.pending)
	for queued in session.queue {
		delete(queued.frame, allocator)
	}
	delete(session.queue)
	for frame in session.outbox {
		delete(frame, allocator)
	}
	delete(session.outbox)
	for listener in session.listeners {
		release_listener(listener, allocator)
	}
	delete(session.listeners)
	for listener in session.retired {
		release_listener(listener, allocator)
	}
	delete(session.retired)
	if open, failed := session.open_error.?; failed {
		free_remote(open, allocator)
	}
	if session.piped {
		posix.close(session.wake[0])
		posix.close(session.wake[1])
	}
}

@(private)
release_listener :: proc(listener: Conn_Listener, allocator: runtime.Allocator) {
	delete(listener.name, allocator)
	if listener.data != nil {
		free(listener.data, allocator)
	}
}

@(private)
session_dispose :: proc(session: ^Conn_Session) {
	assert(sync.atomic_load(&session.worker_id) != sync.current_thread_id(), "rivet: dispose cannot run inside a connection handler")
	sync.mutex_lock(&session.mutex)
	session.disposed = true
	sync.mutex_unlock(&session.mutex)
	wake_session(session)
	thread.destroy(session.worker)
	sync.mutex_lock(&session.mutex)
	for _, call in session.pending {
		call.err = Transport_Error.Closed
		call.finished = true
		sync.sema_post(&call.done)
	}
	clear(&session.pending)
	for session.callers > 0 {
		sync.cond_wait(&session.callers_done, &session.mutex)
	}
	sync.mutex_unlock(&session.mutex)
	session_release(session)
}

@(private)
wake_session :: proc(session: ^Conn_Session) {
	byte_value := u8(1)
	posix.write(session.wake[1], &byte_value, 1)
}

@(private)
session_disposed :: proc(session: ^Conn_Session) -> bool {
	sync.mutex_lock(&session.mutex)
	defer sync.mutex_unlock(&session.mutex)
	return session.disposed
}

@(private)
session_call :: proc(session: ^Conn_Session, name: string, args: []byte, allocator: runtime.Allocator) -> (output: []byte, err: Error) {
	if sync.atomic_load(&session.worker_id) == sync.current_thread_id() {
		return nil, Transport_Error.Failed
	}
	sync.mutex_lock(&session.mutex)
	if session.disposed {
		sync.mutex_unlock(&session.mutex)
		return nil, Transport_Error.Closed
	}
	if open, failed := session.open_error.?; failed {
		sync.mutex_unlock(&session.mutex)
		return nil, clone_remote(open, allocator)
	}
	id := session.next_action_id
	session.next_action_id += 1
	frame, frame_err := encode_action_request_frame(session.encoding, id, name, args, session.allocator)
	if frame_err != nil {
		sync.mutex_unlock(&session.mutex)
		return nil, frame_err
	}
	call := new(Conn_Call, session.allocator)
	defer free(call, session.allocator)
	session.pending[id] = call
	if session.status == .Connected {
		append(&session.outbox, frame)
	} else {
		append(&session.queue, Conn_Queued{id = id, frame = frame})
	}
	session.callers += 1
	sync.mutex_unlock(&session.mutex)
	wake_session(session)

	if session.timeout_ms > 0 {
		sync.sema_wait_with_timeout(&call.done, time.Duration(session.timeout_ms) * time.Millisecond)
	} else {
		sync.sema_wait(&call.done)
	}

	sync.mutex_lock(&session.mutex)
	if !call.finished {
		delete_key(&session.pending, id)
		for queued, index in session.queue {
			if queued.id == id {
				delete(queued.frame, session.allocator)
				ordered_remove(&session.queue, index)
				break
			}
		}
		call.err = Transport_Error.Timed_Out
	}
	session.callers -= 1
	if session.callers == 0 {
		sync.cond_broadcast(&session.callers_done)
	}
	sync.mutex_unlock(&session.mutex)

	if call.err != nil {
		err = clone_error(call.err, allocator)
		free_error(call.err, session.allocator)
		return nil, err
	}
	return call.output, nil
}

@(private)
session_on :: proc(session: ^Conn_Session, name: string, invoke: proc(listener: ^Conn_Listener, args: []byte), handler: rawptr, data: rawptr) -> Subscription {
	sync.mutex_lock(&session.mutex)
	session.next_listener_id += 1
	id := session.next_listener_id
	first := !has_listener(session, name)
	append(&session.listeners, Conn_Listener{id = id, name = strings.clone(name, session.allocator), invoke = invoke, handler = handler, data = data})
	sent := first && enqueue_subscription_locked(session, name, true)
	sync.mutex_unlock(&session.mutex)
	if sent {
		wake_session(session)
	}
	return Subscription(id)
}

@(private)
session_off :: proc(session: ^Conn_Session, subscription: Subscription) {
	sync.mutex_lock(&session.mutex)
	sent := false
	for listener, index in session.listeners {
		if listener.id != u64(subscription) {
			continue
		}
		ordered_remove(&session.listeners, index)
		if !has_listener(session, listener.name) {
			sent = enqueue_subscription_locked(session, listener.name, false)
		}
		if session.dispatching {
			append(&session.retired, listener)
		} else {
			release_listener(listener, session.allocator)
		}
		break
	}
	sync.mutex_unlock(&session.mutex)
	if sent {
		wake_session(session)
	}
}

@(private)
has_listener :: proc(session: ^Conn_Session, name: string) -> bool {
	for listener in session.listeners {
		if listener.name == name {
			return true
		}
	}
	return false
}

@(private)
enqueue_subscription_locked :: proc(session: ^Conn_Session, name: string, subscribe: bool) -> bool {
	if session.disposed || session.status != .Connected {
		return false
	}
	append(&session.outbox, encode_subscription_request_frame(session.encoding, name, subscribe, session.allocator))
	return true
}

@(private)
session_worker :: proc(session: ^Conn_Session) {
	context.allocator = session.allocator
	context.logger = session.logger
	sync.atomic_store(&session.worker_id, sync.current_thread_id())
	session_run(session)
	free_all(context.temp_allocator)
	set_status(session, .Idle)
}

@(private)
session_run :: proc(session: ^Conn_Session) {
	reconnect: for {
		set_status(session, .Connecting)
		attempt := 0
		for {
			free_all(context.temp_allocator)
			if session_disposed(session) {
				return
			}
			fault, end := run_attempt(session)
			switch end {
			case .Disposed:
				return
			case .Lost:
				if is_terminal_close(fault) {
					sync.mutex_lock(&session.mutex)
					session.open_error = clone_remote(fault.remote, session.allocator)
					sync.mutex_unlock(&session.mutex)
					set_status(session, .Idle)
					return
				}
				continue reconnect
			case .Failed:
				if !retryable_open_failure(session, fault) {
					fail_terminally(session, &fault)
					return
				}
				delay := retry_hint_ms(fault.remote) + retry_delay_ms(attempt)
				attempt += 1
				if !sleep_session(session, delay) {
					return
				}
			}
		}
	}
}

@(private)
run_attempt :: proc(session: ^Conn_Session) -> (fault: Conn_Fault, end: Attempt_End) {
	deadline := now_ms() + CONN_OPEN_TIMEOUT_MS
	socket, dial_err := websocket.dial(session.url, {protocols = session.protocols, timeout_ms = CONN_OPEN_TIMEOUT_MS}, session.allocator)
	if session_disposed(session) {
		if dial_err == nil {
			websocket.close(socket, 1000, "Disposed")
		}
		return {}, .Disposed
	}
	if dial_err != nil {
		return socket_ended(session, 1006, "", false, false)
	}
	connected := false
	for {
		for {
			message, found, next_err := websocket.next(socket)
			if next_err != nil {
				websocket.destroy(socket)
				return socket_ended(session, 1006, "", false, connected)
			}
			if !found {
				break
			}
			if message.opcode == .Close {
				code, reason := websocket.close_code(message)
				reason = strings.clone(reason, context.temp_allocator)
				websocket.destroy(socket)
				return socket_ended(session, code, reason, true, connected)
			}
			step, step_fault := handle_conn_frame(session, message.data, connected)
			switch step {
			case .None:
			case .Opened:
				connected = true
			case .Failed:
				websocket.close(socket, 1000, "Connection opening failed")
				return step_fault, .Failed
			}
		}
		if !connected && now_ms() >= deadline {
			websocket.close(socket, 1000, "Connect timeout")
			message := fmt.tprintf("Connection did not open within %d ms", CONN_OPEN_TIMEOUT_MS)
			return {remote = {group = "client", code = "connection_open_timeout", message = message}}, .Failed
		}
		if !flush_conn_outbox(session, socket) {
			websocket.destroy(socket)
			return socket_ended(session, 1006, "", false, connected)
		}
		free_all(context.temp_allocator)
		timeout_ms := -1 if connected else int(max(deadline - now_ms(), 0))
		descriptors := [2]posix.pollfd{{fd = socket.socket, events = {.IN}}, {fd = session.wake[0], events = {.IN}}}
		posix.poll(raw_data(descriptors[:]), 2, i32(timeout_ms))
		if .IN in descriptors[1].revents {
			drain_pipe(session.wake[0])
		}
		if session_disposed(session) {
			websocket.close(socket, 1000, "Disposed")
			return {}, .Disposed
		}
		if descriptors[0].revents != {} && websocket.fill(socket) != nil {
			websocket.destroy(socket)
			return socket_ended(session, 1006, "", false, connected)
		}
	}
}

@(private)
socket_ended :: proc(session: ^Conn_Session, code: u16, reason: string, clean: bool, was_connected: bool) -> (fault: Conn_Fault, end: Attempt_End) {
	fault = close_fault(code, reason, clean, was_connected)
	sync.mutex_lock(&session.mutex)
	for frame in session.outbox {
		delete(frame, session.allocator)
	}
	clear(&session.outbox)
	sync.mutex_unlock(&session.mutex)
	set_status(session, .Disconnected)
	if !was_connected && !fault.plain && stale_reconnect(session, fault.remote) {
		return fault, .Failed
	}
	reject_pending(session, fault)
	dispatch_error(session, &fault)
	return fault, Attempt_End.Lost if was_connected else Attempt_End.Failed
}

@(private)
handle_conn_frame :: proc(session: ^Conn_Session, data: []byte, connected: bool) -> (step: Frame_Step, fault: Conn_Fault) {
	message, ok := decode_to_client(session.encoding, data, context.temp_allocator)
	if !ok {
		log.warn("rivet: could not decode a connection message")
		return .None, {}
	}
	switch value in message {
	case Client_Init:
		if connected {
			return .None, {}
		}
		session_opened(session)
		return .Opened, {}
	case Client_Error:
		if id, has_id := value.action_id.?; has_id {
			complete_call(session, id, nil, value.error)
			return .None, {}
		}
		fault = Conn_Fault{remote = value.error}
		if !connected && stale_reconnect(session, fault.remote) {
			return .Failed, fault
		}
		reject_pending(session, fault)
		dispatch_error(session, &fault)
		return Frame_Step.Failed if !connected else Frame_Step.None, fault
	case Client_Action_Response:
		complete_call(session, value.id, value.output, nil)
	case Client_Event:
		dispatch_event(session, value.name, value.args)
	}
	return .None, {}
}

@(private)
session_opened :: proc(session: ^Conn_Session) {
	sync.mutex_lock(&session.mutex)
	previous := session.status
	session.status = .Connected
	for listener, index in session.listeners {
		seen := false
		for earlier in session.listeners[:index] {
			if earlier.name == listener.name {
				seen = true
				break
			}
		}
		if !seen {
			append(&session.outbox, encode_subscription_request_frame(session.encoding, listener.name, true, session.allocator))
		}
	}
	for queued in session.queue {
		append(&session.outbox, queued.frame)
	}
	clear(&session.queue)
	sync.mutex_unlock(&session.mutex)
	notify_status(session, previous, .Connected)
}

@(private)
complete_call :: proc(session: ^Conn_Session, id: u64, output: []byte, err: Maybe(Remote_Error)) {
	sync.mutex_lock(&session.mutex)
	defer sync.mutex_unlock(&session.mutex)
	call, found := session.pending[id]
	if !found {
		log.warnf("rivet: no action in flight for id %d", id)
		return
	}
	delete_key(&session.pending, id)
	if remote, failed := err.?; failed {
		call.err = clone_remote(remote, session.allocator)
	} else {
		call.output = slice_clone(output, session.allocator)
	}
	call.finished = true
	sync.sema_post(&call.done)
}

@(private)
reject_pending :: proc(session: ^Conn_Session, fault: Conn_Fault) {
	sync.mutex_lock(&session.mutex)
	defer sync.mutex_unlock(&session.mutex)
	for _, call in session.pending {
		call.err = fault_error(fault, session.allocator)
		call.finished = true
		sync.sema_post(&call.done)
	}
	clear(&session.pending)
	for queued in session.queue {
		delete(queued.frame, session.allocator)
	}
	clear(&session.queue)
}

@(private)
dispatch_error :: proc(session: ^Conn_Session, fault: ^Conn_Fault) {
	if fault.plain {
		return
	}
	fault.dispatched = true
	if session.options.on_error != nil {
		session.options.on_error(fault.remote, session.options.data)
	}
}

@(private)
dispatch_event :: proc(session: ^Conn_Session, name: string, args: []byte) {
	sync.mutex_lock(&session.mutex)
	snapshot := make([dynamic]Conn_Listener, 0, 4, context.temp_allocator)
	for listener in session.listeners {
		if listener.name == name {
			append(&snapshot, listener)
		}
	}
	session.dispatching = len(snapshot) > 0
	sync.mutex_unlock(&session.mutex)
	if len(snapshot) == 0 {
		return
	}
	for &listener in snapshot {
		listener.invoke(&listener, args)
	}
	sync.mutex_lock(&session.mutex)
	session.dispatching = false
	for listener in session.retired {
		release_listener(listener, session.allocator)
	}
	clear(&session.retired)
	sync.mutex_unlock(&session.mutex)
}

@(private)
fail_terminally :: proc(session: ^Conn_Session, fault: ^Conn_Fault) {
	if fault.plain {
		message := strings.concatenate({"Failed to open connection: ", fault.remote.message}, context.temp_allocator)
		fault^ = {remote = {group = "client", code = "connection_open_failed", message = message}}
	}
	sync.mutex_lock(&session.mutex)
	session.open_error = clone_remote(fault.remote, session.allocator)
	sync.mutex_unlock(&session.mutex)
	reject_pending(session, fault^)
	if !fault.dispatched {
		dispatch_error(session, fault)
	}
	set_status(session, .Idle)
}

@(private)
set_status :: proc(session: ^Conn_Session, status: Conn_Status) {
	sync.mutex_lock(&session.mutex)
	previous := session.status
	session.status = status
	sync.mutex_unlock(&session.mutex)
	notify_status(session, previous, status)
}

@(private)
notify_status :: proc(session: ^Conn_Session, previous: Conn_Status, status: Conn_Status) {
	if previous != status && session.options.on_status != nil {
		session.options.on_status(status, session.options.data)
	}
}

@(private)
sleep_session :: proc(session: ^Conn_Session, delay_ms: int) -> bool {
	deadline := now_ms() + i64(delay_ms)
	for {
		if session_disposed(session) {
			return false
		}
		remaining := deadline - now_ms()
		if remaining <= 0 {
			return true
		}
		descriptor := posix.pollfd{fd = session.wake[0], events = {.IN}}
		posix.poll(&descriptor, 1, i32(remaining))
		if .IN in descriptor.revents {
			drain_pipe(session.wake[0])
		}
	}
}

@(private)
flush_conn_outbox :: proc(session: ^Conn_Session, socket: ^websocket.Conn) -> bool {
	sync.mutex_lock(&session.mutex)
	if len(session.outbox) == 0 {
		sync.mutex_unlock(&session.mutex)
		return true
	}
	frames := session.outbox
	session.outbox = make([dynamic][]byte, 0, len(frames), session.allocator)
	sync.mutex_unlock(&session.mutex)
	defer delete(frames)
	opcode: websocket.Opcode = .Text if session.encoding == .Json else .Binary
	ok := true
	for frame in frames {
		if ok && websocket.write(socket, opcode, frame) != nil {
			ok = false
		}
		delete(frame, session.allocator)
	}
	return ok
}

@(private)
retry_delay_ms :: proc(attempt: int) -> int {
	return min(CONN_RETRY_MIN_MS << uint(clamp(attempt, 0, 16)), CONN_RETRY_MAX_MS)
}

@(private)
retry_hint_ms :: proc(err: Remote_Error) -> int {
	if len(err.metadata) == 0 {
		return 0
	}
	decoded, decode_err := cbor.decode(string(err.metadata), allocator = context.temp_allocator)
	if decode_err != nil {
		return 0
	}
	value := cbor_map_get(decoded, "retry_after_ms") or_else nil
	hint := cbor_unsigned(value) or_else 0
	return int(hint)
}

@(private)
parse_close_reason :: proc(reason: string) -> (group: string, code: string, suffix: string, ok: bool) {
	main, _, rest := strings.partition(reason, "#")
	suffix, _, _ = strings.partition(rest, "#")
	after: string
	group, _, after = strings.partition(main, ".")
	code, _, _ = strings.partition(after, ".")
	return group, code, suffix, group != "" && code != ""
}

@(private)
close_fault :: proc(code: u16, reason: string, clean: bool, was_connected: bool) -> Conn_Fault {
	if group, error_code, suffix, parsed := parse_close_reason(reason); parsed {
		fault := Conn_Fault {
			remote = {group = group, code = error_code, message = strings.concatenate({"Connection closed: ", reason}, context.temp_allocator)},
		}
		if strings.has_prefix(suffix, "retry_after_ms=") {
			if hint, valid := parse_digits(suffix[len("retry_after_ms="):]); valid {
				buffer := make([dynamic]byte, 0, 32, context.temp_allocator)
				write_cbor_header(&buffer, 5, 1)
				write_cbor_text(&buffer, "retry_after_ms")
				write_cbor_header(&buffer, 0, hint)
				fault.remote.metadata = buffer[:]
			}
		}
		return fault
	}
	message := fmt.tprintf("%s (code: %d, reason: %s)", "Connection closed" if clean else "Connection lost", code, reason)
	if !was_connected && code == 1006 {
		return {remote = {group = "client", code = "connection_open_interrupted", message = message}}
	}
	return {remote = {message = message}, plain = true}
}

@(private)
parse_digits :: proc(text: string) -> (value: u64, ok: bool) {
	if text == "" {
		return 0, false
	}
	for character in transmute([]byte)text {
		if character < '0' || character > '9' {
			return 0, false
		}
		value = value * 10 + u64(character - '0')
	}
	return value, true
}

@(private)
is_terminal_close :: proc(fault: Conn_Fault) -> bool {
	if fault.plain {
		return false
	}
	err := fault.remote
	return (err.group == "actor" && err.code == "destroyed") || is_invalid_token(err.group, err.code)
}

@(private)
is_invalid_token :: proc(group, code: string) -> bool {
	return group == "auth" && (code == "invalid_token" || code == "token_expired")
}

@(private)
is_stale_actor_error :: proc(group, code: string) -> bool {
	if group != "actor" {
		return false
	}
	switch code {
	case "not_found", "starting", "stopping", "not_configured", "dropped_reply":
		return true
	}
	return strings.has_prefix(code, "destroyed_")
}

@(private)
stale_reconnect :: proc(session: ^Conn_Session, err: Remote_Error) -> bool {
	if session.lookup == .Id || !is_stale_actor_error(err.group, err.code) {
		return false
	}
	return !(err.code == "not_found" && session.lookup == .Get)
}

@(private)
retryable_open_failure :: proc(session: ^Conn_Session, fault: Conn_Fault) -> bool {
	if fault.plain {
		return false
	}
	err := fault.remote
	if err.group == "client" && (err.code == "connection_open_timeout" || err.code == "connection_open_interrupted") {
		return true
	}
	return stale_reconnect(session, err) || is_lifecycle_reconnect(err)
}

@(private)
is_lifecycle_reconnect :: proc(err: Remote_Error) -> bool {
	switch err.group {
	case "actor":
		switch err.code {
		case "restarting", "migrating_from_v2", "stopped":
			return true
		case "internal_error":
			return err.message == "Actor is stopping"
		case "stopping":
			return err.message == "Actor stopping: Cannot accept new connections while actor is stopping"
		}
	case "guard":
		switch err.code {
		case "service_unavailable", "actor_wake_retries_exceeded", "actor_stopped_while_waiting", "tunnel_request_aborted", "tunnel_message_timeout", "tunnel_response_closed", "gateway_response_start_timeout":
			return true
		}
	case "ups":
		return err.code == "consumer_closed"
	case "depot":
		return err.code == "request_deadline_exceeded"
	case "ws":
		return err.code == "going_away"
	}
	return false
}

@(private)
fault_error :: proc(fault: Conn_Fault, allocator: runtime.Allocator) -> Error {
	if fault.plain {
		return Transport_Error.Disconnected
	}
	return clone_remote(fault.remote, allocator)
}

@(private)
clone_remote :: proc(err: Remote_Error, allocator: runtime.Allocator) -> Remote_Error {
	result := Remote_Error {
		status   = err.status,
		group    = strings.clone(err.group, allocator),
		code     = strings.clone(err.code, allocator),
		message  = strings.clone(err.message, allocator),
		metadata = slice_clone(err.metadata, allocator),
	}
	if actor, has_actor := err.actor.?; has_actor {
		cloned := Actor_Specifier {
			actor_id   = strings.clone(actor.actor_id, allocator),
			generation = actor.generation,
		}
		if key, has_key := actor.key.?; has_key {
			cloned.key = strings.clone(key, allocator)
		}
		result.actor = cloned
	}
	return result
}

@(private)
free_remote :: proc(err: Remote_Error, allocator: runtime.Allocator) {
	delete(err.group, allocator)
	delete(err.code, allocator)
	delete(err.message, allocator)
	delete(err.metadata, allocator)
	if actor, has_actor := err.actor.?; has_actor {
		delete(actor.actor_id, allocator)
		if key, has_key := actor.key.?; has_key {
			delete(key, allocator)
		}
	}
}

@(private)
clone_error :: proc(err: Error, allocator: runtime.Allocator) -> Error {
	if remote, is_remote := err.(Remote_Error); is_remote {
		return clone_remote(remote, allocator)
	}
	return err
}

@(private)
free_error :: proc(err: Error, allocator: runtime.Allocator) {
	if remote, is_remote := err.(Remote_Error); is_remote {
		free_remote(remote, allocator)
	}
}

@(private)
Client_Init :: struct {
	actor_id:      string,
	connection_id: string,
}

@(private)
Client_Error :: struct {
	error:     Remote_Error,
	action_id: Maybe(u64),
}

@(private)
Client_Action_Response :: struct {
	id:     u64,
	output: []byte,
}

@(private)
Client_Event :: struct {
	name: string,
	args: []byte,
}

@(private)
To_Client :: union {
	Client_Init,
	Client_Error,
	Client_Action_Response,
	Client_Event,
}

@(private)
encode_action_request_frame :: proc(encoding: Encoding, id: u64, name: string, args: []byte, allocator := context.allocator) -> (frame: []byte, err: Error) {
	switch encoding {
	case .Bare:
		buffer := make([dynamic]byte, 0, len(args) + len(name) + 16, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8), 0)
		bare.write_uvarint(&buffer, id)
		bare_write_string(&buffer, name)
		bare.write_uvarint(&buffer, u64(len(args)))
		append(&buffer, ..args)
		return buffer[:], nil
	case .Cbor:
		buffer := make([dynamic]byte, 0, len(args) + len(name) + 64, allocator)
		write_cbor_envelope(&buffer, "ActionRequest", 3)
		write_cbor_text(&buffer, "id")
		write_cbor_u64_full(&buffer, id)
		write_cbor_text(&buffer, "name")
		write_cbor_text(&buffer, name)
		write_cbor_text(&buffer, "args")
		append(&buffer, ..(args if len(args) > 0 else CBOR_NULL))
		return buffer[:], nil
	case .Json:
		converted := cbor_to_json(args, context.temp_allocator) or_return
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"body":{"tag":"ActionRequest","val":{"id":["$BigInt","`)
		strings.write_u64(&builder, id)
		strings.write_string(&builder, `"],"name":`)
		write_json_string(&builder, name)
		strings.write_string(&builder, `,"args":`)
		strings.write_bytes(&builder, converted)
		strings.write_string(&builder, `}}}`)
		return builder.buf[:], nil
	}
	return nil, .Encode_Failed
}

@(private)
encode_subscription_request_frame :: proc(encoding: Encoding, name: string, subscribe: bool, allocator := context.allocator) -> []byte {
	switch encoding {
	case .Bare:
		buffer := make([dynamic]byte, 0, len(name) + 8, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8), 1)
		bare_write_string(&buffer, name)
		append(&buffer, 1 if subscribe else 0)
		return buffer[:]
	case .Cbor:
		buffer := make([dynamic]byte, 0, len(name) + 64, allocator)
		write_cbor_envelope(&buffer, "SubscriptionRequest", 2)
		write_cbor_text(&buffer, "eventName")
		write_cbor_text(&buffer, name)
		write_cbor_text(&buffer, "subscribe")
		append(&buffer, 0xF5 if subscribe else 0xF4)
		return buffer[:]
	case .Json:
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"body":{"tag":"SubscriptionRequest","val":{"eventName":`)
		write_json_string(&builder, name)
		strings.write_string(&builder, `,"subscribe":true}}}` if subscribe else `,"subscribe":false}}}`)
		return builder.buf[:]
	}
	return nil
}

@(private)
decode_to_client :: proc(encoding: Encoding, data: []byte, allocator := context.allocator) -> (message: To_Client, ok: bool) {
	switch encoding {
	case .Bare:
		return decode_to_client_bare(data, allocator)
	case .Cbor:
		return decode_to_client_cbor(data, allocator)
	case .Json:
		return decode_to_client_json(data, allocator)
	}
	return nil, false
}

@(private)
decode_to_client_bare :: proc(data: []byte, allocator: runtime.Allocator) -> (message: To_Client, ok: bool) {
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
		actor_id := bare_take_string(&reader, allocator) or_return
		connection_id := bare_take_string(&reader, allocator) or_return
		return Client_Init{actor_id = actor_id, connection_id = connection_id}, true
	case 1:
		result: Client_Error
		result.error.group = bare_take_string(&reader, allocator) or_return
		result.error.code = bare_take_string(&reader, allocator) or_return
		result.error.message = bare_take_string(&reader, allocator) or_return
		if bare_take_present(&reader) or_return {
			result.error.metadata = bare_take_data(&reader, allocator) or_return
		}
		if bare_take_present(&reader) or_return {
			result.action_id = bare_take_uint(&reader) or_return
		}
		if bare_take_present(&reader) or_return {
			actor: Actor_Specifier
			actor.actor_id = bare_take_string(&reader, allocator) or_return
			actor.generation = bare_take_uint(&reader) or_return
			if bare_take_present(&reader) or_return {
				actor.key = bare_take_string(&reader, allocator) or_return
			}
			result.error.actor = actor
		}
		return result, true
	case 2:
		id := bare_take_uint(&reader) or_return
		output := bare_take_data(&reader, allocator) or_return
		return Client_Action_Response{id = id, output = output}, true
	case 3:
		name := bare_take_string(&reader, allocator) or_return
		args := bare_take_data(&reader, allocator) or_return
		return Client_Event{name = name, args = args}, true
	}
	return nil, false
}

@(private)
decode_to_client_cbor :: proc(data: []byte, allocator: runtime.Allocator) -> (message: To_Client, ok: bool) {
	decoded, decode_err := cbor.decode(string(data), allocator = context.temp_allocator)
	if decode_err != nil {
		return nil, false
	}
	body := cbor_map_get(decoded, "body") or_return
	tag := cbor_map_get(body, "tag") or_return
	val := cbor_map_get(body, "val") or_return
	switch cbor_text(tag) {
	case "Init":
		actor_id := cbor_string(val, "actorId", allocator) or_return
		connection_id := cbor_string(val, "connectionId", allocator) or_return
		return Client_Init{actor_id = actor_id, connection_id = connection_id}, true
	case "Error":
		result: Client_Error
		result.error.group = cbor_string(val, "group", allocator) or_return
		result.error.code = cbor_string(val, "code", allocator) or_return
		result.error.message = cbor_string(val, "message", allocator) or_return
		if metadata, has_metadata := cbor_map_get(val, "metadata"); has_metadata {
			result.error.metadata = cbor_bytes(metadata, allocator) or_return
		}
		if action_id, has_action_id := cbor_map_get(val, "actionId"); has_action_id {
			if _, is_null := action_id.(cbor.Nil); !is_null {
				result.action_id = cbor_unsigned(action_id) or_return
			}
		}
		if actor_value, has_actor := cbor_map_get(val, "actor"); has_actor {
			actor: Actor_Specifier
			actor.actor_id = cbor_string(actor_value, "actorId", allocator) or_return
			actor.generation = cbor_unsigned(cbor_map_get(actor_value, "generation") or_return) or_return
			if key, has_key := cbor_map_get(actor_value, "key"); has_key {
				if text, is_text := key.(^cbor.Text); is_text {
					actor.key = strings.clone(text^, allocator)
				}
			}
			result.error.actor = actor
		}
		return result, true
	case "ActionResponse":
		id := cbor_unsigned(cbor_map_get(val, "id") or_return) or_return
		output := cbor_bytes(cbor_map_get(val, "output") or_else cbor.Nil{}, allocator) or_return
		return Client_Action_Response{id = id, output = output}, true
	case "Event":
		name := cbor_string(val, "name", allocator) or_return
		args := cbor_bytes(cbor_map_get(val, "args") or_else cbor.Nil{}, allocator) or_return
		return Client_Event{name = name, args = args}, true
	}
	return nil, false
}

@(private)
decode_to_client_json :: proc(data: []byte, allocator: runtime.Allocator) -> (message: To_Client, ok: bool) {
	parsed, parse_err := json.parse(data, parse_integers = true, allocator = context.temp_allocator)
	if parse_err != nil {
		return nil, false
	}
	root, is_root := parsed.(json.Object)
	if !is_root {
		return nil, false
	}
	body, is_body := root["body"].(json.Object)
	if !is_body {
		return nil, false
	}
	val, is_val := body["val"].(json.Object)
	if !is_val {
		return nil, false
	}
	switch json_string(body["tag"]) {
	case "Init":
		actor_id := json_field_string(val, "actorId", allocator) or_return
		connection_id := json_field_string(val, "connectionId", allocator) or_return
		return Client_Init{actor_id = actor_id, connection_id = connection_id}, true
	case "Error":
		result: Client_Error
		result.error.group = json_field_string(val, "group", allocator) or_return
		result.error.code = json_field_string(val, "code", allocator) or_return
		result.error.message = json_field_string(val, "message", allocator) or_return
		if metadata, has_metadata := val["metadata"]; has_metadata {
			if _, is_null := metadata.(json.Null); !is_null {
				converted, convert_err := json_to_cbor(metadata, allocator)
				if convert_err != nil {
					return nil, false
				}
				result.error.metadata = converted
			}
		}
		if action_id, has_action_id := val["actionId"]; has_action_id {
			if _, is_null := action_id.(json.Null); !is_null {
				result.action_id = json_action_id(action_id) or_return
			}
		}
		if actor, has_actor := val["actor"].(json.Object); has_actor {
			result.error.actor = parse_json_actor(actor, allocator)
		}
		return result, true
	case "ActionResponse":
		id := json_action_id(val["id"]) or_return
		output := json_field_cbor(val, "output", allocator) or_return
		return Client_Action_Response{id = id, output = output}, true
	case "Event":
		name := json_field_string(val, "name", allocator) or_return
		args := json_field_cbor(val, "args", allocator) or_return
		return Client_Event{name = name, args = args}, true
	}
	return nil, false
}

@(private)
bare_take_string :: proc(reader: ^bare.Reader, allocator: runtime.Allocator) -> (text: string, ok: bool) {
	data := bare_take_data(reader, allocator) or_return
	return string(data), true
}

@(private)
bare_take_data :: proc(reader: ^bare.Reader, allocator: runtime.Allocator) -> (data: []byte, ok: bool) {
	length, length_err := bare.read_uvarint(reader)
	if length_err != nil || length > u64(len(reader.data)) {
		return nil, false
	}
	bytes, bytes_err := bare.read_bytes(reader, int(length))
	if bytes_err != nil {
		return nil, false
	}
	return slice_clone(bytes, allocator), true
}

@(private)
bare_take_uint :: proc(reader: ^bare.Reader) -> (value: u64, ok: bool) {
	result, err := bare.read_uvarint(reader)
	return result, err == nil
}

@(private)
bare_take_present :: proc(reader: ^bare.Reader) -> (present: bool, ok: bool) {
	flag, err := bare.read_bytes(reader, 1)
	if err != nil || flag[0] > 1 {
		return false, false
	}
	return flag[0] == 1, true
}

@(private)
cbor_string :: proc(object: cbor.Value, name: string, allocator: runtime.Allocator) -> (text: string, ok: bool) {
	value := cbor_map_get(object, name) or_return
	found, is_text := value.(^cbor.Text)
	if !is_text {
		return "", false
	}
	return strings.clone(found^, allocator), true
}

@(private)
cbor_bytes :: proc(value: cbor.Value, allocator: runtime.Allocator) -> (data: []byte, ok: bool) {
	encoded, encode_err := cbor.encode(value, allocator = allocator)
	return encoded, encode_err == nil
}

@(private)
json_field_string :: proc(object: json.Object, name: string, allocator: runtime.Allocator) -> (text: string, ok: bool) {
	value, is_string := object[name].(json.String)
	if !is_string {
		return "", false
	}
	return strings.clone(string(value), allocator), true
}

@(private)
json_field_cbor :: proc(object: json.Object, name: string, allocator: runtime.Allocator) -> (data: []byte, ok: bool) {
	value, present := object[name]
	if !present {
		return slice_clone(CBOR_NULL, allocator), true
	}
	converted, convert_err := json_to_cbor(value, allocator)
	return converted, convert_err == nil
}
