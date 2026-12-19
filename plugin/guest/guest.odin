#+build freestanding, js, wasi
package guest

import "base:runtime"
import ui "libs:zgx"

#assert(size_of(int) == 8 && size_of(rawptr) == 4, "a Zeron plugin is built with -target:wasi_wasm64p32 (or js_wasm64p32): Odin's int 64 bits, as natively")
when ODIN_OS == .WASI {
	#assert(ODIN_VERSION >= "dev-2026-12", "a Zeron plugin needs Odin dev-2026-12 or newer, whose WASI functions on wasi_wasm64p32 are the ones the host links (odin-lang/Odin#8543)")
}

@(private)
build_of_run: proc() -> ui.Node

@(private)
context_of_run: runtime.Context

run :: proc(build: proc() -> ui.Node) {
	context_of_run = context
	build_of_run = build
}

@(private, export)
zgx_guest_view :: proc "c" (rt: ui.Raw_Runtime) -> ui.Raw_View {
	context = context_of_run
	if build_of_run == nil {return nil}
	return ui.view_for(rt, build_of_run)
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
