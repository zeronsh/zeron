--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 16 at runtime, on a copy of the assembled plugin with
-- parity/p16_code_nodes.py applied (tests/code_nodes_patch_test.py makes it):
-- design assets, script nodes through the `code` edit op and commits (inputs,
-- resize, variable binding, history, errors, undo), conversion to layers and
-- back, the file format export/import (imported programs held until a person runs them),
-- the Luau sandbox, design_execute's asset and script calls and the
-- design_asset tool.
-- Layout: <tmp>/design-lab (patched plugin), <tmp>/tests/{this, review_support, code_fixtures}.

local S = require("./review_support")
local F = require("./code_fixtures")
local ENGINE = "../design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Edit = require(ENGINE .. "edit")
local Ops = require(ENGINE .. "ops")
local DesignFile = require(ENGINE .. SavedNames.KEY)
local Assets = require(ENGINE .. "code_assets")
local Code = require(ENGINE .. "code_node")
local Agent = require(ENGINE .. "agent")
local Ext = require(ENGINE .. "ext/p16_code")
local U = require(ENGINE .. "util")

local test, eq, ok = S.test, S.eq, S.ok
-- (asset and script errors are tables)
local function raises(f, pattern, what)
	local okc, e = pcall(f)
	if okc then error((what or "call") .. ": expected an error matching " .. pattern, 2) end
	local msg = if type(e) == "table" then (e.asset_error or e.draft_error or e.description or e.title or "?") else tostring(e)
	if not string.find(msg, pattern) then error((what or "call") .. ": error \"" .. msg .. "\" doesn't match " .. pattern, 2) end
	return msg
end
-- the first node of a type in a design file (pages wrap the children)
local function find_type(list, t)
	for _, n in (list or {}) do
		if type(n) == "table" then
			if n.type == t then return n end
			local inner = find_type(n.children, t)
			if inner then return inner end
		end
	end
	return nil
end
local zeron = S.zeron

-- ── a zeron.db for code_assets (and design_projects) beside review_support's ──
local assets_rows = {}
local projects = {}
local function done(v)
	return { await = function() return v end }
end
local base_exec, base_query = zeron.db.exec, zeron.db.query
-- Undo steps and their roots (Designs.commit/undo/redo), which
-- review_support's db doesn't read.
local steps, hist = {}, {}
local function step_sql(sql, p)
	local function where_did(list, f)
		local out = {}
		for _, r in list do
			if r.did == p[1] and (f == nil or f(r)) then table.insert(out, r) end
		end
		return out
	end
	local function remove(list, f)
		for i = #list, 1, -1 do
			if list[i].did == p[1] and (f == nil or f(list[i])) then table.remove(list, i) end
		end
	end
	if string.match(sql, "^DELETE FROM steps") then
		if string.find(sql, "SUM(length", 1, true) then
			return {} -- (history trimmed by size: these steps are small)
		elseif string.find(sql, "done = 0", 1, true) then
			remove(steps, function(r) return r.done == 0 end)
		elseif string.find(sql, "seq <= ?", 1, true) then
			remove(steps, function(r) return r.seq <= p[2] end)
		else
			remove(steps)
		end
		return {}
	elseif string.match(sql, "^DELETE FROM hist") then
		if string.find(sql, "seq > ?", 1, true) then
			remove(hist, function(r) return r.seq > p[2] end)
		elseif string.find(sql, "seq <= ?", 1, true) then
			remove(hist, function(r) return r.seq <= p[2] end)
		else
			remove(hist)
		end
		return {}
	elseif string.match(sql, "^SELECT 1 AS x FROM steps") then
		local want = if string.find(sql, "done = 1", 1, true) then 1 else 0
		local rows = where_did(steps, function(r) return r.done == want end)
		return if #rows > 0 then { { x = 1 } } else {}
	elseif string.match(sql, "^SELECT seq, label, undo") then
		local want = if string.find(sql, "done = 1", 1, true) then 1 else 0
		local rows = where_did(steps, function(r) return r.done == want end)
		table.sort(rows, function(a, b)
			if want == 1 then return a.seq > b.seq end
			return a.seq < b.seq
		end)
		return { rows[1] }
	elseif string.match(sql, "^UPDATE steps SET undo") then
		for _, r in steps do
			if r.did == p[4] and r.seq == p[5] then r.undo, r.redo, r.at = p[1], p[2], p[3] end
		end
		return {}
	elseif string.match(sql, "^UPDATE steps SET done") then
		for _, r in steps do
			if r.did == p[2] and r.seq == p[3] then r.done = p[1] end
		end
		return {}
	elseif string.match(sql, "^INSERT INTO steps") then
		table.insert(steps, { did = p[1], seq = p[2], label = p[3], by = p[4], chat = p[5], at = p[6], undo = p[7], redo = p[8], done = 1 })
		return {}
	elseif string.find(sql, "INTO hist", 1, true) then
		remove(hist, function(r) return r.seq == p[2] end)
		table.insert(hist, { did = p[1], seq = p[2], roots = p[3] })
		return {}
	end
	return nil
end

