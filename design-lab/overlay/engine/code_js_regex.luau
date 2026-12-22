--!nonstrict
-- JavaScript regular expressions for script nodes (code_js.luau), a
-- backtracking matcher over code points.
--
--   local Re = require("./code_js_regex")
--   local prog = Re.compile(source, flags)   -- raises { js_syntax, message }
--   local m = Re.exec(prog, cps, start, tick) -- cps: code points (1-based)
--   -- m: { [0] = s, e, [1] = s1, e1, ... } as 0-based [s, e) pairs, or nil
--
-- Supported: literals and escapes (\n \t \r \v \f \0 \xHH \uHHHH \u{H…}
-- \cX), classes [...] with ranges and \d \w \s inside, . \d \D \w \W \s \S,
-- ^ $ \b \B, groups ( ) (?: ) (?<name> ), back references \1 \k<name>,
-- lookahead (?= ) (?! ), lookbehind (?<= ) (?<! ), alternation, greedy and
-- lazy * + ? {n} {n,} {n,m}; flags g i m s u y (d is accepted). `tick` is
-- called as the matcher works, so a runaway pattern meets the run's limits.
local M = {}

local function fail(msg)
	error({ js_syntax = true, message = "Invalid regular expression: " .. msg }, 0)
end

-- ── code points ──────────────────────────────────────────────────────────

function M.cps(s)
	local out = {}
	local n = 0
	for _, c in utf8.codes(s) do
		n += 1
		out[n] = c
	end
	return out, n
end

local function is_word(c)
	return c and ((c >= 48 and c <= 57) or (c >= 65 and c <= 90) or (c >= 97 and c <= 122) or c == 95)
end
local function is_space(c)
	return c == 32 or (c >= 9 and c <= 13) or c == 0xA0 or c == 0x1680 or (c >= 0x2000 and c <= 0x200A)
		or c == 0x2028 or c == 0x2029 or c == 0x202F or c == 0x205F or c == 0x3000 or c == 0xFEFF
end
local function is_line(c)
	return c == 10 or c == 13 or c == 0x2028 or c == 0x2029
end
local function fold(c)
	if c >= 65 and c <= 90 then return c + 32 end
	if c >= 0xC0 and c <= 0xDE and c ~= 0xD7 then return c + 32 end
	if c >= 0x391 and c <= 0x3A9 then return c + 32 end
	if c >= 0x410 and c <= 0x42F then return c + 32 end
	if c >= 0x400 and c <= 0x40F then return c + 80 end
	return c
end

-- ── the pattern parser ───────────────────────────────────────────────────

local P = {}
P.__index = P

function P:peek(o)
	return self.c[self.i + (o or 0)]
end
function P:take()
	local c = self.c[self.i]
	self.i += 1
	return c
end
function P:eat(ch)
	if self.c[self.i] == ch then
		self.i += 1
		return true
	end
	return false
end

local function hexval(c)
	if not c then return nil end
	if c >= 48 and c <= 57 then return c - 48 end
	if c >= 65 and c <= 70 then return c - 55 end
	if c >= 97 and c <= 102 then return c - 87 end
	return nil
end

function P:hex(count)
	local v = 0
	for _ = 1, count do
		local h = hexval(self:peek())
		if not h then return nil end
		v = v * 16 + h
		self.i += 1
	end
	return v
end

-- A class escape (\d \w \s and negations) as a predicate, or nil.
local SETS = {
	[100] = function(c) return c >= 48 and c <= 57 end,
	[68] = function(c) return not (c >= 48 and c <= 57) end,
	[119] = function(c) return is_word(c) end,
	[87] = function(c) return not is_word(c) end,
	[115] = function(c) return is_space(c) end,
	[83] = function(c) return not is_space(c) end,
}

