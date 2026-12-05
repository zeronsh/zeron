package rivet

import "core:encoding/base64"
import "core:encoding/json"
import "core:fmt"
import "core:net"
import "core:os"
import "core:strings"
import "libs:http"
import "libs:websocket"

Client :: struct {
	endpoint:   string,
	token:      string,
	namespace:  string,
	pool:       string,
	encoding:   Encoding,
	timeout_ms: int,
}

Lookup :: enum {
	Get,
	Get_Or_Create,
	Id,
}

DEFAULT_CLIENT_TIMEOUT_MS :: 60_000

Handle :: struct($Tag: typeid, $Input: typeid, $Params: typeid) {
	client: Client,
	name:   string,
	key:    []string,
	id:     string,
	lookup: Lookup,
	input:  []byte,
	params: string,
}

Actor_Info :: struct {
	actor_id:  string,
	name:      string,
	key:       string,
	namespace: string,
	pool:      string,
}

client_from_env :: proc(allocator := context.allocator) -> (client: Client, ok: bool) {
	client.endpoint = strings.trim_right(os.get_env("RIVET_ENDPOINT", allocator), "/")
	client.token = os.get_env("RIVET_TOKEN", allocator)
	client.namespace = os.get_env("RIVET_NAMESPACE", allocator)
	client.pool = os.get_env("RIVET_POOL", allocator)
	if client.namespace == "" {
		client.namespace = "default"
	}
	if client.pool == "" {
		client.pool = "default"
	}
	client.encoding = .Bare
	client.timeout_ms = DEFAULT_CLIENT_TIMEOUT_MS
	return client, client.endpoint != ""
}

get :: proc(client: Client, actor: Actor($Tag, $Input, $Params), key: ..string, allocator := context.allocator) -> Handle(Tag, Input, Params) {
	return {client = client, name = actor.name, key = clone_key(key, allocator), lookup = .Get}
}

get_or_create :: proc(client: Client, actor: Actor($Tag, $Input, $Params), key: ..string, allocator := context.allocator) -> Handle(Tag, Input, Params) {
	return {client = client, name = actor.name, key = clone_key(key, allocator), lookup = .Get_Or_Create}
}

get_for_id :: proc(client: Client, actor: Actor($Tag, $Input, $Params), id: string) -> Handle(Tag, Input, Params) {
	return {client = client, name = actor.name, id = id, lookup = .Id}
}

with_input :: proc(handle: Handle($Tag, $Input, $Params), input: Input, allocator := context.allocator) -> (result: Handle(Tag, Input, Params), err: Error) {
	result = handle
	result.input = encode_value(input, allocator) or_return
	return result, nil
}

with_params :: proc(handle: Handle($Tag, $Input, $Params), params: Params, allocator := context.allocator) -> (result: Handle(Tag, Input, Params), err: Error) {
	encoded, marshal_err := json.marshal(params, allocator = allocator)
	if marshal_err != nil {
		return handle, .Encode_Failed
	}
	result = handle
	result.params = string(encoded)
	return result, nil
}

create :: proc(client: Client, actor: Actor($Tag, $Input, $Params), key: []string, input: Input, allocator := context.allocator) -> (handle: Handle(Tag, Input, Params), err: Error) {
	encoded := encode_value(input, context.temp_allocator) or_return
	info := put_actor(client, "POST", actor.name, key, encoded, allocator) or_return
	return get_for_id(client, actor, info.actor_id), nil
}

resolve :: proc(handle: Handle($Tag, $Input, $Params), allocator := context.allocator) -> (info: Actor_Info, err: Error) {
	switch handle.lookup {
	case .Get_Or_Create:
		return put_actor(handle.client, "PUT", handle.name, handle.key, handle.input, allocator)
	case .Get:
		return find_actor(handle.client, handle.name, handle.key, allocator)
	case .Id:
		return Actor_Info{actor_id = handle.id, name = handle.name}, nil
	}
	return {}, .Failed
}

