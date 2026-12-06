-- A tooltip whose words follow a state: `tooltip = Tooltip { function() … end }`.
-- zgx draws a string tooltip in the theme's look, but a node as it is (no
-- fill, no edge), so live words are framed here: zgx's tip's size (8 by 4
-- inset, 320 at most, the extra-small text) in ds/hover_card's frame, the
-- menus' glass, as every node tooltip is.
--
-- With its shortcut, in the design system's keys:
--   `Tooltip { ui.t("…"), keys = "cmd+w" }`, or `Tooltip { keys = "cmd+1" }`
--   alone; two things it does, each with its own:
--   `Tooltip { pairs = { { words = fit, keys = "cmd+0" }, { words = actual, keys = "cmd+1" } } }`

local HoverCard = require("@self/hover_card")
local Kbd = require("@self/kbd")
local Text = require("@self/text")
local sizes = require("@self/sizes")

-- (A message, `ui.t`, too: `tooltip = Tooltip { ui.t(…) }` follows the
-- locale, where a string tooltip is read once.)
export type Words = string | Message | () -> string
export type Props = {
	[number]: Words,
	keys: string?,
	pairs: { { words: Words, keys: string } }?,
	parts: (() -> { string })?,
}

local function piece(words: Words?, keys: string): Node
	return ui.row {
		gap = "$space.2",
		items = "center",
		if words then Text { words, style = "footnote" } else nil,
		Kbd { keys = keys, tone = "quiet" },
	}
end

return function(props: Props): Node
	local body: Node
	if props.parts then
		local parts = props.parts
		body = ui.row {
			flex_wrap = true,
			gap = "$space.2",
			ui.each(ui.computed(parts), function(t: string): Node
				return Text { t, style = "footnote", wrap = true }
			end),
		}
	elseif props.pairs then
		local parts: { Child } = {}
		for _, p in props.pairs do
			table.insert(parts, piece(p.words, p.keys))
		end
		body = ui.row { gap = "$space.3", items = "center", parts }
	elseif props.keys then
		body = piece(props[1], props.keys)
	else
		body = Text { props[1], style = "footnote", wrap = true }
	end
	return HoverCard.Tip { px = "$space.2", py = "$space.1", max_w = sizes.TOOLTIP, body }
end
