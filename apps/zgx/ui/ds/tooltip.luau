local HoverCard = require("@self/hover_card")
local control = require("@self/control")

export type Props = { [number]: string | Message | State<string> | () -> string }

local M = {}

local function build(props: Props): Node
	local text = props[1]
	return HoverCard.Tip {
		px = "$space.2",
		py = "$space.1",
		max_w = 320,
		ui.text {
			if type(text) == "function"
				then function(): string
					return control.text(text) or ""
				end
				else text,
			literal = true,
			text_size = "$font.size.xs",
			color = "$text.primary",
			wrap = true,
		},
	}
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
