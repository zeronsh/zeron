export type Look = {
	kind: string,
	mark: string?,
	code: string?,
	src: string?,
	tint: string?,
	bg: string?,
}

local M = {}

M.FALLBACK = "assets/icons/acp-registry.svg"
M.INK = "$text.primary"
M.TILE = "$zeron.secondary.bg"

local MAX = 256 * 1024
local function drawable(svg: string?): boolean
	return type(svg) == "string" and #svg <= MAX and string.find(string.lower(svg), "<svg", 1, true) ~= nil
end

local function own(seed: string?): boolean
	if not seed then
		return false
	end
	local id = string.gsub(seed, "^acp%.", "")
	return string.sub(id, 1, 4) == "own."
end

function M.look(props: { mark: string?, icon: string?, src: string?, seed: string?, bare: boolean? }): Look
	if props.mark then
		return { kind = "builtin", mark = props.mark }
	end
	local tint = if props.bare then "currentColor" else M.INK
	local bg = if props.bare then nil else M.TILE
	if drawable(props.icon) then
		return { kind = "registry", code = props.icon, tint = tint, bg = bg }
	end
	if props.src then
		return { kind = "registry", src = props.src, tint = tint, bg = bg }
	end
	if own(props.seed) then
		return { kind = "initial", bg = bg }
	end
	return { kind = "fallback", src = M.FALLBACK, tint = tint, bg = bg }
end

return M
