package interface

import "core:crypto"
import "core:encoding/hex"
import "core:fmt"
import "core:os"
import "core:path/filepath"
import "core:strings"
import "core:thread"
import "core:time"
import ui "libs:zgx"

import engine "../engine"
import protocol "../protocol"

bridge_thread: ^thread.Thread

USAGE :: "todo <dir> [plugins]: open the space at <dir>, running its node and engine as child processes\n"

section_count: ui.Int
section_gens: [dynamic]ui.Int
section_docs: [dynamic][]byte
link: ui.Int
link_text: ui.Str
failed: ui.Bool
failure_text: ui.Str

ui_show_setup :: proc(setup: ^Setup) {
	ui.post(apply_setup, setup, proc(s: ^Setup) {
		delete(s.names)
		free(s)
	})
}

apply_setup :: proc(setup: ^Setup) {
	for _ in setup.names {
		append(&section_gens, ui.state(0))
		append(&section_docs, nil)
	}
	ui.set(section_count, len(setup.names))
}

ui_show_doc :: proc(box: ^Doc_Box) {
	ui.post(apply_doc, box, proc(b: ^Doc_Box) {
		delete(b.bytes)
		free(b)
	})
}

apply_doc :: proc(box: ^Doc_Box) {
	if box.order < 0 || box.order >= len(section_docs) {
		return
	}
	delete(section_docs[box.order])
	section_docs[box.order] = box.bytes
	box.bytes = nil
	ui.add(section_gens[box.order], 1)
}

ui_show_link :: proc(l: ^Link) {
	ui.post(apply_link, l, proc(l: ^Link) {free(l)})
}

apply_link :: proc(l: ^Link) {
	ui.set(link, 1 if l.up else 0)
	ui.set(link_text, "Online" if l.up else "Offline")
}

ui_show_failure :: proc(why: string) {
	box := new(Failure)
	box.why = why
	ui.post(apply_failure, box, proc(f: ^Failure) {free(f)})
}

Failure :: struct {
	why: string,
}

apply_failure :: proc(f: ^Failure) {
	ui.set(failed, true)
	ui.set(failure_text, f.why)
}

section_key :: proc(r: ui.Row) -> u64 {
	return u64(r.index) << 32 | u64(ui.get(section_gens[r.index]))
}

section_view :: proc(r: ui.Row) -> ui.Node {
	body := compose(r.index, section_docs[r.index])
	if r.index == 0 {
		return ui.column({ui.w_full(), ui.shrink(0), ui.p(10), body})
	}
	return ui.column({
		ui.w_full(), ui.shrink(0), ui.p(10),
		ui.border_sides(1, 0, 0, 0), ui.border_color(.Border_Subtle),
		body,
	})
}

failure_view :: proc() -> ui.Node {
	return ui.column({
		ui.w_full(), ui.pt(56), ui.gap(4), ui.items(.Center),
		ui.text({ui.variant(text_style, Text.Title), "Couldn't start"}),
		ui.text({ui.variant(text_style, Text.Caption), failure_text}),
	})
}

app :: proc() -> ui.Node {
	design()
	if bridge_thread == nil {
		bridge_thread = thread.create_and_start_with_poly_data(&bridge, bridge_run)
	}
	section_count = ui.state(0)
	link = ui.state(0)
	link_text = ui.state("Offline")
	failed = ui.state(false)
	failure_text = ui.state("")
	return ui.column({
		ui.theme(metal), ui.w_full(), ui.h_full(), ui.bg(.Background),
		title_bar(ui.text({ui.variant(text_style, Text.Title), "Todo"}), status_pill(link, link_text)),
		pane(ui.scroll_view({
			ui.w_full(), ui.grow(1),
			ui.column({
				ui.w_full(),
				ui.show(failed, failure_view),
				ui.each({count = section_count, row = section_view, key = section_key}),
			}),
		})),
	})
}

secret_make :: proc(path: string) -> (secret: string, made: bool) {
	if data, err := os.read_entire_file(path, context.temp_allocator); err == nil {
		return strings.trim_space(string(data)), true
	}
	raw: [16]byte
	crypto.rand_bytes(raw[:])
	secret = string(hex.encode(raw[:], context.temp_allocator))
	if os.write_entire_file(path, transmute([]byte)secret) != nil {
		return "", false
	}
	return secret, true
}

provision :: proc(dir: string) -> bool {
	at := fmt.tprintf("%s/apps", dir)
	if os.exists(at) {
		return true
	}
	for_engine := secret_make(fmt.tprintf("%s/engine.secret", dir)) or_return
	for_interface := secret_make(fmt.tprintf("%s/interface.secret", dir)) or_return
	apps := fmt.tprintf("%s 1:wc\n%s 1:rc\n", for_engine, for_interface)
	return os.write_entire_file(at, transmute([]byte)apps) == nil
}

spawn :: proc(role: string, args: ..string) -> (child: os.Process, up: bool) {
	command := make([dynamic]string, context.temp_allocator)
	append(&command, os.args[0], role)
	append(&command, ..args)
	started, err := os.process_start({command = command[:], stdout = os.stdout, stderr = os.stderr})
	return started, err == nil
}

main :: proc() {
	switch {
	case len(os.args) == 3 && os.args[1] == "--protocol":
		os.exit(protocol.run(os.args[2]))
	case len(os.args) == 4 && os.args[1] == "--engine":
		os.exit(engine.run(os.args[2], os.args[3]))
	case len(os.args) == 2 || len(os.args) == 3:
	case:
		os.write_string(os.stderr, USAGE)
		os.exit(2)
	}
	dir := os.args[1]
	plugins := os.args[2] if len(os.args) == 3 else fmt.tprintf("%s/plugins", filepath.dir(os.args[0]))
	if !provision(dir) {
		os.write_string(os.stderr, "the app's secrets could not be set up in the directory\n")
		os.exit(1)
	}
	node, node_up := spawn("--protocol", dir)
	motor, motor_up := spawn("--engine", dir, plugins)
	if !node_up || !motor_up {
		os.write_string(os.stderr, "the node and engine could not be started\n")
		os.exit(1)
	}
	bridge = {
		dir         = dir,
		plugins_dir = plugins,
	}
	window := ui.Window {
		title      = fmt.tprintf("Todo · %s", dir),
		width      = 440,
		height     = 600,
		min_width  = 340,
		min_height = 360,
		titlebar   = .Inset,
	}
	ui.run(window, app)
	_ = os.process_kill(motor)
	_ = os.process_kill(node)
	_, _ = os.process_wait(motor, time.Second)
	_, _ = os.process_wait(node, time.Second)
	os.exit(0)
}
