package rivet

import "base:intrinsics"
import "base:runtime"
import "core:encoding/base64"
import "core:encoding/cbor"
import "core:encoding/json"
import "core:reflect"
import "core:strconv"
import "core:strings"
import "libs:bare"

Encoding :: enum {
	Json,
	Cbor,
	Bare,
}

CLIENT_PROTOCOL_VERSION :: u16(4)
CBOR_NULL :: []byte{0xF6}
MAX_SAFE_INTEGER :: 9007199254740991

encoding_from_header :: proc(value: string) -> Encoding {
	switch value {
	case "cbor":
		return .Cbor
	case "bare":
		return .Bare
	}
	return .Json
}

encoding_name :: proc(encoding: Encoding) -> string {
	switch encoding {
	case .Json:
		return "json"
	case .Cbor:
		return "cbor"
	case .Bare:
		return "bare"
	}
	return "json"
}

content_type :: proc(encoding: Encoding) -> string {
	return "application/json" if encoding == .Json else "application/octet-stream"
}

encode_args :: proc(args: $A, allocator := context.allocator) -> (data: []byte, err: Error) {
	args := args
	items: [dynamic]cbor.Value
	items.allocator = context.temp_allocator
	when intrinsics.type_is_struct(A) {
		for field in reflect.struct_fields_zipped(A) {
			value := any{rawptr(uintptr(&args) + field.offset), field.type.id}
			append(&items, marshal_native(value) or_return)
		}
	} else {
		append(&items, marshal_native(args) or_return)
	}
	array := new_clone(cbor.Array(items[:]), context.temp_allocator)
	return encode_compat(array, allocator)
}

decode_args :: proc(data: []byte, args: ^$A, allocator := context.allocator) -> Error {
	value := decode_compat(data) or_return
	array, is_array := value.(^cbor.Array)
	if !is_array {
		array = normalize_args(value).(^cbor.Array)
	}
	when intrinsics.type_is_struct(A) {
		fields := reflect.struct_fields_zipped(A)
		entries := make([dynamic]cbor.Map_Entry, 0, len(fields), context.temp_allocator)
		for field, index in fields {
			if index >= len(array) {
				break
			}
			key := new_clone(cbor.Text(field_key(field)), context.temp_allocator)
			append(&entries, cbor.Map_Entry{key = key, value = array[index]})
		}
		return unmarshal_native(new_clone(cbor.Map(entries[:]), context.temp_allocator), args, allocator)
	} else {
		if len(array) == 0 {
			return nil
		}
		return unmarshal_native(array[0], args, allocator)
	}
}

encode_value :: proc(value: $T, allocator := context.allocator) -> (data: []byte, err: Error) {
	when size_of(T) == 0 {
		return slice_clone(CBOR_NULL, allocator), nil
	} else {
		native := marshal_native(value) or_return
		return encode_compat(native, allocator)
	}
}

decode_value :: proc(data: []byte, value: ^$T, allocator := context.allocator) -> Error {
	when size_of(T) == 0 {
		return nil
	} else {
		if len(data) == 0 || data[0] == 0xF6 || data[0] == 0xF7 {
			value^ = {}
			return nil
		}
		decoded := decode_compat(data) or_return
		return unmarshal_native(decoded, value, allocator)
	}
}

@(private)
marshal_native :: proc(value: any) -> (result: cbor.Value, err: Error) {
	encoded, marshal_err := cbor.marshal(value, cbor.ENCODE_SMALL, context.temp_allocator)
	if marshal_err != nil {
		return nil, .Encode_Failed
	}
	decoded, decode_err := cbor.decode(string(encoded), allocator = context.temp_allocator)
	if decode_err != nil {
		return nil, .Encode_Failed
	}
	return decoded, nil
}

@(private)
unmarshal_native :: proc(value: cbor.Value, target: ^$T, allocator: runtime.Allocator) -> Error {
	encoded, encode_err := cbor.encode(value, allocator = context.temp_allocator)
	if encode_err != nil {
		return .Decode_Failed
	}
	if cbor.unmarshal(string(encoded), target, allocator = allocator) != nil {
		return .Decode_Failed
	}
	return nil
}

