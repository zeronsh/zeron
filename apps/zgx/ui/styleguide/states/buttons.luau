-- Buttons' states: each tone at rest, under the pointer, pressed, busy and
-- disabled, then each size; every face the real one (ds/pin holds hover and
-- pressed).
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local TONES = { "primary", "secondary", "ghost", "accent", "danger" }
local SIZES = { "xs", "sm", "md", "lg" }

return function(): { Child }
	local rows: { any } = {}
	for _, tone in TONES do
		table.insert(rows, {
			label = tone,
			cells = {
				ds.Button { "Continue", tone = tone :: any },
				ds.Button { "Continue", tone = tone :: any, pin = "hover" },
				ds.Button { "Continue", tone = tone :: any, pin = "pressed" },
				ds.Button {
					"Continue",
					tone = tone :: any,
					busy = function()
						return true
					end,
				},
				ds.Button { "Continue", tone = tone :: any, disabled = true },
			},
		})
	end
	local sizes: { any } = {}
	for _, size in SIZES do
		table.insert(sizes, {
			label = size,
			cells = {
				ds.Button { "Continue", size = size :: any },
				ds.Button { "Continue", tone = "secondary", size = size :: any },
				ds.Button { "Continue", size = size :: any, shape = "pill" },
				ds.Button { ds.Icon { name = "plus" }, "New", tone = "secondary", size = size :: any },
				ds.Button {
					ds.Icon { name = "plus" },
					label = "Add",
					icon = true,
					tone = "secondary",
					size = size :: any,
				},
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix { columns = { "rest", "hover", "pressed", "busy", "disabled" }, rows = rows },
		},
		specimen.Set {
			specimen.Matrix {
				columns = { "primary", "secondary", "pill", "with an icon", "icon alone" },
				rows = sizes,
				label_w = 64,
			},
		},
	}
end
