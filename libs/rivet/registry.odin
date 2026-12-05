package rivet

import "base:runtime"
import "core:mem"
import "libs:http"

Options :: struct {
	display_name:              string,
	icon:                      string,
	sleep_timeout_ms:          int,
	sleep_grace_period_ms:     int,
	action_timeout_ms:         int,
	create_vars_timeout_ms:    int,
	on_migrate_timeout_ms:     int,
	on_before_connect_timeout_ms: int,
	on_connect_timeout_ms:     int,
	max_schedules:             int,
	max_incoming_message_size: int,
	max_outgoing_message_size: int,
}

DEFAULT_OPTIONS :: Options {
	sleep_timeout_ms             = 30_000,
	sleep_grace_period_ms        = 15_000,
	action_timeout_ms            = 60_000,
	create_vars_timeout_ms       = 5_000,
	on_migrate_timeout_ms        = 30_000,
	on_before_connect_timeout_ms = 5_000,
	on_connect_timeout_ms        = 5_000,
	max_schedules                = 1_000,
	max_incoming_message_size    = 65_536,
	max_outgoing_message_size    = 1_048_576,
}

CREATE_TIMEOUT_MS :: 5_000
WAKE_TIMEOUT_MS :: 30_000

Hooks :: struct($Vars: typeid, $Input: typeid, $Params: typeid) {
	on_migrate:                proc(ctx: ^Context, is_new: bool) -> Error,
	on_create:                 proc(ctx: ^Context, input: Input) -> Error,
	create_vars:               proc(ctx: ^Context, vars: ^Vars) -> Error,
	on_fork:                   proc(ctx: ^Context, vars: ^Vars, fork: Fork) -> Error,
	on_wake:                   proc(ctx: ^Context, vars: ^Vars) -> Error,
	run:                       proc(task: ^Task),
	on_sleep:                  proc(ctx: ^Context, vars: ^Vars),
	on_destroy:                proc(ctx: ^Context, vars: ^Vars),
	on_before_connect:         proc(ctx: ^Context, vars: ^Vars, params: Params) -> Error,
	on_connect:                proc(ctx: ^Context, vars: ^Vars, conn: ^Conn) -> Error,
	on_disconnect:             proc(ctx: ^Context, vars: ^Vars, conn: ^Conn),
	on_before_action_response: proc(ctx: ^Context, vars: ^Vars, action: string, output: []byte) -> ([]byte, Error),
	on_request:                proc(ctx: ^Context, vars: ^Vars, request: ^http.Request, response: ^http.Response),
	on_websocket:              proc(ctx: ^Context, vars: ^Vars, conn: ^Conn) -> Error,
	on_socket_message:         proc(ctx: ^Context, vars: ^Vars, conn: ^Conn, data: []byte, binary: bool),
	on_socket_close:           proc(ctx: ^Context, vars: ^Vars, conn: ^Conn, code: u16, reason: string),
}

Fork :: struct {
	actor_id:  string,
	key:       []string,
	forked_at: i64,
	input:     []byte,
}

Fork_Link :: struct {
	actor_id:  string,
	key:       []string,
	forked_at: i64,
}

Registry :: struct {
	definitions: map[string]^Actor_Definition,
}

Definition :: struct($Tag: typeid, $Vars: typeid) {
	actor: ^Actor_Definition,
}

