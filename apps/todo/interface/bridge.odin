package interface

import "core:fmt"
import "core:log"
import "core:os"
import "core:strings"
import "core:sync"
import "core:time"
import "libs:odinlibs/nbio"
import zc "libs:zsp/client"
import "../sdk"
import "../wasm"

TODO_SCOPE :: 1

Out_Event :: struct {
	order:  int,
	action: []byte,
	text:   string,
}

Watch :: struct {
	bridge:  ^Bridge,
	plugin:  ^wasm.Plugin,
	columns: int,
}

Bridge :: struct {
	dir:         string,
	plugins_dir: string,
	client:      ^zc.Client,
	plugins:     []^wasm.Plugin,
	table:       wasm.Bridge,
	mutex:       sync.Mutex,
	loop:        ^nbio.Event_Loop,
	queue:       [dynamic]Out_Event,
	inbound:     [dynamic]Inbound,
	was_ready:   bool,
}

Inbound :: struct {
	plugin: ^wasm.Plugin,
	bytes:  []byte,
}

drain :: proc(b: ^Bridge) {
	for len(b.inbound) > 0 {
		waiting := b.inbound
		b.inbound = {}
		for in_ in waiting {
			wasm.push_rows(in_.plugin, in_.bytes)
			delete(in_.bytes)
		}
		delete(waiting)
	}
}

bridge: Bridge

Doc_Box :: struct {
	order: int,
	bytes: []byte,
}

Setup :: struct {
	names: []string,
}

Link :: struct {
	up: bool,
}

send_event :: proc(order: int, action: []byte, text: string) {
	sync.mutex_lock(&bridge.mutex)
	append(&bridge.queue, Out_Event{order, slice_clone(action), strings.clone(text)})
	loop := bridge.loop
	sync.mutex_unlock(&bridge.mutex)
	if loop != nil {
		nbio.wake_up(loop)
	}
}

slice_clone :: proc(b: []byte) -> []byte {
	out := make([]byte, len(b))
	copy(out, b)
	return out
}

gate_read :: proc(dir: string) -> string {
	for _ in 0 ..< 100 {
		if bytes, err := os.read_entire_file(fmt.tprintf("%s/gate", dir), context.allocator); err == nil {
			return strings.trim_prefix(strings.trim_space(string(bytes)), "ws://")
		}
		time.sleep(100 * time.Millisecond)
	}
	return ""
}

secret_read :: proc(dir, name: string) -> string {
	bytes, err := os.read_entire_file(fmt.tprintf("%s/%s", dir, name), context.allocator)
	if err != nil {
		return ""
	}
	return strings.trim_space(string(bytes))
}

question_of :: proc(asked: sdk.Question) -> zc.Question {
	columns := make([]zc.Column, len(asked.columns))
	for c, i in asked.columns {
		name := fmt.aprintf("c%d", c.slot)
		switch c.kind {
		case .Text:
			columns[i] = zc.string_column(name, c.slot)
		case .Flag:
			columns[i] = zc.boolean_column(name, c.slot)
		}
	}
	order := make([]string, 1)
	order[0] = fmt.aprintf("@list:%s", asked.list)
	return {
		scope  = TODO_SCOPE,
		table  = columns,
		filter = zc.in_list(strings.clone(asked.list)),
		order  = order,
		limit  = int(asked.limit),
	}
}

status_of :: proc(status: zc.Answer_Status) -> sdk.Row_Status {
	switch status {
	case .Loading, .Indexing:
		return .Loading
	case .Denied:
		return .Denied
	case .Faulty:
		return .Faulty
	case .Stale, .Ready:
	}
	return .Live
}

answered :: proc(data: rawptr, a: ^zc.Answer) {
	watch := (^Watch)(data)
	rows := sdk.Rows {
		status = status_of(a.status),
		total  = u32(a.total),
		rows   = make([]sdk.Row, len(a.rows), context.temp_allocator),
	}
	for row, i in a.rows {
		out := sdk.Row {
			id     = sdk.Id(row.id),
			values = make([]sdk.Value, watch.columns, context.temp_allocator),
		}
		for value, j in row.values {
			if j >= watch.columns {
				break
			}
			#partial switch v in value {
			case string:
				out.values[j] = v
			case bool:
				out.values[j] = v
			}
		}
		rows.rows[i] = out
	}
	w: sdk.Writer
	w.bytes = make([dynamic]u8, 0, 64, context.temp_allocator)
	sdk.rows_encode(&w, rows)
	append(&watch.bridge.inbound, Inbound{watch.plugin, slice_clone(w.bytes[:])})
}

