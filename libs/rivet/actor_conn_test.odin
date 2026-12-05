package rivet

import "base:runtime"
import "core:bytes"
import "core:crypto/legacy/sha1"
import "core:encoding/base64"
import "core:encoding/endian"
import "core:fmt"
import "core:net"
import "core:strings"
import "core:sync"
import "core:testing"
import "core:thread"
import "core:time"

@(private = "file")
Loop_Actor :: struct {}

@(private = "file")
Loop_Params :: struct {
	room: string,
}

@(private = "file")
Loop_Increment :: struct {
	amount: i64,
}

@(private = "file")
Loop_Tick :: struct {
	count: i64,
	label: string,
}

@(private = "file")
loop_actor :: Actor(Loop_Actor, None, Loop_Params){name = "loop"}

@(private = "file")
loop_increment :: Action(Loop_Actor, Loop_Increment, i64){name = "increment"}

@(private = "file")
loop_tick :: Event(Loop_Actor, Loop_Tick){name = "tick"}

@(private = "file")
SPEC_INIT :: []byte{0x04, 0x00, 0x00, 0x02, 0x61, 0x31, 0x02, 0x63, 0x31}

@(private = "file")
SPEC_ACTION_REQUEST :: []byte{0x04, 0x00, 0x00, 0xAC, 0x02, 0x03, 0x69, 0x6E, 0x63, 0x02, 0x81, 0x01}

@(private = "file")
SPEC_SUBSCRIPTION :: []byte{0x04, 0x00, 0x01, 0x04, 0x74, 0x69, 0x63, 0x6B, 0x01}

@(private = "file")
SPEC_ACTION_RESPONSE :: []byte{0x04, 0x00, 0x02, 0x00, 0x01, 0x02}

@(private = "file")
SPEC_EVENT :: []byte{0x04, 0x00, 0x03, 0x04, 0x74, 0x69, 0x63, 0x6B, 0x02, 0x81, 0x05}

@(private = "file")
SPEC_ERROR :: []byte {
	0x04, 0x00, 0x01,
	0x04, 0x75, 0x73, 0x65, 0x72,
	0x0A, 0x75, 0x73, 0x65, 0x72, 0x5F, 0x65, 0x72, 0x72, 0x6F, 0x72,
	0x04, 0x6E, 0x6F, 0x70, 0x65,
	0x00,
	0x01, 0x07,
	0x01, 0x01, 0x61, 0x01, 0x01, 0x01, 0x6B,
}

@(private = "file")
SPEC_CBOR_INIT :: []byte {
	0xA1, 0x64, 0x62, 0x6F, 0x64, 0x79,
	0xA2, 0x63, 0x74, 0x61, 0x67, 0x64, 0x49, 0x6E, 0x69, 0x74,
	0x63, 0x76, 0x61, 0x6C, 0xA2,
	0x67, 0x61, 0x63, 0x74, 0x6F, 0x72, 0x49, 0x64, 0x61, 0x61,
	0x6C, 0x63, 0x6F, 0x6E, 0x6E, 0x65, 0x63, 0x74, 0x69, 0x6F, 0x6E, 0x49, 0x64, 0x61, 0x63,
}

@(private = "file")
SPEC_CBOR_ACTION_RESPONSE :: []byte {
	0xA1, 0x64, 0x62, 0x6F, 0x64, 0x79,
	0xA2, 0x63, 0x74, 0x61, 0x67,
	0x6E, 0x41, 0x63, 0x74, 0x69, 0x6F, 0x6E, 0x52, 0x65, 0x73, 0x70, 0x6F, 0x6E, 0x73, 0x65,
	0x63, 0x76, 0x61, 0x6C, 0xA2,
	0x62, 0x69, 0x64, 0x1B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
	0x66, 0x6F, 0x75, 0x74, 0x70, 0x75, 0x74, 0x02,
}

@(private = "file")
CBOR_ACTION_REQUEST :: []byte {
	0xA1, 0x64, 'b', 'o', 'd', 'y',
	0xA2, 0x63, 't', 'a', 'g',
	0x6D, 'A', 'c', 't', 'i', 'o', 'n', 'R', 'e', 'q', 'u', 'e', 's', 't',
	0x63, 'v', 'a', 'l', 0xA3,
	0x62, 'i', 'd', 0x1B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x2C,
	0x64, 'n', 'a', 'm', 'e', 0x63, 'i', 'n', 'c',
	0x64, 'a', 'r', 'g', 's', 0x81, 0x01,
}