@(private)
Erased_Hooks :: struct {
	data:                      rawptr,
	on_migrate:                proc(ctx: ^Context, is_new: bool) -> Error,
	on_create:                 proc(data: rawptr, ctx: ^Context, input: []byte) -> Error,
	create_vars:               proc(ctx: ^Context, vars: rawptr) -> Error,
	on_fork:                   proc(ctx: ^Context, vars: rawptr, fork: Fork) -> Error,
	on_wake:                   proc(ctx: ^Context, vars: rawptr) -> Error,
	run:                       proc(task: ^Task),
	on_sleep:                  proc(ctx: ^Context, vars: rawptr),
	on_destroy:                proc(ctx: ^Context, vars: rawptr),
	on_before_connect:         proc(data: rawptr, ctx: ^Context, vars: rawptr, params: []byte) -> Error,
	has_before_connect:        bool,
	on_connect:                proc(ctx: ^Context, vars: rawptr, conn: ^Conn) -> Error,
	on_disconnect:             proc(ctx: ^Context, vars: rawptr, conn: ^Conn),
	on_before_action_response: proc(ctx: ^Context, vars: rawptr, action: string, output: []byte) -> ([]byte, Error),
	on_request:                proc(ctx: ^Context, vars: rawptr, request: ^http.Request, response: ^http.Response),
	on_websocket:              proc(ctx: ^Context, vars: rawptr, conn: ^Conn) -> Error,
	on_socket_message:         proc(ctx: ^Context, vars: rawptr, conn: ^Conn, data: []byte, binary: bool),
	on_socket_close:           proc(ctx: ^Context, vars: rawptr, conn: ^Conn, code: u16, reason: string),
}

@(private)
Action_Entry :: struct {
	handler: rawptr,
	invoke:  proc(handler: rawptr, ctx: ^Context, vars: rawptr, args: []byte, allocator: runtime.Allocator) -> ([]byte, Error),
}

@(private)
Guard_Entry :: struct {
	handler: rawptr,
	invoke:  proc(handler: rawptr, ctx: ^Context, vars: rawptr, conn: ^Conn) -> bool,
}

@(private)
Actor_Definition :: struct {
	name:        string,
	vars_type:   typeid,
	vars_size:   int,
	vars_align:  int,
	hooks:       Erased_Hooks,
	options:     Options,
	actions:     map[string]Action_Entry,
	guards:      map[string]Guard_Entry,
	action_list: [dynamic]string,
}

register :: proc(registry: ^Registry, actor: Actor($Tag, $Input, $Params), $Vars: typeid, hooks: Hooks(Vars, Input, Params), options := Options{}) -> Definition(Tag, Vars) {
	Typed :: Hooks(Vars, Input, Params)
	call_create :: proc(data: rawptr, ctx: ^Context, input: []byte) -> Error {
		typed := (^Typed)(data)
		decoded: Input
		decode_value(input, &decoded) or_return
		return typed.on_create(ctx, decoded)
	}
	call_before_connect :: proc(data: rawptr, ctx: ^Context, vars: rawptr, params: []byte) -> Error {
		typed := (^Typed)(data)
		decoded: Params
		if decode_value(params, &decoded) != nil {
			return Remote_Error{status = 400, group = "actor", code = "invalid_request", message = "connection params could not be decoded"}
		}
		return typed.on_before_connect(ctx, (^Vars)(vars), decoded)
	}

	stored := new_clone(hooks, runtime.heap_allocator())
	erased := Erased_Hooks {
		data                      = stored,
		on_migrate                = hooks.on_migrate,
		create_vars               = auto_cast hooks.create_vars,
		on_fork                   = auto_cast hooks.on_fork,
		on_wake                   = auto_cast hooks.on_wake,
		run                       = hooks.run,
		on_sleep                  = auto_cast hooks.on_sleep,
		on_destroy                = auto_cast hooks.on_destroy,
		has_before_connect        = hooks.on_before_connect != nil,
		on_connect                = auto_cast hooks.on_connect,
		on_disconnect             = auto_cast hooks.on_disconnect,
		on_before_action_response = auto_cast hooks.on_before_action_response,
		on_request                = auto_cast hooks.on_request,
		on_websocket              = auto_cast hooks.on_websocket,
		on_socket_message         = auto_cast hooks.on_socket_message,
		on_socket_close           = auto_cast hooks.on_socket_close,
	}
	if hooks.on_create != nil {
		erased.on_create = call_create
	}
	if hooks.on_before_connect != nil {
		erased.on_before_connect = call_before_connect
	}

	definition := new(Actor_Definition, runtime.heap_allocator())
	definition^ = {
		name        = actor.name,
		vars_type   = typeid_of(Vars),
		vars_size   = max(size_of(Vars), 1),
		vars_align  = align_of(Vars),
		hooks       = erased,
		options     = with_defaults(options),
		actions     = make(map[string]Action_Entry, runtime.heap_allocator()),
		guards      = make(map[string]Guard_Entry, runtime.heap_allocator()),
		action_list = make([dynamic]string, runtime.heap_allocator()),
	}
	if registry.definitions == nil {
		registry.definitions = make(map[string]^Actor_Definition, runtime.heap_allocator())
	}
	registry.definitions[actor.name] = definition
	return {actor = definition}
}

