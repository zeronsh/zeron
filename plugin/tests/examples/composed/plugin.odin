package composed_plugin

import guest "../../../guest"
import example "lib:examples/composed"

main :: proc() {
	guest.run(example.app)
}