@(private = "file")
CBOR_SUBSCRIPTION :: []byte {
	0xA1, 0x64, 'b', 'o', 'd', 'y',
	0xA2, 0x63, 't', 'a', 'g',
	0x73, 'S', 'u', 'b', 's', 'c', 'r', 'i', 'p', 't', 'i', 'o', 'n', 'R', 'e', 'q', 'u', 'e', 's', 't',
	0x63, 'v', 'a', 'l', 0xA2,
	0x69, 'e', 'v', 'e', 'n', 't', 'N', 'a', 'm', 'e', 0x64, 't', 'i', 'c', 'k',
	0x69, 's', 'u', 'b', 's', 'c', 'r', 'i', 'b', 'e', 0xF5,
}

@(test)
bare_frames_match_spec_bytes :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	request, request_err := encode_action_request_frame(.Bare, 300, "inc", {0x81, 0x01})
	testing.expect(t, request_err == nil)
	testing.expect(t, bytes.equal(request, SPEC_ACTION_REQUEST))
	testing.expect(t, bytes.equal(encode_subscription_request_frame(.Bare, "tick", true), SPEC_SUBSCRIPTION))

	init, _ := encode_init_frame(.Bare, "a1", "c1")
	testing.expect(t, bytes.equal(init, SPEC_INIT))
	response, _ := encode_action_response_frame(.Bare, 0, {0x02})
	testing.expect(t, bytes.equal(response, SPEC_ACTION_RESPONSE))
	event, _ := encode_event_frame(.Bare, "tick", {0x81, 0x05})
	testing.expect(t, bytes.equal(event, SPEC_EVENT))
	spec_error := Remote_Error{group = "user", code = "user_error", message = "nope", actor = Actor_Specifier{actor_id = "a", generation = 1, key = "k"}}
	testing.expect(t, bytes.equal(encode_error_frame(.Bare, spec_error, u64(7)), SPEC_ERROR))

	message, ok := decode_to_client(.Bare, SPEC_INIT)
	testing.expect(t, ok)
	testing.expect_value(t, message.(Client_Init), Client_Init{actor_id = "a1", connection_id = "c1"})

	message, ok = decode_to_client(.Bare, SPEC_ACTION_RESPONSE)
	testing.expect(t, ok)
	answer := message.(Client_Action_Response)
	testing.expect_value(t, answer.id, 0)
	testing.expect(t, bytes.equal(answer.output, {0x02}))

	message, ok = decode_to_client(.Bare, SPEC_EVENT)
	testing.expect(t, ok)
	tick := message.(Client_Event)
	testing.expect_value(t, tick.name, "tick")
	testing.expect(t, bytes.equal(tick.args, {0x81, 0x05}))

	message, ok = decode_to_client(.Bare, SPEC_ERROR)
	testing.expect(t, ok)
	failure := message.(Client_Error)
	testing.expect_value(t, failure.action_id.? or_else 0, 7)
	testing.expect_value(t, failure.error.group, "user")
	testing.expect_value(t, failure.error.code, "user_error")
	testing.expect_value(t, failure.error.message, "nope")
	testing.expect(t, failure.error.metadata == nil)
	actor, has_actor := failure.error.actor.?
	testing.expect(t, has_actor)
	testing.expect_value(t, actor.actor_id, "a")
	testing.expect_value(t, actor.generation, 1)
	testing.expect_value(t, actor.key.? or_else "", "k")

	spec_error_bytes := SPEC_ERROR
	_, truncated := decode_to_client(.Bare, spec_error_bytes[:len(spec_error_bytes) - 1])
	testing.expect(t, !truncated)
}

@(test)
cbor_frames_match_spec_bytes :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	request, request_err := encode_action_request_frame(.Cbor, 300, "inc", {0x81, 0x01})
	testing.expect(t, request_err == nil)
	testing.expect(t, bytes.equal(request, CBOR_ACTION_REQUEST))
	testing.expect(t, bytes.equal(encode_subscription_request_frame(.Cbor, "tick", true), CBOR_SUBSCRIPTION))

	init, _ := encode_init_frame(.Cbor, "a", "c")
	testing.expect(t, bytes.equal(init, SPEC_CBOR_INIT))
	response, _ := encode_action_response_frame(.Cbor, 0, {0x02})
	testing.expect(t, bytes.equal(response, SPEC_CBOR_ACTION_RESPONSE))

	message, ok := decode_to_client(.Cbor, SPEC_CBOR_INIT)
	testing.expect(t, ok)
	testing.expect_value(t, message.(Client_Init), Client_Init{actor_id = "a", connection_id = "c"})

	message, ok = decode_to_client(.Cbor, SPEC_CBOR_ACTION_RESPONSE)
	testing.expect(t, ok)
	answer := message.(Client_Action_Response)
	testing.expect_value(t, answer.id, 0)
	testing.expect(t, bytes.equal(answer.output, {0x02}))
}

