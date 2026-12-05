package bare

import "core:bytes"
import "core:testing"

@(private = "file")
Void :: struct {}

@(private = "file")
Kind :: enum u8 {
	Ok,
	Failed,
}

@(private = "file")
Leaf :: struct {
	name: string,
	tag:  [4]byte,
}

@(private = "file")
Choice :: union #no_nil {
	Void,
	Leaf,
	i64,
}

@(private = "file")
Message :: struct {
	id:      u32,
	ok:      bool,
	kind:    Kind,
	payload: []byte,
	items:   []Leaf,
	note:    Maybe(string),
	missing: Maybe(u16),
	choice:  Choice,
	headers: map[string]string,
	ratio:   f64,
}

@(test)
round_trip :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	headers := make(map[string]string)
	headers["a"] = "1"
	headers["b"] = "2"
	message := Message {
		id      = 0xdeadbeef,
		ok      = true,
		kind    = .Failed,
		payload = {1, 2, 3},
		items   = {{name = "x", tag = {9, 8, 7, 6}}, {name = "yy"}},
		note    = "hi",
		choice  = Leaf{name = "leaf"},
		headers = headers,
		ratio   = 0.5,
	}
	data, err := marshal(message)
	testing.expect_value(t, err, Error.None)

	decoded: Message
	testing.expect_value(t, unmarshal(data, &decoded), Error.None)
	testing.expect_value(t, decoded.id, message.id)
	testing.expect_value(t, decoded.ok, true)
	testing.expect_value(t, decoded.kind, Kind.Failed)
	testing.expect_value(t, len(decoded.payload), 3)
	testing.expect_value(t, decoded.items[1].name, "yy")
	testing.expect_value(t, decoded.items[0].tag[3], 6)
	testing.expect_value(t, decoded.note.(string), "hi")
	_, has_missing := decoded.missing.?
	testing.expect(t, !has_missing)
	testing.expect_value(t, decoded.choice.(Leaf).name, "leaf")
	testing.expect_value(t, decoded.headers["b"], "2")
	testing.expect_value(t, decoded.ratio, 0.5)
}

@(test)
wire_format :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	data, _ := marshal(Choice(i64(-2)))
	testing.expect(t, bytes.equal(data, []byte{2, 0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff}))
	data, _ = marshal(Choice(Void{}))
	testing.expect(t, bytes.equal(data, []byte{0}))
	data, _ = marshal(Maybe(string)("ab"))
	testing.expect(t, bytes.equal(data, []byte{1, 2, 'a', 'b'}))
	buffer: [dynamic]byte
	write_uvarint(&buffer, 300)
	testing.expect(t, bytes.equal(buffer[:], []byte{0xac, 0x02}))
	Specifier :: struct {
		generation: Uint,
		key:        Maybe(string),
	}
	data, _ = marshal(Specifier{generation = 300, key = "k"})
	testing.expect(t, bytes.equal(data, []byte{0xac, 0x02, 1, 1, 'k'}))
	decoded: Specifier
	testing.expect(t, unmarshal(data, &decoded) == nil)
	testing.expect_value(t, decoded.generation, Uint(300))
}

@(test)
rejects_truncated_input :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	data, _ := marshal(Leaf{name = "abcdef"})
	decoded: Leaf
	testing.expect_value(t, unmarshal(data[:3], &decoded), Error.Unexpected_End)
	bad_tag := []byte{7}
	choice: Choice
	testing.expect_value(t, unmarshal(bad_tag, &choice), Error.Invalid_Tag)
}
