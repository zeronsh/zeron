package main

import "core:log"
import "core:os"
import "libs:rivet"
import zr "libs:zsp/relay/rivet/relay"

// The actors: a ZSP relay's, one for each space, which keeps the space in its SQLite. RELAY_SECRET is the relay's (64
// hex digits: openssl rand -hex 32). Devices reach a space through the relay's front, a service of its own (front.Dockerfile).
main :: proc() {
	context.logger = log.create_console_logger(.Info, {.Level, .Time, .Terminal_Color})

	secret, ok := zr.parse_key(os.get_env("RELAY_SECRET", context.temp_allocator))
	if !ok {
		log.fatal("RELAY_SECRET is 64 hex digits: openssl rand -hex 32")
		os.exit(1)
	}

	registry: rivet.Registry
	zr.register(&registry, {secret = secret})

	if served := rivet.start(&registry); served != nil {
		log.fatalf("rivet: %s", rivet.error_string(served))
		os.exit(1)
	}
}
