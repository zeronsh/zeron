local Source = require("./math_source")
local Footnotes = require("./footnote_source")
local prepare = Source.prepare

local M = {}

local trays: { [any]: { block: any, list: { any } } } = setmetatable({}, { __mode = "k" }) :: any

local function same(a: { any }, b: { any }): boolean
	if #a ~= #b then
		return false
	end
	for i, v in a do
		if b[i] ~= v then
			return false
		end
	end
	return true
end

local function together(list: { MarkdownBlock }): { MarkdownBlock }
	local out: { MarkdownBlock }? = nil
	local i = 1
	while i <= #list do
		local b = list[i]
		local j = i
		while list[j + 1] and list[j + 1].t == "img" do
			j += 1
		end
		if b.t == "img" and j > i then
			out = out or table.move(list, 1, i - 1, 1, {})
			local members = table.move(list, i, j, 1, {})
			local kept = trays[b]
			if not kept or not same(kept.list, members) then
				kept = { block = { t = "pics", list = members }, list = members }
				trays[b] = kept
			end
			table.insert(out :: any, kept.block)
			i = j + 1
		else
			if out then
				table.insert(out, b)
			end
			i += 1
		end
	end
	return out or list
end
M.together = together

local function alike(a: any, b: any): boolean
	if a == b then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		return false
	end
	for k, v in a do
		if not alike(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

type Stream = {
	scan: Source.Scan,
	breaks: boolean,
	cut: number,
	head: { MarkdownBlock },
	tried: number,
	together: { MarkdownBlock },
	carry: { MarkdownBlock },
	grouped: number,
	has_footnotes: boolean,
	fn_blocks: { MarkdownBlock }?,
}
local streams: { [string]: Stream } = {}
local settled_of: { [any]: number } = setmetatable({}, { __mode = "k" }) :: any
local task_map_of: { [any]: { number } } = setmetatable({}, { __mode = "k" }) :: any
local stream_count = 0

local function stream_of(key: string, breaks: boolean): Stream
	local s = streams[key]
	if s and s.breaks == breaks then
		return s
	end
	if not s then
		stream_count += 1
		if stream_count > 64 then
			streams, stream_count = {}, 1
		end
	end
	local made: Stream = {
		scan = Source.scan(),
		breaks = breaks,
		cut = 0,
		head = {},
		tried = 0,
		together = {},
		carry = {},
		grouped = 0,
		has_footnotes = false,
		fn_blocks = nil,
	}
	streams[key] = made
	return made
end

local function reset_stream(s: Stream)
	s.scan = Source.scan()
	s.cut, s.head, s.tried, s.together, s.carry, s.grouped = 0, {}, 0, {}, {}, 0
	s.fn_blocks = nil
end

local function parse_with_footnotes(text: string, opts: MarkdownOptions): { MarkdownBlock }?
	local extracted = Footnotes.extract(text)
	if not extracted then
		return nil
	end
	local body_opts: MarkdownOptions = { breaks = opts.breaks }
	local parsed_body = Footnotes.hydrate(together(ui.markdown(prepare(extracted.body), body_opts)), extracted.sentinel)
	local out = if #extracted.notes > 0 then table.clone(parsed_body) else parsed_body
	if #extracted.notes > 0 then
		local note_opts: MarkdownOptions = { breaks = opts.breaks }
		local suffix = if extracted.link_defs ~= "" then `\n\n{extracted.link_defs}` else ""
		for i, note in extracted.notes do
			local note_src = prepare(note.body) .. suffix
			local parsed = Footnotes.hydrate(together(ui.markdown(note_src, note_opts)), extracted.sentinel)
			table.insert(out, {
				t = "footnote",
				n = note.n,
				label = note.label,
				first = i == 1,
				refs = note.refs,
				blocks = parsed,
				tasks = note.tasks,
			} :: any)
		end
	end
	if extracted.body_tasks then
		task_map_of[out] = extracted.body_tasks
	end
	return out
end

local function streamed(text: string, o: MarkdownOptions): { MarkdownBlock }
	local s = stream_of(o.key :: string, o.breaks == true)
	if string.find(text, "[^", 1, true) then
		local fn_blocks = parse_with_footnotes(text, o)
		if fn_blocks then
			local prev = if s.has_footnotes then s.fn_blocks else nil
			if prev then
				local kept = 0
				for i = 1, math.min(#prev, #fn_blocks) do
					if alike(prev[i], fn_blocks[i]) then
						fn_blocks[i] = prev[i]
						if kept == i - 1 then
							kept = i
						end
					end
				end
				if kept > 0 then
					settled_of[fn_blocks] = kept
				end
			else
				reset_stream(s)
			end
			s.has_footnotes = true
			s.fn_blocks = fn_blocks
			return fn_blocks
		end
	end
	if s.has_footnotes then
		reset_stream(s)
		s.has_footnotes = false
	end
	local sc = s.scan
	local over = Source.feed(sc, text)
	if over or sc.cut < s.cut then
		s.cut, s.head, s.tried, s.together, s.carry, s.grouped = 0, {}, 0, {}, {}, 0
	end
	local settled = #s.together
	local first = (o :: any).first
	local opts: MarkdownOptions = o
	if first ~= nil and #s.head > 0 then
		opts = table.clone(o) :: any
		;(opts :: any).first = if first > #s.head then first - #s.head else nil
	end
	local blocks = ui.markdown(Source.since(sc, s.cut), opts)
	if sc.cut > s.cut and sc.cut ~= s.tried then
		local pending = false
		for _, b in blocks do
			if b.t == "pending" then
				pending = true
				break
			end
		end
		if not pending then
			s.tried = sc.cut
			local rest = ui.markdown(Source.since(sc, sc.cut), { key = o.key, breaks = o.breaks })
			local k = #blocks - #rest
			local fits = k >= 0
			if fits then
				for j = 1, #rest do
					if not alike(blocks[k + j], rest[j]) then
						fits = false
						break
					end
				end
			end
			if fits then
				table.move(blocks, 1, k, #s.head + 1, s.head)
				s.cut = sc.cut
				blocks = rest
			else
				blocks = ui.markdown(Source.since(sc, s.cut), opts)
			end
		end
	end
	local head, grouped, carry = s.head, s.together, s.carry
	for j = s.grouped + 1, #head do
		local b = head[j]
		if b.t == "img" then
			table.insert(carry, b)
		else
			if #carry > 0 then
				for _, g in together(table.clone(carry)) do
					table.insert(grouped, g)
				end
				table.clear(carry)
			end
			table.insert(grouped, b)
		end
	end
	s.grouped = #head
	if #grouped == 0 and #carry == 0 then
		return together(blocks)
	end
	local joined: { MarkdownBlock } = blocks
	if #carry > 0 then
		joined = table.clone(carry)
		table.move(blocks, 1, #blocks, #carry + 1, joined)
	end
	local tail = together(joined)
	local out = table.create(#grouped + #tail) :: { MarkdownBlock }
	table.move(grouped, 1, #grouped, 1, out)
	table.move(tail, 1, #tail, #grouped + 1, out)
	settled_of[out] = settled
	return out
end

function M.settled(list: { MarkdownBlock }): number
	return settled_of[list] or 0
end

function M.task_map(list: { MarkdownBlock }): { number }?
	return task_map_of[list]
end

function M.parse(text: string, opts: (boolean | MarkdownOptions)?): { MarkdownBlock }
	local o: MarkdownOptions = if type(opts) == "table" then opts else { breaks = opts == true }
	if o.key then
		return streamed(text, o)
	end
	local fn_blocks = parse_with_footnotes(text, o)
	if fn_blocks then
		return fn_blocks
	end
	return together(ui.markdown(prepare(text), o))
end

function M.occurrences(text: string, q: string): { { number } }
	local out: { { number } } = {}
	if q == "" then
		return out
	end
	local hay = string.lower(text)
	local at = 1
	while true do
		local s, e = string.find(hay, q, at, true)
		if not s or not e then
			break
		end
		table.insert(out, { s, e })
		at = e + 1
	end
	return out
end

M.PICTURE = "\0"
function M.words(runs: { MarkdownRun }): string
	local out: { string } = {}
	for _, r in runs do
		table.insert(out, if r.img then M.PICTURE else r.x)
	end
	return table.concat(out)
end

function M.parts(b: MarkdownBlock, out: { string }?): { string }
	local list = out or {}
	if b.t == "p" or b.t == "h" then
		table.insert(list, M.words(b.s))
	elseif b.t == "code" then
		if b.lang ~= "math" then
			table.insert(list, b.text)
		end
	elseif b.t == "ul" or b.t == "ol" then
		for _, item in b.items do
			for _, child in item do
				M.parts(child, list)
			end
		end
	elseif b.t == "quote" then
		for _, child in b.b do
			M.parts(child, list)
		end
	elseif (b :: any).t == "footnote" then
		for _, child in (b :: any).blocks do
			M.parts(child, list)
		end
	elseif b.t == "table" then
		for _, head in b.head do
			table.insert(list, M.words(head))
		end
		for _, row in b.rows do
			for c in b.head do
				table.insert(list, M.words(row[c] or {}))
			end
		end
	end
	return list
end

function M.count(b: MarkdownBlock, q: string): number
	local n = 0
	for _, part in M.parts(b) do
		n += #M.occurrences(part, q)
	end
	return n
end

return M