@(test)
json_frames_match_spec_text :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	request, request_err := encode_action_request_frame(.Json, 0, "inc", {0x81, 0x01})
	testing.expect(t, request_err == nil)
	testing.expect_value(t, string(request), `{"body":{"tag":"ActionRequest","val":{"id":["$BigInt","0"],"name":"inc","args":[1]}}}`)
	testing.expect_value(t, string(encode_subscription_request_frame(.Json, "tick", true)), `{"body":{"tag":"SubscriptionRequest","val":{"eventName":"tick","subscribe":true}}}`)
	testing.expect_value(t, string(encode_subscription_request_frame(.Json, "tick", false)), `{"body":{"tag":"SubscriptionRequest","val":{"eventName":"tick","subscribe":false}}}`)

	message, ok := decode_to_client(.Json, transmute([]byte)string(`{"body":{"tag":"Init","val":{"actorId":"a1","connectionId":"c1"}}}`))
	testing.expect(t, ok)
	testing.expect_value(t, message.(Client_Init), Client_Init{actor_id = "a1", connection_id = "c1"})

	message, ok = decode_to_client(.Json, transmute([]byte)string(`{"body":{"tag":"ActionResponse","val":{"id":["$BigInt","12"],"output":2}}}`))
	testing.expect(t, ok)
	answer := message.(Client_Action_Response)
	testing.expect_value(t, answer.id, 12)
	testing.expect(t, bytes.equal(answer.output, {0x02}))

	message, ok = decode_to_client(.Json, transmute([]byte)string(`{"body":{"tag":"Event","val":{"name":"tick","args":[5]}}}`))
	testing.expect(t, ok)
	tick := message.(Client_Event)
	testing.expect_value(t, tick.name, "tick")
	testing.expect(t, bytes.equal(tick.args, {0x81, 0x05}))

	text := `{"body":{"tag":"Error","val":{"group":"user","code":"user_error","message":"nope","metadata":{"n":1},"actor":{"actorId":"a","generation":1,"key":"k"},"actionId":["$BigInt","7"]}}}`
	message, ok = decode_to_client(.Json, transmute([]byte)text)
	testing.expect(t, ok)
	failure := message.(Client_Error)
	testing.expect_value(t, failure.action_id.? or_else 0, 7)
	testing.expect_value(t, failure.error.code, "user_error")
	testing.expect(t, bytes.equal(failure.error.metadata, {0xA1, 0x61, 'n', 0x01}))
	testing.expect_value(t, (failure.error.actor.? or_else {}).key.? or_else "", "k")

	message, ok = decode_to_client(.Json, transmute([]byte)string(`{"body":{"tag":"Error","val":{"group":"auth","code":"forbidden","message":"no","actionId":null}}}`))
	testing.expect(t, ok)
	_, has_id := message.(Client_Error).action_id.?
	testing.expect(t, !has_id)
}

