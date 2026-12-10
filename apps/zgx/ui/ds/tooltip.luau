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
local control = require("@self/control")
local Kbd = require("@self/kbd")
local Text = require("@self/text")
local sizes = require("@self/sizes")

-- (A message, `ui.t`, too: `tooltip = Tooltip { ui.t(…) }` follows the
-- locale, where a string tooltip is read once. A state, its words as they
-- are.)
export type Words = string | Message | State<string> | () -> string
export type Props = {
	[number]: Words,
	keys: string?,
	pairs: { { words: Words, keys: string } }?,
	-- A tip of several parts that follow a state (each its own words,
	-- wrapping as a row).
	parts: (() -> { string })?,
}

local M = {}

-- Words read where they're drawn: a function's (a message's too) through
-- `control.text`, never taken as a message's own pattern.
local function words_of(words: Words): any
	if type(words) == "function" then
		return function(): string
			return control.text(words) or ""
		end
	end
	return words
end

local function piece(words: Words?, keys: string): Node
	return ui.row {
		gap = "$space.2",
		items = "center",
		if words then Text { words_of(words), literal = true, style = "footnote" } else nil,
		Kbd { keys = keys, tone = "quiet" },
	}
end

local function build(props: Props): Node
	local body: Node
	local parts = props.parts
	if parts then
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
		body = Text { words_of(props[1]), literal = true, style = "footnote", wrap = true }
	end
	return HoverCard.Tip { px = "$space.2", py = "$space.1", max_w = sizes.TOOLTIP, body }
end

function M.of(v: any): (string | Node)?
	if v == nil or v == false then
		return nil
	end
	if type(v) == "string" then
		return v
	end
	if typeof(v) == "NodeUd" then
		return v
	end
	if control.is_message(v) then
		return (v :: Message):get()
	end
	if type(v) == "function" or control.is_readable(v) then
		return build({ v })
	end
	return tostring(v)
end

type Tooltip = typeof(M) & ((props: Props) -> Node)
local Tooltip: Tooltip = setmetatable(M, {
	__call = function(_, props: Props): Node
		return build(props)
	end,
}) :: any

return Tooltip
