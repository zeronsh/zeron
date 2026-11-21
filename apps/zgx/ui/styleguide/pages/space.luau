-- Foundations · Space and radius: the spacing scale and its half-steps, the
-- corners, and the concentric rule a box of controls follows (ds/control
-- `nest` and `contain`), each drawn from the live tokens.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")
local control = require("@ds/control")

local SPACE = { "space.1", "space.2", "space.3", "space.4", "space.5", "space.6", "space.7", "space.8" }
local HALF = { "zeron.space.hair", "zeron.space.tight", "zeron.space.snug" }
local RADIUS = { "radius.sm", "radius.md", "radius.lg", "radius.xl", "radius.full" }
-- Corners a piece keeps as its own token, off the scale: a panel's 16, the
-- composer's capsule, an attachment's thumbnail.
local OWN = {
	"zeron.dialog.radius",
	"zeron.card.radius",
	"zeron.prose.bubble.radius",
	"zeron.composer.tray.radius",
	"zeron.composer.radius",
	"zeron.prose.thumb.radius",
}

local function value(token: string): string
	return tostring(ui.theme.get(token))
end

local function bar(token: string): Node
	return ui.row {
		self = "stretch",
		gap = "$space.4",
		items = "center",
		ui.column {
			w = 160,
			shrink = 0,
			ds.Text { token, style = "mono" },
		},
		ui.div { w = `${token}`, h = 12, rounded = "$radius.sm", bg = "$accent" },
		ds.Text {
			function()
				return value(token)
			end,
			style = "caption",
			tone = "tertiary",
		},
	}
end

local function corner(token: string): Node
	return specimen.Spec {
		name = token,
		detail = if token == "radius.full" then "a pill" else value(token),
		ui.div {
			w = 72,
			h = 48,
			rounded = `${token}`,
			bg = "$surface.sunken",
			border = 1,
			border_color = "$border.strong",
		},
	}
end

return {
	id = "space",
	title = "Space and radius",
	about = "The spacing scale, the corners, and how corners nest.",
	board = true,
	demo = function(): Node
		local steps: { Child } = {}
		for _, t in SPACE do
			table.insert(steps, bar(t))
		end
		local halves: { Child } = {}
		for _, t in HALF do
			table.insert(halves, bar(t))
		end
		local corners: { Child } = {}
		for _, t in RADIUS do
			table.insert(corners, corner(t))
		end
		local own: { Child } = {}
		for _, t in OWN do
			table.insert(own, corner(t))
		end
		-- A box of controls, as ds/control `contain` makes one: its corner
		-- and inset decide the corner of everything inside.
		local box = control.contain({
			bg = "$surface.sunken",
			border = 1,
			border_color = "$border.subtle",
			gap = "$space.1",
			ui.row {
				gap = "$space.1",
				ds.Button { "Keep", tone = "secondary", size = "sm" },
				ds.Button { "Merge", size = "sm" },
			},
		}, { radius = "$radius.xl", inset = "$space.1", border = 1 })
		return board.Board {
			title = "Space and radius",
			lede = "Distances come from one scale and its half-steps; corners from four radii and the pill. Inside a rounded box the corners run parallel to its own: the inner radius is the outer one less what stands between.",
			source = "space.* and radius.* in the theme files · zeron.space in ds/tokens.luau · ds/control.luau",
			board.Section {
				title = "The scale",
				description = "space.1 to space.8: gaps, padding and margins.",
				specimen.Set { gap = "$space.3", table.unpack(steps) },
			},
			board.Section {
				title = "Half-steps",
				description = "Inside controls (a thumb in its track, a chip's padding, a small button's), and between a name and its value: hair 2, tight 6, snug 10.",
				specimen.Set { gap = "$space.3", table.unpack(halves) },
			},
			board.Section {
				title = "Corners",
				description = "radius.sm for small marks, md for small controls, lg for controls and rows, xl for cards and panels.",
				specimen.Set { direction = "row", gap = "$space.7", items = "end", table.unpack(corners) },
			},
			board.Section {
				title = "Corners of their own",
				description = "Off the scale, each a piece's own token: a panel's 16 (a dialog, a card, a bubble, the composer's trays), the composer's capsule and an attachment's thumbnail. Read the token, never the number; what nests inside takes control.nest.",
				specimen.Set { direction = "row", gap = "$space.7", items = "end", table.unpack(own) },
			},
			board.Section {
				title = "Concentric",
				description = "control.contain { radius, inset }: every radius inside takes the nested corner, so a button in a card comes out concentric without being told. Here radius.xl, 1 of border and space.1 in.",
				specimen.Set {
					direction = "row",
					gap = "$space.7",
					items = "center",
					specimen.Spec {
						name = "control.contain",
						detail = function()
							return `outer {value("radius.xl")} → inner {control.nest("$radius.xl", 1, "$space.1")}`
						end,
						ui.div(box),
					},
				},
			},
		}
	end,
}
