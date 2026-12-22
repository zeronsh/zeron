--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Test support for engine/review.luau under the plain Luau CLI: a `zeron`
-- with an in-memory zeron.db (the few SQL shapes Designs, Images and
-- Comments send), zeron.json, zeron.sleep, and "devices" (one database
-- each) to hand a bundle between two people.

local S = {}

-- ── awaitables ───────────────────────────────────────────────────────────

local function done(v: any): any
	return { await = function(_self)
		return v
	end }
end

-- ── JSON (as zeron.json: an empty table is written `{}`) ─────────────────

local function esc(s: string): string
	return '"' .. string.gsub(s, '[%c"\\]', function(c)
		if c == '"' then
			return '\\"'
		elseif c == "\\" then
			return "\\\\"
		elseif c == "\n" then
			return "\\n"
		elseif c == "\r" then
			return "\\r"
		elseif c == "\t" then
			return "\\t"
		end
		return string.format("\\u%04x", string.byte(c))
	end) .. '"'
end

local function is_list(t: any): boolean
	local n = #t
	if n == 0 then
		return false
	end
	local count = 0
	for k in t do
		if type(k) ~= "number" then
			return false
		end
		count += 1
	end
	return count == n
end

local function encode(v: any, out: { string })
	local t = type(v)
	if t == "nil" then
		table.insert(out, "null")
	elseif t == "boolean" then
		table.insert(out, tostring(v))
	elseif t == "number" then
		if v ~= v or v == math.huge or v == -math.huge then
			error("json: can't write " .. tostring(v))
		end
		if v == math.floor(v) and math.abs(v) < 1e15 then
			table.insert(out, string.format("%d", v))
		else
			table.insert(out, string.format("%.17g", v))
		end
	elseif t == "string" then
		table.insert(out, esc(v))
	elseif t == "table" then
		if getmetatable(v) ~= nil then
			table.insert(out, "null") -- (U.NULL)
			return
		end
		if is_list(v) then
			table.insert(out, "[")
			for i, x in ipairs(v) do
				if i > 1 then
					table.insert(out, ",")
				end
				encode(x, out)
			end
			table.insert(out, "]")
		else
			local keys = {}
			for k in v do
				if type(k) ~= "string" then
					error("json: a table with a " .. type(k) .. " key isn't JSON (mixed or sparse list?)")
				end
				table.insert(keys, k)
			end
			table.sort(keys)
			table.insert(out, "{")
			for i, k in keys do
				if i > 1 then
					table.insert(out, ",")
				end
				table.insert(out, esc(k))
				table.insert(out, ":")
				encode(v[k], out)
			end
			table.insert(out, "}")
		end
	else
		error("json: can't write a " .. t)
	end
end

local function json_encode(v: any): string
	local out = {}
	encode(v, out)
	return table.concat(out)
end

local function json_decode(s: string): any
	local i = 1
	local n = #s
	local function ws()
		i = string.find(s, "[^ \t\r\n]", i) or n + 1
	end
	local value
	local function str(): string
		i += 1
		local parts = {}
		while true do
			local j = string.find(s, '["\\]', i)
			if not j then
				error("json: unterminated string")
			end
			table.insert(parts, string.sub(s, i, j - 1))
			if string.sub(s, j, j) == '"' then
				i = j + 1
				break
			end
			local c = string.sub(s, j + 1, j + 1)
			if c == "u" then
				local cp = tonumber(string.sub(s, j + 2, j + 5), 16)
				if cp >= 0xD800 and cp <= 0xDBFF and string.sub(s, j + 6, j + 7) == "\\u" then
					local lo = tonumber(string.sub(s, j + 8, j + 11), 16)
					cp = 0x10000 + (cp - 0xD800) * 0x400 + (lo - 0xDC00)
					j += 6
				end
				table.insert(parts, utf8.char(cp))
				i = j + 6
			else
				local map = { n = "\n", r = "\r", t = "\t", b = "\b", f = "\f", ["/"] = "/", ["\\"] = "\\", ['"'] = '"' }
				table.insert(parts, map[c] or c)
				i = j + 2
			end
		end
		return table.concat(parts)
	end
	function value(): any
		ws()
		local c = string.sub(s, i, i)
		if c == "{" then
			i += 1
			local t = {}
			ws()
			if string.sub(s, i, i) == "}" then
				i += 1
				return t
			end
			while true do
				ws()
				local k = str()
				ws()
				assert(string.sub(s, i, i) == ":", "json: expected :")
				i += 1
				t[k] = value()
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "}" then
					return t
				end
				assert(d == ",", "json: expected , or }")
			end
		elseif c == "[" then
			i += 1
			local t = {}
			ws()
			if string.sub(s, i, i) == "]" then
				i += 1
				return t
			end
			while true do
				local v = value()
				table.insert(t, v)
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "]" then
					return t
				end
				assert(d == ",", "json: expected , or ]")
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
			return nil
		else
			local num = string.match(s, "^-?%d+%.?%d*[eE]?[-+]?%d*", i)
			if not num or num == "" then
				error("json: unexpected " .. string.sub(s, i, i + 10))
			end
			i += #num
			return tonumber(num)
		end
	end
	local v = value()
	ws()
	if i <= n then
		error("json: trailing text")
	end
	return v
