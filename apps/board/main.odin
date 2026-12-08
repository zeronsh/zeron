/*
A board of cards, shared live between browsers, each a device of a ZSP space: the node compiled to WebAssembly in a worker of
the page, its store in the origin's private file system. The board is a ZSP document (zsp's mirror) built of CRDT rows, so
whatever two browsers do at once comes to one board everywhere: two typing in one card both keep what they typed, a card
moved in two places ends where it was moved last, and a browser cut off from the relay goes on, and merges as it is back.

	board <dir> <relay url>    serves the board on $PORT (3001), with the relay the actor node says it is at as it starts
	                           ("zsp relay <key> at ws://<host:port>"); the space is made in <dir> the first time

What this serves is the page, the ZSP bundle it loads, an owner, this device, to admit each browser as it asks (a demo's,
which lets anyone in who can reach it), and a way to the relay for browsers that the page can cut, and restore, to show
devices going on apart and merging:

	GET  /            the page
	GET  /space       {"space", "relay": {"key", "url"}}: what a browser joins, and where: the way to the relay
	POST /admit       a browser's key, as its device says it (128 hex digits): it may read and write the board, and call the others
	GET  /relay       {"cut": bool}; POST "cut" or "restore" to it to change that
	GET  /assets/…, /zsp/…   the page's scripts and styles, and the ZSP node it runs: the page as built, in $BOARD_WEB or
	                          web/dist (cd web && bun run zsp && bun run build)

This device's node runs on the main thread, as a ZSP host's loop does; the server, and the way to the relay, on a thread of
their own, an async runtime's. A browser's admission is handed to the node through a queue: its loop is woken, governs the
space, and posts the sema the request waits on.
*/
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
import "pkg:github.com/zeronsh/odinlibs/nbio"

SCOPE :: 1 // the one a space is made with

// A browser's key, to admit: answered by the node's thread.
Admission :: struct {
	key:  host.Device_Key,
	err:  host.Govern_Error,
	done: async.Sema,
}

served: struct {
	space:   string, // in hex
	relay:   string, // its key, in hex
	target:  net.Endpoint, // where the relay is
	port:    int, // the page's
	via:     int, // the way to the relay's
	bundle:  string, // the directory the ZSP bundle is in
	loop:    ^nbio.Event_Loop, // the node's, to wake
	mutex:   sync.Mutex,
	waiting: [dynamic]^Admission,
}

main :: proc() {
	context.logger = log.create_console_logger(.Warning if os.get_env("LOG", context.temp_allocator) == "" else .Debug, {.Level, .Time})
	if len(os.args) != 3 {
		fail("usage: board <dir> <relay url>, as the actor node says it: ws://<host:port>\n")
	}
	dir, url := os.args[1], strings.trim_suffix(os.args[2], "/")
	served.port = 3001
	if text := os.get_env("PORT", context.temp_allocator); text != "" {
		port, ok := strconv.parse_int(text)
		if !ok || port <= 0 || port >= 65535 {
			fail("PORT is a port's number\n")
		}
		served.port = port
	}
	served.via = served.port + 1
	served.bundle = os.lookup_env("BOARD_WEB", context.allocator) or_else join(filepath.dir(#file), "web/dist", context.allocator)
	if !os.exists(join(served.bundle, "index.html")) || !os.exists(join(served.bundle, "zsp/node.wasm")) {
		fail("no page built in ", served.bundle, ": cd apps/board/web && bun run zsp && bun run build, or say where it is in BOARD_WEB\n")
	}

	at := strings.trim_prefix(url, "ws://")
	if !strings.has_prefix(url, "ws://") || strings.contains_rune(at, '/') {
		fail("the relay's url is ws://<host:port>\n")
	}
	target, err := net.resolve_ip4(at)
	if err != nil {
		fail("cannot find the relay at ", at, ": ", err, "\n")
	}
	served.target = target

	// The space, made the first time. Its roster names no relay, which every device would dial as well as the one it was
	// told to: browsers are told of the way to the relay alone, so that cutting it cuts them off. This device dials the
	// relay itself, by the key it says when asked.
	space, _, none := host.dir_space(dir)
	if none != .None {
		made, made_err := host.dir_create(dir)
		check(made_err, "make a space")
		space = made
	}
	served.space = hex_of(space[:], context.allocator)
	key := relay_key(at)
	served.relay = hex_of(key[:], context.allocator)

	h: host.Host
	if !host.host_init(&h, {dir = dir, authenticate = authenticate}) {
		fail("cannot start the node in ", dir, "\n")
	}
	defer host.host_destroy(&h)
	opened := host.space_open(&h, space)
	if opened == nil {
		fail("cannot open the space in ", dir, "\n")
	}
	host.dial(&h, opened, key, host.space_url(url, served.space)) // and again whenever the connection is lost
	served.loop = h.loop

	server := thread.create_and_start(proc() {
		context.logger = log.create_console_logger(.Info, {.Level, .Time})
		if err := async.run(serve); err != nil {
			log.errorf("the server stopped: %v", err)
			os.exit(1)
		}
	})
	defer thread.destroy(server)
	fmt.printfln("the board at http://localhost:%d, of space %s", served.port, served.space)

	for host.host_turn(&h) {
		sync.mutex_lock(&served.mutex)
		waiting := served.waiting
		served.waiting = {}
		sync.mutex_unlock(&served.mutex)
		for a in waiting {
			_, a.err = host.space_govern(opened, host.Admit{a.key, SCOPE, {.Read, .Write, .Call}})
			async.sema_post(&a.done)
		}
		delete(waiting)
	}
}

// The relay's key, as it says it to whoever asks for / over HTTP.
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

// The page, and the way to the relay, until the process ends.
serve :: proc() {
	way := async.go(relay_way)
	defer {
		async.cancel(way)
		async.await(way)
	}
	if err := http.listen_and_serve(served.port, handle); err != nil {
		log.errorf("cannot serve on :%d: %v", served.port, err)
		os.exit(1)
	}
}

handle :: proc(request: ^http.Request, response: ^http.Response) {
	switch request.path {
	case "/":
		file(response, "index.html")
	case "/space":
		// The way to the relay, on whichever host the page was asked of.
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
		info.space = served.space
		info.relay.key = served.relay
		info.relay.url = fmt.tprintf("ws://%s:%d", name, served.via)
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
	nbio.wake_up(served.loop)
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
	data, err := os.read_entire_file(join(served.bundle, name), context.temp_allocator)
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
	// What a build names by its content may be kept for good; the rest is asked about again.
	response.headers["cache-control"] = "public, max-age=31536000, immutable" if strings.has_prefix(name, "assets/") else "no-cache"
}

// The way to the relay: each connection a browser makes, carried to the relay byte for byte, both ways; while cut, every
// one ended, and none taken.
way: struct {
	cut:   bool,
	mutex: sync.Mutex,
	open:  map[net.TCP_Socket]struct{}, // both ends of every connection carried
}

relay_way :: proc() {
	listener, err := async.listen_tcp({address = net.IP4_Any, port = served.via})
	if err != nil {
		log.errorf("cannot make the way to the relay on :%d: %v", served.via, err)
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
	relay, err := async.dial_tcp(served.target)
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

// What comes from one end, sent to the other, until either ends: then both are.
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

// Browsers, as devices of the space, meet at the relay and never here; nothing else may.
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
