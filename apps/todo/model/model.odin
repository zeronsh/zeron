package todo_model

import "core:time"
import zc "libs:zsp/client"

SCOPE :: 1
LIST :: "todos"
TITLE_MOST :: 200
MOST_SHOWN :: 1000

ADD :: "todo.add"
TOGGLE :: "todo.toggle"
REMOVE :: "todo.remove"
CLEAR :: "todo.clear"

Todo := zc.Table{zc.string_column("title", 16), zc.boolean_column("done", 17)}

ORDER := [1]string{"@list:" + LIST}

Seen :: enum {
	Loading,
	Denied,
	Faulty,
	Live,
}

question :: proc() -> zc.Question {
	return {scope = SCOPE, table = Todo, filter = zc.in_list(LIST), order = ORDER[:], limit = MOST_SHOWN}
}

seen :: proc(status: zc.Answer_Status) -> Seen {
	switch status {
	case .Loading, .Indexing:
		return .Loading
	case .Denied:
		return .Denied
	case .Faulty:
		return .Faulty
	case .Ready, .Stale:
	}
	return .Live
}

title_of :: proc(r: ^zc.Row) -> string {
	title, _ := zc.get(r, Todo, "title").(string)
	return title
}

done_of :: proc(r: ^zc.Row) -> bool {
	done, _ := zc.get(r, Todo, "done").(bool)
	return done
}

key_of :: proc(id: zc.Id) -> u64 {
	halves := transmute([2]u64)id
	return halves[0] ~ halves[1]
}

order_now :: proc() -> u64 {
	return u64(time.to_unix_nanoseconds(time.now()) / i64(time.Millisecond))
}

toggle_body :: proc(id: zc.Id, done: bool) -> []byte {
	id := id
	body := make([]byte, len(id) + 1, context.temp_allocator)
	copy(body, id[:])
	body[len(id)] = 1 if done else 0
	return body
}

toggle_read :: proc(body: []byte) -> (id: zc.Id, done: bool, ok: bool) {
	if len(body) != len(id) + 1 || body[len(id)] > 1 {
		return
	}
	copy(id[:], body)
	return id, body[len(id)] == 1, true
}

id_body :: proc(id: zc.Id) -> []byte {
	id := id
	body := make([]byte, len(id), context.temp_allocator)
	copy(body, id[:])
	return body
}

id_read :: proc(body: []byte) -> (id: zc.Id, ok: bool) {
	if len(body) != len(id) {
		return
	}
	copy(id[:], body)
	return id, true
}

Answered :: proc(data: rawptr, fault: Maybe(zc.Fault))

@(private)
Waiting :: struct {
	answered: Answered,
	data:     rawptr,
}

ask_for :: proc(c: ^zc.Client, method: string, body: []byte = nil, answered: Answered = nil, data: rawptr = nil) -> string {
	me := zc.me(c)
	if me == nil {
		return "This device isn't admitted to the space yet"
	}
	call, why := zc.call(c, me.id, SCOPE, method, body)
	if call == nil {
		return why
	}
	if answered != nil {
		w := new(Waiting)
		w^ = {answered, data}
		call.data = w
		call.on_end = proc(x: rawptr, _: ^zc.Call) {
			w := (^Waiting)(x)
			w.answered(w.data, nil)
			free(w)
		}
		call.on_fault = proc(x: rawptr, _: ^zc.Call, f: zc.Fault) {
			w := (^Waiting)(x)
			w.answered(w.data, f)
			free(w)
		}
	}
	zc.call_finish(call)
	return ""
}

fault_words :: proc(f: zc.Fault) -> string {
	#partial switch f {
	case .Unserved, .Unreachable:
		return "No engine serves the tasks yet: try again in a moment"
	case .Denied:
		return "This device may not change the tasks"
	case .Cancelled:
		return "The engine refused it"
	}
	return "The engine didn't answer"
}
