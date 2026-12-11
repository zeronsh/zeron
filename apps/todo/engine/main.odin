package todo_engine

import "base:runtime"
import "core:fmt"
import "core:log"
import "core:os"
import "core:strings"
import "core:time"
import zc "libs:zsp/client"
import "../sdk"
import "../wasm"

TODO_SCOPE :: 1

Watch :: struct {
	engine:  ^Engine,
	plugin:  ^wasm.Plugin,
	columns: int,
}

Inbound :: struct {
	plugin: ^wasm.Plugin,
	call:   u64,
	served: bool,
	bytes:  []byte,
}

Engine :: struct {
	client:  ^zc.Client,
	plugins: []^wasm.Plugin,
	calls:   map[u64]^zc.Call,
	bridge:  wasm.Bridge,
	inbound: [dynamic]Inbound,
}

inbound_clone :: proc(b: []byte) -> []byte {
	out := make([]byte, len(b))
	copy(out, b)
	return out
}

drain :: proc(e: ^Engine) {
	for len(e.inbound) > 0 {
		waiting := e.inbound
		e.inbound = {}
		for in_ in waiting {
			if in_.served {
				wasm.push_call(in_.plugin, in_.call, in_.bytes)
			} else {
				wasm.push_rows(in_.plugin, in_.bytes)
			}
			delete(in_.bytes)
		}
		delete(waiting)
	}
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

rows_encode :: proc(a: ^zc.Answer, columns: int) -> sdk.Writer {
	rows := sdk.Rows {
		status = status_of(a.status),
		total  = u32(a.total),
		rows   = make([]sdk.Row, len(a.rows), context.temp_allocator),
	}
	for row, i in a.rows {
		out := sdk.Row {
			id     = sdk.Id(row.id),
			values = make([]sdk.Value, columns, context.temp_allocator),
		}
		for value, j in row.values {
			if j >= columns {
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
	return w
}

answered :: proc(data: rawptr, a: ^zc.Answer) {
	watch := (^Watch)(data)
	w := rows_encode(a, watch.columns)
	append(&watch.engine.inbound, Inbound{plugin = watch.plugin, bytes = inbound_clone(w.bytes[:])})
}

on_watch :: proc(data: rawptr, p: ^wasm.Plugin, question: []byte) {
	e := (^Engine)(data)
	r := sdk.Reader {
		bytes = question,
	}
	asked := sdk.question_decode(&r)
	if r.bad {
		return
	}
	watch := new(Watch)
	watch^ = {e, p, len(asked.columns)}
	if asking, err := zc.ask(e.client, question_of(asked), answered, watch); asking == nil {
		log.errorf("plugin %s cannot watch: %s", p.name, err)
	}
}

on_serve :: proc(data: rawptr, p: ^wasm.Plugin, method: string) {
	e := (^Engine)(data)
	_, err := zc.serve(e.client, TODO_SCOPE, method, proc(data: rawptr, call: ^zc.Call, first: []byte) {
		p := (^wasm.Plugin)(data)
		e := (^Engine)(p.data)
		e.calls[call.id] = call
		w: sdk.Writer
		w.bytes = make([dynamic]u8, 0, 64, context.temp_allocator)
		sdk.call_encode(&w, {call.method, first})
		append(&e.inbound, Inbound{plugin = p, call = call.id, served = true, bytes = inbound_clone(w.bytes[:])})
	}, p)
	if err != "" {
		log.errorf("plugin %s cannot serve %s: %s", p.name, method, err)
	}
}

Writes :: struct {
	ops: []sdk.Op,
}

on_write :: proc(data: rawptr, p: ^wasm.Plugin, bytes: []byte) {
	e := (^Engine)(data)
	r := sdk.Reader {
		bytes = bytes,
	}
	writes := Writes {
		ops = sdk.ops_decode(&r),
	}
	if r.bad {
		return
	}
	zc.write(e.client, TODO_SCOPE, proc(ch: ^zc.Change, data: rawptr) {
		for op in (^Writes)(data).ops {
			name := fmt.tprintf("c%d", op.slot)
			switch op.kind {
			case .Insert:
				zc.insert(ch, {zc.string_column(name, op.slot)}, op.list, order_now(), {{name, op.text}})
			case .Set_Flag:
				zc.set(ch, zc.Id(op.id), {zc.boolean_column(name, op.slot)}, {{name, op.flag}})
			case .Remove:
				zc.delete_row(ch, zc.Id(op.id))
			}
		}
	}, &writes)
}

order_now :: proc() -> u64 {
	return u64(time.to_unix_nanoseconds(time.now()) / i64(time.Millisecond))
}

on_finish :: proc(data: rawptr, p: ^wasm.Plugin, id: u64) {
	e := (^Engine)(data)
	if call, held := e.calls[id]; held {
		delete_key(&e.calls, id)
		zc.call_finish(call)
	}
}

on_refuse :: proc(data: rawptr, p: ^wasm.Plugin, id: u64) {
	e := (^Engine)(data)
	if call, held := e.calls[id]; held {
		delete_key(&e.calls, id)
		zc.call_cancel(call)
	}
}

on_call :: proc(data: rawptr, p: ^wasm.Plugin, bytes: []byte) {
	e := (^Engine)(data)
	r := sdk.Reader {
		bytes = bytes,
	}
	c := sdk.call_decode(&r)
	if r.bad {
		return
	}
	me := zc.me(e.client)
	if me == nil {
		return
	}
	if call, _ := zc.call(e.client, me.id, TODO_SCOPE, c.method, c.body); call != nil {
		zc.call_finish(call)
	}
}

on_render :: proc(data: rawptr, p: ^wasm.Plugin, doc: []byte) {
}

on_logged :: proc(data: rawptr, p: ^wasm.Plugin, line: string) {
	log.infof("plugin %s: %s", p.name, line)
}

run :: proc(dir, plugins: string) -> int {
	context.logger = {
		lowest_level = .Info,
		procedure    = proc(_: rawptr, level: runtime.Logger_Level, text: string, _: runtime.Logger_Options, _ := #caller_location) {
			fmt.eprintln(text)
		},
	}
	gate := gate_read(dir)
	secret := secret_read(dir, "engine.secret")
	if gate == "" || secret == "" {
		os.write_string(os.stderr, "the node's gate and an engine.secret must be in the directory\n")
		return 1
	}
	e: Engine
	e.client = zc.open_websocket(gate, secret)
	if !zc.wait_ready(e.client, 10 * time.Second) {
		os.write_string(os.stderr, "the node does not answer\n")
		return 1
	}
	e.bridge = {
		data   = &e,
		logged = on_logged,
		watch  = on_watch,
		render = on_render,
		call   = on_call,
		serve  = on_serve,
		write  = on_write,
		finish = on_finish,
		refuse = on_refuse,
	}
	e.plugins = wasm.load_all(plugins, &e.bridge)
	served := 0
	for p in e.plugins {
		p.data = &e
		served += int(wasm.start_service(p))
	}
	log.infof("engine: %d plugin(s), %d with services", len(e.plugins), served)
	for zc.turn(e.client, 100 * time.Millisecond) {
		drain(&e)
		free_all(context.temp_allocator)
	}
	return 0
}