call :: proc(handle: Handle($Tag, $Input, $Params), action: Action(Tag, $Args, $Result), args: Args, allocator := context.allocator) -> (result: Result, err: Error) {
	encoded := encode_args(args, context.temp_allocator) or_return
	encoding := handle.client.encoding
	body := action_body_from_args(encoding, encoded, context.temp_allocator) or_return
	path := fmt.tprintf("/action/%s", net.percent_encode(action.name, context.temp_allocator))
	headers := make([dynamic]string, 0, 3, context.temp_allocator)
	append(&headers, fmt.tprintf("x-rivet-encoding: %s", encoding_name(encoding)), fmt.tprintf("content-type: %s", content_type(encoding)))
	if handle.params != "" {
		append(&headers, fmt.tprintf("x-rivet-conn-params: %s", handle.params))
	}
	response := gateway_fetch(handle, "POST", path, headers[:], body, context.temp_allocator) or_return
	if response.status != 200 {
		return {}, parse_error_body(response.status, response.headers["content-type"], encoding, response.body, allocator)
	}
	output := action_output_from_body(encoding, response.body, context.temp_allocator) or_return
	decode_value(output, &result, allocator) or_return
	return result, nil
}

fetch :: proc(handle: Handle($Tag, $Input, $Params), method: string, path: string, headers: []string = nil, body: []byte = nil, allocator := context.allocator) -> (response: http.Fetch_Response, err: Error) {
	request_path := strings.concatenate({"/request", path if strings.has_prefix(path, "/") else strings.concatenate({"/", path}, context.temp_allocator)}, context.temp_allocator)
	return gateway_fetch(handle, method, request_path, headers, body, allocator)
}

connect_websocket :: proc(handle: Handle($Tag, $Input, $Params), path: string = "/", allocator := context.allocator) -> (socket: ^websocket.Conn, err: Error) {
	request_path := strings.concatenate({"/websocket", path if strings.has_prefix(path, "/") else strings.concatenate({"/", path}, context.temp_allocator)}, context.temp_allocator)
	url := gateway_url(handle, request_path, context.temp_allocator)
	protocols := make([dynamic]string, 0, 3, context.temp_allocator)
	append(&protocols, "rivet")
	if handle.client.token != "" {
		append(&protocols, fmt.tprintf("rivet_token.%s", handle.client.token))
	}
	if handle.params != "" {
		append(&protocols, fmt.tprintf("rivet_conn_params.%s", net.percent_encode(handle.params, context.temp_allocator)))
	}
	conn, dial_err := websocket.dial(url, {protocols = protocols[:]}, allocator)
	if dial_err != nil {
		return nil, .Connect_Failed
	}
	return conn, nil
}

destroy :: proc {
	destroy_handle,
	destroy_actor,
}

destroy_handle :: proc(handle: Handle($Tag, $Input, $Params)) -> Error {
	info := resolve(handle, context.temp_allocator) or_return
	url := fmt.tprintf("%s/actors/%s?namespace=%s", handle.client.endpoint, net.percent_encode(info.actor_id, context.temp_allocator), net.percent_encode(handle.client.namespace, context.temp_allocator))
	response := request_json(handle.client, "DELETE", url, nil, context.temp_allocator) or_return
	if response.status != 200 {
		return parse_error_body(response.status, response.headers["content-type"], .Json, response.body)
	}
	return nil
}

slash_key :: proc(key: []string, allocator := context.allocator) -> string {
	if len(key) == 0 {
		return strings.clone("/", allocator)
	}
	builder := strings.builder_make(allocator)
	for part, index in key {
		if index > 0 {
			strings.write_byte(&builder, '/')
		}
		if part == "" {
			strings.write_string(&builder, `\0`)
			continue
		}
		for character in transmute([]byte)part {
			if character == '\\' || character == '/' {
				strings.write_byte(&builder, '\\')
			}
			strings.write_byte(&builder, character)
		}
	}
	return strings.to_string(builder)
}

