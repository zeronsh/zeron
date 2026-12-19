package todo_space

import "core:crypto"
import "core:encoding/hex"
import "core:fmt"
import "core:os"
import "core:path/filepath"
import "core:slice"
import "core:strings"
import "core:time"
import zp "../../../plugin/zsp"

GATE_WAIT :: 10 * time.Second

secret_make :: proc(path: string) -> (secret: string, made: bool) {
	if data, err := os.read_entire_file(path, context.temp_allocator); err == nil {
		return strings.trim_space(string(data)), true
	}
	raw: [16]byte
	crypto.rand_bytes(raw[:])
	secret = string(hex.encode(raw[:], context.temp_allocator))
	if os.write_entire_file(path, transmute([]byte)secret) != nil {
		return "", false
	}
	return secret, true
}

provision :: proc(dir: string) -> bool {
	at := fmt.tprintf("%s/apps", dir)
	if os.exists(at) {
		return true
	}
	for_engine := secret_make(fmt.tprintf("%s/engine.secret", dir)) or_return
	for_interface := secret_make(fmt.tprintf("%s/interface.secret", dir)) or_return
	apps := fmt.tprintf("%s 1:wc\n%s 1:rc\n", for_engine, for_interface)
	return os.write_entire_file(at, transmute([]byte)apps) == nil
}

forget_gate :: proc(dir: string) {
	_ = os.remove(fmt.tprintf("%s/gate", dir))
}

gate :: proc(dir: string, wait := GATE_WAIT) -> string {
	start := time.tick_now()
	for {
		if bytes, err := os.read_entire_file(fmt.tprintf("%s/gate", dir), context.temp_allocator); err == nil {
			if at := strings.trim_space(string(bytes)); at != "" {
				return strings.clone(at)
			}
		}
		if time.tick_since(start) >= wait {
			return ""
		}
		time.sleep(20 * time.Millisecond)
	}
}

secret :: proc(dir, name: string) -> string {
	bytes, err := os.read_entire_file(fmt.tprintf("%s/%s", dir, name), context.temp_allocator)
	if err != nil {
		return ""
	}
	return strings.clone(strings.trim_space(string(bytes)))
}

give :: proc(dir, secret_name: string, wait := GATE_WAIT) -> (why: string) {
	at := gate(dir, wait)
	if at == "" {
		return "the node wrote no gate: it did not start in this directory"
	}
	credential := secret(dir, secret_name)
	if credential == "" {
		return fmt.aprintf("there is no %s in the directory", secret_name)
	}
	if !zp.give(at, credential) {
		return "the node's address could not be given to the plugins"
	}
	return ""
}

Found :: struct {
	name: string,
	wasm: []u8,
}

plugins :: proc(dir: string) -> []Found {
	entries, err := os.read_all_directory_by_path(dir, context.temp_allocator)
	if err != nil {
		return nil
	}
	found := make([dynamic]Found)
	for e in entries {
		if e.type != .Regular || filepath.ext(e.name) != ".wasm" {
			continue
		}
		wasm, read := os.read_entire_file(e.fullpath, context.allocator)
		if read != nil {
			continue
		}
		append(&found, Found{strings.clone(filepath.stem(e.name)), wasm})
	}
	slice.sort_by(found[:], proc(a, b: Found) -> bool {return a.name < b.name})
	return found[:]
}
