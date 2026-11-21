-- The gallery's Themes page: the palettes a window can wear (src/themes.rs;
-- here a few of Zeron's built in, a template's and an imported one, as
-- ui/themes_fixture_data.luau has them), each on the swatch Settings → Themes
-- leads its rows with.

local ds = require("@ds")
local data = require("@app/themes_fixture_data")
local palettes = require("@ds/palettes")
local ThemeSwatch = require("@ds/theme_swatch")

local function own(color: string): any
	return ui.raw(color, "the palette's own colour")
end

-- A palette as Settings → Themes leads its row: the product's swatch, of a
-- theme registered from it as the library registers one, and its name.
local function swatch(p: any): Node
	local name = `styleguide-{p.id}`
	ui.theme.register {
		name = name,
		type = p.kind,
		extends = `zeron-{p.kind}`,
		tokens = palettes.tokens(table.clone(p)),
	}
	return ui.row {
		w = 200,
		shrink = 0,
		gap = "$space.2",
		items = "center",
		ThemeSwatch.Swatch {
			themes = function(): { string }
				return { name }
			end,
		},
		ds.FadeText { p.name, style = "body_strong", grow = 1, min_w = 0 },
	}
end

-- What a palette becomes once worn (palettes.tokens): how many tokens it
-- sets, a run of Zeron's own it paints, and each ink it moved to stay
-- legible, from the source's colour to the one worn.
local function becomes(p: any): Node
	local set, fixes = palettes.tokens(p)
	local names: { string } = {}
	for k in set or {} do
		table.insert(names, k)
	end
	table.sort(names)
	local chips: { Child } = {}
	for _, k in names do
		local v = (set :: any)[k]
		if #chips < 24 and type(v) == "string" and string.sub(v, 1, 1) == "#" then
			table.insert(
				chips,
				ui.div {
					w = 20,
					h = 20,
					rounded = "$radius.sm",
					border = 1,
					border_color = "$border.subtle",
					bg = own(v),
					tooltip = `{k} {v}`,
				}
			)
		end
	end
	local moved: { Child } = {}
	for _, f in fixes do
		table.insert(
			moved,
			ds.Text { `{f.role}: {f.from} → {f.to} (held to {f.min}:1)`, style = "mono", tone = "secondary" }
		)
	end
	if #moved == 0 then
		table.insert(moved, ds.Text { "No ink moved: every one was legible as written.", style = "caption", tone = "tertiary" })
	end
	return ui.column {
		self = "stretch",
		gap = "$space.2",
		ds.Text { `{p.name}, worn: {#names} tokens`, style = "caption", tone = "secondary" },
		ui.row { gap = "$zeron.space.hair", flex_wrap = true, table.unpack(chips) },
		ui.column { gap = "$zeron.space.hair", table.unpack(moved) },
	}
end

-- One section's swatches, as the library changes (keyed by palette).
local function grid(list: () -> { any }): Node
	local items = ui.computed(list)
	return ui.row {
		w_full = true,
		flex_wrap = true,
		gap = "$space.3",
		ui.each(items, function(p: any): Node
			return swatch(p)
		end, {
			key = function(p: any): string
				return p.id
			end,
		}),
	}
end

return {
	id = "theme-library",
	title = "Themes",
	about = "The palettes a window can wear: Zeron's built in, a template's own, and VS Code themes you import (a theme's .json, comments allowed, or an extension's folder), mapped by the shipping app's importer.",
	demo = function(): Node
		return ui.column {
			w_full = true,
			gap = "$space.6",
			ds.Text { "Built in and a template's", style = "caption", tone = "secondary" },
			grid(function(): { any }
				return data.BUILTIN
			end),
			ds.Text { "Imported", style = "caption", tone = "secondary" },
			grid(function(): { any }
				return { data.HARBOR }
			end),
			becomes(data.HARBOR),
		}
	end,
}
