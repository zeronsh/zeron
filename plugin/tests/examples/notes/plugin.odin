package notes_plugin

import guest "../../../guest"
import example "lib:examples/notes"

main :: proc() {
	guest.ui(example.app)
}
