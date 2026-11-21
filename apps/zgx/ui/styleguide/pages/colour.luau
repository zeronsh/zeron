-- Foundations · Colour: every colour token, zgx's standard roles first, then
-- Zeron's own (ds/tokens.luau) grouped by what they belong to, each painted
-- live with its value in the theme shown.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local swatch = require("@styleguide/doc/swatch")
local NAMES = require("@styleguide/token_names")

-- zgx's standard roles, in the order a screen is built: the window, its
-- surfaces, the ink on them, edges, the accent and the states.
local ROLES: { { title: string, about: string, prefixes: { string } } } = {
	{
		title = "Surfaces",
		about = "The window and what stands on it, from sunk to floating.",
		prefixes = { "background", "backdrop", "surface" },
	},
	{ title = "Ink", about = "Text in four strengths.", prefixes = { "text" } },
	{ title = "Edges", about = "Hairlines, in three strengths.", prefixes = { "border" } },
	{
		title = "Accent and status",
		about = "The accent and what a state says: danger, warning, success, info.",
		prefixes = { "accent", "danger", "warning", "success", "info" },
	},
	{
		title = "Interaction",
		about = "What hover, press, selection and focus lay over a thing.",
		prefixes = { "hover", "pressed", "selection", "focus", "scrollbar" },
	},
	{
		title = "zgx's own pieces",
		about = "What zgx's built-in pieces are painted with where the app still shows them: the glass tint and popovers (Zeron's themes set both), menus, inputs, buttons, find and captions.",
		prefixes = { "glass", "popover", "menu", "input", "button", "find", "caption" },
	},
}

local function first(name: string): string
	return string.match(name, "^([^.]+)") or name
end

local function standard(prefixes: { string }): { string }
	local out: { string } = {}
	for _, name in NAMES do
		if table.find(prefixes, first(name)) and swatch.is_colour(name) then
			table.insert(out, name)
		end
	end
	return out
end

-- Zeron's own colours, by the thing they belong to (`zeron.<thing>.…`).
local function own(): ({ string }, { [string]: { string } })
	local order: { string } = {}
	local groups: { [string]: { string } } = {}
	for _, name in NAMES do
		local thing = string.match(name, "^zeron%.([^.]+)")
		if thing and swatch.is_colour(name) then
			if not groups[thing] then
				groups[thing] = {}
				table.insert(order, thing)
			end
			table.insert(groups[thing], name)
		end
	end
	return order, groups
end

return {
	id = "colour",
	title = "Colour",
	about = "Every colour token, live.",
	board = true,
	demo = function(): Node
		local sections: { Child } = {}
		for _, role in ROLES do
			table.insert(
				sections,
				board.Section {
					title = role.title,
					description = role.about,
					swatch.Grid { tokens = standard(role.prefixes) },
				}
			)
		end
		local order, groups = own()
		local count = 0
		for _, thing in order do
			count += #groups[thing]
		end
		local runs: { Child } = {}
		for _, thing in order do
			table.insert(
				runs,
				ui.column {
					self = "stretch",
					gap = "$space.3",
					ds.Text { `{thing} · {#groups[thing]}`, style = "label", tone = "tertiary" },
					swatch.Grid { tokens = groups[thing] },
				}
			)
		end
		table.insert(
			sections,
			board.Section {
				title = "Zeron's own",
				description = `{count} colours in {#order} groups, declared in ds/tokens.luau in terms of the roles above and set by each theme file. A component's colours are named for it (zeron.<component>.…).`,
				gap = "$space.6",
				table.unpack(runs),
			}
		)
		return board.Board {
			title = "Colour",
			lede = "Every colour a screen uses is a token: zgx's standard roles, which any theme defines, and Zeron's own on top of them. What you see is the live theme; switch Light and Dark in the header.",
			source = "ds/themes/zeron-dark.json · ds/themes/zeron-light.json · ds/tokens.luau",
			table.unpack(sections),
		}
	end,
}
