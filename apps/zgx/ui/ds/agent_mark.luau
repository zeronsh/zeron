local Mark = require("@self/mark")
local Tile = require("@self/tile")
local Look = require("@self/agent_look")
local RegistryMark = require("@self/registry_mark")

export type Props = {
	label: string,
	mark: string?,
	icon: string?,
	src: string?,
	seed: string?,
	size: number?,
	bare: boolean?,
}

local M = {}

M.look = Look.look

function M.Mark(props: Props): Node
	local size = props.size or 32
	local look = Look.look(props)
	if look.kind == "builtin" then
		return Mark { name = look.mark :: any, size = size, bare = props.bare }
	end
	if look.kind == "initial" then
		return Tile { label = props.label, size = size }
	end
	if look.kind == "fallback" and props.seed then
		return RegistryMark { harness = props.seed :: string, size = size, bare = props.bare }
	end
	local glyph = size * (if props.bare then 1 else 0.6)
	local svg = ui.svg {
		code = look.code,
		src = if look.code then nil else look.src,
		tint = look.tint,
		w = glyph,
		h = glyph,
		shrink = 0,
		aria_hidden = true,
	}
	if props.bare then
		return svg
	end
	return ui.column {
		w = size,
		h = size,
		shrink = 0,
		rounded = ui.raw(size * 0.25, "a mark tile's radius scales with it"),
		items = "center",
		justify = "center",
		bg = look.bg,
		aria_hidden = true,
		svg,
	}
end

return setmetatable(M, {
	__call = function(_self: any, props: Props): Node
		return M.Mark(props)
	end,
}) :: any
