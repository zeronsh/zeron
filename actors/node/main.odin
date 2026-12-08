package main

import "actors:counter"
import "core:encoding/hex"
import "core:fmt"
import "core:log"
import "core:net"
import "core:os"
import "libs:odinlibs/async"
import "libs:rivet"
import zr "pkg:github.com/zeronsh/zeron-state-protocol/relay/rivet/relay"

// The counter's actors, and with RELAY_SECRET set (64 hex digits: openssl rand -hex 32) a ZSP relay's: one actor for
// each space, which keeps the space in its SQLite. Devices reach a space at ws://<FRONT>/<space>, where the front passes
// them on to the engine's gateway.
main :: proc() {
	context.logger = log.create_console_logger(.Info, {.Level, .Time, .Terminal_Color})

	config, configured := rivet.config_from_env()
	if !configured {
		log.fatal("RIVET_ENDPOINT is not set")
		os.exit(1)
	}

	registry: rivet.Registry
	counter.register(&registry)

	front: Maybe(zr.Front)
	if text := os.get_env("RELAY_SECRET", context.temp_allocator); text != "" {
		secret: [32]byte
		bytes, err := hex.decode(transmute([]byte)text, context.temp_allocator)
		if err != nil || len(bytes) != len(secret) {
			log.fatal("RELAY_SECRET is 64 hex digits: openssl rand -hex 32")
			os.exit(1)
		}
		copy(secret[:], bytes)
		zr.register(&registry, {secret = secret})
		at := os.get_env("FRONT", context.temp_allocator)
		listen, parsed := net.parse_endpoint(at if at != "" else "0.0.0.0:8787")
		if !parsed {
			log.fatal("FRONT is where devices connect, as host:port")
			os.exit(1)
		}
		front = zr.Front {
			listen    = listen,
			engine    = config.endpoint,
			token     = config.token,
			namespace = config.namespace,
			pool      = config.pool,
			key       = zr.public_key(secret),
		}
	}

	served, failed := async.run(serve, &registry, config, front)
	if failed != nil || served != nil {
		log.fatalf("rivet: %s", rivet.error_string(served) if served != nil else "the runtime failed")
		os.exit(1)
	}
}

// The actors until the engine stops them, and the front beside them if there is one.
serve :: proc(registry: ^rivet.Registry, config: rivet.Config, front: Maybe(zr.Front)) -> rivet.Error {
	task: async.Task(async.Nothing)
	if f, fronted := front.?; fronted {
		if !zr.front_listen(&f) {
			os.exit(1)
		}
		at, _ := net.bound_endpoint(f.listener)
		// What a device is told to join a space with: the relay's key, and where it is.
		fmt.printfln("zsp relay %s at ws://%s", zr.hex(f.key[:]), net.endpoint_to_string(at, context.temp_allocator))
		task = async.go(zr.front_serve, f)
	}
	defer if task != {} {
		async.cancel(task)
		async.await(task)
	}
	return rivet.serve(registry, config)
}
