package tasks

import "core:encoding/hex"
import "core:fmt"
import "core:os"
import "core:thread"
import "libs:zsp/host"
import ui "libs:zgx"

USAGE :: "usage: tasks <dir>, a device's directory of a space: made by zspd create, or joined by zspd join\n"

main :: proc() {
	if len(os.args) != 2 {
		os.write_string(os.stderr, USAGE)
		os.exit(2)
	}
	dir := os.args[1]
	space, _, err := host.dir_space(dir)
	if err != .None {
		os.write_string(os.stderr, USAGE)
		os.exit(1)
	}
	device, have_key := host.dir_device_key(dir)
	if !have_key {
		os.write_string(os.stderr, "tasks: this device's key could not be read or made\n")
		os.exit(1)
	}
	node = {dir = dir, space = space, credential = node_credential()}
	running := thread.create_and_start_with_poly_data(&node, node_run)
	device_hex := hex.encode(device[:4], context.temp_allocator)
	device_name = fmt.aprintf("device %s", device_hex)
	window := ui.Window {
		title      = fmt.tprintf("Tasks · %s", device_hex),
		width      = 440,
		height     = 600,
		min_width  = 340,
		min_height = 360,
		titlebar   = .Inset,
	}
	ui.run(window, app)
	host.host_stop(&node.host)
	thread.join(running)
	thread.destroy(running)
}
