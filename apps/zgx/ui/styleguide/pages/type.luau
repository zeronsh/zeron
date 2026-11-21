-- Foundations · Type: ds.Text's styles, each drawn with ds.Text itself and
-- its numbers read from the tokens it names (as ds/text.luau's recipe does),
-- and its tones; then the families and the scale under the styles.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")

local SAMPLE = {
	display = "Welcome to Zeron",
	title = "Choose a look",
	heading = "Agents on this Mac",
	body = "Body copy sits at the theme's medium size, in Geist.",
	caption = "A caption, under what it names.",
	label = "LABEL",
	mono = "cargo run --release -- gallery",
}
-- ds/text.luau's styles, in its order, with the tokens each one takes.
local ORDER = { "display", "title", "heading", "body", "caption", "label", "mono" }
local STYLES: { [string]: { [string]: any } } = {
	display = {
		text_size = "$zeron.display.size",
		line_height = "$zeron.display.line",
		weight = "$font.weight.semibold",
		letter_spacing = -1,
	},
	title = { text_size = "$font.size.xxl", line_height = "$font.line.xxl", weight = "$font.weight.semibold" },
	heading = { text_size = "$font.size.lg", line_height = "$font.line.lg", weight = "$font.weight.medium" },
	body = { text_size = "$font.size.md", line_height = "$font.line.md" },
	caption = { text_size = "$font.size.sm", line_height = "$font.line.sm" },
	label = { text_size = "$font.size.xs", line_height = "$font.line.xs", weight = "$font.weight.medium" },
	mono = { font = "$font.mono", text_size = "$font.size.sm", line_height = "$font.line.sm" },
}
local TONES = { "primary", "secondary", "tertiary", "accent", "danger" }
local SIZES = { "xs", "sm", "md", "lg", "xl", "xxl" }
local WEIGHTS = { "regular", "medium", "semibold", "bold" }

-- A token's value, or the number a style holds as it is.
local function read(v: any): string
	if type(v) == "string" and string.sub(v, 1, 1) == "$" then
		return tostring(ui.theme.get(string.sub(v, 2)))
	end
	return tostring(v)
end

local function spec(style: string): string
	local s = STYLES[style]
	local weight = if s.weight then read(s.weight) else read("$font.weight.regular")
	local parts = { `{read(s.text_size)}/{read(s.line_height)}`, `weight {weight}` }
	if s.letter_spacing then
		table.insert(parts, `tracking {s.letter_spacing}`)
	end
	if s.font then
		table.insert(parts, "mono")
	end
	return table.concat(parts, " · ")
end

local function style_row(style: string): Node
	return ui.row {
		id = `type-style-{style}`,
		self = "stretch",
		gap = "$space.6",
		items = "baseline",
		ui.column {
			w = 220,
			shrink = 0,
			gap = "$zeron.space.hair",
			ds.Text { style, style = "mono" },
			ds.Text {
				function()
					return spec(style)
				end,
				style = "caption",
				tone = "tertiary",
				wrap = true,
			},
		},
		ds.Text { SAMPLE[style], style = style :: any, grow = 1, min_w = 0, wrap = true },
	}
end

return {
	id = "type",
	title = "Type",
	about = "Every piece of text is one of these styles, in one of five tones.",
	board = true,
	demo = function(): Node
		local rows: { Child } = {}
		for _, style in ORDER do
			table.insert(rows, style_row(style))
		end
		local tones: { Child } = {}
		for _, tone in TONES do
			table.insert(
				tones,
				specimen.Spec { name = tone, ds.Text { "The quick agent", style = "heading", tone = tone :: any } }
			)
		end
		local sizes: { Child } = {}
		for _, size in SIZES do
			table.insert(
				sizes,
				specimen.Spec {
					name = `font.size.{size}`,
					detail = `{read("$font.size." .. size)}/{read("$font.line." .. size)}`,
					ui.text {
						"Aa",
						text_size = `$font.size.{size}`,
						line_height = `$font.line.{size}`,
						color = "$text.primary",
					},
				}
			)
		end
		local weights: { Child } = {}
		for _, w in WEIGHTS do
			table.insert(
				weights,
				specimen.Spec {
					name = `font.weight.{w}`,
					detail = read("$font.weight." .. w),
					ui.text {
						"Zeron",
						text_size = "$font.size.xl",
						weight = `$font.weight.{w}`,
						color = "$text.primary",
					},
				}
			)
		end
		-- The reading scale (zeron.prose): what's read at length, the
		-- transcript's and a document's, each step at its size and line.
		local prose: { Child } = {}
		for _, step in {
			{ "h1", "prose.h1.size", "prose.h1.line", "$font.weight.semibold" },
			{ "h2", "prose.h2.size", "prose.h2.line", "$font.weight.semibold" },
			{ "h3", "prose.h3.size", "prose.h3.line", "$font.weight.semibold" },
			{ "body", "prose.size", "prose.line", nil },
			{ "small", "prose.small.size", "prose.small.line", nil },
			{ "code", "prose.code.size", "prose.code.line", nil },
		} :: { { any } } do
			local name, size, line, weight = step[1], step[2], step[3], step[4]
			table.insert(
				prose,
				specimen.Spec {
					name = `zeron.{size}`,
					detail = `{read("$zeron." .. size)}/{read("$zeron." .. line)}`,
					ui.text {
						if name == "code" then "local x = 1" else "The quick agent",
						font = if name == "code" then "$font.mono" else nil,
						text_size = `$zeron.{size}`,
						line_height = `$zeron.{line}`,
						weight = weight,
						color = "$text.primary",
					},
				}
			)
		end
		return board.Board {
			title = "Type",
			lede = "Seven styles. A style is a size, a line and a weight from the theme; a tone is its colour. Use ds.Text with a style and a tone rather than sizes of your own.",
			source = "ds/text.luau · font.* in the theme files",
			board.Section {
				title = "Styles",
				description = "ds.Text { …, style = … }: the numbers are size/line in points, read from the tokens each style names.",
				specimen.Set { gap = "$space.5", table.unpack(rows) },
			},
			board.Section {
				title = "Tones",
				description = "ds.Text { …, tone = … }: primary for what's read, secondary for what supports it, tertiary for what can be skipped; accent and danger say something.",
				specimen.Set { direction = "row", gap = "$space.7", table.unpack(tones) },
			},
			board.Section {
				title = "The reading scale",
				description = "What's read at length (a reply, a document, onboarding's lede) takes zeron.prose, a step larger than the interface: its headings, its body, its small print and its code. Inline code is 13.5, inside a line of body.",
				specimen.Set { direction = "row", gap = "$space.7", items = "end", table.unpack(prose) },
			},
			board.Section {
				title = "The scale",
				description = "The sizes the styles take from (font.size.* / font.line.*), and the weights. Reach for a style first; a size alone is for what no style fits.",
				specimen.Set { direction = "row", gap = "$space.7", items = "end", table.unpack(sizes) },
				specimen.Set { direction = "row", gap = "$space.7", items = "end", table.unpack(weights) },
			},
		}
	end,
}
