--!nonstrict
-- Lane 08 "Remove flex layout" (the unlayout op added to engine/ops.luau) on
-- the real Draft, ops and layout of an assembled plugin. Copied to the plugin
-- root by tests/p08_patch_test.py and run there as `luau p08_unlayout_test.luau`.

local Edit = require("./engine/edit")
local Ops = require("./engine/ops")
local Text = require("./engine/text")
local U = require("./engine/util")
local Props = require("./tab/shape_props_p08")

Text.use(function(s, opts)
	return #s * opts.size * 0.5, opts.size * 1.25
end)

local failures, passed = 0, 0
local function test(name: string, f: () -> ())
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function near(a, b, what)
	if type(a) ~= "number" or math.abs(a - b) > 0.011 then
		error(`{what or "value"}: expected ~{tostring(b)}, got {tostring(a)}`, 2)
	end
end

local function design(children: any): any
	return { did = "d1", doc = { children = children } }
end

local function run(d: any, ops: any): any
	local dr = Edit.draft(d)
	local before = U.deep_copy(d.doc)
	local okr, made = pcall(Ops.run, dr, ops)
	if not okr then
		d.doc = before
		error(if type(made) == "table" and made.draft_error then made.draft_error else tostring(made), 0)
	end
	return dr
end

-- Laid-out boxes by id, in Canvas coordinates.
local function boxes(d: any): { [string]: any }
	local out = {}
	local function walk(n)
		out[n.id] = n.__box
		for _, c in (n.children or {}) do
			walk(c)
		end
	end
	for _, r in Edit.draft(d):laid_out(nil) do
		walk(r)
	end
	return out
end

local function find(d: any, id: string): any
	local found = nil
	local function walk(list)
		for _, n in list or {} do
			if n.id == id then
				found = n
			end
			walk(n.children)
		end
	end
	walk(d.doc.children)
	return found
end

local function same_boxes(a: any, b: any, ids: { string })
	for _, id in ids do
		for _, k in { "x", "y", "w", "h" } do
			near(b[id][k], a[id][k], `{id}.{k}`)
		end
	end
end

local function flex_tree(): any
	return design({
		{
			id = "f", type = "frame", name = "Card", x = 40, y = 30, width = 300, height = "fit_content",
			layout = "vertical", gap = 12, padding = { 16, 20 }, alignItems = "center",
			children = {
				{ id = "a", type = "rectangle", width = 80, height = 40 },
				{ id = "b", type = "rectangle", width = "fill_container", height = 24 },
				{ id = "t", type = "text", content = "Hello", fontSize = 10 },
				{ id = "abs", type = "rectangle", absolute = true, x = 5, y = 7, width = 10, height = 10 },
			},
		},
	})
end

test("children stay where the layout put them", function()
	local d = flex_tree()
	local before = boxes(d)
	run(d, { { op = "unlayout", ids = { "f" } } })
	local after = boxes(d)
	same_boxes(before, after, { "f", "a", "b", "t", "abs" })
	local f = find(d, "f")
	eq(f.layout, "none", "layout")
	eq(f.gap, nil, "gap dropped")
	eq(f.padding, nil, "padding dropped")
	eq(f.alignItems, nil, "alignItems dropped")
end)

test("the frame's size becomes fixed", function()
	local d = flex_tree()
	local before = boxes(d)
	run(d, { { op = "unlayout", ids = { "f" } } })
	local f = find(d, "f")
	near(f.width, before.f.w, "width")
	near(f.height, before.f.h, "height")
	eq(type(f.height), "number", "height is a number")
end)

test("fill children keep their size, fixed", function()
	local d = flex_tree()
	local before = boxes(d)
	run(d, { { op = "unlayout", ids = { "f" } } })
	local b = find(d, "b")
	near(b.width, before.b.w, "fill width")
	eq(b.height, 24, "fixed height untouched")
	eq(find(d, "a").width, 80, "fixed width untouched")
end)

test("absolute children keep their own x and y", function()
	local d = flex_tree()
	run(d, { { op = "unlayout", ids = { "f" } } })
	local abs = find(d, "abs")
	eq(abs.x, 5, "x")
	eq(abs.y, 7, "y")
end)

