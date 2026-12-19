package todo_plugin

import "core:fmt"
import "core:strings"
import guest "../../../../plugin/guest"
import zp "../../../../plugin/zsp"
import d "../../design"
import m "../../model"
import ui "libs:zgx"
import zc "libs:zsp/client"

main :: proc() {
	guest.ui(view)
	guest.service(serve)
}

Entry :: struct {
	id:    zc.Id,
	title: ui.Str,
	done:  ui.Bool,
	shown: u64,
}

View :: struct {
	client: ^zc.Client,
	asking: ^zc.Asking,
	draft:  ui.Str,
	seen:   ui.Int,
	why:    ui.Str,
	failed: ui.Bool,
	empty:  ui.Bool,
	items:  ui.Items,
	rows:   map[u64]^Entry,
	shown:  u64,
}

v: View

view :: proc() -> ui.Node {
	d.design()
	v.draft = ui.state("")
	v.seen = ui.state(int(m.Seen.Loading))
	v.why = ui.state("")
	v.failed = ui.state(false)
	v.empty = ui.state(true)
	v.items = ui.items_of()
	v.client = zp.open_given()
	why: string
	if v.asking, why = zc.ask(v.client, m.question(), answered); v.asking == nil {
		fail(why)
	}
	return ui.column({
		ui.w_full(), ui.gap(8), ui.shrink(0),
		ui.on_cleanup(closed),
		ui.row({
			ui.w_full(), ui.items(.Center), ui.gap(8), ui.shrink(0),
			d.field(v.draft, "What needs doing?", ui.on_submit(submitted)),
			d.primary_button("Add", ui.on_click(added)),
		}),
		ui.show(v.failed, proc() -> ui.Node {return d.caption(v.why)}),
		ui.switch_view(v.seen, listed),
	})
}

listed :: proc(seen: int) -> ui.Node {
	switch m.Seen(seen) {
	case .Loading:
		return d.word("Loading", "Reading this space's tasks")
	case .Denied:
		return d.word("Not admitted yet", "An admin of this space has to admit this device")
	case .Faulty:
		return d.word("Something went wrong", "The space refused the question")
	case .Live:
	}
	return ui.column({
		ui.w_full(), ui.shrink(0),
		ui.show(v.empty, proc() -> ui.Node {
			return d.word("All clear", "Nothing to do. Add a task above.")
		}),
		ui.each({items = v.items, row = todo_row}, {ui.w_full(), ui.gap(2)}),
	})
}

todo_row :: proc(r: ui.Row) -> ui.Node {
	e, known := v.rows[r.key]
	if !known {
		return ui.div({})
	}
	title := ui.get(e.title)
	return ui.row({
		ui.w_full(), ui.h(d.CONTROL_HEIGHT), ui.items(.Center), ui.gap(10), ui.shrink(0),
		d.check_box(e.done, title, ui.on_click(toggled, e)),
		d.struck_text(e.title, e.done, ui.on_click(toggled, e)),
		ui.div({ui.grow(1)}),
		d.icon_button(fmt.tprintf("Remove %s", title), "×", ui.on_click(removed, e)),
	})
}

answered :: proc(_: rawptr, a: ^zc.Answer) {
	seen := m.seen(a.status)
	if seen != .Live {
		ui.set(v.seen, int(seen))
		return
	}
	v.shown += 1
	keys := make([]u64, len(a.rows), context.temp_allocator)
	for r, i in a.rows {
		key := m.key_of(r.id)
		keys[i] = key
		title, done := m.title_of(r), m.done_of(r)
		e, known := v.rows[key]
		if !known {
			e = new(Entry)
			e^ = {id = r.id, title = ui.state(title), done = ui.state(done)}
			v.rows[key] = e
		} else {
			if ui.get(e.title) != title {ui.set(e.title, title)}
			if ui.get(e.done) != done {ui.set(e.done, done)}
		}
		e.shown = v.shown
	}
	ui.replace_items(v.items, keys)
	ui.set(v.empty, len(keys) == 0)
	gone := make([dynamic]u64, context.temp_allocator)
	for key, e in v.rows {
		if e.shown != v.shown {
			append(&gone, key)
		}
	}
	for key in gone {
		e := v.rows[key]
		delete_key(&v.rows, key)
		ui.release_state(e.title)
		ui.release_state(e.done)
		free(e)
	}
	ui.set(v.seen, int(seen))
}

submitted :: proc(text: string) {
	add(text)
}

added :: proc() {
	add(ui.get(v.draft))
}

add :: proc(text: string) {
	title := strings.trim_space(text)
	if len(title) == 0 {
		return
	}
	if len(title) > m.TITLE_MOST {
		fail(fmt.tprintf("A task is %d characters at most", m.TITLE_MOST))
		return
	}
	kept := new_clone(strings.clone(title))
	if !said(m.ask_for(v.client, m.ADD, transmute([]byte)title, add_answered, kept)) {
		delete(kept^)
		free(kept)
		return
	}
	ui.set(v.draft, "")
}

