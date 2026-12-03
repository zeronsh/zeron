local M = {}
M.__index = M

M.ELLIPSIS = " ⋯ "

export type Region = { first: number, last: number, closer: string? }
export type Row = {
	line: number,
	from: number,
	to: number,
	extra: number,
	spacer: boolean?,
	more: boolean?,
}
export type Window = {
	first_row: number,
	rows: { Row },
	at: { number },
	text: string,
	first_line: number,
	last_line: number,
	summaries: { [string]: number },
	wrapped: { [string]: { any } },
}

type Block = { line: number, rows: number, given: number }
type Fields = {
	text: string,
	starts: { number },
	n: number,
	top: { number },
	regions: { Region },
	by_first: { [number]: Region },
	folded: { [number]: Region },
	blocks: { [string]: Block },
	cols: number?,
	tab: number,
	breaks: { [number]: { number } },
	win: Window?,
}
export type CodeView = setmetatable<Fields, typeof(M)>

function M.new(text: string): CodeView
	local self: CodeView = setmetatable({
		text = "",
		starts = {} :: { number },
		n = 0,
		top = {} :: { number },
		regions = {} :: { Region },
		by_first = {} :: { [number]: Region },
		folded = {} :: { [number]: Region },
		blocks = {} :: { [string]: Block },
		cols = nil :: number?,
		tab = 8,
		breaks = {} :: { [number]: { number } },
		win = nil :: Window?,
	}, M)
	self:reset(text)
	return self
end

function M.reset(self: CodeView, text: string)
	self.text = text
	local starts = table.create(64) :: { number }
	starts[1] = 0
	local n, at = 1, 0
	while true do
		local nl = string.find(text, "\n", at + 1, true)
		if not nl then
			break
		end
		n += 1
		starts[n] = nl
		at = nl
	end
	self.starts, self.n = starts, n
	self.regions, self.by_first, self.folded = {}, {}, {}
	self.breaks = {}
	self:layout()
end

function M.line_start(self: CodeView, line: number): number
	return self.starts[line]
end

function M.line_end(self: CodeView, line: number): number
	local nxt = self.starts[line + 1]
	return if nxt then nxt - 1 else #self.text
end

function M.line_text(self: CodeView, line: number): string
	return string.sub(self.text, self.starts[line] + 1, self:line_end(line))
end

function M.line_of(self: CodeView, p: number): number
	local starts = self.starts
	local lo, hi = 1, self.n
	while lo < hi do
		local mid = (lo + hi + 1) // 2
		if starts[mid] <= p then
			lo = mid
		else
			hi = mid - 1
		end
	end
	return lo
end

function M.splice(self: CodeView, from: number, to: number, ins: string): boolean
	local text = self.text
	local a, b = self:line_of(from), self:line_of(to)
	self.text = string.sub(text, 1, from) .. ins .. string.sub(text, to + 1)
	local d = #ins - (to - from)
	local added: { number } = {}
	if #ins > 0 then
		local at = 0
		while true do
			local nl = string.find(ins, "\n", at + 1, true)
			if not nl then
				break
			end
			table.insert(added, from + nl)
			at = nl
		end
	end
	local starts = self.starts
	local n = self.n
	local gone, got = b - a, #added
	if got ~= gone then
		table.move(starts, b + 1, n, a + got + 1)
		if got < gone then
			for i = n - (gone - got) + 1, n do
				starts[i] = nil
			end
		end
	end
	for i = 1, got do
		starts[a + i] = added[i]
	end
	n += got - gone
	self.n = n
	if d ~= 0 then
		for i = a + got + 1, n do
			starts[i] += d
		end
	end
	if got ~= gone then
		self:shift(a, b, got - gone)
	end
	return got ~= gone
end

function M.shift(self: CodeView, a: number, b: number, delta: number)
	local function moved(line: number): number
		if line > b then
			return line + delta
		end
		return math.min(line, a + math.max(0, b - a + delta))
	end
	local folded: { [number]: Region } = {}
	for first, r in self.folded do
		if first <= a or first > b then
			local nf = if first > b then first + delta else first
			local nl = moved(r.last)
			if nl > nf then
				folded[nf] = { first = nf, last = nl, closer = r.closer }
			end
		end
	end
	self.folded = folded
	for _, r in self.regions do
		r.first = moved(r.first)
		r.last = moved(r.last)
	end
	self:index_regions()
	for _, block in self.blocks do
		block.line = moved(block.line)
	end
end

function M.index_regions(self: CodeView)
	local by: { [number]: Region } = {}
	for _, r in self.regions do
		if r.last > r.first then
			by[r.first] = r
		end
	end
	self.by_first = by
