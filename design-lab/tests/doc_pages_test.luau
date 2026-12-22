-- luau design-lab/tests/doc_pages_test.luau  (lane 02: pages, search, refs)
local Pages = require("../overlay/engine/doc_pages")

local passed, failed = 0, 0
local function test(name, fn)
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function raises(fn, pat)
	local ok, err = pcall(fn)
	assert(not ok, "expected an error")
	assert(string.find(tostring(err), pat, 1, true), "error was: " .. tostring(err))
end

local function sample()
	return {
		version = "1.0",
		children = {
			{ id = "home", type = "frame", name = "Home", children = {
				{ id = "t1", type = "text", content = "Price list" },
				{ id = "btn", type = "instance", ref = "cbtn", interactions = { { trigger = "click", actions = { { action = "navigate", to = "about" } } } } },
				{ id = "r1", type = "rectangle" },
			} },
			{ id = "cbtn", type = "frame", reusable = true, name = "Button", children = { { id = "cbl", type = "text", content = "Buy" } } },
			{ id = "about", type = "frame", name = "About" },
		},
	}
end

test("legacy doc has one implicit page", function()
	local d = sample()
	local l = Pages.list(d)
	eq(#l, 1); eq(l[1].id, "page"); eq(l[1].name, "Page 1")
	eq(#Pages.roots_of(d, "page"), 3)
	eq(d.pages, nil, "list must not write")
end)

test("ensure materializes and assigns", function()
	local d = sample()
	Pages.ensure(d)
	eq(#d.pages, 1)
	for _, n in d.children do eq(n.page, "page") end
end)

test("ensure avoids page id colliding with node id", function()
	local d = { children = { { id = "page", type = "frame" } } }
	Pages.ensure(d)
	assert(d.pages[1].id ~= "page", "collides")
	eq(d.children[1].page, d.pages[1].id)
end)

test("add rename move delete", function()
	local d = sample()
	local p2 = Pages.add(d, "Components")
	eq(#d.pages, 2); eq(p2.name, "Components")
	local p3 = Pages.add(d, nil, 1)
	eq(d.pages[1].id, p3.id); eq(p3.name, "Page 3")
	Pages.rename(d, p3.id, "  Cover\n ")
	eq(d.pages[1].name, "Cover")
	Pages.move(d, p3.id, 3)
	eq(d.pages[3].id, p3.id)
	Pages.assign(d, { "cbtn" }, p2.id)
	eq(Pages.page_of(d, "cbl"), p2.id)
	eq(Pages.page_of(d, "t1"), "page")
	local gone = Pages.delete(d, p2.id)
	eq(#gone, 1); eq(gone[1], "cbtn"); eq(#d.children, 2); eq(#d.pages, 2)
	raises(function() Pages.rename(d, "nope", "x") end, "no page")
	raises(function() Pages.rename(d, p3.id, "   ") end, "nonempty")
	raises(function() Pages.assign(d, { "t1" }, p3.id) end, "not a top-level")
	Pages.delete(d, p3.id)
	raises(function() Pages.delete(d, d.pages[1].id) end, "at least one page")
end)

test("unique default names", function()
	local d = sample()
	Pages.ensure(d)
	local a = Pages.add(d)
	local b = Pages.add(d)
	assert(a.name ~= b.name, "names differ")
	assert(a.id ~= b.id, "ids differ")
end)

test("normalize fixes bad ids and orphans", function()
	local d = { pages = { { id = "x y", name = "" }, { id = "home", name = "Dup of node" }, { id = "ok", name = "OK" }, { id = "ok", name = "Again" }, 7 },
		children = { { id = "home", type = "frame", page = "zzz" }, { id = "b", type = "frame", page = "ok" } } }
	Pages.normalize(d)
	local seen = {}
	for _, p in d.pages do
		assert(Pages.valid_id(p.id), "valid " .. tostring(p.id))
		assert(not seen[p.id], "dup " .. p.id)
		assert(p.id ~= "home", "page id equals node id")
		seen[p.id] = true
	end
	eq(#d.pages, 4)
	eq(d.children[1].page, d.pages[1].id)
	eq(d.children[2].page, "ok")
end)

test("normalize makes pages from roots' page keys", function()
	local d = { children = { { id = "a", page = "p9" }, { id = "b", page = "p8" }, { id = "c" } } }
	Pages.normalize(d)
	eq(#d.pages, 2); eq(d.pages[1].id, "p9"); eq(d.children[3].page, "p9")
end)

test("get by id, name, index", function()
	local d = sample()
	local p = Pages.add(d, "Icons")
	eq(Pages.get(d, p.id).id, p.id)
	eq(Pages.get(d, "icons").id, p.id)
	eq(Pages.get(d, 2).id, p.id)
	eq(Pages.get(d, "2").id, p.id)
	eq(Pages.get(d, "nope"), nil)
end)

test("locate gives path", function()
	local d = sample()
	local l = Pages.locate(d, "cbl")
	eq(l.root, "cbtn"); eq(#l.path, 2); eq(l.path[2], "cbl"); eq(l.depth, 1)
	eq(Pages.locate(d, "missing"), nil)
end)

test("duplicate remaps refs, links and flows", function()
	local d = sample()
	d.flows = { { name = "Main", start = "home" } }
	Pages.ensure(d)
	local n = 0
	local entry, made = Pages.duplicate(d, d.pages[1].id, function(old) n += 1 return old .. "_c" end)
	eq(#d.pages, 2); eq(d.pages[2].id, entry.id); eq(entry.name, "Page 1 copy")
	eq(#made, 3); eq(#d.children, 6)
	local copyHome = d.children[4]
	eq(copyHome.id, "home_c"); eq(copyHome.page, entry.id)
	eq(copyHome.children[2].ref, "cbtn_c")
	eq(copyHome.children[2].interactions[1].actions[1].to, "about_c")
	eq(d.children[1].children[2].ref, "cbtn", "original untouched")
	eq(#d.flows, 2); eq(d.flows[2].start, "home_c")
	eq(#Pages.refs(d), 0, "copy is self-contained")
end)

test("duplicate remaps override keys", function()
	local d = { children = {
		{ id = "c", type = "frame", reusable = true, children = { { id = "in", type = "text" } } },
		{ id = "i", type = "instance", ref = "c", descendants = { ["in"] = { content = "Hi" }, ["in/deep"] = { x = 1 } } },
	} }
	Pages.ensure(d)
	Pages.duplicate(d, d.pages[1].id, function(old) return "n" .. old end)
	local inst = d.children[4]
	eq(inst.ref, "nc")
	eq(inst.descendants["nin"].content, "Hi")
	assert(inst.descendants["nin/deep"], "path key remapped")
end)

test("cross-page refs", function()
	local d = sample()
	local comps = Pages.add(d, "Components")
	local p2 = Pages.add(d, "About")
	Pages.assign(d, { "cbtn" }, comps.id)
	Pages.assign(d, { "about" }, p2.id)
	local refs = Pages.refs(d)
	eq(#refs, 2)
	local kinds = {}
	for _, r in refs do kinds[r.kind] = r end
	eq(kinds.instance.to, "cbtn"); eq(kinds.instance.to_page, comps.id); eq(kinds.instance.from_page, "page")
	eq(kinds.link.to, "about"); eq(kinds.link.to_page, p2.id)
	eq(#Pages.refs(d, comps.id), 0)
end)

test("refs round trip", function()
	local r = Pages.ref("dabc123", "p2", "node-1")
	eq(r, "design:dabc123/p2/node-1")
	local x = Pages.parse_ref(r)
	eq(x.did, "dabc123"); eq(x.page, "p2"); eq(x.id, "node-1")
	eq(Pages.parse_ref("design:d1").did, "d1")
	eq(Pages.parse_ref("nope"), nil)
	eq(Pages.parse_ref("design:a/b/c/d"), nil)
	eq(Pages.parse_ref("design:a b"), nil)
end)

local function big()
	local d = sample()
	local p2 = Pages.add(d, "Second")
	table.insert(d.children, { id = "s1", type = "frame", name = "Price plans", page = p2.id, children = {
		{ id = "s1t", type = "text", content = "Price per seat" },
		{ id = "s1r", type = "rectangle" },
	} })
	return d, p2
end

test("search names and text, ranked", function()
	local d = big()
	local r = Pages.search(d, "price", { did = "dX" })
	eq(r.total, 3)
	eq(r.hits[1].id, "s1", "name prefix beats text")
	eq(r.hits[1].match, "name")
	eq(r.hits[2].id, "t1"); eq(r.hits[2].match, "text"); eq(r.hits[2].page, "page")
	eq(r.hits[3].page_name, "Second")
	eq(r.hits[1].ref, "design:dX/" .. r.hits[1].page .. "/s1")
end)

test("search scope page vs document", function()
	local d, p2 = big()
	eq(Pages.search(d, "price", { scope = "page", page = p2.id }).total, 2)
	eq(Pages.search(d, "price", { scope = "page", page = "page" }).total, 1)
	eq(Pages.search(d, "price in:page", { page = p2.id }).total, 2)
	eq(Pages.search(d, "price page:second").total, 2)
	local bad = Pages.search(d, "price page:missing")
	eq(bad.total, 0); assert(bad.error)
end)

test("search by id and unnamed type", function()
	local d = big()
	local r = Pages.search(d, "#s1r")
	eq(r.total, 1); eq(r.hits[1].id, "s1r"); eq(r.hits[1].match, "id"); eq(r.hits[1].label, "Rectangle"); eq(r.hits[1].name, nil)
	eq(Pages.search(d, "s1r").hits[1].match, "id")
	eq(Pages.search(d, "id:t1").hits[1].id, "t1")
	local t = Pages.search(d, "type:rectangle")
	eq(t.total, 2); eq(t.hits[1].match, "type")
	eq(Pages.search(d, "rectangle").total, 2, "unnamed matches by type label")
	eq(Pages.search(d, "type:text price").total, 2)
	eq(Pages.search(d, "", { types = { "text" } }).total, 3)
	eq(Pages.search(d, "design:dX/p2/s1t").hits[1].id, "s1t")
end)

test("search limit and offset, no hard cap", function()
	local d = { children = {} }
	local kids = {}
	for i = 1, 650 do table.insert(kids, { id = "n" .. i, type = "text", content = "row " .. i }) end
	d.children[1] = { id = "root", type = "frame", name = "List", children = kids }
	local r = Pages.search(d, "row", { limit = 200 })
	eq(r.total, 650); eq(#r.hits, 200); eq(r.truncated, true)
	local r2 = Pages.search(d, "row", { limit = 9999, offset = 600 })
	eq(#r2.hits, 50); eq(r2.truncated, false)
	eq(Pages.search(d, "  ").total, 0)
end)

test("parent context on hits", function()
	local d = big()
	local r = Pages.search(d, "#s1t")
	eq(r.hits[1].p, "s1")
	eq(r.hits[1].root, "s1")
end)

local function with_library()
	local d = sample()
	table.insert(d.children, 1, { id = "lib~ui", type = "frame", name = "Library · UI", enabled = false, locked = true,
		linked = { lid = "L1", rev = 3 }, children = { { id = "ui:button", type = "frame", reusable = true, name = "Lib button",
			children = { { id = "ui:label", type = "text", content = "Go" } } } } })
	table.insert(d.children[2].children, { id = "libinst", type = "instance", ref = "ui:button" })
	return d
end

test("linked roots stay document-wide", function()
	local d = with_library()
	Pages.ensure(d)
	eq(d.children[1].page, nil, "no page on linked root")
	eq(Pages.root_pages(d)["lib~ui"], nil)
	eq(#Pages.roots_of(d, d.pages[1].id), 3)
	eq(Pages.counts(d)[d.pages[1].id], 3)
	local l = Pages.locate(d, "ui:label")
	eq(l.root, "lib~ui"); eq(l.page, nil); eq(l.linked, true)
	raises(function() Pages.assign(d, { "lib~ui" }, d.pages[1].id) end, "linked library")
	d.children[1].page = d.pages[1].id
	Pages.normalize(d)
	eq(d.children[1].page, nil, "normalize clears a page on linked root")
end)

test("delete first page keeps linked root (regression)", function()
	local d = with_library()
	Pages.ensure(d)
	local first = d.pages[1].id
	local second = Pages.add(d, "Two")
	local gone = Pages.delete(d, first)
	eq(#gone, 3)
	eq(#d.children, 1); eq(d.children[1].id, "lib~ui"); eq(d.children[1].page, nil)
	eq(d.pages[1].id, second.id)
	eq(#Pages.roots_of(d, second.id), 0)
	Pages.normalize(d)
	eq(d.children[1].page, nil)
end)

test("duplicate skips linked roots and keeps library refs", function()
	local d = with_library()
	Pages.ensure(d)
	local entry, made = Pages.duplicate(d, d.pages[1].id, function(old) return old .. "_c" end)
	eq(#made, 3)
	for _, n in d.children do assert(n.id ~= "lib~ui_c", "linked root copied") end
	local copyHome
	for _, n in d.children do if n.id == "home_c" then copyHome = n end end
	eq(copyHome.children[4].ref, "ui:button", "library ref untouched")
	eq(copyHome.page, entry.id)
end)

test("namespaced ids: refs, search, filters", function()
	local d = with_library()
	Pages.ensure(d)
	local r = Pages.search(d, "ui:button", { did = "dX" })
	eq(r.hits[1].id, "ui:button"); eq(r.hits[1].match, "id"); eq(r.hits[1].page, nil); eq(r.hits[1].linked, true)
	eq(r.hits[1].ref, "design:dX/*/ui:button")
	local x = Pages.parse_ref(r.hits[1].ref)
	eq(x.page, nil); eq(x.id, "ui:button")
	eq(Pages.parse_ref("design:dX/p1/lib~ui").id, "lib~ui")
	eq(Pages.search(d, r.hits[1].ref).hits[1].id, "ui:button")
	eq(Pages.search(d, "#lib~ui").hits[1].id, "lib~ui")
	eq(Pages.search(d, "go", { scope = "page", page = d.pages[1].id }).total, 0, "page scope skips library")
	eq(Pages.search(d, "go").total, 1)
	eq(Pages.search(d, "go", { linked = false }).total, 0)
	local refs = Pages.refs(d)
	for _, x2 in refs do assert(x2.to ~= "ui:button", "library ref is not cross-page") end
end)

test("adopt: legacy untouched, new roots to current page, names resolve", function()
	local d = sample()
	eq(Pages.adopt(d, nil, function() return true end), false)
	eq(d.pages, nil)
	local p2 = Pages.add(d, "Icons")
	for _, n in d.children do n.page = "page" end
	table.insert(d.children, { id = "new1", type = "frame" })
	table.insert(d.children, { id = "new2", type = "frame", page = "icons" })
	table.insert(d.children, { id = "new3", type = "frame", page = "Brand new" })
	table.insert(d.children, { id = "old", type = "frame" })
	local fresh = { new1 = true, new2 = true, new3 = true }
	assert(Pages.adopt(d, p2.id, function(id) return fresh[id] == true end))
	local pg = Pages.root_pages(d)
	eq(pg.new1, p2.id); eq(pg.new2, p2.id); eq(pg.old, "page")
	eq(#d.pages, 3); eq(d.pages[3].name, "Brand new"); eq(pg.new3, d.pages[3].id)
	eq(Pages.adopt(d, p2.id, function() return true end), false, "stable")
end)

test("adopt on legacy doc when a root asks for a page", function()
	local d = sample()
	table.insert(d.children, { id = "x", type = "frame", page = "Second" })
	assert(Pages.adopt(d, nil, function(id) return id == "x" end))
	eq(#d.pages, 2); eq(Pages.page_of(d, "home"), d.pages[1].id); eq(Pages.page_of(d, "x"), d.pages[2].id)
end)

print(`doc_pages: {passed} passed, {failed} failed`)
if failed > 0 then
	error("doc_pages tests failed")
end
