ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()

local choices = ui.state("test_forward_choices", { "Continue in Halcyon Labs", "Continue in Northwind Robotics" })
local pick = ui.state("test_forward_pick", 1)

return ui.column {
	w_full = true,
	h_full = true,
	p = "$space.4",
	items = "start",
	ds.Onboarding.Forward {
		label = "Continue",
		choices = function(): { string }
			return choices:get()
		end,
		choice = function(): number
			return pick:get()
		end,
		max_w = 400,
	},
}
