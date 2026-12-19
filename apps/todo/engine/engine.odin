package todo_engine

import "base:runtime"
import "core:fmt"
import "core:time"
import host "../../../plugin/host"
import "../space"
import ui "libs:zgx"

PUMP_MS :: #config(TODO_ENGINE_PUMP_MS, 20)
PUMP :: PUMP_MS * time.Millisecond

run :: proc(dir, plugins: string) -> int {
	context.logger = {
		lowest_level = .Info,
		procedure    = proc(_: rawptr, _: runtime.Logger_Level, text: string, _: runtime.Logger_Options, _ := #caller_location) {
			fmt.eprintln(text)
		},
	}
	if why := space.give(dir, "engine.secret"); why != "" {
		fmt.eprintln("engine:", why)
		return 1
	}
	h := ui.headless(320, 240)
	rt := ui.zgx_headless_runtime(ui.Raw_Headless(h))
	ui.mount(h, ui.column({ui.id("services")}))
	services := ui.owner("services")
	started := 0
	for found in space.plugins(plugins) {
		plugin := host.load(found.wasm, rt)
		delete(found.wasm)
		if plugin == nil {
			fmt.eprintfln("engine: %s did not load", found.name)
			continue
		}
		if .Service not_in host.entries(plugin) {
			host.free(plugin)
			continue
		}
		if failed := host.start(rt, services, "#services", .Append, plugin); failed != .None {
			fmt.eprintfln("engine: %s's service did not start: %v", found.name, failed)
			host.free(plugin)
			continue
		}
		started += 1
	}
	fmt.eprintfln("engine: %d service(s) started", started)
	pump(h)
	return 0
}

pump :: proc(h: ui.Headless) {
	last := time.tick_now()
	for {
		time.sleep(PUMP)
		now := time.tick_now()
		ui.wait(h, time.duration_milliseconds(time.tick_diff(last, now)))
		last = now
		free_all(context.temp_allocator)
	}
}
