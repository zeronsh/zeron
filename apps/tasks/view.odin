package tasks

import "core:encoding/endian"
import "core:strings"
import zc "libs:zsp/client"
import ui "libs:zgx"

Task_View :: struct {
	id:    zc.Id,
	key:   u64,
	title: ui.Str,
	done:    ui.Bool,
	present: ui.Bool,
	timer:   ui.Timer,
}

views: map[zc.Id]^Task_View
shown: [dynamic]^Task_View
shown_count: ui.Int
shown_order: ui.Int
open_count: ui.Int
done_count: ui.Int
progress: ui.Num
progress_width: ui.Num
nothing_shown: ui.Bool
draft_empty: ui.Bool
empty_title: ui.Str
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

view_of :: proc(id: zc.Id) -> ^Task_View {
	if view, known := views[id]; known {
		return view
	}
	view := new(Task_View)
	view^ = {id = id, key = list_key_of(id), title = ui.state(""), done = ui.state(false), present = ui.state(false)}
	view.timer = ui.after(ARRIVE_MS, arrive, view)
	views[id] = view
	return view
}

empty_of :: proc(status: zc.Answer_Status) -> (title, text: string) {
	switch status {
	case .Loading, .Indexing:
		return "Loading", "Reading this space's tasks"
	case .Denied:
		return "Not admitted yet", "An admin of this space has to admit this device"
	case .Faulty:
		return "Something went wrong", "The space refused the question"
	case .Stale, .Ready:
	}
	return "All clear", "Nothing to do. Add a task above."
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
	ui.set(progress, f64(done) / f64(max(len(snapshot.tasks), 1)))
	title, text := empty_of(snapshot.status)
	ui.set(empty_title, title)
	ui.set(empty_text, text)
}

show_link :: proc(up: bool) {
	linked := new(bool)
	linked^ = up
	ui.post(apply_link, linked, proc(b: ^bool) {free(b)})
}

apply_link :: proc(up: ^bool) {
	ui.set(link, 1 if up^ else 0)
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
	ui.set(empty_title, "Couldn't start")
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

toggle_done :: proc(view: ^Task_View) {
	send(&node, Set_Done{id = view.id, done = !ui.get(view.done)})
}

arrive :: proc(view: ^Task_View) {
	ui.set(view.present, true)
}

remove_task :: proc(view: ^Task_View) {
	ui.set(view.present, false)
	ui.stop(view.timer)
	view.timer = ui.after(MOTION, depart, view)
}

depart :: proc(view: ^Task_View) {
	send(&node, Remove_Task{id = view.id})
}

task_key :: proc(r: ui.Row) -> u64 {
	_ = ui.get(shown_order)
	return shown[r.index].key
}

task_row :: proc(r: ui.Row) -> ui.Node {
	view := shown[r.index]
	return appear(view.present, ROW_HEIGHT, ui.row({
		ui.w_full(), ui.h(ROW_HEIGHT), ui.shrink(0), ui.px(.Space_3), ui.gap(.Space_3), ui.items(.Center), ui.rounded(.MD),
		ui.hover({ui.bg(tokens[.Wash])}),
		check(view.done, view.title, ui.on_click(toggle_done, view)),
		struck(view.title, view.done),
		ui.button({ui.variant(button_style, Button.Icon), ui.aria_label("Remove"), ui.tooltip("Remove"), ui.on_click(remove_task, view), "×"}),
	}))
}

empty_view :: proc() -> ui.Node {
	return ui.column({
		ui.w_full(), ui.pt(64), ui.gap(.Space_2), ui.items(.Center),
		ui.row({
			ui.w(44), ui.h(44), ui.mb(.Space_2), ui.rounded(.Full), ui.items(.Center), ui.justify(.Center),
			ui.bg(tokens[.Wash]), ui.border(1), ui.border_color(tokens[.Field_Line]),
			ui.text({"✓", ui.text_size(.XL), ui.color(tokens[.Ink_Faint])}),
		}),
		ui.text({ui.variant(text_style, Text.Title), empty_title}),
		ui.text({ui.variant(text_style, Text.Body), empty_text}),
	})
}

app :: proc() -> ui.Node {
	design()
	shown_count = ui.state(0)
	shown_order = ui.state(0)
	open_count = ui.state(0)
	done_count = ui.state(0)
	progress = ui.state(f64(0))
	empty_title = ui.state("Loading")
	empty_text = ui.state("Reading this space's tasks")
	link = ui.state(0)
	link_text = ui.state("Offline")
	draft = ui.state("")
	nothing_shown = ui.computed(proc() -> bool {return ui.get(shown_count) == 0})
	progress_width = ui.computed(proc() -> f64 {
		width, _ := ui.window_size()
		return f64(ui.get(width)) * ui.get(progress)
	})
	draft_empty = ui.computed(proc() -> bool {return len(strings.trim_space(ui.get(draft))) == 0})
	return ui.column({
		ui.w_full(), ui.h_full(), ui.bg(tokens[.Canvas]),
		title_bar(ui.text({ui.variant(text_style, Text.Title), "Tasks"}), status_pill(link, link_text)),
		ui.row({
			ui.w_full(), ui.px(.Space_4), ui.pt(.Space_4), ui.pb(.Space_3), ui.gap(.Space_2), ui.items(.Center), ui.shrink(0),
			field(draft, "New task", "What needs doing?", submit),
			ui.button({ui.variant(button_style, Button.Primary), ui.disabled(draft_empty), ui.on_click(add_draft), "Add"}),
		}),
		ui.scroll_view({
			ui.w_full(), ui.grow(1),
			ui.column({
				ui.w_full(), ui.px(.Space_2), ui.pb(.Space_3),
				ui.show(nothing_shown, empty_view),
				ui.each({count = shown_count, row = task_row, key = task_key}),
			}),
		}),
		meter(progress_width),
		ui.row({
			ui.w_full(), ui.h(36), ui.px(.Space_4), ui.items(.Center), ui.shrink(0),
			ui.text({ui.variant(text_style, Text.Caption), open_count, " open · ", done_count, " done"}),
			ui.div({ui.grow(1)}),
			ui.text({ui.variant(text_style, Text.Caption), ui.font(.Mono), device_name}),
		}),
	})
}
