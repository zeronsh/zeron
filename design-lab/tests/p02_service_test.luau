--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 02 pages through the real service modules (Designs, commit and undo,
-- engine/ext/p02_pages, the file format) on review_support's in-memory zeron.db.
-- Run by tests/p02_pages_test.py, which applies lanes 01 and 02 to a private
-- copy of the assembled plugin and puts it at ../build/design-lab.
local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Pages = require(ENGINE .. "doc_pages")
local PageState = require(ENGINE .. "page_state")
local P02 = require(ENGINE .. "ext/p02_pages")
local DesignFile = require(ENGINE .. SavedNames.KEY)

S.Designs = Designs
S.use("one")
-- review_support's fake db reads "col = ?" conditions only. The history
-- trims (seq > ?, seq <= ?, the size window) delete nothing in tests this
-- small, so they are skipped here.
local zdb = S.zeron.db
local db = {
	exec = function(sql, params)
		if string.find(sql, "seq [<>]") then
			return { await = function() return {} end }
		end
		return zdb.exec(sql, params)
	end,
	-- (and it ignores ORDER BY: the latest / next undo step is picked here)
	query = function(sql, params)
		local dir = string.match(sql, "ORDER BY seq (%u+) LIMIT 1")
		if not dir then
			return zdb.query(sql, params)
		end
		local all = zdb.query((string.gsub(sql, " LIMIT 1", "")), params):await()
		table.sort(all, function(x, y)
			if dir == "DESC" then return x.seq > y.seq end
			return x.seq < y.seq
		end)
		return { await = function() return { all[1] } end }
	end,
}
local zeron = setmetatable({ db = db }, { __index = S.zeron })
Designs.init(zeron)

-- the service's env, as service.luau hands it to engine extensions
local served, emitted, changed, tools = {}, {}, {}, {}
local env = {
	zeron = setmetatable({ tool = function(t) tools[t.name] = t.run end }, { __index = zeron }),
	serve = function(name, fn) served[name] = fn end,
	emit = function(name, data) table.insert(emitted, { name = name, data = data }) end,
	held = function(did) return Designs.get(did) end,
	exclusive = function(_did, fn, ...) return fn(...) end,
	tell_changed = function(d, c, by, label) table.insert(changed, { did = d.did, c = c, by = by, label = label }) end,
}
P02.install(env)

local function call(name, args)
	return served[name](args)
end

local function screen(id, name, extra)
	local n = { id = id, type = "frame", name = name, width = 100, height = 80, x = 0, y = 0, children = {
		{ id = id .. "t", type = "text", content = name .. " title" },
	} }
	for k, v in (extra or {}) do n[k] = v end
	return n
end

local function fresh()
	local doc = { version = "1.0", children = { screen("home", "Home"), screen("about", "About"),
		{ id = "btn", type = "frame", reusable = true, name = "Button", children = { { id = "btnl", type = "text", content = "Go" } } } } }
	table.insert(doc.children[1].children, { id = "use", type = "instance", ref = "btn" })
	doc.children[1].interactions = { { trigger = "click", actions = { { action = "navigate", to = "about" } } } }
	return Designs.create("Pages test", doc)
end

S.test("services and tools are installed", function()
	for _, n in { "pages", "page", "page_view", "find", "locate", "reveal" } do
		S.ok(served[n], "serve " .. n)
	end
	S.ok(tools.design_pages and tools.design_search, "tools")
end)

