package wasm

import "base:runtime"
import "core:fmt"
import "core:log"
import "core:os"
import "core:path/filepath"
import "core:slice"
import "core:strings"

STACK_BYTES :: 64 << 10
INBOX_ROOM :: 256 << 10

Bridge :: struct {
	data:   rawptr,
	logged: proc(data: rawptr, p: ^Plugin, line: string),
	watch:  proc(data: rawptr, p: ^Plugin, question: []byte),
	render: proc(data: rawptr, p: ^Plugin, doc: []byte),
	call:   proc(data: rawptr, p: ^Plugin, bytes: []byte),
	serve:  proc(data: rawptr, p: ^Plugin, method: string),
	write:  proc(data: rawptr, p: ^Plugin, ops: []byte),
	finish: proc(data: rawptr, p: ^Plugin, call: u64),
	refuse: proc(data: rawptr, p: ^Plugin, call: u64),
}

Plugin :: struct {
	name:       string,
	place:      i32,
	order:      int,
	bridge:     ^Bridge,
	rt:         Rt,
	mod:        Mod,
	inbox:      u32,
	ui:         Fn,
	rows:       Fn,
	event:      Fn,
	service:    Fn,
	called:     Fn,
	data:       rawptr,
}

@(private)
env: Env

@(private)
found :: proc(mod: Mod, name: cstring) -> Fn {
	f: Fn
	if r := m3_FindFunctionIn(&f, mod, name); r != nil {
		return nil
	}
	return f
}

@(private)
arg_bytes :: proc(mem: rawptr, at, n: u64) -> []byte {
	return ([^]byte)(mem)[u32(at):u32(at) + u32(n)]
}

@(private)
plugin_of :: proc(ctx: ^Import_Context) -> ^Plugin {
	return (^Plugin)(ctx.userdata)
}

@(private)
on_log :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.logged(p.bridge.data, p, string(arg_bytes(mem, sp[0], sp[1])))
	return nil
}

@(private)
on_watch :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.watch(p.bridge.data, p, arg_bytes(mem, sp[0], sp[1]))
	return nil
}

@(private)
on_render :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.render(p.bridge.data, p, arg_bytes(mem, sp[0], sp[1]))
	return nil
}

@(private)
on_call :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.call(p.bridge.data, p, arg_bytes(mem, sp[0], sp[1]))
	return nil
}

@(private)
on_serve :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.serve(p.bridge.data, p, string(arg_bytes(mem, sp[0], sp[1])))
	return nil
}

@(private)
on_write :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.write(p.bridge.data, p, arg_bytes(mem, sp[0], sp[1]))
	return nil
}

@(private)
on_finish :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.finish(p.bridge.data, p, sp[0])
	return nil
}

@(private)
on_refuse :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr {
	context = runtime_context()
	p := plugin_of(ctx)
	p.bridge.refuse(p.bridge.data, p, sp[0])
	return nil
}

@(private)
runtime_context :: proc "contextless" () -> runtime.Context {
	return ambient
}

@(private)
ambient: runtime.Context

@(private)
link :: proc(mod: Mod, p: ^Plugin) -> Result {
	bind :: proc(mod: Mod, p: ^Plugin, name, signature: cstring, f: Raw_Call) -> Result {
		r := m3_LinkRawFunctionEx(mod, "zp", name, signature, f, p)
		if r != nil && strings.contains(string(r), "lookup") {
			return nil
		}
		return r
	}
	bind(mod, p, "zp_log", "v(ii)", on_log) or_return
	bind(mod, p, "zp_watch", "v(ii)", on_watch) or_return
	bind(mod, p, "zp_render", "v(ii)", on_render) or_return
	bind(mod, p, "zp_call", "v(ii)", on_call) or_return
	bind(mod, p, "zp_serve", "v(ii)", on_serve) or_return
	bind(mod, p, "zp_write", "v(ii)", on_write) or_return
	bind(mod, p, "zp_finish", "v(I)", on_finish) or_return
	bind(mod, p, "zp_refuse", "v(I)", on_refuse) or_return
	return nil
}