-- An escape after "\" that stands for one code point (or a set).
function P:escape_char(in_class)
	local c = self:take()
	if c == nil then fail("\\ at end of pattern") end
	if SETS[c] then return nil, SETS[c] end
	if c == 110 then return 10 end
	if c == 116 then return 9 end
	if c == 114 then return 13 end
	if c == 118 then return 11 end
	if c == 102 then return 12 end
	if c == 48 and not (self:peek() and self:peek() >= 48 and self:peek() <= 57) then return 0 end
	if c == 98 and in_class then return 8 end
	if c == 120 then
		local v = self:hex(2)
		if v then return v end
		return 120
	end
	if c == 117 then
		if self:peek() == 123 then
			self.i += 1
			local v = 0
			local any = false
			while self:peek() ~= 125 do
				local h = hexval(self:take())
				if not h then fail("Invalid Unicode escape") end
				v = v * 16 + h
				any = true
			end
			self.i += 1
			if not any then fail("Invalid Unicode escape") end
			return v
		end
		local v = self:hex(4)
		if v then return v end
		return 117
	end
	if c == 99 then
		local l = self:peek()
		if l and ((l >= 65 and l <= 90) or (l >= 97 and l <= 122)) then
			self.i += 1
			return l % 32
		end
		return 92, nil, true -- "\c" stays literal
	end
	return c
end

function P:class()
	-- after "["
	local neg = self:eat(94)
	local items = {}
	local first = true
	while true do
		local c = self:peek()
		if c == nil then fail("Unterminated character class") end
		if c == 93 then
			self.i += 1
			break
		end
		first = false
		local lo, set
		if c == 92 then
			self.i += 1
			lo, set = self:escape_char(true)
		else
			self.i += 1
			lo = c
		end
		if set then
			table.insert(items, { set = set })
		elseif self:peek() == 45 and self:peek(1) ~= 93 and self:peek(1) ~= nil then
			self.i += 1
			local hc = self:take()
			local hi, hset
			if hc == 92 then
				hi, hset = self:escape_char(true)
			else
				hi = hc
			end
			if hset then
				table.insert(items, { lo = lo, hi = lo })
				table.insert(items, { lo = 45, hi = 45 })
				table.insert(items, { set = hset })
			else
				if hi < lo then fail("Range out of order in character class") end
				table.insert(items, { lo = lo, hi = hi })
			end
		else
			table.insert(items, { lo = lo, hi = lo })
		end
	end
	return { k = "class", items = items, neg = neg }
end

function P:atom()
	local c = self:take()
	if c == 46 then return { k = "any" } end
	if c == 94 then return { k = "bol" } end
	if c == 36 then return { k = "eol" } end
	if c == 91 then return self:class() end
	if c == 40 then
		if self:eat(63) then
			if self:eat(58) then
				local alt = self:alt()
				if not self:eat(41) then fail("Unterminated group") end
				return { k = "group", body = alt }
			elseif self:eat(61) then
				local alt = self:alt()
				if not self:eat(41) then fail("Unterminated group") end
				return { k = "look", body = alt, neg = false, behind = false }
			elseif self:eat(33) then
				local alt = self:alt()
				if not self:eat(41) then fail("Unterminated group") end
				return { k = "look", body = alt, neg = true, behind = false }
			elseif self:peek() == 60 and (self:peek(1) == 61 or self:peek(1) == 33) then
				self.i += 1
				local neg = self:take() == 33
				local alt = self:alt()
				if not self:eat(41) then fail("Unterminated group") end
				return { k = "look", body = alt, neg = neg, behind = true }
			elseif self:eat(60) then
				local name = {}
				while self:peek() and self:peek() ~= 62 do table.insert(name, utf8.char(self:take())) end
				if not self:eat(62) then fail("Invalid capture group name") end
				self.ngroups += 1
				local idx = self.ngroups
				local nm = table.concat(name)
				if nm == "" then fail("Invalid capture group name") end
				self.names[nm] = idx
				local alt = self:alt()
				if not self:eat(41) then fail("Unterminated group") end
				return { k = "cap", idx = idx, body = alt }
			end
			fail("Invalid group")
		end
		self.ngroups += 1
		local idx = self.ngroups
		local alt = self:alt()
		if not self:eat(41) then fail("Unterminated group") end
		return { k = "cap", idx = idx, body = alt }
	end
	if c == 92 then
		local e = self:peek()
		if e == 98 then
			self.i += 1
			return { k = "wordb", neg = false }
		elseif e == 66 then
			self.i += 1
			return { k = "wordb", neg = true }
		elseif e and e >= 49 and e <= 57 then
			local n = 0
			local save = self.i
			while self:peek() and self:peek() >= 48 and self:peek() <= 57 do
				n = n * 10 + (self:take() - 48)
			end
			self.backrefs = self.backrefs or {}
			table.insert(self.backrefs, { n = n, save = save })
			return { k = "back", idx = n }
		elseif e == 107 and self:peek(1) == 60 then
			self.i += 2
			local name = {}
			while self:peek() and self:peek() ~= 62 do table.insert(name, utf8.char(self:take())) end
			if not self:eat(62) then fail("Invalid named reference") end
			return { k = "back", name = table.concat(name) }
		end
		local ch, set = self:escape_char(false)
		if set then return { k = "class", items = { { set = set } }, neg = false } end
		return { k = "char", c = ch }
	end
	if c == 41 then fail("Unmatched ')'") end
	if c == 42 or c == 43 or c == 63 then fail("Nothing to repeat") end
	if c == 123 then
		-- a "{" that isn't a quantifier is a literal (Annex B)
		return { k = "char", c = c }
	end
	return { k = "char", c = c }
