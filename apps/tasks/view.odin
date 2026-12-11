package tasks

import "core:encoding/endian"
import "core:fmt"
import "core:strings"
import zc "libs:zsp/client"
import ui "libs:zgx"

Task_View :: struct {
	id:    zc.Id,
	key:   u64,
	title: ui.Str,
	done:  ui.Bool,
}

views: map[zc.Id]^Task_View
shown: [dynamic]^Task_View
shown_count: ui.Int
shown_order: ui.Int
done_count: ui.Int
status_text: ui.Str
draft: ui.Str

node: Node

list_key_of :: proc(id: zc.Id) -> u64 {
	id := id
	key, _ := endian.get_u64(id[8:], .Little)
	return key
}

view_of :: proc(id: zc.Id) -> ^Task_View {
	if view, known := views[id]; known {
		return view
	}
	view := new(Task_View)
	view^ = {id = id, key = list_key_of(id), title = ui.state(""), done = ui.state(false)}
	views[id] = view
	return view
}

status_of :: proc(status: zc.Answer_Status, total: int) -> string {
	switch status {
	case .Loading:
		return "Loading"
	case .Indexing:
		return "Indexing"
	case .Stale:
		return fmt.tprintf("%s, not yet confirmed by a full replica", count_of(total))
	case .Denied:
		return "Not admitted to this space yet"
	case .Faulty:
		return "The question was refused"
	case .Ready:
	}
	return count_of(total)
}

count_of :: proc(total: int) -> string {
	return fmt.tprintf("%d %s", total, total == 1 ? "task" : "tasks")
}

show_snapshot :: proc(snapshot: ^Snapshot) {
	ui.post(apply_snapshot, snapshot, snapshot_free)
}

apply_snapshot :: proc(snapshot: ^Snapshot) {
	reordered := len(snapshot.tasks) != len(shown)
	done := 0
	for task, i in snapshot.tasks {
		view := view_of(task.id)
		if ui.get(view.title) != task.title {
			ui.set(view.title, task.title)
		}
		if ui.get(view.done) != task.done {
			ui.set(view.done, task.done)
		}
		if task.done {
			done += 1
		}
		if !reordered && shown[i] != view {
			reordered = true
		}
	}
	if reordered {
		clear(&shown)
		for task in snapshot.tasks {
			append(&shown, views[task.id])
		}
		ui.set(shown_count, len(shown))
		ui.add(shown_order, 1)
	}
	ui.set(done_count, done)
	ui.set(status_text, status_of(snapshot.status, snapshot.total))
}

Failure :: struct {
	why: string,
}

show_failure :: proc(why: string) {
	failure := new(Failure)
	failure.why = strings.clone(why)
	ui.post(apply_failure, failure, proc(f: ^Failure) {delete(f.why); free(f)})
}

apply_failure :: proc(failure: ^Failure) {
	ui.set(status_text, failure.why)
}

submit :: proc(text: string) {
	if title := strings.trim_space(text); len(title) > 0 {
		send(&node, Add_Task{title = strings.clone(title)})
	}
	ui.set(draft, "")
}

add_draft :: proc() {
	submit(ui.get(draft))
}

set_done :: proc(on: bool, view: ^Task_View) {
	send(&node, Set_Done{id = view.id, done = on})
}

remove_task :: proc(view: ^Task_View) {
	send(&node, Remove_Task{id = view.id})
}

task_key :: proc(r: ui.Row) -> u64 {
	_ = ui.get(shown_order)
	return shown[r.index].key
}

task_row :: proc(r: ui.Row) -> ui.Node {
	view := shown[r.index]
	return ui.row({
		ui.w_full(), ui.px(.Space_4), ui.py(.Space_2), ui.gap(.Space_2), ui.items(.Center),
		ui.checkbox({ui.label("Done"), ui.value(view.done), ui.on_change(set_done, view)}),
		ui.text({ui.grow(1), ui.truncate(), ui.color(.Text_Primary), view.title}),
		ui.button({ui.on_click(remove_task, view), ui.tooltip("Remove"), "Remove"}),
	})
}

app :: proc() -> ui.Node {
	shown_count = ui.state(0)
	shown_order = ui.state(0)
	done_count = ui.state(0)
	status_text = ui.state("Loading")
	draft = ui.state("")
	return ui.column({
		ui.w_full(), ui.h_full(), ui.bg(.Background),
		ui.column({
			ui.w_full(), ui.p(.Space_4), ui.gap(.Space_1),
			ui.text({ui.text_size(.XL), ui.color(.Text_Primary), "Tasks"}),
			ui.text({ui.text_size(.SM), ui.color(.Text_Secondary), status_text}),
		}),
		ui.row({
			ui.w_full(), ui.px(.Space_4), ui.gap(.Space_2),
			ui.input({ui.id("new"), draft, ui.label("New task"), ui.placeholder("What needs doing?"), ui.on_submit(submit), ui.grow(1)}),
			ui.button({ui.id("add"), ui.on_click(add_draft), "Add"}),
		}),
		ui.list({count = shown_count, row = task_row, key = task_key, height = 40}, {ui.id("tasks"), ui.w_full(), ui.grow(1)}),
		ui.row({
			ui.w_full(), ui.px(.Space_4), ui.py(.Space_2), ui.color(.Text_Secondary), ui.text_size(.SM),
			ui.text({done_count, " done"}),
		}),
	})
}
