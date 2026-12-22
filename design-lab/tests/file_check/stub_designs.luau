--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Test stand-in for engine/designs.luau: designs in memory and a small SQL
-- interpreter for the statements engine/design_project and engine/design_file_check
-- issue (CREATE, INSERT [OR REPLACE], SELECT, UPDATE, DELETE with equality
-- and LIKE conditions). Unknown statements raise, so a new query shape fails loudly.
local J = require("./json")
local M = {}
local tables: { [string]: { any } } = {}
M.tables = tables
M.log = {}

local function cols(s: string): { string }
	local out = {}
	for c in s:gmatch("[^,]+") do
		table.insert(out, (c:gsub("^%s+", ""):gsub("%s+$", "")))
	end
	return out
end

local function conds(where: string?, params: { any }, at: number): ({ { string } }, number)
	local out = {}
	if not where then
		return out, at
	end
	for c in (where .. " AND "):gmatch("(.-)%s+AND%s+") do
		local col = c:match("^%s*([%w_]+)%s*=%s*%?%s*$")
		if col then
			table.insert(out, { col, params[at] })
			at += 1
		else
			-- col [NOT] LIKE 'literal' with % wildcards (lane 09's key scans)
			local lcol, neg, lit = c:match("^%s*([%w_]+)%s+(N?O?T?%s*)LIKE%s+'([^']*)'%s*$")
			assert(lcol, "stub sql: condition " .. c)
			local pieces = {}
			for piece in (lit .. "%"):gmatch("(.-)%%") do
				table.insert(pieces, (piece:gsub("[%^%$%(%)%.%[%]%*%+%-%?]", "%%%0")))
			end
			local pat = "^" .. table.concat(pieces, ".*") .. "$"
			table.insert(out, { lcol, nil, pat, neg:match("NOT") ~= nil })
		end
	end
	return out, at
end

local function matches(row: any, cs: { any }): boolean
	for _, c in cs do
		if c[3] then
			local hit = type(row[c[1]]) == "string" and string.match(row[c[1]], c[3]) ~= nil
			if hit == c[4] then
				return false
			end
		elseif row[c[1]] ~= c[2] then
			return false
		end
	end
	return true
end

local function key_of(t: string): { string }
	if t == "image_links" or t == "font_links" then
		return { "did", "url" }
	elseif t == "fonts" or t == "type_font_files" then
		return { "key" }
	elseif t == "kv" then
		return { "k" }
	elseif t == "steps" or t == (SavedNames.MOTION_STEPS_TABLE) then
		return { "did", "seq" }
	end
	return { "did" }
end

-- M.on_sql(sql, params), when set, runs before every statement: each is an await in
-- the real engine, so a test can yield or fail there to interleave tasks.
M.on_sql = nil

local function exec(sql: string, params: any?): any
	params = params or {}
	if M.on_sql then
		M.on_sql(sql, params)
	end
	sql = sql:gsub("%s+", " "):gsub("^ ", ""):gsub(" $", ""):gsub("%s*=%s*", " = ")
	table.insert(M.log, sql)
	if sql:match("^CREATE TABLE") then
		local t = sql:match("^CREATE TABLE IF NOT EXISTS ([%w_]+)")
		tables[t] = tables[t] or {}
		return {}
	end
	local verb = sql:match("^INSERT OR REPLACE ") ~= nil
	if sql:match("^INSERT OR IGNORE ") then
		sql = sql:gsub("^INSERT OR IGNORE ", "INSERT ") .. " ON CONFLICT(did) DO NOTHING"
	end
	-- upserts: ON CONFLICT(cols) DO NOTHING | DO UPDATE SET a = excluded.a, ...
	local conflict, action = nil, nil
	do
		local head, ccols, act = sql:match("^(.-) ON CONFLICT ?%(([^)]+)%) DO (.+)$")
		if head then
			sql, conflict, action = head, ccols, act
		end
	end
	local t, c = sql:gsub("^INSERT OR REPLACE ", "INSERT "):match("^INSERT INTO ([%w_]+) %(([^)]+)%) VALUES %(([^)]+)%)$")
	if t then
		tables[t] = tables[t] or {}
		local row = {}
		for i, name in cols(c) do
			row[name] = params[i]
		end
		local keys = if conflict then cols(conflict) else key_of(t)
		for i, other in tables[t] do
			local same = true
			for _, k in keys do
				if other[k] ~= row[k] then
					same = false
				end
			end
			if same then
				if action == "NOTHING" then
					return {}
				elseif action then
					for _, set in cols((assert(action:match("^UPDATE SET (.+)$"), "stub sql: upsert " .. action))) do
						local col = assert(set:match("^([%w_]+) = excluded%.[%w_]+$"), "stub sql: upsert set " .. set)
						other[col] = row[col]
					end
					return {}
				end
				assert(verb, "stub sql: duplicate key in " .. t)
				tables[t][i] = row
				return {}
			end
		end
		table.insert(tables[t], row)
		return {}
	end
	local dt, dwhere = sql:match("^DELETE FROM ([%w_]+) WHERE (.+)$")
	if dt then
		local cs = conds(dwhere, params, 1)
		local keep = {}
		for _, row in tables[dt] or {} do
			if not matches(row, cs) then
				table.insert(keep, row)
			end
		end
		tables[dt] = keep
		return {}
	end
	local ut, sets, uwhere = sql:match("^UPDATE ([%w_]+) SET (.+) WHERE (.+)$")
	if ut then
		local names = {}
		for _, s in cols(sets) do
			table.insert(names, (assert(s:match("^([%w_]+) = %?$"), "stub sql: set " .. s)))
		end
		local cs = conds(uwhere, params, #names + 1)
		for _, row in tables[ut] or {} do
			if matches(row, cs) then
				for i, n in names do
					row[n] = params[i]
				end
			end
		end
		return {}
	end
	error("stub sql: unsupported " .. sql)
end

local function query(sql: string, params: any?): { any }
	params = params or {}
	if M.on_sql then
		M.on_sql(sql, params)
	end
	sql = sql:gsub("%s+", " "):gsub("%s*=%s*", " = ")
	local c, t, where = sql:match("^SELECT (.-) FROM ([%w_]+) WHERE (.+)$")
	if not t then
		c, t = sql:match("^SELECT (.-) FROM ([%w_]+)$") -- every row
	end
	assert(t, "stub sql: unsupported " .. sql)
	local cs = conds(where, params, 1)
	local out = {}
	for _, row in tables[t] or {} do
		if matches(row, cs) then
			local r = {}
			for _, name in cols(c) do
				r[name] = row[name]
			end
			table.insert(out, r)
		end
	end
	return out
end

M.sql = { exec = exec, query = query }

local designs: { [string]: any } = {}
local committed: { [string]: string } = {} -- the document as of the last commit
local n = 0
local clock = 0 -- each step's `at`, distinct as engine/designs' time mostly is
-- Undo steps as engine/designs keeps them: rows of `steps` (did, seq, label,
-- undo, redo, done); a commit drops the redo branch and takes the next seq,
-- so a seq can be taken again.
local function step_rows(did: string): { any }
	tables.steps = tables.steps or {}
	local out = {}
	for _, r in tables.steps do
		if r.did == did then
			table.insert(out, r)
		end
	end
	table.sort(out, function(a, b) return a.seq < b.seq end)
	return out
end
function M.create(name: string?, doc: any?): any
	n += 1
	local did = string.format("d%04d", n)
	local d = { did = did, name = name or "Design", doc = J.decode(J.encode(doc or { version = "1.0", children = {} })), version = 0, rootv = {} }
	designs[did] = d
	committed[did] = J.encode(d.doc)
	return d
end
-- One undo step from the last commit to `d.doc` as it is now.
function M.commit(d: any, label: string?, _by: string?): any
	local after = J.encode(d.doc)
	local before = committed[d.did]
	if after == before then
		return nil
	end
	if M.fail_commit then
		error(M.fail_commit)
	end
	d.version += 1
	committed[d.did] = after
	tables.steps = tables.steps or {}
	local keep, latest = {}, 0
	for _, r in tables.steps do
		if not (r.did == d.did and r.done == 0) then
			table.insert(keep, r)
			if r.did == d.did then
				latest = math.max(latest, r.seq)
			end
		end
	end
	tables.steps = keep
	local seq = latest + 1
	clock += 1
	table.insert(tables.steps, { did = d.did, seq = seq, label = label, at = clock, undo = before, redo = after, done = 1 })
	return { version = d.version, label = label, seq = seq }
end
function M.rollback(d: any)
	d.doc = J.decode(committed[d.did])
end
local function step_back(d: any, undoing: boolean): any
	local rows = step_rows(d.did)
	local row = nil
	if undoing then
		for i = #rows, 1, -1 do
			if rows[i].done == 1 then
				row = rows[i]
				break
			end
		end
	else
		for _, r in rows do
			if r.done == 0 then
				row = r
				break
			end
		end
	end
	if not row then
		return nil
	end
	local text = if undoing then row.undo else row.redo
	d.doc, committed[d.did] = J.decode(text), text
	d.version += 1
	row.done = if undoing then 0 else 1
	return { version = d.version, label = row.label }
end
function M.undo(d: any): any
	return step_back(if type(d) == "string" then designs[d] else d, true)
end
function M.redo(d: any): any
	return step_back(if type(d) == "string" then designs[d] else d, false)
end
-- A restart: designs read back from what was committed, SQL kept.
function M._restart()
	for did, d in designs do
		designs[did] = { did = did, name = d.name, doc = J.decode(committed[did]), version = d.version, rootv = {} }
	end
end
function M.list(): { any }
	local out = {}
	for _, d in designs do
		table.insert(out, d)
	end
	return out
end
function M.get(did: string): any
	return assert(designs[did], "no design " .. did)
end
function M.exists(did: string): boolean
	return designs[did] ~= nil
end
function M.delete(did: string)
	designs[did] = nil
end
local kv = {}
-- A fresh database, as after a restart on another machine: no tables, no
-- designs, no kv; design ids start over.
function M._fresh()
	for t in tables do
		tables[t] = nil
	end
	for did in designs do
		designs[did] = nil
		committed[did] = nil
	end
	for k in kv do
		kv[k] = nil
	end
	n = 0
end
function M.kv_get(k: string): any
	return kv[k]
end
function M.kv_set(k: string, v: any)
	kv[k] = v
end
return M
