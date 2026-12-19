package zsp_plugin

import "core:fmt"
import "core:os"
import "core:strings"
import guest "../../guest"
import zp "../../zsp"
import ui "libs:zgx"
import zc "libs:zsp/client"

Note := zc.Table{zc.string_column("note", 16), zc.number_column("n", 17)}

Plugin :: struct {
	client:  ^zc.Client,
	status:  ui.Str,
	started: bool,
	durable: bool,
	read:    string,
	asked:   int,
	heard:   [dynamic]byte,
	called:  bool,
	waited:  string,
	failed:  string,
}

p: Plugin

main :: proc() {
	guest.ui(build)
}

build :: proc() -> ui.Node {
	p.status = ui.state("zsp: connecting")
	address := os.get_env("ZERON_ZSP_ADDRESS", context.temp_allocator)
	token := os.get_env("ZERON_ZSP_TOKEN", context.temp_allocator)
	p.client = zp.open(address, token)
	zc.on(p.client, .Status, heard)
	zc.on(p.client, .Self, heard)
	return ui.column({ui.on_cleanup(proc() {zp.destroy(p.client)}), ui.text({"zsp, from a plugin"}), ui.text({p.status})})
}

heard :: proc(_: rawptr, c: ^zc.Client) {
	if c.done && !p.started {
		p.failed = strings.clone(c.abandoned)
		show()
		return
	}
	if p.started || !c.ready || zc.me(c) == nil {
		return
	}
	p.started = true
	_, p.waited = zc.fetch(c, {scope = 1, table = Note}, 0)
	if _, why := zc.serve(c, 1, "shout", shout); why != "" {
		p.failed = strings.clone(why)
	}
	wrote, refused := zc.write(c, 1, notes, nil, durable)
	if !wrote {
		p.failed = strings.clone(refused)
	}
	zc.window(c, {scope = 1, list = "plugin", table = Note, size = 10, from_start = true}, proc(_: rawptr, s: ^zc.State) {
		if s.status != .Ready || len(s.rows) != 3 || p.read != "" {
			return
		}
		notes := make([dynamic]string, context.temp_allocator)
		for r in s.rows {
			note, _ := zc.get(r, Note, "note").(string)
			append(&notes, note)
		}
		p.read = strings.join(notes[:], ", ")
		show()
	})
	zc.ask(c, {scope = 1, table = Note, filter = zc.over("n", f64(1))}, proc(_: rawptr, a: ^zc.Answer) {
		if a.status == .Ready {
			p.asked = len(a.rows)
			show()
		}
	})
	call, why := zc.call(c, zc.me(c).id, 1, "shout", transmute([]byte)string("from wasm"))
	if call == nil {
		p.failed = strings.clone(why)
		show()
		return
	}
	call.on_data = proc(_: rawptr, _: ^zc.Call, message: []byte) -> bool {
		append(&p.heard, ..message)
		return false
	}
	call.on_end = proc(_: rawptr, _: ^zc.Call) {
		p.called = true
		show()
	}
	call.on_fault = proc(_: rawptr, _: ^zc.Call, f: zc.Fault) {
		p.failed = fmt.aprintf("the call faulted: %v", f)
		show()
	}
	zc.call_finish(call)
}

notes :: proc(ch: ^zc.Change, _: rawptr) {
	for i in 1 ..= 3 {
		zc.insert(ch, Note, "plugin", u64(i), {{"note", fmt.tprintf("note %d", i)}, {"n", f64(i)}})
	}
}

durable :: proc(_: rawptr, out: zc.Outcome) {
	if out.ok {
		p.durable = true
	} else {
		p.failed = strings.clone(out.why)
	}
	show()
}

shout :: proc(_: rawptr, call: ^zc.Call, first: []byte) {
	zc.call_send(call, transmute([]byte)strings.to_upper(string(first), context.temp_allocator))
	zc.call_finish(call)
}

show :: proc() {
	if p.failed != "" {
		said := fmt.tprintf("zsp failed: %s", p.failed)
		fmt.eprintln(said)
		ui.set(p.status, said)
		return
	}
	if !(p.durable && p.read != "" && p.asked > 0 && p.called) {
		return
	}
	waited := "did not wait" if p.waited == zc.CANNOT_WAIT else p.waited
	said := fmt.tprintf("zsp: wrote and read %s; asked %d; called %s; fetch %s", p.read, p.asked, string(p.heard[:]), waited)
	fmt.eprintln(said)
	ui.set(p.status, said)
}
