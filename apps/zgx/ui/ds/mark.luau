export type Name =
	"claude"
	| "openai"
	| "cursor"
	| "grok"
	| "devin"
	| "opencode"
	| "antigravity"
	| "pi"
	| "omp"
	| "hermes"
	| "muse"
	| "provider-anthropic"
	| "provider-openai"
	| "provider-openrouter"
	| "provider-trustedrouter"
	| "provider-gemini"
	| "provider-xai"
	| "provider-deepseek"
	| "nvidia"
	| "moondream"
	| "cohere"

local FILES: { [Name]: string } = {
	claude = "claude-mark",
	openai = "openai-mark",
	cursor = "cursor-mark",
	grok = "grok-mark",
	devin = "devin-mark",
	opencode = "opencode-mark-dark",
	antigravity = "antigravity-mark.png",
	pi = "pi-mark",
	omp = "omp-mark",
	hermes = "hermes-mark",
	muse = "muse-mark",
	["provider-anthropic"] = "provider-anthropic",
	["provider-openai"] = "provider-openai",
	["provider-openrouter"] = "provider-openrouter",
	["provider-trustedrouter"] = "provider-trustedrouter",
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
	omp = true,
	["provider-anthropic"] = true,
	["provider-openai"] = true,
	["provider-openrouter"] = true,
	["provider-trustedrouter"] = true,
	["provider-gemini"] = true,
	["provider-xai"] = true,
	["provider-deepseek"] = true,
}

local RegistryMark = require("@self/registry_mark")

export type Props = { name: (Name | string | () -> (Name | string)?)?, size: number?, bare: boolean? }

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

local function picture(name: string, side: number, tint: string?): Node?
	local src = file(name)
	if not src then
		return nil
	end
	if string.sub(src, -4) == ".png" then
		return ui.image { src = src, w = side, h = side, shrink = 0, fit = "contain" }
	end
	return ui.svg { src = src, tint = if MONO[name :: Name] then tint else nil, w = side, h = side, shrink = 0 }
end

local function draw_bare(name: any, size: number): Node
	if type(name) ~= "string" or name == "" or registry(name) then
		return RegistryMark { harness = if type(name) == "string" then name else "", size = size, bare = true }
	end
	local node = picture(name, size, "currentColor")
	if node then
		return node
	end
	return RegistryMark { harness = name, size = size, bare = true }
end

local function draw_tiled(name: any, size: number): Node
	if type(name) ~= "string" or name == "" or registry(name) then
		return RegistryMark { harness = if type(name) == "string" then name else "", size = size }
	end
	local node = picture(name, size * 0.56, nil)
	if not node then
		return RegistryMark { harness = name, size = size }
	end
	return ui.column {
		w = size,
		h = size,
		rounded = ui.raw(size * 0.25, "a mark tile's radius scales with it"),
		items = "center",
		justify = "center",
		bg = "$zeron.mark.bg",
		border = 1,
		border_color = "$zeron.mark.border",
		shadow = "$shadow.sm",
		node,
	}
end

return function(props: Props): Node
	local size = props.size or 40
	local name = props.name
	if props.bare then
		if type(name) ~= "function" then
			return draw_bare(name, size)
		end
		return ui.presence(function(): string
			local now = (name :: any)()
			return if type(now) == "string" then now else ""
		end, function(now: string): Node
			return draw_bare(now, size)
		end)
	end
	if type(name) == "function" then
		return ui.presence(function(): string
			local now = (name :: any)()
			return if type(now) == "string" then now else ""
		end, function(now: string): Node
			return draw_tiled(now, size)
		end)
	end
	return draw_tiled(name, size)
end