end

function M.set_regions(self: CodeView, regions: { Region }): boolean
	self.regions = regions
	self:index_regions()
	local folded: { [number]: Region } = {}
	local changed = false
	for first, old in self.folded do
		local r = self.by_first[first]
		if r then
			folded[first] = { first = first, last = r.last, closer = r.closer }
			changed = changed or r.last ~= old.last
		else
			changed = true
		end
	end
	self.folded = folded
	return changed
end

function M.is_folded(self: CodeView, line: number): boolean
	return self.folded[line] ~= nil
end

function M.fold(self: CodeView, line: number): boolean
	local r = self.by_first[line]
	if not r or self.folded[line] then
		return false
	end
	self.folded[line] = { first = r.first, last = r.last, closer = r.closer }
	return true
end

function M.unfold(self: CodeView, line: number): boolean
	if not self.folded[line] then
		return false
	end
	self.folded[line] = nil
	return true
end

function M.fold_all(self: CodeView)
	for first in self.by_first do
		self:fold(first)
	end
end

function M.unfold_all(self: CodeView): boolean
	local any = next(self.folded) ~= nil
	self.folded = {}
	return any
end

function M.region_at(self: CodeView, line: number): Region?
	local best: Region? = nil
	if self.by_first[line] then
		return self.by_first[line]
	end
	for _, r in self.regions do
		if r.first > line then
			break
		end
		if r.last >= line and (not best or r.first > best.first) then
			best = r
		end
	end
	return best
end

function M.open_around(self: CodeView, line: number, to: number?): boolean
	local last = to or line
	local any = false
	for first, r in self.folded do
		if first < last and r.last >= line then
			self.folded[first] = nil
			any = true
		end
	end
	return any
end

local function breaks_of(s: string, cols: number, tab: number): { number }?
	local n = #s
	if n <= cols and not string.find(s, "\t", 1, true) then
		return nil
	end
	local out: { number }? = nil
	local col, i = 0, 1
	local start = 1
	local space = 0
	while i <= n do
		local b = string.byte(s, i)
		local w, len = 1, 1
		if b == 9 then
			w = tab
		elseif b >= 0xF0 then
			w, len = 2, 4
		elseif b >= 0xE0 then
			w, len = 2, 3
		elseif b >= 0xC0 then
			len = 2
		end
		if col + w > cols and i > start then
			local cut = if space > start then space else i
			if not out then
				out = {}
			end
			table.insert(out :: { number }, cut - 1)
			start = cut
			col = 0
			space = 0
			i = cut
		else
			col += w
			i += len
			if b == 32 or b == 44 or b == 40 or b == 91 or b == 123 or b == 47 then
				space = i
			end
		end
	end
	return out
end

