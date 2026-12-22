--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 14's service extension (engine/ext/p14_libraries.luau) end to end
-- over the real Designs store with an in-memory database: publish
-- revisions, link with variable conflicts, undo and redo, watching Designs
-- updated on publish, pinning, the diff with drawings, rollback, file
-- export and import, a missing library located from a file on another
-- device, paste with library import, token tools and built-in kits.
-- Runs inside an assembled plugin with lane 14 applied: p14_apply_test.py
-- copies it and tests/review_support.luau to <plugin>/p14_tests/.

local S = require("./review_support")
local Designs = require("../engine/designs")
local Ops = require("../engine/ops")
local Edit = require("../engine/edit")
local Resolve = require("../engine/resolve")
local Linked = require("../engine/linked")
local Ext = require("../engine/ext/p14_libraries")
-- Lanes this copy applied (p14_tests/lanes.luau, written by the runners
-- from the generated extension index). A lane's files can be present in
-- an assembly that did not apply it (01's overlay ships every lane), so
-- lane 13 cases go by this, else by its module loading at all.
local okLanes, Lanes = pcall(function()
	return require("./lanes")
end)
local function applied(lane: string, probe: () -> any): boolean
	if okLanes and type(Lanes) == "table" then
		return Lanes[lane] == true
	end
	return (pcall(probe))
end

require("../engine/text").use(function(s: string, o: any): (number, number)
	local size = o.size or 14
	return #s * size * 0.6, o.line_height or size * 1.2
end)

local test, eq, ok = S.test, S.eq, S.ok

-- ── the registry's SQL over the fake database ────────────────────────────

local revs = {} -- per device: { { lid, rev, name, did, src, hash, snap, note, at } }
local device = "a"
local function rows(): { any }
	revs[device] = revs[device] or {}
	return revs[device]
end
local base_sql = Designs.sql
local followed = {} -- per device: { [lid] = row } (lib_files)
local function files_sql(sql: string, p: any): any
	followed[device] = followed[device] or {}
	local t = followed[device]
	if string.match(sql, "^%s*CREATE") then
		return {}
	end
	if string.match(sql, "^INSERT OR REPLACE") then
		t[p[1]] = { lid = p[1], path = p[2], name = p[3], size = p[4], modified = p[5], hash = p[6], rev = p[7], state = p[8], note = p[9], at = p[10] }
		return {}
	end
	if string.match(sql, "^DELETE") then
		t[p[1]] = nil
		return {}
	end
	local out = {}
	for _, r in t do
		if (string.find(sql, "WHERE lid = ?", 1, true) and r.lid == p[1]) or (string.find(sql, "WHERE path = ?", 1, true) and r.path == p[1]) then
			table.insert(out, table.clone(r))
		end
	end
	return out
end
local function fake(sql: string, params: any?): any
	local p = params or {}
	if string.find(sql, "lib_files", 1, true) then
		return files_sql(sql, p)
	end
	if string.find(sql, "lib_revs", 1, true) then
		if string.match(sql, "^%s*CREATE") then
			return {}
		end
		if string.match(sql, "^INSERT") then
			for _, r in rows() do
				if r.lid == p[1] and r.rev == p[2] then
					error("UNIQUE constraint failed: lib_revs.lid, lib_revs.rev")
				end
			end
			table.insert(rows(), { lid = p[1], rev = p[2], name = p[3], did = p[4], src = p[5], hash = p[6], snap = p[7], note = p[8], at = p[9] })
			return {}
		end
		local list = table.clone(rows())
		table.sort(list, function(a, b)
			if a.lid == b.lid then
				return a.rev > b.rev
			end
			return a.lid < b.lid
		end)
		if string.find(sql, "JOIN", 1, true) then
			local best = {}
			for _, r in list do
				if not best[r.lid] then
					best[r.lid] = r
				end
			end
			local out = {}
			for _, r in best do
				table.insert(out, r)
			end
			table.sort(out, function(a, b)
				return a.name < b.name
			end)
			return out
		end
		if string.find(sql, "DISTINCT lid", 1, true) then
			return list
		end
		local out = {}
		for _, r in list do
			if r.lid == p[1] and (not string.find(sql, "rev = ?", 1, true) or r.rev == p[2]) then
				table.insert(out, r)
			end
		end
		if string.find(sql, "LIMIT 1", 1, true) then
			return { out[1] }
		end
		return out
	end
	if string.find(sql, "doc LIKE", 1, true) then
		local needle = string.sub(p[1], 2, -2)
		local out = {}
		for _, r in (S.device(device).tables.designs or {}) do
			if string.find(r.doc or "", needle, 1, true) then
				table.insert(out, { did = r.did })
			end
		end
		return out
	end
	return nil
end
Designs.sql = {
	exec = function(sql, params)
		local r = fake(sql, params)
		if r ~= nil then
			return r
		end
		return base_sql.exec(sql, params)
	end,
	query = function(sql, params)
		local r = fake(sql, params)
		if r ~= nil then
			return r
		end
		return base_sql.query(sql, params)
	end,
}

-- Undo steps (`steps`) and history rows (`hist`) as Designs writes them.
local steps = {}
local function step_rows(): { any }
	steps[device] = steps[device] or {}
	return steps[device]
end
local function steps_sql(sql: string, p: any): any
	if string.find(sql, " hist", 1, true) or string.find(sql, "INTO hist", 1, true) then
		return {}
	end
	if not string.find(sql, " steps", 1, true) then
		return nil
	end
	local list = step_rows()
	local function pick(done: number, desc: boolean)
		local best
		for _, r in list do
			if r.did == p[1] and r.done == done and (not best or (desc and r.seq > best.seq) or (not desc and r.seq < best.seq)) then
				best = r
			end
		end
		return if best then { best } else {}
	end
	if string.match(sql, "^INSERT INTO steps") then
		table.insert(list, { did = p[1], seq = p[2], label = p[3], by = p[4], chat = p[5], at = p[6], undo = p[7], redo = p[8], done = 1 })
		return {}
	elseif string.find(sql, "^DELETE FROM steps WHERE did = %? AND done = 0") then
		for i = #list, 1, -1 do
			if list[i].did == p[1] and list[i].done == 0 then
				table.remove(list, i)
			end
		end
		return {}
	elseif string.find(sql, "^DELETE FROM steps WHERE did = %? AND seq <= %?") then
		for i = #list, 1, -1 do
			if list[i].did == p[1] and list[i].seq <= p[2] then
				table.remove(list, i)
			end
		end
		return {}
	elseif string.find(sql, "seq IN (", 1, true) then
		return {} -- (the size trim: these tests stay far under it)
	elseif string.find(sql, "^DELETE FROM steps WHERE did = %?") then
		for i = #list, 1, -1 do
			if list[i].did == p[1] then
				table.remove(list, i)
			end
		end
		return {}
	elseif string.find(sql, "^UPDATE steps SET undo") then
		for _, r in list do
			if r.did == p[4] and r.seq == p[5] then
				r.undo, r.redo, r.at = p[1], p[2], p[3]
			end
		end
		return {}
	elseif string.find(sql, "^UPDATE steps SET done") then
		for _, r in list do
			if r.did == p[2] and r.seq == p[3] then
				r.done = p[1]
			end
		end
		return {}
	elseif string.find(sql, "done = 1 ORDER BY seq DESC") then
		return pick(1, true)
	elseif string.find(sql, "done = 0 ORDER BY seq ASC") then
		return pick(0, false)
	elseif string.find(sql, "SELECT 1 AS x") then
		local want = if string.find(sql, "done = 1", 1, true) then 1 else 0
		return if #pick(want, true) > 0 then { { x = 1 } } else {}
	end
	error("test steps: can't run " .. sql)
end
local real_db = S.zeron.db
local function wrapped(kind: string)
	return function(sql, params)
		local r = steps_sql(sql, params or {})
		if r ~= nil then
			return { await = function()
				return r
			end }
		end
		return real_db[kind](sql, params)
	end
end
S.zeron.db = { exec = wrapped("exec"), query = wrapped("query") }

-- ── the service around the extension ─────────────────────────────────────

local events, changed = {}, {}
local env = {
	zeron = S.zeron,
	serve = function() end,
	emit = function(name, data)
		table.insert(events, { name = name, data = data })
	end,
	held = function(did)
		return Designs.get(did)
	end,
	exclusive = function(_did, fn, ...)
		return fn(...)
	end,
	tell_changed = function(d, c, by, label)
		if c then
			table.insert(changed, { did = d.did, by = by, label = label })
		end
	end,
}
local tools = {}
S.zeron.tool = function(t)
	tools[t.name] = t
end
S.use("a")
Designs.init(S.zeron)
require("../engine/images").init(S.zeron)
S.Designs = Designs
Ext.install(env)
local F = Ext.fns

local function library_doc(fill: string)
	return {
		version = "1.0",
		themes = { mode = { "light", "dark" } },
		tokens = {
			brand = { type = "color", value = fill },
			radius = { type = "number", value = 8 },
		},
		children = {
			{ id = "page", type = "frame", name = "Components", x = 0, y = 0, width = 800, height = 400, children = {
				{ id = "btn", type = "frame", name = "Button", reusable = true, width = 120, height = 40, fill = "$brand", cornerRadius = "$radius", children = {
					{ id = "lbl", type = "text", name = "Label", content = "Go", fill = "#ffffffff", fontSize = 14 },
				} },
			} },
		},
	}
end

local function app_doc()
	return {
		version = "1.0",
		tokens = { brand = { type = "color", value = "#ff0000ff" } },
		children = { { id = "screen", type = "frame", name = "Screen", x = 0, y = 0, width = 600, height = 400, children = {} } },
	}
end

local function set_fill(did: string, fill: string)
	local d = Designs.get(did)
	local draft = Edit.draft(d)
	Ops.run(draft, { { op = "tokens", tokens = { brand = { type = "color", value = fill } } } })
	draft:finish()
	Designs.commit(d, "Change brand", "person", nil)
end

local function insert_instance(did: string, ref: string): string
	local d = Designs.get(did)
	local draft = Edit.draft(d)
	local made = Ops.run(draft, { { op = "insert", parent = "screen", node = { type = "instance", ref = ref, name = "Button" } } })
	draft:finish()
	Designs.commit(d, "Insert", "person", nil)
	return made[1]
end

local function fill_of(did: string, id: string): any
	local d = Designs.get(did)
	local r = Resolve.new(d.doc)
	local roots = r:roots({ children = Linked.local_roots(d.doc) })
	local hit
	Resolve.walk(roots, function(n)
		if n.id == id then
			hit = n
		end
		return true
	end)
	return hit and hit.fill
end

local lib = Designs.create("Acme", library_doc("#3366ffff"))
local app = Designs.create("App", app_doc())
local lid

test("publish makes revision 1 and marks the design a library", function()
	local r = F.library_publish({ did = lib.did, note = "first" })
	lid = r.lid
	eq(r.rev, 1, "rev")
	eq(Designs.get(lib.did).doc.library.lid, lid, "doc marked")
	local again = F.library_publish({ did = lib.did })
	ok(again.unchanged, "unchanged publish refused")
	local st = F.libraries({ did = lib.did })
	eq(st.own.latest, 1, "own status")
	eq(st.own.dirty, false, "clean")
end)

test("status lists the library for another design", function()
	local st = F.libraries({ did = app.did })
	local found = false
	for _, a in st.available do
		if a.lid == lid then
			found = true
		end
	end
	ok(found, "available")
	eq(#st.linked, 0, "nothing linked")
end)

local inst
test("link asks about conflicting variables, then links", function()
	local r = F.library_link({ did = app.did, lid = lid })
	eq(r.needs, "decisions", "needs decisions")
	eq(r.conflicts[1].name, "brand", "brand")
	local r2 = F.library_link({ did = app.did, lid = lid, decisions = { brand = { rename = "acme-brand" } } })
	eq(r2.rev, 1, "linked rev")
	local d = Designs.get(app.did)
	eq(d.doc.libraries[lid].rev, 1, "entry")
	eq(d.doc.tokens.brand.value, "#ff0000ff", "own value kept")
	inst = insert_instance(app.did, d.doc.libraries[lid].prefix .. ":btn")
	eq(fill_of(app.did, inst), "#3366ffff", "draws library colour")
	local st = F.libraries({ did = app.did })
	eq(st.linked[1].instances, 1, "instance counted")
	eq(st.linked[1].missing, false, "present")
end)

test("link is one undo step, redo restores it", function()
	local d = Designs.get(app.did)
	Designs.undo(d) -- the insert
	Designs.undo(d) -- the link
	eq(d.doc.libraries, nil, "link undone")
	eq(Linked.root_index(d.doc, lid), nil, "root gone")
	eq(d.doc.tokens["acme-brand"], nil, "tokens undone")
	Designs.redo(d)
	Designs.redo(d)
	eq(d.doc.libraries[lid].rev, 1, "redone")
	eq(fill_of(app.did, inst), "#3366ffff", "draws again")
end)

test("publishing a new revision updates watching designs", function()
	set_fill(lib.did, "#00aa00ff")
	eq(F.libraries({ did = lib.did }).own.dirty, true, "dirty after edit")
	events = {}
	local r = F.library_publish({ did = lib.did, note = "green" })
	eq(r.rev, 2, "rev 2")
	eq(#r.updated, 1, "one design updated")
	eq(r.updated[1].did, app.did, "the app")
	eq(Designs.get(app.did).doc.libraries[lid].rev, 2, "app at rev 2")
	eq(fill_of(app.did, inst), "#00aa00ff", "new colour")
	local ev = events[#events]
	eq(ev.name, "library_changed", "event")
	eq(ev.data.rev, 2, "event rev")
end)

test("a pinned design waits for the update", function()
	F.library_set({ did = app.did, lid = lid, pin = true })
	set_fill(lib.did, "#000000ff")
	local r = F.library_publish({ did = lib.did })
	eq(r.rev, 3, "rev 3")
	eq(#r.updated, 0, "nobody updated")
	local st = F.libraries({ did = app.did })
	eq(st.linked[1].rev, 2, "still 2")
	eq(st.linked[1].update, true, "update available")
	eq(st.linked[1].pin, true, "pinned")
end)

test("the diff shows what an update changes, with drawings", function()
	local diff = F.library_diff({ did = app.did, lid = lid, rev = 3 })
	eq(diff.from, 2, "from")
	eq(diff.to, 3, "to")
	local brand
	for _, t in diff.tokens do
		if t.name == "brand" then
			brand = t
		end
	end
	eq(brand.status, "changed", "brand changed")
	eq(brand.local_name, "acme-brand", "renamed locally")
	eq(brand.after[1].value, "#000000ff", "after")
	eq(brand.layers, 0, "no direct layers")
end)

test("update to the latest and roll back", function()
	local r = F.library_update({ did = app.did, lid = lid })
	eq(r.rev, 3, "updated")
	eq(fill_of(app.did, inst), "#000000ff", "rev 3 colour")
	F.library_update({ did = app.did, lid = lid, rev = 1 })
	eq(Designs.get(app.did).doc.libraries[lid].rev, 1, "rolled back")
	eq(fill_of(app.did, inst), "#3366ffff", "rev 1 colour")
	eq(changed[#changed].label, "Roll back library to revision 1", "history label")
end)

local exported
test("export and re-import a revision file", function()
	exported = F.library_export({ lid = lid, rev = 3 })
	ok(string.find(exported.name, "r3", 1, true), "file name")
	local r = F.library_import_file({ text = exported.text })
	eq(r.lid, lid, "same library")
	eq(r.rev, 3, "existing revision reused")
end)

test("a missing library on another device draws and is located from a file", function()
	local doc = Designs.get(app.did).doc
	local copy = S.json.decode(S.json.encode(doc))
	device = "b"
	S.use("b")
	local moved = Designs.create("App copy", copy)
	local st = F.libraries({ did = moved.did })
	eq(st.linked[1].missing, true, "missing here")
	eq(fill_of(moved.did, inst), "#3366ffff", "still draws its snapshot")
	local r = F.library_import_file({ did = moved.did, locate = lid, text = exported.text })
	ok(r.relinked and r.relinked.version, "relinked")
	local st2 = F.libraries({ did = moved.did })
	eq(st2.linked[1].missing, false, "found")
	eq(st2.linked[1].rev, 3, "at the file's revision")
	eq(fill_of(moved.did, inst), "#000000ff", "file colour")
	device = "a"
	S.use("a")
end)

test("paste a library instance into another design and import the library", function()
	local other = Designs.create("Other", app_doc())
	local src = Designs.get(app.did)
	local draft = Edit.draft(src)
	Ops.clipboard = Ops.clip(draft, { inst })
	local plan = F.paste_plan({ did = other.did })
	eq(plan.libraries[1].lid, lid, "library listed")
	eq(plan.libraries[1].available, true, "available")
	local r = F.library_paste({ did = other.did, into = "screen", decisions = { libraries = { [lid] = "import" }, tokens = {} } })
	eq(#r.ids, 1, "pasted")
	local d = Designs.get(other.did)
	ok(d.doc.libraries and d.doc.libraries[lid], "library imported by the paste")
	local pasted
	Resolve.walk(d.doc.children, function(n)
		if n.id == r.ids[1] then
			pasted = n
		end
		return true
	end)
	eq(pasted.type, "instance", "stays an instance")
	Designs.undo(d)
	eq(d.doc.libraries, nil, "paste and import undo together")
end)

test("paste verbatim copies when refused", function()
	local other = Designs.create("Other 2", app_doc())
	local r = F.library_paste({ did = other.did, into = "screen", decisions = { libraries = { [lid] = "verbatim" } } })
	local d = Designs.get(other.did)
	eq(d.doc.libraries, nil, "not imported")
	local pasted
	Resolve.walk(d.doc.children, function(n)
		if n.id == r.ids[1] then
			pasted = n
		end
		return true
	end)
	ok(pasted.type ~= "instance", "plain copy")
end)

test("token tools count usage and report cycles", function()
	local d = Designs.get(app.did)
	local draft = Edit.draft(d)
	Ops.run(draft, { { op = "tokens", tokens = { x = { type = "number", value = "$y" }, y = { type = "number", value = "$x" } } } })
	draft:finish()
	Designs.commit(d, "Loop", "person", nil)
	local t = F.token_tools({ did = app.did })
	ok(t.cycles.x and t.cycles.y, "cycle")
	eq(t.usage["acme-brand"].lib, lid, "library token flagged")
end)

test("detach, substitute and remove each commit one step", function()
	local d = Designs.get(app.did)
	F.library_substitute({ did = app.did, lid = lid })
	eq(d.doc.libraries, nil, "substituted")
	eq(fill_of(app.did, inst), "#3366ffff", "draws from the local copy")
	Designs.undo(d)
	ok(d.doc.libraries[lid], "back")
	F.library_detach({ did = app.did, lid = lid })
	eq(d.doc.libraries, nil, "detached")
	Designs.undo(d)
	F.library_unlink({ did = app.did, lid = lid })
	eq(d.doc.libraries, nil, "removed")
	Designs.undo(d)
	ok(d.doc.libraries[lid], "undo restores")
end)

test("errors are reported clearly", function()
	S.raises(function()
		F.library_link({ did = app.did, lid = lid })
	end, "already imported")
	S.raises(function()
		F.library_link({ did = lib.did, lid = lid })
	end, "can't import itself")
	S.raises(function()
		F.library_update({ did = app.did, lid = lid, rev = 99 })
	end, "isn't stored")
	S.raises(function()
		F.library_import_file({ text = "{\"hello\":1}" })
	end, "not a Design Lab or the file format library")
	S.raises(function()
		F.library_import_file({ text = "nope" })
	end, "isn't JSON")
	local empty = Designs.create("Empty", { version = "1.0", children = {} })
	S.raises(function()
		F.library_publish({ did = empty.did })
	end, "at least one component")
end)

test("the Components tab lists every page's components, not library roots", function()
	local paged = Designs.create("Paged", {
		version = "1.0",
		pages = { { id = "p1", name = "Home" }, { id = "p2", name = "Parts" } },
		children = {
			{ id = "home", type = "frame", name = "Home", page = "p1", x = 0, y = 0, width = 300, height = 200, children = {
				{ id = "chip", type = "frame", name = "Chip", reusable = true, width = 60, height = 24, fill = "#00aa00ff", children = {} },
			} },
			{ id = "card", type = "frame", name = "Card", page = "p2", reusable = true, x = 400, y = 0, width = 160, height = 90, fill = "#222222ff", children = {} },
		},
	})
	local r = F.library_link({ did = paged.did, lid = lid })
	if r.needs then
		F.library_link({ did = paged.did, lid = lid, decisions = {} })
	end
	local d = Designs.get(paged.did)
	ok(#d.doc.children > #Linked.local_roots(d.doc), "a library root is in the document")
	local res = F.component_list({ did = paged.did })
	local byid = {}
	for _, c in res.components do
		byid[c.id] = c
	end
	ok(byid.chip and byid.card, "both pages' components")
	eq(#res.components, 2, "library components left out")
	eq(byid.card.page, "p2", "page of a root component")
	eq(byid.card.page_name, "Parts", "page name")
	eq(byid.chip.page_name, "Home", "nested component's page")
	ok(byid.card.nodes and byid.card.nodes[1].id == "card" and byid.card.box.w == 160, "drawn at its own box")
	eq(byid.chip.nodes[1].p, nil, "a nested drawing starts at its component")
	local again = F.component_list({ did = paged.did, skip = { "chip" } })
	for _, c in again.components do
		if c.id == "chip" then
			eq(c.nodes, nil, "skipped ids aren't drawn again")
		end
	end
end)

test("rectangle, text, icon and path components publish, update and keep overrides", function()
	local prims = Designs.create("Prims", {
		version = "1.0",
		children = {
			{ id = "board", type = "frame", name = "Board", x = 0, y = 0, width = 400, height = 200, children = {
				{ id = "rect", type = "rectangle", name = "Swatch", reusable = true, width = 40, height = 20, fill = "#ff0000ff" },
				{ id = "txt", type = "text", name = "Caption", reusable = true, content = "Hi", fill = "#111111ff", fontSize = 12 },
				{ id = "ico", type = "icon", name = "Star", reusable = true, icon = "star", width = 16, height = 16, fill = "#222222ff" },
				{ id = "pth", type = "path", name = "Tick", reusable = true, geometry = "M0 0 L10 10", width = 10, height = 10, fill = "#333333ff" },
			} },
		},
	})
	local pub = F.library_publish({ did = prims.did })
	local snap = Linked.snapshot(Designs.get(prims.did).doc, { lid = pub.lid, name = "Prims", rev = pub.rev })
	local types = {}
	for _, c in snap.components do
		types[c.id] = c.type
	end
	eq(types.rect, "rectangle", "rectangle published")
	eq(types.txt, "text", "text published")
	eq(types.ico, "icon", "icon published")
	eq(types.pth, "path", "path published")
	ok(Linked.check(snap), "the snapshot checks")

	local user = Designs.create("Prim user", app_doc())
	local r = F.library_link({ did = user.did, lid = pub.lid })
	if r.needs then
		F.library_link({ did = user.did, lid = pub.lid, decisions = {} })
	end
	local e = Designs.get(user.did).doc.libraries[pub.lid]
	local p = e.prefix
	local _, root = Linked.root_index(Designs.get(user.did).doc, pub.lid)
	eq(#root.children, 4, "all four in the library root")
	local inst = {}
	for _, id in { "rect", "txt", "ico", "pth" } do
		inst[id] = insert_instance(user.did, `{p}:{id}`)
	end
	-- overrides on the Instances themselves
	do
		local d = Designs.get(user.did)
		local draft = Edit.draft(d)
		Ops.run(draft, {
			{ op = "update", id = inst.rect, props = { fill = "#00ff00ff" } },
			{ op = "update", id = inst.txt, props = { content = "Yo" } },
		})
		draft:finish()
		Designs.commit(d, "Override", "person", nil)
	end
	local resolves = applied("p13", function()
		return require("../engine/comp_variants")
	end)
	local function node(id: string): any
		local d = Designs.get(user.did)
		local rr = Resolve.new(d.doc)
		local roots = rr:roots({ children = Linked.local_roots(d.doc) })
		local hit
		Resolve.walk(roots, function(n)
			if n.id == id then
				hit = n
			end
			return true
		end)
		return hit
	end
	if resolves then
		eq(node(inst.rect).type, "rectangle", "a rectangle Instance draws as its Component")
		eq(node(inst.rect).fill, "#00ff00ff", "fill override")
		eq(node(inst.txt).content, "Yo", "text override")
		eq(node(inst.ico).icon, "star", "icon Instance")
		eq(node(inst.pth).geometry, "M0 0 L10 10", "path Instance")
	else
		print("     (no lane 13 in this copy: Instances of primitives resolve once it is)")
	end

	-- a new revision: the Swatch grows, the Caption changes colour
	do
		local d = Designs.get(prims.did)
		local draft = Edit.draft(d)
		Ops.run(draft, {
			{ op = "update", id = "rect", props = { width = 60 } },
			{ op = "update", id = "txt", props = { fill = "#999999ff" } },
		})
		draft:finish()
		Designs.commit(d, "Change", "person", nil)
	end
	local pub2 = F.library_publish({ did = prims.did })
	eq(pub2.rev, pub.rev + 1, "second revision")
	local after = Designs.get(user.did).doc
	eq(after.libraries[pub.lid].rev, pub2.rev, "the watching design updated")
	local _, root2 = Linked.root_index(after, pub.lid)
	local w
	for _, c in root2.children do
		if c.id == `{p}:rect` then
			w = c.width
		end
	end
	eq(w, 60, "the library copy changed")
	if resolves then
		eq(node(inst.rect).width, 60, "the Instance follows the update")
		eq(node(inst.rect).fill, "#00ff00ff", "its override is kept")
		eq(node(inst.txt).content, "Yo", "text override kept")
		eq(node(inst.txt).fill, "#999999ff", "text follows the new colour")
	end
	-- detach keeps the primitive's own type
	F.library_detach({ did = user.did, lid = pub.lid })
	local det = Designs.get(user.did).doc
	local kinds = {}
	Resolve.walk(det.children, function(n)
		if n.id == inst.rect or n.id == inst.txt then
			kinds[n.id] = n.type
		end
		return true
	end)
	if resolves then
		eq(kinds[inst.rect], "rectangle", "detached rectangle")
		eq(kinds[inst.txt], "text", "detached text")
	end
end)

-- ── followed library files (094): headless, with a fake disk and host ───
-- The window's watcher (tab/library_files.luau) runs over a mock `ui`:
-- file_info / read_file / open_files read a table, timers run on a fake
-- clock, and source.lib_call goes straight to the service functions.
-- No native dialog or real file is involved.

local LF = require("../tab/library_files")
local disk: { [string]: { text: string?, modified: number, gone: boolean? } } = {}
local clock = 0
local timers: { { at: number, fn: () -> () } } = {}
local picks: { any } = {}
local picked_opts = nil
local toasts: { string } = {}
local reads = 0
local no_stat = false
local hold_reads = false
local held: { () -> () } = {}
-- Replies arrive read-only on the host (lane 03's file_session.luau:90
-- withdrawal): every reply here is frozen, deep, before the window sees it.
local function frozen(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local c = {}
	for k, x in v do
		c[k] = frozen(x)
	end
	return table.freeze(c)
end
local function settled(v: any, err: any?)
	return { after = function(_, ok, failed)
		if err ~= nil then
			if failed then
				failed(err)
			end
		else
			ok(v)
		end
	end }
end
-- (zgx's state: plain data only, read back read-only)
local function state_of(_name: string, init: any)
	local cur = frozen(init)
	local function plain(v: any)
		assert(type(v) ~= "userdata" and type(v) ~= "function", "state holds plain data only")
		if type(v) == "table" then
			for _, x in v do
				plain(x)
			end
		end
	end
	return { get = function()
		return cur
	end, peek = function()
		return cur
	end, set = function(_, v)
		plain(v)
		cur = frozen(v)
	end }
end
local mock_ui = {
	state = state_of,
	now = function()
		return clock
	end,
	after = function(ms: number, fn: () -> ())
		table.insert(timers, { at = clock + ms, fn = fn })
	end,
	file_info = function(file: any)
		if no_stat then
			return nil
		end
		local f = disk[file.path]
		if not f or f.gone then
			return settled({ exists = false })
		end
		return settled({ exists = true, size = #f.text, modified = f.modified, readonly = false })
	end,
	read_file = function(file: any)
		reads += 1
		local f = disk[file.path]
		local text = if f and not f.gone then f.text else nil
		if hold_reads then
			-- settles when the test flushes (a read still under way)
			return { after = function(_, ok, failed)
				table.insert(held, function()
					if text then
						ok(text)
					elseif failed then
						failed("No such file: " .. file.path)
					end
				end)
			end }
		end
		if not text then
			return settled(nil, "No such file: " .. file.path)
		end
		return settled(text)
	end,
	open_files = function(opts: any)
		picked_opts = opts
		return settled({ table.remove(picks, 1) })
	end,
}
LF.use(mock_ui, function(title: string, body: string?)
	table.insert(toasts, if body then `{title}. {body}` else title)
end)
LF.fs = false

local function run_for(ms: number)
	local stop = clock + ms
	while true do
		table.sort(timers, function(a, b)
			return a.at < b.at
		end)
		local t = timers[1]
		if not t or t.at > stop then
			break
		end
		table.remove(timers, 1)
		clock = t.at
		t.fn()
	end
	clock = stop
end

local calls: { string } = {}
local function source_for(did: string): any
	return {
		lib_did = did,
		lib_call = function(name: string, args: any, done: any, failed: any)
			table.insert(calls, name)
			local a = table.clone(args or {})
			if a.did == nil then
				a.did = did
			end
			local good, r = pcall(F[name], a)
			if good then
				if done then
					done(frozen(r))
				end
			elseif failed then
				failed(r)
			end
		end,
	}
end
local function count(name: string): number
	local n = 0
	for _, c in calls do
		if c == name then
			n += 1
		end
	end
	return n
end

-- What another app writes to the file: the kit Design's content now.
local kit = Designs.create("Kit", library_doc("#112233ff"))
local klid
local function write_file(path: string, fill: string?, extra: any?)
	local d = Designs.get(kit.did)
	if fill then
		set_fill(kit.did, fill)
	end
	local doc = S.json.decode(S.json.encode(d.doc))
	for k, v in (extra or {}) do
		doc.tokens[k] = v
	end
	local snap = Linked.snapshot(doc, { lid = klid, name = "Kit", rev = 1 })
	disk[path] = { text = S.json.encode({ format = "zeron-library/1", snap = snap }), modified = clock / 1000 + 1000 }
end
local function linked_entry(did: string): any
	return Designs.get(did).doc.libraries[klid]
end
local function status_lib(did: string): any
	for _, l in F.libraries({ did = did }).linked do
		if l.lid == klid then
			return l
		end
	end
	return nil
end

local PATH = "/fx/kit.zlib.json"
local fa, fb, fc, inst_a
local stop_a
test("a picked library file is followed and a change on disk updates watching designs", function()
	klid = F.library_publish({ did = kit.did }).lid
	write_file(PATH, nil)
	local r = F.library_import_file({ text = disk[PATH].text, name = "Kit", file = { path = PATH, name = "kit.zlib.json", size = #disk[PATH].text, modified = disk[PATH].modified } })
	eq(r.lid, klid, "same library")
	ok(r.followed, "followed")
	eq(Ext.file_row(klid).state, "ok", "row ok")
	-- A watches, B is pinned, C has its own `accent` (the next revision brings one)
	fa = Designs.create("File A", { version = "1.0", children = { { id = "screen", type = "frame", name = "Screen", width = 400, height = 300, children = {} } } })
	fb = Designs.create("File B", { version = "1.0", children = { { id = "screen", type = "frame", name = "Screen", width = 400, height = 300, children = {} } } })
	fc = Designs.create("File C", { version = "1.0", tokens = { accent = { type = "color", value = "#00ff00ff" } }, children = { { id = "screen", type = "frame", name = "Screen", width = 400, height = 300, children = {} } } })
	F.library_link({ did = fa.did, lid = klid })
	F.library_link({ did = fb.did, lid = klid, pin = true })
	F.library_link({ did = fc.did, lid = klid })
	inst_a = insert_instance(fa.did, linked_entry(fa.did).prefix .. ":btn")
	eq(fill_of(fa.did, inst_a), "#112233ff", "first colour")
	LF.grant({ path = PATH, name = "kit.zlib.json" })
	-- (service_source's part: library events reload the watcher's rows)
	local src_a = source_for(fa.did)
	local base_emit = env.emit
	env.emit = function(name, data)
		base_emit(name, data)
		if name == "library_changed" and src_a.lib_files_load then
			src_a.lib_files_load()
		end
	end
	stop_a = LF.watch(src_a)
	eq(count("library_files"), 1, "rows loaded")
	run_for(2500)
	eq(count("library_file_changed"), 0, "unchanged file not read")
	eq(reads, 0, "no reads while the stat holds")
	-- another app saves a new revision with a new colour and an `accent` variable
	clock += 1000
	write_file(PATH, "#445566ff", { accent = { type = "color", value = "#0000ffff" } })
	run_for(2500)
	eq(count("library_file_changed"), 1, "changed file sent once")
	eq(linked_entry(fa.did).rev, 2, "A took revision 2")
	eq(fill_of(fa.did, inst_a), "#445566ff", "A draws the new colour")
	eq(linked_entry(fb.did).rev, 1, "pinned B waits")
	eq(status_lib(fb.did).update, true, "B shows the update")
	eq(linked_entry(fc.did).rev, 1, "C waits for a decision")
	eq(status_lib(fc.did).review, true, "C asks to review")
	eq(Designs.get(fc.did).doc.tokens.accent.value, "#00ff00ff", "C's own accent untouched")
	eq(status_lib(fa.did).file.state, "ok", "file ok")
	eq(status_lib(fa.did).file.rev, 2, "file at r2")
	ok(string.find(toasts[#toasts], "Updated Kit from its file", 1, true), "toast: " .. tostring(toasts[#toasts]))
	-- one undo step: undo brings A back to revision 1
	local hit = false
	for _, c in changed do
		if c.did == fa.did and c.label == "Update Kit from its file" then
			hit = true
		end
	end
	ok(hit, "one labelled step")
	Designs.undo(Designs.get(fa.did))
	eq(linked_entry(fa.did).rev, 1, "undo")
	Designs.redo(Designs.get(fa.did))
	eq(linked_entry(fa.did).rev, 2, "redo")
	run_for(5000)
	eq(count("library_file_changed"), 1, "no more reads after the change")
	-- C decides: rename the incoming accent, then it updates
	local r2 = F.library_update({ did = fc.did, lid = klid, decisions = { accent = { rename = "kit-accent" } } })
	eq(r2.rev, 2, "C updated after deciding")
	eq(status_lib(fc.did).review, false, "no review left")
end)

test("a missing, restored, older or foreign file is shown, never applied", function()
	disk[PATH].gone = true
	run_for(2500)
	eq(count("library_file_missing"), 1, "missing reported")
	eq(status_lib(fa.did).file.state, "missing", "row missing")
	eq(linked_entry(fa.did).rev, 2, "design keeps its revision")
	eq(fill_of(fa.did, inst_a), "#445566ff", "and draws it")
	run_for(5000)
	eq(count("library_file_missing"), 1, "reported once")
	-- the same file back: ok again, no new revision
	disk[PATH].gone = nil
	run_for(2500)
	eq(status_lib(fa.did).file.state, "ok", "restored")
	eq(F.library_revisions({ lid = klid }).revisions[1].rev, 2, "no new revision")
	-- the file goes back to revision 1's content
	clock += 1000
	local r1 = F.library_export({ lid = klid, rev = 1 })
	disk[PATH] = { text = r1.text, modified = clock / 1000 + 2000 }
	run_for(2500)
	local st = status_lib(fa.did)
	eq(st.file.state, "stale", "stale")
	eq(st.file.rev, 1, "names revision 1")
	eq(linked_entry(fa.did).rev, 2, "not rolled back by itself")
	-- another library in the same file
	clock += 1000
	local other = F.library_export({ lid = lid })
	disk[PATH] = { text = other.text, modified = clock / 1000 + 3000 }
	run_for(2500)
	eq(status_lib(fa.did).file.state, "other", "other library")
	eq(linked_entry(fa.did).rev, 2, "nothing applied")
	-- not a library at all
	clock += 1000
	disk[PATH] = { text = "{ not json", modified = clock / 1000 + 4000 }
	run_for(2500)
	eq(status_lib(fa.did).file.state, "error", "unreadable")
	ok(status_lib(fa.did).file.note ~= nil, "says why")
	-- a real new revision again: applied, row ok
	clock += 1000
	write_file(PATH, "#778899ff")
	run_for(2500)
	eq(status_lib(fa.did).file.state, "ok", "ok again")
	eq(linked_entry(fa.did).rev, 3, "revision 3 applied")
	eq(fill_of(fa.did, inst_a), "#778899ff", "draws revision 3")
end)

test("after a restart the file needs reconnecting, through a mock picker", function()
	-- a restart: no grants
	LF.grants = {}
	local before = count("library_file_changed")
	clock += 1000
	write_file(PATH, "#aabbccff")
	run_for(2500)
	eq(count("library_file_changed"), before, "no read without a grant")
	ok(LF.local_state(fa.did, klid) and LF.local_state(fa.did, klid).access, "row asks to reconnect")
	eq(linked_entry(fa.did).rev, 3, "still revision 3")
	-- the person picks the file again; it moved meanwhile
	local MOVED = "/fx/moved/kit.zlib.json"
	disk[MOVED] = disk[PATH]
	disk[PATH] = nil
	table.insert(picks, { path = MOVED, name = "kit.zlib.json" })
	local lib_a = status_lib(fa.did)
	LF.reconnect(source_for(fa.did), lib_a)
	eq(picked_opts.directory, "/fx", "picker opens at the old folder")
	eq(Ext.file_row(klid).path, MOVED, "follows the new path")
	eq(LF.local_state(fa.did, klid), nil, "reconnected")
	eq(linked_entry(fa.did).rev, 4, "the change made while away applied")
	-- picking another library's file is refused, the link stays
	disk["/fx/other.zlib.json"] = { text = F.library_export({ lid = lid }).text, modified = 1 }
	table.insert(picks, { path = "/fx/other.zlib.json", name = "other.zlib.json" })
	LF.reconnect(source_for(fa.did), status_lib(fa.did))
	eq(Ext.file_row(klid).path, MOVED, "path kept")
	ok(string.find(toasts[#toasts], "That file holds", 1, true), "toast: " .. tostring(toasts[#toasts]))
	-- lane 03's grants count too
	LF.grants = {}
	LF.fs = { grants = { [MOVED] = { path = MOVED, name = "kit.zlib.json" } } }
	ok(LF.file_of(MOVED), "03 grant used")
	LF.fs = false
	LF.grant({ path = MOVED, name = "kit.zlib.json" })
end)

test("without file stats the file is read now and then; unfollow stops it", function()
	no_stat = true
	local n = reads
	run_for(2500)
	eq(reads, n + 1, "read once")
	run_for(2500)
	eq(reads, n + 1, "not again within READ_MS")
	run_for(8000)
	eq(reads, n + 2, "again after READ_MS")
	no_stat = false
	LF.unfollow(source_for(fa.did), status_lib(fa.did))
	eq(Ext.file_row(klid), nil, "row gone")
	eq(status_lib(fa.did).file, nil, "no file on the row")
	local m = count("library_file_changed")
	clock += 1000
	write_file("/fx/moved/kit.zlib.json", "#010203ff")
	run_for(5000)
	eq(count("library_file_changed"), m, "unfollowed file not read")
	stop_a()
	-- claims: lane 03 hands .zlib.json files here
	local claims = {}
	LF.fs = { grants = {}, claim = function(id, test_fn, take)
		claims[id] = test_fn
	end }
	LF.claim()
	ok(claims["14-libraries"], "claimed")
	eq(claims["14-libraries"]("Kit r2.zlib.json"), true, "zlib taken")
	eq(claims["14-libraries"](("board" .. SavedNames.EXT)), false, "documents left to 03")
	LF.fs = false
end)

test("a followed design file keeps its library id when edited", function()
	local file_fields = [[{"version":"2.6","children":[{"type":"frame","id":"c1","name":"Chip","reusable":true,"width":80,"height":24,"fill":"#ff0000"}]}]]
	local r = F.library_import_file({ text = file_fields, name = "Chips", file = { path = ("/fx/chips.lib" .. SavedNames.EXT), name = ("chips.lib" .. SavedNames.EXT), size = #file_fields, modified = 1 } })
	ok(r.followed, "followed")
	local design_file2 = string.gsub(file_fields, "#ff0000", "#00ff00")
	local r2 = F.library_import_file({ text = design_file2, name = "Chips", file = { path = ("/fx/chips.lib" .. SavedNames.EXT), name = ("chips.lib" .. SavedNames.EXT), size = #design_file2, modified = 2 } })
	eq(r2.lid, r.lid, "same library id")
	eq(r2.rev, r.rev + 1, "next revision")
	local ch = F.library_file_changed({ lid = r.lid, text = file_fields, size = #file_fields, modified = 3 })
	eq(ch.result, "stale", "back to revision 1 is stale")
end)

test("stress: two windows, edits, pin, undo, conflicts, deletes and closed windows never double-commit", function()
	local P2 = "/fx/stress/kit.zlib.json"
	clock += 1000
	write_file(P2, "#202020ff")
	F.library_import_file({ text = disk[P2].text, name = "Kit", file = { path = P2, name = "kit.zlib.json", size = #disk[P2].text, modified = disk[P2].modified } })
	LF.grant({ path = P2, name = "kit.zlib.json" })
	local function screen_doc()
		return { version = "1.0", children = { { id = "screen", type = "frame", name = "Screen", width = 400, height = 300, children = {} } } }
	end
	local sa = Designs.create("Stress A", screen_doc())
	local sb = Designs.create("Stress B", screen_doc())
	F.library_link({ did = sa.did, lid = klid })
	F.library_link({ did = sb.did, lid = klid })
	insert_instance(sa.did, linked_entry(sa.did).prefix .. ":btn")
	-- two windows on A, one on B; library events reach every open window
	local wins = { source_for(sa.did), source_for(sa.did), source_for(sb.did) }
	local base_emit = env.emit
	env.emit = function(name, data)
		base_emit(name, data)
		if name == "library_changed" then
			for _, w in wins do
				if w.lib_files_load then
					w.lib_files_load()
				end
			end
		end
	end
	local stops = {}
	for i, w in wins do
		stops[i] = LF.watch(w)
	end
	run_for(2500)
	local function commits(did: string): number
		local n = 0
		for _, c in changed do
			if c.did == did and (c.label == "Update Kit from its file" or string.find(c.label or "", "^Update Kit to revision")) then
				n += 1
			end
		end
		return n
	end
	local function newest(): number
		return F.library_revisions({ lid = klid }).revisions[1].rev
	end
	local a0, b0, revs0 = commits(sa.did), commits(sb.did), newest()

	-- a change on disk while the person edits A
	clock += 1000
	write_file(P2, "#303030ff")
	local d = Designs.get(sa.did)
	local dr = Edit.draft(d)
	local note = Ops.run(dr, { { op = "insert", parent = "screen", node = { type = "frame", name = "Note", width = 10, height = 10 } } })[1]
	dr:finish()
	Designs.commit(d, "Add note", "person", nil)
	run_for(2500)
	eq(newest(), revs0 + 1, "one new revision for three windows")
	eq(commits(sa.did) - a0, 1, "A updated once with two windows open")
	eq(commits(sb.did) - b0, 1, "B updated once")
	eq(linked_entry(sa.did).rev, newest(), "A at the newest")
	ok(Edit.draft(Designs.get(sa.did)):resolved_find(note, {}) ~= nil, "the person's edit kept")
	run_for(7500)
	eq(commits(sa.did) - a0, 1, "no repeat while nothing changes")

	-- undo sticks: the watch doesn't apply the revision again
	Designs.undo(Designs.get(sa.did))
	eq(linked_entry(sa.did).rev, newest() - 1, "undo")
	ok(Edit.draft(Designs.get(sa.did)):resolved_find(note, {}) ~= nil, "undo took only the update")
	run_for(7500)
	eq(linked_entry(sa.did).rev, newest() - 1, "undo not re-applied")
	eq(status_lib(sa.did).update, true, "the update is offered")

	-- pinned A waits while B takes the next change once
	F.library_set({ did = sa.did, lid = klid, pin = true })
	clock += 1000
	write_file(P2, "#404040ff")
	run_for(2500)
	eq(linked_entry(sa.did).rev, newest() - 2, "pinned A waits")
	eq(commits(sb.did) - b0, 2, "B updated once more")
	F.library_set({ did = sa.did, lid = klid, pin = false })
	run_for(5000)
	eq(linked_entry(sa.did).rev, newest() - 2, "unpinning alone applies nothing")

	-- B has its own `glow`; the next revision brings another: B reviews, A applies
	local db = Designs.get(sb.did)
	local drb = Edit.draft(db)
	Ops.run(drb, { { op = "tokens", tokens = { glow = { type = "color", value = "#ff0000ff" } } } })
	drb:finish()
	Designs.commit(db, "Add glow", "person", nil)
	clock += 1000
	write_file(P2, "#505050ff", { glow = { type = "color", value = "#0000ffff" } })
	run_for(2500)
	eq(linked_entry(sa.did).rev, newest(), "A applied the newest")
	eq(commits(sb.did) - b0, 2, "B committed nothing")
	eq(status_lib(sb.did).review, true, "B asks to review")
	eq(Designs.get(sb.did).doc.tokens.glow.value, "#ff0000ff", "B's glow untouched")

	-- the file is deleted and one A window closes: reported once
	local function missing_toasts(): number
		local n = 0
		for _, t in toasts do
			if string.find(t, "file is missing", 1, true) then
				n += 1
			end
		end
		return n
	end
	local miss0, ev0 = missing_toasts(), #events
	disk[P2].gone = true
	stops[1]()
	run_for(7500)
	eq(missing_toasts() - miss0, 1, "one missing toast for two windows")
	local evs = 0
	for i = ev0 + 1, #events do
		if events[i].name == "library_changed" then
			evs += 1
		end
	end
	eq(evs, 1, "the row changed once")
	eq(Ext.file_row(klid).state, "missing", "row missing")
	eq(linked_entry(sa.did).rev, newest(), "A keeps its revision")

	-- the file comes back while the last windows close mid-read: nothing is sent
	local sent0, revs1 = count("library_file_changed"), newest()
	clock += 1000
	write_file(P2, "#606060ff")
	hold_reads = true
	run_for(2500)
	ok(#held > 0, "reads under way")
	stops[2]()
	stops[3]()
	hold_reads = false
	for _, f in held do
		f()
	end
	table.clear(held)
	run_for(5000)
	eq(count("library_file_changed"), sent0, "closed windows sent nothing")
	eq(newest(), revs1, "no revision from a closed window")
	-- a window opened again takes it once
	wins = { source_for(sa.did) }
	local again = LF.watch(wins[1])
	run_for(2500)
	eq(newest(), revs1 + 1, "reopened window stores it")
	eq(linked_entry(sa.did).rev, revs1 + 1, "and applies it to A")
	again()
	env.emit = base_emit
end)

test("followed paths stay on this device: not in documents, exports, events, revisions, agent replies or window state", function()
	local function has_path(v: any, seen: any?): boolean
		local s2 = seen or {}
		if type(v) == "string" then
			return string.find(v, "/fx/", 1, true) ~= nil
		end
		if type(v) ~= "table" or s2[v] then
			return false
		end
		s2[v] = true
		for k, x in v do
			if has_path(k, s2) or has_path(x, s2) then
				return true
			end
		end
		return false
	end
	for _, did in { fa.did, fb.did, fc.did } do
		ok(not has_path(S.json.encode(Designs.get(did).doc)), "document " .. did)
		ok(not has_path(Linked.design_file_imports(Designs.get(did).doc)), "the reference editor imports " .. did)
	end
	ok(not has_path(F.library_export({ lid = klid }).text), "library export")
	ok(not has_path(F.library_diff({ did = fa.did, lid = klid, rev = 1, previews = false })), "review diff")
	for _, ev in events do
		ok(not has_path(ev.data), "event " .. ev.name)
	end
	for _, r in revs.a or {} do
		ok(not has_path(r.snap) and not has_path(r.note), `revision {r.lid} r{r.rev}`)
	end
	local tool = tools.design_libraries
	ok(tool ~= nil, "agent tool installed")
	local st = tool.run({ action = "status", did = fa.did })
	local named = false
	for _, l in st.linked do
		if l.lid == klid and l.file then
			named = l.file.name == "kit.zlib.json"
		end
	end
	ok(named, "agents see the file by name")
	ok(not has_path(st), "agent status has no path")
	-- the window keeps no grant in state: only { access = true } marks
	local ok_state, st2 = pcall(function()
		return LF.local_state(fa.did, klid)
	end)
	ok(ok_state and not has_path(st2), "window state has no path")
	-- a restart: grants are memory only
	LF.grants = {}
	ok(LF.file_of("/fx/stress/kit.zlib.json") == nil, "no grant survives a restart")
end)

test("a missing library's Instances keep their main from the snapshot; an unlinked one is missing and swaps (lane 13)", function()
	local okI, Info = pcall(function()
		return require("../engine/ext/p13_components")
	end)
	if not applied("p13", function() return Info end) or not okI or type(Info) ~= "table" or type(Info.info) ~= "function" then
		print("     (no lane 13 in this copy: skipped)")
		return
	end
	-- the same Design on a device whose registry never saw the library
	local copy = S.json.decode(S.json.encode(Designs.get(fa.did).doc))
	device = "c"
	S.use("c")
	local done_ok, why = pcall(function()
	local moved = Designs.create("File A elsewhere", copy)
	local d = Designs.get(moved.did)
	local prefix = d.doc.libraries[klid].prefix
	eq(status_lib(moved.did).missing, true, "library missing here")
	local sel = Info.info(d, { ids = { inst_a } }).sel
	eq(sel.kind, "instance", "still an Instance")
	ok(not sel.broken and not (sel.main and sel.main.missing), "main resolves from the kept snapshot")
	eq(sel.main.id, prefix .. ":btn", "the library's component")
	eq(sel.main.library, "Kit", "named by its library")
	ok(fill_of(moved.did, inst_a) ~= nil, "still draws")
	-- a local Component to swap to, then the library removed: the Instance's main is gone
	local draft = Edit.draft(d)
	local pill = Ops.run(draft, { { op = "insert", parent = "screen", node = { type = "frame", name = "Pill", reusable = true, width = 60, height = 20 } } })[1]
	draft:finish()
	Designs.commit(d, "Add Pill", "person", nil)
	F.library_unlink({ did = moved.did, lid = klid })
	d = Designs.get(moved.did)
	local gone = Info.info(d, { ids = { inst_a } }).sel
	ok(gone.broken == true and gone.main and gone.main.missing == true, "main reported missing after unlink")
	local seen = {}
	for _, c in gone.choices or {} do
		seen[c.id] = true
	end
	ok(seen[pill], "the local Component is a swap choice")
	-- recoverable: undo brings the library and its main back
	Designs.undo(d)
	d = Designs.get(moved.did)
	local back = Info.info(d, { ids = { inst_a } }).sel
	ok(not back.broken and back.main.id == prefix .. ":btn", "undo restores the main")
	-- or swap the broken Instance to the local Component (lane 13's op)
	Designs.redo(d)
	d = Designs.get(moved.did)
	local dr = Edit.draft(d)
	Ops.run(dr, { { op = "swap", id = inst_a, ref = pill } })
	dr:finish()
	Designs.commit(d, "Swap", "person", nil)
	local swapped = Info.info(Designs.get(moved.did), { ids = { inst_a } }).sel
	eq(swapped.main.id, pill, "swapped to Pill")
	ok(not swapped.broken, "no longer broken")
	end)
	device = "a"
	S.use("a")
	if not done_ok then
		error(why, 0)
	end
end)

test("built-in kits link as references", function()
	local st = F.libraries({ did = app.did })
	if #st.kits == 0 then
		print("     (no kits in this build: skipped)")
		return
	end
	local kit = st.kits[1]
	local fresh = Designs.create("Kit user", { version = "1.0", children = {} })
	local r = F.library_link({ did = fresh.did, lid = kit.lid })
	if r.needs then
		r = F.library_link({ did = fresh.did, lid = kit.lid, decisions = {} })
	end
	local d = Designs.get(fresh.did)
	ok(d.doc.libraries[kit.lid], "kit linked")
	eq(d.doc.libraries[kit.lid].rev, 1, "kit revision")
	local _, root = Linked.root_index(d.doc, kit.lid)
	ok(root and #root.children > 0, `kit components ({kit.name})`)
	eq(#Linked.local_roots(d.doc), 0, "no copy on the canvas")
end)


-- comp_nav stand-ins with lane 13's two shapes: before be14f1a3a go()
-- calls on_linked(main_id) only; from it, a per-source claim_linked list
-- and on_linked(main_id, origin) when a tab has none.
local function old_nav(): any
	local Nav: any = { on_linked = nil }
	function Nav.go(source: any, from: string, main: string, select: any): boolean
		if string.find(main, ":", 1, true) then
			if Nav.on_linked then
				Nav.on_linked(main)
			end
			return false
		end
		select({ main })
		return true
	end
	return Nav
end
local function new_nav(): any
	local Nav: any = { on_linked = nil }
	local claims = setmetatable({}, { __mode = "k" })
	function Nav.claim_linked(source: any, fn: any): () -> ()
		local list = claims[source] or {}
		claims[source] = list
		table.insert(list, fn)
		return function()
			local i = table.find(list, fn)
			if i then
				table.remove(list, i)
			end
		end
	end
	function Nav.go(source: any, from: string, main: string, select: any, api: any?): boolean
		if string.find(main, ":", 1, true) then
			local origin = { source = source, api = api, from = from }
			local list = claims[source]
			local fn = list and list[#list]
			if fn then
				fn(main, origin)
			elseif Nav.on_linked then
				Nav.on_linked(main, origin)
			end
			return false
		end
		select({ main })
		return true
	end
	return Nav
end

-- One shared source (init.luau keeps one per Design), two editors (two
-- Shell mounts, each with its own ext ctx and canvas api).
local function shared_tabs(Nav: any, label: string, origin: boolean, close_first: string)
	local LNav = require("../tab/library_nav")
	LNav.use(mock_ui)
	print(`     (comp_nav: {label}; closing {close_first} first)`)
	local opened = { A = 0, B = 0, C = 0, T = 0 }
	local S = { did = "dS", name = "Shared", doc_note = "kept" }
	local cA = { source = S, api = function() return "canvas A" end }
	local cB = { source = S, api = function() return "canvas B" end }
	local keyA, stopA = LNav.mount(S, function()
		opened.A += 1
	end, cA)
	LNav.claim(Nav)
	local keyB, stopB = LNav.mount(S, function()
		opened.B += 1
	end, cB)
	LNav.claim(Nav)
	ok(keyA ~= keyB, "one source, two editor keys")
	local vA, vB = LNav.editor(keyA), LNav.editor(keyB)
	eq(vA.did, "dS", "an editor view reads the shared source")
	eq(LNav.for_ctx(cA), vA, "a ctx finds its editor")
	-- the Tab before the Dialogs of one Shell: one editor, open_tab filled
	local kA2 = LNav.mount(S, nil, cA)
	eq(kA2, keyA, "mounting again with the same ctx reuses the editor")
	eq(LNav.count(S), 2, "two editors on the source")
	local sel = function() end
	local function go(ctx: any)
		if not origin then
			LNav.for_ctx(ctx) -- 13 without an origin: the editor used last
		end
		return Nav.go(S, "i1", "kit:button", sel, ctx.api)
	end
	-- Go to main from A after B was mounted (B is the newest claim)
	eq(go(cA), false, "a library main is not selected")
	eq(opened.A, 1, "Go to main from A opens A")
	eq(opened.B, 0, "not B")
	go(cB)
	eq(opened.B, 1, "and from B, B")
	go(cA)
	eq(opened.A, 2, "A after B")
	eq(opened.B, 1, "B not again")
	-- dialogs target their editor
	LNav.dialog_set(vB, { kind = "remove", n = 911, lib = { name = "Kit" } })
	eq(LNav.dialog_peek(vA), nil, "B's dialog is not shown in A")
	LNav.dialog_set(vA, { kind = "publish", n = 912, name = "A" })
	eq(LNav.dialog_peek(vB).n, 911, "nor A's in B")
	LNav.dialog_close_n(911)
	eq(LNav.dialog_peek(vB), nil, "B's closed by its number")
	eq(LNav.dialog_peek(vA).n, 912, "A's stays")
	-- a bare source (the canvas paste) goes to the editor used last
	LNav.show(vB, nil)
	LNav.dialog_set(S, { kind = "paste", n = 913 })
	eq(LNav.dialog_peek(vB).n, 913, "bare source: the editor used last")
	eq(LNav.dialog_peek(vA).n, 912, "A untouched")
	-- Libraries/Variables per editor
	LNav.view_set(vA, "variables")
	eq(LNav.view_get(vB), "libraries", "B keeps Libraries")
	eq(LNav.view_get(vA), "variables", "A shows Variables")
	-- focus: showing one editor opens only its panel
	local a0, b0 = opened.A, opened.B
	LNav.show(LNav.for_ctx(cB), "variables")
	eq(opened.B, b0 + 1, "B's panel")
	eq(opened.A, a0, "A's panel left alone")
	eq(LNav.view_get(vA), "variables", "A's view unchanged")
	-- close either tab: the other keeps its dialog, view and Go to main;
	-- the shared source and its document state stay
	local gone, kept = if close_first == "A" then stopA else stopB, if close_first == "A" then "B" else "A"
	local vk, ck = if kept == "A" then vA else vB, if kept == "A" then cA else cB
	local vg = if kept == "A" then vB else vA
	gone()
	gone()
	eq(rawget(S, "lib_closed"), nil, "the shared source stays open")
	eq(S.doc_note, "kept", "document state kept")
	eq(LNav.count(S), 1, "one editor left")
	eq(LNav.dialog_peek(vk) ~= nil, true, "the open editor keeps its dialog")
	eq(LNav.view_get(vk), "variables", "and its view")
	eq(LNav.find(vg), nil, "the closed editor is gone")
	for k in LNav.state():peek() do
		ok(k == LNav.key(vk), `no dialog left for a closed editor ({k})`)
	end
	local before = opened[kept]
	go(ck)
	eq(opened[kept], before + 1, `Go to main from {kept} after {close_first} closed`)
	local closed_before = opened[close_first]
	eq(LNav.show(vg, "libraries"), false, "a closed editor opens nothing")
	eq(opened[close_first], closed_before, "still nothing")
	-- a new tab on the same Design is a new editor
	local cC = { source = S, api = function() return "canvas C" end }
	local keyC, stopC = LNav.mount(S, function()
		opened.C += 1
	end, cC)
	ok(keyC ~= keyA and keyC ~= keyB, "a new key, never reused")
	go(cC)
	eq(opened.C, 1, "the new tab opens itself")
	-- no origin, no go, two editors: nothing rather than the wrong one
	local sum = opened.A + opened.B + opened.C
	Nav.on_linked("kit:button")
	eq(opened.A + opened.B + opened.C, sum, "ambiguous call opens nothing")
	-- 13 be14f1a3a on distinct sources
	local T = { did = "dT", name = "Other" }
	local cT = { source = T, api = function() return "canvas T" end }
	local _, stopT = LNav.mount(T, function()
		opened.T += 1
	end, cT)
	LNav.claim(Nav)
	if not origin then
		LNav.for_ctx(cT)
	end
	Nav.go(T, "i9", "kit:card", sel, cT.api)
	eq(opened.T, 1, "a distinct source opens its own editor")
	eq(opened.A + opened.B + opened.C, sum, "no other")
	-- the last editors close; the source is disposed
	stopC()
	if close_first == "A" then
		stopB()
	else
		stopA()
	end
	S.lib_closed = true
	stopT()
	T.lib_closed = true
	eq(LNav.count(), 0, "all closed")
	eq(Nav.go(S, "i1", "kit:button", sel, cA.api), false, "a late go")
	eq(opened.A + opened.B + opened.C + opened.T, sum + 1, "opens nothing")
end

test("two tabs on the exact same source: Go to main, dialogs, Libraries/Variables and focus stay per editor; closing either keeps the other", function()
	for _, first in { "B", "A" } do
		shared_tabs(old_nav(), "13 before be14f1a3a, main id only", false, first)
		shared_tabs(new_nav(), "13 be14f1a3a shape, claim_linked + origin.api", true, first)
	end
	local okN, Nav = pcall(function()
		return require("../tab/comp_nav")
	end)
	if okN and type(Nav) == "table" and type(Nav.claim_linked) == "function" then
		for _, first in { "B", "A" } do
			shared_tabs(Nav, "lane 13's comp_nav in this copy", true, first)
		end
		Nav.on_linked = nil
	elseif okN and type(Nav) == "table" and type(Nav.go) == "function" then
		shared_tabs(Nav, "lane 13's comp_nav in this copy (main id only)", false, "B")
		Nav.on_linked = nil
	end
end)

S.finish()
