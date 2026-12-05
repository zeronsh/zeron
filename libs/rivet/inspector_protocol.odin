package rivet

import "base:runtime"
import "core:mem"
import "core:reflect"
import "libs:bare"

INSPECTOR_PROTOCOL_VERSION :: u16(6)

@(private)
INSPECTOR_LEGACY_VERSION :: u16(5)
@(private)
INSPECTOR_OLDEST_VERSION :: u16(4)
@(private)
INSPECTOR_FIRST_SCHEDULE_VERSION :: u16(6)

Inspector_Patch_State_Request :: struct {
	state: []byte,
}

Inspector_State_Request :: struct {
	id: u64,
}

Inspector_Connections_Request :: struct {
	id: u64,
}

Inspector_Action_Request :: struct {
	id:   u64,
	name: string,
	args: []byte,
}

Inspector_Rpcs_List_Request :: struct {
	id: u64,
}

Inspector_Trace_Query_Request :: struct {
	id:       u64,
	start_ms: u64,
	end_ms:   u64,
	limit:    u64,
}

Inspector_Queue_Request :: struct {
	id:    u64,
	limit: u64,
}

Inspector_Workflow_History_Request :: struct {
	id: u64,
}

Inspector_Workflow_Replay_Request :: struct {
	id:       u64,
	entry_id: Maybe(string),
}

Inspector_Database_Schema_Request :: struct {
	id: u64,
}

Inspector_Database_Table_Rows_Request :: struct {
	id:     u64,
	table:  string,
	limit:  u64,
	offset: u64,
}

Inspector_Schedules_Request :: struct {
	id: u64,
}

Inspector_Schedule_History_Request :: struct {
	id:          u64,
	schedule_id: string,
	limit:       u64,
}

Inspector_Schedule_Delete_Request :: struct {
	id:          u64,
	schedule_id: string,
	kind:        string,
}

Inspector_To_Server :: union #no_nil {
	Inspector_Patch_State_Request,
	Inspector_State_Request,
	Inspector_Connections_Request,
	Inspector_Action_Request,
	Inspector_Rpcs_List_Request,
	Inspector_Trace_Query_Request,
	Inspector_Queue_Request,
	Inspector_Workflow_History_Request,
	Inspector_Workflow_Replay_Request,
	Inspector_Database_Schema_Request,
	Inspector_Database_Table_Rows_Request,
	Inspector_Schedules_Request,
	Inspector_Schedule_History_Request,
	Inspector_Schedule_Delete_Request,
}

Inspector_Connection :: struct {
	id:      string,
	details: []byte,
}

Inspector_Tab_Config_Entry :: struct {
	id:     string,
	label:  Maybe(string),
	icon:   Maybe(string),
	hidden: bool,
}

Inspector_Schedule :: struct {
	id:          string,
	name:        Maybe(string),
	kind:        string,
	action:      string,
	args:        []byte,
	next_run_at: u64,
	last_run_at: Maybe(u64),
	expression:  Maybe(string),
	timezone:    Maybe(string),
	interval_ms: Maybe(u64),
	max_history: Maybe(u64),
}

Inspector_Schedule_Error :: struct {
	group:    string,
	code:     string,
	message:  string,
	metadata: Maybe([]byte),
}

Inspector_Schedule_Fire :: struct {
	action:       string,
	scheduled_at: u64,
	fired_at:     u64,
	finished_at:  Maybe(u64),
	result:       string,
	error:        Maybe(Inspector_Schedule_Error),
}

Inspector_Init_V4 :: struct {
	connections:         []Inspector_Connection,
	state:               Maybe([]byte),
	is_state_enabled:    bool,
	rpcs:                []string,
	is_database_enabled: bool,
	queue_size:          u64,
	workflow_history:    Maybe([]byte),
	is_workflow_enabled: bool,
}

Inspector_Init_V5 :: struct {
	using v4:   Inspector_Init_V4,
	tab_config: []Inspector_Tab_Config_Entry,
}

Inspector_Init :: struct {
	using v5:  Inspector_Init_V5,
	schedules: []Inspector_Schedule,
}

Inspector_State_Response :: struct {
	rid:              u64,
	state:            Maybe([]byte),
	is_state_enabled: bool,
}

Inspector_Connections_Response :: struct {
	rid:         u64,
	connections: []Inspector_Connection,
}

Inspector_Action_Response :: struct {
	rid:    u64,
	output: []byte,
}

Inspector_Connections_Updated :: struct {
	connections: []Inspector_Connection,
}

