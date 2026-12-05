package workflow

import "core:encoding/hex"
import "core:slice"
import "core:testing"
import "libs:rivet"

@(private = "file")
unhex :: proc(text: string) -> []byte {
	bytes, err := hex.decode(transmute([]byte)text, context.temp_allocator)
	assert(err == nil)
	return bytes
}

@(private = "file")
expect_bytes :: proc(t: ^testing.T, got: []byte, want: string, label: string, loc := #caller_location) {
	testing.expectf(t, slice.equal(got, unhex(want)), "%s: got %x want %s", label, got, want, loc = loc)
}

@(test)
tuple_keys_match_fdb_tuple :: proc(t: ^testing.T) {
	a := context.temp_allocator
	five := make([dynamic]byte, a)
	tuple_write_int(&five, 5)
	built := [][]byte {
		name_key(0, a),
		name_key(1, a),
		name_key(300, a),
		name_key(65536, a),
		history_key({u32(0)}, a),
		history_key({u32(2), Loop_Marker{2, 3}, u32(4)}, a),
		history_key({u32(5), Loop_Marker{5, 0}}, a),
		history_key({u32(1), Loop_Marker{1, 256}, u32(0)}, a),
		workflow_field_key(FIELD_STATE, a),
		workflow_field_key(FIELD_INPUT, a),
		metadata_key("6f3a0c4e-1111-4222-8333-444455556666", a),
		metadata_key("a\x00b", a),
		metadata_key("héllo", a),
		five[:],
	}
	testing.expect_value(t, len(built), len(TS_TUPLES))
	for vector, index in TS_TUPLES {
		expect_bytes(t, built[index], vector[1], vector[0])
	}
}

@(test)
tuple_keys_decode :: proc(t: ^testing.T) {
	a := context.temp_allocator
	key := name_key(65536, a)
	offset := 0
	section, ok := tuple_read_int(key, &offset)
	testing.expect(t, ok && section == KEY_NAMES)
	index, index_ok := tuple_read_int(key, &offset)
	testing.expect(t, index_ok && index == 65536 && offset == len(key))

	for id in ([]string{"a\x00b", "héllo", "", "\x00\x00"}) {
		encoded := metadata_key(id, a)
		cursor := 0
		_, _ = tuple_read_int(encoded, &cursor)
		decoded, decoded_ok := tuple_read_string(encoded, &cursor, a)
		testing.expectf(t, decoded_ok && decoded == id && cursor == len(encoded), "round trip of %q gave %q", id, decoded)
	}

	bound, bounded := prefix_upper_bound(unhex("1502ff"), a)
	testing.expect(t, bounded)
	expect_bytes(t, bound, "1503", "upper bound skips 0xff")
	_, unbounded := prefix_upper_bound(unhex("ffff"), a)
	testing.expect(t, !unbounded)
}

@(test)
ts_records_round_trip :: proc(t: ^testing.T) {
	a := context.temp_allocator
	entries, metadata := 0, 0
	for row in TS_HISTORY {
		key := unhex(row[0])
		value := unhex(row[1])
		offset := 0
		section, _ := tuple_read_int(key, &offset)
		switch section {
		case KEY_HISTORY:
			record, ok := decode_entry(value, a)
			testing.expectf(t, ok, "entry %s did not decode", row[0])
			encoded, encoded_ok := encode_entry(record, a)
			testing.expect(t, encoded_ok)
			expect_bytes(t, encoded, row[1], row[0])
			expect_bytes(t, history_key(record.location, a), row[0], "history key from location")
			entries += 1
		case KEY_METADATA:
			record, ok := decode_metadata(value, a)
			testing.expectf(t, ok, "metadata %s did not decode", row[0])
			encoded, encoded_ok := encode_metadata(record, a)
			testing.expect(t, encoded_ok)
			expect_bytes(t, encoded, row[1], row[0])
			metadata += 1
		}
	}
	testing.expect_value(t, entries, 16)
	testing.expect_value(t, metadata, 10)
}

