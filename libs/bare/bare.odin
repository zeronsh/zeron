package bare

import "base:runtime"
import "core:mem"
import "core:reflect"

#assert(ODIN_ENDIAN == .Little)

Error :: enum {
	None,
	Unexpected_End,
	Invalid_Tag,
	Invalid_Bool,
	Varint_Overflow,
	Unsupported_Type,
	Out_Of_Memory,
}

Reader :: struct {
	data:   []byte,
	offset: int,
}

Uint :: distinct u64

marshal :: proc(value: any, allocator := context.allocator) -> (data: []byte, err: Error) {
	buffer := make([dynamic]byte, 0, 64, allocator)
	if err = encode(&buffer, value); err != nil {
		delete(buffer)
		return nil, err
	}
	return buffer[:], nil
}

unmarshal :: proc(data: []byte, out: ^$T, allocator := context.allocator) -> Error {
	reader := Reader{data = data}
	return decode(&reader, out, allocator)
}

encode :: proc(buffer: ^[dynamic]byte, value: any) -> Error {
	return encode_raw(buffer, value.data, type_info_of(value.id))
}

decode :: proc(reader: ^Reader, out: ^$T, allocator := context.allocator) -> Error {
	context.allocator = allocator
	return decode_raw(reader, out, type_info_of(T))
}

write_uvarint :: proc(buffer: ^[dynamic]byte, value: u64) {
	value := value
	for value >= 0x80 {
		append(buffer, byte(value) | 0x80)
		value >>= 7
	}
	append(buffer, byte(value))
}

read_uvarint :: proc(reader: ^Reader) -> (value: u64, err: Error) {
	shift: uint
	for index in 0 ..< 10 {
		if reader.offset >= len(reader.data) {
			return 0, .Unexpected_End
		}
		b := reader.data[reader.offset]
		reader.offset += 1
		if index == 9 && b > 1 {
			return 0, .Varint_Overflow
		}
		value |= u64(b & 0x7f) << shift
		if b < 0x80 {
			return value, nil
		}
		shift += 7
	}
	return 0, .Varint_Overflow
}

read_bytes :: proc(reader: ^Reader, count: int) -> (bytes: []byte, err: Error) {
	if count < 0 || reader.offset + count > len(reader.data) {
		return nil, .Unexpected_End
	}
	bytes = reader.data[reader.offset:][:count]
	reader.offset += count
	return bytes, nil
}

@(private)
is_byte :: proc(info: ^runtime.Type_Info) -> bool {
	_, integer := runtime.type_info_base(info).variant.(^runtime.Type_Info_Integer)
	return integer && info.size == 1
}

@(private)
encode_raw :: proc(buffer: ^[dynamic]byte, data: rawptr, info: ^runtime.Type_Info) -> Error {
	if info.id == Uint {
		write_uvarint(buffer, u64((^Uint)(data)^))
		return nil
	}
	base := runtime.type_info_base(info)
	#partial switch variant in base.variant {
	case ^runtime.Type_Info_Integer, ^runtime.Type_Info_Float:
		append(buffer, ..mem.byte_slice(data, base.size))
	case ^runtime.Type_Info_Boolean:
		append(buffer, 0 if mem.check_zero(mem.byte_slice(data, base.size)) else 1)
	case ^runtime.Type_Info_String:
		text := (^string)(data)^
		write_uvarint(buffer, u64(len(text)))
		append(buffer, text)
	case ^runtime.Type_Info_Enum:
		value, _ := reflect.as_u64(any{data, variant.base.id})
		write_uvarint(buffer, value)
	case ^runtime.Type_Info_Slice:
		slice := (^runtime.Raw_Slice)(data)
		write_uvarint(buffer, u64(slice.len))
		return encode_elements(buffer, slice.data, slice.len, variant.elem)
	case ^runtime.Type_Info_Array:
		return encode_elements(buffer, data, variant.count, variant.elem)
	case ^runtime.Type_Info_Struct:
		for index in 0 ..< int(variant.field_count) {
			field := rawptr(uintptr(data) + variant.offsets[index])
			encode_raw(buffer, field, variant.types[index]) or_return
		}
	case ^runtime.Type_Info_Union:
		tag := reflect.get_union_variant_raw_tag(any{data, info.id})
		switch {
		case variant.no_nil:
			write_uvarint(buffer, u64(tag))
			return encode_raw(buffer, data, variant.variants[tag])
		case len(variant.variants) == 1:
			if tag == 0 {
				append(buffer, 0)
				return nil
			}
			append(buffer, 1)
			return encode_raw(buffer, data, variant.variants[0])
		case:
			return .Unsupported_Type
		}
	case ^runtime.Type_Info_Map:
		write_uvarint(buffer, u64((^runtime.Raw_Map)(data).len))
		iterator: int
		for key, value in reflect.iterate_map(any{data, info.id}, &iterator) {
			encode_raw(buffer, key.data, type_info_of(key.id)) or_return
			encode_raw(buffer, value.data, type_info_of(value.id)) or_return
		}
	case:
		return .Unsupported_Type
	}
	return nil
}