test("a horizontal row with space between", function()
	local d = design({
		{
			id = "r", type = "frame", x = 0, y = 0, width = 400, height = 60, layout = "horizontal",
			justifyContent = "space_between", alignItems = "end", padding = 10,
			children = {
				{ id = "p", type = "ellipse", width = 30, height = 30 },
				{ id = "q", type = "rectangle", width = 50, height = 20 },
				{ id = "s", type = "rectangle", width = 20, height = "fill_container" },
			},
		},
	})
	local before = boxes(d)
	run(d, { { op = "unlayout", ids = { "r" } } })
	same_boxes(before, boxes(d), { "r", "p", "q", "s" })
	near(find(d, "s").height, before.s.h, "fill height")
end)

test("nested flex frames: only the selected one loses its layout", function()
	local d = design({
		{
			id = "outer", type = "frame", x = 10, y = 10, layout = "vertical", gap = 8, padding = 8,
			width = "fit_content", height = "fit_content",
			children = {
				{
					id = "inner", type = "frame", layout = "horizontal", gap = 4, width = "fill_container", height = "fit_content",
					children = {
						{ id = "i1", type = "rectangle", width = 20, height = 20 },
						{ id = "i2", type = "rectangle", width = 30, height = 10 },
					},
				},
				{ id = "o2", type = "rectangle", width = 120, height = 16 },
			},
		},
	})
	local before = boxes(d)
	run(d, { { op = "unlayout", ids = { "inner" } } })
	same_boxes(before, boxes(d), { "outer", "inner", "i1", "i2", "o2" })
	eq(find(d, "outer").layout, "vertical", "outer keeps its layout")
	eq(find(d, "inner").layout, "none", "inner")
	-- and then the outer one too
	run(d, { { op = "unlayout", ids = { "outer", "inner" } } })
	same_boxes(before, boxes(d), { "outer", "inner", "i1", "i2", "o2" })
	eq(find(d, "outer").layout, "none", "outer")
end)

test("frames without flex layout are skipped; none at all fails", function()
	local d = design({
		{ id = "free", type = "frame", x = 0, y = 0, width = 50, height = 50, children = {} },
		{ id = "rect", type = "rectangle", x = 0, y = 0, width = 10, height = 10 },
	})
	local ok, err = pcall(run, d, { { op = "unlayout", ids = { "free", "rect" } } })
	eq(ok, false, "fails")
	eq(string.find(tostring(err), "no frame with flex layout", 1, true) ~= nil, true, "message: " .. tostring(err))
	eq(find(d, "free").width, 50, "document untouched")
end)

test("a mixed selection changes only the flex frames", function()
	local d = design({
		{ id = "fx", type = "frame", x = 0, y = 0, layout = "horizontal", width = "fit_content", height = "fit_content",
			children = { { id = "k", type = "rectangle", width = 10, height = 10 } } },
		{ id = "rect", type = "rectangle", x = 100, y = 0, width = 10, height = 10 },
	})
	run(d, { { op = "unlayout", ids = { "fx", "rect", "missing" } } })
	eq(find(d, "fx").layout, "none", "frame")
	eq(find(d, "rect").layout, nil, "rectangle untouched")
end)

