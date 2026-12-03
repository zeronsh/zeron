local M = {}

local BACKTICK, TILDE, DOLLAR, SLASH, NEWLINE, SPACE, TAB, BRACKET = 96, 126, 36, 92, 10, 32, 9, 91
local ZERON_LINK = "^%[[^%]\n]*%]%(zeron%-[%a]+:[^%)%s]*%)"
local SPECIAL = "[\n\\%[`%$]"
local DEFINITION = "^[ \t>%-%+%*%d%.%)]*%[[^%]\n]+%]:"
local HTML = "^[ \t>%-%+%*%d%.%)]*<[%a!%?/]"

local function blank(b: number?): boolean
	return b == nil or b == SPACE or b == TAB or b == NEWLINE
end

local function digit(b: number?): boolean
	return b ~= nil and b >= 48 and b <= 57
end

local function starts_block(b: number?): boolean
	if b == nil then
		return false
	end
	return (b >= 65 and b <= 90)
		or (b >= 97 and b <= 122)
		or b >= 128
		or b == 35
		or b == BACKTICK
		or b == TILDE
		or b == DOLLAR
		or b == 33
		or b == 34
		or b == 39
		or b == 40
		or b == 124
end

local function inline_code(tex: string): string
	local longest = 0
	for run in string.gmatch(tex, "`+") do
		longest = math.max(longest, #run)
	end
	local fence = string.rep("`", longest + 1)
	local body = `${tex}$`
	return `{fence}{body}{fence}`
end

type Tick = { run: string, next: number }
type Fence = { i: number, mark: number, run: number, at: number }
export type Scan = {
	src: string,
	out: { string },
	on: number,
	made: number,
	i: number,
	from: number,
	rest: string,
	ticks: { Tick },
	nt: number,
	fence: Fence?,
	lines: number,
	line_fence: { mark: number, run: number }?,
	fences: { { from: number, to: number } },
	cut: number,
	cut_at: number,
	whole: boolean,
}

function M.scan(): Scan
	return {
		src = "",
		out = {},
		on = 0,
		made = 0,
		i = 1,
		from = 1,
		rest = "",
		ticks = {},
		nt = 0,
		fence = nil,
		lines = 1,
		line_fence = nil,
		fences = {},
		cut = 0,
		cut_at = 1,
		whole = false,
	}
end

local function distant(src: string, at: number): boolean
	return string.find(src, DEFINITION, at) ~= nil or string.find(src, HTML, at) ~= nil
end

local function read(st: Scan)
	local src = st.src
	local n = #src
	local out = st.out
	for k = st.on + 1, st.made do
		out[k] = nil
	end
	local on = st.on
	local i, from = st.i, st.from
	local ticks, nt = st.ticks, st.nt
	for k = nt + 1, #ticks do
		ticks[k] = nil
	end
	local was_fence = st.fence
	local fence: Fence? = nil
	local whole = st.whole
	local cut, cut_at = st.cut, st.cut_at
	local fences = st.fences
	local function fenced(at: number): boolean
		for _, f in fences do
			if at > f.from and at <= f.to then
				return true
			end
		end
		return false
	end
	local reach = 0
	local ci, cfrom, con, cnt = i, from, on, nt
	local function flush(to: number)
		if to >= from then
			on += 1
			out[on] = string.sub(src, from, to)
		end
	end
	while true do
		if reach < i and reach <= n then
			if
				not whole
				and i > 2
				and i <= n
				and string.byte(src, i - 1) == NEWLINE
				and string.byte(src, i - 2) == NEWLINE
				and starts_block(string.byte(src, i))
				and not fenced(i)
			then
				flush(i - 1)
				from = i
				cut, cut_at = on, i
			end
			ci, cfrom, con, cnt = i, from, on, nt
		end
		if i > n then
			break
		end
		local b = string.byte(src, i)
		if i == 1 or string.byte(src, i - 1) == NEWLINE then
			local lead = string.match(src, "^ ? ? ?", i) or ""
			local mark = string.byte(src, i + #lead)
			reach = math.max(reach, i + #lead)
			if mark == BACKTICK or mark == TILDE then
				local run = string.match(src, if mark == BACKTICK then "^`+" else "^~+", i + #lead) or ""
				reach = math.max(reach, i + #lead + #run)
				if #run >= 3 then
					local at: number?
					local open = was_fence
					if open and open.i == i and open.mark == mark and open.run == #run then
						at = open.at
					else
						at = string.find(src, "\n", i, true)
						if at and mark == BACKTICK and string.find(string.sub(src, i + #lead + #run, at), "`", 1, true) then
							whole = true
							cut, cut_at = 0, 1
						end
					end
					local last = at
					while at do
						last = at
						local line = string.match(src, "^[^\n]*", at + 1) or ""
						local close = string.match(line, if mark == BACKTICK then "^ ? ? ?(`+)%s*$" else "^ ? ? ?(~+)%s*$")
						if close and #close >= #run then
							at = at + #line + 1
							break
						end
						at = string.find(src, "\n", at + 1, true)
					end
					if at then
						reach = math.max(reach, at)
						i = at
					else
						reach = n + 1
						if last then
							fence = { i = i, mark = mark, run = #run, at = last }
						end
						i = n + 1
					end
					continue
				end
			end
		end
		if b == SLASH then
			reach = math.max(reach, i)
			i += 2
		elseif b == BRACKET and string.match(src, ZERON_LINK, i) then
			i += #(string.match(src, ZERON_LINK, i) :: string)
			reach = math.max(reach, i - 1)
		elseif b == BRACKET then
			local close = string.find(src, "[%]\n]", i + 1)
			if close and string.byte(src, close) ~= NEWLINE then
				close = string.find(src, "[%)%s]", close + 1)
			end
			reach = math.max(reach, close or n + 1)
			i = string.find(src, SPECIAL, i + 1) or n + 1
		elseif b == BACKTICK then
			local run = string.match(src, "^`+", i) or "`"
			reach = math.max(reach, i + #run)
			local next = i + #run
			local close = string.find(src, run, next, true)
			while close and string.byte(src, close + #run) == BACKTICK do
				next = close + #run + 1
				close = string.find(src, run, next, true)
			end
			if close then
				i = close + #run
				reach = math.max(reach, i)
			else
				if string.find(src, "\n\n", i + #run, true) then
					nt += 1
					ticks[nt] = { run = run, next = next }
				else
					reach = n + 1
				end
				i += #run
			end
		elseif b == DOLLAR then
			reach = math.max(reach, i + 1)
			if string.byte(src, i + 1) == DOLLAR then
				local close = string.find(src, "$$", i + 2, true)
				if not close then
					reach = n + 1
					break
				end
				local tex = string.match(string.sub(src, i + 2, close - 1), "^%s*(.-)%s*$") or ""
				flush(i - 1)
				local before = if on > 0 then out[on] else ""
				local lead = if before == "" or string.sub(before, -1) == "\n" then "" else "\n"
				local after = string.byte(src, close + 2)
				local trail = if after == nil or after == NEWLINE then "" else "\n"
				on += 1
				out[on] = `{lead}\`\`\`math\n{tex}\n\`\`\`{trail}`
				reach = math.max(reach, close + 2)
				i = close + 2
				from = i
			elseif not blank(string.byte(src, i + 1)) then
				local j = i + 1
				local found = nil
				while j <= n do
					local c = string.byte(src, j)
					if c == SLASH then
						j += 2
					elseif c == DOLLAR then
						if not blank(string.byte(src, j - 1)) and not digit(string.byte(src, j + 1)) then
							found = j
						end
						break
					elseif c == NEWLINE and string.byte(src, j + 1) == NEWLINE then
						break
					else
						j += 1
					end
				end
				reach = math.max(reach, if j > n then n + 1 else j + 1)
				if found then
					flush(i - 1)
					on += 1
					out[on] = inline_code(string.sub(src, i + 1, found - 1))
					i = found + 1
					from = i
				else
					i += 1
				end
			else
				i += 1
			end
		else
			reach = math.max(reach, i)
			i = if b == NEWLINE then i + 1 else string.find(src, SPECIAL, i + 1) or n + 1
		end
	end
	st.made = on
	st.rest = if from <= n then string.sub(src, from, n) else ""
	st.i, st.from, st.on, st.nt = ci, cfrom, con, cnt
	st.fence = fence
	st.cut, st.cut_at, st.whole = cut, cut_at, whole
end

local function look_at_lines(st: Scan, src: string)
	local at = st.lines
	while not st.whole do
		local eol = string.find(src, "\n", at, true)
		local fence = st.line_fence
		if fence then
			if not eol then
				break
			end
			local line = string.sub(src, at, eol - 1)
			local close = string.match(line, if fence.mark == BACKTICK then "^ ? ? ?(`+)%s*$" else "^ ? ? ?(~+)%s*$")
			if close and #close >= fence.run then
				st.line_fence = nil
				st.fences[#st.fences].to = eol
			end
		else
			local run = string.match(src, "^ ? ? ?(`+)", at) or string.match(src, "^ ? ? ?(~+)", at)
			local info = if run and eol then string.sub(src, at, eol - 1) else ""
			if run and #run >= 3 and eol and not (string.byte(run, 1) == BACKTICK and string.find(info, "`", string.find(info, run, 1, true) :: number + #run, true)) then
				st.line_fence = { mark = string.byte(run, 1), run = #run }
				table.insert(st.fences, { from = at, to = math.huge })
			elseif distant(src, at) then
				st.whole = true
			end
			if not eol then
				break
			end
		end
		at = (eol :: number) + 1
	end
	st.lines = at
	if st.whole then
		st.cut, st.cut_at = 0, 1
	end
end

local function still_unclosed(st: Scan, src: string): boolean
	local seen = #st.src
	for k = 1, st.nt do
		local t = st.ticks[k]
		local next = math.max(t.next, seen - #t.run + 2)
		local close = string.find(src, t.run, next, true)
		while close and string.byte(src, close + #t.run) == BACKTICK do
			next = close + #t.run + 1
			close = string.find(src, t.run, next, true)
		end
		if close then
			return false
		end
		t.next = next
	end
	return true
end

function M.feed(st: Scan, src: string): boolean
	local goes_on = #src >= #st.src and (st.src == "" or string.find(src, st.src, 1, true) == 1)
	local over = not goes_on or not still_unclosed(st, src)
	if over then
		table.clear(st :: any)
		for k, v in M.scan() :: any do
			(st :: any)[k] = v
		end
	end
	st.src = src
	look_at_lines(st, src)
	local fences = st.fences
	while #fences > 0 and fences[1].to < st.cut_at do
		table.remove(fences, 1)
	end
	read(st)
	return over
end

function M.since(st: Scan, piece: number): string
	if piece >= st.made then
		return st.rest
	end
	return table.concat(st.out, "", piece + 1, st.made) .. st.rest
end

function M.prepare(src: string): string
	if not string.find(src, "$", 1, true) then
		return src
	end
	local st = M.scan()
	st.src = src
	read(st)
	return M.since(st, 0)
end

return M
