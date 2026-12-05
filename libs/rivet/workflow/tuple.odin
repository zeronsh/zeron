package workflow

import "base:runtime"

STORAGE_PREFIX :: [2]byte{0x06, 0x01}

@(private)
KEY_NAMES :: 1
@(private)
KEY_HISTORY :: 2
@(private)
KEY_WORKFLOW :: 3
@(private)
KEY_METADATA :: 4
@(private)
KEY_TRACE :: 5

@(private)
FIELD_STATE :: 1
@(private)
FIELD_OUTPUT :: 2
@(private)
FIELD_ERROR :: 3
@(private)
FIELD_INPUT :: 4

@(private)
TUPLE_NESTED :: 0x05
@(private)
TUPLE_STRING :: 0x02
@(private)
TUPLE_INT_ZERO :: 0x14

tuple_write_int :: proc(buffer: ^[dynamic]byte, value: u64) {
	if value == 0 {
		append(buffer, TUPLE_INT_ZERO)
		return
	}
	length := 0
	for remaining := value; remaining > 0; remaining >>= 8 {
		length += 1
	}
	append(buffer, byte(TUPLE_INT_ZERO + length))
	for index := length - 1; index >= 0; index -= 1 {
		append(buffer, byte(value >> (uint(index) * 8)))
	}
}

tuple_write_string :: proc(buffer: ^[dynamic]byte, value: string) {
	append(buffer, TUPLE_STRING)
	for index in 0 ..< len(value) {
		append(buffer, value[index])
		if value[index] == 0 {
			append(buffer, 0xFF)
		}
	}
	append(buffer, 0)
}

tuple_write_segment :: proc(buffer: ^[dynamic]byte, segment: Path_Segment) {
	switch value in segment {
	case u32:
		tuple_write_int(buffer, u64(value))
	case Loop_Marker:
		append(buffer, TUPLE_NESTED)
		tuple_write_int(buffer, u64(value.loop))
		tuple_write_int(buffer, u64(value.iteration))
		append(buffer, 0)
	}
}

tuple_read_int :: proc(data: []byte, offset: ^int) -> (value: u64, ok: bool) {
	if offset^ >= len(data) {
		return 0, false
	}
	code := int(data[offset^])
	length := code - TUPLE_INT_ZERO
	if length < 0 || length > 8 || offset^ + 1 + length > len(data) {
		return 0, false
	}
	for index in 0 ..< length {
		value = value << 8 | u64(data[offset^ + 1 + index])
	}
	offset^ += 1 + length
	return value, true
}

tuple_read_string :: proc(data: []byte, offset: ^int, allocator := context.allocator) -> (value: string, ok: bool) {
	if offset^ >= len(data) || data[offset^] != TUPLE_STRING {
		return "", false
	}
	buffer := make([dynamic]byte, 0, len(data) - offset^, allocator)
	index := offset^ + 1
	for index < len(data) {
		current := data[index]
		if current == 0 {
			if index + 1 < len(data) && data[index + 1] == 0xFF {
				append(&buffer, 0)
				index += 2
				continue
			}
			offset^ = index + 1
			return string(buffer[:]), true
		}
		append(&buffer, current)
		index += 1
	}
	delete(buffer)
	return "", false
}

name_key :: proc(index: u32, allocator := context.allocator) -> []byte {
	buffer := make([dynamic]byte, 0, 8, allocator)
	tuple_write_int(&buffer, KEY_NAMES)
	tuple_write_int(&buffer, u64(index))
	return buffer[:]
}

history_key :: proc(location: []Path_Segment, allocator := context.allocator) -> []byte {
	buffer := make([dynamic]byte, 0, 2 + len(location) * 4, allocator)
	tuple_write_int(&buffer, KEY_HISTORY)
	for segment in location {
		tuple_write_segment(&buffer, segment)
	}
	return buffer[:]
}

loop_iteration_key :: proc(loop_location: []Path_Segment, loop: u32, iteration: u32, allocator := context.allocator) -> []byte {
	buffer := make([dynamic]byte, 0, 8 + len(loop_location) * 4, allocator)
	tuple_write_int(&buffer, KEY_HISTORY)
	for segment in loop_location {
		tuple_write_segment(&buffer, segment)
	}
	tuple_write_segment(&buffer, Loop_Marker{loop = loop, iteration = iteration})
	return buffer[:]
}

workflow_field_key :: proc(field: u64, allocator := context.allocator) -> []byte {
	buffer := make([dynamic]byte, 0, 4, allocator)
	tuple_write_int(&buffer, KEY_WORKFLOW)
	tuple_write_int(&buffer, field)
	return buffer[:]
}

metadata_key :: proc(entry_id: string, allocator := context.allocator) -> []byte {
	buffer := make([dynamic]byte, 0, len(entry_id) + 4, allocator)
	tuple_write_int(&buffer, KEY_METADATA)
	tuple_write_string(&buffer, entry_id)
	return buffer[:]
}

prefix_upper_bound :: proc(prefix: []byte, allocator := context.allocator) -> (bound: []byte, ok: bool) {
	for index := len(prefix) - 1; index >= 0; index -= 1 {
		if prefix[index] != 0xFF {
			bound = make([]byte, index + 1, allocator)
			copy(bound, prefix[:index + 1])
			bound[index] += 1
			return bound, true
		}
	}
	return nil, false
}

@(private)
clone_bytes :: proc(data: []byte, allocator: runtime.Allocator) -> []byte {
	if data == nil {
		return nil
	}
	copied := make([]byte, len(data), allocator)
	copy(copied, data)
	return copied
}
