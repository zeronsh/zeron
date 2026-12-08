package main

import "core:encoding/hex"
import "core:encoding/json"
import "core:fmt"
import "core:log"
import "core:net"
import "core:os"
import "core:path/filepath"
import "core:strconv"
import "core:strings"
import "core:sync"
import "core:thread"
import "libs:odinlibs/async"
import "libs:odinlibs/http"
import "libs:zsp/host"
import "libs:zsp/zsp"
import "libs:odinlibs/nbio"

SPACE_SCOPE :: 1

Admission :: struct {
	key:  host.Device_Key,
	err:  host.Govern_Error,
	done: async.Sema,
}

served: struct {
	space_hex:        string,
	relay_key_hex:    string,
	relay_endpoint:   net.Endpoint,
	page_port:        int,
	relay_proxy_port: int,
	bundle_dir:       string,
	node_loop:        ^nbio.Event_Loop,
	mutex:            sync.Mutex,
	waiting:          [dynamic]^Admission,
}

main :: proc() {
	context.logger = log.create_console_logger(.Warning if os.get_env("LOG", context.temp_allocator) == "" else .Debug, {.Level, .Time})
	if len(os.args) != 3 {
		fail("usage: board <dir> <relay url>, as the actor node says it: ws://<host:port>\n")
	}
	dir, url := os.args[1], strings.trim_suffix(os.args[2], "/")
	served.page_port = 3001
	if text := os.get_env("PORT", context.temp_allocator); text != "" {
		port, ok := strconv.parse_int(text)
		if !ok || port <= 0 || port >= 65535 {
			fail("PORT is a port's number\n")
		}
		served.page_port = port
	}
	served.relay_proxy_port = served.page_port + 1
	served.bundle_dir = os.lookup_env("BOARD_WEB", context.allocator) or_else join(filepath.dir(#file), "web/dist", context.allocator)
	if !os.exists(join(served.bundle_dir, "index.html")) || !os.exists(join(served.bundle_dir, "zsp/node.wasm")) {
		fail("no page built in ", served.bundle_dir, ": cd apps/board/web && bun run zsp && bun run build, or say where it is in BOARD_WEB\n")
	}

	at := strings.trim_prefix(url, "ws://")
	if !strings.has_prefix(url, "ws://") || strings.contains_rune(at, '/') {
		fail("the relay's url is ws://<host:port>\n")
	}
	target, err := net.resolve_ip4(at)
	if err != nil {
		fail("cannot find the relay at ", at, ": ", err, "\n")
	}
	served.relay_endpoint = target

	space, _, none := host.dir_space(dir)
	if none != .None {
		made, made_err := host.dir_create(dir)
		check(made_err, "make a space")
		space = made
	}
	served.space_hex = hex_of(space[:], context.allocator)
	key := relay_key(at)
	served.relay_key_hex = hex_of(key[:], context.allocator)

	h: host.Host
	if !host.host_init(&h, {dir = dir, authenticate = authenticate}) {
		fail("cannot start the node in ", dir, "\n")
	}
	defer host.host_destroy(&h)
	opened := host.space_open(&h, space)
	if opened == nil {
		fail("cannot open the space in ", dir, "\n")
	}
	host.dial(&h, opened, key, host.space_url(url, served.space_hex))
	served.node_loop = h.loop

	server := thread.create_and_start(proc() {
		context.logger = log.create_console_logger(.Info, {.Level, .Time})
		if err := async.run(serve); err != nil {
			log.errorf("the server stopped: %v", err)
			os.exit(1)
		}
	})
	defer thread.destroy(server)
	fmt.printfln("the board at http://localhost:%d, of space %s", served.page_port, served.space_hex)

	for host.host_turn(&h) {
		sync.mutex_lock(&served.mutex)
		waiting := served.waiting
		served.waiting = {}
		sync.mutex_unlock(&served.mutex)
		for a in waiting {
			_, a.err = host.space_govern(opened, host.Admit{a.key, SPACE_SCOPE, {.Read, .Write, .Call}})
			async.sema_post(&a.done)
		}
		delete(waiting)
	}
}

relay_key :: proc(at: string) -> (key: zsp.Key32) {
	response, err := http.fetch({method = "GET", url = strings.concatenate({"http://", at, "/"}, context.temp_allocator), timeout_ms = 5000})
	if err != .None || response.status != 200 {
		fail("cannot ask the relay at ", at, " its key: is the actor node running, with RELAY_SECRET?\n")
	}
	bytes, bad := hex.decode(transmute([]byte)strings.trim_space(string(response.body)), context.temp_allocator)
	if bad != nil || len(bytes) != size_of(key) {
		fail("the relay at ", at, " said no key\n")
	}
	copy(key[:], bytes)
	return
}

serve :: proc() {
	way := async.go(relay_way)
	defer {
		async.cancel(way)
		async.await(way)
	}
	if err := http.listen_and_serve(served.page_port, handle); err != nil {
		log.errorf("cannot serve on :%d: %v", served.page_port, err)
		os.exit(1)
	}
}

handle :: proc(request: ^http.Request, response: ^http.Response) {
	switch request.path {
	case "/":
		file(response, "index.html")
	case "/space":
		name := http.header(request, "host") or_else "localhost"
		if colon := strings.last_index_byte(name, ':'); colon >= 0 && !strings.has_suffix(name, "]") {
			name = name[:colon]
		}
		info: struct {
			space: string,
			relay: struct {
				key: string,
				url: string,
			},
		}
		info.space = served.space_hex
		info.relay.key = served.relay_key_hex
		info.relay.url = fmt.tprintf("ws://%s:%d", name, served.relay_proxy_port)
		encoded, _ := json.marshal(info, allocator = context.temp_allocator)
		http.respond_json(response, 200, encoded)
	case "/admit":
		if request.method != "POST" {
			http.respond_text(response, 405, "POST a device's key")
			return
		}
		admit(strings.trim_space(string(request.body)), response)
	case "/relay":
		switch request.method {
		case "GET":
		case "POST":
			switch strings.trim_space(string(request.body)) {
			case "cut":
				way_cut(true)
			case "restore":
				way_cut(false)
			case:
				http.respond_text(response, 400, `POST "cut" or "restore"`)
				return
			}
		case:
			http.respond_text(response, 405, "GET or POST")
			return
		}
		http.respond_json(response, 200, transmute([]byte)fmt.tprintf(`{{"cut":%v}}`, sync.atomic_load(&way.cut)))
	case:
		name := request.path[1:]
		if request.method != "GET" || !(strings.has_prefix(name, "assets/") || strings.has_prefix(name, "zsp/")) || strings.contains(name, "..") {
			http.respond_text(response, 404, "not found")
			return
		}
		file(response, name)
	}
}

admit :: proc(text: string, response: ^http.Response) {
	a: Admission
	bytes, err := hex.decode(transmute([]byte)text, context.temp_allocator)
	if err != nil || len(bytes) != size_of(a.key) {
		http.respond_text(response, 400, "a device's key is 128 hex digits")
		return
	}
	copy(a.key[:], bytes)
	sync.mutex_lock(&served.mutex)
	append(&served.waiting, &a)
	sync.mutex_unlock(&served.mutex)
	nbio.wake_up(served.node_loop)
	{
		async.woken_by_thread()
		async.sema_wait(&a.done)
	}
	if a.err != .None {
		log.warnf("could not admit %s: %v", text[:16], a.err)
		http.respond_text(response, 500, fmt.tprint("could not admit it: ", a.err))
		return
	}
	log.infof("admitted %s", text[:16])
	http.respond_text(response, 200, "admitted")
}

file :: proc(response: ^http.Response, name: string) {
	data, err := os.read_entire_file(join(served.bundle_dir, name), context.temp_allocator)
	if err != nil {
		http.respond_text(response, 404, "not found")
		return
	}
	type := "application/octet-stream"
	switch filepath.ext(name) {
	case ".html":
		type = "text/html; charset=utf-8"
	case ".js":
		type = "text/javascript; charset=utf-8"
	case ".css":
		type = "text/css; charset=utf-8"
	case ".wasm":
		type = "application/wasm"
	case ".svg":
		type = "image/svg+xml"
	case ".woff2":
		type = "font/woff2"
	}
	http.respond(response, 200, data, type)
	response.headers["cache-control"] = "public, max-age=31536000, immutable" if strings.has_prefix(name, "assets/") else "no-cache"
}

way: struct {
	cut:   bool,
	mutex: sync.Mutex,
	open:  map[net.TCP_Socket]struct{},
}

relay_way :: proc() {
	listener, err := async.listen_tcp({address = net.IP4_Any, port = served.relay_proxy_port})
	if err != nil {
		log.errorf("cannot make the way to the relay on :%d: %v", served.relay_proxy_port, err)
		os.exit(1)
	}
	defer async.close(listener)
	for {
		socket, _, accept_err := async.accept_tcp(listener)
		#partial switch accept_err {
		case nil:
			async.go(carry, socket)
		case .Interrupted, .Timeout:
			return
		}
	}
}

carry :: proc(browser: net.TCP_Socket) {
	defer async.close(browser)
	if sync.atomic_load(&way.cut) {
		return
	}
	relay, err := async.dial_tcp(served.relay_endpoint)
	if err != nil {
		log.warnf("cannot reach the relay: %v", err)
		return
	}
	defer async.close(relay)
	{
		sync.mutex_lock(&way.mutex)
		defer sync.mutex_unlock(&way.mutex)
		if way.cut {
			return
		}
		way.open[browser] = {}
		way.open[relay] = {}
	}
	defer {
		sync.mutex_lock(&way.mutex)
		delete_key(&way.open, browser)
		delete_key(&way.open, relay)
		sync.mutex_unlock(&way.mutex)
	}
	back := async.go(pipe, relay, browser)
	pipe(browser, relay)
	async.await(back)
}

pipe :: proc(from, to: net.TCP_Socket) {
	defer {
		net.shutdown(from, .Both)
		net.shutdown(to, .Both)
	}
	buf: [16 * 1024]byte
	for {
		n, err := async.recv_tcp(from, buf[:])
		if err != nil || n <= 0 {
			return
		}
		for sent := 0; sent < n; {
			m, send_err := async.send_tcp(to, buf[sent:n])
			if send_err != nil || m <= 0 {
				return
			}
			sent += m
		}
	}
}

way_cut :: proc(cut: bool) {
	sync.mutex_lock(&way.mutex)
	defer sync.mutex_unlock(&way.mutex)
	if sync.atomic_exchange(&way.cut, cut) == cut || !cut {
		return
	}
	log.infof("the relay is cut off: %d connections ended", len(way.open) / 2)
	for socket in way.open {
		net.shutdown(socket, .Both)
	}
}

authenticate :: proc(_: rawptr, s: ^zsp.Session, _: []byte) {
	if s.role == .Peer {
		zsp.session_accept(s)
	} else {
		zsp.session_refuse(s)
	}
}

check :: proc(err: host.Govern_Error, doing: string) {
	if err != .None {
		fail("could not ", doing, ": ", err, "\n")
	}
}

hex_of :: proc(bytes: []byte, allocator := context.temp_allocator) -> string {
	return string(hex.encode(bytes, allocator))
}

join :: proc(dir, name: string, allocator := context.temp_allocator) -> string {
	return strings.concatenate({dir, "/", name}, allocator)
}

fail :: proc(args: ..any) -> ! {
	fmt.eprint(..args, sep = "")
	os.exit(1)
}