@(test)
frames_round_trip_with_server_codec :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	args, _ := encode_args(Loop_Tick{count = 9, label = "x"})
	metadata, _ := encode_value(Loop_Params{room = "r"})
	for encoding in Encoding {
		init, _ := encode_init_frame(encoding, "actor", "conn")
		message, ok := decode_to_client(encoding, init)
		testing.expectf(t, ok, "%v init", encoding)
		testing.expect_value(t, message.(Client_Init), Client_Init{actor_id = "actor", connection_id = "conn"})

		output, _ := encode_value(i64(-42))
		response, _ := encode_action_response_frame(encoding, 1 << 40, output)
		message, ok = decode_to_client(encoding, response)
		testing.expectf(t, ok, "%v response", encoding)
		answer := message.(Client_Action_Response)
		testing.expect_value(t, answer.id, 1 << 40)
		result: i64
		testing.expect(t, decode_value(answer.output, &result) == nil)
		testing.expect_value(t, result, -42)

		event, _ := encode_event_frame(encoding, "tick", args)
		message, ok = decode_to_client(encoding, event)
		testing.expectf(t, ok, "%v event", encoding)
		payload: Loop_Tick
		testing.expect(t, decode_args(message.(Client_Event).args, &payload) == nil)
		testing.expect_value(t, payload, Loop_Tick{count = 9, label = "x"})

		remote := Remote_Error{group = "user", code = "bad", message = "m", metadata = metadata, actor = Actor_Specifier{actor_id = "a", generation = 3}}
		for action_id in ([]Maybe(u64){nil, 5}) {
			message, ok = decode_to_client(encoding, encode_error_frame(encoding, remote, action_id))
			testing.expectf(t, ok, "%v error", encoding)
			failure := message.(Client_Error)
			testing.expect_value(t, failure.action_id, action_id)
			testing.expect_value(t, failure.error.group, "user")
			testing.expect_value(t, failure.error.code, "bad")
			testing.expect_value(t, failure.error.message, "m")
			params: Loop_Params
			testing.expect(t, decode_value(failure.error.metadata, &params) == nil)
			testing.expect_value(t, params.room, "r")
			actor := failure.error.actor.? or_else {}
			testing.expect_value(t, actor.actor_id, "a")
			testing.expect_value(t, actor.generation, 3)
			_, has_key := actor.key.?
			testing.expect(t, !has_key)
		}

		request, _ := encode_action_request_frame(encoding, 77, "increment", args)
		decoded, decoded_ok := decode_to_server(encoding, request)
		testing.expectf(t, decoded_ok, "%v request", encoding)
		action := decoded.(To_Server_Action)
		testing.expect_value(t, action.id, 77)
		testing.expect_value(t, action.name, "increment")
		testing.expect(t, decode_args(action.args, &payload) == nil)
		testing.expect_value(t, payload, Loop_Tick{count = 9, label = "x"})

		for subscribe in ([]bool{true, false}) {
			decoded, decoded_ok = decode_to_server(encoding, encode_subscription_request_frame(encoding, "tick", subscribe))
			testing.expectf(t, decoded_ok, "%v subscription", encoding)
			testing.expect_value(t, decoded.(To_Server_Subscription), To_Server_Subscription{event_name = "tick", subscribe = subscribe})
		}
	}
}

@(test)
close_reasons_follow_actor_conn :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	group, code, suffix, ok := parse_close_reason("guard.service_unavailable#retry_after_ms=1000")
	testing.expect(t, ok)
	testing.expect_value(t, group, "guard")
	testing.expect_value(t, code, "service_unavailable")
	testing.expect_value(t, suffix, "retry_after_ms=1000")
	_, _, _, ok = parse_close_reason("Disposed")
	testing.expect(t, !ok)
	_, code, _, ok = parse_close_reason("a.b.c#ray")
	testing.expect(t, ok)
	testing.expect_value(t, code, "b")

	hinted := close_fault(1013, "guard.service_unavailable#retry_after_ms=1000", true, false)
	testing.expect(t, !hinted.plain)
	testing.expect_value(t, hinted.remote.message, "Connection closed: guard.service_unavailable#retry_after_ms=1000")
	testing.expect_value(t, retry_hint_ms(hinted.remote), 1000)

	interrupted := close_fault(1006, "", false, false)
	testing.expect_value(t, interrupted.remote.code, "connection_open_interrupted")
	testing.expect_value(t, interrupted.remote.message, "Connection lost (code: 1006, reason: )")
	lost := close_fault(1006, "", false, true)
	testing.expect(t, lost.plain)
	clean := close_fault(1000, "", true, true)
	testing.expect(t, clean.plain)
	testing.expect_value(t, clean.remote.message, "Connection closed (code: 1000, reason: )")
	testing.expect(t, !is_terminal_close(clean))
	testing.expect(t, is_terminal_close(close_fault(1000, "actor.destroyed", true, true)))
	testing.expect(t, is_terminal_close(close_fault(1008, "auth.invalid_token", true, true)))
	testing.expect(t, !is_terminal_close(close_fault(1012, "actor.stopped", true, true)))

	delays := [?]int{250, 500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000}
	for expected, attempt in delays {
		testing.expect_value(t, retry_delay_ms(attempt), expected)
	}
	testing.expect_value(t, retry_delay_ms(500), 30000)

	session: Conn_Session
	session.lookup = .Get
	testing.expect(t, !retryable_open_failure(&session, {remote = {group = "actor", code = "not_found"}}))
	testing.expect(t, retryable_open_failure(&session, {remote = {group = "actor", code = "starting"}}))
	session.lookup = .Get_Or_Create
	testing.expect(t, retryable_open_failure(&session, {remote = {group = "actor", code = "not_found"}}))
	testing.expect(t, retryable_open_failure(&session, {remote = {group = "actor", code = "destroyed_while_waiting"}}))
	session.lookup = .Id
	testing.expect(t, !retryable_open_failure(&session, {remote = {group = "actor", code = "not_found"}}))
	testing.expect(t, retryable_open_failure(&session, {remote = {group = "actor", code = "stopped"}}))
	testing.expect(t, retryable_open_failure(&session, {remote = {group = "guard", code = "actor_stopped_while_waiting"}}))
	testing.expect(t, retryable_open_failure(&session, interrupted))
	testing.expect(t, !retryable_open_failure(&session, {remote = {group = "auth", code = "forbidden"}}))
	testing.expect(t, !retryable_open_failure(&session, {remote = {group = "auth", code = "invalid_token"}}))
	testing.expect(t, !retryable_open_failure(&session, clean))
}

