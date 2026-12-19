package plugin_host_test

import "core:fmt"
import "core:os"
import "core:time"
import host "../../host"
import ui "libs:zgx"

failures := 0

check :: proc(ok: bool, what: string, loc := #caller_location) -> bool {
	if !ok {
		failures += 1
		fmt.eprintfln("plugin_host_test: FAILED %v (line %v)", what, loc.line)
	}
	return ok
}

read_plugin :: proc(path: string) -> []u8 {
	wasm, err := os.read_entire_file(path, context.allocator)
	if err != nil {
		fmt.eprintln("plugin_host_test: can't read", path, err)
		os.exit(2)
	}
	return wasm
}

counter_is_contributed_and_clicked :: proc(path: string) {
	wasm := read_plugin(path)
	h := ui.headless()
	ui.mount(h, ui.column({ui.text({"The host"}), ui.column({ui.id("side")})}))

	check(host.load(transmute([]u8)string("not wasm")) == nil, "a module that isn't a plugin loads as nil")

	plugin := host.load(wasm)
	check(plugin != nil, "the counter loads")
	delete(wasm)

	side := ui.owner("side")
	check(host.contribute(side, "#side", .Append, plugin) == .None, "its view is contributed into the current runtime")
	check(ui.has_text(h, "The host"), "the host's own tree stays")
	check(ui.has_text(h, "Welcome to zgx"), "the plugin shows")
	check(ui.has_text(h, "Clicked 0 times"), "the plugin shows its state")

	check(ui.click(h, "Add one"), "its button is clicked")
	check(ui.click(h, "Add one"), "its button is clicked again")
	check(ui.click(h, "Add one"), "and again")
	check(ui.has_text(h, "Clicked 3 times"), "its handler changed its state")
	check(ui.click(h, "Reset"), "its other button is clicked")
	check(ui.has_text(h, "Clicked 0 times"), "and that one's handler ran")

	check(ui.retract(side) == .None, "its view is taken back")
	check(!ui.has_text(h, "Welcome to zgx"), "it's gone")
	check(ui.has_text(h, "The host"), "the host stays")
	host.free(plugin)
	ui.destroy(h)
}

plugin_shows :: proc(path: string, text: string) {
	wasm := read_plugin(path)
	h := ui.headless(480, 640)
	rt := ui.zgx_headless_runtime(ui.Raw_Headless(h))
	ui.mount(h, ui.column({ui.text({"The host"}), ui.column({ui.id("side")})}))
	plugin := host.load(wasm, rt)
	delete(wasm)
	check(plugin != nil, "it loads")
	side := ui.owner("side")
	check(host.contribute(rt, side, "#side", .Append, plugin) == .None, "its view is contributed into the runtime given")
	check(ui.has_text(h, "The host"), "the host's own tree stays")
	check(ui.has_text(h, text), fmt.tprintf("the plugin shows %q", text))
	check(ui.retract(side) == .None, "its view is taken back")
	check(!ui.has_text(h, text), fmt.tprintf("%q is gone with it", text))
	host.free(plugin)
	ui.destroy(h)
}

plugin_reaches :: proc(path: string, text: string) {
	wasm := read_plugin(path)
	h := ui.headless(640, 480)
	rt := ui.zgx_headless_runtime(ui.Raw_Headless(h))
	ui.mount(h, ui.column({ui.text({"The host"}), ui.column({ui.id("side")})}))
	plugin := host.load(wasm, rt)
	delete(wasm)
	check(plugin != nil, "it loads")
	side := ui.owner("side")
	check(host.contribute(rt, side, "#side", .Append, plugin) == .None, "its view is contributed")
	start := time.tick_now()
	for !ui.has_text(h, text) && time.tick_since(start) < 20 * time.Second {
		ui.wait(h, 10)
		time.sleep(2 * time.Millisecond)
	}
	check(ui.has_text(h, text), fmt.tprintf("the plugin comes to show %q", text))
	check(ui.retract(side) == .None, "its view is taken back, and with it its client")
	check(!ui.has_text(h, text), fmt.tprintf("%q is gone with it", text))
	ui.wait(h, 100)
	host.free(plugin)
	ui.destroy(h)
}

a_plugin_with_both_entries_starts_each_only_when_asked :: proc(path: string) {
	wasm := read_plugin(path)
	h := ui.headless()
	rt := ui.zgx_headless_runtime(ui.Raw_Headless(h))
	ui.mount(h, ui.column({ui.column({ui.id("view")}), ui.column({ui.id("again")}), ui.column({ui.id("services")})}))
	plugin := host.load(wasm, rt)
	delete(wasm)
	check(plugin != nil, "it loads")
	check(host.entries(plugin) == {.Ui, .Service}, "it says it has a view and a service")
	view := ui.owner("view")
	check(host.contribute(rt, view, "#view", .Append, plugin) == .None, "its view is contributed")
	check(ui.has_text(h, "ui 1, service started 0"), "loading it and showing its view started no service")
	services := ui.owner("services")
	check(host.start(rt, services, "#services", .Append, plugin) == .None, "its service is started")
	check(!ui.has_text(h, "ui 2"), "starting its service built no view")
	again := ui.owner("again")
	check(host.contribute(rt, again, "#again", .Append, plugin) == .None, "its view is contributed again")
	check(ui.has_text(h, "ui 2, service started 1"), "its service started once")
	check(ui.retract(view) == .None && ui.retract(again) == .None && ui.retract(services) == .None, "all are taken back")
	host.free(plugin)
	ui.destroy(h)
}

a_plugin_with_a_view_only_says_so :: proc(path: string) {
	wasm := read_plugin(path)
	plugin := host.load(wasm, nil)
	delete(wasm)
	check(plugin != nil, "it loads")
	check(host.entries(plugin) == {.Ui}, "it says it has a view only")
	host.free(plugin)
}

plugin_runs_to_the_end :: proc(path: string) {
	wasm := read_plugin(path)
	plugin := host.load(wasm, nil)
	delete(wasm)
	check(plugin != nil, "its main ran to the end and ended with 0")
	host.free(plugin)
}

main :: proc() {
	if len(os.args) < 3 || (os.args[1] == "shows" || os.args[1] == "reaches") != (len(os.args) == 4) {
		fmt.eprintln("usage: plugin_host_test counter <plugin.wasm> | shows <plugin.wasm> <text> | reaches <plugin.wasm> <text> | entries <plugin.wasm> | view-only <plugin.wasm> | runs <plugin.wasm>")
		os.exit(2)
	}
	switch os.args[1] {
	case "counter":
		counter_is_contributed_and_clicked(os.args[2])
	case "shows":
		plugin_shows(os.args[2], os.args[3])
	case "reaches":
		plugin_reaches(os.args[2], os.args[3])
	case "entries":
		a_plugin_with_both_entries_starts_each_only_when_asked(os.args[2])
	case "view-only":
		a_plugin_with_a_view_only_says_so(os.args[2])
	case "runs":
		plugin_runs_to_the_end(os.args[2])
	case:
		fmt.eprintln("plugin_host_test: no check named", os.args[1])
		os.exit(2)
	}
	if failures > 0 {
		os.exit(1)
	}
	fmt.println("plugin_host_test:", os.args[1], os.args[2], "passed")
}
