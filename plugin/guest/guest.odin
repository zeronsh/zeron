#+build freestanding, js, wasi
package guest

import "base:runtime"
import zgx "libs:zgx"

#assert(size_of(int) == 8 && size_of(rawptr) == 4, "a Zeron plugin is built with -target:wasi_wasm64p32 (or js_wasm64p32): Odin's int 64 bits, as natively")
when ODIN_OS == .WASI {
	#assert(ODIN_VERSION >= "dev-2026-12", "a Zeron plugin needs Odin dev-2026-12 or newer, whose WASI functions on wasi_wasm64p32 are the ones the host links (odin-lang/Odin#8543)")
}

Entry :: enum u32 {
	Ui,
	Service,
}

@(private)
build_of_ui: proc() -> zgx.Node

@(private)
start_of_service: proc()

@(private)
context_of_main: runtime.Context

ui :: proc(build: proc() -> zgx.Node) {
	context_of_main = context
	build_of_ui = build
}

service :: proc(start: proc()) {
	context_of_main = context
	start_of_service = start
}

@(private, export)
zgx_guest_entries :: proc "c" () -> u32 {
	entries: bit_set[Entry;u32]
	if build_of_ui != nil {entries += {.Ui}}
	if start_of_service != nil {entries += {.Service}}
	return transmute(u32)entries
}

@(private, export)
zgx_guest_view :: proc "c" (rt: zgx.Raw_Runtime) -> zgx.Raw_View {
	context = context_of_main
	if build_of_ui == nil {return nil}
	return zgx.view_for(rt, build_of_ui)
}

@(private, export)
zgx_guest_service :: proc "c" (rt: zgx.Raw_Runtime) -> zgx.Raw_View {
	context = context_of_main
	if start_of_service == nil {return nil}
	return zgx.view_for(rt, proc() -> zgx.Node {
		start_of_service()
		return zgx.div({})
	})
}

@(private, export)
zgx_guest_alloc :: proc "c" (size, align: u32) -> rawptr {
	context = runtime.default_context()
	room, _ := runtime.mem_alloc(int(size), int(align), runtime.default_wasm_allocator())
	return raw_data(room)
}

@(private, export)
zgx_guest_free :: proc "c" (room: rawptr) {
	context = runtime.default_context()
	runtime.mem_free(room, runtime.default_wasm_allocator())
}
