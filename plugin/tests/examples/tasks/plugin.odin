package tasks_plugin

import guest "../../../guest"
import example "lib:examples/tasks"

main :: proc() {
	guest.run(example.app)
}
