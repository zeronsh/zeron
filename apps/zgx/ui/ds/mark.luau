export type Name =
	"claude"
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
	| "droid"

local FILES: { [Name]: string } = {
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
	droid = "droid-mark",
}

local MONO: { [Name]: boolean } = {
	openai = true,
	grok = true,
	cursor = true,
	devin = true,
	hermes = true,
	droid = true,
	["provider-anthropic"] = true,
	["provider-openai"] = true,
	["provider-openrouter"] = true,
	["provider-gemini"] = true,
	["provider-xai"] = true,
	["provider-deepseek"] = true,
}

local RegistryMark = require("@self/registry_mark")

export type Props = { name: Name | string | () -> (Name | string), size: number?, bare: boolean? }

local function registry(name: string): boolean
	return string.sub(name, 1, 4) == "acp."
end

local function file(name: Name): string
	local f = FILES[name]
	return if string.find(f, "%.%a+$") then `assets/icons/{f}` else `assets/icons/{f}.svg`
end

local function picture(name: Name, side: number, tint: string?): Node
	local src = file(name)
	if string.sub(src, -4) == ".png" then
		return ui.image { src = src, w = side, h = side, shrink = 0, fit = "contain" }
	end
	return ui.svg { src = src, tint = if MONO[name] then tint else nil, w = side, h = side, shrink = 0 }
end

return function(props: Props): Node
	local size = props.size or 40
	local name = props.name
	if props.bare then
		if type(name) ~= "function" then
			if registry(name :: string) then
				return RegistryMark { harness = name :: string, size = size, bare = true }
			end
			return picture(name :: Name, size, "currentColor")
		end
		return ui.presence(name :: any, function(now: string): Node
			if registry(now) then
				return RegistryMark { harness = now, size = size, bare = true }
			end
			return picture(now :: Name, size, "currentColor")
		end)
	end
	assert(type(name) == "string", "a tiled mark takes a name, not a function")
	if registry(name :: string) then
		return RegistryMark { harness = name :: string, size = size }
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
		picture(name :: Name, size * 0.56, nil),
	}
end