Inspector_Queue_Updated :: struct {
	queue_size: u64,
}

Inspector_State_Updated :: struct {
	state: []byte,
}

Inspector_Workflow_History_Updated :: struct {
	history: []byte,
}

Inspector_Schedules_Updated :: struct {
	schedules: []Inspector_Schedule,
}

Inspector_Rpcs_List_Response :: struct {
	rid:  u64,
	rpcs: []string,
}

Inspector_Trace_Query_Response :: struct {
	rid:     u64,
	payload: []byte,
}

Inspector_Queue_Message_Summary :: struct {
	id:            u64,
	name:          string,
	created_at_ms: u64,
}

Inspector_Queue_Status :: struct {
	size:      u64,
	max_size:  u64,
	messages:  []Inspector_Queue_Message_Summary,
	truncated: bool,
}

Inspector_Queue_Response :: struct {
	rid:    u64,
	status: Inspector_Queue_Status,
}

Inspector_Workflow_History_Response :: struct {
	rid:                 u64,
	history:             Maybe([]byte),
	is_workflow_enabled: bool,
}

Inspector_Workflow_Replay_Response :: struct {
	rid:                 u64,
	history:             Maybe([]byte),
	is_workflow_enabled: bool,
}

Inspector_Schedules_Response :: struct {
	rid:       u64,
	schedules: []Inspector_Schedule,
}

Inspector_Schedule_History_Response :: struct {
	rid:         u64,
	schedule_id: string,
	history:     []Inspector_Schedule_Fire,
}

Inspector_Schedule_Delete_Response :: struct {
	rid:         u64,
	schedule_id: string,
	deleted:     bool,
}

Inspector_Error_Message :: struct {
	message: string,
}

Inspector_Database_Schema_Response :: struct {
	rid:    u64,
	schema: []byte,
}

Inspector_Database_Table_Rows_Response :: struct {
	rid:    u64,
	result: []byte,
}

Inspector_To_Client :: union #no_nil {
	Inspector_State_Response,
	Inspector_Connections_Response,
	Inspector_Action_Response,
	Inspector_Connections_Updated,
	Inspector_Queue_Updated,
	Inspector_State_Updated,
	Inspector_Workflow_History_Updated,
	Inspector_Schedules_Updated,
	Inspector_Rpcs_List_Response,
	Inspector_Trace_Query_Response,
	Inspector_Queue_Response,
	Inspector_Workflow_History_Response,
	Inspector_Workflow_Replay_Response,
	Inspector_Schedules_Response,
	Inspector_Schedule_History_Response,
	Inspector_Schedule_Delete_Response,
	Inspector_Error_Message,
	Inspector_Init,
	Inspector_Database_Schema_Response,
	Inspector_Database_Table_Rows_Response,
}

Inspector_Wire :: struct {
	version:  u16,
	embedded: bool,
}

@(private = "file")
PRE_SCHEDULE_CLIENT_TAGS := [20]i64{0, 1, 2, 3, 4, 5, 6, -1, 7, 8, 9, 10, 11, -1, -1, -1, 12, 13, 14, 15}

@(private = "file")
PRE_SCHEDULE_SERVER_TAG_COUNT :: 11

@(private = "file")
INIT_CLIENT_TAG :: 17

inspector_encode_to_client :: proc(message: Inspector_To_Client, wire: Inspector_Wire, allocator := context.allocator) -> (frame: []byte, ok: bool) {
	message := message
	tag := reflect.get_union_variant_raw_tag(message)
	wire_tag := tag
	if wire.version < INSPECTOR_FIRST_SCHEDULE_VERSION {
		wire_tag = PRE_SCHEDULE_CLIENT_TAGS[tag]
		if wire_tag < 0 {
			return nil, false
		}
	}
	buffer := make([dynamic]byte, 0, 64, allocator)
	if wire.embedded {
		append(&buffer, u8(wire.version), u8(wire.version >> 8))
	}
	bare.write_uvarint(&buffer, u64(wire_tag))
	if init, is_init := &message.(Inspector_Init); is_init && wire.version < INSPECTOR_FIRST_SCHEDULE_VERSION {
		if wire.version == INSPECTOR_LEGACY_VERSION {
			inspector_write_value(&buffer, &init.v5, type_info_of(Inspector_Init_V5))
		} else {
			inspector_write_value(&buffer, &init.v4, type_info_of(Inspector_Init_V4))
		}
		return buffer[:], true
	}
	variant := reflect.get_union_variant(message)
	inspector_write_value(&buffer, variant.data, type_info_of(variant.id))
	return buffer[:], true
}

