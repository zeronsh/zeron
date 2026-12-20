package plugin_host

import ui "libs:zgx"

HOST_LIB :: #config(ZERON_PLUGIN_HOST_LIB, "../../target/release/libzeron_plugin_host.a")

when ODIN_OS == .Linux {
	foreign import host_lib {
		HOST_LIB,
		"system:gcc_s",
		"system:util",
		"system:rt",
		"system:pthread",
		"system:m",
		"system:dl",
		"system:c",
	}
} else when ODIN_OS == .Darwin {
	foreign import host_lib {
		HOST_LIB,
		"system:iconv",
		"system:System",
		"system:c",
		"system:m",
	}
} else {
	#panic("plugin/host: add this platform's native libraries from `cargo rustc --release -p zeron-plugin-host -- --print native-static-libs`")
}

Plugin :: distinct rawptr

Entry :: enum u32 {
	Ui,
	Service,
}

Entries :: bit_set[Entry;u32]

@(default_calling_convention = "c")
foreign host_lib {
	zeron_plugin_load :: proc(runtime: ui.Raw_Runtime, wasm: [^]u8, len: uint) -> Plugin ---
	zeron_plugin_view :: proc(plugin: Plugin) -> ui.Raw_View ---
	zeron_plugin_service :: proc(plugin: Plugin) -> ui.Raw_View ---
	zeron_plugin_entries :: proc(plugin: Plugin) -> u32 ---
	zeron_plugin_free :: proc(plugin: Plugin) ---
}

load :: proc {
	load_into_current_runtime,
	load_into,
}

load_into_current_runtime :: proc(wasm: []u8) -> Plugin {
	return load_into(wasm, ui.raw_runtime())
}

load_into :: proc(wasm: []u8, rt: ui.Raw_Runtime) -> Plugin {
	return zeron_plugin_load(rt, raw_data(wasm), uint(len(wasm)))
}

view :: proc(plugin: Plugin) -> ui.Raw_View {
	return zeron_plugin_view(plugin)
}

entries :: proc(plugin: Plugin) -> Entries {
	return transmute(Entries)zeron_plugin_entries(plugin)
}

service :: proc(plugin: Plugin) -> ui.Raw_View {
	return zeron_plugin_service(plugin)
}

free :: proc(plugin: Plugin) {
	zeron_plugin_free(plugin)
}

contribute :: proc {
	contribute_to_current_runtime,
	contribute_to,
}

contribute_to_current_runtime :: proc(o: ui.Owner, target: string, place: ui.Place, plugin: Plugin, priority := 0) -> ui.Compose_Error {
	return contribute_to(ui.raw_runtime(), o, target, place, plugin, priority)
}

contribute_to :: proc(rt: ui.Raw_Runtime, o: ui.Owner, target: string, place: ui.Place, plugin: Plugin, priority := 0) -> ui.Compose_Error {
	return ui.Compose_Error(
		ui.zgx_contribute(rt, u64(o), raw_data(target), uint(len(target)), u32(place), i32(priority), plugin_view, rawptr(plugin), nil, nil),
	)
}

start :: proc {
	start_in_current_runtime,
	start_in,
}

start_in_current_runtime :: proc(o: ui.Owner, target: string, place: ui.Place, plugin: Plugin, priority := 0) -> ui.Compose_Error {
	return start_in(ui.raw_runtime(), o, target, place, plugin, priority)
}

start_in :: proc(rt: ui.Raw_Runtime, o: ui.Owner, target: string, place: ui.Place, plugin: Plugin, priority := 0) -> ui.Compose_Error {
	return ui.Compose_Error(
		ui.zgx_contribute(rt, u64(o), raw_data(target), uint(len(target)), u32(place), i32(priority), plugin_service, rawptr(plugin), nil, nil),
	)
}

@(private)
plugin_view :: proc "c" (data, _: rawptr) -> ui.Raw_View {
	return zeron_plugin_view(Plugin(data))
}

@(private)
plugin_service :: proc "c" (data, _: rawptr) -> ui.Raw_View {
	return zeron_plugin_service(Plugin(data))
}
