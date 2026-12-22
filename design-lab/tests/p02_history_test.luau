--!nonstrict
-- Lane 02: page edits through Designs' undo history when it trims. Every SQL
-- statement Designs runs is printed as one "SQL\t<json>" line, with the
-- answer review_support's fake db gave. p02_pages_test.py replays them in a
-- real SQLite and checks each answer, so the trims (seq > ?, seq <= ?, the
-- byte window with SUM() OVER) run as SQL, not only as this emulation.
local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Pages = require(ENGINE .. "doc_pages")
local P02 = require(ENGINE .. "ext/p02_pages")

S.Designs = Designs
local dev = S.use("hist")
local zdb = S.zeron.db
local json = S.json

local function log(sql, params, result)
	print("SQL\t" .. json.encode({ sql = sql, params = params or {}, result = result }))
end

-- The trims, as SQLite runs them, on the fake's tables.
local function rows(t)
	dev.tables[t] = dev.tables[t] or {}
	return dev.tables[t]
end
local function drop(t, keep)
	local list = rows(t)
	for i = #list, 1, -1 do
		if not keep(list[i]) then
			table.remove(list, i)
		end
	end
end
local function emulate(sql, p)
	local t, op = string.match(sql, "^DELETE FROM (%w+) WHERE did = %? AND seq ([<>]=?) %?$")
	if t then
		drop(t, function(r)
			if r.did ~= p[1] then return true end
			if op == "<=" then return not (r.seq <= p[2]) end
			if op == ">" then return not (r.seq > p[2]) end
			error("trim op " .. op)
		end)
		return true
	end
	if string.find(sql, "OVER (ORDER BY seq DESC)", 1, true) then
		local did, below, budget = p[1], p[2], p[4]
		local mine = {}
		for _, r in rows("steps") do
			if r.did == did then table.insert(mine, r) end
		end
		table.sort(mine, function(a, b) return a.seq > b.seq end)
		local run, gone = 0, {}
		for _, r in mine do
			run += #(r.undo or "") + #(r.redo or "")
			if run > budget and r.seq < below then gone[r.seq] = true end
		end
		drop("steps", function(r) return not (r.did == did and gone[r.seq]) end)
		return true
	end
	return false
end

local db = {
	exec = function(sql, params)
		if emulate(sql, params or {}) then
			log(sql, params, nil)
			return { await = function() return {} end }
		end
		local r = zdb.exec(sql, params):await()
		log(sql, params, nil)
		return { await = function() return r end }
	end,
	query = function(sql, params)
		local dir = string.match(sql, "ORDER BY seq (%u+) LIMIT 1")
		local out
		if dir then
			local all = zdb.query((string.gsub(sql, " LIMIT 1", "")), params):await()
			table.sort(all, function(x, y)
				if dir == "DESC" then return x.seq > y.seq end
				return x.seq < y.seq
			end)
			out = { all[1] }
		else
			out = zdb.query(sql, params):await()
		end
		log(sql, params, out)
		return { await = function() return out end }
	end,
}
local zeron = setmetatable({ db = db }, { __index = S.zeron })
Designs.init(zeron)

local served, emitted = {}, {}
local env = {
	zeron = setmetatable({ tool = function() end }, { __index = zeron }),
	serve = function(name, fn) served[name] = fn end,
	emit = function(name, data) table.insert(emitted, { name = name, data = data }) end,
	held = function(did) return Designs.get(did) end,
	exclusive = function(_did, fn, ...) return fn(...) end,
	tell_changed = function() end,
}
P02.install(env)
local function page(args)
	return served.page(args)
end

local function steps_of(did)
	local n, lo, hi = 0, math.huge, 0
	for _, r in rows("steps") do
		if r.did == did then
			n += 1
			lo = math.min(lo, r.seq)
			hi = math.max(hi, r.seq)
		end
	end
	return n, lo, hi
end

local function screen(id)
	return { id = id, type = "frame", name = id, width = 100, height = 80, children = { { id = id .. "t", type = "text", content = id } } }
end

S.test("110 page renames keep the last 100 steps; undo stops at the trim, redo comes back", function()
	local d = Designs.create("History", { version = "1.0", children = { screen("home") } })
	local p = page({ did = d.did, action = "add", name = "N0" }).page.id
	for i = 1, 110 do
		page({ did = d.did, action = "rename", id = p, name = "N" .. i })
	end
	local n, lo, hi = steps_of(d.did)
	S.eq(n, 100, "steps kept"); S.eq(hi - lo + 1, 100); S.eq(Pages.get(d.doc, p).name, "N110")
	local undone = 0
	while Designs.undo(d) do
		undone += 1
		S.ok(undone <= 100, "undo runs past the kept steps")
	end
	S.eq(undone, 100)
	-- the oldest kept step was the rename to N11: undone, the page is N10
	S.eq(Pages.get(d.doc, p).name, "N10")
	for _ = 1, 100 do S.ok(Designs.redo(d), "redo") end
	S.eq(Pages.get(d.doc, p).name, "N110")
end)

S.test("a new page edit after undo drops the redo branch (steps and hist)", function()
	local d = Designs.create("Branch", { version = "1.0", children = { screen("a"), screen("b") } })
	local p2 = page({ did = d.did, action = "add", name = "Two" }).page.id
	page({ did = d.did, action = "assign", ids = { "b" }, page = p2 })
	page({ did = d.did, action = "rename", id = p2, name = "Second" })
	S.ok(Designs.undo(d)); S.ok(Designs.undo(d))
	S.eq(Pages.page_of(d.doc, "b"), Pages.first(d.doc))
	page({ did = d.did, action = "duplicate", id = p2 })
	S.eq(Designs.redo(d), nil, "redo branch gone")
	local hi = select(3, steps_of(d.did))
	for _, r in rows("hist") do
		if r.did == d.did then S.ok(r.seq <= hi, "no hist row past the last step") end
	end
	S.ok(Designs.undo(d)); S.eq(#Pages.list(d.doc), 2)
	S.ok(Designs.undo(d)); S.eq(d.doc.pages, nil)
end)

S.test("the byte budget trims old steps but keeps the newest page edit undoable", function()
	local d = Designs.create("Bytes", { version = "1.0", children = { screen("x") } })
	local p = page({ did = d.did, action = "add", name = "Big" }).page.id
	for i = 1, 12 do
		-- (names are capped: each one differs in its first letters)
		page({ did = d.did, action = "rename", id = p, name = string.rep(string.char(96 + i), 90) })
	end
	local saved = Designs.STEPS_BYTES
	Designs.STEPS_BYTES = 2000
	page({ did = d.did, action = "rename", id = p, name = "Small" })
	Designs.STEPS_BYTES = saved
	local n = steps_of(d.did)
	S.ok(n >= 1 and n < 14, "old steps trimmed, got " .. n)
	S.ok(n >= 2, "more than the newest step fits, got " .. n)
	local undone = 0
	while Designs.undo(d) do undone += 1 end
	S.eq(undone, n)
	S.ok(Pages.get(d.doc, p) ~= nil, "the add step was trimmed, the page stays")
	while Designs.redo(d) do end
	S.eq(Pages.get(d.doc, p).name, "Small")
end)

S.finish()
