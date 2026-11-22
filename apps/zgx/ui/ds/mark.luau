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
export type Props = { name: (Name | string | () -> (Name | string)?)?, size: number?, bare: boolean?, label: (Label | false)? }

local function registry(name: string): boolean
	return string.sub(name, 1, 4) == "acp."
end

local function file(name: string): string?
	local f = FILES[name :: Name]
	if not f then
		return nil
	end
	return if string.find(f, "%.%a+$") then `assets/icons/{f}` else `assets/icons/{f}.svg`
end

-- A mark's picture at `side`: a raster drawn as it is, an SVG tinted when
-- it's one ink and `tint` is given.
local function picture(name: string, side: number, tint: string?, given: (Label | false)?): Node?
	local src = file(name)
	if not src then
		return nil
	end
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
		tint = if MONO[name :: Name] then tint else nil,
		w = side,
		h = side,
		shrink = 0,
		role = role,
		label = label,
		aria_hidden = hidden,
	}
end

local function draw_bare(name: any, size: number, given: (Label | false)?): Node
	if type(name) ~= "string" or name == "" or registry(name) then
		return RegistryMark { harness = if type(name) == "string" then name else "", size = size, bare = true }
	end
	local node = picture(name, size, "currentColor", given)
	if node then
		return node
	end
	return RegistryMark { harness = name, size = size, bare = true }
end

local function draw_tiled(name: any, size: number, given: (Label | false)?): Node
	if type(name) ~= "string" or name == "" or registry(name) then
		return RegistryMark { harness = if type(name) == "string" then name else "", size = size }
	end
	local node = picture(name, size * (GLYPH_OF[name] or GLYPH), nil, if given == false then false else nil)
	if not node then
		return RegistryMark { harness = name, size = size }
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
		role = if given then "img" else nil,
		label = if given then given else nil,
		aria_hidden = if given == false then true else nil,
		node,
	}
end

return function(props: Props): Node
	local size = props.size or 40
	local name = props.name
	if props.bare then
		if type(name) ~= "function" then
			return draw_bare(name, size, props.label)
		end
		return ui.presence(function(): string
			local now = (name :: any)()
			return if type(now) == "string" then now else ""
		end, function(now: string): Node
			return draw_bare(now, size, props.label)
		end)
	end
	if type(name) == "function" then
		return ui.presence(function(): string
			local now = (name :: any)()
			return if type(now) == "string" then now else ""
		end, function(now: string): Node
			return draw_tiled(now, size, props.label)
		end)
	end
	return draw_tiled(name, size, props.label)
end