S.test("legacy design lists one implicit page and stays unpaged", function()
	local d = fresh()
	local r = call("pages", { did = d.did })
	S.eq(#r.pages, 1); S.eq(r.pages[1].name, "Page 1"); S.eq(r.pages[1].count, 3); S.eq(r.current, "page")
	S.eq(d.doc.pages, nil)
	S.eq(P02.fields(d).page_of, nil, "no page_of without pages")
end)

S.test("add, rename, move, assign, duplicate, delete: one undo step each", function()
	local d = fresh()
	local v0 = d.version
	local a = call("page", { did = d.did, action = "add", name = "Components" })
	S.eq(a.page.name, "Components"); S.eq(#a.pages, 2); S.eq(d.version, v0 + 1)
	S.eq(changed[#changed].label, "Add page")
	S.eq(emitted[#emitted].name, "pages")
	local comp = a.page.id
	call("page", { did = d.did, action = "rename", id = "components", name = "Library" })
	S.eq(Pages.get(d.doc, comp).name, "Library")
	call("page", { did = d.did, action = "assign", ids = { "btn" }, page = "Library" })
	S.eq(Pages.page_of(d.doc, "btnl"), comp)
	S.eq(#Pages.refs(d.doc), 1, "instance ref crosses pages")
	call("page", { did = d.did, action = "move", id = comp, to = 1 })
	S.eq(Pages.list(d.doc)[1].id, comp)
	local dup = call("page", { did = d.did, action = "duplicate", id = 2 })
	S.eq(#dup.ids, 2); S.eq(#d.doc.children, 5)
	S.eq(dup.page.name, "Page 1 copy")
	-- the copy's Home links to the copy's About, and still uses the Library button
	local copyHome = d.doc.children[4]
	S.eq(copyHome.interactions[1].actions[1].to, d.doc.children[5].id)
	S.eq(copyHome.children[2].ref, "btn")
	local del = call("page", { did = d.did, action = "delete", id = dup.page.id })
	S.eq(#del.removed, 2); S.eq(#d.doc.children, 3)
	-- undo all the way back, redo forward
	for _ = 1, 6 do S.ok(Designs.undo(d), "undo") end
	S.eq(d.doc.pages, nil, "back to no pages")
	S.eq(d.doc.children[3].page, nil)
	for _ = 1, 6 do S.ok(Designs.redo(d), "redo") end
	S.eq(#Pages.list(d.doc), 2); S.eq(#d.doc.children, 3)
	S.eq(Pages.page_of(d.doc, "btn"), comp)
end)

S.test("bad page edits fail cleanly and roll back", function()
	local d = fresh()
	call("page", { did = d.did, action = "add" })
	local before = d.version
	S.raises(function() call("page", { did = d.did, action = "rename", id = "nope", name = "x" }) end, "bad_params: no page")
	S.raises(function() call("page", { did = d.did, action = "assign", ids = { "homet" }, page = 2 }) end, "top%-level")
	S.raises(function() call("page", { did = d.did, action = "fly" }) end, "action is")
	S.eq(d.version, before)
	local stale = call("page", { did = d.did, action = "add", expectedVersion = before - 1 })
	S.ok(stale.error, "expectedVersion")
	-- delete down to one page, then the last refuses
	call("page", { did = d.did, action = "delete", id = 2 })
	S.raises(function() call("page", { did = d.did, action = "delete", id = 1 }) end, "at least one page")
end)

S.test("new roots land on the window's current page", function()
	local d = fresh()
	local p2 = call("page", { did = d.did, action = "add", name = "Two" }).page.id
	call("page_view", { did = d.did, page = p2, for_page = "page", camera = { x = 1, y = 2, zoom = 0.5 }, selection = { "home" } })
	S.eq(PageState.current[d.did], p2)
	table.insert(d.doc.children, screen("fresh", "Fresh"))
	Designs.commit(d, "Insert", "agent", nil)
	S.eq(Pages.page_of(d.doc, "fresh"), p2)
	S.eq(Pages.page_of(d.doc, "home"), Pages.first(d.doc), "old roots stay")
	-- the view state survives in kv, per page
	PageState.current[d.did] = nil
	local v = call("page_view", { did = d.did })
	S.eq(v.current, p2)
	S.eq(v.views.page.camera.zoom, 0.5); S.eq(v.views.page.selection[1], "home")
	-- deleting the current page falls back to the first
	call("page", { did = d.did, action = "delete", id = p2 })
	S.eq(P02.current(d), Pages.first(d.doc))
end)

S.test("scene fields and page roots", function()
	local d = fresh()
	local p2 = call("page", { did = d.did, action = "add", name = "Two" }).page.id
	call("page", { did = d.did, action = "assign", ids = { "about" }, page = p2 })
	local r = P02.scene(function() return { did = d.did, roots = {} } end, { did = d.did, page = p2 })
	S.eq(r.page, p2); S.eq(r.page_of.about, p2); S.eq(#r.pages, 2)
	local ids = P02.page_ids(d, { "home", "about", "btn" }, p2)
	S.eq(#ids, 1); S.eq(ids[1], "about")
	local t = P02.tree(d, { nodes = {} })
	S.eq(t.page_of.home, Pages.first(d.doc))
end)

S.test("the layer tree names the window's page, read back after a restart", function()
	local d = fresh()
	local p2 = call("page", { did = d.did, action = "add", name = "Boards" }).page.id
	call("page", { did = d.did, action = "move", id = p2, to = 1 })
	S.eq(Pages.first(d.doc), p2, "Boards is listed first")
	call("page_view", { did = d.did, page = "page", for_page = p2, camera = { x = 5, y = 6, zoom = 1 } })
	PageState.current[d.did] = nil -- the engine restarted: only kv knows the page
	S.eq(P02.tree(d, { nodes = {} }).page, "page", "the shown page, not the first one")
	local r = P02.scene(function() return { did = d.did, roots = {} } end, { did = d.did, page_current = true })
	S.eq(r.page, "page")
end)

S.test("find: names, text, ids, types, page scope, uncapped total", function()
	local d = fresh()
	local p2 = call("page", { did = d.did, action = "add", name = "Two" }).page.id
	call("page", { did = d.did, action = "assign", ids = { "about" }, page = p2 })
	local all = call("find", { did = d.did, query = "title" })
	S.eq(all.total, 2)
	S.eq(all.hits[1].ref, `design:{d.did}/{Pages.first(d.doc)}/homet`)
	PageState.current[d.did] = p2
	S.eq(call("find", { did = d.did, query = "title", scope = "page" }).total, 1)
	S.eq(call("find", { did = d.did, query = "#btnl" }).hits[1].id, "btnl")
	S.eq(call("find", { did = d.did, query = "type:instance" }).hits[1].id, "use")
	S.eq(call("find", { did = d.did, query = "", types = "text" }).total, 3)
	local loc = call("locate", { ref = all.hits[1].ref })
	S.eq(loc.id, "homet"); S.eq(loc.root, "home"); S.eq(loc.page_name, "Page 1")
	local rev = call("reveal", { did = d.did, id = "abouth" == "" and "x" or "aboutt" })
	S.eq(rev.page, p2)
	S.eq(emitted[#emitted].name, "page_reveal"); S.eq(emitted[#emitted].data.id, "aboutt")
	S.raises(function() call("locate", { did = d.did, id = "nope" }) end, "not_found")
end)

S.test("agent tools: design_pages and design_search", function()
	local d = fresh()
	local add = tools.design_pages({ did = d.did, action = "add", name = "Agent page" }, { chat = "c1" })
	S.eq(add.page.name, "Agent page")
	S.eq(changed[#changed].by, "agent")
	local list = tools.design_pages({ did = d.did }, { chat = "c1" })
	S.eq(#list.pages, 2); S.eq(#list.crossPageRefs, 0)
	local sw = tools.design_pages({ did = d.did, action = "switch", id = "Agent page" }, { chat = "c1" })
	S.eq(sw.current, add.page.id)
	S.eq(emitted[#emitted].name, "page_view"); S.eq(emitted[#emitted].data.chat, "c1")
	local bad = tools.design_pages({ did = d.did, action = "delete", id = "missing" }, { chat = "c1" })
	S.ok(bad.error and string.find(bad.error, "no page"), "tool error text")
	local s = tools.design_search({ did = d.did, query = "button" }, { chat = "c1" })
	S.eq(s.hits[1].id, "btn")
	local viaRef = tools.design_search({ query = s.hits[1].ref }, { chat = "c1" })
	S.eq(viaRef.hits[1].id, "btn"); S.eq(viaRef.did, d.did)
	S.ok(tools.design_search({ did = "nope", query = "x" }).error)
	S.ok(tools.design_search({ did = d.did }).error, "needs a query")
end)

S.test("agent env: Pages(), MoveToPage, AddPage, PageOf, PageRef", function()
	local d = fresh()
	local Edit = require(ENGINE .. "edit")
	local draft = Edit.draft(d)
	local envx = {}
	P02.agent_env(envx, function(_op, f) return f end, draft)
	local id = envx.AddPage("Icons")
	envx.MoveToPage({ "about" }, "Icons")
	envx.RenamePage(id, "Glyphs")
	local list = envx.Pages()
	S.eq(#list, 2); S.eq(list[1].isActive, true); S.eq(list[2].name, "Glyphs"); S.eq(list[2].count, 1)
	S.eq(envx.PageOf("aboutt"), id)
	S.eq(envx.PageRef("aboutt"), `design:{d.did}/{id}/aboutt`)
	S.raises(function() envx.MoveToPage("about", "nowhere") end, "no page")
	Designs.commit(d, "Snippet", "agent", nil)
	S.ok(Designs.undo(d))
	S.eq(d.doc.pages, nil, "the snippet's page edits are one undo step")
end)

S.test("headless agent: the page last shown is read before the snippet runs", function()
	local d = fresh()
	local p2 = call("page", { did = d.did, action = "add", name = "Two" }).page.id
	call("page_view", { did = d.did, page = p2 })
	-- a service restart: memory gone, kv kept; no window opens the design
	PageState.current[d.did] = nil
	local Edit = require(ENGINE .. "edit")
	local draft = Edit.draft(d)
	local envx = {}
	-- (kv is read here, when the env is built, never inside zeron.eval)
	local kv_get = Designs.kv_get
	local in_eval = false
	Designs.kv_get = function(...)
		S.ok(not in_eval, "no kv read inside the snippet")
		return kv_get(...)
	end
	P02.agent_env(envx, function(_op, f) return f end, draft)
	in_eval = true
	local list = envx.Pages()
	in_eval = false
	Designs.kv_get = kv_get
	S.eq(list[2].id, p2); S.eq(list[2].isActive, true); S.eq(list[1].isActive, false)
	-- and the snippet's new top-level layer lands on that page
	table.insert(d.doc.children, screen("late", "Late"))
	Designs.commit(d, "Snippet", "agent", nil)
	S.eq(Pages.page_of(d.doc, "late"), p2)
end)

S.test("components_doc: every Component on any page, with pages and instance counts", function()
	local d = fresh()
	local p2 = call("page", { did = d.did, action = "add", name = "Kit" }).page.id
	call("page", { did = d.did, action = "assign", ids = { "btn" }, page = p2 })
	-- a nested Component inside a Screen on page 1, and a linked library root
	table.insert(d.doc.children[1].children, { id = "chip", type = "frame", reusable = true, name = "Chip", width = 40, height = 20 })
	table.insert(d.doc.children, { id = "lib~ui", type = "frame", name = "Library UI", linked = { lid = "L1", rev = 1 },
		children = { { id = "ui:card", type = "frame", reusable = true, name = "Card" } } })
	table.insert(d.doc.children[2].children, { id = "use2", type = "instance", ref = "btn" })
	Designs.commit(d, "Insert", "person", nil)
	PageState.current[d.did] = Pages.first(d.doc)
	local r = call("components_doc", { did = d.did })
	S.eq(r.total, 3); S.eq(#r.components, 3)
	local by = {}
	for _, c in r.components do by[c.id] = c end
	S.eq(by.btn.page, p2); S.eq(by.btn.page_name, "Kit"); S.eq(by.btn.instances, 2); S.eq(by.btn.root, "btn")
	S.eq(by.btn.ref, `design:{d.did}/{p2}/btn`)
	S.eq(by.chip.page, Pages.first(d.doc)); S.eq(by.chip.root, "home"); S.eq(by.chip.parent, "home"); S.eq(by.chip.w, 40)
	S.eq(by["ui:card"].linked, true); S.eq(by["ui:card"].page, nil)
	S.eq(by["ui:card"].ref, `design:{d.did}/*/ui:card`)
	-- not narrowed by the window's page: the current page is page 1, btn is on Kit
	S.eq(r.current, Pages.first(d.doc))
	S.eq(#call("components_doc", { did = d.did, page = "Kit" }).components, 1)
	S.eq(#call("components_doc", { did = d.did, query = "car" }).components, 1)
	S.eq(#call("components_doc", { did = d.did, linked = false }).components, 2)
	S.raises(function() call("components_doc", { did = d.did, page = "nope" }) end, "no page")
end)

S.test("overlap lint: same-page overlaps only; cross-page and library roots never", function()
	local Agent = require(ENGINE .. "agent")
	local d = Designs.create("Overlaps", { version = "1.0", children = {
		{ id = "a1", type = "frame", name = "A one", x = 0, y = 0, width = 100, height = 80 },
		{ id = "a2", type = "frame", name = "A two", x = 50, y = 40, width = 100, height = 80 },
		{ id = "b1", type = "frame", name = "B one", x = 0, y = 0, width = 100, height = 80 },
		{ id = "lib~k", type = "frame", name = "Library K", x = 0, y = 0, width = 100, height = 80, enabled = false, locked = true,
			linked = { lid = "K", rev = 1 }, children = {} },
	} })
	-- unpaged: every frame shares the one page, so b1 overlaps a1 and a2
	local w = Agent.overlaps(d, { b1 = 1 })
	S.ok(w and string.find(w.message, "(a1)", 1, true), "one page: b1 overlaps a1")
	local p2 = call("page", { did = d.did, action = "add", name = "Two" }).page.id
	call("page", { did = d.did, action = "assign", ids = { "b1" }, page = p2 })
	-- b1 sits exactly where a1 is, on another page: no warning
	S.eq(Agent.overlaps(d, { b1 = d.version }), nil, "frames on different pages never overlap")
	-- a1 and a2 on page 1 still do, and the hidden library root is never named
	local w2 = Agent.overlaps(d, { a1 = d.version, a2 = d.version })
	S.ok(w2, "a real overlap on one page is still reported")
	S.ok(string.find(w2.message, "1 top-level frames", 1, true), w2 and w2.message)
	S.eq(string.find(w2.message, "b1", 1, true), nil); S.eq(string.find(w2.message, "lib~k", 1, true), nil)
	-- a frame moved onto page 2 next to b1 overlaps it there
	table.insert(d.doc.children, { id = "b2", type = "frame", name = "B two", x = 20, y = 20, width = 50, height = 50, page = p2 })
	Designs.commit(d, "Insert", "agent", nil)
	local w3 = Agent.overlaps(d, { b2 = d.version })
	S.ok(w3 and string.find(w3.message, "(b1)", 1, true) and not string.find(w3.message, "(a1)", 1, true), w3 and w3.message)
end)

S.test("FindEmptySpace looks for room on one page", function()
	local Edit = require(ENGINE .. "edit")
	local d = Designs.create("Room", { version = "1.0", children = {
		{ id = "h", type = "frame", name = "Home", x = 0, y = 0, width = 100, height = 80 },
		{ id = "o", type = "frame", name = "Other", x = 200, y = 0, width = 100, height = 80 },
	} })
	-- one page: right of Home is taken by Other
	S.eq(Edit.draft(d):empty_space({ from = "h", width = 100, height = 80 }).x, 400)
	local p2 = call("page", { did = d.did, action = "add", name = "Two" }).page.id
	call("page", { did = d.did, action = "assign", ids = { "o" }, page = p2 })
	S.eq(Edit.draft(d):empty_space({ from = "h", width = 100, height = 80 }).x, 200, "Other is on another page")
	-- no `from`: the window's page; page 2 holds only Other
	PageState.current[d.did] = p2
	S.eq(Edit.draft(d):empty_space({ width = 100, height = 80 }).x, 400, "right of page 2's roots")
	PageState.current[d.did] = Pages.first(d.doc)
	S.eq(Edit.draft(d):empty_space({ width = 100, height = 80 }).x, 200, "right of page 1's roots")
end)

S.test("the file format pages: import, edit in the Lab, export", function()
	local file_fields = { version = "2.26", children = {
		{ type = "page", id = "P-1", name = "Cover", notes = "kept", children = { { type = "frame", id = "c1", name = "Cover art", width = 10, height = 10 } } },
		{ type = "page", id = "lib", name = "Library", children = { { type = "frame", id = "k1", name = "Kit", reusable = true, width = 10, height = 10 } } },
		{ type = "page", id = "bad id!", name = "Odd", children = { { type = "ref", id = "r1", ref = "k1" } } },
	} }
	local design = DesignFile.fromDesignFile(file_fields)
	S.eq(#design.pages, 3)
	S.eq(design.pages[1].id, "P-1"); S.eq(design.pages[3].name, "Odd")
	S.ok(Pages.valid_id(design.pages[3].id), "sanitized id")
	S.eq(Pages.page_of(design, "r1"), design.pages[3].id)
	local d = Designs.create("From the file format", design)
	call("page", { did = d.did, action = "rename", id = "lib", name = "Components" })
	call("page", { did = d.did, action = "move", id = "lib", to = 1 })
	local np = call("page", { did = d.did, action = "add", name = "New" }).page.id
	table.insert(d.doc.children, { id = "n1", type = "frame", name = "Added", width = 5, height = 5, page = np })
	Designs.commit(d, "Insert", "person", nil)
	local out = DesignFile.toDesignFile(S.json.decode(S.json.encode(d.doc)))
	S.eq(#out.children, 4)
	S.eq(out.children[1].id, "lib"); S.eq(out.children[1].name, "Components")
	S.eq(out.children[2].id, "P-1"); S.eq(out.children[2].notes, "kept", "extra page keys kept")
	S.eq(out.children[3].id, "bad id!", "original the file format id restored")
	S.eq(out.children[3].children[1].id, "r1")
	S.eq(out.children[4].name, "New"); S.eq(out.children[4].children[1].id, "n1")
	for _, pg in out.children do
		S.eq(pg.lab, nil, "no Lab keys leak")
		for _, r in pg.children do S.eq(r.page, nil, "no page key on the file format nodes") end
	end
	local back = DesignFile.fromDesignFile(out)
	S.eq(#back.pages, 4); S.eq(back.pages[1].name, "Components")
end)

S.test("the file format: a classic document with Lab pages exports as pages; single page stays implicit", function()
	local single = DesignFile.fromDesignFile({ version = "2.26", children = { { type = "frame", id = "a", width = 1, height = 1 } } })
	S.eq(single.pages, nil)
	local d = Designs.create("Classic", single)
	call("page", { did = d.did, action = "add", name = "Second" })
	local out = DesignFile.toDesignFile(S.json.decode(S.json.encode(d.doc)))
	S.eq(out.children[1].type, "page"); S.eq(#out.children, 2); S.eq(out.children[2].name, "Second")
end)

S.test("linked library roots are skipped by the file format pages", function()
	local d = fresh()
	table.insert(d.doc.children, { id = "lib~ui", type = "frame", name = "Library UI", enabled = false, linked = { lid = "L", rev = 1 },
		children = { { id = "ui:b", type = "frame", reusable = true } } })
	Designs.commit(d, "Link", "person", nil)
	call("page", { did = d.did, action = "add", name = "Two" })
	S.eq(d.doc.children[4].page, nil)
	local out = DesignFile.toDesignFile(S.json.decode(S.json.encode(d.doc)))
	for _, pg in out.children do
		for _, r in pg.children do S.ok(r.id ~= "lib~ui", "linked root not written") end
	end
end)

S.finish()