add_answered :: proc(data: rawptr, fault: Maybe(zc.Fault)) {
	kept := (^string)(data)
	if f, faulted := fault.?; faulted && v.client != nil {
		if ui.get(v.draft) == "" {
			ui.set(v.draft, kept^)
		}
		fail(m.fault_words(f))
	}
	delete(kept^)
	free(kept)
}

toggled :: proc(e: ^Entry) {
	said(m.ask_for(v.client, m.TOGGLE, m.toggle_body(e.id, !ui.get(e.done)), answered_call))
}

removed :: proc(e: ^Entry) {
	said(m.ask_for(v.client, m.REMOVE, m.id_body(e.id), answered_call))
}

answered_call :: proc(_: rawptr, fault: Maybe(zc.Fault)) {
	if f, faulted := fault.?; faulted && v.client != nil {
		fail(m.fault_words(f))
	}
}

said :: proc(why: string) -> bool {
	if why != "" {
		fail(why)
		return false
	}
	ui.set(v.failed, false)
	return true
}

fail :: proc(why: string) {
	ui.set(v.why, why)
	ui.set(v.failed, true)
}

closed :: proc() {
	zp.destroy(v.client)
	v.client, v.asking = nil, nil
	for _, e in v.rows {
		ui.release_state(e.title)
		ui.release_state(e.done)
		free(e)
	}
	clear(&v.rows)
}

Service :: struct {
	client: ^zc.Client,
	done:   [dynamic]zc.Id,
}

s: Service

serve :: proc() {
	s.client = zp.open_given()
	if asking, why := zc.ask(s.client, m.question(), tracked); asking == nil {
		fmt.eprintln("todo: cannot follow the tasks:", why)
	}
	methods := [?]struct {
		name:    string,
		handler: proc(data: rawptr, call: ^zc.Call, first: []byte),
	}{{m.ADD, serve_add}, {m.TOGGLE, serve_toggle}, {m.REMOVE, serve_remove}, {m.CLEAR, serve_clear}}
	for method in methods {
		if _, why := zc.serve(s.client, m.SCOPE, method.name, method.handler); why != "" {
			fmt.eprintfln("todo: cannot serve %s: %s", method.name, why)
		}
	}
}

tracked :: proc(_: rawptr, a: ^zc.Answer) {
	if m.seen(a.status) != .Live {
		return
	}
	clear(&s.done)
	for r in a.rows {
		if m.done_of(r) {
			append(&s.done, r.id)
		}
	}
}

serve_add :: proc(_: rawptr, call: ^zc.Call, first: []byte) {
	title := strings.trim_space(string(first))
	if len(title) == 0 || len(title) > m.TITLE_MOST {
		zc.call_cancel(call)
		return
	}
	answer(call, zc.write(s.client, m.SCOPE, proc(ch: ^zc.Change, data: rawptr) {
		zc.insert(ch, m.Todo, m.LIST, m.order_now(), {{"title", (^string)(data)^}, {"done", false}})
	}, &title))
}

serve_toggle :: proc(_: rawptr, call: ^zc.Call, first: []byte) {
	Toggle :: struct {
		id:   zc.Id,
		done: bool,
	}
	t: Toggle
	ok: bool
	if t.id, t.done, ok = m.toggle_read(first); !ok {
		zc.call_cancel(call)
		return
	}
	answer(call, zc.write(s.client, m.SCOPE, proc(ch: ^zc.Change, data: rawptr) {
		t := (^Toggle)(data)
		zc.set(ch, t.id, m.Todo, {{"done", t.done}})
	}, &t))
}

serve_remove :: proc(_: rawptr, call: ^zc.Call, first: []byte) {
	id, ok := m.id_read(first)
	if !ok {
		zc.call_cancel(call)
		return
	}
	answer(call, zc.write(s.client, m.SCOPE, proc(ch: ^zc.Change, data: rawptr) {
		zc.delete_row(ch, (^zc.Id)(data)^)
	}, &id))
}

serve_clear :: proc(_: rawptr, call: ^zc.Call, _: []byte) {
	if len(s.done) == 0 {
		zc.call_finish(call)
		return
	}
	answer(call, zc.write(s.client, m.SCOPE, proc(ch: ^zc.Change, _: rawptr) {
		for id in s.done {
			zc.delete_row(ch, id)
		}
	}))
}

answer :: proc(call: ^zc.Call, wrote: bool, why: string) {
	if !wrote {
		fmt.eprintfln("todo: %s refused: %s", call.method, why)
		zc.call_cancel(call)
		return
	}
	zc.call_finish(call)
}
