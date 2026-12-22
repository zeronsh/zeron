--!nonstrict
-- Lane 05: the real (patched) service.luau, run headless over the in-memory
-- zeron.db of review_support.luau. No engine, window or network: the host's
-- other helpers answer nothing. p05_selection_test.py puts this file and
-- review_support.luau next to service.luau in a private copy.
--
-- Hidden roots: a canvas scene answers one it was asked for empty (the
-- Canvas drops its drawing), a screenshot's scene is left as it was.
-- Hidden layers: `node` gives the box they would be drawn in (the inspector
-- reads it). Inherited visibility and locks: a hidden or locked frame's
-- layers keep their own flags, are left out with it, and read as locked
-- from above. Undo after a tree reorder or reparent puts every root back.
-- With lane 02's pages applied (p05_scope.luau, which p05_selection_test.py
-- writes from the loader's index and lane 02's hooks in service.luau; its
-- files alone don't count): an answer for one page carries no other page's
-- root, hidden or not.

local S = require("./review_support")
-- The fake host (p05_service_host.luau): this copy's zeron.luau answers it.
local Host = require("./p05_service_host")
local emitted = Host.emitted
Host.use("lane05")

local Service = require("./service")
local Designs = require("./engine/designs")
S.Designs = Designs
local Tree = require("./tab/p05_tree")

local PAGES: boolean = require("./p05_scope").pages
if PAGES then
	require("./engine/ext/p02_pages") -- applied: it must load
end

local test, eq, ok = S.test, S.eq, S.ok

local function rect(id: string, x: number, y: number, extra: any?): any
	local n = { id = id, name = id, type = "rectangle", x = x, y = y, width = 20, height = 10, fill = "#336699" }
	for k, v in extra or {} do
		n[k] = v
	end
	return n
end

local function sample(): any
	return {
		version = "1.0",
		children = {
			{ id = "a", name = "A", type = "frame", x = 0, y = 0, width = 100, height = 80, fill = "#ffffff",
				children = { rect("a1", 10, 10), rect("a2", 40, 10, { enabled = false }) } },
			{ id = "b", name = "B", type = "frame", x = 200, y = 0, width = 100, height = 80, enabled = false,
				children = { rect("b1", 5, 5) } },
			{ id = "c", name = "C", type = "frame", x = 400, y = 0, width = 100, height = 80, locked = true,
				children = { { id = "c1", name = "c1", type = "frame", x = 10, y = 10, width = 50, height = 50,
					children = { rect("c2", 5, 5) } } } },
			{ id = "d", name = "D", type = "frame", x = 600, y = 0, width = 100, height = 80 },
		},
	}
end

local function entry(reply: any, id: string): any
	for _, r in reply.roots or {} do
		if r.id == id then
			return r
		end
	end
	return nil
end
local function has_item(e: any, id: string): boolean
	for _, it in (e and e.nodes) or {} do
		if it.id == id then
			return true
		end
	end
	return false
end
local function order(did: string): string
	local out = {}
	for _, n in Service.tree({ did = did }).nodes do
		if n.d == 0 then
			table.insert(out, n.id)
		end
	end
	return table.concat(out, ",")
end
local function item(did: string, id: string): any
	for _, n in Service.tree({ did = did }).nodes do
		if n.id == id then
			return n
		end
	end
	return nil
end
local function edit(did: string, ops: { any }, label: string): any
	return Service.edit({ did = did, ops = ops, label = label })
end
local function box(did: string, id: string): any
	return Service.node({ did = did, id = id }).box
end

