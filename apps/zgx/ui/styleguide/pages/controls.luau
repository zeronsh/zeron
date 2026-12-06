-- Foundations · Controls: the scale every control is meant to share
-- (ds/control: heights, corners, type, padding, icon), the real controls
-- at each size beside it, and the one focus ring.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")
local control = require("@ds/control")

local STEPS = { "xs", "sm", "md", "lg" }

local function read(v: any): string
	if type(v) == "string" and string.sub(v, 1, 1) == "$" then
		return tostring(ui.theme.get(string.sub(v, 2)))
	end
	return tostring(v)
end

local function scale_row(step: string): Node
	local c = control :: any
	return ui.row {
		self = "stretch",
		gap = "$space.6",
		items = "center",
		ds.Text { step, style = "mono", w = 48, shrink = 0 },
		ds.Text {
			function()
				local parts = { `height {c.SCALE[step]}`, `corner {read(c.SCALE_RADIUS[step])}` }
				if c.TEXT[step] then
					table.insert(parts, `text {read(c.TEXT[step])}`)
					table.insert(parts, `padding {c.PAD_PT[step]}`)
					table.insert(parts, `icon {c.ICON[step]}`)
				end
				return table.concat(parts, " · ")
			end,
			style = "caption",
			tone = "secondary",
			grow = 1,
			min_w = 0,
			wrap = true,
		},
	}
end

return {
	id = "controls",
	title = "Controls",
	about = "The heights, corners and focus ring every control shares.",
	board = true,
	demo = function(): Node
		local rows: { Child } = {}
		for _, s in STEPS do
			table.insert(rows, scale_row(s))
		end
		local function buttons(size: string): { Child }
			return {
				ds.Button { "Continue", size = size :: any },
				ds.Button { "Cancel", tone = "secondary", size = size :: any },
			}
		end
		return board.Board {
			title = "Controls",
			lede = "A control's height, corner, type and padding come from one scale, so controls side by side line up whoever built them. Take the size, not a number of your own.",
			source = "ds/control.luau · ds/button.luau · ds/icon_button.luau · zeron.focus in ds/tokens.luau",
			board.Section {
				title = "The scale",
				description = "control.SCALE and SCALE_RADIUS at each step; TEXT, PAD and ICON where a control carries text. A line of a list or a menu is control.ROW, 28.",
				specimen.Set { gap = "$space.3", table.unpack(rows) },
			},
			board.Section {
				title = "On the scale",
				description = "ds.Button at each step; ds.IconButton stands on xs (its sm and md) and sm (its lg).",
				specimen.Set {
					specimen.Matrix {
						columns = { "xs", "sm", "md", "lg" },
						cell_w = 220,
						rows = {
							{
								label = "Button",
								cells = {
									ui.row { gap = "$space.2", table.unpack(buttons("xs")) },
									ui.row { gap = "$space.2", table.unpack(buttons("sm")) },
									ui.row { gap = "$space.2", table.unpack(buttons("md")) },
									ui.row { gap = "$space.2", table.unpack(buttons("lg")) },
								},
							},
							{
								label = "IconButton",
								cells = {
									ds.IconButton { icon = "plus", label = "Add", size = "md" },
									ds.IconButton { icon = "plus", label = "Add", size = "lg" },
									ds.Text { "—", tone = "tertiary" },
									ds.Text { "—", tone = "tertiary" },
								},
							},
						},
					},
				},
			},
			board.Section {
				title = "Focus",
				description = "control.ring: the accent, outside the edge so it moves nothing, for keyboard focus only. Every control wears it; a row its card clips wears control.ring_inset. Press Tab on this page to see it.",
				specimen.Set {
					direction = "row",
					gap = "$space.7",
					items = "center",
					specimen.Spec {
						name = "control.ring",
						detail = function()
							return `width {read("$zeron.focus.width")} · offset {read("$zeron.focus.offset")}`
						end,
						ui.div {
							w = 120,
							h = control.H.md,
							rounded = "$radius.lg",
							bg = "$zeron.secondary.bg",
							outline = "$zeron.focus.width",
							outline_color = "$zeron.focus.ring",
							outline_offset = "$zeron.focus.offset",
						},
					},
					specimen.Spec {
						name = "ds.Button",
						detail = "control.ring",
						ds.Button { "Focus me", tone = "secondary" },
					},
				},
			},
		}
	end,
}
