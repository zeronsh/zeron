--!nonstrict
-- Lane 05's reproductions for lane 30's ledger rows 019, 023, 026 and 028,
-- in lane 30's case format (its lib, T and headless host; acceptance30 is
-- not edited). tests/p05_accept30.py stages it as cases/p05_repro.luau.
--
-- Every edit goes through the service call the editor's gestures send
-- (`edit` with the ops below, `copy`, `undo`, `redo`, `select`, `scene`);
-- the window-side picks (click, marquee, parent and child keys) run the
-- Canvas's own modules over the scene the Canvas draws from.
--   026 Scale: { op = "scale", ids, factor, anchor = "tl" | "t" | "tr" |
--       "l" | "c" | "r" | "bl" | "b" | "br" | {fx, fy} } or at = { x, y }
--       (the K tool's handle drag); the panel's percent is a factor
--       relative to the current one.
--   028 Paste to replace: { op = "replace", ids, clip? } (clip defaults to
--       the last `copy`); inside an Instance { op = "replace", ids =
--       { "inst/child" } }, and Replace inside instance { op =
--       "replace_inside", ids = { "inst/child", outer } }.
local L = require("../lib")
local T, H = L.T, L.H
T.suite = "p05_repro"

local h = L.boot()

local function edit(did: string, ops: any, label: string?): any
	return H.call(h, "edit", { did = did, ops = ops, label = label or "test" })
end
local function undo(did: string)
	return H.call(h, "undo", { did = did })
end
local function redo(did: string)
	return H.call(h, "redo", { did = did })
end
local function names(doc: any): { string }
	local out = {}
	for _, n in doc.children do
		table.insert(out, n.name)
	end
	return out
end
local function warnings(res: any): string
	local out = {}
	for _, w in (type(res) == "table" and res.warnings) or {} do
		table.insert(out, if type(w) == "table" then tostring(w.message or w.text or w.msg or T.json(w)) else tostring(w))
	end
	return table.concat(out, " | ")
end

local function three(): (string, any)
	local did = L.new(h, "P05")
	local r = L.exec(h, did, [[
		G.a = Insert({ type = "rectangle", name = "A", x = 0, y = 0, width = 100, height = 50, fill = "#FF0000" })
		G.b = Insert({ type = "rectangle", name = "B", x = 200, y = 30, width = 60, height = 60, fill = "#00FF00" })
		G.c = Insert({ type = "rectangle", name = "C", x = 500, y = 100, width = 40, height = 20, fill = "#0000FF" })
		return { a = G.a, b = G.b, c = G.c }
	]])
	return did, r.returned
end

-- ── 026 Scale tool ──────────────────────────────────────────────────────

T.check({ "026" }, "Scale: factor 2 about the top-left scales size, text, stroke and child offsets; undo and redo", function()
	local did = L.new(h, "Scale")
	local r = L.exec(h, did, [[return Insert({ type = "frame", name = "F", x = 0, y = 0, width = 100, height = 100, cornerRadius = 8, children = {
		{ type = "text", name = "T", content = "Hi", fontSize = 20, fill = "#000000" },
		{ type = "rectangle", name = "R", x = 10, y = 10, width = 20, height = 20, cornerRadius = 4, stroke = { fill = "#000000", thickness = 2 } } } })]])
	local v0 = L.version(h, did)
	edit(did, { { op = "scale", ids = { r.returned }, factor = 2, anchor = "tl" } }, "Scale")
	local doc = L.doc(h, did)
	local F, Tx, R = L.by_name(doc, "F"), L.by_name(doc, "T"), L.by_name(doc, "R")
	T.near(F.width, 200, 0.01, "frame width")
	T.near(F.height, 200, 0.01, "frame height")
	T.near(F.x, 0, 0.01, "top-left stays: x")
	T.near(F.y, 0, 0.01, "top-left stays: y")
	T.near(F.cornerRadius, 16, 0.01, "frame radius")
	T.near(Tx.fontSize, 40, 0.01, "text size")
	T.near(R.stroke.thickness, 4, 0.01, "stroke")
	T.near(R.cornerRadius, 8, 0.01, "child radius")
	T.near(R.x, 20, 0.01, "child offset x")
	T.near(R.width, 40, 0.01, "child width")
	T.ok(L.version(h, did) > v0, "one new version")
	undo(did)
	doc = L.doc(h, did)
	T.near(L.by_name(doc, "F").width, 100, 0.01, "undo: frame width")
	T.near(L.by_name(doc, "T").fontSize, 20, 0.01, "undo: text size")
	T.near(L.by_name(doc, "R").stroke.thickness, 2, 0.01, "undo: stroke")
	T.near(L.by_name(doc, "R").x, 10, 0.01, "undo: child offset")
	redo(did)
	doc = L.doc(h, did)
	T.near(L.by_name(doc, "F").width, 200, 0.01, "redo: frame width")
	T.near(L.by_name(doc, "T").fontSize, 40, 0.01, "redo: text size")
end)

T.check({ "026" }, "Scale: the anchor grid and a board point stay put; bad anchors and factors are refused", function()
	local did, ids = three()
	-- bottom-right at 50 %: B (200,30 60x60) keeps its corner at (260, 90)
	edit(did, { { op = "scale", ids = { ids.b }, factor = 0.5, anchor = "br" } }, "Scale")
	local B = L.by_id(L.doc(h, did), ids.b)
	T.near(B.width, 30, 0.01, "50 %: width")
	T.near(B.x + B.width, 260, 0.01, "right edge kept")
	T.near(B.y + B.height, 90, 0.01, "bottom edge kept")
	-- centre at 150 %: C (500,100 40x20) keeps its centre (520, 110)
	edit(did, { { op = "scale", ids = { ids.c }, factor = 1.5, anchor = "c" } }, "Scale")
	local C = L.by_id(L.doc(h, did), ids.c)
	T.near(C.width, 60, 0.01, "150 %: width")
	T.near(C.x + C.width / 2, 520, 0.01, "centre x kept")
	T.near(C.y + C.height / 2, 110, 0.01, "centre y kept")
	-- a fixed point on the board (the handle drag): A about (100, 50)
	edit(did, { { op = "scale", ids = { ids.a }, factor = 2, at = { 100, 50 } } }, "Scale")
	local A = L.by_id(L.doc(h, did), ids.a)
	T.near(A.x, -100, 0.01, "about a board point: x")
	T.near(A.y, -50, 0.01, "about a board point: y")
	undo(did)
	undo(did)
	undo(did)
	local doc = L.doc(h, did)
	T.near(L.by_id(doc, ids.b).width, 60, 0.01, "three undos: B back")
	T.near(L.by_id(doc, ids.c).x, 500, 0.01, "three undos: C back")
	T.near(L.by_id(doc, ids.a).x, 0, 0.01, "three undos: A back")
	-- refused: a bad anchor or factor changes nothing
	local v = L.version(h, did)
	T.ok(not pcall(edit, did, { { op = "scale", ids = { ids.a }, factor = 2, anchor = "top-left" } }), "an unknown anchor name is refused")
	T.ok(not pcall(edit, did, { { op = "scale", ids = { ids.a }, factor = 0 } }), "factor 0 is refused")
	T.eq(L.version(h, did), v, "refused edits make no version")
end)

T.check({ "026" }, "Scale: a component and an instance say what else scales", function()
	local did = L.new(h, "ScaleComp")
	local r = L.exec(h, did, [[
		G.btn = Insert({ type = "frame", name = "Button", reusable = true, x = 0, y = -200, width = 80, height = 30, fill = "#0F766E", children = {
			{ type = "text", name = "Label", content = "Go", fontSize = 15, fill = "#FFFFFF" } } })
		local a = Copy(G.btn, nil, { x = 0, y = 0 })
		return { btn = G.btn, a = a }
	]])
	local ids = r.returned
	local res = edit(did, { { op = "scale", ids = { ids.btn }, factor = 2, anchor = "tl" } }, "Scale")
	T.has(warnings(res), "Instance", "scaling a component warns about its instances")
	T.near(L.by_id(L.doc(h, did), ids.btn).width, 160, 0.01, "component scaled")
	undo(did)
	T.near(L.by_id(L.doc(h, did), ids.btn).width, 80, 0.01, "undo: component back")
end)

-- ── 028 Paste to replace ────────────────────────────────────────────────

T.check({ "028" }, "Paste to replace: the copy takes the target's slot and position; undo and redo", function()
	local did, ids = three()
	H.call(h, "copy", { did = did, ids = { ids.c } })
	local res = edit(did, { { op = "replace", ids = { ids.a } } }, "Paste to replace")
	local doc = L.doc(h, did)
	T.eq(L.by_id(doc, ids.a), nil, "A is gone")
	T.eq(table.concat(names(doc), ","), "C,B,C", "the copy took A's slot")
	T.near(doc.children[1].x, 0, 0.01, "at A's x")
	T.near(doc.children[1].y, 0, 0.01, "at A's y")
	T.near(doc.children[1].width, 40, 0.01, "keeps its own size")
	T.ok(type(res.ids) == "table" and res.ids[1] == doc.children[1].id, "the reply lists the new layer (selected after)")
	undo(did)
	doc = L.doc(h, did)
	T.eq(table.concat(names(doc), ","), "A,B,C", "undo: A back, no copy")
	T.ok(L.by_id(doc, ids.a) ~= nil, "undo: A's own id")
	redo(did)
	T.eq(table.concat(names(L.doc(h, did)), ","), "C,B,C", "redo")
end)

T.check({ "028" }, "Paste to replace: an explicit clip, several targets, a layer inside a frame", function()
	local did = L.new(h, "Replace2")
	local r = L.exec(h, did, [[
		G.f = Insert({ type = "frame", name = "Box", x = 0, y = 0, width = 300, height = 200, children = {
			{ type = "rectangle", name = "In", x = 40, y = 60, width = 10, height = 10 } } })
		G.s = Insert({ type = "ellipse", name = "Dot", x = 500, y = 0, width = 24, height = 24, fill = "#000000" })
		G.t = Insert({ type = "rectangle", name = "T2", x = 700, y = 80, width = 50, height = 50 })
		return { f = G.f, s = G.s, t = G.t }
	]])
	local ids = r.returned
	local clip = H.call(h, "copy", { did = did, ids = { ids.s } }).clip
	local inner = L.by_name(L.doc(h, did), "In").id
	edit(did, { { op = "replace", ids = { inner, ids.t }, clip = clip } }, "Paste to replace")
	local doc = L.doc(h, did)
	local box = L.by_name(doc, "Box")
	T.eq(#box.children, 1, "the frame still holds one layer")
	T.eq(box.children[1].name, "Dot", "Dot replaced In inside the frame")
	T.near(box.children[1].x, 40, 0.01, "at In's x (frame units)")
	T.near(box.children[1].y, 60, 0.01, "at In's y")
	T.eq(L.by_name(doc, "T2"), nil, "T2 replaced too")
	T.eq(L.by_name(doc, "In"), nil, "In gone")
	undo(did)
	doc = L.doc(h, did)
	T.ok(L.by_name(doc, "In") ~= nil and L.by_name(doc, "T2") ~= nil, "one undo puts both back")
end)

T.check({ "028" }, "replace within an instance: an override at the drawn place; Replace inside instance; undo", function()
	local did = L.new(h, "ReplaceInst")
	local r = L.exec(h, did, [[
		G.btn = Insert({ type = "frame", name = "Button", reusable = true, x = 0, y = -200, width = 120, height = 40, children = {
			{ type = "text", name = "Label", x = 12, y = 10, content = "Go", fontSize = 15, fill = "#111111" } } })
		G.icon = Insert({ type = "ellipse", name = "Icon", x = 400, y = 0, width = 16, height = 16, fill = "#FF0000" })
		G.star = Insert({ type = "rectangle", name = "Star", x = 600, y = 0, width = 12, height = 12, fill = "#00FF00" })
		local a = Copy(G.btn, nil, { x = 0, y = 0 })
		return { btn = G.btn, icon = G.icon, star = G.star, a = a }
	]])
	local ids = r.returned
	local doc = L.doc(h, did)
	local label = L.by_name(doc, "Button").children[1].id
	local slash = ids.a .. "/" .. label
	-- paste to replace with the instance's inner layer selected
	H.call(h, "copy", { did = did, ids = { ids.icon } })
	edit(did, { { op = "replace", ids = { slash } } }, "Paste to replace")
	local inst = L.by_id(L.doc(h, did), ids.a)
	local o = inst.descendants and inst.descendants[label]
	T.ok(o ~= nil, "an override node stands in for the label")
	T.eq(o and o.type, "ellipse", "the clipboard layer, as an override")
	T.near(o and o.x or -1, 12, 0.01, "at the label's x")
	T.near(o and o.y or -1, 10, 0.01, "at the label's y")
	T.eq(L.by_name(L.doc(h, did), "Button").children[1].type, "text", "the component itself unchanged")
	T.ok(L.by_id(L.doc(h, did), ids.icon) ~= nil, "the copied layer stays")
	undo(did)
	inst = L.by_id(L.doc(h, did), ids.a)
	T.ok(inst.descendants == nil or inst.descendants[label] == nil, "undo: no override")
	-- Replace inside instance: the inner layer and a layer outside
	edit(did, { { op = "replace_inside", ids = { slash, ids.star } } }, "Replace inside instance")
	doc = L.doc(h, did)
	inst = L.by_id(doc, ids.a)
	o = inst.descendants and inst.descendants[label]
	T.eq(o and o.name, "Star", "the outside layer went in")
	T.eq(L.by_id(doc, ids.star), nil, "and left its place")
	undo(did)
	doc = L.doc(h, did)
	T.ok(L.by_id(doc, ids.star) ~= nil, "undo: Star back outside")
	inst = L.by_id(doc, ids.a)
	T.ok(inst.descendants == nil or inst.descendants[label] == nil, "undo: no override")
end)

-- ── 019 / 023 window-side picks over the scene the Canvas draws ─────────

local function index(did: string): any
	local Model = require("../plugin/tab/model")
	local sc = H.call(h, "scene", { did = did })
	return Model.index(sc.roots), Model
end

T.check({ "019" }, "Move: a click picks the layer under the pointer, a drag sends a move; undo", function()
	local did, ids = three()
	local ix, Model = index(did)
	T.eq(Model.hit(ix, 220, 50, {}, false, nil), ids.b, "click at (220, 50) picks B")
	T.eq(Model.hit(ix, 150, 150, {}, false, nil), nil, "click on empty board picks nothing")
	-- the move tool's drag ends in this edit (canvas.luau: op move, dx, dy)
	edit(did, { { op = "move", id = ids.b, dx = 35, dy = -10 } }, "Move")
	local B = L.by_id(L.doc(h, did), ids.b)
	T.near(B.x, 235, 0.01, "moved x")
	T.near(B.y, 20, 0.01, "moved y")
	undo(did)
	B = L.by_id(L.doc(h, did), ids.b)
	T.near(B.x, 200, 0.01, "undo x")
	return "pan (hand, Space, middle mouse) is lane 04's camera: GUI pass"
end)

T.check({ "023" }, "Select: click, Shift click, marquee, parent and children, select all; reported to agents", function()
	local did = L.new(h, "Sel")
	local r = L.exec(h, did, [[
		G.f = Insert({ type = "frame", name = "Card", x = 0, y = 0, width = 300, height = 200, children = {
			{ type = "rectangle", name = "Btn", x = 20, y = 20, width = 60, height = 30 },
			{ type = "frame", name = "Row", x = 20, y = 100, width = 200, height = 60, children = {
				{ type = "rectangle", name = "Leaf", x = 10, y = 10, width = 20, height = 20 } } } } })
		G.s = Insert({ type = "rectangle", name = "Side", x = 400, y = 0, width = 100, height = 100 })
		return { f = G.f, s = G.s }
	]])
	local ids = r.returned
	local doc = L.doc(h, did)
	local btn, row, leaf = L.by_name(doc, "Btn").id, L.by_name(doc, "Row").id, L.by_name(doc, "Leaf").id
	local ix, Model = index(did)
	local Sel = require("../plugin/tab/p05_select")
	-- click: a top-level frame is a board, so the first click picks the
	-- board's layer under the pointer; inside the selected layer it goes one
	-- level in; Ctrl (deep) goes to the innermost; the board's empty area
	-- picks the board
	T.eq(Model.hit(ix, 40, 30, {}, false, nil), btn, "click on Btn picks Btn")
	T.eq(Model.hit(ix, 40, 120, {}, false, nil), row, "click on Leaf inside Row picks Row first")
	T.eq(Model.hit(ix, 40, 120, { row }, false, nil), leaf, "click again inside the selected Row picks Leaf")
	T.eq(Model.hit(ix, 40, 120, {}, true, nil), leaf, "Ctrl click (deep) picks Leaf at once")
	T.eq(Model.hit(ix, 150, 80, {}, false, nil), ids.f, "the board's empty area picks Card")
	T.eq(Model.hit(ix, 450, 50, {}, false, nil), ids.s, "click on Side picks Side")
	-- Shift click adds and removes
	local s = Sel.click({ ids.f }, ids.s, true)
	T.eq(#s, 2, "Shift click adds Side")
	s = Sel.click(s, ids.f, true)
	T.eq(table.concat(s, ","), ids.s, "Shift click again removes Card")
	-- marquee: roots it touches; deep (Ctrl) the innermost inside the box
	local m = Sel.box(ix, { -10, -10, 520, 220 }, false, nil)
	table.sort(m)
	local want = { ids.f, ids.s }
	table.sort(want)
	T.eq(table.concat(m, ","), table.concat(want, ","), "marquee over both: the two roots")
	local deep = Sel.box(ix, { 25, 105, 30, 30 }, true, nil)
	T.ok(table.find(deep, leaf) ~= nil, "Ctrl marquee inside Row picks Leaf")
	-- parent and children (Shift+Enter, Enter)
	T.eq(table.concat(Sel.parents(ix, { leaf }), ","), row, "Shift+Enter: Leaf's parent Row")
	local kids = Sel.children(ix, { ids.f })
	T.eq(#kids, 2, "Enter on Card: its two children")
	-- select all, then the selection as agents see it
	local all = Sel.all(ix, {}, nil)
	T.eq(#(all or {}), 2, "Ctrl+A: the page's two roots")
	H.call(h, "select", { did = did, ids = { btn, ids.s }, chat = "chat-accept" })
	local st = H.tool(h, "design_state", { did = did })
	T.eq(#st.design.selection, 2, "the selection reaches agents")
end)