end

-- {n}, {n,}, {n,m} at self.i (just after "{"); nil when it isn't one.
function P:braces()
	local save = self.i
	local function num()
		local v, any = 0, false
		while self:peek() and self:peek() >= 48 and self:peek() <= 57 do
			v = v * 10 + (self:take() - 48)
			any = true
		end
		return if any then v else nil
	end
	local lo = num()
	if not lo then
		self.i = save
		return nil
	end
	local hi = lo
	if self:eat(44) then
		hi = num() or math.huge
	end
	if not self:eat(125) then
		self.i = save
		return nil
	end
	if hi < lo then fail("numbers out of order in {} quantifier") end
	return lo, hi
end

function P:term()
	local a = self:atom()
	while true do
		local c = self:peek()
		local lo, hi
		if c == 42 then
			lo, hi = 0, math.huge
			self.i += 1
		elseif c == 43 then
			lo, hi = 1, math.huge
			self.i += 1
		elseif c == 63 then
			lo, hi = 0, 1
			self.i += 1
		elseif c == 123 then
			self.i += 1
			lo, hi = self:braces()
			if not lo then
				self.i -= 1
				return a
			end
		else
			return a
		end
		if a.k == "bol" or a.k == "eol" or a.k == "wordb" or (a.k == "look" and a.behind) then fail("Nothing to repeat") end
		local lazy = self:eat(63)
		a = { k = "rep", body = a, lo = lo, hi = hi, lazy = lazy }
	end
end

function P:seq()
	local items = {}
	while true do
		local c = self:peek()
		if c == nil or c == 124 or c == 41 then break end
		table.insert(items, self:term())
	end
	return { k = "seq", items = items }
end

function P:alt()
	local alts = { self:seq() }
	while self:eat(124) do
		table.insert(alts, self:seq())
	end
	if #alts == 1 then return alts[1] end
	return { k = "alt", alts = alts }
end

-- ── the matcher (closures in continuation-passing style) ────────────────

local function class_has(node, c, icase)
	local function test(x)
		for _, it in node.items do
			if it.set then
				if it.set(x) then return true end
			elseif x >= it.lo and x <= it.hi then
				return true
			end
		end
		return false
	end
	local hit = test(c)
	if not hit and icase then
		local f = fold(c)
		if f ~= c then
			hit = test(f)
		else
			-- an upper-case member of a range when c is lower case
			for _, it in node.items do
				if not it.set and it.lo <= 90 and it.hi >= 65 and c >= 97 and c <= 122 and c - 32 >= it.lo and c - 32 <= it.hi then
					hit = true
					break
				end
			end
		end
	end
	if node.neg then return not hit end
	return hit
end

-- Compiles a node into m(i, k) -> end index or nil, where `st` holds the
-- input (st.s, st.n), captures (st.caps) and the tick function.
local build

