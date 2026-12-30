local map = require("@self/file_icons_map")

local folders = map.folders :: { [string]: string }
local names = map.names :: { [string]: string }
local extensions = map.extensions :: { [string]: string }

local cache: { [string]: string } = {}

local function of(name: string, dir: boolean?): string
	local key = if dir then "/" .. name else name
	local hit = cache[key]
	if hit then
		return hit
	end
	local lower = string.lower(name)
	local found: string?
	if dir then
		found = folders[lower] or map.folder
	else
		found = names[lower]
		if not found then
			local i = string.find(lower, ".", 2, true)
			while i and not found do
				found = extensions[string.sub(lower, i + 1)]
				i = string.find(lower, ".", i + 1, true)
			end
		end
	end
	local icon: string = found or map.file
	cache[key] = icon
	return icon
end

export type Props = { read name: string | () -> string, read dir: (boolean | () -> boolean)?, read size: number? }

local function component(props: Props): Node
	local size = props.size or 16
	local name, dir = props.name, props.dir
	local function icon(): string
		local n = if type(name) == "function" then name() else name
		local d = if type(dir) == "function" then dir() else dir
		return of(n, d == true)
	end
	local function svg(set: string, opacity: string): Node
		return ui.svg {
			src = if type(name) == "function" or type(dir) == "function"
				then function(): string
					return `assets/icons/files/{set}/{icon()}.svg`
				end
				else `assets/icons/files/{set}/{icon()}.svg`,
			w = size,
			h = size,
			absolute = true,
			left = 0,
			top = 0,
			opacity = opacity,
		}
	end
	return ui.div {
		w = size,
		h = size,
		shrink = 0,
		relative = true,
		aria_hidden = true,
		svg("light", "$zeron.files.light"),
		svg("dark", "$zeron.files.dark"),
	}
end

return setmetatable({ of = of }, {
	__call = function(_, props: Props): Node
		return component(props)
	end,
})