@(private)
encode_compat :: proc(native: cbor.Value, allocator := context.allocator) -> (data: []byte, err: Error) {
	compat := to_compat(native)
	encoded, encode_err := cbor.encode(compat, allocator = allocator)
	if encode_err != nil {
		return nil, .Encode_Failed
	}
	return encoded, nil
}

@(private)
decode_compat :: proc(data: []byte) -> (value: cbor.Value, err: Error) {
	if len(data) == 0 {
		return cbor.Nil{}, nil
	}
	decoded, decode_err := cbor.decode(string(data), allocator = context.temp_allocator)
	if decode_err != nil {
		return nil, .Decode_Failed
	}
	revived, ok := from_compat(decoded)
	if !ok {
		return nil, .Decode_Failed
	}
	return revived, nil
}

@(private)
compat_tag :: proc(tag: string, value: cbor.Value) -> cbor.Value {
	array := make(cbor.Array, 2, context.temp_allocator)
	array[0] = new_clone(cbor.Text(tag), context.temp_allocator)
	array[1] = value
	return new_clone(array, context.temp_allocator)
}

@(private)
to_compat :: proc(value: cbor.Value) -> cbor.Value {
	#partial switch variant in value {
	case ^cbor.Bytes:
		encoded := base64.encode(variant^, allocator = context.temp_allocator)
		return compat_tag("$Uint8Array", new_clone(cbor.Text(encoded), context.temp_allocator))
	case u64:
		if variant > MAX_SAFE_INTEGER {
			return compat_tag("$BigInt", new_clone(cbor.Text(strconv.write_uint(make([]byte, 24, context.temp_allocator), variant, 10)), context.temp_allocator))
		}
	case cbor.Negative_U64:
		if u64(variant) >= MAX_SAFE_INTEGER {
			magnitude := u64(variant) + 1
			buffer := make([]byte, 25, context.temp_allocator)
			buffer[0] = '-'
			digits := strconv.write_uint(buffer[1:], magnitude, 10)
			return compat_tag("$BigInt", new_clone(cbor.Text(string(buffer[:len(digits) + 1])), context.temp_allocator))
		}
	case ^cbor.Array:
		items := make(cbor.Array, len(variant), context.temp_allocator)
		for item, index in variant {
			items[index] = to_compat(item)
		}
		if len(items) == 2 {
			if text, is_text := items[0].(^cbor.Text); is_text && strings.has_prefix(text^, "$") {
				items[0] = new_clone(cbor.Text(strings.concatenate({"$", text^}, context.temp_allocator)), context.temp_allocator)
			}
		}
		return new_clone(items, context.temp_allocator)
	case ^cbor.Map:
		entries := make(cbor.Map, len(variant), context.temp_allocator)
		for entry, index in variant {
			entries[index] = {key = to_compat(entry.key), value = to_compat(entry.value)}
		}
		return new_clone(entries, context.temp_allocator)
	}
	return value
}

@(private)
from_compat :: proc(value: cbor.Value) -> (result: cbor.Value, ok: bool) {
	#partial switch variant in value {
	case ^cbor.Array:
		if len(variant) == 2 {
			if text, is_text := variant[0].(^cbor.Text); is_text && strings.has_prefix(text^, "$") {
				tag := text^
				switch {
				case strings.has_prefix(tag, "$$"):
					items := make(cbor.Array, 2, context.temp_allocator)
					items[0] = new_clone(cbor.Text(tag[1:]), context.temp_allocator)
					items[1] = from_compat(variant[1]) or_return
					return new_clone(items, context.temp_allocator), true
				case tag == "$BigInt":
					digits, is_digits := variant[1].(^cbor.Text)
					if !is_digits {
						return nil, false
					}
					return bigint_value(digits^)
				case tag == "$Uint8Array" || tag == "$ArrayBuffer":
					encoded, is_encoded := variant[1].(^cbor.Text)
					if !is_encoded {
						return nil, false
					}
					decoded, decode_err := base64.decode(encoded^, allocator = context.temp_allocator)
					if decode_err != nil {
						return nil, false
					}
					return new_clone(cbor.Bytes(decoded), context.temp_allocator), true
				case tag == "$Undefined":
					return cbor.Nil{}, true
				case tag == "$Set":
					return from_compat(variant[1])
				case:
					return nil, false
				}
			}
		}
		items := make(cbor.Array, len(variant), context.temp_allocator)
		for item, index in variant {
			items[index] = from_compat(item) or_return
		}
		return new_clone(items, context.temp_allocator), true
	case ^cbor.Map:
		entries := make(cbor.Map, len(variant), context.temp_allocator)
		for entry, index in variant {
			entries[index] = {key = from_compat(entry.key) or_return, value = from_compat(entry.value) or_return}
		}
		return new_clone(entries, context.temp_allocator), true
	case cbor.Undefined:
		return cbor.Nil{}, true
	}
	return value, true
}

