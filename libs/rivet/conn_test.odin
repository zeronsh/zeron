package rivet

import "core:bytes"
import "core:testing"

@(test)
bare_frames_match_protocol_bytes :: proc(t: ^testing.T) {
	init, _ := encode_init_frame(.Bare, "a1", "c1", context.temp_allocator)
	testing.expect(t, bytes.equal(init, []byte{0x04, 0x00, 0x00, 0x02, 0x61, 0x31, 0x02, 0x63, 0x31}))

	response, _ := encode_action_response_frame(.Bare, 0, []byte{0x02}, context.temp_allocator)
	testing.expect(t, bytes.equal(response, []byte{0x04, 0x00, 0x02, 0x00, 0x01, 0x02}))

	event, _ := encode_event_frame(.Bare, "tick", []byte{0x81, 0x05}, context.temp_allocator)
	testing.expect(t, bytes.equal(event, []byte{0x04, 0x00, 0x03, 0x04, 0x74, 0x69, 0x63, 0x6B, 0x02, 0x81, 0x05}))

	err := Remote_Error{group = "user", code = "user_error", message = "nope", actor = Actor_Specifier{actor_id = "a", generation = 1, key = "k"}}
	frame := encode_error_frame(.Bare, err, u64(7), context.temp_allocator)
	expected := []byte{0x04, 0x00, 0x01, 0x04, 0x75, 0x73, 0x65, 0x72, 0x0A, 0x75, 0x73, 0x65, 0x72, 0x5F, 0x65, 0x72, 0x72, 0x6F, 0x72, 0x04, 0x6E, 0x6F, 0x70, 0x65, 0x00, 0x01, 0x07, 0x01, 0x01, 0x61, 0x01, 0x01, 0x01, 0x6B}
	testing.expect(t, bytes.equal(frame, expected))
}

@(test)
cbor_frames_match_protocol_bytes :: proc(t: ^testing.T) {
	init, _ := encode_init_frame(.Cbor, "a", "c", context.temp_allocator)
	expected_init := []byte{0xA1, 0x64, 0x62, 0x6F, 0x64, 0x79, 0xA2, 0x63, 0x74, 0x61, 0x67, 0x64, 0x49, 0x6E, 0x69, 0x74, 0x63, 0x76, 0x61, 0x6C, 0xA2, 0x67, 0x61, 0x63, 0x74, 0x6F, 0x72, 0x49, 0x64, 0x61, 0x61, 0x6C, 0x63, 0x6F, 0x6E, 0x6E, 0x65, 0x63, 0x74, 0x69, 0x6F, 0x6E, 0x49, 0x64, 0x61, 0x63}
	testing.expect(t, bytes.equal(init, expected_init))

	response, _ := encode_action_response_frame(.Cbor, 0, []byte{0x02}, context.temp_allocator)
	expected_response := []byte{0xA1, 0x64, 0x62, 0x6F, 0x64, 0x79, 0xA2, 0x63, 0x74, 0x61, 0x67, 0x6E, 0x41, 0x63, 0x74, 0x69, 0x6F, 0x6E, 0x52, 0x65, 0x73, 0x70, 0x6F, 0x6E, 0x73, 0x65, 0x63, 0x76, 0x61, 0x6C, 0xA2, 0x62, 0x69, 0x64, 0x1B, 0, 0, 0, 0, 0, 0, 0, 0, 0x66, 0x6F, 0x75, 0x74, 0x70, 0x75, 0x74, 0x02}
	testing.expect(t, bytes.equal(response, expected_response))
}

@(test)
json_frames_follow_protocol_shape :: proc(t: ^testing.T) {
	response, _ := encode_action_response_frame(.Json, 7, []byte{0x02}, context.temp_allocator)
	testing.expect_value(t, string(response), `{"body":{"tag":"ActionResponse","val":{"id":["$BigInt","7"],"output":2}}}`)
	err := Remote_Error{group = "user", code = "bad", message = "no", actor = Actor_Specifier{actor_id = "a", generation = 1}}
	frame := encode_error_frame(.Json, err, nil, context.temp_allocator)
	testing.expect_value(t, string(frame), `{"body":{"tag":"Error","val":{"group":"user","code":"bad","message":"no","actor":{"actorId":"a","generation":1},"actionId":null}}}`)
}

@(test)
server_decodes_every_encoding :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	bare_action, ok := decode_to_server(.Bare, []byte{0x04, 0x00, 0x00, 0xAC, 0x02, 0x03, 0x69, 0x6E, 0x63, 0x02, 0x81, 0x01})
	testing.expect(t, ok)
	action := bare_action.(To_Server_Action)
	testing.expect_value(t, action.id, 300)
	testing.expect_value(t, action.name, "inc")
	testing.expect(t, bytes.equal(action.args, []byte{0x81, 0x01}))

	bare_subscription, subscription_ok := decode_to_server(.Bare, []byte{0x04, 0x00, 0x01, 0x04, 0x74, 0x69, 0x63, 0x6B, 0x01})
	testing.expect(t, subscription_ok)
	testing.expect_value(t, bare_subscription.(To_Server_Subscription), To_Server_Subscription{event_name = "tick", subscribe = true})

	json_action, json_ok := decode_to_server(.Json, transmute([]byte)string(`{"body":{"tag":"ActionRequest","val":{"id":["$BigInt","9"],"name":"inc","args":[1]}}}`))
	testing.expect(t, json_ok)
	testing.expect_value(t, json_action.(To_Server_Action).id, 9)
	testing.expect(t, bytes.equal(json_action.(To_Server_Action).args, []byte{0x81, 0x01}))

	json_number, number_ok := decode_to_server(.Json, transmute([]byte)string(`{"body":{"tag":"ActionRequest","val":{"id":4,"name":"inc","args":[]}}}`))
	testing.expect(t, number_ok)
	testing.expect_value(t, json_number.(To_Server_Action).id, 4)

	cbor_request := []byte{0xA1, 0x64, 0x62, 0x6F, 0x64, 0x79, 0xA2, 0x63, 0x74, 0x61, 0x67, 0x6D, 0x41, 0x63, 0x74, 0x69, 0x6F, 0x6E, 0x52, 0x65, 0x71, 0x75, 0x65, 0x73, 0x74, 0x63, 0x76, 0x61, 0x6C, 0xA3, 0x62, 0x69, 0x64, 0x1B, 0, 0, 0, 0, 0, 0, 0, 5, 0x64, 0x6E, 0x61, 0x6D, 0x65, 0x63, 0x69, 0x6E, 0x63, 0x64, 0x61, 0x72, 0x67, 0x73, 0x81, 0x01}
	cbor_action, cbor_ok := decode_to_server(.Cbor, cbor_request)
	testing.expect(t, cbor_ok)
	testing.expect_value(t, cbor_action.(To_Server_Action).id, 5)
	testing.expect_value(t, cbor_action.(To_Server_Action).name, "inc")
	testing.expect(t, bytes.equal(cbor_action.(To_Server_Action).args, []byte{0x81, 0x01}))

	_, bad := decode_to_server(.Json, transmute([]byte)string(`{"body":{"tag":"Nope","val":{}}}`))
	testing.expect(t, !bad)
}
