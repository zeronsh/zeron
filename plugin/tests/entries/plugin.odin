package entries_plugin

import "core:fmt"
import guest "../../guest"
import ui "libs:zgx"

built := 0
started := 0

main :: proc() {
	guest.ui(build)
	guest.service(start)
}

build :: proc() -> ui.Node {
	built += 1
	return ui.text({fmt.tprintf("ui %d, service started %d", built, started)})
}

start :: proc() {
	started += 1
}