end

S.json = { encode = json_encode, decode = json_decode }

-- ── a small zeron.db ─────────────────────────────────────────────────────

local PK = {
	designs = { "did" }, steps = { "did", "seq" }, kv = { "k" }, hist = { "did", "seq" },
	images = { "key" }, image_links = { "did", "url" }, comments = { "id" },
	-- lane 27: one visibility row per thread (INSERT OR REPLACE flips it)
	comment_visibility = { "id" },
}

local function trim(s: string): string
	return (string.gsub(string.gsub(s, "^%s+", ""), "%s+$", ""))
end

local function split(s: string, sep: string): { string }
	local out = {}
	for part in string.gmatch(s .. sep, "(.-)" .. sep) do
		table.insert(out, trim(part))
	end
	return out
end

-- (lanes 09, 26) fonts, their per-Design links and design project metadata
PK.fonts, PK.type_font_files, PK.font_links, PK[SavedNames.PROJECTS_TABLE] = { "key" }, { "key" }, { "did", "url" }, { "did" }

function S.new_db(): any
	local db = { tables = {}, calls = 0 }
	local function rows(t: string): { any }
		db.tables[t] = db.tables[t] or {}
		return db.tables[t]
	end
	local function literal(tok: string, params: { any }, at: { number }): any
		if tok == "?" then
			at[1] += 1
			return params[at[1]]
		end
		local n = tonumber(tok)
		if n then
			return n
		end
		local q = string.match(tok, "^'(.*)'$")
		if q then
			return q
		end
		error("fake db: can't read value " .. tok)
	end
	-- "a = ? AND b = 1" → match(row)
	local function where(clause: string?, params: { any }, at: { number }): (any) -> boolean
		if clause == nil or trim(clause) == "" then
			return function()
				return true
			end
		end
		local conds = {}
		for _, c in split(clause, " AND ") do
			-- (lane 09) `col LIKE 'pat'` and `col NOT LIKE 'pat'`, % and _ as SQL has them
			local lcol, neg, pat = string.match(c, "^([%w_]+)%s+(N?O?T?%s*)LIKE%s+'(.*)'$")
			if lcol then
				local parts = { "^" }
				for ch in string.gmatch(pat, ".") do
					table.insert(parts, if ch == "%" then ".*" elseif ch == "_" then "." elseif string.match(ch, "%W") then "%" .. ch else ch)
				end
				local lua = table.concat(parts) .. "$"
				table.insert(conds, { lcol, lua, if trim(neg) == "NOT" then "notlike" else "like" })
				continue
			end
			-- (also <, >, <=, >= for Designs' step trimming)
			local col, op, val = string.match(c, "^([%w_]+)%s*([<>]=?)%s*(.+)$")
			if not col then
				col, val = string.match(c, "^([%w_]+)%s*=%s*(.+)$")
				op = "="
			end
			if not col then
				error("fake db: can't read condition " .. c)
			end
			table.insert(conds, { col, literal(trim(val), params, at), op })
		end
		return function(r)
			for _, c in conds do
				local v, want, op = r[c[1]], c[2], c[3]
				if op == "=" then
					if v ~= want then
						return false
					end
				elseif op == "like" or op == "notlike" then
					if (type(v) == "string" and string.match(v, want) ~= nil) ~= (op == "like") then
						return false
					end
				elseif type(v) ~= "number" or type(want) ~= "number" then
					return false
				elseif (op == "<" and not (v < want)) or (op == ">" and not (v > want))
					or (op == "<=" and not (v <= want)) or (op == ">=" and not (v >= want)) then
					return false
				end
			end
			return true
		end
	end
	local function same_key(t: string, a: any, b: any): boolean
		for _, k in PK[t] or {} do
			if a[k] ~= b[k] then
				return false
			end
		end
		return PK[t] ~= nil
	end
	local function run(sql: string, params: { any }?): any
		db.calls += 1
		params = params or {}
		sql = trim(sql)
		local at = { 0 }
		if string.match(sql, "^CREATE") then
			return {}
		end
		-- (Images.links)
		if string.find(sql, "LEFT JOIN images", 1, true) then
			local out = {}
			for _, l in rows("image_links") do
				if l.did == params[1] then
					local mime, w, h = nil, nil, nil
					for _, i in rows("images") do
						if i.key == l.key then
							mime, w, h = i.mime, i.w, i.h
						end
					end
					table.insert(out, { url = l.url, key = l.key, mime = mime, w = w, h = h })
				end
			end
			return out
		end
		-- (Designs' history trim by size: a window query this fake skips)
		if string.match(sql, "^DELETE") and string.find(sql, " IN (", 1, true) then
			return {}
		end
		local ignore
		sql, ignore = string.gsub(sql, " ON CONFLICT%(key%) DO NOTHING$", "")
		local upsert
		sql, upsert = string.gsub(sql, " ON CONFLICT%([^%)]*%) DO UPDATE SET .*$", "")
		local replace = string.match(sql, "^INSERT%s+OR%s+REPLACE%s") ~= nil or upsert > 0
		local t, cols, vals = string.match(sql, "^INSERT[%w%s]-%sINTO%s+([%w_]+)%s*%(([^%)]*)%)%s*VALUES%s*%((.*)%)$")
		if t then
			local names, toks = split(cols, ","), split(vals, ",")
			local row = {}
			for i, c in names do
				row[c] = literal(toks[i], params, at)
			end
			local list = rows(t)
			for i, r in list do
				if same_key(t, r, row) then
					if ignore == 1 then return {} end
					if not replace then
						error("fake db: UNIQUE constraint failed: " .. t)
					end
					list[i] = row
					return {}
				end
			end
			table.insert(list, row)
			return {}
		end
		local scols, st, rest = string.match(sql, "^SELECT%s+(.-)%s+FROM%s+([%w_]+)%s*(.*)$")
		if st then
			local limit = tonumber(string.match(rest, "LIMIT%s+(%d+)"))
			rest = string.gsub(rest, "%s*LIMIT%s+%d+", "")
			local ocol, odir = string.match(rest, "ORDER BY%s+([%w_]+)%s*(%a*)%s*$")
			rest = string.gsub(rest, "%s*ORDER BY.*$", "")
			local clause = string.match(rest, "^WHERE%s+(.*)$")
			local ok = where(clause, params, at)
			local out = {}
			local source = rows(st)
			if ocol and ocol ~= "MAX" then
				source = table.clone(source)
				local desc = string.upper(odir or "") == "DESC"
				table.sort(source, function(a, b)
					local x, y = a[ocol], b[ocol]
					if type(x) ~= type(y) then
						return false
					end
					if desc then
						return x > y
					end
					return x < y
				end)
			end
			for _, r in source do
				if ok(r) then
					local copy = {}
					if scols == "*" then
						for k, v in r do
							copy[k] = v
						end
					else
						for _, c in split(scols, ",") do
							local lit, alias = string.match(c, "^(%d+)%s+AS%s+([%w_]+)$")
							if lit then
								copy[alias] = tonumber(lit)
							else
								copy[c] = r[c]
							end
						end
					end
					table.insert(out, copy)
					if limit and #out >= limit then
						break
					end
				end
			end
			return out
		end
		local ut, sets, uclause = string.match(sql, "^UPDATE%s+([%w_]+)%s+SET%s+(.-)%s+WHERE%s+(.*)$")
		if ut then
			local assign = {}
			for _, s in split(sets, ",") do
				local c, v = string.match(s, "^([%w_]+)%s*=%s*(.+)$")
				table.insert(assign, { c, literal(trim(v), params, at) })
			end
			local ok = where(uclause, params, at)
			for _, r in rows(ut) do
				if ok(r) then
					for _, a in assign do
						r[a[1]] = a[2]
					end
				end
			end
			return {}
		end
		local dt, drest = string.match(sql, "^DELETE%s+FROM%s+([%w_]+)%s*(.*)$")
		if dt then
			if drest ~= "" and not string.match(drest, "^WHERE%s") then
				error("fake db: can't run " .. sql)
			end
			local ok = where(string.match(drest, "^WHERE%s+(.*)$"), params, at)
			local list = rows(dt)
			for i = #list, 1, -1 do
				if ok(list[i]) then
					table.remove(list, i)
				end
			end
			return {}
		end
		error("fake db: can't run " .. sql)
	end
	db.run = run
	return db
end

-- ── zeron, with devices ──────────────────────────────────────────────────

-- `zeron` delegates its db to the current device's; `S.use(name)` switches
-- (and drops the Designs held in memory, as another process would have).
local devices = {}
local current = nil
S.zeron = {
	json = S.json,
	sleep = function(_s)
		return done(nil)
	end,
	db = {
		exec = function(sql, params)
			return done(current.run(sql, params))
		end,
		query = function(sql, params)
			return done(current.run(sql, params))
		end,
	},
}

S.Designs = nil
function S.use(name: string)
	devices[name] = devices[name] or S.new_db()
	current = devices[name]
	if S.Designs then
		S.Designs.forget_all()
	end
	return current
end
function S.device(name: string): any
	return devices[name]
end
function S.reset()
	table.clear(devices)
	current = nil
end

-- ── base64 and pictures ──────────────────────────────────────────────────

local ALPHA = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
function S.b64(bytes: string): string
	local out = {}
	for i = 1, #bytes, 3 do
		local a, b, c = string.byte(bytes, i, i + 2)
		local v = a * 65536 + (b or 0) * 256 + (c or 0)
		local s1 = v // 262144 % 64 + 1
		local s2 = v // 4096 % 64 + 1
		local s3 = v // 64 % 64 + 1
		local s4 = v % 64 + 1
		table.insert(out, string.sub(ALPHA, s1, s1) .. string.sub(ALPHA, s2, s2)
			.. (if b then string.sub(ALPHA, s3, s3) else "=")
			.. (if c then string.sub(ALPHA, s4, s4) else "="))
	end
	return table.concat(out)
end

-- A PNG header (what Images.sniff reads) and `fill` bytes after it.
function S.png(w: number, h: number, fill: string?, size: number?): string
	local bytes = "\137PNG\r\n\26\n" .. string.pack(">I4", 13) .. "IHDR" .. string.pack(">I4I4", w, h) .. "\8\6\0\0\0" .. "\0\0\0\0"
	local tail = fill or "pixels"
	if size then
		tail = string.rep(tail, math.ceil(size / #tail))
	end
	return S.b64(bytes .. tail)
end

-- ── a tiny test runner ───────────────────────────────────────────────────

local passed, failed, failures = 0, 0, {}
function S.test(name: string, f: () -> ())
	local ok, e = xpcall(f, function(err)
		return tostring(err) .. "\n" .. debug.traceback()
	end)
	if ok then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		table.insert(failures, name)
		print("FAIL " .. name .. "\n     " .. string.gsub(tostring(e), "\n", "\n     "))
	end
end
function S.finish()
	print(string.format("\n%d passed, %d failed", passed, failed))
	if failed > 0 then
		error("failed: " .. table.concat(failures, ", "), 0)
	end
end

function S.eq(a: any, b: any, what: string?)
	if a ~= b then
		error(`{what or "values"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
function S.ok(v: any, what: string?)
	if not v then
		error((what or "expected true") .. "", 2)
	end
end
function S.raises(f: () -> (), pattern: string, what: string?): string
	local ok, e = pcall(f)
	if ok then
		error(`{what or "call"}: expected an error matching "{pattern}"`, 2)
	end
	if not string.find(tostring(e), pattern) then
		error(`{what or "call"}: error "{tostring(e)}" doesn't match "{pattern}"`, 2)
	end
	return tostring(e)
end
function S.has(list: { string }, pattern: string, what: string?)
	for _, s in list do
		if string.find(s, pattern) then
			return
		end
	end
	error(`{what or "list"}: nothing matches "{pattern}" in:\n  ` .. table.concat(list, "\n  "), 2)
end
function S.hasnt(list: { string }, pattern: string, what: string?)
	for _, s in list do
		if string.find(s, pattern) then
			error(`{what or "list"}: "{s}" matches "{pattern}"`, 2)
		end
	end
end

return S
