--!strict
-- (design-lab p08) The icon families the Lab can draw offline, by full name
-- ("set:name"), with search for the icon browser. The service resolves icon
-- nodes through `svg` (engine/icons.luau, patched by parity/p08_shapes_layout.py).
-- The window browses them (tab/icon_browser_p08.luau).
--
--   Catalog.families()                   { { id, label, count } }
--   Catalog.svg("lucide:heart")          SVG text, or nil
--   Catalog.search(query, family, limit) { { name = "lucide:heart", label = "heart" } }
--   Catalog.weight_scale(weight)         stroke multiplier for a file weight (100-900)
--
-- `lucide` is the generated offline subset (engine/icon_sets_p08.luau), and
-- older the reference editor names such as `home` resolve through its aliases. `zeron` is the
-- Lab's own UI set (engine/local_icons.luau). the format's other families (Material
-- Symbols, Phosphor, Feather) need their fonts and stay unresolved offline.

local Lucide: any = require("./icon_sets_p08")
local Local: any = require("./local_icons")

local M = {}

M.DEFAULT = "lucide:heart"
M.DEFAULT_FAMILY = "lucide"

local zeron_names: { string }? = nil
local function zeron_list(): { string }
	if zeron_names then
		return zeron_names
	end
	local out = {}
	for name in pairs(Local) do
		if type(name) == "string" then
			table.insert(out, name)
		end
	end
	table.sort(out)
	zeron_names = out
	return out
end

-- The generated set, read on first use: name -> { elements, search tags }.
local lucide_rows: { [string]: { string } }? = nil
local lucide_names: { string }? = nil
local function rows(): { [string]: { string } }
	if lucide_rows then
		return lucide_rows
	end
	local out, names = {}, {}
	for line in string.gmatch(Lucide.DATA or "", "[^\n]+") do
		local name, tags, body = string.match(line, "^([^|]+)|([^|]*)|(.*)$")
		if name then
			out[name] = { body :: string, tags :: string }
			table.insert(names, name)
		end
	end
	table.sort(names)
	lucide_rows, lucide_names = out, names
	return out
end
local function lucide_list(): { string }
	rows()
	return lucide_names :: { string }
end

-- One encoded element as markup (gen_p08_icons.py `element`).
local SHAPES: { [string]: { string } } = {
	c = { "circle", "cx", "cy", "r" },
	r = { "rect", "width", "height", "x", "y", "rx" },
	R = { "rect", "x", "y", "width", "height", "rx" },
	l = { "line", "x1", "x2", "y1", "y2" },
	e = { "ellipse", "cx", "cy", "rx", "ry" },
}
local function element(e: string): string
	local k, rest = string.sub(e, 1, 1), string.sub(e, 2)
	if k == "p" then
		return `<path d="{rest}"/>`
	end
	local shape = SHAPES[k]
	if not shape then
		return e
	end
	local v = string.split(rest, " ")
	local parts = { "<" .. shape[1] }
	for i = 2, #shape do
		table.insert(parts, ` {shape[i]}="{v[i - 1] or "0"}"`)
	end
	return table.concat(parts) .. "/>"
end
local decoded: { [string]: string } = {}
local function inner(name: string): string?
	local done = decoded[name]
	if done then
		return done
	end
	local row = rows()[name]
	if not row then
		return nil
	end
	local parts = {}
	for _, e in string.split(row[1], ";") do
		table.insert(parts, element(e))
	end
	local out = table.concat(parts)
	decoded[name] = out
	return out
end
M._inner = inner

function M.families(): { { id: string, label: string, count: number } }
	return {
		{ id = "lucide", label = "Lucide", count = #lucide_list() },
		{ id = "zeron", label = "Zeron", count = #zeron_list() },
	}
end

function M.split(full: string): (string?, string?)
	local set, name = string.match(full, "^([%w%-]+):([%w%-]+)$")
	return set, name
end

local function lucide_svg(name: string): string?
	local body = inner(name)
	if not body then
		local alias = Lucide.ALIASES[name]
		body = if alias then inner(alias) else nil
	end
	if not body then
		return nil
	end
	return Lucide.HEAD .. body .. "</svg>"
end

-- The SVG of a full icon name, or nil when no offline family has it.
function M.svg(full: string): string?
	if type(full) ~= "string" then
		return nil
	end
	local set, name = M.split(full)
	if not set or not name then
		return nil
	end
	if set == "lucide" then
		return lucide_svg(name)
	elseif set == "zeron" then
		local s = Local[name]
		return if type(s) == "string" then s else nil
	end
	return nil
end

-- Whether a full name draws offline (an icon node that shows).
function M.has(full: string): boolean
	return M.svg(full) ~= nil
end

local function words(s: string): string
	return string.lower((string.gsub(s, "[%-_]", " ")))
end

-- Icons of `family` matching `query` (name words first, then tags), at most
-- `limit`. An empty query lists the family in name order.
function M.search(query: string?, family: string?, limit: number?): { { name: string, label: string } }
	local fam = family or M.DEFAULT_FAMILY
	local max = limit or 120
	local q = string.lower((string.gsub(query or "", "^%s*(.-)%s*$", "%1")))
	q = (string.gsub(q, "%s+", " "))
	local names = if fam == "zeron" then zeron_list() else lucide_list()
	local exact, prefix, inside, tagged = {}, {}, {}, {}
	for _, name in names do
		local w = words(name)
		if q == "" then
			table.insert(inside, name)
		elseif w == q or name == q then
			table.insert(exact, name)
		elseif string.sub(w, 1, #q) == q or string.sub(name, 1, #q) == q then
			table.insert(prefix, name)
		elseif string.find(w, q, 1, true) or string.find(name, q, 1, true) then
			table.insert(inside, name)
		elseif fam == "lucide" then
			local row = rows()[name]
			if row and string.find(" " .. row[2] .. " ", q, 1, true) then
				table.insert(tagged, name)
			end
		end
	end
	local out = {}
	for _, list in { exact, prefix, inside, tagged } do
		for _, name in list do
			if #out >= max then
				return out
			end
			table.insert(out, { name = `{fam}:{name}`, label = name })
		end
	end
	return out
end

-- A file icon weight as a stroke multiplier: 400 is the drawing as made.
function M.weight_scale(w: any): number
	if type(w) ~= "number" or w ~= w then
		return 1
	end
	return math.clamp(w, 100, 900) / 400
end

M.WEIGHTS = {
	{ value = 200, label = "Light" },
	{ value = 400, label = "Regular" },
	{ value = 600, label = "Bold" },
}

return M
