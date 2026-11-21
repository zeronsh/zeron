-- A segmented control and a radio group, for tests/choice_keys.test.luau.

local ds = require("@ds")
ds.setup()

local range = ui.state("choice_range", "7d")
local plan = ui.state("choice_plan", "free")
local shown = ui.state("choice_shown", true)

return ui.column {
	gap = "$space.3",
	ui.show(function(): boolean
		return shown:get()
	end, function(): Node
		return ds.Segmented {
			value = range,
			label = "Range",
			options = { { value = "7d", label = "7d" }, { value = "30d", label = "30d" } },
		}
	end),
	ds.RadioGroup {
		value = plan,
		label = "Plan",
		options = { { value = "free", label = "Free" }, { value = "pro", label = "Pro" } },
	},
	ds.Button { "Elsewhere" },
}
