package http

import "core:fmt"
import "core:net"
import "core:strings"

Request :: struct {
	method:  string,
	path:    string,
	query:   string,
	headers: map[string]string,
	body:    []byte,
}

Response :: struct {
	status:  int,
	headers: map[string]string,
	body:    [dynamic]byte,
	socket:  net.TCP_Socket,
	stream:  ^Stream,
}

Handler :: #type proc(request: ^Request, response: ^Response)

response_init :: proc(response: ^Response, allocator := context.allocator) {
	response.status = 200
	response.headers = make(map[string]string, allocator)
	response.body = make([dynamic]byte, allocator)
}

respond :: proc(response: ^Response, status: int, body: []byte, content_type: string) {
	response.status = status
	response.headers["content-type"] = content_type
	clear(&response.body)
	append(&response.body, ..body)
}

respond_text :: proc(response: ^Response, status: int, text: string) {
	respond(response, status, transmute([]byte)text, "text/plain; charset=utf-8")
}

respond_html :: proc(response: ^Response, html: string) {
	respond(response, 200, transmute([]byte)html, "text/html; charset=utf-8")
}

respond_json :: proc(response: ^Response, status: int, json: []byte) {
	respond(response, status, json, "application/json")
}

header :: proc(request: ^Request, name: string) -> (value: string, ok: bool) {
	return request.headers[strings.to_lower(name, context.temp_allocator)]
}

split_target :: proc(target: string) -> (path, query: string) {
	if index := strings.index_byte(target, '?'); index >= 0 {
		return target[:index], target[index + 1:]
	}
	return target, ""
}

query_value :: proc(query: string, name: string) -> (value: string, ok: bool) {
	rest := query
	for pair in strings.split_iterator(&rest, "&") {
		key, _, found_value := strings.partition(pair, "=")
		if key == name {
			return found_value, true
		}
	}
	return "", false
}

status_text :: proc(status: int) -> string {
	switch status {
	case 200: return "OK"
	case 201: return "Created"
	case 204: return "No Content"
	case 400: return "Bad Request"
	case 401: return "Unauthorized"
	case 403: return "Forbidden"
	case 404: return "Not Found"
	case 405: return "Method Not Allowed"
	case 408: return "Request Timeout"
	case 413: return "Content Too Large"
	case 431: return "Request Header Fields Too Large"
	case 500: return "Internal Server Error"
	case 501: return "Not Implemented"
	case 502: return "Bad Gateway"
	case 503: return "Service Unavailable"
	case 504: return "Gateway Timeout"
	}
	return "Unknown"
}

@(private)
write_head :: proc(builder: ^strings.Builder, response: ^Response, streaming := false) {
	fmt.sbprintf(builder, "HTTP/1.1 %d %s\r\n", response.status, status_text(response.status))
	for name, value in response.headers {
		fmt.sbprintf(builder, "%s: %s\r\n", name, value)
	}
	if !streaming {
		fmt.sbprintf(builder, "content-length: %d\r\n", len(response.body))
	}
	strings.write_string(builder, "connection: close\r\n\r\n")
}
