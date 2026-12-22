--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- The Vector inspector section (tab/ext/p07_vector.luau) against a fake ui
-- whose state refuses userdata, as zgx's does. Run from the root of an
-- assembled plugin copy with tests/vector_inspector_ui_stub.luau as
-- tab/pointer.luau (tests/vector_pen_test.py does it in a scratch copy):
--   luau vector_inspector_test.luau
local passed, failed = 0, 0
-- (`-a --verbose`: a PASS line per check too, for tests/vector_acceptance.py)
local VERBOSE = table.find({ ... }, "--verbose") ~= nil
local function check(name, cond, detail)
	if cond then
		passed += 1
		if VERBOSE then
			print("PASS " .. name)
		end
	else
		failed += 1
		print("FAIL " .. name .. (if detail ~= nil then ": " .. tostring(detail) else ""))
	end
end

-- (tab/pointer.luau is the stub from vector_inspector_ui_stub.luau here)
local fake = require("./tab/pointer").ui
local new_state = fake.use_state

local Ext = require("./tab/ext/p07_vector")

local function kit_fn(kind)
	return function(_, opts, a3, a4)
		return { kind = kind, opts = opts, a3 = a3, a4 = a4 }
	end
end
local Kit = {
	section = kit_fn("section"),
	seg = kit_fn("seg"),
	num = kit_fn("num"),
	pair = function(a, b) -- (Kit.pair takes no L)
		return { kind = "pair", a3 = a, a4 = b }
	end,
	button = kit_fn("button"),
	icon_btn = kit_fn("icon_btn"),
	text = kit_fn("text"),
}
local NULL = newproxy(false) -- (a JSON null as the service hands it over)
local nodes = {
	p1 = { id = "p1", type = "path", geometry = "M0 0 L10 0 L10 10 Z", fill = NULL, stroke = { fill = NULL }, viewBox = NULL, width = 10, height = 10 },
	r1 = { id = "r1", type = "rectangle", width = 40, height = 20, cornerRadius = NULL, effect = NULL },
	f1 = { id = "f1", type = "path", geometry = "M0 0 L10 0", viewBox = { 0, 0, 10, 2 }, fillRule = "evenodd", width = 10, height = 2, [SavedNames.KEY] = { vbFixed = true } },
	-- an Instance of a linked library's rectangle Component, a missing one,
	-- and a Component's own (main) rectangle
	i1 = { id = "i1", type = "instance", ref = "lib:c1", width = 40, height = 20 },
	i2 = { id = "i2", type = "instance", ref = "gone", width = 40, height = 20 },
	m1 = { id = "m1", type = "rectangle", width = 40, height = 20 },
	ic1 = { id = "ic1", type = "icon", icon = "lucide:plus", width = 24, height = 24, fill = "#FF0000", stroke = NULL },
	ic2 = { id = "ic2", type = "icon", icon = "x:mixed", width = 24, height = 24 },
}
local index = new_state({
	by = {
		p1 = { id = "p1", it = { t = "path", box = { w = 10, h = 10 } } },
		r1 = { id = "r1", it = { t = "rectangle", box = { w = 40, h = 20 } } },
		f1 = { id = "f1", it = { t = "path", box = { w = 10, h = 2 } } },
		i1 = { id = "i1", it = { t = "rectangle", inst = "lib:c1", box = { w = 40, h = 20 } } },
		i2 = { id = "i2", it = { t = "instance", box = { w = 40, h = 20 } } },
		["i1/v"] = { id = "i1/v", it = { t = "path", box = { w = 10, h = 10 } } },
		m1 = { id = "m1", it = { t = "rectangle", box = { w = 40, h = 20 } } },
		ic1 = { id = "ic1", it = { t = "icon", box = { w = 24, h = 24 }, icon = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M4 12h16", sw = 2, nofill = true } } } } },
		ic2 = { id = "ic2", it = { t = "icon", box = { w = 24, h = 24 }, icon = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M0 0h4v4Z" }, { d = "M4 12h16", sw = 2, nofill = true } } } } },
		["i1/ic"] = { id = "i1/ic", it = { t = "icon", box = { w = 24, h = 24 }, icon = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M4 12h16", sw = 2, nofill = true } } } } },
	},
})
local edits = {}
local toasts = {}
local selected = {}
local ctx = {
	source = {
		did = "d1",
		node = function(id, done)
			done({ node = nodes[id], parent = { type = "page", fill = NULL } })
		end,
	},
	edit = function(ops, label)
		table.insert(edits, { ops = ops, label = label })
	end,
	selection = function()
		return selected
	end,
	api = function()
		return { index = index }
	end,
	L = { muted = "#888888" },
	Kit = Kit,
	toast = function(title)
		table.insert(toasts, title)
	end,
}

-- A block that needs a later part of the lane: SKIP (not a failure) when
-- the plugin under test predates it (tests/vector_acceptance.py).
local function needs(what, ok)
	if not ok then
		print("SKIP " .. what)
	end
	return ok
end
local function find(tree, pred, out)
	out = out or {}
	if type(tree) ~= "table" then
		return out
	end
	if pred(tree) then
		table.insert(out, tree)
	end
	for _, v in tree do
		if type(v) == "table" then
			find(v, pred, out)
		end
	end
	return out
end
local function by_id(tree, id)
	return find(tree, function(t)
		return type(t.opts) == "table" and t.opts.id == id
	end)[1]
end

-- a path whose node carries JSON nulls: the section renders, nothing raises
local ok, tree = pcall(Ext.inspector, ctx, { "p1" })
check("path with null fields renders", ok and tree ~= nil, tree)
if ok and tree then
	check("edit points button", by_id(tree, "vector-edit-points") ~= nil)
	local segs = find(tree, function(t)
		return t.kind == "seg"
	end)
	check("winding and viewBox controls", #segs == 2, #segs)
	check("winding nonzero", segs[1] and segs[1].opts.value() == "nonzero")
	check("viewBox auto (none in the file)", segs[2] and segs[2].opts.value() == "auto")
	-- committing a winding updates the summary without raising
	local ok2, err2 = pcall(segs[1].opts.commit, "evenodd")
	check("winding commit", ok2 and edits[#edits].ops[1].fillRule == "evenodd", err2)
end

-- a rectangle with null fields: convert offered
local ok3, t3 = pcall(Ext.inspector, ctx, { "r1" })
check("shape with null fields renders", ok3 and t3 ~= nil, t3)
check("convert offered", ok3 and by_id(t3, "vector-convert") ~= nil)

-- a fixed viewBox shows its fields
local ok4, t4 = pcall(Ext.inspector, ctx, { "f1" })
check("fixed path renders", ok4 and t4 ~= nil, t4)
if ok4 and t4 then
	check("viewBox fields", by_id(t4, "vector-viewbox-w") ~= nil)
	local segs = find(t4, function(t)
		return t.kind == "seg"
	end)
	check("even-odd read", segs[1] and segs[1].opts.value() == "evenodd")
	check("fixed read", segs[2] and segs[2].opts.value() == "fixed")
	local w = by_id(t4, "vector-viewbox-w")
	local ok5, err5 = pcall(w.opts.set, 20)
	check("viewBox field edit", ok5 and edits[#edits].ops[1].viewBox[3] == 20, err5)
end

-- nothing editable selected: no section
check("text gives no section", Ext.inspector(ctx, {}) == nil)

-- the palette rows claim no keys the editor or lane 05 hold (Enter, Esc)
local rows = {}
Ext.actions(ctx, function(row)
	table.insert(rows, row)
end)
local clash = nil
for _, r in rows do
	for _, k in r.keys or {} do
		if k == "Enter" or k == "Esc" or k == "Escape" then
			clash = r.label
		end
	end
end
check("no Enter or Esc hints", clash == nil, clash)

-- Instances: no Vector section, no palette row runs, no edit goes out --------
local VE = require("./tab/vector_edit")
local function row(label)
	for _, r in rows do
		if r.label == label then
			return r
		end
	end
	return nil
end
for _, id in { "i1", "i2", "i1/v" } do
	check(`no section for {id}`, Ext.inspector(ctx, { id }) == nil)
	selected = { id }
	for _, label in { "Edit points", "Convert to path", "Even-odd winding", "Nonzero winding", "Fit viewBox to points", "Fix viewBox", "Reverse path direction" } do
		local r = row(label)
		if r == nil and (label == "Reverse path direction") then
			needs(`{label} row`, false)
			continue
		end
		check(`{label} turned down on {id}`, r ~= nil and r.why() ~= nil, r and r.why())
		local before = #edits
		if r then
			r.run()
		end
		check(`{label} sends nothing on {id}`, #edits == before)
	end
end
selected = { "i1" }
check("instance says detach", row("Edit points").why() == "Detach the instance to edit its points", row("Edit points").why())
selected = { "i2" }
check("missing instance says so", row("Convert to path").why() == "This instance's component is missing", row("Convert to path").why())

-- reverse path direction outside a session: the inspector and the palette
if needs("reverse path direction (Ext._reverse_op)", Ext._reverse_op ~= nil) then
	local okr, tr = pcall(Ext.inspector, ctx, { "p1" })
	local btn = okr and by_id(tr, "vector-reverse")
	check("reverse button on a path", btn ~= nil)
	local n0 = #edits
	if btn then
		btn.opts.on_click()
	end
	local e = edits[#edits]
	check("reverse sends one vector edit", #edits == n0 + 1 and e.label == "Reverse path direction" and e.ops[1].op == "vector" and e.ops[1].id == "p1", e and e.label)
	check("reverse geometry", e and e.ops[1].geometry == "M0 0 L10 10 L10 0 Z", e and e.ops[1].geometry)
	check("reverse leaves the viewBox", e and e.ops[1].viewBox == nil and e.ops[1].dx == nil)
	local okq, tq = pcall(Ext.inspector, ctx, { "r1" })
	check("no reverse on a shape", okq and by_id(tq, "vector-reverse") == nil)
	selected = { "p1" }
	local r = row("Reverse path direction")
	check("reverse palette row on a path", r ~= nil and r.why() == nil, r and r.why())
	selected = { "r1" }
	check("reverse palette row turned down on a shape", r ~= nil and r.why() ~= nil)
	check("reverse op refuses a shape", Ext._reverse_op(nodes.r1, "r1") == nil)
end

-- an icon converts to a path from the palette (no Vector section: no points yet)
if needs("icon conversion (Ext._icon_op)", Ext._icon_op ~= nil) then
	check("no section for an icon", Ext.inspector(ctx, { "ic1" }) == nil)
	selected = { "ic1" }
	local r = row("Convert to path")
	check("convert row takes an icon", r.why() == nil, r.why())
	check("edit points row turns down an icon", row("Edit points").why() ~= nil)
	local n0 = #edits
	r.run()
	local e = edits[#edits]
	check("icon convert sends one vector edit", #edits == n0 + 1 and e.label == "Convert to path" and e.ops[1].id == "ic1", e and e.label)
	check("icon convert carries the stroke", e and e.ops[1].icon.kind == "stroke" and e.ops[1].icon.thickness == 2 and e.ops[1].auto == true and e.ops[1].geometry ~= nil)
	selected = { "ic2" }
	check("mixed icon turned down in the palette", r.why() == "This icon mixes strokes and fills", r.why())
	local n1 = #edits
	r.run()
	check("mixed icon refused with why", #edits == n1 and toasts[#toasts] == "This icon mixes strokes and fills", toasts[#toasts])
	selected = { "i1/ic" }
	check("icon inside an instance turned down", r.why() == "Detach the instance to edit its points", r.why())
end

-- a Component's own rectangle (the main geometry) stays editable
local okm, tm = pcall(Ext.inspector, ctx, { "m1" })
check("main shape section", okm and tm ~= nil and by_id(tm, "vector-edit-points") ~= nil, tm)
check("main shape convert offered", okm and by_id(tm, "vector-convert") ~= nil)
selected = { "m1" }
check("main shape palette edit points", row("Edit points").why() == nil, row("Edit points").why())
check("main shape palette convert", row("Convert to path").why() == nil, row("Convert to path").why())

-- a session left behind ---------------------------------------------------
local stale_id = "p1"
local exits = 0
local fake_ctl = {
	editing_id = function()
		return stale_id
	end,
	active = function()
		return true
	end,
	session = function()
		return { path = { contours = {} }, sel = {}, rule = "nonzero", auto = true }
	end,
	exit = function()
		exits += 1
	end,
	selection_counts = function()
		return 0, 0, 0
	end,
	point_xy = function()
		return nil, nil
	end,
}
local saved = VE.active
VE.active = fake_ctl
-- selection moved to the rectangle: its own section, not the old path's
selected = { "r1" }
local oks, ts = pcall(Ext.inspector, ctx, { "r1" })
check("moved selection shows its layer", oks and ts ~= nil and by_id(ts, "vector-convert") ~= nil, ts)
check("moved selection is not editing", oks and by_id(ts, "vector-edit-points").opts.label == "Edit points")
check("finish row turned down after the selection moved", row("Finish editing points").why() ~= nil)
row("Join points").run()
check("session rows don't run after the selection moved", exits == 0)
-- selection moved to an Instance: nothing
selected = { "i1" }
check("moved to an instance: no section", Ext.inspector(ctx, { "i1" }) == nil)
-- the edited layer is gone (undo, delete)
stale_id = "gone"
selected = {}
check("edited layer gone: no section", Ext.inspector(ctx, {}) == nil)
-- the edited layer turned into an Instance on the board
stale_id = "i1"
check("edited layer now an instance: no section", Ext.inspector(ctx, {}) == nil)
-- a live session still shows Done with nothing else selected
stale_id = "p1"
local okl, tl = pcall(Ext.inspector, ctx, {})
check("live session shows its layer", okl and tl ~= nil and by_id(tl, "vector-edit-points").opts.label == "Done", tl)
selected = { "p1" }
check("live session finish row", row("Finish editing points").why() == nil)
row("Finish editing points").run()
check("live session finish runs", exits == 1)
VE.active = saved

print(`vector_inspector: {passed} passed, {failed} failed`)
if failed > 0 then
	error("vector_inspector tests failed")
end