function M.layout(self: CodeView)
	local top = self.top
	local n = self.n
	local cols = self.cols
	local folded = self.folded
	local starts = self.starts
	local spacers: { [number]: number }? = nil
	for _, block in self.blocks do
		spacers = spacers or {}
		local s = spacers :: { [number]: number }
		s[block.line] = (s[block.line] or 0) + block.rows
	end
	local breaks: { [number]: { number } } = {}
	local text = self.text
	local r = 0
	local hide_to = 0
	local tab = self.tab
	for i = 1, n do
		top[i] = r
		if i > hide_to then
			r += 1
			if cols then
				local a = starts[i]
				local e = (starts[i + 1] or (#text + 1)) - 1
				if e - a > cols or (e > a and string.byte(text, a + 1) == 9) then
					local b = breaks_of(string.sub(text, a + 1, e), cols, tab)
					if b then
						breaks[i] = b
						r += #b
					end
				end
			end
			if spacers and spacers[i] then
				r += spacers[i]
			end
			local f = folded[i]
			if f then
				hide_to = f.last
			end
		end
	end
	top[n + 1] = r
	for i = #top, n + 2, -1 do
		top[i] = nil
	end
	self.breaks = breaks
end

function M.total_rows(self: CodeView): number
	return self.top[self.n + 1]
end

function M.is_hidden(self: CodeView, line: number): boolean
	return self.top[line] == self.top[line + 1]
end

function M.row_of(self: CodeView, line: number): number
	return self.top[line]
end

function M.line_at(self: CodeView, row: number): number
	local top = self.top
	local lo, hi = 1, self.n
	while lo < hi do
		local mid = (lo + hi + 1) // 2
		if top[mid] <= row then
			lo = mid
		else
			hi = mid - 1
		end
	end
	return lo
end

function M.shown_line(self: CodeView, line: number): number
	if not self:is_hidden(line) then
		return line
	end
	local top = self.top
	local t = top[line]
	local lo, hi = 1, line
	while lo < hi do
		local mid = (lo + hi) // 2
		if top[mid] >= t then
			hi = mid
		else
			lo = mid + 1
		end
	end
	return math.max(1, lo - 1)
end

local function summary(r: Region): string
	local count = r.last - r.first
	local words = if count == 1 then "1 line" else `{count} lines`
	if r.closer then
		return `{M.ELLIPSIS}{r.closer}  {words}`
	end
	return `{M.ELLIPSIS} {words}`
end

function M.window(self: CodeView, from_row: number, to_row: number): Window
	local top, starts, text = self.top, self.starts, self.text
	local n = self.n
	local line = self:line_at(math.max(0, from_row))
	local total = self:total_rows()
	to_row = math.min(to_row, total)
	local rows: { Row } = {}
	local at: { number } = {}
	local parts: { string } = {}
	local count, used = 0, 0
	local summaries: { [string]: number }, wrapped: { [string]: { any } } = {}, {}
	local spacers: { [number]: number } = {}
	for _, block in self.blocks do
		spacers[block.line] = (spacers[block.line] or 0) + block.rows
	end
	local function push(row: Row, s: string)
		count += 1
		rows[count] = row
		at[count] = used
		parts[count] = s
		used += #s + 1
	end
	local first_line = line
	local last_line = line
	while line <= n and top[line] < to_row do
		last_line = line
		local a = starts[line]
		local e = self:line_end(line)
		local folded = self.folded[line]
		local b = self.breaks[line]
		if b then
			local from = 0
			local whole = string.sub(text, a + 1, e)
			for i = 1, #b + 1 do
				local to = b[i] or (e - a)
				local s = string.sub(whole, from + 1, to)
				push({ line = line, from = a + from, to = a + to, extra = 0, more = i > 1 }, s)
				wrapped[s] = { whole, from, to, i == #b + 1 }
				from = to
			end
		else
			local s = string.sub(text, a + 1, e)
			if folded then
				local tail = summary(folded)
				summaries[s .. tail] = #s
				push({ line = line, from = a, to = e, extra = #tail }, s .. tail)
			else
				push({ line = line, from = a, to = e, extra = 0 }, s)
			end
		end
		for _ = 1, spacers[line] or 0 do
			push({ line = line, from = e, to = e, extra = 0, spacer = true }, "")
		end
		line += 1
		if folded then
			line = folded.last + 1
		end
	end
	local win: Window = {
		first_row = top[first_line],
		rows = rows,
		at = at,
		text = table.concat(parts, "\n"),
		first_line = first_line,
		last_line = last_line,
		summaries = summaries,
		wrapped = wrapped,
	}
	self.win = win
	return win
end

local function row_at(win: Window, w: number): number
	local at = win.at
	local lo, hi = 1, #at
	while lo < hi do
		local mid = (lo + hi + 1) // 2
		if at[mid] <= w then
			lo = mid
		else
			hi = mid - 1
		end
	end
	return lo
end
M.row_at = row_at

function M.to_file(self: CodeView, w: number, after: boolean?): number
	local win = self.win :: Window
	local k = row_at(win, w)
	local r = win.rows[k]
	if r.spacer then
		if after then
			while k < #win.rows and win.rows[k].spacer do
				k += 1
			end
			local nxt = win.rows[k]
			return if nxt.spacer then #self.text else nxt.from
		end
		while k > 1 and win.rows[k].spacer do
			k -= 1
		end
		return win.rows[k].to
	end
	return r.from + math.min(w - win.at[k], r.to - r.from)
end

function M.to_window(self: CodeView, p: number): number?
	local win = self.win
	if not win then
		return nil
	end
	local line = self:line_of(p)
	if self:is_hidden(line) then
		line = self:shown_line(line)
		p = self:line_end(line)
	end
	if line < win.first_line or line > win.last_line then
		return nil
	end
	local k = self.top[line] - win.first_row + 1
	local rows = win.rows
	while rows[k + 1] and rows[k + 1].more and rows[k + 1].line == line and rows[k + 1].from <= p do
		k += 1
	end
	return win.at[k] + (p - rows[k].from)
end

function M.to_window_clamped(self: CodeView, p: number): number
	local w = self:to_window(p)
	if w then
		return w
	end
	local win = self.win :: Window
	return if self:line_of(p) < win.first_line then 0 else #win.text
end

return M
