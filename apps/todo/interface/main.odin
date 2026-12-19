package interface

import "core:fmt"
import "core:os"
import "core:path/filepath"
import "core:strings"
import "core:sys/linux"
import "core:time"
import host "../../../plugin/host"
import zp "../../../plugin/zsp"
import d "../design"
import engine "../engine"
import protocol "../protocol"
import "../space"
import ui "libs:zgx"
import zc "libs:zsp/client"

USAGE :: "todo <dir> [plugins]: open the space at <dir>, running its node and engine as child processes\n"

Placement :: struct {
	plugin:   string,
	slot:     string,
	priority: int,
}

PLACEMENTS :: [?]Placement{{"todo", "#tasks", 100}, {"stats", "#summary", 900}}
UNPLACED :: Placement{"", "#tasks", 500}

Interface :: struct {
	plugins_dir: string,
	why:         string,
	client:      ^zc.Client,
	link:        ui.Int,
	link_text:   ui.Str,
	failed:      ui.Bool,
	failure:     ui.Str,
	placed:      [dynamic]host.Plugin,
}

it: Interface

setup :: proc(dir, plugins: string) {
	it.plugins_dir = plugins
	it.why = space.give(dir, "interface.secret")
}

placement :: proc(name: string) -> Placement {
	for p in PLACEMENTS {
		if p.plugin == name {
			return p
		}
	}
	return UNPLACED
}

app :: proc() -> ui.Node {
	d.design()
	d.chrome()
	it.link = ui.state(0)
	it.link_text = ui.state("Offline")
	it.failed = ui.state(it.why != "")
	it.failure = ui.state(it.why)
	if it.why == "" {
		it.client = zp.open_given()
		zc.on(it.client, .Status, linked)
		place()
	}
	return ui.column({
		ui.theme(d.metal), ui.w_full(), ui.h_full(), ui.bg(.Background),
		ui.on_cleanup(closed),
		d.title_bar(d.title("Todo"), d.status_pill(it.link, it.link_text)),
		d.pane(ui.column({
			ui.w_full(), ui.grow(1), ui.min_h(0),
			ui.scroll_view({
				ui.w_full(), ui.grow(1),
				ui.column({ui.w_full(), ui.show(it.failed, failure_view), d.slot("tasks")}),
			}),
			d.slot("summary", divided = true),
		})),
	})
}

failure_view :: proc() -> ui.Node {
	return ui.column({
		ui.w_full(), ui.pt(56), ui.gap(4), ui.items(.Center),
		d.title("Couldn't start"),
		d.caption(it.failure),
	})
}

linked :: proc(_: rawptr, c: ^zc.Client) {
	ui.set(it.link, 1 if c.ready else 0)
	ui.set(it.link_text, "Online" if c.ready else "Offline")
}

fail :: proc(why: string) {
	ui.set(it.failure, why)
	ui.set(it.failed, true)
}

place :: proc() {
	if len(it.placed) > 0 {
		return
	}
	for found in space.plugins(it.plugins_dir) {
		plugin := host.load(found.wasm)
		delete(found.wasm)
		if plugin == nil {
			fail(fmt.tprintf("The plugin %s did not load", found.name))
			continue
		}
		if .Ui not_in host.entries(plugin) {
			host.free(plugin)
			continue
		}
		at := placement(found.name)
		if failed := host.contribute(ui.owner(found.name), at.slot, .Append, plugin, at.priority); failed != .None {
			fail(fmt.tprintf("The plugin %s found no place: %v", found.name, failed))
			host.free(plugin)
			continue
		}
		append(&it.placed, plugin)
	}
}

closed :: proc() {
	if it.client != nil {
		zp.destroy(it.client)
		it.client = nil
	}
}

spawn :: proc(role: string, args: ..string) -> (child: os.Process, up: bool) {
	command := make([dynamic]string, context.temp_allocator)
	append(&command, os.args[0], role)
	append(&command, ..args)
	started, err := os.process_start({command = command[:], stdout = os.stdout, stderr = os.stderr})
	return started, err == nil
}

PR_SET_PDEATHSIG :: 1

ends_with_parent :: proc() {
	_ = linux.prctl(PR_SET_PDEATHSIG, uint(linux.Signal.SIGTERM), 0, 0, 0)
}

main :: proc() {
	switch {
	case len(os.args) == 3 && os.args[1] == "--protocol":
		ends_with_parent()
		os.exit(protocol.run(os.args[2]))
	case len(os.args) == 4 && os.args[1] == "--engine":
		ends_with_parent()
		os.exit(engine.run(os.args[2], os.args[3]))
	case len(os.args) == 2 || len(os.args) == 3:
	case:
		os.write_string(os.stderr, USAGE)
		os.exit(2)
	}
	dir := os.args[1]
	plugins := os.args[2] if len(os.args) == 3 else fmt.tprintf("%s/plugins", filepath.dir(os.args[0]))
	if !space.provision(dir) {
		os.write_string(os.stderr, "the app's secrets could not be set up in the directory\n")
		os.exit(1)
	}
	space.forget_gate(dir)
	node, node_up := spawn("--protocol", dir)
	motor, motor_up := spawn("--engine", dir, plugins)
	if !node_up || !motor_up {
		os.write_string(os.stderr, "the node and engine could not be started\n")
		os.exit(1)
	}
	setup(dir, plugins)
	window := ui.Window {
		title      = strings.concatenate({"Todo · ", dir}),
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
