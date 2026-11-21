-- Icon buttons' states: each tone at rest, under the pointer, pressed, lit
-- (what it opens is open) and disabled, then each size.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local TONES = { "normal", "quiet", "danger", "bar" }
local SIZES = { "sm", "md", "lg" }

return function(): { Child }
	local rows: { any } = {}
	for _, tone in TONES do
		local icon = if tone == "danger" then "trash-bin-minimalistic" else "more-horizontal"
		table.insert(rows, {
			label = tone,
			cells = {
				ds.IconButton { icon = icon :: any, label = "Rest", tone = tone :: any },
				ds.IconButton { icon = icon :: any, label = "Hover", tone = tone :: any, pin = "hover" },
				ds.IconButton { icon = icon :: any, label = "Pressed", tone = tone :: any, pin = "pressed" },
				ds.IconButton { icon = icon :: any, label = "Lit", tone = tone :: any, lit = true },
				ds.IconButton { icon = icon :: any, label = "Disabled", tone = tone :: any, disabled = true },
			},
		})
	end
	local sizes: { any } = {}
	for _, size in SIZES do
		table.insert(sizes, {
			label = size,
			h = 44,
			cells = {
				ds.IconButton { icon = "more-horizontal", label = "Rest", size = size :: any },
				ds.IconButton { icon = "more-horizontal", label = "Hover", size = size :: any, pin = "hover" },
				ds.IconButton { icon = "more-horizontal", label = "Pressed", size = size :: any, pin = "pressed" },
				ds.Button { "Beside a button", tone = "secondary", size = size :: any },
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix { columns = { "rest", "hover", "pressed", "lit", "disabled" }, rows = rows },
		},
		specimen.Set {
			specimen.Matrix {
				columns = { "rest", "hover", "pressed", "a Button, same size name" },
				rows = sizes,
				cell_w = 220,
			},
		},
	}
end
