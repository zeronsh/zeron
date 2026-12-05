package workflow

import "base:runtime"
import "core:crypto"
import "core:encoding/uuid"
import "core:strconv"
import "core:strings"

Entry :: struct {
	using record: Entry_Record,
	key:          string,
	dirty:        bool,
}

Metadata :: struct {
	using record: Metadata_Record,
	dirty:        bool,
}

Store :: struct {
	allocator:     runtime.Allocator,
	names:         [dynamic]string,
	name_index:    map[string]u32,
	flushed_names: int,
	entries:       map[string]^Entry,
	metadata:      map[string]^Metadata,
	state:         State,
	flushed_state: Maybe(State),
	error:         Maybe(Error_Info),
	flushed_error: Maybe(Error_Info),
	has_input:     bool,
}

CBOR_UNDEFINED :: []byte{0xF7}

store_init :: proc(store: ^Store, allocator := context.allocator) {
	store^ = {
		allocator  = allocator,
		names      = make([dynamic]string, allocator),
		name_index = make(map[string]u32, allocator),
		entries    = make(map[string]^Entry, allocator),
		metadata   = make(map[string]^Metadata, allocator),
	}
}

store_destroy :: proc(store: ^Store) {
	allocator := store.allocator
	for _, entry in store.entries {
		free_entry(entry, allocator)
	}
	for id, metadata in store.metadata {
		delete(id, allocator)
		free_metadata(metadata, allocator)
	}
	for name in store.names {
		delete(name, allocator)
	}
	free_error_info(&store.error, allocator)
	free_error_info(&store.flushed_error, allocator)
	delete(store.names)
	delete(store.name_index)
	delete(store.entries)
	delete(store.metadata)
	store^ = {}
}

store_load :: proc(store: ^Store, rows: []Row) -> (ok: bool) {
	allocator := store.allocator
	pending := make([dynamic]Entry_Record, context.temp_allocator)
	for row in rows {
		offset := 0
		section := tuple_read_int(row.key, &offset) or_return
		switch section {
		case KEY_NAMES:
			index := tuple_read_int(row.key, &offset) or_return
			for u64(len(store.names)) <= index {
				append(&store.names, "")
			}
			delete(store.names[index], allocator)
			store.names[index] = clone_string(string(row.value), allocator)
		case KEY_HISTORY:
			record := decode_entry(row.value, allocator) or_return
			append(&pending, record)
		case KEY_WORKFLOW:
			field := tuple_read_int(row.key, &offset) or_return
			switch field {
			case FIELD_STATE:
				state := parse_state(string(row.value)) or_return
				store.state = state
				store.flushed_state = state
			case FIELD_ERROR:
				info := decode_error_info(row.value, allocator) or_return
				store.error = info
				store.flushed_error = clone_error_info(info, allocator)
			case FIELD_INPUT:
				store.has_input = true
			}
		case KEY_METADATA:
			id := tuple_read_string(row.key, &offset, allocator) or_return
			record, decoded := decode_metadata(row.value, allocator)
			if !decoded {
				delete(id, allocator)
				return false
			}
			metadata := new(Metadata, allocator)
			metadata.record = record
			if previous, found := store.metadata[id]; found {
				free_metadata(previous, allocator)
				delete(id, allocator)
				store.metadata[id] = metadata
			} else {
				store.metadata[id] = metadata
			}
		}
	}
	store.flushed_names = len(store.names)
	for name, index in store.names {
		store.name_index[name] = u32(index)
	}
	for record in pending {
		entry := new(Entry, allocator)
		entry.record = record
		key, resolved := location_key(store, record.location, allocator)
		if !resolved {
			free_entry(entry, allocator)
			return false
		}
		entry.key = key
		if previous, found := store.entries[key]; found {
			free_entry(previous, allocator)
		}
		store.entries[key] = entry
	}
	return true
}

register_name :: proc(store: ^Store, name: string) -> u32 {
	if index, found := store.name_index[name]; found {
		return index
	}
	owned := clone_string(name, store.allocator)
	append(&store.names, owned)
	index := u32(len(store.names) - 1)
	store.name_index[owned] = index
	return index
}