@(test)
ts_records_decode_fields :: proc(t: ^testing.T) {
	a := context.temp_allocator
	store: Store
	store_init(&store, a)
	rows := make([]Row, len(TS_HISTORY), a)
	for row, index in TS_HISTORY {
		rows[index] = {key = unhex(row[0]), value = unhex(row[1])}
	}
	testing.expect(t, store_load(&store, rows))
	testing.expect_value(t, store.state, State.Completed)
	testing.expect(t, store.has_input)
	testing.expect_value(t, len(store.names), 20)

	flaky := store.entries["flaky"]
	testing.expect(t, flaky != nil)
	step_record := flaky.kind.(Step_Record)
	testing.expect_value(t, step_record.error.? or_else "", "Error: boom")
	output: string
	testing.expect(t, rivet.decode_value(step_record.output.?, &output, a) == nil)
	testing.expect_value(t, output, "ok")
	flaky_metadata := store.metadata[flaky.id]
	testing.expect_value(t, flaky_metadata.attempts, 2)
	testing.expect_value(t, flaky_metadata.status, Entry_Status.Completed)

	race := store.entries["first"].kind.(Race_Record)
	testing.expect_value(t, race.winner.? or_else "", "fast")
	testing.expect_value(t, race.branches[1].status, Branch_Status.Cancelled)
	testing.expect(t, store.entries["first/slow/nap"] == nil)

	loop := store.entries["sum"].kind.(Loop_Record)
	testing.expect_value(t, loop.iteration, 4)
	testing.expect(t, store.entries["sum/~4/add"] != nil)
	testing.expect(t, store.entries["sum/~3/add"] != nil)
	testing.expect(t, store.entries["sum/~2/add"] == nil)

	removed_record := store.entries["old"].kind.(Removed_Record)
	testing.expect_value(t, removed_record.original_type, "step")
	version := store.entries["v"].kind.(Version_Record)
	testing.expect_value(t, version.resolved, 2)
	sleep_record := store.entries["rest"].kind.(Sleep_Record)
	testing.expect_value(t, sleep_record.state, Sleep_State.Completed)
}

@(test)
ts_cbor_values_decode :: proc(t: ^testing.T) {
	a := context.temp_allocator
	Pair :: struct {
		id:   int,
		name: string,
	}
	Sum :: struct {
		i:     int,
		total: int,
	}
	for vector in TS_CBOR {
		data := unhex(vector[1])
		switch vector[0] {
		case "int":
			value: int
			testing.expect(t, rivet.decode_value(data, &value, a) == nil && value == 42)
		case "text":
			value: string
			testing.expect(t, rivet.decode_value(data, &value, a) == nil && value == "ok")
		case "object":
			value: Pair
			testing.expect(t, rivet.decode_value(data, &value, a) == nil && value == Pair{7, "ada"})
		case "undefined", "null":
			value := 9
			testing.expect(t, rivet.decode_value(data, &value, a) == nil && value == 0)
		case "state":
			value: Sum
			testing.expect(t, rivet.decode_value(data, &value, a) == nil && value == Sum{})
		case "error":
			info, ok := decode_error_info(data, a)
			testing.expect(t, ok && info.name == "Error" && info.message == "boom")
		}
	}
}

@(test)
records_round_trip_every_kind :: proc(t: ^testing.T) {
	a := context.temp_allocator
	kinds := []Entry_Kind {
		Step_Record{output = []byte{0x18, 0x2a}, error = "Error: x"},
		Step_Record{},
		Loop_Record{state = []byte{0xf7}, iteration = 9, output = []byte{0x01}},
		Sleep_Record{deadline = 1_700_000_000_000, state = .Interrupted},
		Message_Record{name = "m", data = []byte{0xf6}},
		Checkpoint_Record{name = "cp"},
		Join_Record{branches = {{name = "a", status = .Completed, output = []byte{0x01}}, {name = "b", status = .Failed, error = "Error: no"}}},
		Race_Record{winner = "a", branches = {{name = "a", status = .Completed}, {name = "b", status = .Cancelled}}},
		Removed_Record{original_type = "loop", original_name = "old"},
		Version_Record{resolved = 1, latest = 3},
	}
	for kind in kinds {
		record := Entry_Record{id = "id", location = {u32(3), Loop_Marker{3, 7}, u32(1)}, kind = kind}
		encoded, ok := encode_entry(record, a)
		testing.expect(t, ok)
		decoded, decoded_ok := decode_entry(encoded, a)
		testing.expect(t, decoded_ok)
		again, _ := encode_entry(decoded, a)
		testing.expect(t, slice.equal(encoded, again))
		testing.expect_value(t, entry_type(decoded.kind), entry_type(kind))
	}
	metadata := Metadata_Record{status = .Failed, error = "Error: e", attempts = 2, last_attempt_at = 5, created_at = 4, completed_at = 6, rollback_completed_at = nil, rollback_error = "r"}
	encoded, _ := encode_metadata(metadata, a)
	decoded, ok := decode_metadata(encoded, a)
	testing.expect(t, ok)
	testing.expect_value(t, decoded.attempts, 2)
	testing.expect_value(t, decoded.error.? or_else "", "Error: e")
	testing.expect(t, decoded.rollback_completed_at == nil)
	_, rejected := decode_entry([]byte{2, 0, 0}, a)
	testing.expect(t, !rejected)
}