load :: proc(path: string, bridge: ^Bridge) -> (p: ^Plugin, err: string) {
	if env == nil {
		env = m3_NewEnvironment()
		ambient = context
	}
	code, read := os.read_entire_file(path, context.allocator)
	if read != nil {
		return nil, fmt.aprintf("%s cannot be read: %v", path, read)
	}
	p = new(Plugin)
	p.name = strings.clone(filepath.short_stem(path))
	p.bridge = bridge
	p.rt = m3_NewRuntime(env, STACK_BYTES, p)
	mod: Mod
	if r := m3_ParseModule(env, &mod, raw_data(code), u32(len(code))); r != nil {
		return nil, fmt.aprintf("%s does not parse: %s", path, r)
	}
	if r := m3_LoadModule(p.rt, mod); r != nil {
		m3_FreeModule(mod)
		return nil, fmt.aprintf("%s does not load: %s", path, r)
	}
	if r := link(mod, p); r != nil {
		return nil, fmt.aprintf("%s does not link: %s", path, r)
	}
	p.mod = mod
	inbox := found(p.mod, "zp_inbox")
	if inbox == nil {
		return nil, fmt.aprintf("%s has no inbox", path)
	}
	if r := m3_CallV(inbox); r != nil {
		return nil, fmt.aprintf("%s refused its inbox: %s", path, r)
	}
	at: i32
	m3_GetResultsV(inbox, &at)
	p.inbox = u32(at)
	if place := found(p.mod, "zp_place"); place != nil {
		if m3_CallV(place) == nil {
			m3_GetResultsV(place, &p.place)
		}
	}
	p.ui = found(p.mod, "zp_ui")
	p.rows = found(p.mod, "zp_rows")
	p.event = found(p.mod, "zp_event")
	p.service = found(p.mod, "zp_service")
	p.called = found(p.mod, "zp_handle")
	return p, ""
}

load_all :: proc(dir: string, bridge: ^Bridge) -> []^Plugin {
	all: [dynamic]^Plugin
	handle, opened := os.open(dir)
	if opened != nil {
		return nil
	}
	files, _ := os.read_dir(handle, -1, context.allocator)
	os.close(handle)
	for file in files {
		if filepath.ext(file.name) != ".wasm" {
			continue
		}
		path, _ := filepath.join({dir, file.name})
		p, err := load(path, bridge)
		if p == nil {
			log.errorf("plugin %s: %s", file.name, err)
			continue
		}
		append(&all, p)
	}
	slice.sort_by(all[:], proc(a, b: ^Plugin) -> bool {
		return a.place < b.place || a.place == b.place && a.name < b.name
	})
	for p, i in all {
		p.order = i
	}
	return all[:]
}

@(private)
fill_inbox :: proc(p: ^Plugin, bytes: []byte) -> bool {
	if len(bytes) > INBOX_ROOM {
		return false
	}
	size: uint
	mem := m3_GetMemory(p.mod, &size, 0)
	if mem == nil || uint(p.inbox) + uint(len(bytes)) > size {
		return false
	}
	copy(mem[p.inbox:p.inbox + u32(len(bytes))], bytes)
	return true
}

@(private)
ran :: proc(p: ^Plugin, what: string, r: Result) {
	if r != nil {
		log.errorf("plugin %s, in %s: %s", p.name, what, r)
	}
}

start_ui :: proc(p: ^Plugin) -> bool {
	if p.ui == nil {
		return false
	}
	ran(p, "ui", m3_CallV(p.ui))
	return true
}

start_service :: proc(p: ^Plugin) -> bool {
	if p.service == nil {
		return false
	}
	ran(p, "service", m3_CallV(p.service))
	return true
}

push_rows :: proc(p: ^Plugin, bytes: []byte) {
	if p.rows == nil || !fill_inbox(p, bytes) {
		return
	}
	ran(p, "rows", m3_CallV(p.rows, i32(len(bytes))))
}

push_event :: proc(p: ^Plugin, bytes: []byte) {
	if p.event == nil || !fill_inbox(p, bytes) {
		return
	}
	ran(p, "event", m3_CallV(p.event, i32(len(bytes))))
}

push_call :: proc(p: ^Plugin, call: u64, bytes: []byte) {
	if p.called == nil || !fill_inbox(p, bytes) {
		return
	}
	ran(p, "call", m3_CallV(p.called, i64(call), i32(len(bytes))))
}
