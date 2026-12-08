#+build !windows
/*
A list of notes shared between devices, kept in ZSP: each device has all of it, writes to it offline, and meets the
others at the ZSP relay the actor node hosts, where each space is a Rivet actor that keeps it in its SQLite.

	notes <dir> create <relay key> <relay url>        a space here; says its id
	notes <dir> key                                   this device's key, for one already in the space to admit
	notes <dir> admit <key>                           let that device read and write the notes (with notes stopped here)
	notes <dir> join <space> <relay key> <relay url>  be a device of a space another created and admitted this one to
	notes <dir>                                       the notes, as they change anywhere; each line typed is a new one
	notes <dir> web [port]                            the notes in a browser (port 3001): each browser a device of the
	                                                  space, which this one, its owner, admits as it asks (see web.odin)

The relay's key and url are what the actor node says as it starts: "zsp relay <key> at ws://<host:port>". A device that has
just joined may write once it has the space's roster from the relay, which says it may. It reads what is typed on the
node's own event loop, as a file descriptor: on POSIX systems.
*/
package main

import "core:encoding/hex"
import "core:fmt"
import "core:log"
import "core:net"
import "core:os"
import "core:strconv"
import "core:strings"
import "core:time"
import "libs:zsp/client"
import "libs:zsp/host"
import "libs:zsp/zsp"
import "pkg:github.com/zeronsh/odinlibs/nbio"

Note := client.Table{client.string_column("body", 16)}
LIST :: "notes"
SCOPE :: 1 // the one a space is created with
CREDENTIAL :: "notes" // what this program presents to the node it runs

USAGE :: `usage: notes <dir> [create <relay key> <relay url> | key | admit <key> | join <space> <relay key> <relay url> | web [port]]
`

main :: proc() {
	// What the node says that is amiss: a relay it cannot reach, a store it cannot open.
	context.logger = log.create_console_logger(.Warning if os.get_env("LOG", context.temp_allocator) == "" else .Debug, {.Level, .Time})
	args := os.args[1:]
	if len(args) == 0 {
		fail(USAGE)
	}
	dir, rest := args[0], args[1:]
	switch len(rest) > 0 ? rest[0] : "" {
	case "":
		run(dir)
	case "create":
		if len(rest) != 3 {
			fail(USAGE)
		}
		relay := key32(rest[1], "relay key")
		space, err := host.dir_create(dir)
		check(err, "create a space")
		_, err = host.dir_govern(dir, host.Add_Relay{relay, rest[2]})
		check(err, "set the space's relay")
		fmt.println(hex_of(space[:]))
	case "key":
		key, ok := host.dir_device_key(dir)
		if !ok {
			fail("no device key in ", dir, "\n")
		}
		fmt.println(hex_of(key[:]))
	case "admit":
		if len(rest) != 2 {
			fail(USAGE)
		}
		bytes := decode(rest[1], size_of(host.Device_Key), "device key")
		key: host.Device_Key
		copy(key[:], bytes)
		_, err := host.dir_govern(dir, host.Admit{key, SCOPE, {.Read, .Write}})
		check(err, "admit it")
	case "join":
		if len(rest) != 4 {
			fail(USAGE)
		}
		check(host.dir_join(dir, key32(rest[1], "space"), key32(rest[2], "relay key"), rest[3]), "join")
	case "web":
		if len(rest) > 2 {
			fail(USAGE)
		}
		port := 3001
		if len(rest) == 2 {
			n, parsed := strconv.parse_int(rest[1])
			if !parsed || n <= 0 || n > 65535 {
				fail(USAGE)
			}
			port = n
		}
		web(dir, port)
	case:
		fail(USAGE)
	}
}

// The node, until the input ends: the notes printed whenever they change, here or anywhere, and each line typed a note.
run :: proc(dir: string) {
	h: host.Host
	start(&h, dir)
	defer host.host_destroy(&h)
	c := client.open_in_process(&h, CREDENTIAL)
	defer client.destroy(c)
	client.window(c, {scope = SCOPE, list = LIST, table = Note, size = -1, from_start = true}, show)
	nbio.poll_poly(STDIN, .Receive, c, typed)
	fmt.println("each line typed is a note; end with ctrl-d")
	for !ended && host.host_turn(&h) {
	}
	client.close(c)
	if durable, why := client.flushed(c, 10 * time.Second); !durable {
		fail("what was written is not all durable: ", why, "\n")
	}
}

// The node of the directory's device, its space open, and dialling the space's relay: the space, as open.
start :: proc(h: ^host.Host, dir: string) -> ^host.Space {
	if !host.host_init(h, {dir = dir, authenticate = authenticate}) {
		fail("cannot start the node in ", dir, "\n")
	}
	space, _, err := host.dir_space(dir)
	if err != .None {
		fail(dir, " is of no space: create one, or join one\n")
	}
	opened := host.space_open(h, space)
	if opened == nil {
		fail("cannot open the space in ", dir, "\n")
	}
	if relay, url, have, _ := host.dir_relay(dir); have {
		host.dial(h, opened, relay, url) // and again whenever the connection is lost
	}
	return opened
}

STDIN :: net.TCP_Socket(0)
ended: bool // the input

// The notes, as the window has them now.
show :: proc(_: rawptr, s: ^client.State) {
	fmt.println("--- notes ---")
	for row in s.rows {
		body, _ := client.get(row, Note, "body").(string)
		fmt.println(" ", body)
	}
}

// A line typed, written as a note, ordered by when; or the input's end.
typed :: proc(_: ^nbio.Operation, c: ^client.Client) {
	buf: [4096]byte
	n, err := os.read(os.stdin, buf[:])
	if err != nil || n <= 0 {
		ended = true
		return
	}
	lines := string(buf[:n])
	for line in strings.split_lines_iterator(&lines) {
		body := strings.trim_space(line)
		if body == "" {
			continue
		}
		written, why := client.write(c, SCOPE, proc(ch: ^client.Change, data: rawptr) {
			// In milliseconds: an order is a whole number below 2^53.
			client.insert(ch, Note, LIST, u64(time.now()._nsec / i64(time.Millisecond)), {{"body", (^string)(data)^}})
		}, &body)
		if !written {
			fmt.eprintln("not written:", why)
		}
	}
	nbio.poll_poly(STDIN, .Receive, c, typed)
}

// This program, by its credential, may read and write the notes; other devices of the space, the roster says.
authenticate :: proc(_: rawptr, s: ^zsp.Session, credential: []byte) {
	switch {
	case s.role == .Peer:
		zsp.session_accept(s)
	case s.role == .Open && string(credential) == CREDENTIAL:
		zsp.session_accept(s, {{scope = SCOPE, rights = {.Read, .Write}}})
	case:
		zsp.session_refuse(s)
	}
}

key32 :: proc(text, what: string) -> (key: zsp.Key32) {
	copy(key[:], decode(text, size_of(key), what))
	return
}

decode :: proc(text: string, size: int, what: string) -> []byte {
	bytes, err := hex.decode(transmute([]byte)text, context.temp_allocator)
	if err != nil || len(bytes) != size {
		fail("the ", what, " is ", size * 2, " hex digits\n")
	}
	return bytes
}

hex_of :: proc(bytes: []byte) -> string {
	return string(hex.encode(bytes, context.temp_allocator))
}

check :: proc(err: host.Govern_Error, doing: string) {
	if err != .None {
		fail("could not ", doing, ": ", err, "\n")
	}
}

fail :: proc(args: ..any) -> ! {
	fmt.eprint(..args, sep = "")
	os.exit(1)
}
