package main

import "actors:counter"
import "base:runtime"
import "core:encoding/json"
import "core:fmt"
import "core:log"
import "core:net"
import "core:os"
import "core:strconv"
import "core:strings"
import "libs:odinlibs/async"
import "libs:odinlibs/http"
import "libs:rivet"

client: rivet.Client

Count_Response :: struct {
	name:  string,
	count: i64,
}

Increment_Request :: struct {
	amount: i64,
}

main :: proc() {
	context.logger = log.create_console_logger(.Info, {.Level, .Time, .Terminal_Color})

	configured: bool
	client, configured = rivet.client_from_env()
	if !configured {
		log.fatal("RIVET_ENDPOINT is not set")
		os.exit(1)
	}
	port := 3000
	if text := os.get_env("PORT", context.temp_allocator); text != "" {
		port = strconv.parse_int(text) or_else port
	}
	if err := http.listen_and_serve(port, handle); err != nil {
		log.fatalf("listen failed: %v", err)
		os.exit(1)
	}
}

handle :: proc(request: ^http.Request, response: ^http.Response) {
	switch {
	case request.path == "/":
		page, _ := strings.replace(PAGE, "{{counter}}", counter_fragment("default"), 1)
		http.respond_html(response, page)
	case request.path == "/health":
		http.respond_text(response, 200, "ok")
	case request.path == "/counter":
		name, _ := http.query_value(request.query, "name")
		name, _ = net.percent_decode(name)
		if !valid_name(name) {
			respond_error(response, 400, "counter names are 1-64 letters, digits, dashes or underscores")
			return
		}
		http.respond_html(response, counter_fragment(name))
	case strings.has_prefix(request.path, "/api/counters/") && strings.has_suffix(request.path, "/events"):
		name, decoded := net.percent_decode(request.path[len("/api/counters/"):len(request.path) - len("/events")])
		if !decoded || !valid_name(name) {
			respond_error(response, 400, "counter names are 1-64 letters, digits, dashes or underscores")
			return
		}
		stream_counter(name, response)
	case strings.has_prefix(request.path, "/api/counters/"):
		handle_counter(request, response)
	case:
		http.respond_text(response, 404, "not found")
	}
}

handle_counter :: proc(request: ^http.Request, response: ^http.Response) {
	name, decoded := net.percent_decode(request.path[len("/api/counters/"):])
	if !decoded || !valid_name(name) {
		respond_error(response, 400, "counter names are 1-64 letters, digits, dashes or underscores")
		return
	}
	handle := rivet.get_or_create(client, counter.actor, name)

	count: i64
	err: rivet.Error
	switch request.method {
	case "GET":
		count, err = rivet.call(handle, counter.get_count, {})
	case "POST":
		body := Increment_Request{amount = 1}
		if len(request.body) > 0 && json.unmarshal(request.body, &body) != nil {
			respond_error(response, 400, "expected {\"amount\": number}")
			return
		}
		count, err = rivet.call(handle, counter.increment, {amount = body.amount})
	case "DELETE":
		count, err = rivet.call(handle, counter.reset, {})
	case:
		respond_error(response, 405, "use GET, POST or DELETE")
		return
	}
	if err != nil {
		log.errorf("counter %s: %s", name, rivet.error_string(err))
		respond_error(response, 502, rivet.error_string(err))
		return
	}
	encoded, _ := json.marshal(Count_Response{name = name, count = count})
	http.respond_json(response, 200, encoded)
}

counter_fragment :: proc(name: string) -> string {
	fragment, _ := strings.replace_all(COUNTER, "{{name}}", name)
	return fragment
}

Relay :: struct {
	stream: ^http.Stream,
	mutex:  async.Mutex, // held across a send, which may suspend: the task's lock, not the thread's
	events: int,
}

stream_counter :: proc(name: string, response: ^http.Response) {
	stream, opened := http.respond_events(response)
	if !opened {
		return
	}
	relay := Relay{stream = stream}
	handle := rivet.get_or_create(client, counter.actor, name)
	conn, err := rivet.connect(handle, {on_status = close_on_disconnect, data = &relay}, runtime.heap_allocator())
	if err != nil {
		log.errorf("counter %s: connect failed: %s", name, rivet.error_string(err))
		return
	}
	defer rivet.dispose(conn)
	rivet.on(conn, counter.count_changed, relay_count, &relay)

	async.mutex_lock(&relay.mutex)
	seen := relay.events
	async.mutex_unlock(&relay.mutex)
	count, call_err := rivet.conn_call(conn, counter.get_count, {})
	if call_err != nil {
		log.errorf("counter %s: %s", name, rivet.error_string(call_err))
		return
	}
	async.mutex_lock(&relay.mutex)
	if relay.events == seen {
		http.send_event(stream, "count", fmt.tprint(count))
	}
	async.mutex_unlock(&relay.mutex)

	http.stream_until_closed(stream)
}

relay_count :: proc(payload: counter.Count_Changed, relay: ^Relay) {
	async.mutex_lock(&relay.mutex)
	defer async.mutex_unlock(&relay.mutex)
	relay.events += 1
	http.send_event(relay.stream, "count", fmt.tprint(payload.count))
}

close_on_disconnect :: proc(status: rivet.Conn_Status, data: rawptr) {
	if status == .Disconnected || status == .Idle {
		http.stream_close((^Relay)(data).stream)
	}
}

respond_error :: proc(response: ^http.Response, status: int, message: string) {
	encoded, _ := json.marshal(struct {
		error: string,
	}{error = message})
	http.respond_json(response, status, encoded)
}

valid_name :: proc(name: string) -> bool {
	if len(name) == 0 || len(name) > 64 {
		return false
	}
	for character in name {
		switch character {
		case 'a' ..= 'z', 'A' ..= 'Z', '0' ..= '9', '-', '_':
		case:
			return false
		}
	}
	return true
}

PAGE :: #load("index.html", string)
COUNTER :: #load("counter.html", string)
