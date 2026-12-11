package todo_protocol

import "base:runtime"
import "core:encoding/hex"
import "core:fmt"
import "core:net"
import "core:os"
import "core:strconv"
import "core:strings"
import "libs:zsp/host"
import "libs:zsp/zsp"

App :: struct {
	secret: string,
	grants: []zsp.Grant,
	as:     string,
}

Apps :: struct {
	all: [dynamic]App,
}

authenticate :: proc(data: rawptr, s: ^zsp.Session, credential: []byte) {
	if s.role == .Peer {
		zsp.session_accept(s)
		return
	}
	for app in (^Apps)(data).all {
		if zsp.same_secret(credential, transmute([]byte)app.secret) {
			zsp.session_accept(s, app.grants, app.as)
			return
		}
	}
	zsp.session_refuse(s)
}

apps_read :: proc(path: string) -> (apps: Apps, ok: bool) {
	data, err := os.read_entire_file(path, context.allocator)
	if err != nil {
		return
	}
	text := string(data)
	for line in strings.split_lines_iterator(&text) {
		words := strings.fields(line)
		if len(words) == 0 {
			continue
		}
		app := App {
			secret = words[0],
		}
		grants: [dynamic]zsp.Grant
		for word in words[1:] {
			if strings.has_prefix(word, "as=") {
				app.as = word[3:]
				continue
			}
			colon := strings.index_byte(word, ':')
			scope := strconv.parse_uint(word[:max(colon, 0)], 10) or_return
			g := zsp.Grant {
				scope = zsp.Scope(scope),
			}
			for letter in word[colon + 1:] {
				switch letter {
				case 'r':
					g.rights += {.Read}
				case 'w':
					g.rights += {.Read, .Write}
				case 'c':
					g.rights += {.Read, .Call}
				case:
					return
				}
			}
			append(&grants, g)
		}
		app.grants = grants[:]
		append(&apps.all, app)
	}
	return apps, true
}

run :: proc(dir: string) -> int {
	context.logger = {
		lowest_level = .Info,
		procedure    = proc(_: rawptr, level: runtime.Logger_Level, text: string, _: runtime.Logger_Options, _ := #caller_location) {
			fmt.eprintln(text)
		},
	}
	apps, read := apps_read(fmt.tprintf("%s/apps", dir))
	if !read {
		os.write_string(os.stderr, "there must be an apps file in the directory, a line for each app: secret, grants\n")
		return 1
	}
	name, err := os.read_entire_file(fmt.tprintf("%s/space", dir), context.allocator)
	space: zsp.Key32
	if bytes, hexed := zsp.hex_decode(transmute([]byte)strings.trim_space(string(name))); err != nil || !hexed || copy(space[:], bytes) != 32 {
		os.write_string(os.stderr, "there must be a space here, made or joined with zspd\n")
		return 1
	}
	at, _ := net.parse_endpoint("127.0.0.1:0")
	h: host.Host
	if !host.host_init(&h, {dir = dir, full = true, listen = at, data = &apps, authenticate = authenticate}) {
		os.write_string(os.stderr, "the node could not start in this directory\n")
		return 1
	}
	opened := host.space_open(&h, space)
	if opened == nil {
		os.write_string(os.stderr, "the space here could not be opened\n")
		return 1
	}
	if key, url, have, _ := host.dir_relay(dir); have {
		host.dial(&h, opened, key, url)
	}
	bound, _ := net.bound_endpoint(h.listener)
	gate := fmt.tprintf("ws://%s", net.endpoint_to_string(bound))
	if os.write_entire_file(fmt.tprintf("%s/gate", dir), transmute([]byte)gate) != nil {
		os.write_string(os.stderr, "the gate file could not be written\n")
		return 1
	}
	fmt.printfln("%s listening on %s", hex.encode(h.device[:]), gate)
	return 0 if host.host_run(&h) else 1
}