test("no 'had no effect' warnings", function()
	local d = flex_tree()
	local dr = run(d, { { op = "unlayout", ids = { "f" } } })
	local w = dr.warnings or {}
	eq(#w, 0, "warnings: " .. (if #w > 0 then tostring(w[1].message or w[1]) else ""))
end)

-- Instances: the layout goes on the instance itself (its component keeps
-- its own), the children get position overrides beside the overrides they
-- already had.
local function comp_design(): any
	return design({
		{ id = "C", type = "frame", name = "Card", reusable = true, x = 0, y = 0, width = 200, height = 120,
			layout = "vertical", gap = 10, padding = 8, alignItems = "center", children = {
				{ id = "t1", type = "rectangle", width = 40, height = 20, fill = "#000000" },
				{ id = "t2", type = "rectangle", width = "fill_container", height = 20, fill = "#000000" },
			} },
		{ id = "I", type = "instance", ref = "C", x = 300, y = 0, descendants = { t1 = { fill = "#FF0000" } } },
	})
end

test("an instance of a flex component keeps its children in place", function()
	local d = comp_design()
	local b0 = boxes(d)
	run(d, { { op = "unlayout", ids = { "I" } } })
	local b1 = boxes(d)
	for _, id in { "I/t1", "I/t2" } do
		near(b1[id].x, b0[id].x, id .. " x")
		near(b1[id].y, b0[id].y, id .. " y")
		near(b1[id].w, b0[id].w, id .. " w")
		near(b1[id].h, b0[id].h, id .. " h")
	end
	near(b1.I.w, b0.I.w, "instance w")
	near(b1.I.h, b0.I.h, "instance h")
	local inst = find(d, "I")
	eq(inst.layout, "none", "the instance's own layout")
	eq(inst.gap, 0, "gap made inert on the instance")
	eq(inst.padding, 0, "padding made inert on the instance")
end)

test("an instance's existing overrides stay; its component is untouched", function()
	local d = comp_design()
	run(d, { { op = "unlayout", ids = { "I" } } })
	local inst = find(d, "I")
	local o1 = inst.descendants and inst.descendants.t1
	eq(type(o1), "table", "t1 override")
	eq(o1.fill, "#FF0000", "the fill override kept")
	eq(type(o1.x), "number", "t1 placed by an override")
	local o2 = inst.descendants.t2
	eq(type(o2) == "table" and type(o2.width), "number", "the fill child's width fixed by an override")
	local c = find(d, "C")
	eq(c.layout, "vertical", "component layout")
	eq(c.gap, 10, "component gap")
	eq(c.children[1].x, nil, "component child unplaced")
	eq(c.children[2].width, "fill_container", "component child still fills")
end)

test("a flex frame inside an instance", function()
	local d = design({
		{ id = "C2", type = "frame", name = "Bar", reusable = true, x = 0, y = 0, width = 300, height = 100, children = {
			{ id = "f", type = "frame", x = 10, y = 10, width = 200, height = 50, layout = "horizontal", gap = 6, padding = 4, children = {
				{ id = "a", type = "rectangle", width = 30, height = 20 },
				{ id = "b", type = "rectangle", width = 50, height = 20 },
			} },
		} },
		{ id = "I2", type = "instance", ref = "C2", x = 0, y = 200 },
	})
	local b0 = boxes(d)
	run(d, { { op = "unlayout", ids = { "I2/f" } } })
	local b1 = boxes(d)
	for _, id in { "I2/f", "I2/a", "I2/b" } do
		near(b1[id].x, b0[id].x, id .. " x")
		near(b1[id].y, b0[id].y, id .. " y")
	end
	local o = find(d, "I2").descendants
	eq(type(o) == "table" and type(o.f), "table", "override on the inner frame")
	eq(o.f.layout, "none", "inner frame's layout overridden")
	eq(type(o.a) == "table" and type(o.a.x), "number", "its child placed by an override")
	eq(o.f.gap, 0, "inner gap inert")
	eq(find(d, "f").layout, "horizontal", "component's frame keeps its layout")
end)

test("unlayout is a known op", function()
	eq(table.find(Ops.NAMES, "unlayout") ~= nil, true, "listed")
end)

test("Properties sends one unlayout op for flex frames only", function()
	local sent = {}
	local source = { edit = function(ops, label)
		table.insert(sent, { ops = ops, label = label })
	end }
	local sel = {
		{ id = "f", node = { type = "frame", layout = "vertical" } },
		{ id = "r", node = { type = "rectangle" } },
	}
	eq(Props.remove_flex(source, sel), true, "sent")
	eq(#sent, 1, "one edit")
	eq(sent[1].label, "Remove flex layout", "label")
	eq(#sent[1].ops, 1, "one op")
	eq(sent[1].ops[1].op, "unlayout", "op")
	eq(#sent[1].ops[1].ids, 1, "ids")
	eq(sent[1].ops[1].ids[1], "f", "id")
	eq(Props.remove_flex(source, { { id = "x", node = { type = "frame", layout = "none" } } }), false, "freeform")
	eq(#sent, 1, "nothing more sent")
end)

print(`p08 unlayout: {passed} passed, {failures} failed`)
if failures > 0 then
	error("failures")
end