location_key :: proc(store: ^Store, location: []Path_Segment, allocator := context.allocator) -> (key: string, ok: bool) {
	builder := strings.builder_make(allocator)
	for segment, position in location {
		if position > 0 {
			strings.write_byte(&builder, '/')
		}
		switch value in segment {
		case u32:
			if int(value) >= len(store.names) {
				strings.builder_destroy(&builder)
				return "", false
			}
			strings.write_string(&builder, store.names[value])
		case Loop_Marker:
			strings.write_byte(&builder, '~')
			strings.write_u64(&builder, u64(value.iteration))
		}
	}
	return strings.to_string(builder), true
}

child_key :: proc(parent: string, name: string, allocator := context.allocator) -> string {
	if parent == "" {
		return strings.clone(name, allocator)
	}
	return strings.concatenate({parent, "/", name}, allocator)
}

iteration_key :: proc(parent: string, iteration: u32, allocator := context.allocator) -> string {
	buffer: [16]byte
	digits := strconv.write_uint(buffer[:], u64(iteration), 10)
	if parent == "" {
		return strings.concatenate({"~", digits}, allocator)
	}
	return strings.concatenate({parent, "/~", digits}, allocator)
}

key_under :: proc(key: string, prefix: string) -> bool {
	if prefix == "" {
		return true
	}
	if key == prefix {
		return true
	}
	return len(key) > len(prefix) && key[len(prefix)] == '/' && key[:len(prefix)] == prefix
}

location_has_prefix :: proc(prefix: []Path_Segment, location: []Path_Segment) -> bool {
	if len(prefix) > len(location) {
		return false
	}
	for segment, index in prefix {
		if segment != location[index] {
			return false
		}
	}
	return true
}

new_entry :: proc(store: ^Store, location: []Path_Segment, key: string, kind: Entry_Kind) -> ^Entry {
	allocator := store.allocator
	entry := new(Entry, allocator)
	entry.id = new_entry_id(allocator)
	entry.location = make([]Path_Segment, len(location), allocator)
	copy(entry.location, location)
	entry.kind = kind
	entry.key = clone_string(key, allocator)
	entry.dirty = true
	store.entries[entry.key] = entry
	return entry
}

remove_entry :: proc(store: ^Store, entry: ^Entry) {
	allocator := store.allocator
	delete_key(&store.entries, entry.key)
	if metadata, found := store.metadata[entry.id]; found {
		stored_id, _ := delete_key(&store.metadata, entry.id)
		delete(stored_id, allocator)
		free_metadata(metadata, allocator)
	}
	free_entry(entry, allocator)
}

metadata_for :: proc(store: ^Store, entry: ^Entry, now: i64) -> ^Metadata {
	if metadata, found := store.metadata[entry.id]; found {
		return metadata
	}
	metadata := new(Metadata, store.allocator)
	metadata.status = .Pending
	metadata.created_at = u64(max(now, 0))
	metadata.dirty = true
	store.metadata[clone_string(entry.id, store.allocator)] = metadata
	return metadata
}

set_store_error :: proc(store: ^Store, info: Error_Info) {
	free_error_info(&store.error, store.allocator)
	store.error = clone_error_info(info, store.allocator)
}

@(private)
new_entry_id :: proc(allocator: runtime.Allocator) -> string {
	context.random_generator = crypto.random_generator()
	return uuid.to_string_allocated(uuid.generate_v4(), allocator)
}

@(private)
free_entry :: proc(entry: ^Entry, allocator: runtime.Allocator) {
	delete(entry.key, allocator)
	free_entry_record(&entry.record, allocator)
	free(entry, allocator)
}

@(private)
free_metadata :: proc(metadata: ^Metadata, allocator: runtime.Allocator) {
	free_metadata_record(&metadata.record, allocator)
	free(metadata, allocator)
}

@(private)
clone_error_info :: proc(info: Error_Info, allocator: runtime.Allocator) -> Error_Info {
	return {name = clone_string(info.name, allocator), message = clone_string(info.message, allocator)}
}

@(private)
free_error_info :: proc(info: ^Maybe(Error_Info), allocator: runtime.Allocator) {
	if value, present := info.?; present {
		delete(value.name, allocator)
		delete(value.message, allocator)
	}
	info^ = nil
}
