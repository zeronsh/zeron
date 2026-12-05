package workflow

import "base:runtime"
import "core:encoding/endian"
import "libs:bare"
import "libs:rivet"

RECORD_VERSION :: u16(1)

Loop_Marker :: struct {
	loop:      u32,
	iteration: u32,
}

Path_Segment :: union #no_nil {
	u32,
	Loop_Marker,
}

Entry_Status :: enum u32 {
	Pending,
	Running,
	Completed,
	Failed,
	Exhausted,
}

Sleep_State :: enum u32 {
	Pending,
	Completed,
	Interrupted,
}

Branch_Status :: enum u32 {
	Pending,
	Running,
	Completed,
	Failed,
	Cancelled,
}

Step_Record :: struct {
	output: Maybe([]byte),
	error:  Maybe(string),
}

Loop_Record :: struct {
	state:     []byte,
	iteration: u32,
	output:    Maybe([]byte),
}

Sleep_Record :: struct {
	deadline: u64,
	state:    Sleep_State,
}

Message_Record :: struct {
	name: string,
	data: []byte,
}

Checkpoint_Record :: struct {
	name: string,
}

Branch_Record :: struct {
	name:   string,
	status: Branch_Status,
	output: Maybe([]byte),
	error:  Maybe(string),
}

Join_Record :: struct {
	branches: []Branch_Record,
}

Race_Record :: struct {
	winner:   Maybe(string),
	branches: []Branch_Record,
}

Removed_Record :: struct {
	original_type: string,
	original_name: Maybe(string),
}

Version_Record :: struct {
	resolved: u32,
	latest:   u32,
}

Entry_Kind :: union #no_nil {
	Step_Record,
	Loop_Record,
	Sleep_Record,
	Message_Record,
	Checkpoint_Record,
	Join_Record,
	Race_Record,
	Removed_Record,
	Version_Record,
}

Entry_Record :: struct {
	id:       string,
	location: []Path_Segment,
	kind:     Entry_Kind,
}

Metadata_Record :: struct {
	status:                Entry_Status,
	error:                 Maybe(string),
	attempts:              u32,
	last_attempt_at:       u64,
	created_at:            u64,
	completed_at:          Maybe(u64),
	rollback_completed_at: Maybe(u64),
	rollback_error:        Maybe(string),
}

Entry_Type :: enum {
	Step,
	Loop,
	Sleep,
	Message,
	Rollback_Checkpoint,
	Join,
	Race,
	Removed,
	Version_Check,
}

ENTRY_TYPE_NAMES := [Entry_Type]string {
	.Step                = "step",
	.Loop                = "loop",
	.Sleep               = "sleep",
	.Message             = "message",
	.Rollback_Checkpoint = "rollback_checkpoint",
	.Join                = "join",
	.Race                = "race",
	.Removed             = "removed",
	.Version_Check       = "version_check",
}

State :: enum {
	Pending,
	Running,
	Sleeping,
	Failed,
	Completed,
	Cancelled,
	Rolling_Back,
}

STATE_NAMES := [State]string {
	.Pending      = "pending",
	.Running      = "running",
	.Sleeping     = "sleeping",
	.Failed       = "failed",
	.Completed    = "completed",
	.Cancelled    = "cancelled",
	.Rolling_Back = "rolling_back",
}

Error_Info :: struct {
	name:    string,
	message: string,
}

entry_type :: proc(kind: Entry_Kind) -> Entry_Type {
	switch _ in kind {
	case Step_Record:
		return .Step
	case Loop_Record:
		return .Loop
	case Sleep_Record:
		return .Sleep
	case Message_Record:
		return .Message
	case Checkpoint_Record:
		return .Rollback_Checkpoint
	case Join_Record:
		return .Join
	case Race_Record:
		return .Race
	case Removed_Record:
		return .Removed
	case Version_Record:
		return .Version_Check
	}
	return .Step
}

encode_entry :: proc(record: Entry_Record, allocator := context.allocator) -> (data: []byte, ok: bool) {
	return encode_versioned(record, allocator)
}

decode_entry :: proc(data: []byte, allocator := context.allocator) -> (record: Entry_Record, ok: bool) {
	return decode_versioned(data, Entry_Record, allocator)
}

encode_metadata :: proc(record: Metadata_Record, allocator := context.allocator) -> (data: []byte, ok: bool) {
	return encode_versioned(record, allocator)
}

