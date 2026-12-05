package http

import "base:runtime"
import "core:c"
import "core:strings"
import curl "vendor:curl"

Fetch_Request :: struct {
	method:     string,
	url:        string,
	headers:    []string,
	body:       []byte,
	timeout_ms: int,
}

Fetch_Response :: struct {
	status:  int,
	headers: map[string]string,
	body:    []byte,
}

Fetch_Error :: enum {
	None,
	Init_Failed,
	Connect_Failed,
	Timed_Out,
	Failed,
}

@(init, private)
global_init :: proc "contextless" () {
	curl.global_init(curl.GLOBAL_DEFAULT)
}

fetch :: proc(request: Fetch_Request, allocator := context.allocator) -> (response: Fetch_Response, err: Fetch_Error) {
	context.allocator = allocator
	handle := curl.easy_init()
	if handle == nil {
		return {}, .Init_Failed
	}
	defer curl.easy_cleanup(handle)

	collector := Collector {
		body    = make([dynamic]byte),
		headers = make(map[string]string),
		caller  = context,
	}
	header_list: ^curl.slist
	defer curl.slist_free_all(header_list)
	for header in request.headers {
		header_list = curl.slist_append(header_list, strings.clone_to_cstring(header, context.temp_allocator))
	}
	header_list = curl.slist_append(header_list, "Expect:")

	curl.easy_setopt(handle, .URL, strings.clone_to_cstring(request.url, context.temp_allocator))
	curl.easy_setopt(handle, .CUSTOMREQUEST, strings.clone_to_cstring(request.method if request.method != "" else "GET", context.temp_allocator))
	curl.easy_setopt(handle, .HTTPHEADER, header_list)
	curl.easy_setopt(handle, .NOSIGNAL, c.long(1))
	curl.easy_setopt(handle, .TIMEOUT_MS, c.long(request.timeout_ms if request.timeout_ms > 0 else 60_000))
	curl.easy_setopt(handle, .WRITEFUNCTION, collect_body)
	curl.easy_setopt(handle, .WRITEDATA, &collector)
	curl.easy_setopt(handle, .HEADERFUNCTION, collect_header)
	curl.easy_setopt(handle, .HEADERDATA, &collector)
	if request.body != nil {
		curl.easy_setopt(handle, .POSTFIELDSIZE_LARGE, curl.off_t(len(request.body)))
		curl.easy_setopt(handle, .POSTFIELDS, raw_data(request.body))
	}

	#partial switch curl.easy_perform(handle) {
	case .E_OK:
	case .E_COULDNT_CONNECT, .E_COULDNT_RESOLVE_HOST:
		return {}, .Connect_Failed
	case .E_OPERATION_TIMEDOUT:
		return {}, .Timed_Out
	case:
		return {}, .Failed
	}
	status: c.long
	curl.easy_getinfo(handle, .RESPONSE_CODE, &status)
	return {status = int(status), headers = collector.headers, body = collector.body[:]}, nil
}

@(private)
Collector :: struct {
	body:    [dynamic]byte,
	headers: map[string]string,
	caller:  runtime.Context,
}

@(private)
collect_body :: proc "c" (buffer: [^]byte, size: c.size_t, count: c.size_t, user: rawptr) -> c.size_t {
	collector := (^Collector)(user)
	context = collector.caller
	append(&collector.body, ..buffer[:size * count])
	return size * count
}

@(private)
collect_header :: proc "c" (buffer: [^]byte, size: c.size_t, count: c.size_t, user: rawptr) -> c.size_t {
	collector := (^Collector)(user)
	context = collector.caller
	line := strings.trim_space(string(buffer[:size * count]))
	if strings.has_prefix(line, "HTTP/") {
		clear(&collector.headers)
	} else if name, separator, value := strings.partition(line, ":"); separator != "" {
		collector.headers[strings.to_lower(strings.trim_space(name))] = strings.clone(strings.trim_space(value))
	}
	return size * count
}