-- A single-code-point test for a node, or nil (for the fast repeat).
local function single(node, flags)
	local icase, dotall = flags.i, flags.s
	if node.k == "char" then
		local want = node.c
		if icase then
			local fw = fold(want)
			return function(c) return fold(c) == fw end
		end
		return function(c) return c == want end
	elseif node.k == "any" then
		if dotall then return function() return true end end
		return function(c) return not is_line(c) end
	elseif node.k == "class" then
		return function(c) return class_has(node, c, icase) end
	end
	return nil
end

build = function(node, st, flags, dir)
	local k = node.k
	if k == "seq" then
		local parts = {}
		for i, it in node.items do parts[i] = build(it, st, flags, dir) end
		local n = #parts
		if n == 0 then return function(i, kont) return kont(i) end end
		if n == 1 then return parts[1] end
		if dir < 0 then
			-- lookbehind: match the sequence backwards
			local rev = {}
			for i = 1, n do rev[i] = parts[n - i + 1] end
			parts = rev
		end
		local function at(idx)
			local m = parts[idx]
			if idx == n then return m end
			local rest = at(idx + 1)
			return function(i, kont)
				return m(i, function(j) return rest(j, kont) end)
			end
		end
		return at(1)
	elseif k == "alt" then
		local alts = {}
		for i, a in node.alts do alts[i] = build(a, st, flags, dir) end
		return function(i, kont)
			for _, m in alts do
				st.tick()
				local r = m(i, kont)
				if r then return r end
			end
			return nil
		end
	elseif k == "char" or k == "any" or k == "class" then
		local test = single(node, flags)
		if dir < 0 then
			return function(i, kont)
				if i <= 0 then return nil end
				local c = st.s[i]
				if c and test(c) then return kont(i - 1) end
				return nil
			end
		end
		return function(i, kont)
			local c = st.s[i + 1]
			if c and test(c) then return kont(i + 1) end
			return nil
		end
	elseif k == "bol" then
		return function(i, kont)
			if i == 0 or (flags.m and is_line(st.s[i])) then return kont(i) end
			return nil
		end
	elseif k == "eol" then
		return function(i, kont)
			if i == st.n or (flags.m and is_line(st.s[i + 1])) then return kont(i) end
			return nil
		end
	elseif k == "wordb" then
		local neg = node.neg
		return function(i, kont)
			local a = i > 0 and is_word(st.s[i]) or false
			local b = i < st.n and is_word(st.s[i + 1]) or false
			if (a ~= b) ~= neg then return kont(i) end
			return nil
		end
	elseif k == "group" then
		return build(node.body, st, flags, dir)
	elseif k == "cap" then
		local body = build(node.body, st, flags, dir)
		local si, ei = node.idx * 2, node.idx * 2 + 1
		return function(i, kont)
			local caps = st.caps
			local os, oe = caps[si], caps[ei]
			local r = body(i, function(j)
				local ps, pe = caps[si], caps[ei]
				if dir < 0 then caps[si], caps[ei] = j, i else caps[si], caps[ei] = i, j end
				local r2 = kont(j)
				if not r2 then caps[si], caps[ei] = ps, pe end
				return r2
			end)
			if not r then caps[si], caps[ei] = os, oe end
			return r
		end
	elseif k == "back" then
		return function(i, kont)
			local idx = node.idx or st.names[node.name]
			local s, e = st.caps[(idx or 0) * 2], st.caps[(idx or 0) * 2 + 1]
			if not idx or s == nil then return kont(i) end
			local len = e - s
			if dir < 0 then
				if i - len < 0 then return nil end
				for x = 1, len do
					local a, b = st.s[s + x], st.s[i - len + x]
					if a ~= b and not (flags.i and fold(a) == fold(b)) then return nil end
				end
				return kont(i - len)
			end
			if i + len > st.n then return nil end
			for x = 1, len do
				local a, b = st.s[s + x], st.s[i + x]
				if a ~= b and not (flags.i and fold(a) == fold(b)) then return nil end
			end
			return kont(i + len)
		end
	elseif k == "look" then
		local body = build(node.body, st, flags, if node.behind then -1 else 1)
		local neg = node.neg
		local function restore(saved)
			local caps = st.caps
			table.clear(caps)
			for x, v in saved do caps[x] = v end
		end
		return function(i, kont)
			local saved = table.clone(st.caps)
			local hit = body(i, function(j) return j end) ~= nil
			if neg then
				restore(saved)
				if hit then return nil end
				return kont(i)
			end
			if not hit then
				restore(saved)
				return nil
			end
			local r = kont(i)
			if not r then restore(saved) end
			return r
		end
	elseif k == "rep" then
		local lo, hi, lazy = node.lo, node.hi, node.lazy
		local test = single(node.body, flags)
		if test and dir > 0 then
			-- one code point at a time: no recursion per repetition
			return function(i, kont)
				local s, n = st.s, st.n
				local count = 0
				if lazy then
					while count < lo do
						local c = s[i + count + 1]
						if not (c and test(c)) then return nil end
						count += 1
					end
					while true do
						st.tick()
						local r = kont(i + count)
						if r then return r end
						if count >= hi then return nil end
						local c = s[i + count + 1]
						if not (c and test(c)) then return nil end
						count += 1
					end
				end
				local limit = math.min(hi, n - i)
				while count < limit do
					local c = s[i + count + 1]
					if not test(c) then break end
					count += 1
				end
				if count < lo then return nil end
				while count >= lo do
					st.tick()
					local r = kont(i + count)
					if r then return r end
					count -= 1
				end
				return nil
			end
		end
		local body = build(node.body, st, flags, dir)
		local function try(i, count, kont)
			st.tick()
			if lazy then
				if count >= lo then
					local r = kont(i)
					if r then return r end
				end
				if count < hi then
					return body(i, function(j)
						if j == i and count >= lo then return nil end
						return try(j, count + 1, kont)
					end)
				end
				return nil
			end
			if count < hi then
				local r = body(i, function(j)
					if j == i and count >= lo then return nil end
					return try(j, count + 1, kont)
				end)
				if r then return r end
			end
			if count >= lo then return kont(i) end
			return nil
		end
		return function(i, kont) return try(i, 0, kont) end
	end
	fail("unsupported construct")