@(private)
bigint_value :: proc(digits: string) -> (result: cbor.Value, ok: bool) {
	if strings.has_prefix(digits, "-") {
		magnitude, parsed := strconv.parse_u64_of_base(digits[1:], 10)
		if !parsed || magnitude == 0 {
			return u64(0), parsed
		}
		return cbor.Negative_U64(magnitude - 1), true
	}
	magnitude, parsed := strconv.parse_u64_of_base(digits, 10)
	return magnitude, parsed
}

@(private)
field_key :: proc(field: reflect.Struct_Field) -> string {
	if name := string(reflect.struct_tag_get(field.tag, "cbor")); name != "" {
		key, _, _ := strings.partition(name, ",")
		return key
	}
	return field.name
}

@(private)
write_cbor_header :: proc(buffer: ^[dynamic]byte, major: u8, count: u64) {
	prefix := major << 5
	switch {
	case count < 24:
		append(buffer, prefix | u8(count))
	case count <= 0xFF:
		append(buffer, prefix | 24, u8(count))
	case count <= 0xFFFF:
		append(buffer, prefix | 25, u8(count >> 8), u8(count))
	case count <= 0xFFFF_FFFF:
		append(buffer, prefix | 26, u8(count >> 24), u8(count >> 16), u8(count >> 8), u8(count))
	case:
		append(buffer, prefix | 27)
		for shift := 56; shift >= 0; shift -= 8 {
			append(buffer, u8(count >> uint(shift)))
		}
	}
}

@(private)
write_cbor_u64_full :: proc(buffer: ^[dynamic]byte, value: u64) {
	append(buffer, 0x1B)
	for shift := 56; shift >= 0; shift -= 8 {
		append(buffer, u8(value >> uint(shift)))
	}
}

@(private)
write_cbor_text :: proc(buffer: ^[dynamic]byte, text: string) {
	write_cbor_header(buffer, 3, u64(len(text)))
	append(buffer, text)
}

@(private)
slice_clone :: proc(data: []byte, allocator := context.allocator) -> []byte {
	if data == nil {
		return nil
	}
	cloned := make([]byte, len(data), allocator)
	copy(cloned, data)
	return cloned
}

@(private)
normalize_args :: proc(value: cbor.Value, allocator := context.temp_allocator) -> cbor.Value {
	#partial switch variant in value {
	case ^cbor.Array:
		return value
	case cbor.Nil, cbor.Undefined, nil:
		return new_clone(cbor.Array{}, allocator)
	}
	array := make(cbor.Array, 1, allocator)
	array[0] = value
	return new_clone(array, allocator)
}

@(private)
cbor_map_get :: proc(value: cbor.Value, name: string) -> (found: cbor.Value, ok: bool) {
	object, is_map := value.(^cbor.Map)
	if !is_map {
		return nil, false
	}
	for entry in object {
		if key, is_text := entry.key.(^cbor.Text); is_text && key^ == name {
			return entry.value, true
		}
	}
	return nil, false
}

