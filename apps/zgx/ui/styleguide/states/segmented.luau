-- Segmented controls' states: two and three options, sized to their labels
-- or equal, with the first or the last chosen, and the ones not chosen under
-- the pointer (ds/pin holds them).
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")
local Segmented = require("@ds/segmented")

local KINDS: { { label: string, segment: number?, options: { Segmented.Option } } } = {
	{
		label = "two",
		options = { { value = "light", label = "Light" }, { value = "dark", label = "Dark" } },
	},
	{
		label = "three",
		options = {
			{ value = "compact", label = "Compact" },
			{ value = "regular", label = "Regular" },
			{ value = "roomy", label = "Roomy" },
		},
	},
	{
		label = "three, equal",
		segment = 72,
		options = {
			{ value = "compact", label = "Compact" },
			{ value = "regular", label = "Regular" },
			{ value = "roomy", label = "Roomy" },
		},
	},
}

return function(): { Child }
	local rows: { any } = {}
	for i, kind in KINDS do
		local first, last = kind.options[1].value, kind.options[#kind.options].value
		local function cell(key: string, chosen: any, pin: any): Node
			return ds.Segmented {
				value = ui.state(`sg_segmented_{i}_{key}`, chosen),
				options = kind.options,
				segment = kind.segment,
				label = "Density",
				pin = pin,
			}
		end
		table.insert(rows, {
			label = kind.label,
			cells = {
				cell("first", first, nil),
				cell("last", last, nil),
				cell("hover", first, "hover"),
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix { columns = { "first chosen", "last chosen", "hover" }, rows = rows, cell_w = 260 },
		},
	}
end