end

function M.compile(source, flags)
	local fl = {}
	for _, ch in { string.byte(flags or "", 1, -1) } do
		local f = string.char(ch)
		if not string.find("dgimsuy", f, 1, true) or fl[f] then
			error({ js_syntax = true, message = "Invalid regular expression flags '" .. tostring(flags) .. "'" }, 0)
		end
		fl[f] = true
	end
	local cps = M.cps(source)
	local p = setmetatable({ c = cps, i = 1, ngroups = 0, names = {} }, P)
	local tree = p:alt()
	if p.i <= #cps then
		if cps[p.i] == 41 then fail("Unmatched ')'") end
		fail("Unexpected character")
	end
	return { tree = tree, flags = fl, ngroups = p.ngroups, names = p.names, source = source, flagstr = flags or "" }
end

-- Matches from `start` (0-based), trying each later position unless sticky.
-- Returns the capture array { [0]=s, [1]=e, [2]=s1, ... } or nil.
local function done(j) return j end
function M.exec(prog, cps, n, start, tick)
	local st = prog.st
	if st and st.s ~= nil then
		-- in use further up (a replacer running the same pattern): a private copy
		prog = { tree = prog.tree, flags = prog.flags, names = prog.names }
		st = nil
	end
	if not st then
		-- built once per pattern; the closures read the input through `st`
		st = { caps = {}, names = prog.names }
		prog.st = st
		prog.matcher = build(prog.tree, st, prog.flags, 1)
	end
	st.s, st.n, st.tick = cps, n, tick or function() end
	local matcher = prog.matcher
	local last = if prog.flags.y then start else n
	for at = start, last do
		local caps = {}
		st.caps = caps
		local e = matcher(at, done)
		if e then
			caps[0], caps[1] = at, e
			st.s = nil
			return caps
		end
		st.tick()
	end
	st.s = nil
	return nil
end

return M