cbor_to_json :: proc(data: []byte, allocator := context.allocator) -> (text: []byte, err: Error) {
	if len(data) == 0 {
		return slice_clone(transmute([]byte)string("null"), allocator), nil
	}
	value, decode_err := cbor.decode(string(data), allocator = context.temp_allocator)
	if decode_err != nil {
		return nil, .Decode_Failed
	}
	converted, convert_err := cbor.to_json(value, context.temp_allocator)
	if convert_err != nil {
		return nil, .Encode_Failed
	}
	encoded, marshal_err := json.marshal(converted, allocator = allocator)
	if marshal_err != nil {
		return nil, .Encode_Failed
	}
	return encoded, nil
}

json_to_cbor :: proc(value: json.Value, allocator := context.allocator) -> (data: []byte, err: Error) {
	converted, convert_err := cbor.from_json(value, context.temp_allocator)
	if convert_err != nil {
		return nil, .Decode_Failed
	}
	encoded, encode_err := cbor.encode(converted, allocator = allocator)
	if encode_err != nil {
		return nil, .Encode_Failed
	}
	return encoded, nil
}

json_text_to_cbor :: proc(text: []byte, allocator := context.allocator) -> (data: []byte, err: Error) {
	parsed, parse_err := json.parse(text, parse_integers = true, allocator = context.temp_allocator)
	if parse_err != nil {
		return nil, .Decode_Failed
	}
	return json_to_cbor(parsed, allocator)
}

action_args_from_body :: proc(encoding: Encoding, body: []byte, allocator := context.allocator) -> (args: []byte, err: Error) {
	args_value: cbor.Value
	switch encoding {
	case .Bare:
		reader := bare.Reader{data = body}
		if _, version_err := bare.read_bytes(&reader, 2); version_err != nil {
			return nil, .Decode_Failed
		}
		length, length_err := bare.read_uvarint(&reader)
		if length_err != nil {
			return nil, .Decode_Failed
		}
		data, data_err := bare.read_bytes(&reader, int(length))
		if data_err != nil {
			return nil, .Decode_Failed
		}
		if len(data) == 0 {
			return encode_compat(new_clone(cbor.Array{}, context.temp_allocator), allocator)
		}
		return slice_clone(data, allocator), nil
	case .Cbor:
		if len(body) > 0 {
			object, decode_err := cbor.decode(string(body), allocator = context.temp_allocator)
			if decode_err != nil {
				return nil, .Decode_Failed
			}
			args_value, _ = cbor_map_get(object, "args")
		}
	case .Json:
		if len(body) > 0 {
			object, parse_err := json.parse(body, parse_integers = true, allocator = context.temp_allocator)
			if parse_err != nil {
				return nil, .Decode_Failed
			}
			fields, is_object := object.(json.Object)
			if !is_object {
				return nil, .Decode_Failed
			}
			if value, present := fields["args"]; present {
				converted, convert_err := cbor.from_json(value, context.temp_allocator)
				if convert_err != nil {
					return nil, .Decode_Failed
				}
				args_value = converted
			}
		}
	}
	encoded, encode_err := cbor.encode(normalize_args(args_value), allocator = allocator)
	if encode_err != nil {
		return nil, .Encode_Failed
	}
	return encoded, nil
}

action_body_from_args :: proc(encoding: Encoding, args: []byte, allocator := context.allocator) -> (body: []byte, err: Error) {
	buffer := make([dynamic]byte, 0, len(args) + 16, allocator)
	switch encoding {
	case .Bare:
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8))
		bare.write_uvarint(&buffer, u64(len(args)))
		append(&buffer, ..args)
	case .Cbor:
		write_cbor_header(&buffer, 5, 1)
		write_cbor_text(&buffer, "args")
		append(&buffer, ..args)
	case .Json:
		encoded := cbor_to_json(args, context.temp_allocator) or_return
		append(&buffer, `{"args":`)
		append(&buffer, ..encoded)
		append(&buffer, '}')
	}
	return buffer[:], nil
}

