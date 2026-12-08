#+build !windows
/*
The notes in a browser. Each browser is a device of the space, its node compiled to WebAssembly, running in a worker of
the page, its store in the origin's private file system: it has the notes offline, and meets the space's other devices at
the relay, as any device does. What this serves is the page, the ZSP bundle it loads, and an owner, this device, to admit
each browser as it asks: a demo's, which lets anyone in who can reach it.

	GET  /            the page
	GET  /space       {"space", "relay": {"key", "url"}}: what a browser joins, and where
	POST /admit       a browser's key, as its device says it (128 hex digits): it may read and write the notes
	GET  /zsp.js, /worker.js, /node.wasm   the bundle, from $NOTES_WEB or web/zsp (see web/build.sh)

This device's node runs on the main thread, as `run`'s does; the server on a thread of its own, an async runtime's. A
browser's admission is handed to the node through a queue: its loop is woken, governs the space, and posts the sema the
request waits on.
*/
package main

import "core:encoding/hex"
import "core:encoding/json"
import "core:fmt"
import "core:log"
import "core:os"
import "core:path/filepath"
import "core:strings"
import "core:sync"
import "core:thread"
import "libs:odinlibs/async"
import "libs:odinlibs/http"
import "libs:zsp/host"
import "pkg:github.com/zeronsh/odinlibs/nbio"

PAGE :: #load("web/index.html", string)

// What a browser is told to join.
Space_Info :: struct {
	space: string,
	relay: struct {
		key: string,
		url: string,
	},
}

// A browser's key, to admit: answered by the node's thread.
Admission :: struct {
	key:  host.Device_Key,
	err:  host.Govern_Error,
	done: async.Sema,
}

served: struct {
	info:    []byte, // Space_Info, as JSON
	bundle:  string, // the directory the ZSP bundle is in
	loop:    ^nbio.Event_Loop, // the node's, to wake
	mutex:   sync.Mutex,
	waiting: [dynamic]^Admission,
}

web :: proc(dir: string, port: int) {
	h: host.Host
	opened := start(&h, dir)
	defer host.host_destroy(&h)

	// The relay the roster names, as its creator set it, which every device of the space dials.
	space, _, _ := host.dir_space(dir)
	relays := opened.node.roster.relays
	if len(relays) == 0 {
		fail("the space names no relay: create it with one\n")
	}
	info: Space_Info
	info.space = hex_of(space[:])
	info.relay.key = hex_of(relays[0].key[:])
	// The roster's is where the relay keeps this space, as a joining device puts the space after the relay's.
	info.relay.url = strings.trim_suffix(relays[0].url, strings.concatenate({"/", info.space}, context.temp_allocator))
	served.info, _ = json.marshal(info)
	served.bundle = os.lookup_env("NOTES_WEB", context.allocator) or_else join(filepath.dir(#file), "web/zsp", context.allocator)
	if !os.exists(join(served.bundle, "node.wasm")) {
		fail("no ZSP bundle in ", served.bundle, ": build it with apps/notes/web/build.sh, or say where it is in NOTES_WEB\n")
	}
	served.loop = h.loop

	server := thread.create_and_start_with_poly_data(port, proc(port: int) {
		context.logger = log.create_console_logger(.Info, {.Level, .Time})
		if err := http.listen_and_serve(port, handle); err != nil {
			log.errorf("cannot serve on :%d: %v", port, err)
			os.exit(1)
		}
	})
	defer thread.destroy(server)
	fmt.printfln("the notes at http://localhost:%d, of space %s", port, info.space)

	for host.host_turn(&h) {
		sync.mutex_lock(&served.mutex)
		waiting := served.waiting
		served.waiting = {}
		sync.mutex_unlock(&served.mutex)
		for a in waiting {
			_, a.err = host.space_govern(opened, host.Admit{a.key, SCOPE, {.Read, .Write}})
			async.sema_post(&a.done)
		}
		delete(waiting)
	}
}

handle :: proc(request: ^http.Request, response: ^http.Response) {
	switch request.path {
	case "/":
		http.respond_html(response, PAGE)
	case "/space":
		http.respond_json(response, 200, served.info)
	case "/admit":
		if request.method != "POST" {
			http.respond_text(response, 405, "POST a device's key")
			return
		}
		admit(strings.trim_space(string(request.body)), response)
	case "/zsp.js", "/worker.js":
		file(response, request.path[1:], "text/javascript; charset=utf-8")
	case "/node.wasm":
		file(response, request.path[1:], "application/wasm")
	case:
		http.respond_text(response, 404, "not found")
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

file :: proc(response: ^http.Response, name, content_type: string) {
	data, err := os.read_entire_file(join(served.bundle, name), context.temp_allocator)
	if err != nil {
		http.respond_text(response, 404, "not found")
		return
	}
	http.respond(response, 200, data, content_type)
	response.headers["cache-control"] = "no-cache"
}

join :: proc(dir, name: string, allocator := context.temp_allocator) -> string {
	return strings.concatenate({dir, "/", name}, allocator)
}
