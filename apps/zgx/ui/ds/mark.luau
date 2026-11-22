export type Name =
	"zeron"
	| "claude"
	| "openai"
	| "cursor"
	| "grok"
	| "devin"
	| "opencode"
	| "antigravity"
	| "pi"
	| "hermes"
	| "muse"
	| "provider-anthropic"
	| "provider-openai"
	| "provider-openrouter"
	| "provider-gemini"
	| "provider-xai"
	| "provider-deepseek"
	| "nvidia"
	| "moondream"
	| "cohere"

local FILES: { [Name]: string } = {
	zeron = "zeron-mark",
	claude = "claude-mark",
	openai = "openai-mark",
	cursor = "cursor-mark",
	grok = "grok-mark",
	devin = "devin-mark",
	opencode = "opencode-mark-dark",
	antigravity = "antigravity-mark.png",
	pi = "pi-mark",
	hermes = "hermes-mark",
	muse = "muse-mark",
	["provider-anthropic"] = "provider-anthropic",
	["provider-openai"] = "provider-openai",
	["provider-openrouter"] = "provider-openrouter",
	["provider-gemini"] = "provider-gemini",
	["provider-xai"] = "provider-xai",
	["provider-deepseek"] = "provider-deepseek",
	nvidia = "nvidia-mark",
	moondream = "moondream-mark",
	cohere = "cohere-mark",
}

local MONO: { [Name]: boolean } = {
	openai = true,
	grok = true,
	cursor = true,
	devin = true,
	hermes = true,
	["provider-anthropic"] = true,
	["provider-openai"] = true,
	["provider-openrouter"] = true,
	["provider-gemini"] = true,
	["provider-xai"] = true,
	["provider-deepseek"] = true,
}

-- How much of its tile a mark's glyph takes (Zeron's own, the brand's, a
-- little more).
local GLYPH, GLYPH_OF = 0.56, { zeron = 0.62 } :: { [string]: number }

local control = require("@self/control")
local RegistryMark = require("@self/registry_mark")

-- `bare`: the glyph alone, no tile (inline, beside text: a model's chip),
-- and then `name` may be a function the glyph follows. (`name` may be a
-- registry agent's harness, `acp.<id>`, too.)
-- `label`: what assistive technology calls it (an agent's name), where
-- nothing beside it says so, an image of that name; `false`, decoration
-- beside its name, hidden from it.
export type Props = { name: Name | string | () -> (Name | string), size: number?, bare: boolean?, label: (Label | false)? }

local function registry(name: string): boolean
	return string.sub(name, 1, 4) == "acp."
end

local function file(name: Name): string
	local f = FILES[name]
	return if string.find(f, "%.%a+$") then `assets/icons/{f}` else `assets/icons/{f}.svg`
end

-- A mark's picture at `side`: a raster drawn as it is, an SVG tinted when
-- it's one ink and `tint` is given.
local function picture(name: Name, side: number, tint: string?, given: (Label | false)?): Node
	local src = file(name)
	local role = if given then "img" else nil
	local label: Label? = if given then given else nil
	local hidden = if given == false then true else nil
	if string.sub(src, -4) == ".png" then
		return ui.image {
			src = src,
			w = side,
			h = side,
			shrink = 0,
			fit = "contain",
			role = role,
			label = label,
			aria_hidden = hidden,
		}
	end
	return ui.svg {
		src = src,
		tint = if MONO[name] then tint else nil,
		w = side,
		h = side,
		shrink = 0,
		role = role,
		label = label,
		aria_hidden = hidden,
	}
end

return function(props: Props): Node
	local size = props.size or 40
	local name = props.name
	if props.bare then
		if type(name) ~= "function" then
			if registry(name :: string) then
				return RegistryMark { harness = name :: string, size = size, bare = true }
			end
			return picture(name :: Name, size, "currentColor", props.label)
		end
		return ui.presence(name :: any, function(now: string): Node
			if registry(now) then
				return RegistryMark { harness = now, size = size, bare = true }
			end
			return picture(now :: Name, size, "currentColor", props.label)
		end)
	end
	assert(type(name) == "string", "a tiled mark takes a name, not a function")
	if registry(name :: string) then
		return RegistryMark { harness = name :: string, size = size }
	end
	return ui.column {
		w = size,
		h = size,
		-- The tile's corner is a quarter of its size, whatever the size.
		rounded = control.tile_radius(size),
		items = "center",
		justify = "center",
		bg = "$zeron.mark.bg",
		border = control.HAIRLINE,
		border_color = "$zeron.mark.border",
		shadow = "$shadow.sm",
		role = if props.label then "img" else nil,
		label = if props.label then props.label else nil,
		aria_hidden = if props.label == false then true else nil,
		picture(name :: Name, size * (GLYPH_OF[name :: string] or GLYPH), nil, if props.label == false then false else nil),
	}
end