parse_slash_key :: proc(text: string, allocator := context.allocator) -> []string {
	if text == "/" || text == "" {
		return nil
	}
	parts := make([dynamic]string, allocator)
	part := strings.builder_make(allocator)
	escaped := false
	for index := 0; index < len(text); index += 1 {
		character := text[index]
		switch {
		case escaped:
			if character != '0' {
				strings.write_byte(&part, character)
			}
			escaped = false
		case character == '\\':
			escaped = true
		case character == '/':
			append(&parts, strings.clone(strings.to_string(part), allocator))
			strings.builder_reset(&part)
		case:
			strings.write_byte(&part, character)
		}
	}
	append(&parts, strings.clone(strings.to_string(part), allocator))
	return parts[:]
}

canonical_key :: proc(key: []string, allocator := context.allocator) -> string {
	builder := strings.builder_make(allocator)
	for part, index in key {
		if index > 0 {
			strings.write_byte(&builder, ',')
		}
		if part == "" {
			strings.write_string(&builder, `\0`)
			continue
		}
		for character in transmute([]byte)part {
			if character == '\\' || character == ',' {
				strings.write_byte(&builder, '\\')
			}
			strings.write_byte(&builder, character)
		}
	}
	return strings.to_string(builder)
}

@(private)
clone_key :: proc(key: []string, allocator := context.allocator) -> []string {
	cloned := make([]string, len(key), allocator)
	for part, index in key {
		cloned[index] = strings.clone(part, allocator)
	}
	return cloned
}

@(private)
gateway_url :: proc(handle: Handle($Tag, $Input, $Params), path: string, allocator := context.allocator) -> string {
	client := handle.client
	request_path, _, query := strings.partition(path, "?")
	builder := strings.builder_make(allocator)
	strings.write_string(&builder, client.endpoint)
	strings.write_string(&builder, "/gateway/")
	if handle.lookup == .Id {
		strings.write_string(&builder, net.percent_encode(handle.id, context.temp_allocator))
	} else {
		strings.write_string(&builder, net.percent_encode(handle.name, context.temp_allocator))
	}
	strings.write_string(&builder, request_path)
	strings.write_byte(&builder, '?')
	if query != "" {
		strings.write_string(&builder, query)
		strings.write_byte(&builder, '&')
	}
	strings.write_string(&builder, "rvt-namespace=")
	strings.write_string(&builder, net.percent_encode(client.namespace, context.temp_allocator))
	if handle.lookup != .Id {
		strings.write_string(&builder, "&rvt-method=")
		strings.write_string(&builder, "getOrCreate" if handle.lookup == .Get_Or_Create else "get")
		if len(handle.key) > 0 {
			strings.write_string(&builder, "&rvt-key=")
			strings.write_string(&builder, net.percent_encode(canonical_key(handle.key, context.temp_allocator), context.temp_allocator))
		}
		strings.write_string(&builder, "&rvt-runner=")
		strings.write_string(&builder, net.percent_encode(client.pool, context.temp_allocator))
		strings.write_string(&builder, "&rvt-crash-policy=sleep")
		if handle.input != nil && handle.lookup == .Get_Or_Create {
			strings.write_string(&builder, "&rvt-input=")
			strings.write_string(&builder, base64.encode(handle.input, base64.ENC_URL_TABLE, context.temp_allocator, {.No_Padding}))
		}
	}
	return strings.to_string(builder)
}

@(private)
gateway_fetch :: proc(handle: Handle($Tag, $Input, $Params), method: string, path: string, headers: []string, body: []byte, allocator := context.allocator) -> (response: http.Fetch_Response, err: Error) {
	all_headers := make([dynamic]string, 0, len(headers) + 1, context.temp_allocator)
	append(&all_headers, ..headers)
	if handle.client.token != "" {
		append(&all_headers, fmt.tprintf("x-rivet-token: %s", handle.client.token))
	}
	request := http.Fetch_Request {
		method     = method,
		url        = gateway_url(handle, path, context.temp_allocator),
		headers    = all_headers[:],
		body       = body,
		timeout_ms = handle.client.timeout_ms,
	}
	return fetch_error(http.fetch(request, allocator))
}

