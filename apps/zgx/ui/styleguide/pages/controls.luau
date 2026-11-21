-- Foundations · Controls: the scale every control is meant to share
-- (ds/control: heights, corners, type, padding, icon), the real controls
-- at each size beside it, and the one focus ring.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")
local control = require("@ds/control")

local SIZES = { "sm", "md", "lg" }

local function read(v: any): string
	if type(v) == "string" and string.sub(v, 1, 1) == "$" then
		return tostring(ui.theme.get(string.sub(v, 2)))
	end
	return tostring(v)
end

local function scale_row(size: string): Node
	local c = control :: any
	return ui.row {
		self = "stretch",
		gap = "$space.6",
		items = "center",
		ds.Text { size, style = "mono", w = 48, shrink = 0 },
		ds.Text {
			function()
				return `height {c.H[size]} · corner {read(c.RADIUS[size])} · text {read(c.TEXT[size])} · padding {c.PAD_PT[size]} · icon {c.ICON[size]}`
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
		for _, s in SIZES do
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
				description = "control.H, RADIUS, TEXT, PAD and ICON at each size.",
				specimen.Set { gap = "$space.3", table.unpack(rows) },
			},
			board.Section {
				title = "On the scale",
				description = "ds.Button and ds.IconButton at each of their sizes.",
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
									ds.Text { "—", tone = "tertiary" },
									ds.IconButton { icon = "plus", label = "Add", size = "sm" },
									ds.IconButton { icon = "plus", label = "Add", size = "md" },
									ds.IconButton { icon = "plus", label = "Add", size = "lg" },
								},
							},
						},
					},
				},
			},
			board.Section {
				title = "Focus",
				description = "control.ring: the accent, outside the edge so it moves nothing, for keyboard focus only. ds.Button, beside it, wears zgx's own ring. Press Tab on this page to see both.",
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
						detail = "zgx's default ring",
						ds.Button { "Focus me", tone = "secondary" },
					},
				},
			},
		}
	end,
}