@(test)
connect_url_carries_token_and_params :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	client := Client{endpoint = "http://engine:6420", token = "t/k", namespace = "ns", pool = "default", encoding = .Bare}
	by_id := get_for_id(client, loop_actor, "id-1")
	testing.expect_value(t, conn_gateway_url(by_id), "http://engine:6420/gateway/id-1@t%2Fk/connect?rvt-namespace=ns")
	keyed := get_or_create(client, loop_actor, "room")
	testing.expect(t, strings.has_suffix(conn_gateway_url(keyed), "&rvt-token=t%2Fk"))
	testing.expect(t, strings.has_prefix(conn_gateway_url(keyed), "http://engine:6420/gateway/loop/connect?rvt-namespace=ns&rvt-method=getOrCreate&rvt-key=room"))
	client.token = ""
	testing.expect_value(t, conn_gateway_url(get_for_id(client, loop_actor, "id-1")), "http://engine:6420/gateway/id-1/connect?rvt-namespace=ns")

	protocols := conn_protocols(.Cbor, `{"room":"a b"}`)
	testing.expect_value(t, len(protocols), 3)
	testing.expect_value(t, protocols[0], "rivet")
	testing.expect_value(t, protocols[1], "rivet_encoding.cbor")
	testing.expect_value(t, protocols[2], "rivet_conn_params.%7B%22room%22%3A%22a%20b%22%7D")
	for falsy in ([]string{"", "null", "false", "0", `""`}) {
		testing.expect_value(t, len(conn_protocols(.Json, falsy)), 2)
	}
}

@(private = "file")
Recorder :: struct {
	mutex:    sync.Mutex,
	statuses: [dynamic]Conn_Status,
	errors:   [dynamic]string,
	ticks:    [dynamic]Loop_Tick,
	ticked:   sync.Sema,
	errored:  sync.Sema,
}

@(private = "file")
recorder_make :: proc() -> Recorder {
	return {statuses = make([dynamic]Conn_Status), errors = make([dynamic]string), ticks = make([dynamic]Loop_Tick)}
}

@(private = "file")
recorder_destroy :: proc(recorder: ^Recorder) {
	for text in recorder.errors {
		delete(text, recorder.errors.allocator)
	}
	for tick in recorder.ticks {
		delete(tick.label, recorder.ticks.allocator)
	}
	delete(recorder.statuses)
	delete(recorder.errors)
	delete(recorder.ticks)
}

@(private = "file")
record_status :: proc(status: Conn_Status, data: rawptr) {
	recorder := (^Recorder)(data)
	sync.mutex_lock(&recorder.mutex)
	append(&recorder.statuses, status)
	sync.mutex_unlock(&recorder.mutex)
}

@(private = "file")
record_error :: proc(err: Remote_Error, data: rawptr) {
	recorder := (^Recorder)(data)
	sync.mutex_lock(&recorder.mutex)
	append(&recorder.errors, strings.concatenate({err.group, ".", err.code}, recorder.errors.allocator))
	sync.mutex_unlock(&recorder.mutex)
	sync.sema_post(&recorder.errored)
}

@(private = "file")
record_tick :: proc(payload: Loop_Tick, recorder: ^Recorder) {
	sync.mutex_lock(&recorder.mutex)
	append(&recorder.ticks, Loop_Tick{count = payload.count, label = strings.clone(payload.label, recorder.ticks.allocator)})
	sync.mutex_unlock(&recorder.mutex)
	sync.sema_post(&recorder.ticked)
}

@(private = "file")
Call_Job :: struct {
	conn:      ^Actor_Conn(Loop_Actor, None, Loop_Params),
	amount:    i64,
	allocator: runtime.Allocator,
	result:    i64,
	err:       Error,
}

@(private = "file")
run_call :: proc(job: ^Call_Job) {
	job.result, job.err = conn_call(job.conn, loop_increment, Loop_Increment{amount = job.amount}, job.allocator)
}