on_watch :: proc(data: rawptr, p: ^wasm.Plugin, question: []byte) {
	b := (^Bridge)(data)
	r := sdk.Reader {
		bytes = question,
	}
	asked := sdk.question_decode(&r)
	if r.bad {
		return
	}
	watch := new(Watch)
	watch^ = {b, p, len(asked.columns)}
	if asking, err := zc.ask(b.client, question_of(asked), answered, watch); asking == nil {
		log.errorf("plugin %s cannot watch: %s", p.name, err)
	}
}

on_render :: proc(data: rawptr, p: ^wasm.Plugin, doc: []byte) {
	box := new(Doc_Box)
	box^ = {p.order, slice_clone(doc)}
	ui_show_doc(box)
}

on_call :: proc(data: rawptr, p: ^wasm.Plugin, bytes: []byte) {
	b := (^Bridge)(data)
	r := sdk.Reader {
		bytes = bytes,
	}
	c := sdk.call_decode(&r)
	if r.bad {
		return
	}
	me := zc.me(b.client)
	if me == nil {
		return
	}
	if call, _ := zc.call(b.client, me.id, TODO_SCOPE, c.method, c.body); call != nil {
		call.on_fault = proc(data: rawptr, call: ^zc.Call, fault: zc.Fault) {
			log.errorf("a call to %s failed: %v", call.method, fault)
		}
		zc.call_finish(call)
	}
}

on_serve :: proc(data: rawptr, p: ^wasm.Plugin, method: string) {
	log.errorf("plugin %s wants to serve %s in the interface: services belong to the engine", p.name, method)
}

on_write :: proc(data: rawptr, p: ^wasm.Plugin, ops: []byte) {
	log.errorf("plugin %s wants to write from its ui: writes belong to the engine", p.name)
}

on_finish :: proc(data: rawptr, p: ^wasm.Plugin, call: u64) {
}

on_refuse :: proc(data: rawptr, p: ^wasm.Plugin, call: u64) {
}

on_logged :: proc(data: rawptr, p: ^wasm.Plugin, line: string) {
	log.infof("plugin %s: %s", p.name, line)
}

bridge_run :: proc(b: ^Bridge) {
	context.logger = {
		lowest_level = .Info,
		procedure    = proc(_: rawptr, level: log.Level, text: string, _: log.Options, _ := #caller_location) {
			fmt.eprintln(text)
		},
	}
	gate := gate_read(b.dir)
	secret := secret_read(b.dir, "interface.secret")
	if gate == "" || secret == "" {
		ui_show_failure("the node's gate and an interface.secret must be in the directory")
		return
	}
	nbio.acquire_thread_event_loop()
	b.client = zc.open_websocket(gate, secret)
	if !zc.wait_ready(b.client, 10 * time.Second) {
		ui_show_failure("the node does not answer")
		return
	}
	sync.mutex_lock(&b.mutex)
	b.loop = nbio.current_thread_event_loop()
	sync.mutex_unlock(&b.mutex)
	b.table = {
		data   = b,
		logged = on_logged,
		watch  = on_watch,
		render = on_render,
		call   = on_call,
		serve  = on_serve,
		write  = on_write,
		finish = on_finish,
		refuse = on_refuse,
	}
	b.plugins = wasm.load_all(b.plugins_dir, &b.table)
	setup := new(Setup)
	setup.names = make([]string, len(b.plugins))
	for p, i in b.plugins {
		setup.names[i] = p.name
	}
	ui_show_setup(setup)
	for p in b.plugins {
		p.data = b
		wasm.start_ui(p)
	}
	for zc.turn(b.client, 500 * time.Millisecond) {
		drain(b)
		sync.mutex_lock(&b.mutex)
		waiting := b.queue
		b.queue = {}
		sync.mutex_unlock(&b.mutex)
		for event in waiting {
			if event.order >= 0 && event.order < len(b.plugins) {
				w: sdk.Writer
				w.bytes = make([dynamic]u8, 0, 64, context.temp_allocator)
				sdk.event_encode(&w, {event.action, event.text})
				wasm.push_event(b.plugins[event.order], w.bytes[:])
			}
			delete(event.action)
			delete(event.text)
		}
		delete(waiting)
		drain(b)
		if b.client.ready != b.was_ready {
			b.was_ready = b.client.ready
			link := new(Link)
			link.up = b.was_ready
			ui_show_link(link)
		}
		free_all(context.temp_allocator)
	}
}
