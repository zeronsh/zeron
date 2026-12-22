--!nonstrict
-- An in-memory stand-in for the service's zeron.db, for the statements lane
-- 09 runs: CREATE TABLE, INSERT … ON CONFLICT DO NOTHING / DO UPDATE SET,
-- DELETE … WHERE and SELECT cols FROM t [WHERE a = ? | a LIKE 'p' |
-- a NOT LIKE 'p', joined by AND]. Like the engine, an argument list with a
-- nil hole is refused (it would bind every argument as NULL).
local M = {}

local KEYS = { fonts = { "key" }, type_font_files = { "key" }, font_links = { "did", "url" } }

local function done(v: any)
	return { await = function()
		return v
	end }
end

local function no_holes(sql: string, a: any)
	local n = select("#", table.unpack(a or {}))
	local count = 0
	for _ in a or {} do
		count += 1
	end
	assert(count == n, "nil in the arguments of " .. sql)
end

local function like(p: string): string
	local out = {}
	for i = 1, #p do
		local ch = string.sub(p, i, i)
		if ch == "%" then
			table.insert(out, ".*")
		elseif ch == "_" then
			table.insert(out, ".")
		elseif string.find(ch, "[%(%)%.%+%-%*%?%[%]%^%$]") then
			table.insert(out, "%" .. ch)
		else
			table.insert(out, ch)
		end
	end
	return "^" .. table.concat(out) .. "$"
end

function M.new(): any
	local tables: { [string]: { any } } = {}
	local self = { tables = tables, log = {} }
	local function rows(t: string): { any }
		tables[t] = tables[t] or {}
		return tables[t]
	end
	-- (conditions joined by AND; `args` consumed from `at`)
	local function matcher(clause: string?, args: any, at: number): (any) -> boolean
		if not clause or clause == "" then
			return function()
				return true
			end
		end
		local conds = {}
		for c in string.gmatch(clause .. " AND ", "(.-) AND ") do
			local col, neg, pat = string.match(c, "^%s*([%w_]+)%s+(N?O?T?)%s*LIKE%s+'(.-)'%s*$")
			if col then
				table.insert(conds, { col = col, neg = neg == "NOT", pat = like(pat) })
			else
				local ecol = string.match(c, "^%s*([%w_]+)%s*=%s*%?%s*$")
				assert(ecol, "fake db: condition " .. c)
				table.insert(conds, { col = ecol, eq = args[at] })
				at += 1
			end
		end
		return function(r)
			for _, c in conds do
				local v = r[c.col]
				if c.pat then
					local m = type(v) == "string" and string.match(v, c.pat) ~= nil
					if m == c.neg then
						return false
					end
				elseif v ~= c.eq then
					return false
				end
			end
			return true
		end
	end
	local db = {}
	function db.exec(sql: string, a: any)
		no_holes(sql, a)
		a = a or {}
		table.insert(self.log, sql)
		if string.find(sql, "^CREATE") then
			return done(nil)
		end
		local t, cols = string.match(sql, "^INSERT INTO ([%w_]+) %(([^)]*)%)")
		if t then
			local r = {}
			local i = 1
			for col in string.gmatch(cols, "[%w_]+") do
				r[col] = a[i]
				i += 1
			end
			local keys = KEYS[t] or { "key" }
			for _, old in rows(t) do
				local same = true
				for _, k in keys do
					same = same and old[k] == r[k]
				end
				if same then
					local set = string.match(sql, "DO UPDATE SET ([%w_]+) = excluded")
					if set then
						old[set] = r[set]
					end
					return done(nil)
				end
			end
			table.insert(rows(t), r)
			return done(nil)
		end
		local dt, dwhere = string.match(sql, "^DELETE FROM ([%w_]+) WHERE (.+)$")
		if dt then
			local hit = matcher(dwhere, a, 1)
			local keep = {}
			for _, r in rows(dt) do
				if not hit(r) then
					table.insert(keep, r)
				end
			end
			tables[dt] = keep
			return done(nil)
		end
		error("fake db: unexpected exec " .. sql)
	end
	function db.query(sql: string, a: any)
		no_holes(sql, a)
		a = a or {}
		table.insert(self.log, sql)
		local cols, t, rest = string.match(sql, "^SELECT (.-) FROM ([%w_]+)%s*(.*)$")
		assert(cols, "fake db: unexpected query " .. sql)
		local where = string.match(rest, "^WHERE (.+)$")
		local hit = matcher(where, a, 1)
		local out = {}
		for _, r in rows(t) do
			if hit(r) then
				table.insert(out, table.clone(r))
			end
		end
		return done(out)
	end
	self.db = db
	function self.get(t: string, key: string): any?
		for _, r in rows(t) do
			if r.key == key then
				return r
			end
		end
		return nil
	end
	return self
end

return M