@(private = "file")
Loopback :: struct {
	listener: net.TCP_Socket,
	peer:     net.TCP_Socket,
	port:     int,
	buffer:   [dynamic]byte,
}

@(private = "file")
loopback_start :: proc() -> (server: Loopback, ok: bool) {
	endpoint := net.parse_endpoint("127.0.0.1:0") or_return
	listener, listen_err := net.listen_tcp(endpoint)
	if listen_err != nil {
		return {}, false
	}
	net.set_option(listener, .Receive_Timeout, 5 * time.Second)
	bound, bound_err := net.bound_endpoint(listener)
	if bound_err != nil {
		net.close(listener)
		return {}, false
	}
	return {listener = listener, port = bound.port, buffer = make([dynamic]byte, context.temp_allocator)}, true
}

@(private = "file")
loopback_receive :: proc(server: ^Loopback) -> bool {
	chunk: [4096]byte
	count, err := net.recv_tcp(server.peer, chunk[:])
	if err != nil || count == 0 {
		return false
	}
	append(&server.buffer, ..chunk[:count])
	return true
}

@(private = "file")
loopback_accept :: proc(server: ^Loopback) -> (head: string, ok: bool) {
	peer, _, accept_err := net.accept_tcp(server.listener)
	if accept_err != nil {
		return "", false
	}
	net.set_option(peer, .Receive_Timeout, 5 * time.Second)
	server.peer = peer
	clear(&server.buffer)
	end := -1
	for end < 0 {
		loopback_receive(server) or_return
		end = bytes.index(server.buffer[:], {'\r', '\n', '\r', '\n'})
	}
	head = strings.clone(string(server.buffer[:end]), context.temp_allocator)
	remove_range(&server.buffer, 0, end + 4)
	key := ""
	lines := head
	for line in strings.split_lines_iterator(&lines) {
		name, _, value := strings.partition(line, ":")
		if strings.equal_fold(strings.trim_space(name), "sec-websocket-key") {
			key = strings.trim_space(value)
		}
	}
	hash: sha1.Context
	sha1.init(&hash)
	sha1.update(&hash, transmute([]byte)key)
	sha1.update(&hash, transmute([]byte)string("258EAFA5-E914-47DA-95CA-C5AB0DC85B11"))
	digest: [sha1.DIGEST_SIZE]byte
	sha1.final(&hash, digest[:])
	accept := base64.encode(digest[:], allocator = context.temp_allocator)
	response := fmt.tprintf("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: %s\r\nSec-WebSocket-Protocol: rivet\r\n\r\n", accept)
	_, send_err := net.send_tcp(peer, transmute([]byte)response)
	return head, send_err == nil
}

@(private = "file")
loopback_send :: proc(server: ^Loopback, opcode: u8, payload: []byte) {
	frame := make([dynamic]byte, 0, len(payload) + 4, context.temp_allocator)
	append(&frame, 0x80 | opcode)
	if len(payload) < 126 {
		append(&frame, u8(len(payload)))
	} else {
		append(&frame, 126, u8(len(payload) >> 8), u8(len(payload)))
	}
	append(&frame, ..payload)
	net.send_tcp(server.peer, frame[:])
}

@(private = "file")
loopback_send_frame :: proc(server: ^Loopback, encoding: Encoding, payload: []byte) {
	loopback_send(server, 0x1 if encoding == .Json else 0x2, payload)
}

@(private = "file")
loopback_read :: proc(server: ^Loopback) -> (opcode: u8, payload: []byte, ok: bool) {
	for {
		available := server.buffer[:]
		if len(available) >= 6 {
			length := int(available[1] & 0x7F)
			offset := 2
			if length == 126 {
				if len(available) < 8 {
					loopback_receive(server) or_return
					continue
				}
				length = int(endian.unchecked_get_u16be(available[2:4]))
				offset = 4
			}
			if len(available) >= offset + 4 + length {
				mask := available[offset:offset + 4]
				payload = make([]byte, length, context.temp_allocator)
				for index in 0 ..< length {
					payload[index] = available[offset + 4 + index] ~ mask[index & 3]
				}
				opcode = available[0] & 0x0F
				remove_range(&server.buffer, 0, offset + 4 + length)
				return opcode, payload, true
			}
		}
		loopback_receive(server) or_return
	}
}

@(private = "file")
loopback_close_peer :: proc(server: ^Loopback, reason: string) -> (echoed: bool) {
	payload := make([dynamic]byte, 0, len(reason) + 2, context.temp_allocator)
	append(&payload, 0x03, 0xE8)
	append(&payload, reason)
	loopback_send(server, 0x8, payload[:])
	opcode, _, ok := loopback_read(server)
	net.close(server.peer)
	return ok && opcode == 0x8
}

