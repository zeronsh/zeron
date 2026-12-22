--!nonstrict
local SavedNames = require("./saved_names")
-- A sandboxed JavaScript runtime for script nodes, written in Luau.
--
--   local JS = require("./code_js")
--   local ok, value, info = JS.run(source, { [global] = {...} }, opts?)
--
-- The program sees only its own values, the script global argument and pure
-- builtins (Math, JSON, Object, Array, Number, String, Map, Set, Error,
-- console.log captured). There is no file, network, clock, host or Luau
-- access. Math.random is the format's mulberry32, seeded 0 at the start of every
-- run, so a script gives the same nodes for the same inputs. A run stops
-- with an error past `opts.steps` loop iterations and calls (default 20
-- million), `opts.ms` of wall time (default 2000, the format's limit), 400 nested
-- calls or `opts.cells` allocated cells (objects, array slots, string
-- bytes / 64; default 4 million, about the format's 16 MiB heap).
--
-- Errors come back as { name, message, line } (a syntax error also has
-- `syntax = true`). `info` = { logs = {...}, steps = n }.
local Parse = require("./code_js_parse")

local M = {}

local UNDEF = setmetatable({}, { __tostring = function() return "undefined" end })
local NULL = setmetatable({}, { __tostring = function() return "null" end })
M.UNDEF, M.NULL = UNDEF, NULL

local OBJ, ARR, FN, MAP, SET, ACC = 1, 2, 3, 4, 5, 6
local Re = require("./code_js_regex")
local BRK, CONT, RET = 1, 2, 3

-- The run in progress (one at a time: Luau runs it to the end).
local R = { steps = 0, cells = math.huge, depth = 0, deadline = 0, line = 0, rng = 0, logs = {}, globals = nil, ctor = {} }

-- ── errors ────────────────────────────────────────────────────────────

local function throw_js(value)
	error({ js_throw = true, value = value }, 0)
end

local new_error -- (name, message) -> JS Error object

local function throw(name, msg)
	throw_js(new_error(name, msg))
end

local function limit(msg)
	error({ js_limit = true, message = msg }, 0)
end

local function tick()
	R.steps -= 1
	if R.steps <= 0 then
		limit("Script ran too long (step limit). Reduce loop counts or inputs.")
	end
	if R.steps % 4096 == 0 and os.clock() > R.deadline then
		limit("Script ran longer than its time limit")
	end
end

local function cells(n)
	R.cells -= n
	if R.cells < 0 then
		limit("Script used too much memory")
	end
end

-- ── values ────────────────────────────────────────────────────────────

local function new_obj(proto)
	cells(1)
	return { t = OBJ, p = {}, k = {}, proto = proto }
end
local function new_arr(items, n)
	n = n or #items
	cells(1 + n)
	return { t = ARR, a = items, n = n }
end
local function native(name, f, arity)
	return { t = FN, f = f, name = name, native = true, len = arity or 0 }
end

-- Math.imul in the unsigned domain (both halves exact in doubles).
local function imul_u(a, b)
	local lo = (bit32.band(a, 0xFFFF) * b) % 4294967296
	local hi = (bit32.rshift(a, 16) * bit32.band(b, 0xFFFF) * 65536) % 4294967296
	return (lo + hi) % 4294967296
end

local function is_num(v)
	return type(v) == "number"
end

local numstr

-- JS Number::toString(10)
numstr = function(x)
	if x ~= x then return "NaN" end
	if x == math.huge then return "Infinity" end
	if x == -math.huge then return "-Infinity" end
	if x == 0 then return "0" end
	if x == math.floor(x) and math.abs(x) < 1e21 then
		return string.format("%.0f", x)
	end
	local neg = x < 0
	local a = math.abs(x)
	local s
	for p = 1, 17 do
		s = string.format("%." .. (p - 1) .. "e", a)
		if tonumber(s) == a then break end
	end
	local m, e = string.match(s, "^([%d%.]+)e([+-]%d+)$")
	local digits = string.gsub(m, "%.", "")
	digits = string.gsub(digits, "0+$", "")
	if digits == "" then digits = "0" end
	local k = #digits
	local n = tonumber(e) + 1
	local out
	if k <= n and n <= 21 then
		out = digits .. string.rep("0", n - k)
	elseif 0 < n and n <= 21 then
		out = string.sub(digits, 1, n) .. "." .. string.sub(digits, n + 1)
	elseif -6 < n and n <= 0 then
		out = "0." .. string.rep("0", -n) .. digits
	else
		local ex = n - 1
		local sign = if ex < 0 then "-" else "+"
		out = string.sub(digits, 1, 1) .. (if k > 1 then "." .. string.sub(digits, 2) else "") .. "e" .. sign .. tostring(math.abs(ex))
	end
	return if neg then "-" .. out else out
end
M.numstr = numstr

local tostr, tonum, toprim, call, get, set, ownkeys, truthy

local function arr_join(a, sep, seen)
	seen = seen or {}
	if seen[a] then return "" end
	seen[a] = true
	local parts = table.create(a.n)
	for i = 1, a.n do
		local v = a.a[i]
		if v == nil or v == UNDEF or v == NULL then
			parts[i] = ""
		elseif type(v) == "table" and v.t == ARR then
			parts[i] = arr_join(v, ",", seen)
		else
			parts[i] = tostr(v)
		end
	end
	seen[a] = nil
	return table.concat(parts, sep)
end

tostr = function(v)
	local tv = type(v)
	if tv == "string" then return v end
	if tv == "number" then return numstr(v) end
	if tv == "boolean" then return if v then "true" else "false" end
	if v == UNDEF or v == nil then return "undefined" end
	if v == NULL then return "null" end
	if tv == "table" then
		local t = v.t
		if t == ARR then return arr_join(v, ",") end
		if t == FN then return "function " .. (v.name or "") .. "() { [code] }" end
		if t == MAP then return "[object Map]" end
		if t == SET then return "[object Set]" end
		local ts = get(v, "toString")
		if type(ts) == "table" and ts.t == FN and not ts.object_default then
			local r = call(ts, v)
			if type(r) ~= "table" then return tostr(r) end
		end
		if v.is_error then
			local name, msg = get(v, "name"), get(v, "message")
			name = if name == UNDEF then "Error" else tostr(name)
			msg = if msg == UNDEF then "" else tostr(msg)
			return if msg == "" then name elseif name == "" then msg else name .. ": " .. msg
		end
		return "[object Object]"
	end
	return tostring(v)
end
M.tostr = tostr

local function strnum(s)
	s = string.match(s, "^%s*(.-)%s*$")
	if s == "" then return 0 end
	if string.match(s, "^[+-]?Infinity$") then
		return if string.sub(s, 1, 1) == "-" then -math.huge else math.huge
	end
	local hex = string.match(s, "^0[xX](%x+)$")
	if hex then return tonumber(hex, 16) end
	local oct = string.match(s, "^0[oO]([0-7]+)$")
	if oct then return tonumber(oct, 8) end
	local bin = string.match(s, "^0[bB]([01]+)$")
	if bin then return tonumber(bin, 2) end
	if string.match(s, "^[+-]?%d+%.?%d*[eE]?[+-]?%d*$") or string.match(s, "^[+-]?%.%d+[eE]?[+-]?%d*$") then
		local n = tonumber(s)
		if n then return n end
	end
	return 0 / 0
end

toprim = function(v)
	if type(v) == "table" and v ~= UNDEF and v ~= NULL then
		local vo = get(v, "valueOf")
		if type(vo) == "table" and vo.t == FN and not vo.object_default then
			local r = call(vo, v)
			if type(r) ~= "table" or r == UNDEF or r == NULL then return r end
		end
		return tostr(v)
	end
	return v
end

tonum = function(v)
	local tv = type(v)
	if tv == "number" then return v end
	if tv == "string" then return strnum(v) end
	if tv == "boolean" then return if v then 1 else 0 end
	if v == NULL then return 0 end
	if v == UNDEF or v == nil then return 0 / 0 end
	return tonum(toprim(v))
end
M.tonum = tonum

truthy = function(v)
	if v == false or v == nil or v == UNDEF or v == NULL or v == 0 or v == "" then return false end
	if v ~= v then return false end
	return true
end

local function toint32(v)
	local n = if type(v) == "number" then v else tonum(v)
	if n ~= n or n == math.huge or n == -math.huge then return 0 end
	n = (if n < 0 then -math.floor(-n) else math.floor(n)) % 4294967296
	if n >= 2147483648 then n -= 4294967296 end
	return n
end
local function touint32(v)
	local n = if type(v) == "number" then v else tonum(v)
	if n ~= n or n == math.huge or n == -math.huge then return 0 end
	return (if n < 0 then -math.floor(-n) else math.floor(n)) % 4294967296
end
local function signed(n)
	if n >= 2147483648 then return n - 4294967296 end
	return n
end
local function tointeger(v)
	local n = tonum(v)
	if n ~= n then return 0 end
	if n == math.huge or n == -math.huge then return n end
	return if n < 0 then -math.floor(-n) else math.floor(n)
end

local function typeof(v)
	local tv = type(v)
	if tv == "number" then return "number" end
	if tv == "string" then return "string" end
	if tv == "boolean" then return "boolean" end
	if v == UNDEF or v == nil then return "undefined" end
	if v == NULL then return "object" end
	if v.t == FN then return "function" end
	return "object"
end
M.typeof = typeof

-- A property key as JS spells it.
local function key_of(k)
	if type(k) == "string" then return k end
	if type(k) == "number" then return numstr(k) end
	return tostr(k)
end

-- An array index from a key, or nil.
local function index_of(k)
	if type(k) == "number" then
		if k >= 0 and k == math.floor(k) and k < 4294967295 then return k end
		return nil
	end
	if type(k) == "string" and string.match(k, "^%d+$") and (k == "0" or string.sub(k, 1, 1) ~= "0") then
		local n = tonumber(k)
		if n < 4294967295 then return n end
	end
	return nil
end

-- ── strings (UTF-8 inside, indexed by code point) ────────────────────

local function ascii(s)
	return not string.find(s, "[\128-\255]")
end
local function slen(s)
	if ascii(s) then return #s end
	return utf8.len(s) or #s
end
-- code points i..j (0-based, j exclusive)
local function ssub(s, i, j)
	if ascii(s) then return string.sub(s, i + 1, j) end
	local n = utf8.len(s)
	if not n then return string.sub(s, i + 1, j) end
	if i >= j or i >= n then return "" end
	local a = utf8.offset(s, i + 1)
	local b = utf8.offset(s, j + 1) or (#s + 1)
	return string.sub(s, a, b - 1)
end
local function schars(s)
	local out = {}
	if ascii(s) then
		for i = 1, #s do out[i] = string.sub(s, i, i) end
	else
		for _, c in utf8.codes(s) do table.insert(out, utf8.char(c)) end
	end
	return out
end
local function sfind(s, sub, from)
	-- index in code points or -1
	from = from or 0
	if ascii(s) and ascii(sub) then
		local r = string.find(s, sub, from + 1, true)
		return if r then r - 1 else -1
	end
	local start = if from <= 0 then 1 else (utf8.offset(s, from + 1) or (#s + 1))
	local r = string.find(s, sub, start, true)
	if not r then return -1 end
	return (utf8.len(string.sub(s, 1, r - 1)) or (r - 1))
end
local function scode(s, i)
	-- UTF-16 code unit (approximated by code point) at i
	local c = ssub(s, i, i + 1)
	if c == "" then return 0 / 0 end
	return utf8.codepoint(c)
end

-- ── property access ───────────────────────────────────────────────────

local ObjectProto, ArrayProto, StringProto, NumberProto, FunctionProto, MapProto, SetProto, BooleanProto = {}, {}, {}, {}, {}, {}, {}, {}

local function proto_lookup(o, k)
	local p = o.proto
	local guard = 0
	while p do
		local v = p.p and p.p[k]
		if v ~= nil then return v end
		p = p.proto
		guard += 1
		if guard > 64 then break end
	end
	return nil
end

local function func_prototype(f)
	if not f.prototype then
		local p = { t = OBJ, p = {}, k = {} }
		p.p.constructor = f
		f.prototype = p
	end
	return f.prototype
end

-- An accessor property ({ t = ACC, g = getter, s = setter }); objects that
-- own one carry `acc = true`, so plain reads skip the check.
local function acc_get(a, recv)
	if a.g then return call(a.g, recv) end
	return UNDEF
end
local function proto_acc(o, k)
	local p = o.proto
	local guard = 0
	while p and guard < 64 do
		local x = p.p and p.p[k]
		if x ~= nil then
			if p.acc and type(x) == "table" and x.t == ACC then return x end
			return nil
		end
		p = p.proto
		guard += 1
	end
	return nil
end
local function priv_get(o, k)
	local pv = type(o) == "table" and o.priv
	local v = pv and pv[k]
	if v == nil then throw("TypeError", "Cannot read private member " .. k .. " from an object whose class did not declare it") end
	if type(v) == "table" and v.t == ACC then return acc_get(v, o) end
	return v
end
local function priv_set(o, k, v)
	local pv = type(o) == "table" and o.priv
	local cur = pv and pv[k]
	if cur == nil then throw("TypeError", "Cannot write private member " .. k .. " to an object whose class did not declare it") end
	if type(cur) == "table" and cur.t == ACC then
		if not cur.s then throw("TypeError", "'" .. k .. "' was defined without a setter") end
		call(cur.s, o, v)
		return
	end
	pv[k] = v
end

get = function(o, k)
	local to = type(o)
	if to == "table" then
		local t = o.t
		if t == ARR then
			local i = index_of(k)
			if i then
				local v = o.a[i + 1]
				if v == nil then return UNDEF end
				return v
			end
			k = key_of(k)
			if k == "length" then return o.n end
			local own = o.p and o.p[k]
			if own ~= nil then return own end
			local m = ArrayProto[k] or ObjectProto[k]
			if m then return m end
			return UNDEF
		elseif t == OBJ then
			k = key_of(k)
			local v = o.p[k]
			if v ~= nil then
				if o.acc and type(v) == "table" and v.t == ACC then return acc_get(v, o) end
				return v
			end
			if o.proto then
				v = proto_lookup(o, k)
				if v ~= nil then
					if type(v) == "table" and v.t == ACC then return acc_get(v, o) end
					return v
				end
			end
			return ObjectProto[k] or UNDEF
		elseif t == FN then
			k = key_of(k)
			local own = o.p and o.p[k]
			if own ~= nil then
				if type(own) == "table" and own.t == ACC then return acc_get(own, o) end
				return own
			end
			-- a class's statics, then its parent's
			local sup, guard = o.sup, 0
			while sup and guard < 64 do
				local v = sup.p and sup.p[k]
				if v ~= nil then
					if type(v) == "table" and v.t == ACC then return acc_get(v, o) end
					return v
				end
				sup = sup.sup
				guard += 1
			end
			if k == "prototype" and not o.native then return func_prototype(o) end
			if k == "prototype" and o.prototype then return o.prototype end
			if k == "name" then return o.name or "" end
			if k == "length" then return o.len or 0 end
			return FunctionProto[k] or ObjectProto[k] or UNDEF
		elseif t == MAP or t == SET then
			k = key_of(k)
			if k == "size" then return #o.keys - o.holes end
			return (if t == MAP then MapProto[k] else SetProto[k]) or ObjectProto[k] or UNDEF
		elseif o == UNDEF or o == NULL then
			throw("TypeError", `Cannot read properties of {tostr(o)} (reading '{key_of(k)}')`)
		end
		return UNDEF
	elseif to == "string" then
		local i = index_of(k)
		if i then
			local c = ssub(o, i, i + 1)
			return if c == "" then UNDEF else c
		end
		if k == "length" then return slen(o) end
		return StringProto[k] or ObjectProto[k] or UNDEF
	elseif to == "number" then
		return NumberProto[key_of(k)] or ObjectProto[key_of(k)] or UNDEF
	elseif to == "boolean" then
		return BooleanProto[key_of(k)] or ObjectProto[key_of(k)] or UNDEF
	elseif o == nil then
		throw("TypeError", `Cannot read properties of undefined (reading '{key_of(k)}')`)
	end
	return UNDEF
end
M.get = get

local MAX_LEN = 16777216

local function arr_set_length(o, n)
	if n ~= n or n < 0 or n ~= math.floor(n) or n >= 4294967296 then
		throw("RangeError", "Invalid array length")
	end
	if n > MAX_LEN then limit("Array too large") end
	if n < o.n then
		for i = o.n, n + 1, -1 do o.a[i] = nil end
	else
		cells(n - o.n)
	end
	o.n = n
end

local function obj_put(o, k, v)
	local p = o.p
	if p[k] == nil then
		table.insert(o.k, k)
		cells(1)
	end
	p[k] = v
end

set = function(o, k, v)
	if type(o) == "table" then
		local t = o.t
		if t == ARR then
			local i = index_of(k)
			if i then
				if i >= o.n then
					if i >= MAX_LEN then limit("Array too large") end
					cells(i + 1 - o.n)
					o.n = i + 1
				end
				o.a[i + 1] = v
				return
			end
			k = key_of(k)
			if k == "length" then
				arr_set_length(o, tonum(v))
				return
			end
			o.p = o.p or {}
			o.k = o.k or {}
			obj_put(o, k, v)
			return
		elseif t == OBJ then
			if o.frozen then return end
			k = key_of(k)
			if o.acc then
				local cur = o.p[k]
				if type(cur) == "table" and cur.t == ACC then
					if cur.s then call(cur.s, o, v) end
					return
				end
			end
			if o.proto and o.p[k] == nil then
				local a = proto_acc(o, k)
				if a then
					if a.s then call(a.s, o, v) end
					return
				end
			end
			obj_put(o, k, v)
			return
		elseif t == FN then
			k = key_of(k)
			if k == "prototype" then
				if type(v) == "table" and v.t == OBJ then o.prototype = v end
				return
			end
			o.p = o.p or {}
			o.k = o.k or {}
			local cur = o.p[k]
			if type(cur) == "table" and cur.t == ACC then
				if cur.s then call(cur.s, o, v) end
				return
			end
			obj_put(o, k, v)
			return
		elseif o == UNDEF or o == NULL then
			throw("TypeError", `Cannot set properties of {tostr(o)} (setting '{key_of(k)}')`)
		end
		return
	elseif o == nil then
		throw("TypeError", `Cannot set properties of undefined (setting '{key_of(k)}')`)
	end
	-- primitives: the write is lost, as in sloppy JS
end
M.set = set

local function del(o, k)
	if type(o) ~= "table" then return true end
	if o.t == ARR then
		local i = index_of(k)
		if i then
			if i < o.n then o.a[i + 1] = nil end
			return true
		end
	end
	if (o.t == OBJ or o.t == ARR or o.t == FN) and o.p then
		k = key_of(k)
		if o.p[k] ~= nil then
			if o.frozen then return false end
			o.p[k] = nil
			local ks = o.k
			for i = 1, #ks do
				if ks[i] == k then
					table.remove(ks, i)
					break
				end
			end
		end
	end
	return true
end

-- Own enumerable keys in JS order: integer keys ascending, then insertion.
ownkeys = function(o)
	if type(o) == "string" then
		local out = {}
		for i = 0, slen(o) - 1 do out[i + 1] = numstr(i) end
		return out
	end
	if type(o) ~= "table" then return {} end
	local out = {}
	if o.t == ARR then
		for i = 1, o.n do
			if o.a[i] ~= nil then table.insert(out, numstr(i - 1)) end
		end
		for _, k in (o.k or {}) do table.insert(out, k) end
		return out
	end
	if not o.k then return out end
	local ints, rest = {}, {}
	for _, k in o.k do
		local i = index_of(k)
		if i then table.insert(ints, i) else table.insert(rest, k) end
	end
	if #ints > 0 then
		table.sort(ints)
		for _, i in ints do table.insert(out, numstr(i)) end
	end
	for _, k in rest do table.insert(out, k) end
	return out
end

local function has(o, k)
	if type(o) ~= "table" or o == UNDEF or o == NULL then
		throw("TypeError", "Cannot use 'in' operator to search for '" .. key_of(k) .. "' in " .. tostr(o))
	end
	if o.t == ARR then
		local i = index_of(k)
		if i then return i < o.n and o.a[i + 1] ~= nil end
		k = key_of(k)
		return k == "length" or (o.p ~= nil and o.p[k] ~= nil) or ArrayProto[k] ~= nil
	end
	if o.t == MAP or o.t == SET then
		return (if o.t == MAP then MapProto else SetProto)[key_of(k)] ~= nil or key_of(k) == "size"
	end
	k = key_of(k)
	if o.p and o.p[k] ~= nil then return true end
	if o.t == OBJ and o.proto and proto_lookup(o, k) ~= nil then return true end
	return ObjectProto[k] ~= nil
end

-- ── calls ─────────────────────────────────────────────────────────────

call = function(f, this, ...)
	if type(f) ~= "table" or f.t ~= FN then
		throw("TypeError", tostr(f) .. " is not a function")
	end
	local r = f.f(this, ...)
	if r == nil then return UNDEF end
	return r
end
M.call = call

local function callable(f)
	return type(f) == "table" and f.t == FN
end

-- Values a for-of, a spread or Array.from walks.
local function iterate(v, what)
	if type(v) == "string" then return schars(v) end
	if type(v) == "table" then
		if v.t == ARR then
			local out = table.create(v.n)
			for i = 1, v.n do
				local x = v.a[i]
				out[i] = if x == nil then UNDEF else x
			end
			return out, v.n
		elseif v.t == MAP then
			local out = {}
			for i, k in v.keys do
				if k ~= nil and not v.dead[i] then table.insert(out, new_arr({ k, v.vals[i] }, 2)) end
			end
			return out
		elseif v.t == SET then
			local out = {}
			for i, k in v.keys do
				if not v.dead[i] then table.insert(out, k) end
			end
			return out
		end
	end
	throw("TypeError", tostr(if type(v) == "string" then v else typeof(v)) .. " is not iterable" .. (if what then " (" .. what .. ")" else ""))
	return {}
end

-- ── equality and operators ────────────────────────────────────────────

local function strict_eq(a, b)
	if a == nil then a = UNDEF end
	if b == nil then b = UNDEF end
	return a == b
end

local function loose_eq(a, b)
	if a == nil then a = UNDEF end
	if b == nil then b = UNDEF end
	local ta, tb = type(a), type(b)
	if ta == tb then
		if ta == "table" then
			if (a == UNDEF or a == NULL) and (b == UNDEF or b == NULL) then return true end
		end
		return a == b
	end
	if (a == UNDEF or a == NULL) and (b == UNDEF or b == NULL) then return true end
	if a == UNDEF or a == NULL or b == UNDEF or b == NULL then return false end
	if ta == "number" and tb == "string" then return a == strnum(b) end
	if ta == "string" and tb == "number" then return strnum(a) == b end
	if ta == "boolean" then return loose_eq(if a then 1 else 0, b) end
	if tb == "boolean" then return loose_eq(a, if b then 1 else 0) end
	if ta == "table" then return loose_eq(toprim(a), b) end
	if tb == "table" then return loose_eq(a, toprim(b)) end
	return false
end

local function concat(a, b)
	local s = a .. b
	if #s > 1024 then
		if #s > 67108864 then limit("String too long") end
		cells(#s // 1024)
	end
	return s
end

local function add(a, b)
	if type(a) == "number" and type(b) == "number" then return a + b end
	if type(a) == "string" and type(b) == "string" then return concat(a, b) end
	a, b = toprim(a), toprim(b)
	if type(a) == "string" or type(b) == "string" then
		return concat(tostr(a), tostr(b))
	end
	return tonum(a) + tonum(b)
end

local function less(a, b)
	-- returns true/false/nil(undefined: NaN)
	a, b = toprim(a), toprim(b)
	if type(a) == "string" and type(b) == "string" then return a < b end
	local x, y = tonum(a), tonum(b)
	if x ~= x or y ~= y then return nil end
	return x < y
end

local function instance_of(v, f)
	if not callable(f) then throw("TypeError", "Right-hand side of 'instanceof' is not callable") end
	if type(v) ~= "table" or v == UNDEF or v == NULL then return false end
	if f.check then return f.check(v) end
	local p = func_prototype(f)
	local q = v.proto
	local guard = 0
	while q do
		if q == p then return true end
		q = q.proto
		guard += 1
		if guard > 64 then break end
	end
	return false
end

local BINOPS = {
	["+"] = add,
	["-"] = function(a, b) return tonum(a) - tonum(b) end,
	["*"] = function(a, b) return tonum(a) * tonum(b) end,
	["/"] = function(a, b) return tonum(a) / tonum(b) end,
	["%"] = function(a, b)
		local x, y = tonum(a), tonum(b)
		if y == 0 or x ~= x or y ~= y or x == math.huge or x == -math.huge then return 0 / 0 end
		if y == math.huge or y == -math.huge then return x end
		return math.fmod(x, y)
	end,
	["**"] = function(a, b)
		local x, y = tonum(a), tonum(b)
		if y ~= y then return 0 / 0 end
		if (x == 1 or x == -1) and (y == math.huge or y == -math.huge) then return 0 / 0 end
		return x ^ y
	end,
	["=="] = loose_eq,
	["!="] = function(a, b) return not loose_eq(a, b) end,
	["==="] = strict_eq,
	["!=="] = function(a, b) return not strict_eq(a, b) end,
	["<"] = function(a, b) return less(a, b) == true end,
	[">"] = function(a, b) return less(b, a) == true end,
	["<="] = function(a, b)
		local r = less(b, a)
		return r == false
	end,
	[">="] = function(a, b)
		local r = less(a, b)
		return r == false
	end,
	["&"] = function(a, b) return signed(bit32.band(touint32(a), touint32(b))) end,
	["|"] = function(a, b) return signed(bit32.bor(touint32(a), touint32(b))) end,
	["^"] = function(a, b) return signed(bit32.bxor(touint32(a), touint32(b))) end,
	["<<"] = function(a, b) return signed(bit32.lshift(touint32(a), touint32(b) % 32)) end,
	[">>"] = function(a, b) return signed(bit32.arshift(touint32(a), touint32(b) % 32)) end,
	[">>>"] = function(a, b) return bit32.rshift(touint32(a), touint32(b) % 32) end,
	instanceof = instance_of,
	["in"] = function(a, b) return has(b, a) end,
}

-- ── the compiler ──────────────────────────────────────────────────────
-- Scopes: a function scope is a Luau table at run time ({ [0] = parent,
-- slots… }); a block gets its own table only when it declares let/const
-- and holds a closure (which could keep a per-iteration binding). Other
-- declarations take a fresh slot in the nearest scope that exists.

local Scope = {}
Scope.__index = Scope

local function new_scope(parent, mat, fn)
	local s = setmetatable({ parent = parent, map = {}, mat = mat, fn = fn }, Scope)
	if mat then
		s.slots = 0
	end
	return s
end

function Scope:home()
	local s = self
	while not s.mat do s = s.parent end
	return s
end

function Scope:declare(name, kind)
	local home = self:home()
	home.slots += 1
	local v = { home = home, slot = home.slots, kind = kind, name = name }
	self.map[name] = v
	return v
end

function Scope:lookup(name)
	local s = self
	local hops = 0
	while s do
		local v = s.map[name]
		if v then
			-- hops: run-time scopes between here and v.home
			local h = 0
			local c = self:home()
			while c ~= v.home do
				c = c.parent:home()
				h += 1
			end
			return v, h
		end
		s = s.parent
	end
	return nil
end

local C = {} -- expression compilers by node type
local S = {} -- statement compilers by node type

local expr, stmt, block_body, pattern_binder, compile_fn

local function src_name(n)
	-- a short spelling of a callee for messages: input.rows
	if n.type == "Id" then return n.name end
	if n.type == "This" then return "this" end
	if n.type == "Member" then
		local o = src_name(n.object)
		if not n.computed then return o .. "." .. n.key end
		if n.key.type == "Lit" then return o .. "[" .. tostr(n.key.value) .. "]" end
		return o .. "[…]"
	end
	if n.type == "Call" then return src_name(n.callee) .. "(…)" end
	return "expression"
end

local function getter(v, hops)
	local slot = v.slot
	if hops == 0 then
		return function(env)
			local x = env[slot]
			if x == nil then throw("ReferenceError", "Cannot access '" .. v.name .. "' before initialization") end
			return x
		end
	elseif hops == 1 then
		return function(env)
			local x = env[0][slot]
			if x == nil then throw("ReferenceError", "Cannot access '" .. v.name .. "' before initialization") end
			return x
		end
	elseif hops == 2 then
		return function(env)
			local x = env[0][0][slot]
			if x == nil then throw("ReferenceError", "Cannot access '" .. v.name .. "' before initialization") end
			return x
		end
	end
	return function(env)
		local e = env
		for _ = 1, hops do e = e[0] end
		local x = e[slot]
		if x == nil then throw("ReferenceError", "Cannot access '" .. v.name .. "' before initialization") end
		return x
	end
end

local function setter(v, hops, init)
	local slot = v.slot
	if v.kind == "const" and not init then
		return function()
			throw("TypeError", "Assignment to constant variable '" .. v.name .. "'")
		end
	end
	if hops == 0 then
		return function(env, x) env[slot] = x end
	elseif hops == 1 then
		return function(env, x) env[0][slot] = x end
	end
	return function(env, x)
		local e = env
		for _ = 1, hops do e = e[0] end
		e[slot] = x
	end
end

-- A name's getter and setter as seen from scope `sc`.
local function resolve(sc, name, line)
	local v, hops = sc:lookup(name)
	if v then
		return getter(v, hops), setter(v, hops, false)
	end
	return function()
		local g = R.globals[name]
		if g == nil then throw("ReferenceError", name .. " is not defined") end
		return g
	end, function()
		throw("ReferenceError", name .. " is not defined")
	end
end

local new_regexp
function C.Regex(n)
	local ok, prog = pcall(Re.compile, n.pattern, n.flags)
	if not ok then Parse.fail(n.line, if type(prog) == "table" then prog.message else tostring(prog)) end
	return function() return new_regexp(prog) end
end

function C.Lit(n)
	local v = n.value
	return function() return v end
end
function C.Null()
	return function() return NULL end
end
function C.Id(n, sc)
	if n.name == "undefined" and not sc:lookup("undefined") then
		return function() return UNDEF end
	end
	return (resolve(sc, n.name, n.line))
end
function C.This(n, sc)
	local v, hops = sc:lookup("%this")
	if not v then return function() return UNDEF end end
	return getter(v, hops)
end

function C.Template(n, sc)
	local strs, exprs = n.strs, {}
	for i, e in n.exprs do exprs[i] = expr(e, sc) end
	local count = #exprs
	return function(env)
		local parts = table.create(count * 2 + 1)
		for i = 1, count do
			parts[2 * i - 1] = strs[i]
			parts[2 * i] = tostr(toprim(exprs[i](env)))
		end
		parts[2 * count + 1] = strs[count + 1]
		local s = table.concat(parts)
		if #s > 1024 then cells(#s // 1024) end
		return s
	end
end

function C.Array(n, sc)
	local items = {}
	local spread = false
	for i, e in n.elems do
		if e == false then
			items[i] = false
		elseif e.type == "Spread" then
			spread = true
			items[i] = { spread = expr(e.arg, sc) }
		else
			items[i] = expr(e, sc)
		end
	end
	local count = #n.elems
	if not spread then
		return function(env)
			local a = table.create(count)
			for i = 1, count do
				local f = items[i]
				if f then a[i] = f(env) end
			end
			return new_arr(a, count)
		end
	end
	return function(env)
		local a, len = {}, 0
		for i = 1, count do
			local f = items[i]
			if f == false then
				len += 1
			elseif type(f) == "table" then
				local vals, cnt = iterate(f.spread(env), "spread")
				for j = 1, (cnt or #vals) do
					len += 1
					a[len] = vals[j]
				end
			else
				len += 1
				a[len] = f(env)
			end
		end
		return new_arr(a, len)
	end
end

local function copy_props(target, src)
	if type(src) == "string" then
		for i, c in schars(src) do obj_put(target, numstr(i - 1), c) end
		return
	end
	if type(src) ~= "table" or src == UNDEF or src == NULL then return end
	for _, k in ownkeys(src) do
		obj_put(target, k, get(src, k))
	end
end

function C.Object(n, sc)
	local props = {}
	for i, p in n.props do
		if p.kind == "spread" then
			props[i] = { spread = expr(p.value, sc) }
		else
			local key = if p.computed then expr(p.key, sc) else key_of(p.key)
			local value = expr(p.value, sc)
			local fname = if p.value.type == "Function" and not p.value.name and not p.computed then key else nil
			props[i] = { key = key, value = value, computed = p.computed, fname = fname, acc = if p.kind == "get" or p.kind == "set" then p.kind else nil }
		end
	end
	return function(env)
		local o = new_obj(nil)
		for _, p in props do
			if p.spread then
				copy_props(o, p.spread(env))
			else
				local k = if p.computed then key_of(toprim(p.key(env))) else p.key
				local v = p.value(env)
				if p.fname and type(v) == "table" and v.t == FN and (v.name == nil or v.name == "") then v.name = p.fname end
				if p.acc then
					local cur = o.p[k]
					if type(cur) ~= "table" or cur.t ~= ACC then
						cur = { t = ACC }
						obj_put(o, k, cur)
					end
					if p.acc == "get" then cur.g = v else cur.s = v end
					o.acc = true
				else
					obj_put(o, k, v)
				end
			end
		end
		return o
	end
end

function C.Function(n, sc)
	return compile_fn(n, sc)
end

function C.Seq(n, sc)
	local list = {}
	for i, e in n.list do list[i] = expr(e, sc) end
	return function(env)
		local v
		for _, f in list do v = f(env) end
		return v
	end
end

function C.Cond(n, sc)
	local t, a, b = expr(n.test, sc), expr(n.cons, sc), expr(n.alt, sc)
	return function(env)
		if truthy(t(env)) then return a(env) end
		return b(env)
	end
end

function C.Logical(n, sc)
	local l, r = expr(n.left, sc), expr(n.right, sc)
	if n.op == "&&" then
		return function(env)
			local v = l(env)
			if not truthy(v) then return v end
			return r(env)
		end
	elseif n.op == "||" then
		return function(env)
			local v = l(env)
			if truthy(v) then return v end
			return r(env)
		end
	end
	return function(env)
		local v = l(env)
		if v ~= UNDEF and v ~= NULL and v ~= nil then return v end
		return r(env)
	end
end

function C.Binary(n, sc)
	local l, r = expr(n.left, sc), expr(n.right, sc)
	local op = n.op
	if op == "+" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a + b end
			return add(a, b)
		end
	elseif op == "-" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a - b end
			return tonum(a) - tonum(b)
		end
	elseif op == "*" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a * b end
			return tonum(a) * tonum(b)
		end
	elseif op == "/" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a / b end
			return tonum(a) / tonum(b)
		end
	elseif op == "<" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a < b end
			return less(a, b) == true
		end
	elseif op == ">" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a > b end
			return less(b, a) == true
		end
	elseif op == "<=" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a <= b end
			return less(b, a) == false
		end
	elseif op == ">=" then
		return function(env)
			local a, b = l(env), r(env)
			if type(a) == "number" and type(b) == "number" then return a >= b end
			return less(a, b) == false
		end
	elseif op == "===" then
		return function(env)
			local a, b = l(env), r(env)
			return a == b
		end
	elseif op == "!==" then
		return function(env)
			local a, b = l(env), r(env)
			return a ~= b
		end
	end
	local f = BINOPS[op]
	if not f then Parse.fail(n.line, "Unsupported operator " .. op) end
	return function(env)
		return f(l(env), r(env))
	end
end

function C.Unary(n, sc)
	local op = n.op
	if op == "typeof" then
		if n.arg.type == "Id" and not sc:lookup(n.arg.name) then
			local name = n.arg.name
			return function()
				local g = R.globals[name]
				if g == nil then return "undefined" end
				return typeof(g)
			end
		end
		local a = expr(n.arg, sc)
		return function(env) return typeof(a(env)) end
	elseif op == "delete" then
		if n.arg.type ~= "Member" then return function() return true end end
		local o = expr(n.arg.object, sc)
		local k = if n.arg.computed then expr(n.arg.key, sc) else nil
		local key = n.arg.key
		return function(env)
			local obj = o(env)
			return del(obj, if k then k(env) else key)
		end
	end
	local a = expr(n.arg, sc)
	if op == "!" then return function(env) return not truthy(a(env)) end end
	if op == "-" then
		return function(env)
			local v = a(env)
			if type(v) == "number" then return -v end
			return -tonum(v)
		end
	end
	if op == "+" then return function(env) return tonum(a(env)) end end
	if op == "~" then return function(env) return signed(bit32.bnot(touint32(a(env)))) end end
	if op == "void" then
		return function(env)
			a(env)
			return UNDEF
		end
	end
	Parse.fail(n.line, "Unsupported operator " .. op)
end

-- A reference: (env) -> read, write for an Id or a Member.
local function reference(n, sc)
	if n.type == "Id" then
		local g, s = resolve(sc, n.name, n.line)
		return function(env)
			return g(env), function(v) s(env, v) end
		end, g, s
	end
	if n.object.type == "Super" then
		local home = C.SuperHome(n, sc)
		local this = C.This(n, sc)
		local k = if n.computed then expr(n.key, sc) else nil
		local key = n.key
		return function(env)
			local kk = if k then toprim(k(env)) else key
			local recv = this(env)
			return super_get(home(env), kk, recv), function(v) set(recv, kk, v) end
		end
	end
	local o = expr(n.object, sc)
	local k = if n.computed then expr(n.key, sc) else nil
	local key = n.key
	if n.private then
		return function(env)
			local obj = o(env)
			return priv_get(obj, key), function(v) priv_set(obj, key, v) end
		end
	end
	return function(env)
		local obj = o(env)
		local kk = if k then toprim(k(env)) else key
		if obj == UNDEF or obj == NULL then
			throw("TypeError", `Cannot read properties of {tostr(obj)} (reading '{key_of(kk)}')`)
		end
		return get(obj, kk), function(v) set(obj, kk, v) end
	end
end

function C.Update(n, sc)
	local inc = if n.op == "++" then 1 else -1
	local prefix = n.prefix
	if n.arg.type == "Id" then
		local g, s = resolve(sc, n.arg.name, n.line)
		return function(env)
			local old = g(env)
			if type(old) ~= "number" then old = tonum(old) end
			local new = old + inc
			s(env, new)
			return if prefix then new else old
		end
	end
	local ref = reference(n.arg, sc)
	return function(env)
		local old, write = ref(env)
		old = tonum(old)
		local new = old + inc
		write(new)
		return if prefix then new else old
	end
end

function C.Assign(n, sc)
	local op = n.op
	local value = expr(n.value, sc)
	if op == "=" then
		local t = n.target
		if t.type == "Id" then
			local _, s = resolve(sc, t.name, n.line)
			local fname = if n.value.type == "Function" and not n.value.name then t.name else nil
			return function(env)
				local v = value(env)
				if fname and type(v) == "table" and (v.name == nil or v.name == "") then v.name = fname end
				s(env, v)
				return v
			end
		elseif t.type == "Member" and t.private then
			local o = expr(t.object, sc)
			local key = t.key
			return function(env)
				local obj = o(env)
				local v = value(env)
				priv_set(obj, key, v)
				return v
			end
		elseif t.type == "Member" and t.object.type ~= "Super" then
			local o = expr(t.object, sc)
			local k = if t.computed then expr(t.key, sc) else nil
			local key = t.key
			return function(env)
				local obj = o(env)
				local kk = if k then toprim(k(env)) else key
				local v = value(env)
				set(obj, kk, v)
				return v
			end
		end
		local bind = pattern_binder(t, sc, "assign")
		return function(env)
			local v = value(env)
			bind(env, v)
			return v
		end
	end
	local ref = reference(n.target, sc)
	local base = string.sub(op, 1, -2)
	if base == "&&" or base == "||" or base == "??" then
		return function(env)
			local old, write = ref(env)
			local go
			if base == "&&" then go = truthy(old)
			elseif base == "||" then go = not truthy(old)
			else go = old == UNDEF or old == NULL end
			if not go then return old end
			local v = value(env)
			write(v)
			return v
		end
	end
	local f = BINOPS[base]
	if base == "+" then
		return function(env)
			local old, write = ref(env)
			local v = value(env)
			local r
			if type(old) == "string" and type(v) == "string" then r = concat(old, v)
			elseif type(old) == "number" and type(v) == "number" then r = old + v
			else r = add(old, v) end
			write(r)
			return r
		end
	end
	return function(env)
		local old, write = ref(env)
		local r = f(old, value(env))
		write(r)
		return r
	end
end

local super_get
function C.Member(n, sc)
	if n.object.type == "Super" then
		local home = C.SuperHome(n, sc)
		local this = C.This(n, sc)
		local k = if n.computed then expr(n.key, sc) else nil
		local key = n.key
		return function(env)
			return super_get(home(env), if k then toprim(k(env)) else key, this(env))
		end
	end
	local o = expr(n.object, sc)
	local optional = n.optional
	if n.private then
		local key = n.key
		return function(env)
			local obj, short = o(env)
			if short then return UNDEF, true end
			if optional and (obj == UNDEF or obj == NULL) then return UNDEF, true end
			return priv_get(obj, key)
		end
	end
	if not n.computed then
		local key = n.key
		local what = src_name(n.object)
		return function(env)
			local obj, short = o(env)
			if short then return UNDEF, true end
			if obj == UNDEF or obj == NULL or obj == nil then
				if optional then return UNDEF, true end
				throw("TypeError", `Cannot read properties of {tostr(obj)} (reading '{key}') in {what}`)
			end
			if type(obj) == "table" and obj.t == OBJ and not obj.acc then
				local v = obj.p[key]
				if v ~= nil then return v end
			end
			return get(obj, key)
		end
	end
	local k = expr(n.key, sc)
	local what = src_name(n.object)
	return function(env)
		local obj, short = o(env)
		if short then return UNDEF, true end
		if obj == UNDEF or obj == NULL or obj == nil then
			if optional then return UNDEF, true end
			throw("TypeError", `Cannot read properties of {tostr(obj)} (reading '{key_of(k(env))}') in {what}`)
		end
		local key = k(env)
		if type(key) == "number" and type(obj) == "table" and obj.t == ARR then
			local v = obj.a[key + 1]
			if v ~= nil then return v end
			if key >= 0 and key == math.floor(key) then return UNDEF end
		end
		return get(obj, toprim(key))
	end
end

-- Arguments: a function (env) -> list, count
local function compile_args(args, sc)
	local fs = {}
	local spread = false
	for i, a in args do
		if a.type == "Spread" then
			spread = true
			fs[i] = { spread = expr(a.arg, sc) }
		else
			fs[i] = expr(a, sc)
		end
	end
	local count = #fs
	if not spread then
		return function(env)
			local out = table.create(count)
			for i = 1, count do out[i] = fs[i](env) end
			return out, count
		end, fs, count
	end
	return function(env)
		local out, len = {}, 0
		for i = 1, count do
			local f = fs[i]
			if type(f) == "table" then
				local vals, cnt = iterate(f.spread(env), "spread")
				for j = 1, (cnt or #vals) do
					len += 1
					out[len] = vals[j]
				end
			else
				len += 1
				out[len] = f(env)
			end
		end
		return out, len
	end, nil, nil
end

local function not_fn(name, v)
	throw("TypeError", name .. " is not a function (it is " .. (if v == UNDEF then "undefined" else typeof(v)) .. ")")
end

function C.Call(n, sc)
	local cal = n.callee
	local argsf, fs, count = compile_args(n.args, sc)
	local name = src_name(cal)
	local optional = n.optional
	local line = n.line
	-- callee: (env) -> fn, this
	local calleef
	if cal.type == "Super" then
		return C.SuperCall(n, sc, argsf)
	elseif cal.type == "Member" and cal.object.type == "Super" then
		local home = C.SuperHome(cal, sc)
		local this = C.This(cal, sc)
		local k = if cal.computed then expr(cal.key, sc) else nil
		local key = cal.key
		calleef = function(env)
			local recv = this(env)
			return super_get(home(env), if k then toprim(k(env)) else key, recv), recv
		end
	elseif cal.type == "Member" and cal.private then
		local o = expr(cal.object, sc)
		local key = cal.key
		local opt_member = cal.optional
		calleef = function(env)
			local obj, sh = o(env)
			if sh then return nil, nil, true end
			if opt_member and (obj == UNDEF or obj == NULL) then return nil, nil, true end
			return priv_get(obj, key), obj
		end
	elseif cal.type == "Member" then
		local o = expr(cal.object, sc)
		local k = if cal.computed then expr(cal.key, sc) else nil
		local key = cal.key
		local opt_member = cal.optional
		calleef = function(env)
			local obj, sh = o(env)
			if sh then return nil, nil, true end
			if obj == UNDEF or obj == NULL or obj == nil then
				if opt_member then return nil, nil, true end
				throw("TypeError", `Cannot read properties of {tostr(obj)} (reading '{key_of(if k then k(env) else key)}') in {name}`)
			end
			local kk = if k then toprim(k(env)) else key
			return get(obj, kk), obj
		end
	else
		local f = expr(cal, sc)
		calleef = function(env)
			local v, short = f(env)
			if short then return nil, nil, true end
			return v, UNDEF
		end
	end
	local function invoke(f, this, ...)
		if type(f) ~= "table" or f.t ~= FN then not_fn(name, f) end
		R.line = line
		local r = f.f(this, ...)
		if r == nil then return UNDEF end
		return r
	end
	if fs and count == 0 then
		return function(env)
			local f, this, short = calleef(env)
			if short then return UNDEF, true end
			if optional and (f == UNDEF or f == NULL) then return UNDEF, true end
			return invoke(f, this)
		end
	elseif fs and count == 1 then
		local a1 = fs[1]
		return function(env)
			local f, this, short = calleef(env)
			if short then return UNDEF, true end
			if optional and (f == UNDEF or f == NULL) then return UNDEF, true end
			return invoke(f, this, a1(env))
		end
	elseif fs and count == 2 then
		local a1, a2 = fs[1], fs[2]
		return function(env)
			local f, this, short = calleef(env)
			if short then return UNDEF, true end
			if optional and (f == UNDEF or f == NULL) then return UNDEF, true end
			local x = a1(env)
			return invoke(f, this, x, a2(env))
		end
	elseif fs and count == 3 then
		local a1, a2, a3 = fs[1], fs[2], fs[3]
		return function(env)
			local f, this, short = calleef(env)
			if short then return UNDEF, true end
			if optional and (f == UNDEF or f == NULL) then return UNDEF, true end
			local x = a1(env)
			local y = a2(env)
			return invoke(f, this, x, y, a3(env))
		end
	end
	return function(env)
		local f, this, short = calleef(env)
		if short then return UNDEF, true end
		if optional and (f == UNDEF or f == NULL) then return UNDEF, true end
		local list, len = argsf(env)
		return invoke(f, this, table.unpack(list, 1, len))
	end
end

function C.Chain(n, sc)
	local e = expr(n.expr, sc)
	return function(env)
		return (e(env))
	end
end

local construct

function C.New(n, sc)
	local f = expr(n.callee, sc)
	local argsf = compile_args(n.args, sc)
	local name = src_name(n.callee)
	return function(env)
		local fn = f(env)
		local list, len = argsf(env)
		if not callable(fn) then throw("TypeError", name .. " is not a constructor") end
		return construct(fn, list, len)
	end
end

local class_construct
construct = function(fn, list, len)
	if fn.cls then return class_construct(fn, fn, list, len) end
	if fn.construct then
		local r = fn.construct(table.unpack(list, 1, len))
		return r
	end
	if fn.native or fn.arrow then throw("TypeError", (fn.name or "function") .. " is not a constructor") end
	local o = new_obj(func_prototype(fn))
	local r = fn.f(o, table.unpack(list, 1, len))
	if type(r) == "table" and r ~= UNDEF and r ~= NULL and r.t then return r end
	return o
end

-- ── classes ───────────────────────────────────────────────────────────
-- A class is a constructor { cls = true, prototype, sup = parent, body =
-- its constructor function, fields, privm }. Methods and accessors sit on the
-- prototype (statics on the constructor) without being enumerable. Its
-- methods close over a class scope holding `%home` (the parent's prototype;
-- in statics the parent constructor) and `%cls`. A derived constructor gets
-- its object from super(…): R.ctor holds { nt = new.target, this } per
-- construction in progress.

super_get = function(home, k, recv)
	k = key_of(k)
	local h, guard = home, 0
	while h and guard < 64 do
		local v = h.p and h.p[k]
		if v ~= nil then
			if type(v) == "table" and v.t == ACC then return acc_get(v, recv) end
			return v
		end
		h = if h.t == FN then h.sup else h.proto
		guard += 1
	end
	if type(home) == "table" and home.t == FN then return FunctionProto[k] or ObjectProto[k] or UNDEF end
	return ObjectProto[k] or UNDEF
end

function C.SuperHome(n, sc)
	local v, hops = sc:lookup("%home")
	if not v then Parse.fail(n.line, "'super' keyword unexpected here") end
	return getter(v, hops)
end

local function is_object(v)
	return type(v) == "table" and v ~= UNDEF and v ~= NULL and v.t ~= nil and v.t ~= ACC
end

local function init_fields(cls, o)
	if #cls.privm > 0 or cls.has_priv then
		o.priv = o.priv or {}
		for _, m in cls.privm do
			if m.kind == "method" then
				o.priv[m.key] = m.f
			else
				local cur = o.priv[m.key]
				if type(cur) ~= "table" or cur.t ~= ACC then
					cur = { t = ACC }
					o.priv[m.key] = cur
				end
				if m.kind == "get" then cur.g = m.f else cur.s = m.f end
			end
		end
	end
	for _, f in cls.fields do
		local v = if f.init then call(f.init, o) else UNDEF
		if f.private then
			o.priv[f.key] = v
		elseif o.t == OBJ then
			obj_put(o, f.key, v)
		else
			set(o, f.key, v)
		end
	end
end

local function construct_parent(parent, nt, list, len)
	if parent == NULL then return new_obj(nt.prototype) end
	if parent.cls then return class_construct(parent, nt, list, len) end
	if parent.construct then
		local o = parent.construct(table.unpack(list, 1, len))
		if type(o) == "table" and o.t == OBJ then o.proto = nt.prototype end
		return o
	end
	if parent.native or parent.arrow then throw("TypeError", (parent.name or "function") .. " is not a constructor") end
	local o = new_obj(nt.prototype)
	local r = parent.f(o, table.unpack(list, 1, len))
	if is_object(r) then return r end
	return o
end

class_construct = function(cls, nt, list, len)
	local stack = R.ctor
	local depth = #stack + 1
	local frame = { nt = nt }
	stack[depth] = frame
	local ok, r = pcall(function()
		if not cls.derived then
			local o = new_obj(nt.prototype)
			frame.this = o
			init_fields(cls, o)
			if cls.body then
				local rv = cls.body.f(o, table.unpack(list, 1, len))
				if is_object(rv) then return rv end
			end
			return o
		end
		if cls.body then
			local rv = cls.body.f(nil, table.unpack(list, 1, len))
			if is_object(rv) then return rv end
			if not frame.this then
				throw("ReferenceError", "Must call super constructor in derived class before accessing 'this' or returning from derived constructor")
			end
			return frame.this
		end
		local o = construct_parent(cls.sup_ctor, nt, list, len)
		frame.this = o
		init_fields(cls, o)
		return o
	end)
	for i = #stack, depth, -1 do stack[i] = nil end
	if not ok then error(r, 0) end
	return r
end

-- super(…) in a derived constructor
function C.SuperCall(n, sc, argsf)
	local cv, chops = sc:lookup("%cls")
	local tv, thops = sc:lookup("%this")
	if not cv or not tv then Parse.fail(n.line, "'super' keyword unexpected here") end
	local cls_g = getter(cv, chops)
	local this_s = setter(tv, thops, true)
	return function(env)
		local cls = cls_g(env)
		local list, len = argsf(env)
		local frame = R.ctor[#R.ctor]
		if not cls.derived or not frame then throw("SyntaxError", "'super' keyword unexpected here") end
		if frame.this then throw("ReferenceError", "Super constructor may only be called once") end
		local o = construct_parent(cls.sup_ctor, frame.nt, list, len)
		frame.this = o
		this_s(env, o)
		init_fields(cls, o)
		return UNDEF
	end
end

local function field_fn(value, line)
	return { type = "Function", params = {}, body = { type = "Block", body = { { type = "Return", arg = value, line = line } }, line = line, hasFn = true }, line = line }
end

function C.Class(n, sc)
	local cs = new_scope(sc, true, nil)
	local home_v = cs:declare("%home", "const")
	local cls_v = cs:declare("%cls", "const")
	local name_v = if n.name then cs:declare(n.name, "const") else nil
	local ss = new_scope(cs, true, nil)
	local shome_v = ss:declare("%home", "const")
	local superf = if n.super then expr(n.super, sc) else nil
	local ctorf = if n.ctor then compile_fn(n.ctor, cs) else nil
	local members = {}
	for i, m in n.members do
		local scope = if m.static then ss else cs
		local e = { kind = m.kind, static = m.static, private = m.private, computed = m.computed, key = m.key }
		if m.computed then e.keyf = expr(m.key, cs) end
		if m.kind == "field" then
			if m.value then e.make = compile_fn(field_fn(m.value, m.line), scope) end
		else
			e.make = compile_fn(m.value, scope)
		end
		members[i] = e
	end
	local cname = n.name
	local home_slot, cls_slot, shome_slot = home_v.slot, cls_v.slot, shome_v.slot
	local name_slot = name_v and name_v.slot
	return function(env)
		local parent = nil
		if superf then
			parent = superf(env)
			if parent ~= NULL and not callable(parent) then
				throw("TypeError", "Class extends value " .. tostr(parent) .. " is not a constructor or null")
			end
		end
		local pproto = nil
		if parent and parent ~= NULL then
			local pp = if parent.cls or not parent.native then get(parent, "prototype") else parent.prototype
			if type(pp) == "table" and pp.t == OBJ then pproto = pp end
		end
		cells(2)
		local proto = { t = OBJ, p = {}, k = {}, proto = pproto }
		local ctor = { t = FN, name = cname or "", cls = true, prototype = proto, p = {}, k = {},
			sup = if parent and parent ~= NULL then parent else nil, sup_ctor = parent, derived = superf ~= nil,
			fields = {}, privm = {}, len = 0 }
		ctor.f = function()
			throw("TypeError", "Class constructor " .. (cname or "") .. " cannot be invoked without 'new'")
		end
		proto.p.constructor = ctor
		local cenv = { [0] = env, [home_slot] = pproto or false, [cls_slot] = ctor }
		if name_slot then cenv[name_slot] = ctor end
		local senv = { [0] = cenv, [shome_slot] = ctor.sup or false }
		if ctorf then
			ctor.body = ctorf(cenv)
			ctor.len = ctor.body.len
		end
		local statics = {}
		for _, e in members do
			local key = if e.computed then key_of(toprim(e.keyf(cenv))) else e.key
			if e.kind == "field" then
				local init = if e.make then e.make(if e.static then senv else cenv) else nil
				if e.static then
					table.insert(statics, { key = key, init = init, private = e.private })
				else
					table.insert(ctor.fields, { key = key, init = init, private = e.private })
					if e.private then ctor.has_priv = true end
				end
			else
				local f = e.make(if e.static then senv else cenv)
				f.name = (if e.kind == "get" then "get " elseif e.kind == "set" then "set " else "") .. key
				if e.private and not e.static then
					table.insert(ctor.privm, { key = key, kind = e.kind, f = f })
				elseif e.private then
					ctor.priv = ctor.priv or {}
					if e.kind == "method" then
						ctor.priv[key] = f
					else
						local cur = ctor.priv[key]
						if type(cur) ~= "table" or cur.t ~= ACC then
							cur = { t = ACC }
							ctor.priv[key] = cur
						end
						if e.kind == "get" then cur.g = f else cur.s = f end
					end
				else
					local target = if e.static then ctor else proto
					if e.kind == "method" then
						target.p[key] = f
					else
						local cur = target.p[key]
						if type(cur) ~= "table" or cur.t ~= ACC then
							cur = { t = ACC }
							target.p[key] = cur
						end
						if e.kind == "get" then cur.g = f else cur.s = f end
						target.acc = true
					end
				end
			end
		end
		for _, st in statics do
			local v = if st.init then call(st.init, ctor) else UNDEF
			if st.private then
				ctor.priv = ctor.priv or {}
				ctor.priv[st.key] = v
			else
				obj_put(ctor, st.key, v)
			end
		end
		return ctor
	end
end

expr = function(n, sc)
	local c = C[n.type]
	if not c then Parse.fail(n.line, "Unsupported expression " .. tostring(n.type)) end
	return c(n, sc)
end

-- Patterns: (env, value) -> () binding names (declared in sc) or assigning.
pattern_binder = function(p, sc, mode, kind)
	local t = p.type
	if t == "Id" then
		if mode == "assign" then
			local _, s = resolve(sc, p.name, p.line)
			return s
		end
		local v, hops = sc:lookup(p.name)
		return setter(v, hops, true)
	elseif t == "Member" then
		local o = expr(p.object, sc)
		local k = if p.computed then expr(p.key, sc) else nil
		local key = p.key
		return function(env, v)
			set(o(env), if k then toprim(k(env)) else key, v)
		end
	elseif t == "Default" then
		local inner = pattern_binder(p.target, sc, mode, kind)
		local dv = expr(p.value, sc)
		return function(env, v)
			if v == UNDEF or v == nil then v = dv(env) end
			inner(env, v)
		end
	elseif t == "ArrayPattern" then
		local parts = {}
		for i, e in p.elems do
			if e == false then
				parts[i] = false
			elseif e.type == "Rest" then
				parts[i] = { rest = pattern_binder(e.arg, sc, mode, kind) }
			else
				parts[i] = pattern_binder(e, sc, mode, kind)
			end
		end
		return function(env, v)
			if v == UNDEF or v == NULL or v == nil then throw("TypeError", tostr(v) .. " is not iterable") end
			local vals, cnt = iterate(v, "destructuring")
			cnt = cnt or #vals
			for i, b in parts do
				if b == false then
					continue
				elseif type(b) == "table" then
					local rest = {}
					for j = i, cnt do table.insert(rest, vals[j]) end
					b.rest(env, new_arr(rest))
				else
					local x = vals[i]
					b(env, if x == nil then UNDEF else x)
				end
			end
		end
	elseif t == "ObjectPattern" then
		local parts = {}
		for i, q in p.props do
			parts[i] = { key = if q.computed then expr(q.key, sc) else key_of(q.key), computed = q.computed, bind = pattern_binder(q.target, sc, mode, kind) }
		end
		local rest = if p.rest then pattern_binder(p.rest, sc, mode, kind) else nil
		return function(env, v)
			if v == UNDEF or v == NULL or v == nil then throw("TypeError", "Cannot destructure '" .. tostr(v) .. "'") end
			local used = {}
			for _, q in parts do
				local k = if q.computed then key_of(toprim(q.key(env))) else q.key
				used[k] = true
				q.bind(env, get(v, k))
			end
			if rest then
				local o = new_obj(nil)
				for _, k in ownkeys(v) do
					if not used[k] then obj_put(o, k, get(v, k)) end
				end
				rest(env, o)
			end
		end
	end
	Parse.fail(p.line or 0, "Invalid pattern")
end

local function pattern_names(p, out)
	if not p then return out end
	local t = p.type
	if t == "Id" then
		table.insert(out, p.name)
	elseif t == "Default" then
		pattern_names(p.target, out)
	elseif t == "Rest" then
		pattern_names(p.arg, out)
	elseif t == "ArrayPattern" then
		for _, e in p.elems do
			if e then pattern_names(e, out) end
		end
	elseif t == "ObjectPattern" then
		for _, q in p.props do pattern_names(q.target, out) end
		pattern_names(p.rest, out)
	end
	return out
end

-- `var` names of a function body (not inside nested functions).
local function var_names(node, out)
	if type(node) ~= "table" then return end
	local t = node.type
	if t == "Function" then return end
	if t == "Var" and node.kind == "var" then
		for _, d in node.decls do pattern_names(d.target, out) end
	end
	for k, v in node do
		if k ~= "fn" and type(v) == "table" then
			if v.type then
				var_names(v, out)
			else
				for _, x in v do
					if type(x) == "table" then
						if x.type then
							var_names(x, out)
						else
							-- switch cases, declarators
							for _, y in x do
								if type(y) == "table" then var_names(y, out) end
							end
						end
					end
				end
			end
		end
	end
end

-- Declares a block's let/const/function names before its statements run.
local function declare_block(body, sc)
	for _, s in body do
		if s.type == "Var" and s.kind ~= "var" then
			for _, d in s.decls do
				for _, name in pattern_names(d.target, {}) do
					if sc.map[name] and sc.map[name].block then
						Parse.fail(s.line, "Identifier '" .. name .. "' has already been declared")
					end
					local v = sc:declare(name, s.kind)
					v.block = true
				end
			end
		elseif s.type == "FuncDecl" then
			if not sc.map[s.name] or sc.map[s.name].kind ~= "function" then
				sc:declare(s.name, "function")
			end
		end
	end
end

local function seq(list)
	local n = #list
	if n == 0 then return function() end end
	if n == 1 then return list[1] end
	if n == 2 then
		local a, b = list[1], list[2]
		return function(env)
			local s, v = a(env)
			if s then return s, v end
			return b(env)
		end
	end
	return function(env)
		for i = 1, n do
			local s, v = list[i](env)
			if s then return s, v end
		end
	end
end

-- Statements in a scope that already exists (function body or block).
block_body = function(body, sc)
	declare_block(body, sc)
	local list = {}
	-- functions first (hoisted)
	for _, s in body do
		if s.type == "FuncDecl" then
			local make = compile_fn(s.fn, sc)
			local v, hops = sc:lookup(s.name)
			local put = setter(v, hops, true)
			table.insert(list, function(env)
				put(env, make(env))
			end)
		end
	end
	for _, s in body do
		if s.type ~= "FuncDecl" then
			table.insert(list, stmt(s, sc))
		end
	end
	return seq(list)
end

-- A block with its own run-time scope when needed.
function S.Block(n, sc)
	local mat = n.hasFn
	local inner = new_scope(sc, false, sc.fn)
	if mat then
		-- only when it declares something
		local declares = false
		for _, s in n.body do
			if (s.type == "Var" and s.kind ~= "var") or s.type == "FuncDecl" then
				declares = true
				break
			end
		end
		mat = declares
	end
	if mat then
		inner = new_scope(sc, true, sc.fn)
		local body = block_body(n.body, inner)
		return function(env)
			return body({ [0] = env })
		end
	end
	return block_body(n.body, inner)
end
S.Program = S.Block

function S.Empty()
	return function() end
end

function S.Expr(n, sc)
	local e = expr(n.expr, sc)
	local line = n.line
	return function(env)
		R.line = line
		e(env)
	end
end

function S.Var(n, sc)
	local list = {}
	for _, d in n.decls do
		local line = n.line
		if n.kind == "var" then
			-- declared at function entry; only the initializer runs here
			if d.init then
				local bind = pattern_binder(d.target, sc, "init")
				local init = expr(d.init, sc)
				local fname = if d.target.type == "Id" and d.init.type == "Function" and not d.init.name then d.target.name else nil
				table.insert(list, function(env)
					R.line = line
					local v = init(env)
					if fname and type(v) == "table" and (v.name == nil or v.name == "") then v.name = fname end
					bind(env, v)
				end)
			end
		elseif d.target.type == "Id" and d.init and d.init.type ~= "Function" and sc:lookup(d.target.name).home == sc:home() then
			-- the common case: a name in the current scope
			local slot = sc:lookup(d.target.name).slot
			local init = expr(d.init, sc)
			table.insert(list, function(env)
				R.line = line
				env[slot] = init(env)
			end)
		else
			local bind = pattern_binder(d.target, sc, "init")
			local init = if d.init then expr(d.init, sc) else nil
			local fname = if d.target.type == "Id" and d.init and d.init.type == "Function" and not d.init.name then d.target.name else nil
			table.insert(list, function(env)
				R.line = line
				local v = if init then init(env) else UNDEF
				if fname and type(v) == "table" and (v.name == nil or v.name == "") then v.name = fname end
				bind(env, v)
			end)
		end
	end
	return seq(list)
end

function S.FuncDecl(n, sc)
	-- in a statement position that isn't a block (if (x) function f(){}): treat as a block of one
	return S.Block({ type = "Block", body = { n }, hasFn = true, line = n.line }, sc)
end

function S.If(n, sc)
	local t = expr(n.test, sc)
	local a = stmt(n.cons, sc)
	local b = if n.alt then stmt(n.alt, sc) else nil
	local line = n.line
	if b then
		return function(env)
			R.line = line
			if truthy(t(env)) then return a(env) end
			return b(env)
		end
	end
	return function(env)
		R.line = line
		if truthy(t(env)) then return a(env) end
	end
end

-- Loop bodies: a break/continue signal for this loop (label or none).
local function loop_signal(s, v, labels)
	-- returns "break" | "continue" | nil (normal) | "out" (propagate)
	if s == nil then return nil end
	if s == BRK then
		if v == nil or (labels and labels[v]) then return "break" end
		return "out"
	end
	if s == CONT then
		if v == nil or (labels and labels[v]) then return "continue" end
		return "out"
	end
	return "out"
end

function S.While(n, sc, labels)
	local t = expr(n.test, sc)
	local body = stmt(n.body, sc)
	local line = n.line
	return function(env)
		while true do
			R.line = line
			if not truthy(t(env)) then break end
			tick()
			local s, v = body(env)
			if s then
				local what = loop_signal(s, v, labels)
				if what == "break" then break end
				if what == "out" then return s, v end
			end
		end
	end
end

function S.DoWhile(n, sc, labels)
	local t = expr(n.test, sc)
	local body = stmt(n.body, sc)
	return function(env)
		repeat
			tick()
			local s, v = body(env)
			if s then
				local what = loop_signal(s, v, labels)
				if what == "break" then break end
				if what == "out" then return s, v end
			end
		until not truthy(t(env))
	end
end

function S.For(n, sc, labels)
	local per_iter = n.hasFn and n.init and n.init.type == "Var" and n.init.kind ~= "var"
	local head = new_scope(sc, per_iter, sc.fn)
	local init
	if n.init then
		if n.init.type == "Var" then
			declare_block({ n.init }, head)
		end
		init = stmt(n.init, head)
	end
	local test = if n.test then expr(n.test, head) else nil
	local update = if n.update then expr(n.update, head) else nil
	local body = stmt(n.body, head)
	local line = n.line
	if not per_iter then
		return function(env)
			if init then init(env) end
			while true do
				R.line = line
				if test and not truthy(test(env)) then break end
				tick()
				local s, v = body(env)
				if s then
					local what = loop_signal(s, v, labels)
					if what == "break" then break end
					if what == "out" then return s, v end
				end
				if update then update(env) end
			end
		end
	end
	-- each iteration its own copy of the loop's let bindings
	return function(env)
		local scope = { [0] = env }
		init(scope)
		while true do
			R.line = line
			if test and not truthy(test(scope)) then break end
			tick()
			local s, v = body(scope)
			if s then
				local what = loop_signal(s, v, labels)
				if what == "break" then break end
				if what == "out" then return s, v end
			end
			local copy = table.clone(scope)
			scope = copy
			if update then update(scope) end
		end
	end
end

local function for_each_head(n, sc)
	-- returns scope for body, binder (env, value), materialize?
	local left = n.left
	if left.type == "Var" then
		local per_iter = n.hasFn and left.kind ~= "var"
		local head = new_scope(sc, per_iter, sc.fn)
		if left.kind ~= "var" then
			declare_block({ left }, head)
		end
		local bind = pattern_binder(left.decls[1].target, head, "init")
		return head, bind, per_iter
	end
	return sc, pattern_binder(left.target, sc, "assign"), false
end

function S.ForOf(n, sc, labels)
	local right = expr(n.right, sc)
	local head, bind, per_iter = for_each_head(n, sc)
	local body = stmt(n.body, head)
	return function(env)
		local src = right(env)
		local live = type(src) == "table" and src.t == ARR
		local vals, cnt
		if not live then vals, cnt = iterate(src, "for...of") end
		local i = 0
		while true do
			i += 1
			local x
			if live then
				-- arrays are read live, as their iterator does
				if i > src.n then break end
				x = src.a[i]
				if x == nil then x = UNDEF end
			else
				if i > (cnt or #vals) then break end
				x = vals[i]
			end
			tick()
			local scope = if per_iter then { [0] = env } else env
			bind(scope, x)
			local s, v = body(scope)
			if s then
				local what = loop_signal(s, v, labels)
				if what == "break" then break end
				if what == "out" then return s, v end
			end
		end
	end
end

function S.ForIn(n, sc, labels)
	local right = expr(n.right, sc)
	local head, bind, per_iter = for_each_head(n, sc)
	local body = stmt(n.body, head)
	return function(env)
		local o = right(env)
		if o == UNDEF or o == NULL then return end
		local keys = ownkeys(o)
		for _, k in keys do
			tick()
			if type(o) == "table" and o.t == OBJ and o.p[k] == nil then continue end
			local scope = if per_iter then { [0] = env } else env
			bind(scope, k)
			local s, v = body(scope)
			if s then
				local what = loop_signal(s, v, labels)
				if what == "break" then break end
				if what == "out" then return s, v end
			end
		end
	end
end

function S.Return(n, sc)
	local a = if n.arg then expr(n.arg, sc) else nil
	local line = n.line
	return function(env)
		R.line = line
		return RET, if a then a(env) else UNDEF
	end
end
function S.Break(n)
	local label = n.label
	return function() return BRK, label end
end
function S.Continue(n)
	local label = n.label
	return function() return CONT, label end
end

function S.Labeled(n, sc, labels)
	local set_ = { [n.label] = true }
	for k in (labels or {}) do set_[k] = true end
	local b = n.body
	local inner
	if b.type == "For" or b.type == "While" or b.type == "DoWhile" or b.type == "ForOf" or b.type == "ForIn" or b.type == "Labeled" then
		inner = S[b.type](b, sc, set_)
	else
		inner = stmt(b, sc)
	end
	local label = n.label
	return function(env)
		local s, v = inner(env)
		if s == BRK and v == label then return end
		return s, v
	end
end

function S.Throw(n, sc)
	local a = expr(n.arg, sc)
	local line = n.line
	return function(env)
		R.line = line
		throw_js(a(env))
	end
end

-- A caught Luau error as the JS value a catch sees, or nil to pass it on.
local function caught(err)
	if type(err) == "table" then
		if err.js_throw then return err.value end
		if err.js_limit then return nil end
	end
	local msg = tostring(err)
	if string.find(msg, "stack overflow", 1, true) then
		return nil
	end
	return new_error("Error", (string.gsub(msg, "^[^:]*:%d+: ", "")))
end

function S.Try(n, sc)
	local block = S.Block(n.block, sc)
	local handler, bind
	if n.handler then
		local hs = new_scope(sc, true, sc.fn)
		if n.param then
			for _, name in pattern_names(n.param, {}) do hs:declare(name, "let") end
			bind = pattern_binder(n.param, hs, "init")
		end
		local body = block_body(n.handler.body, hs)
		handler = function(env, value)
			local scope = { [0] = env }
			if bind then bind(scope, value) end
			return body(scope)
		end
	end
	local finalizer = if n.finalizer then S.Block(n.finalizer, sc) else nil
	return function(env)
		local depth = R.depth
		local ok, s, v = pcall(block, env)
		if not ok then
			R.depth = depth
			local err = s
			local value = if handler then caught(err) else nil
			if handler and value ~= nil then
				ok, s, v = pcall(handler, env, value)
				if not ok then
					err = s
				end
			end
			if not ok then
				if finalizer then
					local fs, fv = finalizer(env)
					if fs then return fs, fv end
				end
				error(err, 0)
			end
		end
		if finalizer then
			local fs, fv = finalizer(env)
			if fs then return fs, fv end
		end
		return s, v
	end
end

function S.Switch(n, sc, labels)
	local disc = expr(n.disc, sc)
	local inner = new_scope(sc, n.hasFn, sc.fn)
	local all = {}
	for _, c in n.cases do
		for _, s in c.body do table.insert(all, s) end
	end
	declare_block(all, inner)
	local cases = {}
	local default = nil
	for i, c in n.cases do
		local list = {}
		for _, s in c.body do
			if s.type == "FuncDecl" then
				local make = compile_fn(s.fn, inner)
				local v, hops = inner:lookup(s.name)
				local put = setter(v, hops, true)
				table.insert(list, function(env) put(env, make(env)) end)
			else
				table.insert(list, stmt(s, inner))
			end
		end
		cases[i] = { test = if c.test then expr(c.test, inner) else nil, body = seq(list) }
		if c.test == false then default = i end
	end
	local mat = n.hasFn
	return function(env)
		local scope = if mat then { [0] = env } else env
		local d = disc(scope)
		local start = nil
		for i, c in cases do
			if c.test and c.test(scope) == d then
				start = i
				break
			end
		end
		start = start or default
		if not start then return end
		for i = start, #cases do
			local s, v = cases[i].body(scope)
			if s then
				if s == BRK and (v == nil or (labels and labels[v])) then return end
				return s, v
			end
		end
	end
end

stmt = function(n, sc, labels)
	local c = S[n.type]
	if not c then Parse.fail(n.line, "Unsupported statement " .. tostring(n.type)) end
	return c(n, sc, labels)
end

-- A function: (env) -> JS function object.
compile_fn = function(n, sc)
	local fs = new_scope(sc, true, nil)
	fs.fn = fs
	local this_v = nil
	if not n.arrow then
		this_v = fs:declare("%this", "const")
	end
	-- the function's own name, visible inside a function expression
	local self_v = nil
	if n.name and not n.arrow and not n.method then
		self_v = fs:declare(n.name, "function")
	end
	local simple = true
	local params = {}
	for i, p in n.params do
		if p.type == "Id" then
			local v = fs:declare(p.name, "let")
			params[i] = v.slot
		else
			simple = false
			for _, name in pattern_names(p, {}) do fs:declare(name, "let") end
		end
	end
	local binders = {}
	local rest_binder = nil
	if not simple then
		for i, p in n.params do
			if p.type == "Rest" then
				rest_binder = { i = i, bind = pattern_binder(p.arg, fs, "init") }
			else
				binders[i] = pattern_binder(p, fs, "init")
			end
		end
	end
	local vars = {}
	var_names(n.body, vars)
	local var_slots = {}
	for _, name in vars do
		if not fs.map[name] or fs.map[name] == self_v then
			local v = fs:declare(name, "var")
			table.insert(var_slots, v.slot)
		end
	end
	local body = block_body(n.body.body, fs)
	local this_slot = this_v and this_v.slot
	local self_slot = self_v and self_v.slot
	local nparams = #n.params
	local has_vars = #var_slots > 0
	local arrow = n.arrow
	local name = n.name
	return function(env)
		local fobj = { t = FN, name = name, arrow = arrow, len = nparams }
		local function enter(this)
			local depth = R.depth + 1
			if depth > 400 then
				throw("RangeError", "Maximum call stack size exceeded")
			end
			R.depth = depth
			tick()
			local scope = { [0] = env }
			if this_slot then scope[this_slot] = this end
			if self_slot then scope[self_slot] = fobj end
			if has_vars then
				for _, s in var_slots do scope[s] = UNDEF end
			end
			return scope
		end
		local function leave(s, v)
			R.depth -= 1
			if s == RET then return v end
			return UNDEF
		end
		if simple then
			if nparams == 0 then
				fobj.f = function(this)
					return leave(body(enter(this)))
				end
			elseif nparams == 1 then
				local p1 = params[1]
				fobj.f = function(this, a)
					local scope = enter(this)
					scope[p1] = if a == nil then UNDEF else a
					return leave(body(scope))
				end
			elseif nparams == 2 then
				local p1, p2 = params[1], params[2]
				fobj.f = function(this, a, b)
					local scope = enter(this)
					scope[p1] = if a == nil then UNDEF else a
					scope[p2] = if b == nil then UNDEF else b
					return leave(body(scope))
				end
			elseif nparams == 3 then
				local p1, p2, p3 = params[1], params[2], params[3]
				fobj.f = function(this, a, b, c)
					local scope = enter(this)
					scope[p1] = if a == nil then UNDEF else a
					scope[p2] = if b == nil then UNDEF else b
					scope[p3] = if c == nil then UNDEF else c
					return leave(body(scope))
				end
			else
				fobj.f = function(this, ...)
					local scope = enter(this)
					for i = 1, nparams do
						local a = select(i, ...)
						scope[params[i]] = if a == nil then UNDEF else a
					end
					return leave(body(scope))
				end
			end
		else
			fobj.f = function(this, ...)
				local scope = enter(this)
				local count = select("#", ...)
				local args = { ... }
				for i = 1, nparams do
					local b = binders[i]
					if b then
						local a = args[i]
						b(scope, if a == nil then UNDEF else a)
					end
				end
				if rest_binder then
					local rest = {}
					for j = rest_binder.i, count do table.insert(rest, if args[j] == nil then UNDEF else args[j]) end
					rest_binder.bind(scope, new_arr(rest))
				end
				return leave(body(scope))
			end
		end
		return fobj
	end
end

-- ── builtins ──────────────────────────────────────────────────────────

local function arg_fn(f, what)
	if not callable(f) then throw("TypeError", tostr(f) .. " is not a function" .. (if what then " (" .. what .. ")" else "")) end
	return f
end

local function this_arr(this, name)
	if type(this) ~= "table" or this.t ~= ARR then throw("TypeError", "Array.prototype." .. name .. " called on a non-array") end
	return this
end

local function rel_index(i, len, default)
	if i == nil or i == UNDEF then return default end
	local n = tointeger(i)
	if n < 0 then return math.max(0, len + n) end
	return math.min(n, len)
end

local function sort_values(list, cmp)
	-- stable merge sort; cmp(a, b) -> number
	local n = #list
	if n < 2 then return list end
	local src, dst = list, table.create(n)
	local width = 1
	while width < n do
		local i = 1
		while i <= n do
			local mid = math.min(i + width, n + 1)
			local hi = math.min(i + 2 * width, n + 1)
			local a, b, k = i, mid, i
			while a < mid and b < hi do
				tick()
				if cmp(src[b], src[a]) < 0 then
					dst[k] = src[b]
					b += 1
				else
					dst[k] = src[a]
					a += 1
				end
				k += 1
			end
			while a < mid do
				dst[k] = src[a]
				a += 1
				k += 1
			end
			while b < hi do
				dst[k] = src[b]
				b += 1
				k += 1
			end
			i += 2 * width
		end
		src, dst = dst, src
		width *= 2
	end
	return src
end

local function default_cmp(a, b)
	if a == UNDEF then return if b == UNDEF then 0 else 1 end
	if b == UNDEF then return -1 end
	local x, y = tostr(a), tostr(b)
	if x < y then return -1 end
	if x > y then return 1 end
	return 0
end

local function flatten(out, a, depth)
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil then
			if depth > 0 and type(v) == "table" and v.t == ARR then
				flatten(out, v, depth - 1)
			else
				table.insert(out, v)
			end
		end
	end
end

local function def(t, name, f, arity)
	t[name] = native(name, f, arity)
end

-- Array.prototype
def(ArrayProto, "push", function(this, ...)
	local a = this_arr(this, "push")
	local n = select("#", ...)
	cells(n)
	if a.n + n > MAX_LEN then limit("Array too large") end
	for i = 1, n do
		a.n += 1
		a.a[a.n] = (select(i, ...))
	end
	return a.n
end, 1)
def(ArrayProto, "pop", function(this)
	local a = this_arr(this, "pop")
	if a.n == 0 then return UNDEF end
	local v = a.a[a.n]
	a.a[a.n] = nil
	a.n -= 1
	return if v == nil then UNDEF else v
end)
def(ArrayProto, "shift", function(this)
	local a = this_arr(this, "shift")
	if a.n == 0 then return UNDEF end
	local v = a.a[1]
	table.move(a.a, 2, a.n, 1)
	a.a[a.n] = nil
	a.n -= 1
	return if v == nil then UNDEF else v
end)
def(ArrayProto, "unshift", function(this, ...)
	local a = this_arr(this, "unshift")
	local n = select("#", ...)
	cells(n)
	if n > 0 then
		table.move(a.a, 1, a.n, n + 1)
		for i = 1, n do a.a[i] = (select(i, ...)) end
		a.n += n
	end
	return a.n
end, 1)
def(ArrayProto, "slice", function(this, s, e)
	local a = this_arr(this, "slice")
	local from = rel_index(s, a.n, 0)
	local to = rel_index(e, a.n, a.n)
	local out = {}
	local k = 0
	for i = from + 1, to do
		k += 1
		out[k] = a.a[i]
	end
	return new_arr(out, math.max(0, to - from))
end, 2)
def(ArrayProto, "splice", function(this, s, count, ...)
	local a = this_arr(this, "splice")
	local from = rel_index(s, a.n, 0)
	local del_n
	if s == nil then
		del_n = 0
	elseif count == nil then
		del_n = a.n - from
	else
		del_n = math.clamp(tointeger(count), 0, a.n - from)
	end
	local removed = {}
	for i = 1, del_n do removed[i] = a.a[from + i] end
	local add_n = select("#", ...)
	local items = { ... }
	local tail = {}
	for i = from + del_n + 1, a.n do table.insert(tail, a.a[i] == nil and UNDEF or a.a[i]) end
	for i = from + 1, a.n do a.a[i] = nil end
	local k = from
	for i = 1, add_n do
		k += 1
		a.a[k] = items[i]
	end
	for _, v in tail do
		k += 1
		a.a[k] = v
	end
	cells(add_n)
	a.n = k
	return new_arr(removed, del_n)
end, 2)
def(ArrayProto, "concat", function(this, ...)
	local a = this_arr(this, "concat")
	local out = table.move(a.a, 1, a.n, 1, table.create(a.n))
	local n = a.n
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		if type(v) == "table" and v.t == ARR then
			for j = 1, v.n do out[n + j] = v.a[j] end
			n += v.n
		else
			n += 1
			out[n] = v
		end
	end
	return new_arr(out, n)
end, 1)
def(ArrayProto, "join", function(this, sep)
	local a = this_arr(this, "join")
	return arr_join(a, if sep == nil or sep == UNDEF then "," else tostr(sep))
end, 1)
def(ArrayProto, "toString", function(this)
	return arr_join(this_arr(this, "toString"), ",")
end)
def(ArrayProto, "reverse", function(this)
	local a = this_arr(this, "reverse")
	local i, j = 1, a.n
	while i < j do
		a.a[i], a.a[j] = a.a[j], a.a[i]
		i += 1
		j -= 1
	end
	return a
end)
def(ArrayProto, "indexOf", function(this, v, from)
	local a = this_arr(this, "indexOf")
	for i = rel_index(from, a.n, 0) + 1, a.n do
		if a.a[i] == v then return i - 1 end
	end
	return -1
end, 1)
def(ArrayProto, "lastIndexOf", function(this, v)
	local a = this_arr(this, "lastIndexOf")
	for i = a.n, 1, -1 do
		if a.a[i] == v then return i - 1 end
	end
	return -1
end, 1)
def(ArrayProto, "includes", function(this, v)
	local a = this_arr(this, "includes")
	local nan = type(v) == "number" and v ~= v
	for i = 1, a.n do
		local x = a.a[i]
		if x == nil then x = UNDEF end
		if x == v or (nan and type(x) == "number" and x ~= x) then return true end
	end
	return false
end, 1)
def(ArrayProto, "at", function(this, i)
	local a = this_arr(this, "at")
	local n = tointeger(i)
	if n < 0 then n += a.n end
	local v = a.a[n + 1]
	if n < 0 or v == nil then return UNDEF end
	return v
end, 1)
local function iter_fn(name, body)
	def(ArrayProto, name, function(this, f, ctx)
		local a = this_arr(this, name)
		arg_fn(f, "Array.prototype." .. name)
		return body(a, f, if ctx == nil then UNDEF else ctx)
	end, 1)
end
iter_fn("forEach", function(a, f, ctx)
	local ff = f.f
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil then ff(ctx, v, i - 1, a) end
	end
	return UNDEF
end)
iter_fn("map", function(a, f, ctx)
	local ff = f.f
	local out = table.create(a.n)
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil then
			local r = ff(ctx, v, i - 1, a)
			out[i] = if r == nil then UNDEF else r
		end
	end
	return new_arr(out, a.n)
end)
iter_fn("filter", function(a, f, ctx)
	local ff = f.f
	local out = {}
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil and truthy(ff(ctx, v, i - 1, a)) then table.insert(out, v) end
	end
	return new_arr(out)
end)
iter_fn("some", function(a, f, ctx)
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil and truthy(f.f(ctx, v, i - 1, a)) then return true end
	end
	return false
end)
iter_fn("every", function(a, f, ctx)
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil and not truthy(f.f(ctx, v, i - 1, a)) then return false end
	end
	return true
end)
iter_fn("find", function(a, f, ctx)
	for i = 1, a.n do
		local v = a.a[i]
		if v == nil then v = UNDEF end
		if truthy(f.f(ctx, v, i - 1, a)) then return v end
	end
	return UNDEF
end)
iter_fn("findIndex", function(a, f, ctx)
	for i = 1, a.n do
		local v = a.a[i]
		if v == nil then v = UNDEF end
		if truthy(f.f(ctx, v, i - 1, a)) then return i - 1 end
	end
	return -1
end)
iter_fn("findLast", function(a, f, ctx)
	for i = a.n, 1, -1 do
		local v = a.a[i]
		if v == nil then v = UNDEF end
		if truthy(f.f(ctx, v, i - 1, a)) then return v end
	end
	return UNDEF
end)
iter_fn("findLastIndex", function(a, f, ctx)
	for i = a.n, 1, -1 do
		local v = a.a[i]
		if v == nil then v = UNDEF end
		if truthy(f.f(ctx, v, i - 1, a)) then return i - 1 end
	end
	return -1
end)
iter_fn("flatMap", function(a, f, ctx)
	local out = {}
	for i = 1, a.n do
		local v = a.a[i]
		if v ~= nil then
			local r = f.f(ctx, v, i - 1, a)
			if type(r) == "table" and r.t == ARR then
				for j = 1, r.n do table.insert(out, if r.a[j] == nil then UNDEF else r.a[j]) end
			else
				table.insert(out, if r == nil then UNDEF else r)
			end
		end
	end
	return new_arr(out)
end)
local function reducer(name, backwards)
	def(ArrayProto, name, function(this, f, ...)
		local a = this_arr(this, name)
		arg_fn(f, "Array.prototype." .. name)
		local has_init = select("#", ...) > 0
		local acc = (...)
		local from, to, step = 1, a.n, 1
		if backwards then from, to, step = a.n, 1, -1 end
		local i = from
		if not has_init then
			while (step > 0 and i <= to) or (step < 0 and i >= to) do
				if a.a[i] ~= nil then break end
				i += step
			end
			if (step > 0 and i > to) or (step < 0 and i < to) then
				throw("TypeError", "Reduce of empty array with no initial value")
			end
			acc = a.a[i]
			i += step
		end
		while (step > 0 and i <= to) or (step < 0 and i >= to) do
			local v = a.a[i]
			if v ~= nil then
				acc = f.f(UNDEF, acc, v, i - 1, a)
				if acc == nil then acc = UNDEF end
			end
			i += step
		end
		return acc
	end, 1)
end
reducer("reduce", false)
reducer("reduceRight", true)
def(ArrayProto, "sort", function(this, f)
	local a = this_arr(this, "sort")
	local cmp = default_cmp
	if f ~= nil and f ~= UNDEF then
		arg_fn(f, "Array.prototype.sort")
		cmp = function(x, y)
			if x == UNDEF then return if y == UNDEF then 0 else 1 end
			if y == UNDEF then return -1 end
			local r = tonum(f.f(UNDEF, x, y))
			if r ~= r then return 0 end
			return r
		end
	end
	local list = {}
	local holes = 0
	for i = 1, a.n do
		local v = a.a[i]
		if v == nil then holes += 1 else table.insert(list, v) end
	end
	local sorted = sort_values(list, cmp)
	for i = 1, a.n do a.a[i] = sorted[i] end
	return a
end, 1)
def(ArrayProto, "fill", function(this, v, s, e)
	local a = this_arr(this, "fill")
	for i = rel_index(s, a.n, 0) + 1, rel_index(e, a.n, a.n) do a.a[i] = if v == nil then UNDEF else v end
	return a
end, 1)
def(ArrayProto, "flat", function(this, depth)
	local a = this_arr(this, "flat")
	local out = {}
	flatten(out, a, if depth == nil or depth == UNDEF then 1 else tointeger(depth))
	return new_arr(out)
end)
def(ArrayProto, "keys", function(this)
	local a = this_arr(this, "keys")
	local out = {}
	for i = 1, a.n do out[i] = i - 1 end
	return new_arr(out, a.n)
end)
def(ArrayProto, "values", function(this)
	local a = this_arr(this, "values")
	local vals, cnt = iterate(a)
	return new_arr(vals, cnt)
end)
def(ArrayProto, "entries", function(this)
	local a = this_arr(this, "entries")
	local out = {}
	for i = 1, a.n do out[i] = new_arr({ i - 1, if a.a[i] == nil then UNDEF else a.a[i] }, 2) end
	return new_arr(out, a.n)
end)

-- String.prototype
local function this_str(this)
	if type(this) == "string" then return this end
	return tostr(this)
end
def(StringProto, "charAt", function(this, i)
	local s = this_str(this)
	local n = if i == nil or i == UNDEF then 0 else tointeger(i)
	if n < 0 then return "" end
	return ssub(s, n, n + 1)
end, 1)
def(StringProto, "charCodeAt", function(this, i)
	local s = this_str(this)
	local n = if i == nil or i == UNDEF then 0 else tointeger(i)
	if n < 0 then return 0 / 0 end
	return scode(s, n)
end, 1)
StringProto.codePointAt = StringProto.charCodeAt
def(StringProto, "at", function(this, i)
	local s = this_str(this)
	local n = tointeger(i)
	if n < 0 then n += slen(s) end
	local c = ssub(s, n, n + 1)
	return if n < 0 or c == "" then UNDEF else c
end, 1)
def(StringProto, "indexOf", function(this, sub, from)
	local s = this_str(this)
	return sfind(s, tostr(sub), if from == nil or from == UNDEF then 0 else math.max(0, tointeger(from)))
end, 1)
def(StringProto, "lastIndexOf", function(this, sub)
	local s, t = this_str(this), tostr(sub)
	local last, at = -1, 0
	while true do
		local r = sfind(s, t, at)
		if r < 0 then break end
		last = r
		at = r + 1
		tick()
	end
	return last
end, 1)
def(StringProto, "includes", function(this, sub, from)
	return sfind(this_str(this), tostr(sub), if from == nil or from == UNDEF then 0 else math.max(0, tointeger(from))) >= 0
end, 1)
def(StringProto, "startsWith", function(this, sub, pos)
	local s, t = this_str(this), tostr(sub)
	local p = if pos == nil or pos == UNDEF then 0 else math.max(0, tointeger(pos))
	return ssub(s, p, p + slen(t)) == t
end, 1)
def(StringProto, "endsWith", function(this, sub)
	local s, t = this_str(this), tostr(sub)
	return #t <= #s and string.sub(s, #s - #t + 1) == t
end, 1)
def(StringProto, "slice", function(this, a, b)
	local s = this_str(this)
	local n = slen(s)
	local from = rel_index(a, n, 0)
	local to = rel_index(b, n, n)
	if from >= to then return "" end
	return ssub(s, from, to)
end, 2)
def(StringProto, "substring", function(this, a, b)
	local s = this_str(this)
	local n = slen(s)
	local from = math.clamp(if a == nil or a == UNDEF then 0 else tointeger(a), 0, n)
	local to = math.clamp(if b == nil or b == UNDEF then n else tointeger(b), 0, n)
	if from > to then from, to = to, from end
	return ssub(s, from, to)
end, 2)
def(StringProto, "substr", function(this, a, len)
	local s = this_str(this)
	local n = slen(s)
	local from = rel_index(a, n, 0)
	local count = if len == nil or len == UNDEF then n - from else math.clamp(tointeger(len), 0, n - from)
	return ssub(s, from, from + count)
end, 2)
-- Case for ASCII, Latin-1, Latin Extended-A, Greek and Cyrillic.
local function recase(s, up)
	if ascii(s) then return if up then string.upper(s) else string.lower(s) end
	local out = {}
	for _, c in utf8.codes(s) do
		if up then
			if (c >= 97 and c <= 122) or (c >= 0xE0 and c <= 0xFE and c ~= 0xF7) or (c >= 0x3B1 and c <= 0x3C9 and c ~= 0x3C2) or (c >= 0x430 and c <= 0x44F) then c -= 32
			elseif c >= 0x450 and c <= 0x45F then c -= 80
			elseif c >= 0x100 and c <= 0x17F and c % 2 == 1 and c ~= 0x131 and c ~= 0x138 and c ~= 0x149 then c -= 1 end
		else
			if (c >= 65 and c <= 90) or (c >= 0xC0 and c <= 0xDE and c ~= 0xD7) or (c >= 0x391 and c <= 0x3A9 and c ~= 0x3A2) or (c >= 0x410 and c <= 0x42F) then c += 32
			elseif c >= 0x400 and c <= 0x40F then c += 80
			elseif c >= 0x100 and c <= 0x17F and c % 2 == 0 and c ~= 0x130 and c ~= 0x138 then c += 1 end
		end
		table.insert(out, utf8.char(c))
	end
	return table.concat(out)
end
def(StringProto, "toUpperCase", function(this) return recase(this_str(this), true) end)
def(StringProto, "toLowerCase", function(this) return recase(this_str(this), false) end)
StringProto.toLocaleUpperCase = StringProto.toUpperCase
StringProto.toLocaleLowerCase = StringProto.toLowerCase
def(StringProto, "trim", function(this) return (string.match(this_str(this), "^%s*(.-)%s*$")) end)
def(StringProto, "trimStart", function(this) return (string.match(this_str(this), "^%s*(.*)$")) end)
def(StringProto, "trimEnd", function(this) return (string.match(this_str(this), "^(.-)%s*$")) end)
local function pad(this, len, fill, start)
	local s = this_str(this)
	local target = tointeger(len)
	local f = if fill == nil or fill == UNDEF then " " else tostr(fill)
	local n = slen(s)
	if target <= n or f == "" then return s end
	if target > MAX_LEN then limit("String too long") end
	local need = target - n
	local reps = string.rep(f, math.ceil(need / slen(f)))
	local p = ssub(reps, 0, need)
	return if start then p .. s else s .. p
end
def(StringProto, "padStart", function(this, len, fill) return pad(this, len, fill, true) end, 2)
def(StringProto, "padEnd", function(this, len, fill) return pad(this, len, fill, false) end, 2)
def(StringProto, "repeat", function(this, count)
	local s = this_str(this)
	local n = tointeger(count)
	if n < 0 or n == math.huge then throw("RangeError", "Invalid count value: " .. tostr(count)) end
	if #s * n > 67108864 then limit("String too long") end
	cells((#s * n) // 1024)
	return string.rep(s, n)
end, 1)
def(StringProto, "concat", function(this, ...)
	local s = this_str(this)
	for i = 1, select("#", ...) do s = concat(s, tostr((select(i, ...)))) end
	return s
end, 1)
local rx_split
def(StringProto, "split", function(this, sep, lim)
	local s = this_str(this)
	local max = if lim == nil or lim == UNDEF then math.huge else touint32(lim)
	local out = {}
	if sep == nil or sep == UNDEF then
		out[1] = s
	elseif type(sep) == "table" and sep.rx ~= nil then
		return rx_split(s, sep, max)
	else
		local p = tostr(sep)
		if p == "" then
			out = schars(s)
		else
			local at = 1
			while true do
				local i, j = string.find(s, p, at, true)
				if not i then break end
				table.insert(out, string.sub(s, at, i - 1))
				at = j + 1
				tick()
			end
			table.insert(out, string.sub(s, at))
		end
	end
	while #out > max do table.remove(out) end
	return new_arr(out)
end, 2)
local function replace(this, pat, rep, all)
	local s = this_str(this)
	local p = tostr(pat)
	local fn = callable(rep) and rep
	local r = if fn then nil else tostr(rep)
	local out = {}
	local at = 1
	local count = 0
	while true do
		local i, j
		if p == "" then
			i, j = at, at - 1
			if at > #s + 1 then break end
		else
			i, j = string.find(s, p, at, true)
		end
		if not i then break end
		table.insert(out, string.sub(s, at, i - 1))
		local matched = string.sub(s, i, j)
		if fn then
			table.insert(out, tostr(call(fn, UNDEF, matched, (utf8.len(string.sub(s, 1, i - 1)) or (i - 1)), s)))
		else
			local expanded = string.gsub(r, "%$([%$&])", function(c)
				if c == "$" then return "$" end
				return matched
			end)
			table.insert(out, expanded)
		end
		count += 1
		tick()
		if p == "" then
			table.insert(out, string.sub(s, i, i))
			at = i + 1
		else
			at = j + 1
		end
		if not all then break end
	end
	table.insert(out, string.sub(s, at))
	return table.concat(out)
end
-- ── regular expressions (code_js_regex.luau) ─────────────────────────
local RegExpProtoObj = { t = OBJ, p = {}, k = {}, acc = true }
local function is_regexp(v)
	return type(v) == "table" and v.rx ~= nil
end
local function compile_rt(src, flags)
	local ok, prog = pcall(Re.compile, src, flags)
	if not ok then throw("SyntaxError", if type(prog) == "table" then prog.message else tostring(prog)) end
	return prog
end
new_regexp = function(prog)
	cells(2)
	-- lastIndex is own but not enumerable (not in `k`)
	return { t = OBJ, p = { lastIndex = 0 }, k = {}, proto = RegExpProtoObj, rx = prog }
end
local cps_s, cps_a, cps_n = nil, nil, 0
local function cps_of(str)
	if str ~= cps_s then
		local ok, a, n = pcall(Re.cps, str)
		if not ok then
			a = { string.byte(str, 1, -1) }
			n = #a
		end
		cells(n // 16 + 1)
		cps_s, cps_a, cps_n = str, a, n
	end
	return cps_a, cps_n
end
local function group_text(str, caps, g)
	local a, b = caps[2 * g], caps[2 * g + 1]
	if a == nil then return UNDEF end
	return ssub(str, a, b)
end
local function groups_obj(prog, str, caps)
	if next(prog.names) == nil then return UNDEF end
	local o = new_obj(nil)
	local list = {}
	for name, idx in prog.names do table.insert(list, { name, idx }) end
	table.sort(list, function(x, y) return x[2] < y[2] end)
	for _, kv in list do obj_put(o, kv[1], group_text(str, caps, kv[2])) end
	return o
end
local function build_match(prog, str, caps)
	local items = { ssub(str, caps[0], caps[1]) }
	for g = 1, prog.ngroups do items[g + 1] = group_text(str, caps, g) end
	local a = new_arr(items, prog.ngroups + 1)
	set(a, "index", caps[0])
	set(a, "input", str)
	set(a, "groups", groups_obj(prog, str, caps))
	return a
end
local function rx_exec(rx, str)
	local prog = rx.rx
	local keep = prog.flags.g or prog.flags.y
	local cps, n = cps_of(str)
	local at = 0
	if keep then
		at = tointeger(get(rx, "lastIndex"))
		if at > n or at < 0 then
			set(rx, "lastIndex", 0)
			return NULL
		end
	end
	local caps = Re.exec(prog, cps, n, at, tick)
	if not caps then
		if keep then set(rx, "lastIndex", 0) end
		return NULL
	end
	if keep then set(rx, "lastIndex", caps[1]) end
	return build_match(prog, str, caps)
end
-- every match of a global pattern, in order (empty matches step on)
local function each_match(prog, str, f)
	local cps, n = cps_of(str)
	local at = 0
	while at <= n do
		local caps = Re.exec(prog, cps, n, at, tick)
		if not caps then break end
		if f(caps) == false then break end
		at = if caps[1] == caps[0] then caps[1] + 1 else caps[1]
		tick()
	end
end
-- "$&", "$1", "$<name>", "$`", "$'", "$$" in a replacement
local function expand(r, str, n, caps, prog)
	if not string.find(r, "$", 1, true) then return r end
	local out = {}
	local i, len = 1, #r
	while i <= len do
		local c = string.sub(r, i, i)
		if c ~= "$" or i == len then
			table.insert(out, c)
			i += 1
		else
			local d = string.sub(r, i + 1, i + 1)
			if d == "$" then
				table.insert(out, "$")
				i += 2
			elseif d == "&" then
				table.insert(out, ssub(str, caps[0], caps[1]))
				i += 2
			elseif d == "`" then
				table.insert(out, ssub(str, 0, caps[0]))
				i += 2
			elseif d == "'" then
				table.insert(out, ssub(str, caps[1], n))
				i += 2
			elseif string.match(d, "%d") then
				local two = tonumber(string.sub(r, i + 1, i + 2))
				local one = tonumber(d)
				if two and two >= 10 and two <= prog.ngroups and string.match(string.sub(r, i + 2, i + 2), "%d") then
					local t = group_text(str, caps, two)
					table.insert(out, if t == UNDEF then "" else t)
					i += 3
				elseif one >= 1 and one <= prog.ngroups then
					local t = group_text(str, caps, one)
					table.insert(out, if t == UNDEF then "" else t)
					i += 2
				else
					table.insert(out, "$")
					i += 1
				end
			elseif d == "<" and next(prog.names) ~= nil then
				local close = string.find(r, ">", i + 2, true)
				if close then
					local idx = prog.names[string.sub(r, i + 2, close - 1)]
					local t = if idx then group_text(str, caps, idx) else UNDEF
					table.insert(out, if t == UNDEF then "" else t)
					i = close + 1
				else
					table.insert(out, "$")
					i += 1
				end
			else
				table.insert(out, "$")
				i += 1
			end
		end
	end
	return table.concat(out)
end
local function rx_replace(this, rx, rep, all)
	local str = this_str(this)
	local prog = rx.rx
	if all and not prog.flags.g then throw("TypeError", "replaceAll must be called with a global RegExp") end
	local fn = callable(rep) and rep
	local r = if fn then nil else tostr(rep)
	local cps, n = cps_of(str)
	local out, last = {}, 0
	local function one(caps)
		local ms, me = caps[0], caps[1]
		table.insert(out, ssub(str, last, ms))
		if fn then
			local args = { ssub(str, ms, me) }
			for g = 1, prog.ngroups do args[g + 1] = group_text(str, caps, g) end
			local cnt = prog.ngroups + 1
			args[cnt + 1] = ms
			args[cnt + 2] = str
			cnt += 2
			if next(prog.names) ~= nil then
				cnt += 1
				args[cnt] = groups_obj(prog, str, caps)
			end
			table.insert(out, tostr(call(fn, UNDEF, table.unpack(args, 1, cnt))))
		else
			table.insert(out, expand(r, str, n, caps, prog))
		end
		last = me
		-- (a replacer may run other patterns: keep this string's code points)
		cps_s, cps_a, cps_n = str, cps, n
	end
	if prog.flags.g then
		each_match(prog, str, one)
		set(rx, "lastIndex", 0)
	else
		local caps = Re.exec(prog, cps, n, 0, tick)
		if caps then one(caps) end
	end
	table.insert(out, ssub(str, last, n))
	return table.concat(out)
end
def(StringProto, "replace", function(this, p, r)
	if is_regexp(p) then return rx_replace(this, p, r, false) end
	return replace(this, p, r, false)
end, 2)
def(StringProto, "replaceAll", function(this, p, r)
	if is_regexp(p) then return rx_replace(this, p, r, true) end
	return replace(this, p, r, true)
end, 2)
def(StringProto, "localeCompare", function(this, other)
	local a, b = this_str(this), tostr(other)
	if a < b then return -1 end
	if a > b then return 1 end
	return 0
end, 1)
def(StringProto, "toString", function(this) return this_str(this) end)
def(StringProto, "valueOf", function(this) return this_str(this) end)
local function as_regexp(v, flags)
	if is_regexp(v) then return v end
	return new_regexp(compile_rt(if v == nil or v == UNDEF then "(?:)" else tostr(v), flags or ""))
end
def(StringProto, "match", function(this, re)
	local str = this_str(this)
	local rx = as_regexp(re)
	if not rx.rx.flags.g then return rx_exec(rx, str) end
	local out = {}
	each_match(rx.rx, str, function(caps) table.insert(out, ssub(str, caps[0], caps[1])) end)
	set(rx, "lastIndex", 0)
	if #out == 0 then return NULL end
	return new_arr(out)
end, 1)
def(StringProto, "matchAll", function(this, re)
	local str = this_str(this)
	if is_regexp(re) and not re.rx.flags.g then
		throw("TypeError", "String.prototype.matchAll called with a non-global RegExp argument")
	end
	local rx = as_regexp(re, "g")
	local out = {}
	each_match(rx.rx, str, function(caps) table.insert(out, build_match(rx.rx, str, caps)) end)
	return new_arr(out)
end, 1)
def(StringProto, "search", function(this, re)
	local str = this_str(this)
	local rx = as_regexp(re)
	local cps, n = cps_of(str)
	local caps = Re.exec(rx.rx, cps, n, 0, tick)
	return if caps then caps[0] else -1
end, 1)

def(RegExpProtoObj.p, "exec", function(this, str)
	if not is_regexp(this) then throw("TypeError", "RegExp.prototype.exec called on an incompatible receiver") end
	return rx_exec(this, tostr(if str == nil then UNDEF else str))
end, 1)
def(RegExpProtoObj.p, "test", function(this, str)
	if not is_regexp(this) then throw("TypeError", "RegExp.prototype.test called on an incompatible receiver") end
	return rx_exec(this, tostr(if str == nil then UNDEF else str)) ~= NULL
end, 1)
def(RegExpProtoObj.p, "toString", function(this)
	if not is_regexp(this) then return "/(?:)/" end
	return "/" .. (if this.rx.source == "" then "(?:)" else this.rx.source) .. "/" .. this.rx.flagstr
end)
local function rx_flag(name, letter)
	RegExpProtoObj.p[name] = { t = ACC, g = native("get " .. name, function(this)
		if not is_regexp(this) then return UNDEF end
		return this.rx.flags[letter] == true
	end) }
end
rx_flag("global", "g")
rx_flag("ignoreCase", "i")
rx_flag("multiline", "m")
rx_flag("dotAll", "s")
rx_flag("unicode", "u")
rx_flag("sticky", "y")
rx_flag("hasIndices", "d")
RegExpProtoObj.p.source = { t = ACC, g = native("get source", function(this)
	if not is_regexp(this) then return "(?:)" end
	return if this.rx.source == "" then "(?:)" else this.rx.source
end) }
RegExpProtoObj.p.flags = { t = ACC, g = native("get flags", function(this)
	if not is_regexp(this) then return "" end
	local out = {}
	for _, l in { "d", "g", "i", "m", "s", "u", "y" } do
		if this.rx.flags[l] then table.insert(out, l) end
	end
	return table.concat(out)
end) }
local function make_regexp(pat, flags)
	local src, fl
	if is_regexp(pat) then
		src = pat.rx.source
		fl = if flags == nil or flags == UNDEF then pat.rx.flagstr else tostr(flags)
	else
		src = if pat == nil or pat == UNDEF then "" else tostr(pat)
		fl = if flags == nil or flags == UNDEF then "" else tostr(flags)
	end
	return new_regexp(compile_rt(src, fl))
end
rx_split = function(s, sep, max)
	local out = {}
	local prog = sep.rx
	local cps, n = cps_of(s)
	if n == 0 then
		if Re.exec(prog, cps, 0, 0, tick) then return new_arr({}) end
		return new_arr({ s })
	end
	local p, q = 0, 0
	while q < n and #out < max do
		local caps = Re.exec(prog, cps, n, q, tick)
		if not caps or caps[0] >= n then break end
		local ms, me = caps[0], caps[1]
		if me == p or (me == ms and ms == p) then
			q = ms + 1
		else
			table.insert(out, ssub(s, p, ms))
			for g = 1, prog.ngroups do
				if #out >= max then break end
				table.insert(out, group_text(s, caps, g))
			end
			p = me
			q = if me == ms then me + 1 else me
		end
		tick()
	end
	if #out < max then table.insert(out, ssub(s, p, n)) end
	return new_arr(out)
end
local RegExpCtor = native("RegExp", function(_, pat, flags) return make_regexp(pat, flags) end, 2)
RegExpCtor.construct = function(pat, flags) return make_regexp(pat, flags) end
RegExpCtor.check = function(v) return is_regexp(v) end
RegExpCtor.prototype = RegExpProtoObj
RegExpProtoObj.p.constructor = RegExpCtor

-- Number.prototype
local function this_num(this)
	if type(this) == "number" then return this end
	return tonum(this)
end

local FIXED = {}
for i = 0, 20 do FIXED[i] = "%." .. i .. "f" end

-- x.toFixed(d), rounding the exact binary value half up as JS does.
local function to_fixed(x, d)
	if x ~= x then return "NaN" end
	if math.abs(x) >= 1e21 then return numstr(x) end
	local neg = x < 0
	local a = math.abs(x)
	-- C rounds an exact tie to even, JS up; anything else formats the same
	if d <= 20 and a < 1e15 then
		local m = a * 10 ^ d
		if m - math.floor(m) ~= 0.5 then
			local s = string.format(FIXED[d], a)
			return if neg then "-" .. s else s
		end
	end
	local exact = string.format("%." .. math.min(d + 30, 99) .. "f", a)
	local int, frac = string.match(exact, "^(%d+)%.?(%d*)$")
	if #frac < d + 1 then frac ..= string.rep("0", d + 1 - #frac) end
	local keep = int .. string.sub(frac, 1, d)
	local nextd = string.byte(frac, d + 1) or 48
	if nextd >= 53 then
		-- add one to the last kept digit
		local digits = {}
		for i = 1, #keep do digits[i] = string.byte(keep, i) - 48 end
		local i = #digits
		while i >= 1 do
			if digits[i] < 9 then
				digits[i] += 1
				break
			end
			digits[i] = 0
			i -= 1
		end
		local s = table.concat(digits)
		if i < 1 then s = "1" .. s end
		keep = s
	end
	local ip = string.sub(keep, 1, #keep - d)
	local fp = string.sub(keep, #keep - d + 1)
	if ip == "" then ip = "0" end
	local out = if d > 0 then ip .. "." .. fp else ip
	if neg then out = "-" .. out end
	return out
end
M.to_fixed = to_fixed

local DIGITS = "0123456789abcdefghijklmnopqrstuvwxyz"
local function radix_str(x, radix)
	if radix == 10 then return numstr(x) end
	if x ~= x then return "NaN" end
	if x == math.huge then return "Infinity" end
	if x == -math.huge then return "-Infinity" end
	local neg = x < 0
	local a = math.abs(x)
	local ip = math.floor(a)
	local fp = a - ip
	local out = {}
	if ip == 0 then
		out[1] = "0"
	else
		while ip > 0 do
			local d = ip % radix
			table.insert(out, 1, string.sub(DIGITS, d + 1, d + 1))
			ip = (ip - d) / radix
		end
	end
	local s = table.concat(out)
	if fp > 0 then
		local f = {}
		for _ = 1, 20 do
			fp *= radix
			local d = math.floor(fp)
			table.insert(f, string.sub(DIGITS, d + 1, d + 1))
			fp -= d
			if fp == 0 then break end
		end
		s ..= "." .. string.gsub(table.concat(f), "0+$", "")
	end
	return if neg then "-" .. s else s
end

def(NumberProto, "toFixed", function(this, d)
	local digits = if d == nil or d == UNDEF then 0 else tointeger(d)
	if digits < 0 or digits > 100 then throw("RangeError", "toFixed() digits argument must be between 0 and 100") end
	return to_fixed(this_num(this), digits)
end, 1)
def(NumberProto, "toString", function(this, radix)
	local r = if radix == nil or radix == UNDEF then 10 else tointeger(radix)
	if r < 2 or r > 36 then throw("RangeError", "toString() radix must be between 2 and 36") end
	return radix_str(this_num(this), r)
end, 1)
def(NumberProto, "toPrecision", function(this, p)
	local x = this_num(this)
	if p == nil or p == UNDEF then return numstr(x) end
	local n = tointeger(p)
	if n < 1 or n > 100 then throw("RangeError", "toPrecision() argument must be between 1 and 100") end
	if x ~= x or x == math.huge or x == -math.huge then return numstr(x) end
	if x == 0 then return if n > 1 then "0." .. string.rep("0", n - 1) else "0" end
	local e = math.floor(math.log10(math.abs(x)))
	local s = string.format("%." .. (n - 1) .. "e", x)
	e = tonumber(string.match(s, "e([+-]%d+)$"))
	if e < -6 or e >= n then
		local m, ex = string.match(s, "^(.-)e([+-]%d+)$")
		local exn = tonumber(ex)
		return m .. "e" .. (if exn < 0 then "-" else "+") .. tostring(math.abs(exn))
	end
	return to_fixed(x, math.max(0, n - 1 - e))
end, 1)
def(NumberProto, "valueOf", function(this) return this_num(this) end)
-- en-US grouping, at most 3 fraction digits (Node's default locale)
def(NumberProto, "toLocaleString", function(this)
	local x = this_num(this)
	if x ~= x then return "NaN" end
	if x == math.huge then return "∞" end
	if x == -math.huge then return "-∞" end
	local neg = x < 0
	local r = math.abs(x)
	local fixed = string.format("%.3f", r)
	local int, frac = string.match(fixed, "^(%d+)%.(%d+)$")
	frac = string.gsub(frac, "0+$", "")
	int = string.reverse((string.gsub(string.reverse(int), "(%d%d%d)", "%1,")))
	if string.sub(int, 1, 1) == "," then int = string.sub(int, 2) end
	local out = int .. (if frac ~= "" then "." .. frac else "")
	if neg and out ~= "0" then out = "-" .. out end
	return out
end)
def(BooleanProto, "toString", function(this) return tostr(this) end)
def(BooleanProto, "valueOf", function(this) return this end)

-- Function.prototype
def(FunctionProto, "call", function(this, self, ...)
	return call(this, if self == nil then UNDEF else self, ...)
end, 1)
def(FunctionProto, "apply", function(this, self, args)
	if args == nil or args == UNDEF or args == NULL then return call(this, self) end
	local vals, cnt = iterate(args, "apply")
	return call(this, if self == nil then UNDEF else self, table.unpack(vals, 1, cnt or #vals))
end, 2)
def(FunctionProto, "bind", function(this, self, ...)
	local target = arg_fn(this, "bind")
	local bound = { ... }
	local nb = select("#", ...)
	return native("bound " .. (target.name or ""), function(_, ...)
		local args = table.move(bound, 1, nb, 1, {})
		local n = select("#", ...)
		for i = 1, n do args[nb + i] = (select(i, ...)) end
		return call(target, self, table.unpack(args, 1, nb + n))
	end)
end, 1)
def(FunctionProto, "toString", function(this) return tostr(this) end)

-- Object.prototype (on every object)
def(ObjectProto, "hasOwnProperty", function(this, k)
	if type(this) ~= "table" then return false end
	if this.t == ARR then
		local i = index_of(k)
		if i then return i < this.n and this.a[i + 1] ~= nil end
		return key_of(k) == "length" or (this.p ~= nil and this.p[key_of(k)] ~= nil)
	end
	return this.p ~= nil and this.p[key_of(k)] ~= nil
end, 1)
def(ObjectProto, "toString", function(this)
	if type(this) == "table" and this.t == ARR then return arr_join(this, ",") end
	return "[object Object]"
end)
ObjectProto.toString.object_default = true
def(ObjectProto, "valueOf", function(this) return this end)
ObjectProto.valueOf.object_default = true
def(ObjectProto, "isPrototypeOf", function() return false end)
def(ObjectProto, "propertyIsEnumerable", function(this, k)
	return ObjectProto.hasOwnProperty.f(this, k)
end)

-- Map and Set
local function hkey(k)
	if type(k) == "number" then
		if k ~= k then return "nan" end
		if k == 0 then return 0 end
	end
	return k
end
local function map_new(t)
	cells(1)
	return { t = t, keys = {}, vals = {}, index = {}, dead = {}, holes = 0 }
end
local function map_find(m, k)
	return m.index[hkey(k)]
end
local function map_put(m, k, v)
	local i = map_find(m, k)
	if i then
		m.vals[i] = v
		return
	end
	cells(1)
	table.insert(m.keys, k)
	m.vals[#m.keys] = v
	m.index[hkey(k)] = #m.keys
end
local function map_del(m, k)
	local i = map_find(m, k)
	if not i then return false end
	m.index[hkey(k)] = nil
	m.dead[i] = true
	m.holes += 1
	return true
end
local function this_map(this, t, name)
	if type(this) ~= "table" or this.t ~= t then throw("TypeError", name .. " called on an incompatible receiver") end
	return this
end
def(MapProto, "get", function(this, k)
	local m = this_map(this, MAP, "Map.prototype.get")
	local i = map_find(m, k)
	if not i then return UNDEF end
	return m.vals[i]
end, 1)
def(MapProto, "set", function(this, k, v)
	map_put(this_map(this, MAP, "Map.prototype.set"), if k == nil then UNDEF else k, if v == nil then UNDEF else v)
	return this
end, 2)
def(MapProto, "has", function(this, k) return map_find(this_map(this, MAP, "Map.prototype.has"), k) ~= nil end, 1)
def(MapProto, "delete", function(this, k) return map_del(this_map(this, MAP, "Map.prototype.delete"), k) end, 1)
def(MapProto, "clear", function(this)
	local m = this_map(this, MAP, "Map.prototype.clear")
	m.keys, m.vals, m.index, m.dead, m.holes = {}, {}, {}, {}, 0
	return UNDEF
end)
def(MapProto, "forEach", function(this, f)
	local m = this_map(this, MAP, "Map.prototype.forEach")
	arg_fn(f, "Map.prototype.forEach")
	local i = 1
	while i <= #m.keys do
		if not m.dead[i] then f.f(UNDEF, m.vals[i], m.keys[i], m) end
		i += 1
	end
	return UNDEF
end, 1)
def(MapProto, "keys", function(this)
	local m = this_map(this, MAP, "Map.prototype.keys")
	local out = {}
	for i, k in m.keys do
		if not m.dead[i] then table.insert(out, k) end
	end
	return new_arr(out)
end)
def(MapProto, "values", function(this)
	local m = this_map(this, MAP, "Map.prototype.values")
	local out = {}
	for i in m.keys do
		if not m.dead[i] then table.insert(out, m.vals[i]) end
	end
	return new_arr(out)
end)
def(MapProto, "entries", function(this)
	return new_arr(iterate(this_map(this, MAP, "Map.prototype.entries")))
end)
def(SetProto, "add", function(this, k)
	map_put(this_map(this, SET, "Set.prototype.add"), if k == nil then UNDEF else k, true)
	return this
end, 1)
def(SetProto, "has", function(this, k) return map_find(this_map(this, SET, "Set.prototype.has"), k) ~= nil end, 1)
def(SetProto, "delete", function(this, k) return map_del(this_map(this, SET, "Set.prototype.delete"), k) end, 1)
def(SetProto, "clear", function(this)
	local m = this_map(this, SET, "Set.prototype.clear")
	m.keys, m.vals, m.index, m.dead, m.holes = {}, {}, {}, {}, 0
	return UNDEF
end)
def(SetProto, "forEach", function(this, f)
	local m = this_map(this, SET, "Set.prototype.forEach")
	arg_fn(f, "Set.prototype.forEach")
	for i, k in m.keys do
		if not m.dead[i] then f.f(UNDEF, k, k, m) end
	end
	return UNDEF
end, 1)
def(SetProto, "values", function(this)
	return new_arr(iterate(this_map(this, SET, "Set.prototype.values")))
end)
SetProto.keys = SetProto.values

-- JSON
local function json_quote(s)
	return '"' .. string.gsub(s, '[%c"\\]', function(c)
		if c == '"' then return '\\"' end
		if c == "\\" then return "\\\\" end
		if c == "\n" then return "\\n" end
		if c == "\r" then return "\\r" end
		if c == "\t" then return "\\t" end
		if c == "\b" then return "\\b" end
		if c == "\f" then return "\\f" end
		return string.format("\\u%04x", string.byte(c))
	end) .. '"'
end

local function stringify(v, indent, depth, seen)
	if type(v) == "table" and (v.t == OBJ or v.t == ARR) then
		local tj = get(v, "toJSON")
		if callable(tj) then v = call(tj, v) end
	end
	local tv = type(v)
	if tv == "string" then return json_quote(v) end
	if tv == "number" then
		if v ~= v or v == math.huge or v == -math.huge then return "null" end
		return numstr(v)
	end
	if tv == "boolean" then return if v then "true" else "false" end
	if v == NULL then return "null" end
	if v == UNDEF or v == nil or (tv == "table" and v.t == FN) then return nil end
	if seen[v] then throw("TypeError", "Converting circular structure to JSON") end
	if depth > 200 then limit("JSON nesting too deep") end
	seen[v] = true
	tick()
	local pad_in = if indent ~= "" then "\n" .. string.rep(indent, depth + 1) else ""
	local pad_out = if indent ~= "" then "\n" .. string.rep(indent, depth) else ""
	local colon = if indent ~= "" then ": " else ":"
	local out
	if v.t == ARR then
		local parts = {}
		for i = 1, v.n do
			parts[i] = stringify(v.a[i], indent, depth + 1, seen) or "null"
		end
		out = if #parts == 0 then "[]" else "[" .. pad_in .. table.concat(parts, "," .. pad_in) .. pad_out .. "]"
	elseif v.t == MAP or v.t == SET then
		out = "{}"
	else
		local parts = {}
		for _, k in ownkeys(v) do
			local s = stringify(get(v, k), indent, depth + 1, seen)
			if s then table.insert(parts, json_quote(k) .. colon .. s) end
		end
		out = if #parts == 0 then "{}" else "{" .. pad_in .. table.concat(parts, "," .. pad_in) .. pad_out .. "}"
	end
	seen[v] = nil
	return out
end

local function json_parse(s)
	local i = 1
	local n = #s
	local function ws()
		i = string.find(s, "[^ \t\r\n]", i) or (n + 1)
	end
	local function bad(what)
		throw("SyntaxError", "Unexpected " .. (what or "token") .. " in JSON at position " .. (i - 1))
	end
	local value
	local function str()
		local out = {}
		i += 1
		while true do
			local c = string.sub(s, i, i)
			if c == "" then bad("end") end
			if c == '"' then
				i += 1
				break
			end
			if c == "\\" then
				local e = string.sub(s, i + 1, i + 1)
				local map = { ['"'] = '"', ["\\"] = "\\", ["/"] = "/", b = "\b", f = "\f", n = "\n", r = "\r", t = "\t" }
				if map[e] then
					table.insert(out, map[e])
					i += 2
				elseif e == "u" then
					local h = string.match(s, "^%x%x%x%x", i + 2)
					if not h then bad() end
					local cp = tonumber(h, 16)
					i += 6
					if cp >= 0xD800 and cp <= 0xDBFF then
						local lo = string.match(s, "^\\u(%x%x%x%x)", i)
						if lo then
							cp = 0x10000 + (cp - 0xD800) * 1024 + (tonumber(lo, 16) - 0xDC00)
							i += 6
						end
					end
					table.insert(out, utf8.char(math.clamp(cp, 0, 0x10FFFF)))
				else
					bad()
				end
			else
				local j = string.find(s, '["\\]', i) or (n + 1)
				table.insert(out, string.sub(s, i, j - 1))
				i = j
			end
		end
		return table.concat(out)
	end
	value = function(depth)
		if depth > 200 then limit("JSON nesting too deep") end
		ws()
		local c = string.sub(s, i, i)
		if c == "{" then
			i += 1
			local o = new_obj(nil)
			ws()
			if string.sub(s, i, i) == "}" then
				i += 1
				return o
			end
			while true do
				ws()
				if string.sub(s, i, i) ~= '"' then bad() end
				local k = str()
				ws()
				if string.sub(s, i, i) ~= ":" then bad() end
				i += 1
				obj_put(o, k, value(depth + 1))
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "}" then return o end
				if d ~= "," then bad() end
			end
		elseif c == "[" then
			i += 1
			local items, cnt = {}, 0
			ws()
			if string.sub(s, i, i) == "]" then
				i += 1
				return new_arr(items, 0)
			end
			while true do
				cnt += 1
				items[cnt] = value(depth + 1)
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "]" then return new_arr(items, cnt) end
				if d ~= "," then bad() end
			end
		elseif c == '"' then
			return str()
		elseif string.sub(s, i, i + 3) == "true" then
			i += 4
			return true
		elseif string.sub(s, i, i + 4) == "false" then
			i += 5
			return false
		elseif string.sub(s, i, i + 3) == "null" then
			i += 4
			return NULL
		end
		local num = string.match(s, "^-?%d+%.?%d*[eE]?[+-]?%d*", i)
		if num and num ~= "" and num ~= "-" then
			i += #num
			local v = tonumber(num)
			if not v then bad("number") end
			return v
		end
		bad(if c == "" then "end" else "token " .. c)
		return UNDEF
	end
	local v = value(0)
	ws()
	if i <= n then bad() end
	return v
end

-- Errors
local ErrorProtos = {}
local function error_ctor(name)
	local proto = { t = OBJ, p = {}, k = {} }
	obj_put(proto, "name", name)
	obj_put(proto, "message", "")
	ErrorProtos[name] = proto
	local ctor = native(name, function(_, msg)
		return new_error(name, if msg == nil or msg == UNDEF then nil else tostr(msg))
	end, 1)
	ctor.prototype = proto
	ctor.construct = function(msg)
		return new_error(name, if msg == nil or msg == UNDEF then nil else tostr(msg))
	end
	ctor.check = function(v)
		if type(v) ~= "table" or not v.is_error then return false end
		if name == "Error" then return true end
		return v.proto == proto
	end
	return ctor
end
new_error = function(name, msg)
	local proto = ErrorProtos[name] or ErrorProtos.Error
	local o = { t = OBJ, p = {}, k = {}, proto = proto, is_error = true }
	if msg ~= nil then obj_put(o, "message", msg) end
	obj_put(o, "stack", name .. (if msg then ": " .. msg else ""))
	return o
end
local ERROR_CTORS = {}
for _, name in { "Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError" } do
	ERROR_CTORS[name] = error_ctor(name)
end

local function parse_int(s, radix)
	local str = string.match(tostr(s), "^%s*(.-)%s*$")
	local sign = 1
	if string.sub(str, 1, 1) == "-" then
		sign = -1
		str = string.sub(str, 2)
	elseif string.sub(str, 1, 1) == "+" then
		str = string.sub(str, 2)
	end
	local r = if radix == nil or radix == UNDEF then 0 else toint32(radix)
	if r == 0 then
		r = 10
		if string.match(str, "^0[xX]") then
			r = 16
			str = string.sub(str, 3)
		end
	elseif r == 16 and string.match(str, "^0[xX]") then
		str = string.sub(str, 3)
	end
	if r < 2 or r > 36 then return 0 / 0 end
	local v, any = 0, false
	for i = 1, #str do
		local c = string.lower(string.sub(str, i, i))
		local d = string.find(DIGITS, c, 1, true)
		if not d or d > r then break end
		v = v * r + (d - 1)
		any = true
	end
	if not any then return 0 / 0 end
	return sign * v
end

local function parse_float(s)
	local str = string.match(tostr(s), "^%s*(.-)$")
	if string.match(str, "^[+-]?Infinity") then
		return if string.sub(str, 1, 1) == "-" then -math.huge else math.huge
	end
	local m = string.match(str, "^[+-]?%d+%.?%d*[eE][+-]?%d+") or string.match(str, "^[+-]?%.%d+[eE][+-]?%d+")
		or string.match(str, "^[+-]?%d+%.?%d*") or string.match(str, "^[+-]?%.%d+")
	if not m then return 0 / 0 end
	return tonumber(m) or (0 / 0)
end

-- The globals of one run: fresh objects, so nothing a script changes
-- reaches another run.
local function globals()
	local G = {}
	local function obj(fields)
		local o = { t = OBJ, p = {}, k = {} }
		for _, kv in fields do obj_put(o, kv[1], kv[2]) end
		return o
	end
	local function nf(name, f, n)
		return { name, native(name, f, n) }
	end
	local function n1(f)
		return function(_, x) return f(tonum(x)) end
	end
	local function round(x)
		if x ~= x or x == math.huge or x == -math.huge then return x end
		return math.floor(x + 0.5)
	end
	G.Math = obj({
		{ "PI", math.pi }, { "E", math.exp(1) }, { "LN2", math.log(2) }, { "LN10", math.log(10) },
		{ "LOG2E", 1 / math.log(2) }, { "LOG10E", 1 / math.log(10) }, { "SQRT2", math.sqrt(2) }, { "SQRT1_2", math.sqrt(0.5) },
		nf("abs", n1(math.abs), 1), nf("floor", n1(math.floor), 1), nf("ceil", n1(math.ceil), 1),
		nf("round", n1(round), 1),
		nf("trunc", n1(function(x)
			if x ~= x or x == math.huge or x == -math.huge then return x end
			return if x < 0 then math.ceil(x) else math.floor(x)
		end), 1),
		nf("sign", n1(function(x)
			if x ~= x then return x end
			return if x > 0 then 1 elseif x < 0 then -1 else x
		end), 1),
		nf("sqrt", n1(function(x) return if x < 0 then 0 / 0 else math.sqrt(x) end), 1),
		nf("cbrt", n1(function(x) return if x < 0 then -((-x) ^ (1 / 3)) else x ^ (1 / 3) end), 1),
		nf("sin", n1(math.sin), 1), nf("cos", n1(math.cos), 1), nf("tan", n1(math.tan), 1),
		nf("asin", n1(math.asin), 1), nf("acos", n1(math.acos), 1), nf("atan", n1(math.atan), 1),
		nf("sinh", n1(math.sinh), 1), nf("cosh", n1(math.cosh), 1), nf("tanh", n1(math.tanh), 1),
		nf("atan2", function(_, y, x) return math.atan2(tonum(y), tonum(x)) end, 2),
		nf("exp", n1(math.exp), 1), nf("expm1", n1(function(x) return math.exp(x) - 1 end), 1),
		nf("log", n1(function(x) return if x < 0 then 0 / 0 elseif x == 0 then -math.huge else math.log(x) end), 1),
		nf("log2", n1(function(x) return if x < 0 then 0 / 0 elseif x == 0 then -math.huge else math.log(x, 2) end), 1),
		nf("log10", n1(function(x) return if x < 0 then 0 / 0 elseif x == 0 then -math.huge else math.log10(x) end), 1),
		nf("log1p", n1(function(x) return math.log(1 + x) end), 1),
		nf("pow", function(_, x, y) return BINOPS["**"](x, y) end, 2),
		nf("min", function(_, ...)
			local r = math.huge
			for i = 1, select("#", ...) do
				local x = tonum((select(i, ...)))
				if x ~= x then return x end
				if x < r then r = x end
			end
			return r
		end, 2),
		nf("max", function(_, ...)
			local r = -math.huge
			for i = 1, select("#", ...) do
				local x = tonum((select(i, ...)))
				if x ~= x then return x end
				if x > r then r = x end
			end
			return r
		end, 2),
		nf("hypot", function(_, ...)
			local s = 0
			for i = 1, select("#", ...) do
				local x = tonum((select(i, ...)))
				if x == math.huge or x == -math.huge then return math.huge end
				s += x * x
			end
			return math.sqrt(s)
		end, 2),
		nf("imul", function(_, a, b)
			return signed(imul_u(touint32(a), touint32(b)))
		end, 2),
		nf("clz32", function(_, x)
			local v = touint32(x)
			if v == 0 then return 32 end
			return 31 - math.floor(math.log(v, 2) + 1e-9)
		end, 1),
		nf("fround", n1(function(x) return x end), 1),
		-- the format's generator: mulberry32, seeded 0 for each run
		nf("random", function()
			local state = (R.rng + 0x6D2B79F5) % 4294967296
			R.rng = state
			local t = imul_u(bit32.bxor(state, bit32.rshift(state, 15)), bit32.bor(1, state))
			t = bit32.bxor((t + imul_u(bit32.bxor(t, bit32.rshift(t, 7)), bit32.bor(61, t))) % 4294967296, t)
			return bit32.bxor(t, bit32.rshift(t, 14)) / 4294967296
		end),
	})
	local Number = native("Number", function(_, ...)
		if select("#", ...) == 0 then return 0 end
		return tonum((...))
	end, 1)
	Number.construct = function(...) return Number.f(nil, ...) end
	Number.check = function() return false end
	Number.p, Number.k = {}, {}
	for _, kv in {
		{ "MAX_SAFE_INTEGER", 9007199254740991 }, { "MIN_SAFE_INTEGER", -9007199254740991 },
		{ "EPSILON", 2.220446049250313e-16 }, { "MAX_VALUE", 1.7976931348623157e308 }, { "MIN_VALUE", 5e-324 },
		{ "POSITIVE_INFINITY", math.huge }, { "NEGATIVE_INFINITY", -math.huge }, { "NaN", 0 / 0 },
	} do obj_put(Number, kv[1], kv[2]) end
	obj_put(Number, "isFinite", native("isFinite", function(_, x) return type(x) == "number" and x == x and math.abs(x) ~= math.huge end, 1))
	obj_put(Number, "isNaN", native("isNaN", function(_, x) return type(x) == "number" and x ~= x end, 1))
	obj_put(Number, "isInteger", native("isInteger", function(_, x) return type(x) == "number" and x == math.floor(x) and math.abs(x) ~= math.huge end, 1))
	obj_put(Number, "isSafeInteger", native("isSafeInteger", function(_, x) return type(x) == "number" and x == math.floor(x) and math.abs(x) <= 9007199254740991 end, 1))
	obj_put(Number, "parseFloat", native("parseFloat", function(_, s) return parse_float(s) end, 1))
	obj_put(Number, "parseInt", native("parseInt", function(_, s, r) return parse_int(s, r) end, 2))
	G.Number = Number
	local String = native("String", function(_, ...)
		if select("#", ...) == 0 then return "" end
		return tostr((...))
	end, 1)
	String.construct = function(...) return String.f(nil, ...) end
	String.check = function() return false end
	String.p, String.k = {}, {}
	obj_put(String, "fromCharCode", native("fromCharCode", function(_, ...)
		local out = {}
		for i = 1, select("#", ...) do
			local c = touint32((select(i, ...))) % 65536
			out[i] = utf8.char(if c >= 0xD800 and c <= 0xDFFF then 0xFFFD else c)
		end
		return table.concat(out)
	end, 1))
	obj_put(String, "fromCodePoint", native("fromCodePoint", function(_, ...)
		local out = {}
		for i = 1, select("#", ...) do
			local c = tonum((select(i, ...)))
			if c ~= math.floor(c) or c < 0 or c > 0x10FFFF then throw("RangeError", "Invalid code point " .. tostr(c)) end
			out[i] = utf8.char(c)
		end
		return table.concat(out)
	end, 1))
	G.String = String
	local Boolean = native("Boolean", function(_, x) return truthy(x) end, 1)
	Boolean.construct = function(x) return truthy(x) end
	G.Boolean = Boolean
	local Array = native("Array", function(_, ...)
		local n = select("#", ...)
		if n == 1 and type((...)) == "number" then
			local len = ...
			if len ~= math.floor(len) or len < 0 then throw("RangeError", "Invalid array length") end
			if len > MAX_LEN then limit("Array too large") end
			cells(len)
			return new_arr({}, len)
		end
		return new_arr({ ... }, n)
	end, 1)
	Array.construct = function(...) return Array.f(nil, ...) end
	Array.check = function(v) return v.t == ARR end
	Array.p, Array.k = {}, {}
	obj_put(Array, "isArray", native("isArray", function(_, v) return type(v) == "table" and v.t == ARR end, 1))
	obj_put(Array, "of", native("of", function(_, ...) return new_arr({ ... }, select("#", ...)) end))
	obj_put(Array, "from", native("from", function(_, src, f)
		local vals, cnt
		if type(src) == "table" and src.t == OBJ then
			local len = tointeger(get(src, "length"))
			if len > MAX_LEN then limit("Array too large") end
			vals = {}
			for i = 1, len do vals[i] = get(src, i - 1) end
			cnt = len
		elseif src == UNDEF or src == NULL or src == nil then
			throw("TypeError", "Array.from needs an array-like or iterable value")
		else
			vals, cnt = iterate(src, "Array.from")
		end
		cnt = cnt or #vals
		cells(cnt)
		if f ~= nil and f ~= UNDEF then
			arg_fn(f, "Array.from")
			for i = 1, cnt do
				tick()
				local r = f.f(UNDEF, vals[i], i - 1)
				vals[i] = if r == nil then UNDEF else r
			end
		end
		return new_arr(vals, cnt)
	end, 1))
	G.Array = Array
	local Object = native("Object", function(_, v)
		if v == nil or v == UNDEF or v == NULL then return new_obj(nil) end
		return v
	end, 1)
	Object.construct = function(v) return Object.f(nil, v) end
	Object.check = function(v) return v.t ~= nil end
	Object.p, Object.k = {}, {}
	local function keys_of(v)
		if v == nil or v == UNDEF or v == NULL then throw("TypeError", "Cannot convert undefined or null to object") end
		return ownkeys(v)
	end
	obj_put(Object, "keys", native("keys", function(_, v) return new_arr(keys_of(v)) end, 1))
	obj_put(Object, "values", native("values", function(_, v)
		local out = {}
		for i, k in keys_of(v) do out[i] = get(v, k) end
		return new_arr(out)
	end, 1))
	obj_put(Object, "entries", native("entries", function(_, v)
		local out = {}
		for i, k in keys_of(v) do out[i] = new_arr({ k, get(v, k) }, 2) end
		return new_arr(out)
	end, 1))
	obj_put(Object, "assign", native("assign", function(_, target, ...)
		if type(target) ~= "table" or target == UNDEF or target == NULL then throw("TypeError", "Cannot convert undefined or null to object") end
		for i = 1, select("#", ...) do
			local src = select(i, ...)
			if type(src) == "table" and src ~= UNDEF and src ~= NULL then
				for _, k in ownkeys(src) do set(target, k, get(src, k)) end
			end
		end
		return target
	end, 2))
	obj_put(Object, "fromEntries", native("fromEntries", function(_, list)
		local o = new_obj(nil)
		for _, e in iterate(list, "Object.fromEntries") do
			obj_put(o, key_of(toprim(get(e, 0))), get(e, 1))
		end
		return o
	end, 1))
	obj_put(Object, "freeze", native("freeze", function(_, v)
		if type(v) == "table" and v.t == OBJ then v.frozen = true end
		return v
	end, 1))
	obj_put(Object, "isFrozen", native("isFrozen", function(_, v) return type(v) ~= "table" or v.frozen == true end, 1))
	obj_put(Object, "create", native("create", function(_, proto)
		if proto == NULL then return new_obj(nil) end
		if type(proto) ~= "table" or proto.t ~= OBJ then throw("TypeError", "Object prototype may only be an Object or null") end
		return new_obj(proto)
	end, 1))
	obj_put(Object, "getPrototypeOf", native("getPrototypeOf", function(_, v)
		if type(v) == "table" and v.proto then return v.proto end
		return NULL
	end, 1))
	G.Object = Object
	local Map = native("Map", function() throw("TypeError", "Constructor Map requires 'new'") end)
	Map.construct = function(init)
		local m = map_new(MAP)
		if init ~= nil and init ~= UNDEF and init ~= NULL then
			for _, e in iterate(init, "new Map") do map_put(m, get(e, 0), get(e, 1)) end
		end
		return m
	end
	Map.check = function(v) return v.t == MAP end
	G.Map = Map
	G.RegExp = RegExpCtor
	local Set = native("Set", function() throw("TypeError", "Constructor Set requires 'new'") end)
	Set.construct = function(init)
		local s = map_new(SET)
		if init ~= nil and init ~= UNDEF and init ~= NULL then
			for _, e in iterate(init, "new Set") do map_put(s, e, true) end
		end
		return s
	end
	Set.check = function(v) return v.t == SET end
	G.Set = Set
	G.JSON = obj({
		nf("stringify", function(_, v, _replacer, space)
			local indent = ""
			if type(space) == "number" then
				indent = string.rep(" ", math.clamp(math.floor(space), 0, 10))
			elseif type(space) == "string" then
				indent = string.sub(space, 1, 10)
			end
			local s = stringify(v, indent, 0, {})
			if s == nil then return UNDEF end
			if #s > 1024 then cells(#s // 1024) end
			return s
		end, 3),
		nf("parse", function(_, s) return json_parse(tostr(s)) end, 2),
	})
	local logs = R.logs
	local function logger(level)
		return native(level, function(_, ...)
			local parts = {}
			for i = 1, select("#", ...) do
				local v = select(i, ...)
				parts[i] = if type(v) == "string" then v else (stringify(v, "", 0, {}) or tostr(v))
			end
			if #logs < 200 then
				table.insert(logs, { level = level, line = R.line, text = string.sub(table.concat(parts, " "), 1, 2000) })
			end
			return UNDEF
		end)
	end
	G.console = obj({ { "log", logger("log") }, { "info", logger("info") }, { "warn", logger("warn") }, { "error", logger("error") }, { "debug", logger("debug") } })
	for name, ctor in ERROR_CTORS do G[name] = ctor end
	G.parseInt = native("parseInt", function(_, s, r) return parse_int(s, r) end, 2)
	G.parseFloat = native("parseFloat", function(_, s) return parse_float(s) end, 1)
	G.isNaN = native("isNaN", function(_, x)
		local n = tonum(x)
		return n ~= n
	end, 1)
	G.isFinite = native("isFinite", function(_, x)
		local n = tonum(x)
		return n == n and math.abs(n) ~= math.huge
	end, 1)
	G.NaN = 0 / 0
	G.Infinity = math.huge
	G.undefined = UNDEF
	local gt = { t = OBJ, p = {}, k = {}, frozen = true }
	for k, v in G do obj_put(gt, k, v) end
	G.globalThis = gt
	return G
end

-- ── values in and out ─────────────────────────────────────────────────

-- A Luau value (decoded JSON) as a JS value.
local function from_luau(v, depth)
	depth = depth or 0
	if depth > 64 then return UNDEF end
	local tv = type(v)
	if tv == "number" or tv == "string" or tv == "boolean" then return v end
	if v == nil then return UNDEF end
	if tv == "table" then
		if v == UNDEF or v == NULL then return v end
		if v[1] ~= nil then
			local out = {}
			for i, x in ipairs(v) do out[i] = from_luau(x, depth + 1) end
			return new_arr(out, #v)
		end
		local o = new_obj(nil)
		local keys = {}
		for k in v do
			if type(k) == "string" then table.insert(keys, k) end
		end
		table.sort(keys)
		for _, k in keys do obj_put(o, k, from_luau(v[k], depth + 1)) end
		return o
	end
	return UNDEF
end
M.from_luau = from_luau

-- A JS value as plain Luau tables, as JSON.stringify then JSON.parse
-- would give it (undefined and functions dropped, NaN and ±Infinity null,
-- null dropped from objects). Lists carry `n` only implicitly.
local function to_luau(v, depth, seen)
	depth = depth or 0
	seen = seen or {}
	local tv = type(v)
	if tv == "number" then
		if v ~= v or v == math.huge or v == -math.huge then return nil end
		return v
	end
	if tv == "string" or tv == "boolean" then return v end
	if v == NULL or v == UNDEF or v == nil then return nil end
	if tv == "table" then
		if v.t == FN then return nil end
		if seen[v] then throw("TypeError", "Converting circular structure to JSON") end
		if depth > 64 then limit("Output nesting too deep") end
		seen[v] = true
		local out
		if v.t == ARR then
			out = {}
			for i = 1, v.n do
				local x = to_luau(v.a[i], depth + 1, seen)
				out[i] = if x == nil then NULL else x
			end
		elseif v.t == OBJ then
			local tj = get(v, "toJSON")
			if callable(tj) then
				seen[v] = nil
				return to_luau(call(tj, v), depth, seen)
			end
			out = {}
			for _, k in ownkeys(v) do
				local x = to_luau(get(v, k), depth + 1, seen)
				if x ~= nil then out[k] = x end
			end
		else
			out = {}
		end
		seen[v] = nil
		return out
	end
	return nil
end
M.to_luau = to_luau

-- ── running ───────────────────────────────────────────────────────────

local cache = {}
local cache_order = {}

local function compile(src)
	local hit = cache[src]
	if hit then return hit end
	local ast = Parse.parse(src)
	local top = new_scope(nil, true, nil)
	top.fn = top
	top:declare("%this", "const")
	local script_global_v = top:declare(SavedNames.SCRIPT_GLOBAL, "let")
	local vars = {}
	var_names(ast, vars)
	local var_slots = {}
	for _, name in vars do
		if not top.map[name] then table.insert(var_slots, top:declare(name, "var").slot) end
	end
	local body = block_body(ast.body, top)
	local prog = { body = body, [SavedNames.SCRIPT_GLOBAL] = script_global_v.slot, vars = var_slots }
	cache[src] = prog
	table.insert(cache_order, src)
	if #cache_order > 24 then
		cache[table.remove(cache_order, 1)] = nil
	end
	return prog
end

local function error_info(err)
	if type(err) == "table" then
		if err.js_syntax then
			return { name = "SyntaxError", message = err.message, line = err.line, syntax = true }
		elseif err.js_limit then
			return { name = "RangeError", message = err.message, line = R.line, limit = true }
		elseif err.js_throw then
			local v = err.value
			if type(v) == "table" and v.t == OBJ then
				local name, msg = get(v, "name"), get(v, "message")
				return {
					name = if name == UNDEF then "Error" else tostr(name),
					message = if msg == UNDEF then tostr(v) else tostr(msg),
					line = R.line,
				}
			end
			return { name = "Uncaught", message = tostr(v), line = R.line }
		end
	end
	local msg = tostring(err)
	if string.find(msg, "stack overflow", 1, true) then
		return { name = "RangeError", message = "Maximum call stack size exceeded", line = R.line }
	end
	return { name = "InternalError", message = (string.gsub(msg, "^[^:]*:%d+: ", "")), line = R.line }
end
M.error_info = error_info

-- Checks the syntax only: nil or an error info.
function M.check(src)
	local ok, err = pcall(compile, src)
	if ok then return nil end
	return error_info(err)
end

-- Runs `src` with `args` (Luau values) bound by name (only the script global is
-- declared). Returns ok, result (JS value) or error info, info.
function M.run(src, args, opts)
	opts = opts or {}
	local ok, prog = pcall(compile, src)
	if not ok then
		return false, error_info(prog), { logs = {}, steps = 0 }
	end
	local steps = opts.steps or 20000000
	R.steps = steps
	R.cells = opts.cells or 4000000
	R.depth = 0
	R.ctor = {}
	R.line = 0
	R.rng = 0
	R.logs = {}
	R.deadline = os.clock() + (opts.ms or 2000) / 1000
	R.globals = globals()
	local env = { [0] = nil }
	env[1] = UNDEF
	for _, s in prog.vars do env[s] = UNDEF end
	local ran, s, v = pcall(function()
		env[prog[SavedNames.SCRIPT_GLOBAL]] = from_luau(args and args[SavedNames.SCRIPT_GLOBAL])
		return prog.body(env)
	end)
	local info = { logs = R.logs, steps = steps - R.steps }
	R.globals = nil
	if not ran then
		return false, error_info(s), info
	end
	if s == RET then
		return true, v, info
	end
	return true, UNDEF, info
end

return M
