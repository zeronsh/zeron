package todo_plugin

import "core:strings"
import zp "../../plugin"
import "../../sdk"

LIST :: "todos"
TITLE_SLOT :: 16
DONE_SLOT :: 17
TITLE_MOST :: 200

ACT_ADD :: 0
ACT_TOGGLE :: 1
ACT_REMOVE :: 2

Task :: struct {
	id:    sdk.Id,
	title: string,
	done:  bool,
}

Seen :: struct {
	status: sdk.Row_Status,
	tasks:  []Task,
}

seen: Seen

question :: proc() -> sdk.Question {
	columns := make([]sdk.Asked_Column, 2)
	columns[0] = {TITLE_SLOT, .Text}
	columns[1] = {DONE_SLOT, .Flag}
	return {list = LIST, limit = 1000, columns = columns}
}

@(export)
zp_place :: proc "contextless" () -> i32 {
	return 100
}

@(export)
zp_ui :: proc "contextless" () {
	context = zp.enter()
	zp.watch(question())
	d: zp.Doc
	zp.column(&d, gap = 8)
	compose(&d)
	zp.render(&d)
}

@(export)
zp_service :: proc "contextless" () {
	context = zp.enter()
	zp.watch(question())
	zp.serve("todo.add")
	zp.serve("todo.toggle")
	zp.serve("todo.remove")
	zp.serve("todo.clear")
}

@(export)
zp_rows :: proc "contextless" (n: i32) {
	context = zp.enter()
	r := sdk.Reader {
		bytes = zp.inbox(n),
	}
	rows := sdk.rows_decode(&r, 2)
	if r.bad {
		return
	}
	hold := zp.keep()
	tasks := make([]Task, len(rows.rows), hold)
	for row, i in rows.rows {
		title, _ := row.values[0].(string)
		done, _ := row.values[1].(bool)
		tasks[i] = {row.id, strings.clone(title, hold), done}
	}
	seen = {rows.status, tasks}
	d: zp.Doc
	zp.column(&d, gap = 8)
	composer(&d)
	list(&d)
	zp.render(&d)
}

@(export)
zp_event :: proc "contextless" (n: i32) {
	context = zp.enter()
	r := sdk.Reader {
		bytes = zp.inbox(n),
	}
	e := sdk.event_decode(&r)
	if r.bad || len(e.action) == 0 {
		return
	}
	a := sdk.Reader {
		bytes = e.action,
	}
	switch sdk.get_u8(&a) {
	case ACT_ADD:
		title := strings.trim_space(e.text)
		if len(title) > 0 {
			w: sdk.Writer
			sdk.put_str16(&w, title)
			zp.call("todo.add", w.bytes[:])
		}
	case ACT_TOGGLE:
		w: sdk.Writer
		sdk.put_id(&w, sdk.get_id(&a))
		sdk.put_u8(&w, u8(sdk.get_u8(&a) == 0))
		if !a.bad {
			zp.call("todo.toggle", w.bytes[:])
		}
	case ACT_REMOVE:
		w: sdk.Writer
		sdk.put_id(&w, sdk.get_id(&a))
		if !a.bad {
			zp.call("todo.remove", w.bytes[:])
		}
	}
}

@(export)
zp_handle :: proc "contextless" (call: i64, n: i32) {
	context = zp.enter()
	r := sdk.Reader {
		bytes = zp.inbox(n),
	}
	c := sdk.call_decode(&r)
	b := sdk.Reader {
		bytes = c.body,
	}
	switch c.method {
	case "todo.add":
		title := strings.trim_space(sdk.get_str16(&b))
		if b.bad || len(title) == 0 || len(title) > TITLE_MOST {
			zp.refuse(call)
			return
		}
		zp.write({{kind = .Insert, list = LIST, slot = TITLE_SLOT, text = title}})
	case "todo.toggle":
		id := sdk.get_id(&b)
		want := sdk.get_u8(&b) == 1
		if b.bad {
			zp.refuse(call)
			return
		}
		zp.write({{kind = .Set_Flag, id = id, slot = DONE_SLOT, flag = want}})
	case "todo.remove":
		id := sdk.get_id(&b)
		if b.bad {
			zp.refuse(call)
			return
		}
		zp.write({{kind = .Remove, id = id}})
	case "todo.clear":
		ops := make([dynamic]sdk.Op)
		for task in seen.tasks {
			if task.done {
				append(&ops, sdk.Op{kind = .Remove, id = task.id})
			}
		}
		if len(ops) > 0 {
			zp.write(ops[:])
		}
	case:
		zp.refuse(call)
		return
	}
	zp.finish(call)
}

compose :: proc(d: ^zp.Doc) {
	composer(d)
	list(d)
}

composer :: proc(d: ^zp.Doc) {
	zp.row(d, gap = 8)
	zp.field(d, {ACT_ADD}, "What needs doing?", {ACT_ADD})
	zp.button(d, .Primary, "Add", {ACT_ADD})
	zp.close(d)
}

list :: proc(d: ^zp.Doc) {
	switch seen.status {
	case .Loading:
		word(d, "Loading", "Reading this space's tasks")
	case .Denied:
		word(d, "Not admitted yet", "An admin of this space has to admit this device")
	case .Faulty:
		word(d, "Something went wrong", "The space refused the question")
	case .Live:
		if len(seen.tasks) == 0 {
			word(d, "All clear", "Nothing to do. Add a task above.")
			return
		}
		for &task in seen.tasks {
			w: sdk.Writer
			sdk.put_u8(&w, ACT_TOGGLE)
			sdk.put_id(&w, task.id)
			sdk.put_u8(&w, u8(task.done))
			gone: sdk.Writer
			sdk.put_u8(&gone, ACT_REMOVE)
			sdk.put_id(&gone, task.id)
			zp.row(d, gap = 10)
			zp.check(d, task.id[:], task.done, task.title, w.bytes[:])
			zp.text(d, .Item, task.title, struck = task.done)
			zp.spacer(d)
			zp.button(d, .Icon, "×", gone.bytes[:])
			zp.close(d)
		}
	}
}

word :: proc(d: ^zp.Doc, title, body: string) {
	zp.column(d, gap = 4, pad = 24)
	zp.text(d, .Title, title)
	zp.text(d, .Body, body)
	zp.close(d)
}
