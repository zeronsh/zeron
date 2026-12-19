package plugin_host_test

import "core:fmt"
import "core:os"
import host "../../host"
import ui "libs:zgx"

failures := 0

check :: proc(ok: bool, what: string, loc := #caller_location) {
	if !ok {
		failures += 1
		fmt.eprintfln("plugin_host_test: FAILED %v (line %v)", what, loc.line)
	}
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

plugin_runs_to_the_end :: proc(path: string) {
	wasm := read_plugin(path)
	plugin := host.load(wasm, nil)
	delete(wasm)
	check(plugin != nil, "its main ran to the end and ended with 0")
	host.free(plugin)
}

main :: proc() {
	if len(os.args) < 3 || (os.args[1] == "shows") != (len(os.args) == 4) {
		fmt.eprintln("usage: plugin_host_test counter <plugin.wasm> | shows <plugin.wasm> <text> | runs <plugin.wasm>")
		os.exit(2)
	}
	switch os.args[1] {
	case "counter":
		counter_is_contributed_and_clicked(os.args[2])
	case "shows":
		plugin_shows(os.args[2], os.args[3])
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
