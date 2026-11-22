local M = {}

local MARKER = "$text.tertiary"
local CODE_WASH = "$zeron.code.wash"
-- A strong run's weight: the theme's `font.weight.semibold`, as a number (a
-- highlight's spans take no tokens, and it runs where no theme is).
local SEMIBOLD = 600

type Props = { [string]: any }
type Mark = { a: number, b: number, p: Props }

type Prefix = { indent: string, marker: string, stop: number, next: string, number: boolean }
local function prefix(line: string): Prefix?
	local indent, bullet, space = string.match(line, "^(%s*)([-*+])(%s+)")
	if indent and bullet and space then
		local stop = #indent + #bullet + #space
		local box = string.match(line, "^%[[ xX]%]%s+", stop + 1)
		if box then
			stop += #box
		end
		return {
			indent = indent,
			marker = bullet,
			stop = stop,
			next = bullet .. space .. (if box then "[ ] " else ""),
			number = false,
		}
	end
	local digits: string?, close: string?
	indent, digits, close, space = string.match(line, "^(%s*)(%d+)([.)])(%s+)")
	if indent and digits and close and space then
		return {
			indent = indent,
			marker = digits .. close,
			stop = #indent + #digits + #close + #space,
			next = tostring((tonumber(digits) :: number) + 1) .. close .. space,
			number = true,
		}
	end
	return nil
end

local function is_rule(line: string): boolean
	local c = string.match(line, "^%s*([-*_])")
	if not c then
		return false
	end
	local count = 0
	for ch in string.gmatch(line, "%S") do
		if ch ~= c then
			return false
		end
		count += 1
	end
	return count >= 3
end

local function inline(line: string, from: number, marks: { Mark })
	local function mark(a: number, b: number, p: Props)
		if b >= a then
			table.insert(marks, { a = a, b = b, p = p })
		end
	end
	local masked = line
	local function mask(a: number, b: number)
		masked = string.sub(masked, 1, a - 1) .. string.rep("\1", b - a + 1) .. string.sub(masked, b + 1)
	end
	local i = from
	while true do
		local s, e = string.find(line, "`+", i)
		if not s or not e then
			break
		end
		local ticks = string.sub(line, s, e)
		local cs, ce = string.find(line, ticks, e + 1, true)
		if not cs or ce == nil then
			break
		end
		if string.sub(line, ce + 1, ce + 1) == "`" then
			i = ce + 1
			continue
		end
		mark(s, e, { color = MARKER })
		mark(e + 1, cs - 1, { bg = CODE_WASH })
		mark(cs, ce, { color = MARKER })
		mask(s, ce)
		i = ce + 1
	end
	local function pairs_of(open: string, pattern: string, face: Props, intraword: boolean)
		local at = from
		while true do
			local s, e = string.find(masked, pattern, at)
			if not s or e == nil then
				break
			end
			local n = #open
			local before = if s > 1 then string.sub(masked, s - 1, s - 1) else ""
			local after = string.sub(masked, e + 1, e + 1)
			if
				not intraword
				and (string.match(before, "[%w]") ~= nil or string.match(after, "[%w]") ~= nil)
			then
				at = s + 1
				continue
			end
			if string.sub(masked, e - n, e - n) == " " then
				at = s + 1
				continue
			end
			mark(s, s + n - 1, { color = MARKER })
			mark(s + n, e - n, face)
			mark(e - n + 1, e, { color = MARKER })
			mask(s, s + n - 1)
			mask(e - n + 1, e)
			at = e + 1
		end
	end
	pairs_of("~~", "~~[^%s~\1].-~~", { strike = true }, true)
	pairs_of("**", "%*%*[^%s%*\1].-%*%*", { weight = SEMIBOLD }, true)
	pairs_of("__", "__[^%s_\1].-__", { weight = SEMIBOLD }, false)
	pairs_of("*", "%*[^%s%*\1][^%*]-%*", { italic = true }, true)
	pairs_of("_", "_[^%s_\1][^_]-_", { italic = true }, false)
end

local function runs(marks: { Mark }): { { any } }
	if #marks == 0 then
		return {}
	end
	local cuts: { number } = {}
	for _, m in marks do
		table.insert(cuts, m.a)
		table.insert(cuts, m.b + 1)
	end
	table.sort(cuts)
	local out: { { any } } = {}
	local last: number? = nil
	for _, c in cuts do
		if last and c > last then
			local p: Props = {}
			local any = false
			for _, m in marks do
				if m.a <= last and m.b >= c - 1 then
					for k, v in m.p do
						p[k] = v
					end
					any = true
				end
			end
			if any then
				local span: { any } = { last, c - 1, p.color or "$text.primary" }
				local s = span :: any
				s.weight, s.italic, s.strike, s.bg = p.weight, p.italic, p.strike, p.bg
				table.insert(out, span)
			end
		end
		last = c
	end
	return out
end

function M.highlight(line: string, state: number): ({ { any } }, number)
	local n = #line
	local fence = string.match(line, "^%s*```") or string.match(line, "^%s*~~~")
	if state ~= 0 then
		if fence then
			return { { 1, math.max(n, 1), MARKER } }, 0
		end
		if n == 0 then
			return {}, state
		end
		return { { 1, n, "$text.primary", bg = CODE_WASH } :: any }, state
	end
	if fence then
		return { { 1, n, MARKER } }, 1
	end
	if n == 0 then
		return {}, 0
	end
	if is_rule(line) then
		return { { 1, n, MARKER } }, 0
	end
	local marks: { Mark } = {}
	local from = 1
	local indent, hashes, space = string.match(line, "^(%s*)(#+)(%s+)")
	if indent and hashes and space and #hashes <= 6 then
		local stop = #indent + #hashes + #space
		table.insert(marks, { a = #indent + 1, b = stop, p = { color = MARKER } })
		table.insert(marks, { a = stop + 1, b = n, p = { weight = SEMIBOLD } })
		from = stop + 1
	else
		local q, gt = string.match(line, "^(%s*)(>%s?)")
		if q and gt then
			table.insert(marks, { a = #q + 1, b = #q + #gt, p = { color = MARKER } })
			from = #q + #gt + 1
		end
		local p = prefix(string.sub(line, from))
		if p then
			local at = from - 1 + #p.indent
			if p.number then
				table.insert(marks, { a = at + 1, b = at + #p.marker, p = { color = MARKER } })
			else
				table.insert(marks, { a = at + 1, b = at + 1, p = { color = MARKER } })
			end
			from = from + p.stop
		end
	end
	inline(line, from, marks)
	return runs(marks), 0
end

local function fences(text: string, upto: number, fence: string): number
	local count, from = 0, 1
	while true do
		local s = string.find(text, fence, from, true)
		if s == nil or s + #fence - 1 > upto then
			return count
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
			count += 1
		end
		local nl = string.find(text, "\n", s + #fence, true)
		if nl == nil then
			return count
		end
		from = nl + 1
	end
end

function M.newline(text: string, a: number, b: number): (number?, number?, string?)
	if a ~= b then
		return nil, nil, nil
	end
	local start = 0
	local hi = a
	while hi > 0 do
		local lo = math.max(1, hi - 1023)
		local after = string.match(string.sub(text, lo, hi), "^.*\n()")
		if after then
			start = lo + after - 2
			break
		end
		hi = lo - 1
	end
	local stop = string.find(text, "\n", a + 1, true)
	local line_end = if stop then stop - 1 else #text
	local line = string.sub(text, start + 1, line_end)
	local p = prefix(line)
	if not p or a < start + p.stop then
		return nil, nil, nil
	end
	if (fences(text, start, "```") + fences(text, start, "~~~")) % 2 == 1 then
		return nil, nil, nil
	end
	if string.match(string.sub(line, p.stop + 1), "^%s*$") then
		return start, line_end, string.sub(p.indent, 1, math.max(0, #p.indent - 2))
	end
	return a, a, "\n" .. p.indent .. p.next
end

return M
