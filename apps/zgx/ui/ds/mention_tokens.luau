local markdown = require("@ds/markdown_edit")
local Icon = require("@ds/icon")

local M = {}

-- A token's name weight: the theme's `font.weight.medium`, as a number (a
-- highlight's spans take no tokens, and it runs where no theme is).
local MEDIUM = 500

export type Trigger = "@" | "/" | "$"
export type Item = {
	value: string,
	label: string,
	detail: string?,
	file: boolean?,
	dir: boolean?,
	icon: Icon.Name?,
}
export type Sources = { [string]: { Item }? }
export type Token = { trigger: Trigger, query: string, from: number, to: number }

local WORD = "[%w%./_:%-]"

local REACH = 1024

local function fenced(text: string, upto: number): boolean
	local fences, from = 0, 1
	while true do
		local s = string.find(text, "```", from, true)
		if s == nil or s + 2 > upto then
			break
		end
		local i = s - 1
		while i >= 1 do
			local c = string.byte(text, i)
			if c == 10 or (c ~= 32 and (c < 9 or c > 13)) then
				break
			end
			i -= 1
		end
		if i < 1 or string.byte(text, i) == 10 then
			fences += 1
		end
		local nl = string.find(text, "\n", s + 3, true)
		if nl == nil then
			break
		end
		from = nl + 1
	end
	return fences % 2 == 1
end

function M.token(text: string, caret: number): Token?
	if type(text) ~= "string" then
		return nil
	end
	caret = math.clamp(caret or 0, 0, #text)
	local lo = math.max(1, caret - REACH + 1)
	local near = string.sub(text, lo, caret)
	local line = string.match(near, "^.*\n()")
	local base = lo - 1 + (if line then line - 1 else 0)
	local before = if line then string.sub(near, line) else near
	local function starts(at: number): boolean
		local prev = if at > 1 then string.sub(before, at - 1, at - 1) else ""
		return prev == "" or string.match(prev, "[%s%(%[{>]") ~= nil
	end
	local function ends(chars: string): number
		local rest = string.match(string.sub(text, caret + 1, caret + REACH), "^" .. chars .. "*") or ""
		return caret + #rest
	end
	local at = #before
	while at > 0 do
		local ch = string.sub(before, at, at)
		if not string.match(ch, WORD) then
			break
		end
		at -= 1
	end
	local trigger = string.sub(before, at, at)
	if (trigger == "@" or trigger == "$") and starts(at) then
		local query = string.sub(before, at + 1)
		local to = ends(WORD)
		if trigger == "$" and string.match(string.sub(text, base + at + 1, to), "^%d") then
			return nil
		end
		if fenced(text, base + at) then
			return nil
		end
		return { trigger = trigger :: Trigger, query = query, from = base + at - 1, to = to }
	end
	local s = string.find(before, "/[%w%._:%-]*$")
	if s and starts(s) and not fenced(text, base + s) then
		return { trigger = "/", query = string.sub(before, s + 1), from = base + s - 1, to = ends("[%w%._:%-]") }
	end
	return nil
end

function M.pick(text: string, caret: number, item: Item, sources: Sources): (number?, number?, string?, string?)
	local t = M.token(text, caret)
	if not t then
		return nil, nil, nil, nil
	end
	if (item :: any).consume then
		return t.from, t.to, "", ""
	end
	local list = if sources then sources[t.trigger] else nil
	local word = if item.file then M.short(list or {}, item) else item.value
	local token = `{t.trigger}{word}`
	local after = string.sub(text, t.to + 1, t.to + 1)
	local replacement = if after == " " then token else `{token} `
	return t.from, t.to, replacement, token
end

local lower_cache: { [Item]: { label: string, value: string } } = setmetatable({}, { __mode = "k" }) :: any

function M.filter(items: { Item }, query: string): { Item }
	if type(items) ~= "table" then
		return {}
	end
	local q = string.lower(query or "")
	if q == "" then
		return items
	end
	local qlen = #q
	local starts: { Item } = {}
	local holds: { Item } = {}
	for _, it in items do
		local cached = lower_cache[it]
		if not cached then
			local raw_label = if type(it.label) == "string" then it.label else ""
			local raw_value = if type(it.value) == "string" then it.value else ""
			local label = string.lower(raw_label)
			local value = if raw_value == raw_label then label else string.lower(raw_value)
			cached = { label = label, value = value }
			lower_cache[it] = cached
		end
		local label, value = cached.label, cached.value
		if string.sub(label, 1, qlen) == q or string.sub(value, 1, qlen) == q then
			table.insert(starts, it)
		elseif string.find(label, q, 1, true) or string.find(value, q, 1, true) then
			table.insert(holds, it)
		end
	end
	for _, it in holds do
		table.insert(starts, it)
	end
	return starts
end

local function path_tail(path: string, parts: number): string
	local len = #path
	local end_pos = len
	while end_pos > 0 and string.byte(path, end_pos) == 47 do
		end_pos -= 1
	end
	if end_pos == 0 then
		return ""
	end
	local found = 0
	local i = end_pos
	local seg_start = end_pos
	while i >= 1 do
		if string.byte(path, i) == 47 then
			found += 1
			if found == parts then
				break
			end
			while i > 1 and string.byte(path, i - 1) == 47 do
				i -= 1
			end
		else
			seg_start = i
		end
		i -= 1
	end
	local slice = string.sub(path, seg_start, end_pos)
	if string.find(slice, "//", 1, true) then
		local segments: { string } = {}
		for seg in string.gmatch(path, "[^/]+") do
			table.insert(segments, seg)
		end
		local from = math.max(1, #segments - parts + 1)
		return table.concat(segments, "/", from)
	end
	return slice
end

function M.short(items: { Item }, item: Item): string
	if type(item.value) ~= "string" then
		return ""
	end
	local parts = 1
	while parts < 8 do
		local mine = path_tail(item.value, parts)
		local clash = false
		for _, other in items do
			if type(other.value) == "string" and other.value ~= item.value and path_tail(other.value, parts) == mine then
				clash = true
				break
			end
		end
		if not clash then
			return mine
		end
		parts += 1
	end
	return item.value
end

function M.highlight(line: string, state: number): ({ { any } }, number)
	local spans, next = markdown.highlight(line, state)
	if state ~= 0 then
		return spans, next
	end
	local at = 1
	while true do
		local s, e = string.find(line, "[@/$]" .. WORD .. "+", at)
		if not s or not e then
			break
		end
		local from = s
		local token = string.sub(line, s, e)
		local prev = if from > 1 then string.sub(line, from - 1, from - 1) else ""
		local ok = prev == "" or string.match(prev, "[%s%(%[{>]") ~= nil
		local trigger = string.sub(token, 1, 1)
		if ok and trigger == "$" and string.match(token, "^%$%d") then
			ok = false
		end
		if ok and trigger == "/" and string.find(token, "/", 2, true) then
			ok = false
		end
		if ok then
			local last = e
			while last > from and string.match(string.sub(line, last, last), "[%.:,]") do
				last -= 1
			end
			if last > from then
				local ink = if trigger == "@" then "$zeron.composer.token.file" else "$zeron.composer.token.action"
				table.insert(spans, { from, from, "$zeron.composer.token.trigger" } :: any)
				table.insert(spans, { from + 1, last, ink, weight = MEDIUM } :: any)
			end
		end
		at = e + 1
	end
	return spans, next
end

return M
