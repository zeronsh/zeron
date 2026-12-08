package main

import "core:fmt"
import "core:odin/tokenizer"
import "core:os"

main :: proc() {
	source, read := os.read_entire_file(os.stdin, context.allocator)
	if read != nil {
		os.exit(2)
	}
	t: tokenizer.Tokenizer
	tokenizer.init(&t, string(source), "stdin")
	for token := tokenizer.scan(&t); token.kind != .EOF; token = tokenizer.scan(&t) {
		if token.kind == .Comment {
			fmt.printfln("%d %d", token.pos.offset, token.pos.offset + len(token.text))
		}
	}
	if t.error_count > 0 {
		os.exit(1)
	}
}
