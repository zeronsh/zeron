--!strict
-- Ranked search over library catalog rows. Titles, IDs and file names are
-- matched directly; guide, style and look text is matched through the
-- generated ./reference_index (search_index.py), so no asset blob is loaded.
-- Every query word must match a row (title, ID, file name or text). Words of
-- three or more letters also match as prefixes, at a lower score. License
-- and attribution notes are ranked down unless matched exactly.
local M = {}

type Row = { [string]: any }
type Hit = { row: Row, score: number, order: number }
type Index = { v: number, w: number, docs: { string }, stop: string, terms: { [string]: string } }

-- A direct require: hosts resolve "./" from the calling chunk, which a
-- pcall wrapper hides.
local loaded = require("./reference_index")
local index: Index? = if type(loaded) == "table" and loaded.v == 1 then loaded :: any else nil

local EXACT_ID, EXACT_TITLE, TITLE_START = 1000, 900, 200
local TITLE_WORD, TITLE_PREFIX = 80, 40
local ID_WORD, ID_PREFIX = 40, 20
local NAME_WORD, NAME_PREFIX = 15, 8
local TEXT_WORD, TEXT_PREFIX = 2, 1
local MAX_EXPANSIONS = 200
-- License and attribution notes rank below reference pages unless the query
-- names them exactly (ID or title).
local BOILERPLATE = { license = true, licence = true, attribution = true, notice = true, copying = true }
local BOILERPLATE_FACTOR = 0.2

local stop: { [string]: boolean } = {}
local docOf: { [string]: number } = {}
local vocabulary: { string }? = nil
if index then
	for word in string.gmatch(index.stop, "%S+") do stop[word] = true end
	for i, path in index.docs do docOf[path] = i - 1 end
end

local function words(text: string): { string }
	local out = {}
	for w in string.gmatch(string.lower(text), "[%l%d]+") do table.insert(out, w) end
	return out
end

local function trim(s: string): string
	return (string.gsub(string.lower(s), "^%s*(.-)%s*$", "%1"))
end

-- Postings for one term into best[doc] = max(best[doc], score * factor).
local function collect(term: string, factor: number, best: { [number]: number })
	assert(index)
	local list = index.terms[term]
	if not list then return end
	local w = index.w
	for i = 1, #list, w + 1 do
		local doc = tonumber(string.sub(list, i, i + w - 1), 36) :: number
		local score = (tonumber(string.sub(list, i + w, i + w), 36) :: number) * factor
		if score > (best[doc] or 0) then best[doc] = score end
	end
end

local function textScores(word: string): { [number]: number }
	local best: { [number]: number } = {}
	if not index then return best end
	collect(word, TEXT_WORD, best)
	if #word >= 3 then
		if not vocabulary then
			local all = {}
			for term in index.terms do table.insert(all, term) end
			table.sort(all)
			vocabulary = all
		end
		local n = 0
		for _, term in vocabulary :: { string } do
			if #term > #word and string.sub(term, 1, #word) == word then
				collect(term, TEXT_PREFIX, best)
				n += 1
				if n >= MAX_EXPANSIONS then break end
			end
		end
	end
	return best
end

-- Best of an exact or prefix match of word against a word list.
local function wordMatch(word: string, list: { string }, exact: number, prefix: number): number
	local best = 0
	for _, w in list do
		if w == word then return exact end
		if #word >= 3 and string.sub(w, 1, #word) == word then best = prefix end
	end
	return best
end

local function nameWords(path: any): { string }
	if type(path) ~= "string" then return {} end
	local parent, file = string.match(path, "([^/]*)/([^/]+)$")
	file = file or path
	file = string.gsub(file :: string, "%.[%w]+$", "")
	return words((parent or "") .. " " .. file)
end

local function isBoilerplate(path: any): boolean
	if type(path) ~= "string" then return false end
	local file = string.match(path, "([^/]+)$") or path
	local stem = string.lower((string.gsub(file, "%.[%w]+$", "")))
	return BOILERPLATE[stem] == true
end

function M.find(entries: { Row }, query: string?, kind: string?): { Row }
	local rows = {}
	for _, row in entries do
		if kind == nil or kind == "" or row.kind == kind then table.insert(rows, row) end
	end
	local q = trim(query or "")
	if q == "" then return rows end
	local all = words(q)
	local terms = {}
	for _, w in all do
		if not stop[w] then table.insert(terms, w) end
	end
	if #terms == 0 then terms = all end
	if #terms == 0 then return {} end

	local text = {}
	for i, w in terms do text[i] = textScores(w) end

	local scored: { Hit } = {}
	for order, row in rows do
		local id = string.lower(tostring(row.id or ""))
		local title = trim(tostring(row.title or ""))
		local score = 0
		local exact = 0
		if q == id or q == string.match(id, "[^/]+$") then exact += EXACT_ID end
		if q == title then
			exact += EXACT_TITLE
		elseif #q >= 2 and string.sub(title, 1, #q) == q then
			score += TITLE_START
		end
		local titleWords = words(title)
		local idWords = words(id)
		local names = nameWords(row.path)
		local doc = if type(row.path) == "string" then docOf[row.path] else nil
		local matched = true
		for i, w in terms do
			local s = math.max(wordMatch(w, titleWords, TITLE_WORD, TITLE_PREFIX), wordMatch(w, idWords, ID_WORD, ID_PREFIX))
				+ wordMatch(w, names, NAME_WORD, NAME_PREFIX)
				+ (if doc then text[i][doc] or 0 else 0)
			if s <= 0 then
				matched = false
				break
			end
			score += s
		end
		if matched then
			if exact == 0 and isBoilerplate(row.path) then score *= BOILERPLATE_FACTOR end
			table.insert(scored, { row = row, score = score + exact, order = order })
		end
	end
	table.sort(scored, function(a: Hit, b: Hit): boolean
		if a.score ~= b.score then return a.score > b.score end
		return a.order < b.order
	end)
	local out: { Row } = {}
	for i, s in scored do out[i] = s.row end
	return out
end

return M