implement :: proc(definition: Definition($Tag, $Vars), action: Action(Tag, $Args, $Result), handler: proc(ctx: ^Context, vars: ^Vars, args: Args) -> (Result, Error)) {
	invoke :: proc(handler: rawptr, ctx: ^Context, vars: rawptr, args: []byte, allocator: runtime.Allocator) -> (output: []byte, err: Error) {
		typed_handler := (proc(ctx: ^Context, vars: ^Vars, args: Args) -> (Result, Error))(handler)
		decoded: Args
		if decode_args(args, &decoded, allocator) != nil {
			return nil, Remote_Error{status = 400, group = "actor", code = "invalid_request", message = "the action arguments could not be decoded"}
		}
		result := typed_handler(ctx, (^Vars)(vars), decoded) or_return
		return encode_value(result, allocator)
	}
	assert(action.name not_in definition.actor.actions, "rivet: an action with this name is already implemented")
	definition.actor.actions[action.name] = {handler = rawptr(handler), invoke = invoke}
	append(&definition.actor.action_list, action.name)
}

guard :: proc(definition: Definition($Tag, $Vars), event: Event(Tag, $Payload), check: proc(ctx: ^Context, vars: ^Vars, conn: ^Conn) -> bool) {
	invoke :: proc(handler: rawptr, ctx: ^Context, vars: rawptr, conn: ^Conn) -> bool {
		typed := (proc(ctx: ^Context, vars: ^Vars, conn: ^Conn) -> bool)(handler)
		return typed(ctx, (^Vars)(vars), conn)
	}
	definition.actor.guards[event.name] = {handler = rawptr(check), invoke = invoke}
}

@(private)
with_defaults :: proc(options: Options) -> Options {
	result := options
	defaults := DEFAULT_OPTIONS
	if result.sleep_timeout_ms <= 0 {
		result.sleep_timeout_ms = defaults.sleep_timeout_ms
	}
	if result.sleep_grace_period_ms <= 0 {
		result.sleep_grace_period_ms = defaults.sleep_grace_period_ms
	}
	if result.action_timeout_ms <= 0 {
		result.action_timeout_ms = defaults.action_timeout_ms
	}
	if result.create_vars_timeout_ms <= 0 {
		result.create_vars_timeout_ms = defaults.create_vars_timeout_ms
	}
	if result.on_migrate_timeout_ms <= 0 {
		result.on_migrate_timeout_ms = defaults.on_migrate_timeout_ms
	}
	if result.on_before_connect_timeout_ms <= 0 {
		result.on_before_connect_timeout_ms = defaults.on_before_connect_timeout_ms
	}
	if result.on_connect_timeout_ms <= 0 {
		result.on_connect_timeout_ms = defaults.on_connect_timeout_ms
	}
	if result.max_schedules <= 0 {
		result.max_schedules = defaults.max_schedules
	}
	if result.max_incoming_message_size <= 0 {
		result.max_incoming_message_size = defaults.max_incoming_message_size
	}
	if result.max_outgoing_message_size <= 0 {
		result.max_outgoing_message_size = defaults.max_outgoing_message_size
	}
	return result
}

@(private)
alloc_vars :: proc(definition: ^Actor_Definition, allocator: runtime.Allocator) -> rawptr {
	vars, _ := mem.alloc(definition.vars_size, definition.vars_align, allocator)
	return vars
}