@(private = "file")
wait_for_status :: proc(conn: ^Actor_Conn(Loop_Actor, None, Loop_Params), status: Conn_Status) -> bool {
	deadline := time.tick_now()
	for conn_status(conn) != status {
		if time.tick_since(deadline) > 5 * time.Second {
			return false
		}
		time.sleep(5 * time.Millisecond)
	}
	return true
}

@(private = "file")
expect_server_action :: proc(t: ^testing.T, server: ^Loopback, encoding: Encoding, id: u64, amount: i64) {
	_, frame, ok := loopback_read(server)
	if !testing.expectf(t, ok, "%v: no action frame", encoding) {
		return
	}
	decoded: To_Server
	{
		context.allocator = context.temp_allocator
		decoded, ok = decode_to_server(encoding, frame)
	}
	testing.expectf(t, ok, "%v: action frame did not decode", encoding)
	action, is_action := decoded.(To_Server_Action)
	testing.expectf(t, is_action, "%v: expected an action, got %v", encoding, decoded)
	testing.expect_value(t, action.id, id)
	testing.expect_value(t, action.name, "increment")
	args: Loop_Increment
	testing.expect(t, decode_args(action.args, &args, context.temp_allocator) == nil)
	testing.expect_value(t, args.amount, amount)
}

@(private = "file")
expect_server_subscription :: proc(t: ^testing.T, server: ^Loopback, encoding: Encoding, subscribe: bool) {
	_, frame, ok := loopback_read(server)
	testing.expectf(t, ok, "%v: no subscription frame", encoding)
	testing.expectf(t, bytes.equal(frame, encode_subscription_request_frame(encoding, "tick", subscribe, context.temp_allocator)), "%v: unexpected frame %v", encoding, frame)
}

@(private = "file")
respond :: proc(server: ^Loopback, encoding: Encoding, id: u64, value: i64) {
	output, _ := encode_value(value, context.temp_allocator)
	frame, _ := encode_action_response_frame(encoding, id, output, context.temp_allocator)
	loopback_send_frame(server, encoding, frame)
}

@(test)
conn_lifecycle_over_loopback :: proc(t: ^testing.T) {
	testing.set_fail_timeout(t, 60 * time.Second)
	for encoding in Encoding {
		run_loopback(t, encoding)
	}
}

