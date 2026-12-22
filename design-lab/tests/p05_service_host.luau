--!nonstrict
-- Lane 05's fake service host: zeron.db in memory (review_support.luau),
-- zeron.json, emitted events kept; every other helper does nothing and
-- answers nothing (no window, engine, files or network). In the private
-- copy p05_selection_test.py makes, zeron.luau returns this module.

local S = require("./review_support")

local function done(v: any): any
	return { await = function(_self)
		return v
	end }
end

-- review_support's db reads `a = ?` only: the shapes Designs' undo history
-- also sends (ordered steps, seq ranges, an upsert, the size trim) are
-- answered here on the same tables; the rest goes to it.
local current: any = nil
local function trim(s: string): string
	return (string.gsub(string.gsub(s, "^%s+", ""), "%s+$", ""))
end
local function conds(clause: string?, params: { any }, at: { number }): (any) -> boolean
	local list = {}
	for c in string.gmatch((clause or "") .. " AND ", "(.-) AND ") do
		c = trim(c)
		if c ~= "" then
			local col, op, val = string.match(c, "^([%w_]+)%s*([<>=]+)%s*(%S+)$")
			assert(col, "p05 host db: can't read condition " .. c)
			local v
			if val == "?" then
				at[1] += 1
				v = params[at[1]]
			else
				v = tonumber(val)
			end
			table.insert(list, { col, op, v })
		end
	end
	return function(r: any): boolean
		for _, c in list do
			local x, op, v = r[c[1]], c[2], c[3]
			local good = if op == "=" then x == v
				elseif x == nil or v == nil then false
				elseif op == ">" then x > v
				elseif op == "<" then x < v
				elseif op == ">=" then x >= v
				elseif op == "<=" then x <= v
				else false
			if not good then
				return false
			end
		end
		return true
	end
end
local function run(sql: string, params: { any }?): any
	params = params or {}
	local s = trim(sql)
	if string.find(s, "SUM(length(undo)", 1, true) then
		return {} -- (the size trim: these documents are small)
	end
	if string.find(s, "substr(", 1, true) then
		return {} -- (Webfonts' cache upkeep: no fonts here)
	end
	s = string.gsub(s, "^INSERT INTO hist (.-) ON CONFLICT%(did, seq%) DO UPDATE SET roots = excluded%.roots$", "INSERT OR REPLACE INTO hist %1")
	local dt, dclause = string.match(s, "^DELETE FROM ([%w_]+) WHERE (.*)$")
	if dt and string.find(dclause, "[<>]") then
		local ok = conds(dclause, params, { 0 })
		local rows = current.tables[dt] or {}
		for i = #rows, 1, -1 do
			if ok(rows[i]) then
				table.remove(rows, i)
			end
		end
		return {}
	end
	local scols, srest = string.match(s, "^SELECT%s+(.-)%s+FROM%s+steps%s*(.*)$")
	if scols then
		local limit = tonumber(string.match(srest, "LIMIT%s+(%d+)"))
		local ocol, odir = string.match(srest, "ORDER BY%s+([%w_]+)%s*(%u*)")
		local clause = string.match(srest, "^WHERE%s+(.-)%s*ORDER BY") or string.match(srest, "^WHERE%s+(.-)%s*LIMIT")
			or string.match(srest, "^WHERE%s+(.*)$")
		local ok = conds(clause, params, { 0 })
		local found = {}
		for _, r in current.tables.steps or {} do
			if ok(r) then
				table.insert(found, r)
			end
		end
		if ocol then
			table.sort(found, function(a, b)
				if odir == "DESC" then
					return a[ocol] > b[ocol]
				end
				return a[ocol] < b[ocol]
			end)
		end
		local out = {}
		for _, r in found do
			local copy = {}
			for c in string.gmatch(scols .. ",", "(.-),") do
				c = trim(c)
				local lit, alias = string.match(c, "^(%d+)%s+AS%s+([%w_]+)$")
				if lit then
					copy[alias] = tonumber(lit)
				else
					copy[c] = r[c]
				end
			end
			table.insert(out, copy)
			if limit and #out >= limit then
				break
			end
		end
		return out
	end
	return current.run(s, params)
end

local H = {
	json = S.json,
	db = {
		exec = function(sql, params)
			return done(run(sql, params))
		end,
		query = function(sql, params)
			return done(run(sql, params))
		end,
	},
	emitted = {},
	sleep = function(_s)
		return done(nil)
	end,
	serve = function() end,
	tool = function() end,
	every = function() end,
	on_stop = function() end,
}
-- One fresh device database (review_support's `use`) under this host.
function H.use(name: string)
	current = S.use(name)
end
function H.emit(name: string, data: any)
	table.insert(H.emitted, { name = name, data = data })
end
setmetatable(H, {
	__index = function(_t, _k)
		return function()
			return done(nil)
		end
	end,
})
return H
