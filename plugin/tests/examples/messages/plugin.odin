package messages_plugin

import guest "../../../guest"
import example "lib:examples/messages"

main :: proc() {
	guest.run(example.app)
}
