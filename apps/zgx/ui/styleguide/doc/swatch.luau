-- A colour token as the styleguide shows it: a chip painted with the live
-- token, its name, and its value as the theme shown resolves it (tracked:
-- the header's Light and Dark switch both). Nothing is copied: change a
-- theme file and the chip and its value follow.
--
--   Swatch { token = "zeron.primary.bg" }
--   Grid { tokens = { "background", "surface.raised", … } }
local ds = require("@ds")

local M = {}

-- "#rrggbbff" as "#rrggbb"; a translucent one keeps its alpha.
function M.hex(v: any): string
	local s = tostring(v)
	if string.match(s, "^#%x%x%x%x%x%x[fF][fF]$") then
		return string.sub(s, 1, 7)
	end
	return s
end

-- Whether a token holds a colour (its value a "#…").
function M.is_colour(token: string): boolean
	local v = ui.theme.get(token)
	return type(v) == "string" and string.sub(v, 1, 1) == "#"
end

local CHIP = 40
local W = 200

export type SwatchProps = { token: string, w: number? }

function M.Swatch(props: SwatchProps): Node
	local token = props.token
	return ui.row {
		w = props.w or W,
		gap = "$space.3",
		items = "center",
		ui.div {
			w = CHIP,
			h = CHIP,
			shrink = 0,
			rounded = "$radius.lg",
			bg = `${token}`,
			border = 1,
			border_color = "$border.subtle",
			tooltip = `${token}`,
		},
		ui.column {
			grow = 1,
			min_w = 0,
			-- (Past their room they fade, never "…"; the chip's tooltip
			-- names it whole.)
			ds.FadeText { token, text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.primary" },
			ds.FadeText {
				function()
					return M.hex(ui.theme.get(token))
				end,
				font = "$font.mono",
				text_size = "$font.size.sm",
				line_height = "$font.line.sm",
				color = "$text.tertiary",
			},
		},
	}
end

-- Swatches in rows that wrap.
function M.Grid(props: { tokens: { string } }): Node
	local cells: { Node } = {}
	for _, token in props.tokens do
		table.insert(cells, M.Swatch { token = token })
	end
	return ui.row { self = "stretch", flex_wrap = true, gap = "$space.4", cells }
end

return M