@(private)
encode_elements :: proc(buffer: ^[dynamic]byte, data: rawptr, count: int, elem: ^runtime.Type_Info) -> Error {
	if is_byte(elem) {
		append(buffer, ..mem.byte_slice(data, count))
		return nil
	}
	for index in 0 ..< count {
		encode_raw(buffer, rawptr(uintptr(data) + uintptr(index * elem.size)), elem) or_return
	}
	return nil
}

@(private)
decode_raw :: proc(reader: ^Reader, data: rawptr, info: ^runtime.Type_Info) -> Error {
	if info.id == Uint {
		(^Uint)(data)^ = Uint(read_uvarint(reader) or_return)
		return nil
	}
	base := runtime.type_info_base(info)
	#partial switch variant in base.variant {
	case ^runtime.Type_Info_Integer, ^runtime.Type_Info_Float:
		bytes := read_bytes(reader, base.size) or_return
		mem.copy(data, raw_data(bytes), base.size)
	case ^runtime.Type_Info_Boolean:
		bytes := read_bytes(reader, 1) or_return
		if bytes[0] > 1 {
			return .Invalid_Bool
		}
		mem.zero(data, base.size)
		(^byte)(data)^ = bytes[0]
	case ^runtime.Type_Info_String:
		count := read_uvarint(reader) or_return
		bytes := read_bytes(reader, int(count)) or_return
		copied, alloc_err := make([]byte, len(bytes))
		if alloc_err != nil {
			return .Out_Of_Memory
		}
		copy(copied, bytes)
		(^string)(data)^ = string(copied)
	case ^runtime.Type_Info_Enum:
		value := read_uvarint(reader) or_return
		mem.copy(data, &value, variant.base.size)
	case ^runtime.Type_Info_Slice:
		count := int(read_uvarint(reader) or_return)
		if count > len(reader.data) - reader.offset && !is_struct_of_voids(variant.elem) {
			return .Unexpected_End
		}
		elements, alloc_err := mem.alloc(count * variant.elem.size, variant.elem.align)
		if alloc_err != nil && count > 0 {
			return .Out_Of_Memory
		}
		(^runtime.Raw_Slice)(data)^ = {elements, count}
		return decode_elements(reader, elements, count, variant.elem)
	case ^runtime.Type_Info_Array:
		return decode_elements(reader, data, variant.count, variant.elem)
	case ^runtime.Type_Info_Struct:
		for index in 0 ..< int(variant.field_count) {
			field := rawptr(uintptr(data) + variant.offsets[index])
			decode_raw(reader, field, variant.types[index]) or_return
		}
	case ^runtime.Type_Info_Union:
		mem.zero(data, base.size)
		switch {
		case variant.no_nil:
			tag := read_uvarint(reader) or_return
			if tag >= u64(len(variant.variants)) {
				return .Invalid_Tag
			}
			decode_raw(reader, data, variant.variants[tag]) or_return
			reflect.set_union_variant_raw_tag(any{data, info.id}, i64(tag))
		case len(variant.variants) == 1:
			present := read_bytes(reader, 1) or_return
			switch present[0] {
			case 0:
			case 1:
				decode_raw(reader, data, variant.variants[0]) or_return
				reflect.set_union_variant_raw_tag(any{data, info.id}, 1)
			case:
				return .Invalid_Tag
			}
		case:
			return .Unsupported_Type
		}
	case ^runtime.Type_Info_Map:
		count := read_uvarint(reader) or_return
		raw := (^runtime.Raw_Map)(data)
		if raw.allocator.procedure == nil {
			raw.allocator = context.allocator
		}
		key, key_err := mem.alloc(variant.key.size, variant.key.align)
		value, value_err := mem.alloc(variant.value.size, variant.value.align)
		defer mem.free(key)
		defer mem.free(value)
		if key_err != nil || value_err != nil {
			return .Out_Of_Memory
		}
		for _ in 0 ..< count {
			mem.zero(key, variant.key.size)
			mem.zero(value, variant.value.size)
			decode_raw(reader, key, variant.key) or_return
			decode_raw(reader, value, variant.value) or_return
			if _, err := runtime.__dynamic_map_set_without_hash(raw, variant.map_info, key, value); err != nil {
				return .Out_Of_Memory
			}
		}
	case:
		return .Unsupported_Type
	}
	return nil
}

@(private)
decode_elements :: proc(reader: ^Reader, data: rawptr, count: int, elem: ^runtime.Type_Info) -> Error {
	if is_byte(elem) {
		bytes := read_bytes(reader, count) or_return
		mem.copy(data, raw_data(bytes), count)
		return nil
	}
	for index in 0 ..< count {
		decode_raw(reader, rawptr(uintptr(data) + uintptr(index * elem.size)), elem) or_return
	}
	return nil
}

@(private)
is_struct_of_voids :: proc(info: ^runtime.Type_Info) -> bool {
	structure, ok := runtime.type_info_base(info).variant.(^runtime.Type_Info_Struct)
	return ok && structure.field_count == 0
}
