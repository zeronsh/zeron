package main

import "actors:counter"
import "core:log"
import "core:os"
import "libs:rivet"

main :: proc() {
	context.logger = log.create_console_logger(.Info, {.Level, .Time, .Terminal_Color})

	config, configured := rivet.config_from_env()
	if !configured {
		log.fatal("RIVET_ENDPOINT is not set")
		os.exit(1)
	}

	registry: rivet.Registry
	counter.register(&registry)

	if err := rivet.serve(&registry, config); err != nil {
		log.fatalf("rivet: %s", rivet.error_string(err))
		os.exit(1)
	}
}