action_body_from_output :: proc(encoding: Encoding, output: []byte, allocator := context.allocator) -> (body: []byte, err: Error) {
	buffer := make([dynamic]byte, 0, len(output) + 16, allocator)
	switch encoding {
	case .Bare:
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8))
		bare.write_uvarint(&buffer, u64(len(output)))
		append(&buffer, ..output)
	case .Cbor:
		write_cbor_header(&buffer, 5, 1)
		write_cbor_text(&buffer, "output")
		append(&buffer, ..(output if len(output) > 0 else CBOR_NULL))
	case .Json:
		encoded := cbor_to_json(output, context.temp_allocator) or_return
		append(&buffer, `{"output":`)
		append(&buffer, ..encoded)
		append(&buffer, '}')
	}
	return buffer[:], nil
}

action_output_from_body :: proc(encoding: Encoding, body: []byte, allocator := context.allocator) -> (output: []byte, err: Error) {
	switch encoding {
	case .Bare:
		reader := bare.Reader{data = body}
		if _, version_err := bare.read_bytes(&reader, 2); version_err != nil {
			return nil, .Decode_Failed
		}
		length, length_err := bare.read_uvarint(&reader)
		if length_err != nil {
			return nil, .Decode_Failed
		}
		data, data_err := bare.read_bytes(&reader, int(length))
		if data_err != nil {
			return nil, .Decode_Failed
		}
		return slice_clone(data, allocator), nil
	case .Cbor:
		object, decode_err := cbor.decode(string(body), allocator = context.temp_allocator)
		if decode_err != nil {
			return nil, .Decode_Failed
		}
		value, _ := cbor_map_get(object, "output")
		encoded, encode_err := cbor.encode(value if value != nil else cbor.Value(cbor.Nil{}), allocator = allocator)
		if encode_err != nil {
			return nil, .Decode_Failed
		}
		return encoded, nil
	case .Json:
		object, parse_err := json.parse(body, parse_integers = true, allocator = context.temp_allocator)
		if parse_err != nil {
			return nil, .Decode_Failed
		}
		fields, is_object := object.(json.Object)
		if !is_object {
			return nil, .Decode_Failed
		}
		return json_to_cbor(fields["output"], allocator)
	}
	return nil, .Decode_Failed
}

@(private)
Bare_Actor_Specifier :: struct {
	actor_id:   string,
	generation: bare.Uint,
	key:        Maybe(string),
}

@(private)
Bare_Error :: struct {
	group:    string,
	code:     string,
	message:  string,
	metadata: Maybe([]byte),
	actor:    Maybe(Bare_Actor_Specifier),
}

error_body :: proc(encoding: Encoding, err: Remote_Error, allocator := context.allocator) -> []byte {
	switch encoding {
	case .Bare:
		fields := Bare_Error{group = err.group, code = err.code, message = err.message}
		if len(err.metadata) > 0 {
			fields.metadata = err.metadata
		}
		if actor, has_actor := err.actor.?; has_actor {
			fields.actor = Bare_Actor_Specifier{actor_id = actor.actor_id, generation = bare.Uint(actor.generation), key = actor.key}
		}
		buffer := make([dynamic]byte, 0, 64, allocator)
		append(&buffer, u8(CLIENT_PROTOCOL_VERSION), u8(CLIENT_PROTOCOL_VERSION >> 8))
		bare.encode(&buffer, fields)
		return buffer[:]
	case .Cbor:
		buffer := make([dynamic]byte, 0, 64, allocator)
		count := u64(3)
		if len(err.metadata) > 0 {
			count += 1
		}
		if _, has_actor := err.actor.?; has_actor {
			count += 1
		}
		write_cbor_header(&buffer, 5, count)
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
			write_actor_specifier_cbor(&buffer, actor)
		}
		return buffer[:]
	case .Json:
		builder := strings.builder_make(allocator)
		strings.write_string(&builder, `{"group":`)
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
		strings.write_byte(&builder, '}')
		return builder.buf[:]
	}
	return nil
}

@(private)
write_actor_specifier_cbor :: proc(buffer: ^[dynamic]byte, actor: Actor_Specifier, full_generation := false) {
	key, has_key := actor.key.?
	write_cbor_header(buffer, 5, 3 if has_key else 2)
	write_cbor_text(buffer, "actorId")
	write_cbor_text(buffer, actor.actor_id)
	write_cbor_text(buffer, "generation")
	if full_generation {
		write_cbor_u64_full(buffer, actor.generation)
	} else {
		write_cbor_header(buffer, 0, actor.generation)
	}
	if has_key {
		write_cbor_text(buffer, "key")
		write_cbor_text(buffer, key)
	}
}

