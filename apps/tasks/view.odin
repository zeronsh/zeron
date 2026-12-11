package tasks

import "core:encoding/endian"
import "core:strings"
import zc "libs:zsp/client"
import ui "libs:zgx"

Task_View :: struct {
	id:    zc.Id,
	key:   u64,
	title: ui.Str,
	done:  ui.Bool,
	mark:  ui.Int,
}

views: map[zc.Id]^Task_View
shown: [dynamic]^Task_View
shown_count: ui.Int
shown_order: ui.Int
open_count: ui.Int
done_count: ui.Int
nothing_shown: ui.Bool
empty_text: ui.Str
link: ui.Int
link_text: ui.Str
draft: ui.Str
device_name: string

node: Node

list_key_of :: proc(id: zc.Id) -> u64 {
	id := id
	key, _ := endian.get_u64(id[8:], .Little)
	return key
}

mark_of :: proc(view: ^Task_View) -> int {
	return int(Mark.Done) if ui.get(view.done) else int(Mark.Open)
}

view_of :: proc(id: zc.Id) -> ^Task_View {
	if view, known := views[id]; known {
		return view
	}
	view := new(Task_View)
	view^ = {id = id, key = list_key_of(id), title = ui.state(""), done = ui.state(false)}
	view.mark = ui.computed(mark_of, view)
	views[id] = view
	return view
}

empty_of :: proc(status: zc.Answer_Status) -> string {
	switch status {
	case .Loading, .Indexing:
		return "Loading tasks"
	case .Denied:
		return "This device isn't admitted to the space yet"
	case .Faulty:
		return "The space refused the question"
	case .Stale, .Ready:
	}
	return "Nothing to do. Add a task above."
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
	ui.set(open_count, len(snapshot.tasks) - done)
	ui.set(done_count, done)
	ui.set(empty_text, empty_of(snapshot.status))
}

show_link :: proc(up: bool) {
	linked := new(bool)
	linked^ = up
	ui.post(apply_link, linked, proc(b: ^bool) {free(b)})
}

apply_link :: proc(up: ^bool) {
	ui.set(link, int(Link.Online) if up^ else int(Link.Offline))
	ui.set(link_text, "Online" if up^ else "Offline")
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
	ui.set(empty_text, failure.why)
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
		ui.w_full(), ui.h_full(), ui.px(.Space_3), ui.gap(.Space_2), ui.items(.Center), ui.rounded(.MD),
		ui.hover({ui.bg(tokens[.Wash])}),
		ui.checkbox({ui.label(view.title), ui.value(view.done), ui.on_change(set_done, view)}),
		ui.text({ui.grow(1), ui.truncate(), ui.variant(mark_style, view.mark), view.title}),
		ui.button({
			ui.variant(button_style, Button.Quiet), ui.w(28), ui.h(28), ui.px(0), ui.text_size(.LG),
			ui.tooltip("Remove"), ui.on_click(remove_task, view), "×",
		}),
	})
}

empty_view :: proc() -> ui.Node {
	return ui.column({
		ui.w_full(), ui.py(.Space_8), ui.items(.Center),
		ui.text({ui.variant(text_style, Text.Body), empty_text}),
	})
}

app :: proc() -> ui.Node {
	design()
	shown_count = ui.state(0)
	shown_order = ui.state(0)
	open_count = ui.state(0)
	done_count = ui.state(0)
	empty_text = ui.state("Loading tasks")
	link = ui.state(int(Link.Offline))
	link_text = ui.state("Offline")
	draft = ui.state("")
	nothing_shown = ui.computed(proc() -> bool {return ui.get(shown_count) == 0})
	return ui.column({
		ui.w_full(), ui.h_full(), ui.bg(tokens[.Canvas]),
		title_bar(
			ui.text({ui.variant(text_style, Text.Title), "Tasks"}),
			ui.row({
				ui.gap(.Space_2), ui.items(.Center),
				ui.div({ui.variant(link_style, link)}),
				ui.text({ui.variant(text_style, Text.Body), link_text}),
			}),
		),
		ui.row({
			ui.w_full(), ui.px(.Space_4), ui.pt(.Space_4), ui.pb(.Space_2), ui.gap(.Space_2), ui.items(.Center),
			ui.input({ui.id("new"), draft, ui.label("New task"), ui.placeholder("What needs doing?"), ui.on_submit(submit), ui.grow(1), ui.h(CONTROL_HEIGHT)}),
			ui.button({ui.id("add"), ui.variant(button_style, Button.Primary), ui.on_click(add_draft), "Add"}),
		}),
		ui.show(nothing_shown, empty_view),
		ui.list({count = shown_count, row = task_row, key = task_key, height = ROW_HEIGHT}, {ui.id("tasks"), ui.w_full(), ui.grow(1), ui.px(.Space_2)}),
		ui.row({
			ui.w_full(), ui.px(.Space_4), ui.py(.Space_3), ui.items(.Center),
			ui.border_sides(1, 0, 0, 0), ui.border_color(tokens[.Line]),
			ui.text({ui.variant(text_style, Text.Caption), open_count, " open · ", done_count, " done"}),
			ui.div({ui.grow(1)}),
			ui.text({ui.variant(text_style, Text.Caption), ui.font(.Mono), device_name}),
		}),
	})
}
