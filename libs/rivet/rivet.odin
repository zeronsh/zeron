package rivet

import "core:fmt"
import "core:strings"

None :: struct {}

Actor :: struct($Tag: typeid, $Input: typeid, $Params: typeid) {
	name: string,
}

Action :: struct($Tag: typeid, $Args: typeid, $Result: typeid) {
	name: string,
}

Event :: struct($Tag: typeid, $Payload: typeid) {
	name: string,
}

Error :: union {
	Remote_Error,
	Transport_Error,
	Codec_Error,
}

Remote_Error :: struct {
	status:   int,
	group:    string,
	code:     string,
	message:  string,
	metadata: []byte,
	actor:    Maybe(Actor_Specifier),
}

Actor_Specifier :: struct {
	actor_id:   string,
	generation: u64,
	key:        Maybe(string),
}

Transport_Error :: enum {
	Connect_Failed,
	Timed_Out,
	Disconnected,
	Failed,
	Closed,
}

Codec_Error :: enum {
	Encode_Failed,
	Decode_Failed,
}

INTERNAL_MESSAGE :: "An internal error occurred"

user_error :: proc(code: string, message: string) -> Error {
	return Remote_Error{status = 400, group = "user", code = code, message = message}
}

user_error_with :: proc(code: string, message: string, metadata: $T) -> Error {
	encoded, err := encode_value(metadata, context.temp_allocator)
	if err != nil {
		return Remote_Error{status = 400, group = "user", code = code, message = message}
	}
	return Remote_Error{status = 400, group = "user", code = code, message = message, metadata = encoded}
}

forbidden :: proc(message := "Forbidden") -> Error {
	return Remote_Error{status = 403, group = "auth", code = "forbidden", message = message}
}

internal_error :: proc() -> Error {
	return Remote_Error{status = 500, group = "core", code = "internal_error", message = INTERNAL_MESSAGE}
}

error_string :: proc(err: Error, allocator := context.temp_allocator) -> string {
	switch value in err {
	case Remote_Error:
		return fmt.aprintf("%s.%s: %s", value.group, value.code, value.message, allocator = allocator)
	case Transport_Error:
		return fmt.aprintf("transport: %v", value, allocator = allocator)
	case Codec_Error:
		return fmt.aprintf("codec: %v", value, allocator = allocator)
	}
	return ""
}

error_metadata :: proc(err: Error, value: ^$T, allocator := context.allocator) -> (found: bool) {
	remote, is_remote := err.(Remote_Error)
	if !is_remote || len(remote.metadata) == 0 {
		return false
	}
	return decode_value(remote.metadata, value, allocator) == nil
}

is_public_error :: proc(group, code: string) -> bool {
	switch group {
	case "user", "schedule", "kv":
		return true
	case "auth":
		return code == "forbidden"
	case "message":
		return code == "incoming_too_long" || code == "outgoing_too_long"
	case "actor":
		switch code {
		case "not_found", "action_not_found", "method_not_allowed", "action_timed_out", "aborted":
			return true
		}
	}
	return false
}

error_status :: proc(group, code: string) -> int {
	switch group {
	case "auth":
		if code == "forbidden" {
			return 403
		}
	case "actor":
		switch code {
		case "not_found", "action_not_found":
			return 404
		case "method_not_allowed":
			return 405
		case "action_timed_out":
			return 408
		case "aborted", "invalid_request":
			return 400
		}
	case "message":
		if strings.has_suffix(code, "_too_long") {
			return 400
		}
	case "schedule", "kv", "user":
		return 400
	}
	return 500
}

@(private)
as_remote :: proc(err: Error) -> Remote_Error {
	#partial switch value in err {
	case Remote_Error:
		return value
	}
	return internal_error().(Remote_Error)
}

@(private)
masked :: proc(err: Remote_Error) -> Remote_Error {
	result := err
	result.status = error_status(err.group, err.code)
	if !is_public_error(err.group, err.code) {
		result.message = INTERNAL_MESSAGE
		result.metadata = nil
	}
	return result
}