@(private)
write_actor_specifier_json :: proc(builder: ^strings.Builder, actor: Actor_Specifier) {
	strings.write_string(builder, `{"actorId":`)
	write_json_string(builder, actor.actor_id)
	strings.write_string(builder, `,"generation":`)
	strings.write_u64(builder, actor.generation)
	if key, has_key := actor.key.?; has_key {
		strings.write_string(builder, `,"key":`)
		write_json_string(builder, key)
	}
	strings.write_byte(builder, '}')
}

@(private)
write_json_string :: proc(builder: ^strings.Builder, text: string) {
	encoded, _ := json.marshal(text, allocator = context.temp_allocator)
	strings.write_bytes(builder, encoded)
}

parse_error_body :: proc(status: int, response_type: string, encoding: Encoding, body: []byte, allocator := context.allocator) -> Remote_Error {
	result := Remote_Error {
		status = status,
	}
	parsed := false
	switch {
	case strings.contains(response_type, "application/json"):
		value, parse_err := json.parse(body, parse_integers = true, allocator = context.temp_allocator)
		object, is_object := value.(json.Object)
		if parse_err == nil && is_object {
			result.group = strings.clone(json_string(object["group"]), allocator)
			result.code = strings.clone(json_string(object["code"]), allocator)
			result.message = strings.clone(json_string(object["message"]), allocator)
			if metadata, has_metadata := object["metadata"]; has_metadata {
				if _, is_null := metadata.(json.Null); !is_null {
					result.metadata, _ = json_to_cbor(metadata, allocator)
				}
			}
			if actor, has_actor := object["actor"].(json.Object); has_actor {
				result.actor = parse_json_actor(actor, allocator)
			}
			parsed = result.code != ""
		}
	case encoding == .Cbor:
		value, decode_err := cbor.decode(string(body), allocator = context.temp_allocator)
		if decode_err == nil {
			group, _ := cbor_map_get(value, "group")
			code, _ := cbor_map_get(value, "code")
			message, _ := cbor_map_get(value, "message")
			result.group = strings.clone(cbor_text(group), allocator)
			result.code = strings.clone(cbor_text(code), allocator)
			result.message = strings.clone(cbor_text(message), allocator)
			if metadata, has_metadata := cbor_map_get(value, "metadata"); has_metadata {
				result.metadata, _ = cbor.encode(metadata, allocator = allocator)
			}
			parsed = result.code != ""
		}
	case encoding == .Bare && len(body) > 2:
		fields: Bare_Error
		if bare.unmarshal(body[2:], &fields, allocator) == nil {
			result.group, result.code, result.message = fields.group, fields.code, fields.message
			result.metadata = fields.metadata.? or_else nil
			if actor, has_actor := fields.actor.?; has_actor {
				result.actor = Actor_Specifier{actor_id = actor.actor_id, generation = u64(actor.generation), key = actor.key}
			}
			parsed = result.code != ""
		}
	}
	if !parsed {
		return {status = status, group = "http", code = "unexpected_response", message = strings.clone(string(body), allocator)}
	}
	return result
}

@(private)
parse_json_actor :: proc(object: json.Object, allocator := context.allocator) -> Actor_Specifier {
	actor := Actor_Specifier {
		actor_id = strings.clone(json_string(object["actorId"]), allocator),
	}
	#partial switch generation in object["generation"] {
	case json.Integer:
		actor.generation = u64(generation)
	case json.Float:
		actor.generation = u64(generation)
	}
	if key, has_key := object["key"].(json.String); has_key {
		actor.key = strings.clone(string(key), allocator)
	}
	return actor
}

@(private)
json_string :: proc(value: json.Value) -> string {
	text, _ := value.(json.String)
	return string(text)
}

@(private)
cbor_text :: proc(value: cbor.Value) -> string {
	text, ok := value.(^cbor.Text)
	return text^ if ok else ""
}
