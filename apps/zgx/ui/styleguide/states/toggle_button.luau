-- Toggle buttons' states: a mark and a glyph in each tone, off and on, each
-- under the pointer and pressed (ds/pin holds them) and disabled; then each
-- size beside an icon button of the same size name.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

-- Each cell its own state, so a click flips that one alone.
local function flag(key: string, on: boolean): State<boolean>
	return ui.state(`sg_toggle_button_{key}`, on)
end

local KINDS: { { label: string, tone: string, text: string?, icon: string? } } = {
	{ label = "normal, mark", tone = "normal", text = "Aa" },
	{ label = "normal, glyph", tone = "normal", icon = "wrap-text" },
	{ label = "quiet, glyph", tone = "quiet", icon = "wrap-text" },
}
local SIZES = { "sm", "md", "lg" }

return function(): { Child }
	local rows: { any } = {}
	for i, kind in KINDS do
		local function cell(key: string, on: boolean, extra: { [string]: any }): Node
			local p: { [string]: any } = {
				on = flag(`{i}_{key}`, on),
				label = if kind.text then "Match Case" else "Wrap Lines",
				tone = kind.tone,
				text = kind.text,
				icon = kind.icon,
			}
			for k, v in extra do
				p[k] = v
			end
			return ds.ToggleButton(p :: any)
		end
		table.insert(rows, {
			label = kind.label,
			cells = {
				cell("off", false, {}),
				cell("off_hover", false, { pin = "hover" }),
				cell("off_pressed", false, { pin = "pressed" }),
				cell("on", true, {}),
				cell("on_hover", true, { pin = "hover" }),
				cell("on_pressed", true, { pin = "pressed" }),
				cell("off_disabled", false, { disabled = true }),
				cell("on_disabled", true, { disabled = true }),
			},
		})
	end
	local sizes: { any } = {}
	for _, size in SIZES do
		table.insert(sizes, {
			label = size,
			h = 44,
			cells = {
				ds.ToggleButton {
					on = flag(`{size}_off`, false),
					label = "Wrap Lines",
					icon = "wrap-text",
					size = size :: any,
				},
				ds.ToggleButton {
					on = flag(`{size}_on`, true),
					label = "Wrap Lines",
					icon = "wrap-text",
					size = size :: any,
				},
				ds.ToggleButton { on = flag(`{size}_mark`, true), label = "Match Case", text = "Aa", size = size :: any },
				ds.IconButton { icon = "arrow-down", label = "Next Match", size = size :: any },
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "off", "hover", "pressed", "on", "on, hover", "on, pressed", "disabled", "on, disabled" },
				rows = rows,
				cell_w = 96,
			},
		},
		specimen.Set {
			specimen.Matrix { columns = { "off", "on", "a mark, on", "an IconButton" }, rows = sizes, cell_w = 140 },
		},
	}
end
