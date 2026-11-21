-- Type: every piece of text in a screen is one of these styles, in one of
-- these tones. `Text { "Hello", style = "title", tone = "secondary" }`.
-- `tone = "inherit"` takes the colour of what holds it (a button's label).

local styles = require("@self/text_styles")

local recipe = ui.variants {
	base = { font = "$font.sans", weight = "$font.weight.regular" },
	variants = {
		style = styles.STYLES,
		tone = {
			primary = { color = "$text.primary" },
			secondary = { color = "$text.secondary" },
			tertiary = { color = "$text.tertiary" },
			accent = { color = "$accent" },
			danger = { color = "$danger" },
			inherit = {},
		},
	},
	defaults = { style = "body", tone = "primary" },
}

export type Style =
	"display"
	| "title"
	| "headline"
	| "heading"
	| "reading"
	| "body"
	| "body_strong"
	| "paragraph"
	| "caption"
	| "caption_strong"
	| "label"
	| "footnote"
	| "mono"
	| "mono_small"
export type Tone = "primary" | "secondary" | "tertiary" | "accent" | "danger" | "inherit"
export type Props = Merge<TextProps, { style: (Style | () -> Style)?, tone: Tone? }>

return function(props: Props): Node
	local p = table.clone(props) :: any
	p.variants = recipe { style = props.style :: any, tone = props.tone }
	p.style, p.tone = nil, nil
	if p.literal == nil then
		p.literal = true
	end
	return ui.text(p)
end