@(private)
fetch_error :: proc(response: http.Fetch_Response, err: http.Fetch_Error) -> (http.Fetch_Response, Error) {
	switch err {
	case .None:
		return response, nil
	case .Connect_Failed:
		return response, .Connect_Failed
	case .Timed_Out:
		return response, .Timed_Out
	case .Init_Failed, .Failed:
		return response, .Failed
	}
	return response, .Failed
}

@(private)
request_json :: proc(client: Client, method: string, url: string, body: []byte, allocator := context.allocator) -> (response: http.Fetch_Response, err: Error) {
	headers := make([dynamic]string, 0, 3, context.temp_allocator)
	append(&headers, "accept: application/json")
	if body != nil {
		append(&headers, "content-type: application/json")
	}
	if client.token != "" {
		append(&headers, fmt.tprintf("authorization: Bearer %s", client.token))
	}
	return fetch_error(http.fetch({method = method, url = url, headers = headers[:], body = body, timeout_ms = client.timeout_ms}, allocator))
}

@(private)
Actor_Envelope :: struct {
	actor: Actor_Info,
}

@(private)
Actor_List :: struct {
	actors: []Actor_Info,
}

@(private)
Create_Body :: struct {
	name:         string,
	key:          string,
	input:        string `json:",omitempty"`,
	pool:         string,
	crash_policy: string,
}

@(private)
put_actor :: proc(client: Client, method: string, name: string, key: []string, input: []byte, allocator := context.allocator) -> (info: Actor_Info, err: Error) {
	body := Create_Body {
		name         = name,
		key          = slash_key(key, context.temp_allocator),
		pool         = client.pool,
		crash_policy = "sleep",
	}
	if input != nil {
		body.input = base64.encode(input, allocator = context.temp_allocator)
	}
	encoded, marshal_err := json.marshal(body, allocator = context.temp_allocator)
	if marshal_err != nil {
		return {}, .Encode_Failed
	}
	url := fmt.tprintf("%s/actors?namespace=%s", client.endpoint, net.percent_encode(client.namespace, context.temp_allocator))
	response := request_json(client, method, url, encoded, context.temp_allocator) or_return
	if response.status != 200 {
		return {}, parse_error_body(response.status, response.headers["content-type"], .Json, response.body, allocator)
	}
	envelope: Actor_Envelope
	if json.unmarshal(response.body, &envelope, allocator = allocator) != nil {
		return {}, .Decode_Failed
	}
	return envelope.actor, nil
}

@(private)
find_actor :: proc(client: Client, name: string, key: []string, allocator := context.allocator) -> (info: Actor_Info, err: Error) {
	url := fmt.tprintf(
		"%s/actors?namespace=%s&name=%s&key=%s",
		client.endpoint,
		net.percent_encode(client.namespace, context.temp_allocator),
		net.percent_encode(name, context.temp_allocator),
		net.percent_encode(slash_key(key, context.temp_allocator), context.temp_allocator),
	)
	response := request_json(client, "GET", url, nil, context.temp_allocator) or_return
	if response.status != 200 {
		return {}, parse_error_body(response.status, response.headers["content-type"], .Json, response.body, allocator)
	}
	list: Actor_List
	if json.unmarshal(response.body, &list, allocator = allocator) != nil {
		return {}, .Decode_Failed
	}
	if len(list.actors) == 0 {
		return {}, Remote_Error{status = 404, group = "actor", code = "not_found", message = fmt.aprintf("actor %s was not found", name, allocator = allocator)}
	}
	return list.actors[0], nil
}
