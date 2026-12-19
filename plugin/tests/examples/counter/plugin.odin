package counter_plugin

import guest "../../../guest"
import example "lib:examples/counter"

main :: proc() {
	guest.ui(example.app)
}
