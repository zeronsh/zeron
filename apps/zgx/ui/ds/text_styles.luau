-- Type's styles: each a size, a line and a weight from the theme's tokens.
-- ds/text draws them; the styleguide's Type page lists them from here.

export type Spec = {
	font: string?,
	text_size: any,
	line_height: any,
	weight: string?,
	letter_spacing: number?,
}

local M = {}

-- Tracking, in points: type tightens as it grows; short capitals open up.
M.TRACK = { tight = -1, title = -0.5, snug = -0.3, headline = -0.2, open = 0.6, wide = 1, spread = 3 }

M.STYLES = {
	display = {
		text_size = "$zeron.display.size",
		line_height = "$zeron.display.line",
		weight = "$font.weight.semibold",
		letter_spacing = M.TRACK.tight,
	},
	title = {
		text_size = "$font.size.xxl",
		line_height = "$font.line.xxl",
		weight = "$font.weight.semibold",
		letter_spacing = M.TRACK.title,
	},
	-- A page's, a settings pane's or a sheet's title.
	headline = {
		text_size = "$font.size.xl",
		line_height = "$font.line.xl",
		weight = "$font.weight.semibold",
		letter_spacing = M.TRACK.headline,
	},
	-- A dialog's or a section's title.
	heading = { text_size = "$font.size.lg", line_height = "$font.line.lg", weight = "$font.weight.semibold" },
	-- Prose outside the transcript (onboarding's lede).
	reading = { text_size = "$zeron.prose.size", line_height = "$zeron.prose.line" },
	body = { text_size = "$font.size.md", line_height = "$font.line.md" },
	-- Body's one step of emphasis: a row's name, a banner's title.
	body_strong = { text_size = "$font.size.md", line_height = "$font.line.md", weight = "$font.weight.medium" },
	-- Body set to be read over a few lines: a dialog's, an empty state's, a
	-- setting's description.
	paragraph = { text_size = "$font.size.md", line_height = "$font.line.lg" },
	caption = { text_size = "$font.size.sm", line_height = "$font.line.sm" },
	-- A badge, a count, a key.
	caption_strong = { text_size = "$font.size.sm", line_height = "$font.line.sm", weight = "$font.weight.medium" },
	label = { text_size = "$font.size.xs", line_height = "$font.line.xs", weight = "$font.weight.medium" },
	-- The smallest text: a time, a path, a shortcut's hint.
	footnote = { text_size = "$font.size.xs", line_height = "$font.line.xs" },
	mono = { font = "$font.mono", text_size = "$font.size.sm", line_height = "$font.line.sm" },
	-- A hash, a path, a tool's argument.
	mono_small = { font = "$font.mono", text_size = "$font.size.xs", line_height = "$font.line.xs" },
} :: { [string]: Spec }

-- The order the Type page lists them in: largest first, each beside the
-- one it refines.
M.ORDER = {
	"display",
	"title",
	"headline",
	"heading",
	"reading",
	"body",
	"body_strong",
	"paragraph",
	"caption",
	"caption_strong",
	"label",
	"footnote",
	"mono",
	"mono_small",
}

function M.spec(name: string): Spec
	local spec = M.STYLES[name]
	if not spec then
		error(`ds/text_styles: no style "{name}"`, 2)
	end
	return spec
end

-- What a style leaves unsaid, said, so it replaces what a text would
-- otherwise inherit.
local DEFAULTS: { [string]: any } = { font = "$font.sans", weight = "$font.weight.regular" }

-- `props` in a style, for what carries text but isn't a `ds.Text` (a
-- `ui.rich`, a `ui.button` holding its label).
function M.apply(style: string, props: { [any]: any }): any
	local p = table.clone(props)
	for k, v in DEFAULTS do
		p[k] = v
	end
	p.letter_spacing = nil
	for k, v in M.spec(style) :: any do
		p[k] = v
	end
	return p
end

return M