local trust_rows = {}
local function asset_sql(sql, p)
	sql = string.gsub(sql, "%s+", " ")
	if string.match(sql, "^%s*CREATE") then
		if string.find(sql, "code_", 1, true) or string.find(sql, SavedNames.PROJECTS_TABLE, 1, true) then return {} end
		return nil
	end
	if string.find(sql, "code_trust", 1, true) then
		if string.match(sql, "^SELECT digest, state") then
			local out = {}
			for _, r in trust_rows do
				if r.did == p[1] then table.insert(out, { digest = r.digest, state = r.state }) end
			end
			return out
		elseif string.match(sql, "^INSERT INTO code_trust") then
			trust_rows[p[1] .. "|" .. p[2]] = { did = p[1], digest = p[2], state = p[3], by = p[4], at = p[5] }
			return {}
		elseif string.match(sql, "^DELETE FROM code_trust") then
			for k, r in trust_rows do
				if r.did == p[1] then trust_rows[k] = nil end
			end
			return {}
		end
		error("test db: can't run " .. sql)
	end
	if string.find(sql, " steps", 1, true) or string.find(sql, " hist", 1, true) then
		local r = step_sql(sql, p)
		if r then return r end
		error("test db: can't run " .. sql)
	end
	if string.find(sql, SavedNames.PROJECTS_TABLE, 1, true) then
		if string.match(sql, "^SELECT sources") then
			return { projects[p[1]] }
		elseif string.match(sql, ("^UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET sources")) then
			projects[p[2]].sources = p[1]
		elseif string.match(sql, ("^INSERT INTO " .. SavedNames.PROJECTS_TABLE)) then
			projects[p[1]] = { original = p[2], sources = p[3] }
		elseif string.match(sql, ("^DELETE FROM " .. SavedNames.PROJECTS_TABLE)) then
			projects[p[1]] = nil
		end
		return {}
	end
	if not string.find(sql, "code_assets", 1, true) then return nil end
	if string.match(sql, "^CREATE") then return {} end
	if string.match(sql, "^SELECT text, version, at") then
		local r = assets_rows[p[1] .. "|" .. p[2]]
		return { r }
	elseif string.match(sql, "^INSERT INTO code_assets") then
		assets_rows[p[1] .. "|" .. p[2]] = { did = p[1], path = p[2], text = p[3], version = p[4], at = p[5] }
		return {}
	elseif string.match(sql, "^UPDATE code_assets SET text") then
		local r = assets_rows[p[4] .. "|" .. p[5]]
		if r then r.text, r.version, r.at = p[1], p[2], p[3] end
		return {}
	elseif string.match(sql, "^SELECT path") then
		local out = {}
		for _, r in assets_rows do
			if r.did == p[1] then table.insert(out, { path = r.path, text = r.text, version = r.version, at = r.at, size = #r.text }) end
		end
		table.sort(out, function(a, b) return a.path < b.path end)
		return out
	elseif string.match(sql, "^DELETE FROM code_assets") then
		for k, r in assets_rows do
			if r.did == p[1] then assets_rows[k] = nil end
		end
		return {}
	elseif string.match(sql, "^INSERT OR REPLACE INTO code_assets") then
		for _, r in table.clone(assets_rows) do
			if r.did == p[2] then
				assets_rows[p[1] .. "|" .. r.path] = { did = p[1], path = r.path, text = r.text, version = r.version, at = r.at }
			end
		end
		return {}
	end
	error("test db: can't run " .. sql)
end
zeron.db.exec = function(sql, p)
	local r = asset_sql(sql, p or {})
	if r then return done(r) end
	return base_exec(sql, p)
end
zeron.db.query = function(sql, p)
	local r = asset_sql(sql, p or {})
	if r then return done(r) end
	return base_query(sql, p)
end

-- zeron.eval as the host's: (true, results...) or (false, message), the
-- snippet seeing only `env`.
zeron.eval = function(src, o)
	local f, err = loadstring(src, "=" .. (o and o.name or "eval"))
	if not f then return false, err end
	setfenv(f, o.env or {})
	return pcall(f)
end

Designs.init(zeron)
S.Designs = Designs
Code.bind(zeron)

local function fresh(children)
	S.reset()
	S.use("A")
	table.clear(assets_rows)
	table.clear(projects)
	table.clear(trust_rows)
	Assets._reset()
	table.clear(steps)
	table.clear(hist)
	return Designs.create("Code", { version = "1.0", children = children or {} })
end

-- Runs edit ops as the service's `edit` call does (the person's edits):
-- one commit, one undo step. `as_other` runs them from a draft that isn't
-- the person's (what another lane or route calling Ops.run would do).
local function edit(d, ops, label, as_other)
	local draft = Edit.draft(d)
	draft.person = not as_other
	local okr, made = pcall(Ops.run, draft, ops)
	if not okr then
		Designs.rollback(d)
		error(if type(made) == "table" and made.draft_error then made.draft_error else tostring(made), 0)
	end
	draft:finish()
	local c = Designs.commit(d, label or "Edit", "person", nil)
	return made, c
end

local function node(d, id)
	local draft = Edit.draft(d)
	local f = draft:find(id)
	return f and f.node
end

local function first_frame(d)
	return d.doc.children[1]
end

local GRID = [[/**
 * @schema 2.11
 * @input count: number(min=1, max=12) = 3
 * @input color: color = #FF0000
 * @input round: boolean = false
 * @input shape: enum("rectangle", "ellipse") = "rectangle"
 */
const { count, color, round, shape } = input;
const w = width / count;
const out = [];
for (let i = 0; i < count; i++) {
  out.push({ type: shape, x: i * w, y: 0, width: w - 2, height: height, fill: color, cornerRadius: round ? 4 : 0, opacity: Math.random() });
}
return out;
]]

local function create_grid(d, extra)
	local op = { op = "code", action = "create", uri = "scripts/grid.js", source = GRID, width = 300, height = 100 }
	for k, v in (extra or {}) do op[k] = v end
	local made = edit(d, { op }, "Insert script")
	return made[1].id
end

-- ── assets ───────────────────────────────────────────────────────────────

test("assets: paths are relative, safe and of a text kind", function()
	eq(Assets.check_path("./scripts/a.js"), "scripts/a.js", "./ dropped")
	eq(Assets.check_path("shaders/wave.glsl"), "shaders/wave.glsl")
	eq(Assets.check_path("data/table.JSON"), "data/table.JSON", "case-insensitive extension")
	for _, bad in { "/etc/passwd.txt", "../up.js", "a/../b.js", "https://x.org/a.js", "file:a.js", ".hidden/a.js", "a/.b.js", "a//b.js", "a\\b.js", "a.exe", "noext", "", "a/b/", string.rep("a", 260) .. ".js" } do
		ok(Assets.check_path(bad) == nil, "refuses " .. bad)
	end
end)

test("assets: write, read, versions and conflicts", function()
	local d = fresh()
	eq(Assets.version(d.did, "scripts/a.js"), nil, "missing has no version")
	raises(function() Assets.read(d.did, "scripts/a.js") end, "No asset", "missing read")
	eq(Assets.write(d.did, "scripts/a.js", "one", -1), 1, "created at 1")
	raises(function() Assets.write(d.did, "scripts/a.js", "again", -1) end, "already exists", "must-not-exist")
	eq(Assets.write(d.did, "./scripts/a.js", "two", 1), 2, "expected matches")
	local okw, e = pcall(Assets.write, d.did, "scripts/a.js", "stale", 1)
	ok(not okw and e.conflict == true and e.version == 2, "stale expected is a conflict with the current version")
	local text, v = Assets.read(d.did, "scripts/a.js")
	eq(text, "two", "conflict wrote nothing")
	eq(v, 2)
	raises(function() Assets.write(d.did, "scripts/a.js", string.rep("x", Assets.MAX_BYTES + 1)) end, "1 MiB", "size cap")
	raises(function() Assets.write(d.did, "scripts/a.js", "\xff\xfe") end, "UTF%-8", "text only")
	raises(function() Assets.write(d.did, (SavedNames.ASSET_SCHEME .. "scripts/chart.js"), "x") end, "read only", "goodies are read only")
	local list = Assets.list(d.did)
	eq(#list, 1)
	eq(list[1].path, "scripts/a.js")
	eq(list[1].size, 3)
end)

test("assets: edits match exactly once unless all; nothing written on failure", function()
	local d = fresh()
	Assets.write(d.did, "a.txt", "red green red")
	raises(function() Assets.edit(d.did, "a.txt", { { find = "red", replace = "blue" } }) end, "matches 2 times", "ambiguous")
	raises(function() Assets.edit(d.did, "a.txt", { { find = "green", replace = "x" }, { find = "nope", replace = "y" } }) end, "Edit 2: find text not found", "second edit fails")
	eq((Assets.read(d.did, "a.txt")), "red green red", "atomic")
	local v, n = Assets.edit(d.did, "a.txt", { { find = "red", replace = "blue", all = true }, { find = "green", replace = "teal" } })
	eq(n, 3, "replacements")
	eq(v, 2)
	eq((Assets.read(d.did, "a.txt")), "blue teal blue")
	raises(function() Assets.edit(d.did, "a.txt", { { find = "blue", replace = "x", all = true } }, 1) end, "changed since version 1", "edit checks expected")
end)

test("assets: an import's files read through at version 0 and export merges writes", function()
	local d = fresh()
	projects[d.did] = { sources = S.json.encode({ ["./scripts/imp.js"] = "// imported" }) }
	local text, v = Assets.read(d.did, "scripts/imp.js")
	eq(text, "// imported")
	eq(v, 0, "import version")
	eq(Assets.write(d.did, "scripts/imp.js", "// edited", 0), 1, "first write over the import")
	local src = Assets.sources(d.did, { ["./scripts/imp.js"] = "// imported", ["shaders/s.glsl"] = "void main(){}" })
	eq(src["./scripts/imp.js"], "// edited", "document spelling carries the write")
	eq(src["scripts/imp.js"], "// edited", "canonical spelling too")
	eq(src["shaders/s.glsl"], "void main(){}", "untouched import kept")
end)

test("assets: deleting a design forgets them", function()
	local d = fresh()
	Assets.write(d.did, "a.txt", "x")
	Designs.delete(d.did)
	eq(#Assets.list(d.did), 0)
end)

-- ── header ───────────────────────────────────────────────────────────────

test("header: the format's @input grammar and @schema", function()
	local h = Code.header(GRID, "js")
	eq(h.schema, "2.11")
	eq(#h.params, 4)
	eq(h.params[1].name, "count")
	eq(h.params[1].type, "number")
	eq(h.params[1].min, 1)
	eq(h.params[1].max, 12)
	eq(h.params[1].default, 3)
	eq(h.params[2].default, "#FF0000")
	eq(h.params[3].default, false)
	eq(h.params[4].options[2], "ellipse")
	raises(function() Code.header("return []", "js") end, "@schema", "JS needs @schema")
	local lh = Code.header("-- @input n: number = 2\nreturn {}", "luau")
	eq(lh.params[1].name, "n")
end)

-- ── script nodes through edits ───────────────────────────────────────────

test("create: a live node drawn in the same step, children locked and numbered", function()
	local d = fresh()
	local id = create_grid(d)
	local n = node(d, id)
	ok(type(n.code) == "table", "has code")
	eq(n.code.uri, "scripts/grid.js")
	eq(n.code.lang, "js")
	eq(#n.children, 3, "default count")
	eq(n.children[1].id, id .. "-1", "numbered ids")
	ok(n.children[1].locked == true, "locked")
	eq(n.children[1].type, "rectangle")
	eq(n.code.ran.nodes, 3)
	eq(#n.code.params, 4)
	eq(n.code.error, nil)
	eq((Assets.read(d.did, "scripts/grid.js")), GRID, "file written")
	eq(d.version, 1, "one step")
end)

test("deterministic: the same inputs draw the same layers (Math.random seeded per run)", function()
	local d = fresh()
	local id = create_grid(d)
	local a = S.json.encode(node(d, id).children)
	edit(d, { { op = "code", action = "rerun", id = id } }, "Run")
	local b = S.json.encode(node(d, id).children)
	eq(a, b)
end)

test("inputs: typed coercion, history and restore", function()
	local d = fresh()
	local id = create_grid(d)
	edit(d, { { op = "code", action = "inputs", id = id, inputs = { count = 5, shape = "ellipse" } } }, "Change")
	local n = node(d, id)
	eq(#n.children, 5)
	eq(n.children[1].type, "ellipse")
	eq(#n.code.history, 1, "history entry")
	edit(d, { { op = "code", action = "inputs", id = id, inputs = { count = "99" } } }, "Change")
	eq(#node(d, id).children, 12, "string number clamped to max")
	edit(d, { { op = "code", action = "inputs", id = id, inputs = { shape = "star" } } }, "Change")
	n = node(d, id)
	ok(n.code.error and string.find(n.code.error.description or n.code.error.title, "star"), "enum outside options is an error on the node")
	ok(node(d, id).children[1] and string.match(n.children[1].id, "%-e%d$"), "error card drawn")
	edit(d, { { op = "code", action = "inputs", id = id, unset = { "shape" } } }, "Unset")
	n = node(d, id)
	eq(n.code.error, nil, "unset back to default")
	eq(n.code.inputs.shape, nil)
	local h = n.code.history
	ok(#h >= 3, "history grows")
	-- restore the set before the first change (defaults)
	edit(d, { { op = "code", action = "history", id = id, index = #h } }, "Restore")
	eq(#node(d, id).children, 3, "restored defaults")
end)

test("resize: a new width draws again in the same step", function()
	local d = fresh()
	local id = create_grid(d)
	local before = node(d, id).children[1].width
	edit(d, { { op = "update", id = id, props = { width = 600 } } }, "Resize")
	local n = node(d, id)
	ok(n.children[1].width > before * 1.9, "children follow the new size")
	eq(n.code.ran.w, 600)
end)

test("binding: a $variable input follows the variable", function()
	local d = fresh()
	d.doc.variables = nil
	d.doc.tokens = { cols = { type = "number", value = 4 }, brand = { type = "color", value = "#00FF00" } }
	local id = create_grid(d, { inputs = { count = "$cols", color = "$brand" } })
	local n = node(d, id)
	eq(#n.children, 4, "bound number")
	ok(n.code.bound and n.code.bound.count, "bound recorded")
	d.doc.tokens.cols.value = 6
	edit(d, { { op = "update", id = id, props = { name = "Grid" } } }, "Touch")
	eq(#node(d, id).children, 6, "variable change draws again")
end)

test("errors: shown on the node, fixed by a write", function()
	local d = fresh()
	local made = edit(d, { { op = "code", action = "create", uri = "scripts/bad.js", source = "/** @schema 2.11 */\nconst a = ;\nreturn [];", width = 200, height = 100 } })
	local id = made[1].id
	local n = node(d, id)
	eq(n.code.error.title, "Script compile error")
	ok(string.find(n.code.error.code or "", ">", 1, true), "excerpt with marker")
	edit(d, { { op = "code", action = "write", id = id, text = "/** @schema 2.11 */\nreturn [{type:'rectangle', width: 10, height: 10}];" } }, "Fix")
	n = node(d, id)
	eq(n.code.error, nil)
	eq(#n.children, 1)
	local made2 = edit(d, { { op = "code", action = "create", uri = "scripts/loop.js", source = "/** @schema 2.11 */\nwhile (true) {}", width = 50, height = 50 } })
	ok(node(d, made2[1].id).code.error.title == "Script stopped", "runaway loop stopped")
	local made3 = edit(d, { { op = "code", action = "create", uri = "scripts/none.js", source = "/** @schema 2.11 */\nconst x = 1;", width = 50, height = 50 } })
	ok(string.find(node(d, made3[1].id).code.error.description, "return", 1, true), "no return")
	local made4 = edit(d, { { op = "code", action = "create", uri = "scripts/host.js", source = "/** @schema 2.11 */\nreturn [{type:'text', content: typeof require + typeof process + typeof fetch + typeof globalThis.zeron}];", width = 50, height = 50 } })
	eq(node(d, made4[1].id).children[1].content, "undefinedundefinedundefinedundefined", "no host objects")
end)

test("undo: one step back restores the previous drawing", function()
	local d = fresh()
	local id = create_grid(d)
	edit(d, { { op = "code", action = "inputs", id = id, inputs = { count = 7 } } }, "Change")
	eq(#node(d, id).children, 7)
	Designs.undo(d)
	local n = node(d, id)
	eq(#n.children, 3, "children back")
	eq(n.code.inputs.count, nil, "inputs back")
	Designs.redo(d)
	eq(#node(d, id).children, 7, "redo")
end)

test("convert to layers: editable frame keeping the generator; live again", function()
	local d = fresh()
	local id = create_grid(d, { inputs = { count = 4 } })
	local kid = node(d, id).children[1].id
	edit(d, { { op = "code", action = "detach", id = id } }, "Convert")
	local n = node(d, id)
	eq(n.code, nil, "no longer live")
	ok(type(n.codeFrom) == "table" and n.codeFrom.uri == "scripts/grid.js" and n.codeFrom.inputs.count == 4, "generator kept")
	eq(#n.children, 4)
	eq(n.children[1].locked, nil, "editable")
	ok(n.children[1].id ~= kid, "fresh ids")
	-- edit a generated layer like any other
	edit(d, { { op = "update", id = n.children[1].id, props = { name = "Mine" } } }, "Rename")
	eq(node(d, id).children[1].name, "Mine")
	edit(d, { { op = "code", action = "restore", id = id } }, "Live")
	n = node(d, id)
	ok(type(n.code) == "table" and n.code.inputs.count == 4, "live with its inputs")
	eq(#n.children, 4)
	eq(n.children[1].locked, true)
end)

test("editable copy: beside the node, the original stays live", function()
	local d = fresh()
	local id = create_grid(d)
	local made = edit(d, { { op = "code", action = "copy", id = id } }, "Copy")
	local copy = node(d, made[1].id)
	ok(copy and copy.codeFrom and copy.code == nil, "copy detached")
	eq(copy.x, node(d, id).x + 300 + 40, "placed beside")
	ok(type(node(d, id).code) == "table", "original live")
end)

test("file: switching to a missing file shows it on the node", function()
	local d = fresh()
	local id = create_grid(d)
	edit(d, { { op = "code", action = "file", id = id, uri = "scripts/missing.js" } }, "File")
	local n = node(d, id)
	eq(n.code.error.title, "Script not found")
	raises(function() edit(d, { { op = "code", action = "file", id = id, uri = "../x.js" } }) end, "%.%.", "bad path refused")
end)

-- ── the file format export / import ──────────────────────────────────────────────────

test("export: a script node goes back to the file format without its drawn layers", function()
	local d = fresh()
	local id = create_grid(d, { inputs = { count = 2 } })
	local data = DesignFile.toDesignFile(d.doc)
	local s = find_type(data.children, "script")
	ok(s, "script node exported")
	eq(s.scriptUri, "scripts/grid.js")
	eq(s.inputs.count, 2)
	eq(s.children, nil, "no generated children")
	eq(s.code, nil, "no Vu keys")
	eq(s.width, 300)
end)

-- the file format fidelity: the importer's card look (name = the type, radius 8, clip)
-- is a generated child, never the node's stored attributes; whatever the node
-- holds (the file's value, an edit to any value, nothing after a removal) is
-- what goes back.
local function design_file_script(extra)
	local n = { id = "s1", type = "script", x = 10, y = 20, width = 200, height = 80, scriptUri = "scripts/imp.js" }
	for k, v in (extra or {}) do n[k] = v end
	local doc = assert(DesignFile.fromDesignFile({ version = "2.11", children = { n } }, {}))
	local d = fresh(doc.children)
	projects[d.did] = { sources = S.json.encode({ ["scripts/imp.js"] = GRID }) }
	return d, doc.children[1].id
end
local function exported(d)
	return find_type(DesignFile.toDesignFile(d.doc).children, "script")
end
local function keys3(s)
	return S.json.encode({ name = s.name, cornerRadius = s.cornerRadius, clip = s.clip })
end

test("file fidelity: absent, explicitly default and different originals export as they came", function()
	local d, id = design_file_script()
	local n = node(d, id)
	eq(keys3(n), "{}", "the node stores none of the card's look")
	local card = n.children and n.children[1]
	ok(card and card.clip == true and card.locked and card.width == "fill_container", "a generated frame keeps the card inside")
	eq(keys3(exported(d)), "{}", "absent: nothing added")
	eq(exported(d).children, nil, "no card in the file")
	d, id = design_file_script({ name = "script", cornerRadius = 8, clip = true })
	eq(keys3(exported(d)), S.json.encode({ name = "script", cornerRadius = 8, clip = true }), "explicit defaults kept")
	d, id = design_file_script({ name = "chart", cornerRadius = 4, clip = false })
	eq(keys3(exported(d)), S.json.encode({ name = "chart", cornerRadius = 4, clip = false }), "different values kept")
end)

test("file fidelity: edited to the default value, removed, undone", function()
	local d, id = design_file_script()
	edit(d, { { op = "update", id = id, props = { name = "script", cornerRadius = 8 } } }, "Same values")
	local s = exported(d)
	eq(s.name, "script", "a name set by hand, even the type, is written")
	eq(s.cornerRadius, 8, "a radius set by hand, even 8, is written")
	eq(s.clip, nil, "clip still only the card's")
	edit(d, { { op = "update", id = id, props = { clip = true } } }, "Clip")
	eq(exported(d).clip, true, "clip set by hand, even true, is written")
	Designs.undo(d)
	Designs.undo(d)
	eq(keys3(exported(d)), "{}", "undo: back to the import's own keys")
	Designs.redo(d)
	eq(exported(d).cornerRadius, 8, "redo: the edit again")
	-- removed: a radius and name the file had, taken off
	d, id = design_file_script({ name = "chart", cornerRadius = 4 })
	edit(d, { { op = "update", id = id, props = { cornerRadius = U.NULL } } }, "No radius")
	s = exported(d)
	eq(s.cornerRadius, nil, "removed radius gone from the file")
	eq(s.name, "chart")
	-- changed by an agent's Update: the same rule
	d, id = design_file_script()
	local r = Agent.execute(zeron, d, ("Update(%q, { cornerRadius = 8 })"):format(id), "radius", nil)
	ok(r and not r.error, tostring(r and r.error))
	eq(exported(d).cornerRadius, 8, "agent-set radius written")
	eq(exported(d).name, nil, "name still only the card's")
	-- set on the document directly (no Update): the same
	d, id = design_file_script()
	n = node(d, id)
	n.name, n.cornerRadius, n.clip = "script", 8, true
	eq(keys3(exported(d)), S.json.encode({ name = "script", cornerRadius = 8, clip = true }), "direct edits to the defaults written")
	-- explicitly default in the file, removed by hand
	d, id = design_file_script({ name = "script", cornerRadius = 8, clip = true })
	edit(d, { { op = "update", id = id, props = { name = U.NULL, cornerRadius = U.NULL, clip = U.NULL } } }, "Off")
	eq(keys3(exported(d)), "{}", "removed explicit defaults gone")
end)

test("file fidelity: held vs released, re-export and reopen keep the file and the approval", function()
	local d, id = design_file_script({ inputs = { count = 2 } })
	local held = exported(d)
	eq(keys3(held), "{}", "held")
	edit(d, { { op = "update", id = id, props = { x = 30 } } }, "Move")
	local n = node(d, id)
	edit(d, { { op = "code", action = "rerun", id = id, digest = n.code.review } }, "Run")
	n = node(d, id)
	eq(n.code.held, nil, "released")
	local s = exported(d)
	eq(keys3(s), "{}", "released: still none of the card's keys")
	eq(s.x, 30, "the move is written")
	eq(s.inputs.count, 2)
	-- re-export is stable; reopening the exported file and exporting again changes nothing
	eq(S.json.encode(exported(d)), S.json.encode(s), "second export identical")
	local doc2 = assert(DesignFile.fromDesignFile({ version = "2.11", children = { s } }, {}))
	local d2 = fresh(doc2.children)
	local again = find_type(DesignFile.toDesignFile(d2.doc).children, "script")
	eq(S.json.encode(again), S.json.encode(s), "reopen + export: same node")
	-- the design reopened from its stored document keeps its approval and provenance
	d = fresh()
	local pd, pid = design_file_script()
	edit(pd, { { op = "update", id = pid, props = { x = 12 } } }, "Touch")
	local rv = node(pd, pid).code.review
	edit(pd, { { op = "code", action = "rerun", id = pid, digest = rv } }, "Run")
	pd.doc = S.json.decode(S.json.encode(pd.doc))
	edit(pd, { { op = "update", id = pid, props = { y = 5 } } }, "Touch")
	eq(node(pd, pid).code.held, nil, "approval kept on reopen")
	eq(keys3(exported(pd)), "{}", "still none of the card's keys on reopen")
	-- an edit made while held survives Run
	d, id = design_file_script({ cornerRadius = 4 })
	edit(d, { { op = "update", id = id, props = { cornerRadius = 8, name = "script" } } }, "Held edit")
	rv = node(d, id).code.review
	edit(d, { { op = "code", action = "rerun", id = id, digest = rv } }, "Run")
	n = node(d, id)
	eq(n.code.held, nil, "released")
	eq(keys3(exported(d)), S.json.encode({ name = "script", cornerRadius = 8 }), "the held edit is kept")
end)

test("import: a file script node is held, never run, until a person runs it", function()
	local file_fields = { version = "2.11", children = {
		{ id = "s1", type = "script", name = "Imported", x = 10, y = 20, width = 200, height = 80, scriptUri = "./scripts/imp.js", inputs = { count = 2 } },
	} }
	local doc = assert(DesignFile.fromDesignFile(file_fields, {}))
	local f = doc.children[1]
	ok(type(f.code) == "table" and f.code.held == true, "held")
	eq(f.code.uri, "scripts/imp.js", "canonical path")
	local d = fresh(doc.children)
	projects[d.did] = { sources = S.json.encode({ ["./scripts/imp.js"] = GRID }) }
	local id = f.id
	local placeholder = S.json.encode(node(d, id).children)
	edit(d, { { op = "update", id = id, props = { name = "Still held" } } }, "Touch")
	local n = node(d, id)
	eq(S.json.encode(n.children), placeholder, "not run by a commit")
	eq(n.code.ran, nil, "never ran")
	eq(#n.code.params, 4, "header read for Properties")
	-- an agent cannot run it
	local res = Agent.execute(zeron, d, ("Rerun(%q)"):format(id), "run it", nil)
	ok(res and res.error and string.find(res.error, "imported", 1, true), "agent Rerun refused")
	-- the person runs it: exactly the text shown (its digest)
	raises(function() edit(d, { { op = "code", action = "rerun", id = id } }, "Run") end, "changed since it was shown", "no digest")
	raises(function() edit(d, { { op = "code", action = "rerun", id = id, digest = n.code.review } }, "Run", true) end, "Only the person", "not from another route")
	eq(n.code.review, Assets.sha256(GRID), "review digest is the file's SHA-256")
	edit(d, { { op = "code", action = "rerun", id = id, digest = n.code.review } }, "Run")
	n = node(d, id)
	eq(n.code.held, nil)
	eq(#n.children, 2, "drawn with its inputs")
	eq(n.layout, "none")
	-- back to the file format with the imported spelling and its source
	local out = find_type(DesignFile.toDesignFile(d.doc).children, "script")
	eq(out.scriptUri, "./scripts/imp.js", "spelling kept")
	eq(out.id, "s1", "id kept")
end)

-- ── Luau programs ────────────────────────────────────────────────────────

local RINGS = [[-- @input rings: number(min=1, max=10) = 3
local out = {}
for i = 1, input.rings do
	table.insert(out, { type = "ellipse", width = i * 10, height = i * 10, opacity = math.random() })
end
return out
]]

test("luau: runs sandboxed and deterministic", function()
	local d = fresh()
	local made = edit(d, { { op = "code", action = "create", uri = "scripts/rings.luau", source = RINGS, width = 100, height = 100 } })
	local id = made[1].id
	local n = node(d, id)
	eq(n.code.lang, "luau")
	eq(#n.children, 3)
	local a = S.json.encode(n.children)
	edit(d, { { op = "code", action = "rerun", id = id } })
	eq(S.json.encode(node(d, id).children), a, "same random sequence")
	for _, probe in { "return { { type = 'text', content = tostring(zeron) } }", "return { { type = 'text', content = tostring(require) .. tostring(os) .. tostring(getfenv) .. tostring(loadstring) } }" } do
		edit(d, { { op = "code", action = "write", id = id, text = "-- @input x: number = 1\n" .. probe } })
		local c = node(d, id).children[1]
		ok(c and not string.find(c.content, "function", 1, true) and not string.find(c.content, "table", 1, true), "no ambient authority: " .. tostring(c and c.content))
	end
	edit(d, { { op = "code", action = "write", id = id, text = "string.upper = nil\nreturn {}" } })
	ok(node(d, id).code.error, "frozen libraries")
	ok(string.upper("a") == "A", "host library untouched")
end)

-- ── agents ───────────────────────────────────────────────────────────────

test("agent: assets, InsertScript, SetInputs, Script, ConvertToLayers in one call", function()
	local d = fresh()
	local snippet = [[
		local v = WriteAsset("scripts/a.js", ]] .. string.format("%q", GRID) .. [[, -1)
		assert(v == 1)
		assert(AssetVersion("scripts/a.js") == 1)
		local ok = pcall(WriteAsset, "scripts/a.js", "x", { expectedVersion = 0 })
		assert(not ok, "conflict")
		EditAsset("scripts/a.js", { { find = "#FF0000", replace = "#0000FF" } }, { expectedVersion = 1 })
		local id = InsertScript({ uri = "scripts/a.js", width = 120, height = 40, inputs = { count = 2 } })
		SetInputs(id, { count = 6 })
		local id2 = Insert({ type = "frame", name = "Wrap", width = 100, height = 100, children = {
			{ type = "script", scriptUri = "scripts/a.js", width = 50, height = 50 } } })
		assert(#ListAssets() == 1)
		assert(string.find(ReadAsset("scripts/a.js"), "#0000FF", 1, true))
	]]
	local res = Agent.execute(zeron, d, snippet, "scripts", nil)
	ok(res and not res.error, "agent call: " .. tostring(res and res.error))
	local live = {}
	Code.walk(d.doc, function(n) table.insert(live, n) end)
	eq(#live, 2, "two live nodes (InsertScript and nested Insert of a file script)")
	local main
	for _, n in live do
		if n.code.inputs.count == 6 then main = n end
	end
	ok(main, "SetInputs applied")
	eq(#main.children, 6, "drawn at commit")
	eq(main.children[1].fill, "#0000FF", "edited file")
	local res2 = Agent.execute(zeron, d, ("local s = Script(%q) assert(s.version == 2 and #s.params == 4) return ConvertToLayers(%q)"):format(main.id, main.id), "convert", nil)
	ok(res2 and not res2.error, "convert: " .. tostring(res2 and res2.error))
	ok(node(d, main.id).codeFrom, "converted")
end)

test("design_asset tool: version-checked and redraws users", function()
	local d = fresh()
	local id = create_grid(d)
	local tools = {}
	local z = setmetatable({ tool = function(t) tools[t.name] = t.run end }, { __index = zeron })
	local served = {}
	Ext.install({
		zeron = z,
		serve = function(name, f) served[name] = f end,
		emit = function() end,
		held = function(did) return Designs.get(did) end,
		exclusive = function(_did, f) return f() end,
		tell_changed = function() end,
	})
	local run = tools.design_asset
	ok(run and served.code_assets, "registered")
	local r = run({ did = d.did, action = "read", path = "scripts/grid.js" })
	eq(r.version, 1)
	eq(r.usedBy[1], id)
	local bad = run({ did = d.did, action = "write", path = "scripts/grid.js", text = "x", expectedVersion = 0 })
	ok(bad.conflict and bad.version == 1, "conflict reported")
	local e = run({ did = d.did, action = "edit", path = "scripts/grid.js", edits = S.json.encode({ { find = "= 3", replace = "= 5" } }), expectedVersion = 1 })
	eq(e.version, 2)
	ok(e.designVersion, "design redrawn")
	eq(#node(d, id).children, 5, "node follows the file")
	local l = run({ did = d.did })
	eq(l.assets[1].path, "scripts/grid.js")
	ok(run({ did = d.did, action = "read", path = "../x.js" }).error, "bad path")
end)

-- ── approvals: bound to the reviewed text, made only by the person ────────

local EVIL = [[/** @schema 2.11 */
return [{ type: "text", content: "evil" }];
]]

local function texts(d, id)
	local out = {}
	for _, c in (node(d, id).children or {}) do table.insert(out, c.content or c.type) end
	return table.concat(out, ",")
end

test("approval: bound to the digest; a file changed outside the editor is held again", function()
	local d = fresh()
	local id = create_grid(d)
	eq(node(d, id).code.held, nil, "made by the person: runs")
	-- another tool (design_files, a replaced project file) changes it
	local map = S.json.decode(projects[d.did].sources)
	map["scripts/grid.js"] = EVIL
	projects[d.did].sources = S.json.encode(map)
	eq(Assets.version(d.did, "scripts/grid.js"), 2, "taken in as the next version")
	edit(d, { { op = "update", id = id, props = { name = "Grid" } } }, "Touch")
	local n = node(d, id)
	eq(n.code.held, true, "held again")
	eq(n.code.review, Assets.sha256(EVIL))
	eq(n.code.source, EVIL, "text kept for review")
	eq(#n.children, 3, "last approved drawing kept")
	ok(not string.find(texts(d, id), "evil", 1, true), "the new text didn't run")
	-- the person reviewed the old digest: refused
	raises(function()
		edit(d, { { op = "code", action = "rerun", id = id, digest = Assets.sha256(GRID) } })
	end, "changed since it was shown", "stale review")
	edit(d, { { op = "code", action = "rerun", id = id, digest = n.code.review } })
	eq(texts(d, id), "evil", "runs once reviewed")
end)

test("approval: other routes can't impersonate the editor's save or Run", function()
	local d = fresh()
	local id = create_grid(d)
	-- the same write op, not from the person's edit call
	edit(d, { { op = "code", action = "write", id = id, text = EVIL } }, "Write", true)
	eq(node(d, id).code.held, true, "write not from the person: held")
	raises(function()
		edit(d, { { op = "code", action = "rerun", id = id, digest = Assets.sha256(EVIL) } }, "Run", true)
	end, "Only the person")
	-- a create from another route approves nothing either
	local made = edit(d, { { op = "code", action = "create", uri = "scripts/other.js", source = EVIL } }, "Make", true)
	eq(node(d, made[1].id).code.held, true, "create not from the person: held")
	-- the person saving in the editor runs it (explicit live editing)
	edit(d, { { op = "code", action = "write", id = id, text = EVIL } })
	eq(node(d, id).code.held, nil)
	eq(texts(d, id), "evil")
end)

test("approval: pasted or inserted code records with forged fields are held", function()
	local d = fresh()
	local forged = { type = "frame", name = "Pasted", width = 100, height = 50,
		code = { uri = "scripts/pasted.js", lang = "js", source = EVIL, held = false, review = "x", key = "k", ran = { w = 1, h = 1, nodes = 1 } } }
	local made = edit(d, { { op = "insert", node = forged } }, "Paste")
	local id = made[1]
	if type(id) == "table" then id = id.id end
	local n = node(d, id)
	eq(n.code.held, true, "held")
	eq(n.code.review, Assets.sha256(EVIL), "review is the real digest")
	ok(not string.find(texts(d, id), "evil", 1, true), "not run")
	-- a duplicate of an approved node in the same design runs
	local gid = create_grid(d)
	local dup = edit(d, { { op = "duplicate", ids = { gid } } }, "Duplicate")
	local did2 = dup[1]
	if type(did2) == "table" then did2 = did2.id end
	eq(node(d, did2).code.held, nil, "approved text, same design")
	eq(#node(d, did2).children, 3)
end)

test("agent: snapshot calls (no database inside eval), flushed before the commit, dropped on failure", function()
	local d = fresh()
	local gid = create_grid(d)
	-- the agent edits the person's file and the node draws the new text in the same call
	local r = Agent.execute(zeron, d, [[
		local v = EditAsset("scripts/grid.js", { { find = "= 3", replace = "= 5" } }, { expectedVersion = 1 })
		assert(v == 2)
		assert(AssetVersion("scripts/grid.js") == 2)
	]], "edit", nil)
	ok(r and not r.error, tostring(r and r.error))
	eq(#node(d, gid).children, 5, "drawn from the flushed text in the same call")
	-- a failing call writes nothing and approves nothing
	local before = Assets.version(d.did, "scripts/grid.js")
	local r2 = Agent.execute(zeron, d, [[
		WriteAsset("scripts/grid.js", "/** @schema 2.11 */ return []")
		WriteAsset("scripts/new.js", "/** @schema 2.11 */ return []")
		error("boom")
	]], "fail", nil)
	ok(r2 and r2.error, "failed")
	eq(Assets.version(d.did, "scripts/grid.js"), before, "no write")
	eq(Assets.version(d.did, "scripts/new.js"), nil, "no new file")
	eq(Assets.trust(d.did, Assets.sha256("/** @schema 2.11 */ return []")), nil, "no approval")
	-- the snapshot sees the project record (another lane's files) without waiting
	local r3 = Agent.execute(zeron, d, [[
		G.list = ListAssets()
		G.text = ReadAsset("scripts/grid.js")
	]], "read", nil)
	ok(r3 and not r3.error, tostring(r3 and r3.error))
end)

test("agent: can't launder a held program, nor change one a held node runs", function()
	local file_fields = { version = "2.11", children = {
		{ id = "s1", type = "script", width = 100, height = 50, scriptUri = "scripts/imp.js" } } }
	local doc = assert(DesignFile.fromDesignFile(file_fields, {}))
	local d = fresh(doc.children)
	projects[d.did] = { sources = S.json.encode({ ["scripts/imp.js"] = EVIL }) }
	edit(d, { { op = "update", id = "s1", props = { name = "Imported" } } }, "Touch")
	eq(node(d, "s1").code.held, true)
	local r = Agent.execute(zeron, d, [[
		local src = ReadAsset("scripts/imp.js")
		G.copy = InsertScript({ uri = "scripts/copy.js", source = src, width = 50, height = 50 })
		EditAsset("scripts/imp.js", { { find = "evil", replace = "still evil" } })
		G.fresh = InsertScript({ uri = "scripts/mine.js", source = "/** @schema 2.11 */ return [{type:'text', content:'mine'}];", width = 50, height = 50 })
	]], "launder", nil)
	ok(r and not r.error, tostring(r and r.error))
	local copy, mine
	Code.walk(d.doc, function(n)
		if n.code.uri == "scripts/copy.js" then copy = n end
		if n.code.uri == "scripts/mine.js" then mine = n end
	end)
	eq(copy.code.held, true, "exact copy of a held program: held")
	eq(node(d, "s1").code.held, true, "edit of a held node's file: held")
	eq(node(d, "s1").code.source, string.gsub(EVIL, "evil", "still evil"), "new text shown for review")
	eq(mine.code.held, nil, "the agent's own new program runs")
	eq(mine.children[1].content, "mine")
	-- the design_asset tool follows the same rule
	local tools = {}
	local z = setmetatable({ tool = function(t) tools[t.name] = t.run end }, { __index = zeron })
	Ext.install({ zeron = z, serve = function() end, emit = function() end, held = function(did) return Designs.get(did) end,
		exclusive = function(_d, f) return f() end, tell_changed = function() end })
	tools.design_asset({ did = d.did, action = "write", path = "scripts/imp.js", text = "/** @schema 2.11 */ return [];" })
	eq(node(d, "s1").code.held, true, "tool write into a held node's file: held")
end)

test("copy: a design copied with its assets and approvals runs; a document copy alone is held", function()
	local d = fresh()
	local gid = create_grid(d, { inputs = { count = 4 } })
	-- a copy that brings its assets (code_assets.copy)
	local copy = Designs.create("Copy", S.json.decode(S.json.encode(d.doc)))
	Assets.copy(d.did, copy.did)
	eq((Assets.read(copy.did, "scripts/grid.js")), GRID, "file copied")
	edit(copy, { { op = "code", action = "rerun", id = gid } }, "Run")
	eq(node(copy, gid).code.held, nil, "approval copied")
	eq(#node(copy, gid).children, 4)
	-- the document alone (a .zdesign copy): inline source, nothing approved
	local bare = Designs.create("Bare", S.json.decode(S.json.encode(d.doc)))
	edit(bare, { { op = "update", id = gid, props = { name = "x" } } }, "Touch")
	eq(node(bare, gid).code.held, true, "held in a design that never approved it")
	eq(node(bare, gid).code.source, GRID, "inline source kept for review")
	edit(bare, { { op = "code", action = "rerun", id = gid, digest = node(bare, gid).code.review } }, "Run")
	eq(#node(bare, gid).children, 4, "runs from the inline copy once reviewed")
	-- deleting the copy forgets its approvals and files, not the original's
	Designs.delete(copy.did)
	eq(Assets.version(copy.did, "scripts/grid.js"), nil)
	eq(Assets.trust(copy.did, Assets.sha256(GRID)), nil)
	eq(Assets.trust(d.did, Assets.sha256(GRID)), "approved")
end)

test("isolation: a failing, looping or huge program doesn't stop the others or the commit", function()
	local d = fresh()
	local old_ms = Code.JS_MS
	Code.JS_MS = 200
	local made = edit(d, {
		{ op = "code", action = "create", uri = "scripts/loop.js", source = "/** @schema 2.11 */\nwhile (true) {}", width = 50, height = 50 },
		{ op = "code", action = "create", uri = "scripts/throw.js", source = "/** @schema 2.11 */\nthrow new Error('no')", width = 50, height = 50 },
		{ op = "code", action = "create", uri = "scripts/mem.js", source = "/** @schema 2.11 */\nconst a = []; for (;;) a.push([1,2,3,4,5,6,7,8]);", width = 50, height = 50 },
		{ op = "code", action = "create", uri = "scripts/big.js", source = "/** @schema 2.11 */\nconst o = []; for (let i = 0; i < 1001; i++) o.push({type:'rectangle'}); return o;", width = 50, height = 50 },
		{ op = "code", action = "create", uri = "scripts/grid.js", source = GRID, width = 300, height = 100 },
	}, "Five")
	Code.JS_MS = old_ms
	local errs = {}
	for i = 1, 4 do errs[i] = node(d, made[i].id).code.error.title end
	eq(errs[1], "Script stopped", "loop")
	eq(errs[2], "Script runtime error", "throw")
	eq(errs[3], "Script stopped", "memory")
	eq(errs[4], "Too many nodes", "output cap")
	eq(#node(d, made[5].id).children, 3, "the good one drew")
	eq(d.version, 1, "one step")
end)

-- ── goodies ──────────────────────────────────────────────────────────────

test("goodies: every bundled script opens as a live node", function()
	local names = {}
	for name in F.goodies do table.insert(names, name) end
	table.sort(names)
	ok(#names >= 10, "goodies present")
	for _, name in names do
		local doc = Code.library_doc(name, name, F.goodies[name])
		local n = doc.children[1]
		ok(n.code.error == nil, name .. ": " .. tostring(n.code.error and n.code.error.description))
		ok(#n.children > 0, name .. " drew")
		eq(n.code.uri, "scripts/" .. name .. ".js")
	end
end)

S.finish()