@(private = "file")
run_loopback :: proc(t: ^testing.T, encoding: Encoding) {
	server, started := loopback_start()
	if !testing.expect(t, started) {
		return
	}
	defer net.close(server.listener)

	client := Client{endpoint = fmt.tprintf("http://127.0.0.1:%d", server.port), token = "tok", namespace = "default", pool = "default", encoding = encoding, timeout_ms = 5000}
	handle, _ := with_params(get_for_id(client, loop_actor, "actor-1"), Loop_Params{room = "a b"}, context.temp_allocator)

	recorder := recorder_make()
	defer recorder_destroy(&recorder)

	conn, err := connect(handle, {on_status = record_status, on_error = record_error, data = &recorder})
	if !testing.expect(t, err == nil) {
		return
	}
	testing.expect_value(t, conn_status(conn), Conn_Status.Connecting)
	subscription := on(conn, loop_tick, record_tick, &recorder)

	head, accepted := loopback_accept(&server)
	testing.expect(t, accepted)
	testing.expectf(t, strings.has_prefix(head, "GET /gateway/actor-1@tok/connect?rvt-namespace=default HTTP/1.1"), "%v: request line %q", encoding, head)
	protocols := fmt.tprintf("Sec-WebSocket-Protocol: rivet, rivet_encoding.%s, rivet_conn_params.%%7B%%22room%%22%%3A%%22a%%20b%%22%%7D", encoding_name(encoding))
	testing.expectf(t, strings.contains(head, protocols), "%v: protocols in %q", encoding, head)

	init, _ := encode_init_frame(encoding, "actor-1", "conn-1", context.temp_allocator)
	loopback_send_frame(&server, encoding, init)
	expect_server_subscription(t, &server, encoding, true)
	testing.expect(t, wait_for_status(conn, .Connected))

	first := Call_Job{conn = conn, amount = 5, allocator = context.allocator}
	worker := thread.create_and_start_with_poly_data(&first, run_call)
	expect_server_action(t, &server, encoding, 0, 5)
	respond(&server, encoding, 0, 6)
	thread.destroy(worker)
	testing.expect(t, first.err == nil)
	testing.expect_value(t, first.result, 6)

	tick_args, _ := encode_args(Loop_Tick{count = 6, label = "six"}, context.temp_allocator)
	tick_frame, _ := encode_event_frame(encoding, "tick", tick_args, context.temp_allocator)
	loopback_send_frame(&server, encoding, tick_frame)
	testing.expect(t, sync.sema_wait_with_timeout(&recorder.ticked, 5 * time.Second))

	dropped := Call_Job{conn = conn, amount = 1, allocator = context.allocator}
	worker = thread.create_and_start_with_poly_data(&dropped, run_call)
	expect_server_action(t, &server, encoding, 1, 1)
	testing.expect(t, loopback_close_peer(&server, ""))
	thread.destroy(worker)
	dropped_err, is_transport := dropped.err.(Transport_Error)
	testing.expectf(t, is_transport && dropped_err == .Disconnected, "%v: dropped call returned %v", encoding, dropped.err)
	free_error(dropped.err, context.allocator)

	head, accepted = loopback_accept(&server)
	testing.expect(t, accepted)
	loopback_send_frame(&server, encoding, init)
	expect_server_subscription(t, &server, encoding, true)

	third := Call_Job{conn = conn, amount = 2, allocator = context.allocator}
	worker = thread.create_and_start_with_poly_data(&third, run_call)
	expect_server_action(t, &server, encoding, 2, 2)
	respond(&server, encoding, 2, 9)
	thread.destroy(worker)
	testing.expect(t, third.err == nil)
	testing.expect_value(t, third.result, 9)

	off(conn, subscription)
	expect_server_subscription(t, &server, encoding, false)

	testing.expect(t, loopback_close_peer(&server, "actor.destroyed"))
	testing.expect(t, wait_for_status(conn, .Idle))
	_, after_err := conn_call(conn, loop_increment, Loop_Increment{amount = 1})
	remote, is_remote := after_err.(Remote_Error)
	testing.expect(t, is_remote)
	testing.expect_value(t, remote.group, "actor")
	testing.expect_value(t, remote.code, "destroyed")
	testing.expect_value(t, remote.message, "Connection closed: actor.destroyed")
	free_error(after_err, context.allocator)

	dispose(conn)

	testing.expect_value(t, len(recorder.ticks), 1)
	if len(recorder.ticks) == 1 {
		testing.expect_value(t, recorder.ticks[0].count, 6)
		testing.expect_value(t, recorder.ticks[0].label, "six")
	}
	expected := []Conn_Status{.Connected, .Disconnected, .Connecting, .Connected, .Disconnected, .Idle}
	testing.expectf(t, slice_equal(recorder.statuses[:], expected), "%v: statuses %v", encoding, recorder.statuses[:])
	testing.expectf(t, len(recorder.errors) == 1 && recorder.errors[0] == "actor.destroyed", "%v: errors %v", encoding, recorder.errors[:])
}

@(private = "file")
slice_equal :: proc(a, b: []Conn_Status) -> bool {
	if len(a) != len(b) {
		return false
	}
	for value, index in a {
		if value != b[index] {
			return false
		}
	}
	return true
}

@(test)
refused_connect_retries_and_disposes :: proc(t: ^testing.T) {
	testing.set_fail_timeout(t, 30 * time.Second)
	server, started := loopback_start()
	if !testing.expect(t, started) {
		return
	}
	net.close(server.listener)

	recorder := recorder_make()
	defer recorder_destroy(&recorder)
	client := Client{endpoint = fmt.tprintf("http://127.0.0.1:%d", server.port), namespace = "default", pool = "default", encoding = .Bare, timeout_ms = 5000}
	conn, err := connect(get_or_create(client, loop_actor, "k", allocator = context.temp_allocator), {on_status = record_status, on_error = record_error, data = &recorder})
	if !testing.expect(t, err == nil) {
		return
	}
	testing.expect(t, sync.sema_wait_with_timeout(&recorder.errored, 5 * time.Second))
	testing.expect(t, sync.sema_wait_with_timeout(&recorder.errored, 5 * time.Second))
	testing.expect_value(t, conn_status(conn), Conn_Status.Disconnected)
	dispose(conn)

	sync.mutex_lock(&recorder.mutex)
	defer sync.mutex_unlock(&recorder.mutex)
	testing.expect(t, len(recorder.errors) >= 2)
	for code in recorder.errors {
		testing.expect_value(t, code, "client.connection_open_interrupted")
	}
	testing.expectf(t, slice_equal(recorder.statuses[:], {.Disconnected, .Idle}), "statuses %v", recorder.statuses[:])
}