inspector_decode_to_server :: proc(data: []byte, wire: Inspector_Wire, allocator := context.allocator) -> (message: Inspector_To_Server, ok: bool) {
	payload, version := inspector_unframe(data, wire) or_return
	limit := u64(PRE_SCHEDULE_SERVER_TAG_COUNT) if version < INSPECTOR_FIRST_SCHEDULE_VERSION else u64(len(type_info_base_union(Inspector_To_Server).variants))
	reader := bare.Reader{data = payload}
	tag, tag_err := bare.read_uvarint(&reader)
	if tag_err != nil || tag >= limit {
		return {}, false
	}
	context.allocator = allocator
	inspector_read_union_variant(&reader, &message, tag) or_return
	return message, true
}

inspector_encode_to_server :: proc(message: Inspector_To_Server, wire: Inspector_Wire, allocator := context.allocator) -> (frame: []byte, ok: bool) {
	message := message
	tag := reflect.get_union_variant_raw_tag(message)
	if wire.version < INSPECTOR_FIRST_SCHEDULE_VERSION && tag >= PRE_SCHEDULE_SERVER_TAG_COUNT {
		return nil, false
	}
	buffer := make([dynamic]byte, 0, 32, allocator)
	if wire.embedded {
		append(&buffer, u8(wire.version), u8(wire.version >> 8))
	}
	bare.write_uvarint(&buffer, u64(tag))
	variant := reflect.get_union_variant(message)
	inspector_write_value(&buffer, variant.data, type_info_of(variant.id))
	return buffer[:], true
}

inspector_decode_to_client :: proc(data: []byte, wire: Inspector_Wire, allocator := context.allocator) -> (message: Inspector_To_Client, ok: bool) {
	payload, version := inspector_unframe(data, wire) or_return
	reader := bare.Reader{data = payload}
	wire_tag, tag_err := bare.read_uvarint(&reader)
	if tag_err != nil {
		return {}, false
	}
	tag := wire_tag
	if version < INSPECTOR_FIRST_SCHEDULE_VERSION {
		found := false
		for mapped, index in PRE_SCHEDULE_CLIENT_TAGS {
			if mapped >= 0 && u64(mapped) == wire_tag {
				tag = u64(index)
				found = true
				break
			}
		}
		if !found {
			return {}, false
		}
	} else if tag >= len(PRE_SCHEDULE_CLIENT_TAGS) {
		return {}, false
	}
	context.allocator = allocator
	if tag == INIT_CLIENT_TAG && version < INSPECTOR_FIRST_SCHEDULE_VERSION {
		init: Inspector_Init
		if version == INSPECTOR_LEGACY_VERSION {
			inspector_read_value(&reader, &init.v5, type_info_of(Inspector_Init_V5)) or_return
		} else {
			inspector_read_value(&reader, &init.v4, type_info_of(Inspector_Init_V4)) or_return
		}
		return init, true
	}
	inspector_read_union_variant(&reader, &message, tag) or_return
	return message, true
}

@(private)
inspector_version_supported :: proc(version: u16) -> bool {
	return version >= INSPECTOR_OLDEST_VERSION && version <= INSPECTOR_PROTOCOL_VERSION
}

@(private = "file")
inspector_unframe :: proc(data: []byte, wire: Inspector_Wire) -> (payload: []byte, version: u16, ok: bool) {
	if !wire.embedded {
		return data, wire.version, true
	}
	if len(data) < 2 {
		return nil, 0, false
	}
	version = u16(data[0]) | u16(data[1]) << 8
	if !inspector_version_supported(version) {
		return nil, 0, false
	}
	return data[2:], version, true
}

@(private = "file")
type_info_base_union :: proc($T: typeid) -> ^runtime.Type_Info_Union {
	return runtime.type_info_base(type_info_of(T)).variant.(^runtime.Type_Info_Union)
}

@(private = "file")
inspector_read_union_variant :: proc(reader: ^bare.Reader, message: ^$T, tag: u64) -> bool {
	info := type_info_base_union(T)
	if tag >= u64(len(info.variants)) {
		return false
	}
	inspector_read_value(reader, message, info.variants[tag]) or_return
	reflect.set_union_variant_raw_tag(any{message, typeid_of(T)}, i64(tag))
	return true
}

