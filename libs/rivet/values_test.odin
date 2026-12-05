package rivet

import "core:bytes"
import "core:testing"

@(private = "file")
Pair :: struct {
	amount: i64,
	label:  string,
}

@(test)
args_are_positional :: proc(t: ^testing.T) {
	encoded, err := encode_args(Pair{amount = 1, label = "x"}, context.temp_allocator)
	testing.expect(t, err == nil)
	testing.expect(t, bytes.equal(encoded, []byte{0x82, 0x01, 0x61, 'x'}))

	decoded: Pair
	testing.expect(t, decode_args(encoded, &decoded, context.temp_allocator) == nil)
	testing.expect_value(t, decoded, Pair{amount = 1, label = "x"})

	single, single_err := encode_args(i64(7), context.temp_allocator)
	testing.expect(t, single_err == nil)
	testing.expect(t, bytes.equal(single, []byte{0x81, 0x07}))

	empty, empty_err := encode_args(struct {}{}, context.temp_allocator)
	testing.expect(t, empty_err == nil)
	testing.expect(t, bytes.equal(empty, []byte{0x80}))
}

@(test)
action_bodies_match_rivetkit :: proc(t: ^testing.T) {
	args, _ := encode_args(i64(1), context.temp_allocator)
	body, err := action_body_from_args(.Bare, args, context.temp_allocator)
	testing.expect(t, err == nil)
	testing.expect(t, bytes.equal(body, []byte{0x04, 0x00, 0x02, 0x81, 0x01}))

	cbor_body, _ := action_body_from_args(.Cbor, []byte{0x82, 0x01, 0x61, 'x'}, context.temp_allocator)
	testing.expect(t, bytes.equal(cbor_body, []byte{0xA1, 0x64, 'a', 'r', 'g', 's', 0x82, 0x01, 0x61, 'x'}))

	for encoding in Encoding {
		request, request_err := action_body_from_args(encoding, []byte{0x82, 0x01, 0x61, 'x'}, context.temp_allocator)
		testing.expect(t, request_err == nil)
		decoded_args, args_err := action_args_from_body(encoding, request, context.temp_allocator)
		testing.expectf(t, args_err == nil, "%v", encoding)
		pair: Pair
		testing.expect(t, decode_args(decoded_args, &pair, context.temp_allocator) == nil)
		testing.expect_value(t, pair, Pair{amount = 1, label = "x"})

		output, _ := encode_value(i64(-42), context.temp_allocator)
		response, response_err := action_body_from_output(encoding, output, context.temp_allocator)
		testing.expect(t, response_err == nil)
		round_trip, output_err := action_output_from_body(encoding, response, context.temp_allocator)
		testing.expect(t, output_err == nil)
		result: i64
		testing.expect(t, decode_value(round_trip, &result, context.temp_allocator) == nil)
		testing.expect_value(t, result, -42)
	}

	json_args, json_err := action_args_from_body(.Json, transmute([]byte)string(`{"args":[5,"y"]}`), context.temp_allocator)
	testing.expect(t, json_err == nil)
	pair: Pair
	testing.expect(t, decode_args(json_args, &pair, context.temp_allocator) == nil)
	testing.expect_value(t, pair, Pair{amount = 5, label = "y"})

	scalar, _ := action_args_from_body(.Json, transmute([]byte)string(`{"args":3}`), context.temp_allocator)
	testing.expect(t, bytes.equal(scalar, []byte{0x81, 0x03}))
}

@(test)
errors_round_trip :: proc(t: ^testing.T) {
	err := Remote_Error{status = 404, group = "actor", code = "action_not_found", message = "nope"}
	for encoding in Encoding {
		body := error_body(encoding, err, context.temp_allocator)
		parsed := parse_error_body(404, content_type(encoding), encoding, body, context.temp_allocator)
		testing.expect_value(t, parsed.status, err.status)
		testing.expect_value(t, parsed.group, err.group)
		testing.expect_value(t, parsed.code, err.code)
		testing.expect_value(t, parsed.message, err.message)
	}
}

@(test)
keys_follow_engine_forms :: proc(t: ^testing.T) {
	testing.expect_value(t, slash_key({"a", "b"}, context.temp_allocator), "a/b")
	testing.expect_value(t, slash_key({"a/b", ""}, context.temp_allocator), `a\/b/\0`)
	testing.expect_value(t, slash_key({}, context.temp_allocator), "/")
	testing.expect_value(t, canonical_key({"chat", "42"}, context.temp_allocator), "chat,42")
	testing.expect_value(t, canonical_key({"a,b", "c/d"}, context.temp_allocator), `a\,b,c/d`)
	parts := parse_slash_key(`a\/b/\0`, context.temp_allocator)
	testing.expect_value(t, len(parts), 2)
	testing.expect_value(t, parts[0], "a/b")
	testing.expect_value(t, parts[1], "")
}
