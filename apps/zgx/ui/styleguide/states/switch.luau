-- Switches' states: off and on, alone and in a settings row; the only two
-- faces it has.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

-- Each cell its own state, so a click flips that one alone.
local function flag(key: string, on: boolean): State<boolean>
	return ui.state(`sg_switch_{key}`, on)
end

-- A switch at the end of the line it names, as a settings row has it.
local function labelled(key: string, on: boolean): Node
	return ui.row {
		w_full = true,
		gap = "$space.3",
		items = "center",
		ds.FadeText { "Push after committing", text_size = "$font.size.md", line_height = "$font.line.md", color = "$text.primary", grow = 1 },
		ds.Switch { value = flag(key, on), label = "Push after committing" },
	}
end

return function(): { Child }
	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "off", "on" },
				rows = {
					{
						label = "alone",
						cells = {
							ds.Switch { value = flag("off", false), label = "Off" },
							ds.Switch { value = flag("on", true), label = "On" },
						},
					},
					{ label = "in a settings row", cells = { labelled("row_off", false), labelled("row_on", true) } },
				},
				cell_w = 260,
			},
		},
	}
end