@(private)
inspector_write_value :: proc(buffer: ^[dynamic]byte, data: rawptr, info: ^runtime.Type_Info) {
	base := runtime.type_info_base(info)
	#partial switch variant in base.variant {
	case ^runtime.Type_Info_Integer:
		value, _ := reflect.as_u64(any{data, info.id})
		bare.write_uvarint(buffer, value)
	case ^runtime.Type_Info_Boolean:
		append(buffer, 1 if (^bool)(data)^ else 0)
	case ^runtime.Type_Info_String:
		text := (^string)(data)^
		bare.write_uvarint(buffer, u64(len(text)))
		append(buffer, text)
	case ^runtime.Type_Info_Slice:
		slice := (^runtime.Raw_Slice)(data)
		bare.write_uvarint(buffer, u64(slice.len))
		if variant.elem.size == 1 {
			append(buffer, ..mem.byte_slice(slice.data, slice.len))
			return
		}
		for index in 0 ..< slice.len {
			inspector_write_value(buffer, rawptr(uintptr(slice.data) + uintptr(index * variant.elem.size)), variant.elem)
		}
	case ^runtime.Type_Info_Struct:
		for index in 0 ..< int(variant.field_count) {
			inspector_write_value(buffer, rawptr(uintptr(data) + variant.offsets[index]), variant.types[index])
		}
	case ^runtime.Type_Info_Union:
		tag := reflect.get_union_variant_raw_tag(any{data, info.id})
		if variant.no_nil {
			bare.write_uvarint(buffer, u64(tag))
			inspector_write_value(buffer, data, variant.variants[tag])
			return
		}
		if tag == 0 {
			append(buffer, 0)
			return
		}
		append(buffer, 1)
		inspector_write_value(buffer, data, variant.variants[tag - 1])
	case:
		panic("rivet: unsupported inspector protocol field type")
	}
}

@(private)
inspector_read_value :: proc(reader: ^bare.Reader, data: rawptr, info: ^runtime.Type_Info) -> bool {
	base := runtime.type_info_base(info)
	#partial switch variant in base.variant {
	case ^runtime.Type_Info_Integer:
		value, err := bare.read_uvarint(reader)
		if err != nil {
			return false
		}
		(^u64)(data)^ = value
	case ^runtime.Type_Info_Boolean:
		bytes, err := bare.read_bytes(reader, 1)
		if err != nil || bytes[0] > 1 {
			return false
		}
		(^bool)(data)^ = bytes[0] == 1
	case ^runtime.Type_Info_String:
		bytes := inspector_read_data(reader) or_return
		(^string)(data)^ = string(slice_clone(bytes))
	case ^runtime.Type_Info_Slice:
		if variant.elem.size == 1 {
			bytes := inspector_read_data(reader) or_return
			(^[]byte)(data)^ = slice_clone(bytes)
			return true
		}
		count, err := bare.read_uvarint(reader)
		if err != nil || count > u64(len(reader.data) - reader.offset) {
			return false
		}
		elements, alloc_err := mem.alloc(int(count) * variant.elem.size, variant.elem.align)
		if alloc_err != nil && count > 0 {
			return false
		}
		(^runtime.Raw_Slice)(data)^ = {elements, int(count)}
		for index in 0 ..< int(count) {
			inspector_read_value(reader, rawptr(uintptr(elements) + uintptr(index * variant.elem.size)), variant.elem) or_return
		}
	case ^runtime.Type_Info_Struct:
		for index in 0 ..< int(variant.field_count) {
			inspector_read_value(reader, rawptr(uintptr(data) + variant.offsets[index]), variant.types[index]) or_return
		}
	case ^runtime.Type_Info_Union:
		mem.zero(data, base.size)
		if variant.no_nil {
			tag, err := bare.read_uvarint(reader)
			if err != nil || tag >= u64(len(variant.variants)) {
				return false
			}
			inspector_read_value(reader, data, variant.variants[tag]) or_return
			reflect.set_union_variant_raw_tag(any{data, info.id}, i64(tag))
			return true
		}
		present, err := bare.read_bytes(reader, 1)
		if err != nil || present[0] > 1 {
			return false
		}
		if present[0] == 1 {
			inspector_read_value(reader, data, variant.variants[0]) or_return
			reflect.set_union_variant_raw_tag(any{data, info.id}, 1)
		}
	case:
		return false
	}
	return true
}

@(private = "file")
inspector_read_data :: proc(reader: ^bare.Reader) -> (bytes: []byte, ok: bool) {
	count, err := bare.read_uvarint(reader)
	if err != nil || count > u64(len(reader.data) - reader.offset) {
		return nil, false
	}
	read, read_err := bare.read_bytes(reader, int(count))
	return read, read_err == nil
}