test("a canvas scene answers a hidden root empty; a screenshot's scene doesn't", function()
	local d = Designs.create("Hidden", sample())
	local all = Service.scene({ did = d.did })
	ok(entry(all, "a") and #entry(all, "a").nodes > 0, "a visible root is drawn")
	local b = entry(all, "b")
	ok(b ~= nil, "the hidden root has an entry")
	eq(#b.nodes, 0, "and it draws nothing")
	local asked = Service.scene({ did = d.did, roots = { "b" } })
	ok(entry(asked, "b") and #entry(asked, "b").nodes == 0, "asked for alone: empty too")
	local shot = Service.scene({ did = d.did, roots = { "b" }, node = "b" })
	eq(entry(shot, "b"), nil, "a screenshot's scene of a hidden root: no entry")
	local sized = Service.scene({ did = d.did, roots = { "b" }, size = { w = 390, h = 844 } })
	eq(entry(sized, "b"), nil, "Play's Responsive scene: no entry")
end)

test("Hide, then undo and redo: the root's entry empties and fills again", function()
	local d = Designs.create("Toggle", sample())
	table.clear(emitted)
	edit(d.did, { { op = "update", id = "a", props = { enabled = false } } }, "Hide")
	local changed = emitted[#emitted]
	ok(changed and changed.name == "changed" and changed.data.roots and changed.data.roots.a, "Hide tells root a changed")
	ok(entry(Service.scene({ did = d.did, roots = { "a" } }), "a") ~= nil, "a has an entry")
	eq(#entry(Service.scene({ did = d.did, roots = { "a" } }), "a").nodes, 0, "and draws nothing")
	Service.undo({ did = d.did })
	ok(#entry(Service.scene({ did = d.did, roots = { "a" } }), "a").nodes > 0, "undo draws a again")
	Service.redo({ did = d.did })
	eq(#entry(Service.scene({ did = d.did, roots = { "a" } }), "a").nodes, 0, "redo hides it again")
	Service.undo({ did = d.did })
	edit(d.did, { { op = "update", id = "b", props = { enabled = "__null" } } }, "Show")
	ok(has_item(entry(Service.scene({ did = d.did, roots = { "b" } }), "b"), "b1"), "Show draws b and its layers")
end)

test("a hidden layer's node answer has the box it would be drawn in", function()
	local d = Designs.create("Boxes", sample())
	local b = box(d.did, "b")
	ok(b ~= nil, "hidden root: a box")
	eq(b.x, 200, "x")
	eq(b.w, 100, "w")
	eq(b.h, 80, "h")
	local b1 = box(d.did, "b1")
	ok(b1 ~= nil, "a layer of a hidden root: a box")
	eq(b1.x, 205, "world x")
	eq(b1.y, 5, "world y")
	local a2 = box(d.did, "a2")
	ok(a2 ~= nil, "a hidden layer in a visible root: a box")
	eq(a2.x, 40, "x")
	eq(box(d.did, "a1").x, 10, "a visible layer: as before")
end)

test("inherited visibility and locks: own flags kept, left out with the parent, locked from above", function()
	local d = Designs.create("Inherit", sample())
	local tree = Service.tree({ did = d.did }).nodes
	ok(item(d.did, "b").hidden == true, "b hidden")
	eq(item(d.did, "b1").hidden, nil, "b1 keeps its own flag (not hidden itself)")
	ok(item(d.did, "c").lock == true, "c locked")
	eq(item(d.did, "c2").lock, nil, "c2 keeps its own flag")
	ok(Tree.locked_above(tree, item(d.did, "c2")), "c2 reads as locked from above (two levels)")
	ok(not Tree.locked_above(tree, item(d.did, "a1")), "a1 isn't")
	local a = entry(Service.scene({ did = d.did, roots = { "a" } }), "a")
	ok(has_item(a, "a1"), "a's visible layer is drawn")
	ok(not has_item(a, "a2"), "a's hidden layer is left out")
	ok(not has_item(entry(Service.scene({ did = d.did, roots = { "b" } }), "b"), "b1"), "a hidden root's layers are left out")
	-- The eye on a layer of a hidden frame hides that layer; the frame stays hidden
	local ops, label = Tree.set_ops(tree, { "b1" }, "hidden")
	eq(label, "Hide", "the eye's label")
	edit(d.did, ops, label)
	ok(item(d.did, "b1").hidden == true, "b1 hidden on its own")
	ok(item(d.did, "b").hidden == true, "b still hidden")
	-- Lock on a locked frame's layer: one more lock, the frame's stays
	local lops = Tree.set_ops(Service.tree({ did = d.did }).nodes, { "c2" }, "lock")
	edit(d.did, lops, "Lock")
	ok(item(d.did, "c2").lock == true and item(d.did, "c").lock == true, "c2 and c locked")
end)

test("undo after a tree reorder and a reparent puts every root back", function()
	local d = Designs.create("Reorder", sample())
	eq(order(d.did), "a,b,c,d", "start")
	-- (The panel lists a free parent's children topmost first; the tree's
	-- answer is paint order. Rows dropped above d paint over it.)
	edit(d.did, { { op = "layers_move", ids = { "c", "a" }, target = "d", where = "before" } }, "Move 2 layers")
	eq(order(d.did), "b,d,a,c", "above d in the panel: over d, a under c as they were")
	eq(box(d.did, "a").x, 0, "a keeps its place on the board")
	Service.undo({ did = d.did })
	eq(order(d.did), "a,b,c,d", "undo: the old order")
	Service.redo({ did = d.did })
	eq(order(d.did), "b,d,a,c", "redo")
	Service.undo({ did = d.did })
	edit(d.did, { { op = "layers_move", ids = { "a", "c" }, target = "d", where = "after" } }, "Move 2 layers")
	eq(order(d.did), "b,a,c,d", "below d in the panel: just under d")
	Service.undo({ did = d.did })
	eq(order(d.did), "a,b,c,d", "undo again")
	edit(d.did, { { op = "layers_move", ids = { "a" }, target = "d", where = "in" } }, "Move into")
	eq(item(d.did, "a").p, "d", "a inside d")
	eq(box(d.did, "a").x, 0, "a keeps its world x inside d")
	eq(box(d.did, "a1").x, 10, "and its layers theirs")
	Service.undo({ did = d.did })
	eq(item(d.did, "a").p, nil, "undo: a is a root again")
	eq(order(d.did), "a,b,c,d", "in its old place")
	eq(box(d.did, "a").x, 0, "at its old x")
	local sc = Service.scene({ did = d.did })
	eq(table.concat(sc.order, ","), "a,b,c,d", "the scene's order follows")
end)

if PAGES then
	local function paged(): any
		local doc = sample()
		doc.pages = { { id = "p1", name = "One" }, { id = "p2", name = "Two" } }
		for _, n in doc.children do
			n.page = "p1"
		end
		table.insert(doc.children, { id = "e", name = "E", type = "frame", x = 0, y = 0, width = 100, height = 80,
			enabled = false, page = "p2", children = { rect("e1", 10, 10) } })
		table.insert(doc.children, { id = "f", name = "F", type = "frame", x = 0, y = 0, width = 100, height = 80,
			page = "p2", children = { rect("f1", 10, 10) } })
		return doc
	end

	test("pages: one page's answer carries no other page's root, hidden or not", function()
		local d = Designs.create("Pages", paged())
		local one = Service.scene({ did = d.did, page = "p1" })
		eq(one.page, "p1", "page one shown")
		ok(entry(one, "b") ~= nil and #entry(one, "b").nodes == 0, "page one's hidden root: empty")
		eq(entry(one, "e"), nil, "page two's hidden root: no entry")
		eq(entry(one, "f"), nil, "page two's root: no entry")
		local two = Service.scene({ did = d.did, page = "p2" })
		ok(entry(two, "e") ~= nil and #entry(two, "e").nodes == 0, "on page two: e empty")
		ok(has_item(entry(two, "f"), "f1"), "f drawn")
		eq(entry(two, "a"), nil, "page one's root: no entry")
		eq(entry(two, "b"), nil, "page one's hidden root: no entry")
		eq(one.page_of.e, "p2", "page_of says where e is")
	end)

	test("pages: a hidden layer's box and undo after a move across pages", function()
		local d = Designs.create("Pages2", paged())
		eq(box(d.did, "e1").x, 10, "a layer of page two's hidden root: a box")
		edit(d.did, { { op = "layers_move", ids = { "a" }, target = "f", where = "after" } }, "Move")
		eq(Service.scene({ did = d.did, page = "p2" }).page_of.a, "p2", "a moved next to f: on page two")
		Service.undo({ did = d.did })
		local one = Service.scene({ did = d.did, page = "p1" })
		eq(one.page_of.a, "p1", "undo: a back on page one")
		ok(has_item(entry(one, "a"), "a1"), "and drawn there")
	end)
else
	print("(lane 02 not applied in this copy: its page cases run on 01+02+05)")
end

S.finish()