decode_metadata :: proc(data: []byte, allocator := context.allocator) -> (record: Metadata_Record, ok: bool) {
	return decode_versioned(data, Metadata_Record, allocator)
}

parse_state :: proc(text: string) -> (state: State, ok: bool) {
	for name, candidate in STATE_NAMES {
		if name == text {
			return candidate, true
		}
	}
	return .Pending, false
}

encode_error_info :: proc(info: Error_Info, allocator := context.allocator) -> (data: []byte, ok: bool) {
	encoded, err := rivet.encode_value(info, allocator)
	return encoded, err == nil
}

decode_error_info :: proc(data: []byte, allocator := context.allocator) -> (info: Error_Info, ok: bool) {
	ok = rivet.decode_value(data, &info, allocator) == nil
	return
}

free_entry_record :: proc(record: ^Entry_Record, allocator: runtime.Allocator) {
	delete(record.id, allocator)
	delete(record.location, allocator)
	free_entry_kind(&record.kind, allocator)
	record^ = {}
}

free_entry_kind :: proc(kind: ^Entry_Kind, allocator: runtime.Allocator) {
	switch &value in kind^ {
	case Step_Record:
		free_maybe_bytes(&value.output, allocator)
		free_maybe_string(&value.error, allocator)
	case Loop_Record:
		delete(value.state, allocator)
		free_maybe_bytes(&value.output, allocator)
	case Sleep_Record:
	case Message_Record:
		delete(value.name, allocator)
		delete(value.data, allocator)
	case Checkpoint_Record:
		delete(value.name, allocator)
	case Join_Record:
		free_branches(value.branches, allocator)
	case Race_Record:
		free_maybe_string(&value.winner, allocator)
		free_branches(value.branches, allocator)
	case Removed_Record:
		delete(value.original_type, allocator)
		free_maybe_string(&value.original_name, allocator)
	case Version_Record:
	}
}

free_metadata_record :: proc(record: ^Metadata_Record, allocator: runtime.Allocator) {
	free_maybe_string(&record.error, allocator)
	free_maybe_string(&record.rollback_error, allocator)
}

@(private)
free_branches :: proc(branches: []Branch_Record, allocator: runtime.Allocator) {
	for &branch in branches {
		delete(branch.name, allocator)
		free_maybe_bytes(&branch.output, allocator)
		free_maybe_string(&branch.error, allocator)
	}
	delete(branches, allocator)
}

@(private)
free_maybe_bytes :: proc(value: ^Maybe([]byte), allocator: runtime.Allocator) {
	if bytes, present := value.?; present {
		delete(bytes, allocator)
	}
	value^ = nil
}

@(private)
free_maybe_string :: proc(value: ^Maybe(string), allocator: runtime.Allocator) {
	if text, present := value.?; present {
		delete(text, allocator)
	}
	value^ = nil
}

@(private)
set_maybe_bytes :: proc(target: ^Maybe([]byte), value: Maybe([]byte), allocator: runtime.Allocator) {
	free_maybe_bytes(target, allocator)
	if bytes, present := value.?; present {
		target^ = clone_bytes(bytes, allocator) if bytes != nil else make([]byte, 0, allocator)
	}
}

@(private)
set_maybe_string :: proc(target: ^Maybe(string), value: Maybe(string), allocator: runtime.Allocator) {
	free_maybe_string(target, allocator)
	if text, present := value.?; present {
		target^ = clone_string(text, allocator)
	}
}

@(private)
clone_string :: proc(text: string, allocator: runtime.Allocator) -> string {
	return string(clone_bytes(transmute([]byte)text, allocator))
}

@(private)
encode_versioned :: proc(record: $T, allocator: runtime.Allocator) -> (data: []byte, ok: bool) {
	record := record
	buffer := make([dynamic]byte, 2, 64, allocator)
	endian.put_u16(buffer[:2], .Little, RECORD_VERSION)
	if bare.encode(&buffer, record) != nil {
		delete(buffer)
		return nil, false
	}
	return buffer[:], true
}

@(private)
decode_versioned :: proc(data: []byte, $T: typeid, allocator: runtime.Allocator) -> (record: T, ok: bool) {
	if len(data) < 2 {
		return {}, false
	}
	version, _ := endian.get_u16(data[:2], .Little)
	if version != RECORD_VERSION {
		return {}, false
	}
	reader := bare.Reader{data = data, offset = 2}
	if bare.decode(&reader, &record, allocator) != nil || reader.offset != len(data) {
		return {}, false
	}
	return record, true
}
