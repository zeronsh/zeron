--!nonstrict
-- Lane 05 engine ops (overlay/engine/p05_arrange.luau) on the real Draft and
-- ops of an assembled plugin: copied to the plugin root by
-- tests/p05_selection_test.py and run there as `luau p05_arrange_test.luau`.

local Edit = require("./engine/edit")
local Ops = require("./engine/ops")
local Text = require("./engine/text")
local Resolve = require("./engine/resolve")
local U = require("./engine/util")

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
local function ok(v, what)
	if not v then
		error(what or "expected true", 2)
	end
end

local function design(children: any, extra: any?): any
	local doc = { children = children }
	for k, v in (extra or {}) do
		doc[k] = v
	end
	return { did = "d1", doc = doc }
end

-- One edit as the service runs it: all or nothing.
local function run(d: any, ops: any): (any, any)
	local dr = Edit.draft(d)
	local before = U.deep_copy(d.doc)
	local okr, made = pcall(Ops.run, dr, ops)
	if not okr then
		d.doc = before
		error(if type(made) == "table" and made.draft_error then made.draft_error else tostring(made), 0)
	end
	return made, dr
end

local function find(d: any, id: string): any
	local dr = Edit.draft(d)
	local f = dr:find(id)
	return f and f.node, f
end

local function boxes(d: any): any
	local out = {}
	local dr = Edit.draft(d)
	Resolve.walk(dr:laid_out(nil), function(n)
		out[n.id] = n
		return true
	end)
	return out
end

local function screen()
	return design({
		{ id = "S", type = "frame", name = "Screen", x = 100, y = 50, width = 400, height = 300, children = {
			{ id = "G", type = "frame", name = "Card", x = 20, y = 30, width = 200, height = 100, padding = { 8, 12 }, gap = 6,
				cornerRadius = { 4, 4, 0, 0 }, effect = { type = "shadow", offset = { x = 0, y = 2 }, blur = 6, spread = 1, color = "#00000033" },
				stroke = { fill = "$line", thickness = 1, dashPattern = { 2, 3 } },
				children = {
					{ id = "T", type = "text", name = "Title", content = "Hello", fontSize = 16, letterSpacing = 0.5, x = 10, y = 12 },
					{ id = "R", type = "rectangle", name = "Box", x = 40, y = 50, width = 30, height = 20, cornerRadius = 3,
						stroke = { fill = "#000000", thickness = { top = 1, right = 2, bottom = 1, left = 2 } } },
				} },
		} },
	}, { tokens = { line = { type = "color", value = "#CCCCCC" }, fs = { type = "number", value = 20 } } })
end

test("scale 2x about top left: boxes, type, strokes, radii, padding, gap, effects", function()
	local d = screen()
	run(d, { { op = "scale", ids = { "G" }, factor = 2, anchor = "tl" } })
	local g = find(d, "G")
	eq(g.x, 20, "anchored x")
	eq(g.y, 30, "anchored y")
	eq(g.width, 400, "width")
	eq(g.height, 200, "height")
	eq(g.padding[1], 16, "padding v")
	eq(g.padding[2], 24, "padding h")
	eq(g.gap, 12, "gap")
	eq(g.cornerRadius[1], 8, "radius")
	eq(g.cornerRadius[3], 0, "radius 0 stays")
	eq(g.effect.offset.y, 4, "shadow y")
	eq(g.effect.blur, 12, "shadow blur")
	eq(g.effect.spread, 2, "shadow spread")
	eq(g.effect.color, "#00000033", "shadow colour kept")
	eq(g.stroke.thickness, 2, "stroke")
	eq(g.stroke.dashPattern[2], 6, "dash")
	eq(g.stroke.fill, "$line", "colour Token kept")
	local t = find(d, "T")
	eq(t.fontSize, 32, "font size")
	eq(t.letterSpacing, 1, "letter spacing")
	eq(t.x, 20, "child x")
	eq(t.y, 24, "child y")
	local r = find(d, "R")
	eq(r.width, 60, "rect w")
	eq(r.cornerRadius, 6, "rect radius")
	eq(r.stroke.thickness.right, 4, "side stroke")
	eq(r.x, 80, "rect x")
end)

test("scale about the centre keeps the centre, any anchor, factor clamps", function()
	local d = screen()
	run(d, { { op = "scale", ids = { "G" }, factor = 0.5, anchor = "c" } })
	local g = find(d, "G")
	eq(g.width, 100)
	near(g.x, 20 + 50, "centre x")
	near(g.y, 30 + 25, "centre y")
	local d2 = screen()
	run(d2, { { op = "scale", ids = { "G" }, factor = 3, anchor = "br" } })
	local g2 = find(d2, "G")
	near(g2.x + g2.width, 220, "right edge stays")
	near(g2.y + g2.height, 130, "bottom edge stays")
	local d3 = screen()
	run(d3, { { op = "scale", ids = { "R" }, factor = 1e6 } })
	eq(find(d3, "R").width, 3000, "clamped to 100x")
end)

test("scale refuses a bad factor without changing anything", function()
	local d = screen()
	local okr, err = pcall(run, d, { { op = "scale", ids = { "G" }, factor = -1 } })
	ok(not okr and string.find(tostring(err), "positive"), tostring(err))
	eq(find(d, "G").width, 200, "unchanged")
	okr = pcall(run, d, { { op = "scale", ids = { "G" }, factor = 2, anchor = "middle" } })
	ok(not okr, "bad anchor")
end)

test("a Token value is detached with a warning", function()
	local d = screen()
	find(d, "T").fontSize = "$fs"
	local _, dr = run(d, { { op = "scale", ids = { "T" }, factor = 1.5 } })
	eq(find(d, "T").fontSize, 30, "token 20 scaled")
	local w = dr.warnings[1]
	ok(w and string.find(w.message, "$fs", 1, true), "token warning")
end)

test("several layers scale about their shared bounds, children of a selected layer once", function()
	local d = screen()
	run(d, { { op = "scale", ids = { "T", "R", "G" }, factor = 2, anchor = "tl" } })
	eq(find(d, "T").fontSize, 32, "text scaled once (G is selected)")
	local d2 = screen()
	run(d2, { { op = "scale", ids = { "T", "R" }, factor = 2, anchor = "tl" } })
	local t, r = find(d2, "T"), find(d2, "R")
	-- T's box is the top-left of the pair (bounds start at T's top-left)
	eq(t.x, 10)
	eq(t.y, 12)
	eq(r.x, 10 + (40 - 10) * 2, "R moves away from the anchor")
end)

test("fill and fit sizing as the reference editor: a selected fill layer becomes fixed", function()
	local d = design({
		{ id = "S", type = "frame", x = 0, y = 0, width = 300, height = 200, layout = "vertical", gap = 4, children = {
			{ id = "A", type = "frame", width = "fill_container", height = 40 },
			{ id = "B", type = "frame", width = "fit_content", height = 20, children = { { id = "C", type = "rectangle", width = 10, height = 10 } } },
		} },
	})
	run(d, { { op = "scale", ids = { "S" }, factor = 2 } })
	eq(find(d, "A").width, "fill_container", "descendant fill stays")
	eq(find(d, "B").width, "fit_content", "fit stays")
	eq(find(d, "C").width, 20, "content scales")
	eq(find(d, "S").gap, 8, "gap")
	eq(find(d, "A").x, nil, "no x in layout")
	local d2 = design({
		{ id = "S", type = "frame", x = 0, y = 0, width = 300, height = 200, layout = "vertical", children = {
			{ id = "A", type = "frame", width = "fill_container", height = 40 },
		} },
	})
	run(d2, { { op = "scale", ids = { "A" }, factor = 0.5 } })
	eq(find(d2, "A").width, 150, "selected fill becomes fixed")
end)

local function with_component()
	return design({
		{ id = "K", type = "frame", name = "Button", reusable = true, x = 0, y = 0, width = 120, height = 40, cornerRadius = 8, padding = 10, children = {
			{ id = "L", type = "text", name = "Label", content = "Go", fontSize = 14, x = 10, y = 10 },
		} },
		{ id = "I", type = "instance", ref = "K", name = "Button 1", x = 200, y = 0 },
		{ id = "J", type = "instance", ref = "K", name = "Button 2", x = 400, y = 0 },
	})
end

test("an Instance scales through overrides, with an Instance warning", function()
	local d = with_component()
	local _, dr = run(d, { { op = "scale", ids = { "I" }, factor = 2, anchor = "tl" } })
	local i = find(d, "I")
	eq(i.width, 240, "instance width")
	eq(i.cornerRadius, 16, "instance radius override")
	eq(i.descendants.L.fontSize, 28, "inner text override")
	eq(i.descendants.L.x, 20, "inner position override")
	eq(find(d, "K").width, 120, "component untouched")
	local b = boxes(d)
	eq(b["I/L"].fontSize, 28, "drawn inner font")
	local found = false
	for _, w in dr.warnings do
		found = found or string.find(w.message, "Instance", 1, true) ~= nil
	end
	ok(found, "instance warning")
end)

test("an inner layer scales alone as an override", function()
	local d = with_component()
	run(d, { { op = "scale", ids = { "I/L" }, factor = 2, anchor = "tl" } })
	eq(find(d, "I").descendants.L.fontSize, 28)
	eq(find(d, "I").width, nil, "instance size kept")
end)

test("scaling a Component warns about its Instances", function()
	local d = with_component()
	local _, dr = run(d, { { op = "scale", ids = { "L" }, factor = 2 } })
	local msg = dr.warnings[1] and dr.warnings[1].message or ""
	ok(string.find(msg, "2 Instances", 1, true), msg)
end)

local function clip_of(d: any, ids: any): any
	return Ops.clip(Edit.draft(d), ids)
end

test("paste to replace: same parent, index and position; a frame's own place, not inside it", function()
	local d = screen()
	local clip = clip_of(d, { "R" })
	local made = run(d, { { op = "replace", ids = { "G" }, clip = clip } })
	eq(#made, 1)
	local s = find(d, "S")
	eq(#s.children, 1, "G replaced, not filled")
	local n = s.children[1]
	eq(n.id, made[1])
	eq(n.type, "rectangle")
	eq(n.x, 20, "G's x")
	eq(n.y, 30, "G's y")
	eq(find(d, "G"), nil, "G gone")
end)

test("paste to replace keeps the index among siblings and the root's page", function()
	local d = design({
		{ id = "A", type = "rectangle", x = 0, y = 0, width = 10, height = 10, page = "p1" },
		{ id = "B", type = "rectangle", x = 50, y = 60, width = 10, height = 10, page = "p2" },
		{ id = "C", type = "ellipse", x = 0, y = 0, width = 5, height = 5, page = "p1" },
	}, { pages = { { id = "p1", name = "One" }, { id = "p2", name = "Two" } } })
	local clip = clip_of(d, { "C" })
	local made = run(d, { { op = "replace", ids = { "B" }, clip = clip } })
	local n = d.doc.children[2]
	eq(n.id, made[1], "index kept")
	eq(n.page, "p2", "page kept")
	eq(n.x, 50)
	eq(n.y, 60)
end)

test("paste to replace inside an Instance: node override at the exact position", function()
	local d = with_component()
	d.doc.children[1].children[1].x = 33
	local clip = clip_of(d, { "J" })
	-- an Instance of its own Component can't go inside
	local okr = pcall(run, d, { { op = "replace", ids = { "I/L" }, clip = clip } })
	ok(not okr, "cycle refused")
	table.insert(d.doc.children, { id = "Z", type = "ellipse", name = "Dot", x = 900, y = 900, width = 8, height = 8 })
	clip = clip_of(d, { "Z" })
	local made = run(d, { { op = "replace", ids = { "I/L" }, clip = clip } })
	eq(made[1], "I/L", "same inner id")
	local o = find(d, "I").descendants.L
	eq(o.type, "ellipse")
	eq(o.x, 33, "drawn x")
	eq(o.y, 10, "drawn y")
	local b = boxes(d)
	eq(b["I/L"].type, "ellipse", "drawn as ellipse")
	eq(b["I/L"].__box.x, 233, "absolute x")
	eq(b["J/L"].type, "text", "other instance untouched")
	-- and back to the Component's layer
	run(d, { { op = "replace_inside", ids = { "I/L" } } })
	eq(find(d, "I").descendants, nil, "reset")
end)

test("replace inside instance with an outside layer moves it in", function()
	local d = with_component()
	table.insert(d.doc.children, { id = "Z", type = "rectangle", name = "Bar", x = 0, y = 500, width = 50, height = 4 })
	run(d, { { op = "replace_inside", ids = { "Z", "J/L" } } })
	eq(find(d, "Z"), nil, "outside layer moved")
	eq(find(d, "J").descendants.L.type, "rectangle")
	ok(not pcall(run, d, { { op = "replace_inside", ids = { "Z" } } }), "needs an inner layer")
end)

test("ungroup several groups, children keep their places", function()
	local d = design({
		{ id = "S", type = "frame", x = 0, y = 0, width = 500, height = 500, children = {
			{ id = "G1", type = "frame", x = 10, y = 10, children = { { id = "a", type = "rectangle", x = 5, y = 5, width = 10, height = 10 } } },
			{ id = "G2", type = "frame", x = 100, y = 100, children = { { id = "b", type = "rectangle", x = 1, y = 2, width = 10, height = 10 } } },
			{ id = "c", type = "rectangle", x = 0, y = 0, width = 1, height = 1 },
		} },
	})
	local made = run(d, { { op = "ungroup", ids = { "G1", "G2", "c" } } })
	eq(#made, 2)
	local s = find(d, "S")
	eq(#s.children, 3)
	eq(find(d, "a").x, 15)
	eq(find(d, "b").y, 102)
	eq(s.children[1].id, "a", "in G1's place")
	ok(not pcall(run, d, { { op = "ungroup", ids = { "c" } } }), "nothing to ungroup")
end)

test("ungrouping a root group keeps its page", function()
	local d = design({
		{ id = "x", type = "rectangle", width = 1, height = 1, page = "p1" },
		{ id = "G", type = "frame", x = 10, y = 10, page = "p2", children = { { id = "a", type = "rectangle", x = 5, y = 5, width = 10, height = 10 } } },
	}, { pages = { { id = "p1", name = "One" }, { id = "p2", name = "Two" } } })
	run(d, { { op = "ungroup", ids = { "G" } } })
	eq(find(d, "a").page, "p2")
	eq(find(d, "a").x, 15)
end)

test("order a multi-selection: forward, backward, front, back with blocking", function()
	local M = require("./engine/p05_arrange")
	local list = { "a", "b", "c", "d", "e" }
	local function s(...)
		local t = {}
		for _, x in { ... } do
			t[x] = true
		end
		return t
	end
	eq(table.concat(M.reordered(list, s("b", "d"), "forward"), ""), "acbed")
	eq(table.concat(M.reordered(list, s("d", "e"), "forward"), ""), "abcde", "blocked at the top")
	eq(table.concat(M.reordered(list, s("b", "d"), "backward"), ""), "badce")
	eq(table.concat(M.reordered(list, s("a", "b"), "backward"), ""), "abcde", "blocked at the bottom")
	eq(table.concat(M.reordered(list, s("b", "d"), "front"), ""), "acebd")
	eq(table.concat(M.reordered(list, s("b", "d"), "back"), ""), "bdace")
	local d = screen()
	run(d, { { op = "order", ids = { "T" }, to = "forward" } })
	eq(find(d, "G").children[2].id, "T")
	ok(not pcall(run, d, { { op = "order", ids = { "I/x" }, to = "front" } }), "inner refused")
end)

test("roots move among their own page's roots", function()
	local d = design({
		{ id = "a", type = "rectangle", width = 1, height = 1, page = "p1" },
		{ id = "x", type = "rectangle", width = 1, height = 1, page = "p2" },
		{ id = "b", type = "rectangle", width = 1, height = 1, page = "p1" },
		{ id = "y", type = "rectangle", width = 1, height = 1, page = "p2" },
	}, { pages = { { id = "p1", name = "One" }, { id = "p2", name = "Two" } } })
	run(d, { { op = "order", ids = { "a" }, to = "forward" } })
	local ids = {}
	for _, n in d.doc.children do
		table.insert(ids, n.id)
	end
	eq(table.concat(ids, ""), "bxay", "a passes b, page two's slots untouched")
	ok(not pcall(run, d, { { op = "order", ids = { "a", "x" }, to = "front" } }), "one page")
end)

test("flip toggles, mirrors a group, and twice is the original", function()
	local d = screen()
	run(d, { { op = "flip", ids = { "T", "R" }, axis = "x" } })
	local t, r = find(d, "T"), find(d, "R")
	eq(t.flipX, true)
	eq(r.flipX, true)
	-- pair bounds x 10..70 (absolute 130..190): T (10..50 wide 40) mirrors to 30..70
	near(t.x, 30, "T mirrored")
	near(r.x, 10, "R mirrored")
	run(d, { { op = "flip", ids = { "T", "R" }, axis = "x" } })
	eq(find(d, "T").flipX, nil, "toggled off")
	near(find(d, "T").x, 10, "back")
	near(find(d, "R").x, 40, "back")
	run(d, { { op = "flip", ids = { "R" }, axis = "y" } })
	eq(find(d, "R").flipY, true)
	near(find(d, "R").y, 50, "alone: in place")
end)

test("rotate 90 four times returns to the start", function()
	local d = screen()
	for _ = 1, 4 do
		run(d, { { op = "rotate90", ids = { "R", "T" }, by = -90 } })
	end
	near(find(d, "R").x, 40)
	near(find(d, "R").y, 50)
	eq(find(d, "R").rotation, nil, "no rotation left")
	run(d, { { op = "rotate90", ids = { "R" }, by = 90 } })
	eq(find(d, "R").rotation, 90)
end)

test("root-level group, paste and reparent keep pages", function()
	local d = design({
		{ id = "a", type = "rectangle", x = 0, y = 0, width = 10, height = 10, page = "p2" },
		{ id = "b", type = "rectangle", x = 20, y = 0, width = 10, height = 10, page = "p2" },
		{ id = "S", type = "frame", x = 0, y = 0, width = 100, height = 100, page = "p1", children = {
			{ id = "k", type = "rectangle", x = 1, y = 1, width = 5, height = 5 } } },
	}, { pages = { { id = "p1", name = "One" }, { id = "p2", name = "Two" } } })
	local made = run(d, { { op = "wrap", ids = { "a", "b" }, as = "group" } })
	local g = find(d, made[1])
	eq(g.page, "p2", "group on the layers' page")
	eq(find(d, "a").page, nil, "nested layers drop page")
	run(d, { { op = "reparent", ids = { "k" }, parent = "__null" } })
	eq(find(d, "k").page, "p1", "out of S stays on S's page")
	local clip = clip_of(d, { "k" })
	local pasted = run(d, { { op = "paste", clip = clip, page = "p2" } })
	eq(find(d, pasted[1]).page, "p2", "paste lands on the current page")
	local dup = run(d, { { op = "duplicate", ids = { "k" } } })
	eq(find(d, dup[1]).page, "p1", "duplicate beside it")
end)

test("ops without pages leave documents alone", function()
	local d = screen()
	local made = run(d, { { op = "wrap", ids = { "G" }, as = "group" } })
	eq(find(d, made[1]).page, nil)
	eq(d.doc.pages, nil)
end)

-- ── turned parents (rotated ancestors) ───────────────────────────────────

local Arr = require("./engine/p05_arrange")
local function wb(d: any, ids: { string }): any
	return Arr.world_bounds(Edit.draft(d), ids)
end
local function turned(rot: number, child_rot: number?): any
	return design({
		{ id = "P", type = "frame", name = "Turned", x = 300, y = 200, width = 200, height = 120, rotation = rot, children = {
			{ id = "C", type = "rectangle", name = "Chip", x = 20, y = 30, width = 40, height = 20, rotation = child_rot },
			{ id = "E", type = "rectangle", name = "Edge", x = 120, y = 60, width = 30, height = 30 },
		} },
		{ id = "Q", type = "frame", name = "Plain", x = 0, y = 0, width = 100, height = 100, children = {} },
	})
end

test("scale inside a turned frame keeps the anchor fixed on the board", function()
	for _, rot in { 30, 90, -45 } do
		local d = turned(rot)
		local b0 = wb(d, { "C" })
		run(d, { { op = "scale", ids = { "C" }, factor = 2, anchor = "tl" } })
		local b1 = wb(d, { "C" })
		near(b1.x, b0.x, `{rot}: left kept`)
		near(b1.y, b0.y, `{rot}: top kept`)
		near(b1.w, b0.w * 2, `{rot}: width doubled`)
		near(b1.h, b0.h * 2, `{rot}: height doubled`)
		eq(find(d, "C").width, 80)
	end
end)

test("scale about a board point (the handle drag's `at`)", function()
	local d = turned(30)
	local b0 = wb(d, { "C", "E" })
	local at = { b0.x + b0.w, b0.y }
	run(d, { { op = "scale", ids = { "C", "E" }, factor = 0.5, at = at } })
	local b1 = wb(d, { "C", "E" })
	near(b1.x + b1.w, at[1], "the point stays")
	near(b1.y, at[2], "the point stays")
	near(b1.w, b0.w * 0.5, "half as wide")
	ok(not pcall(run, d, { { op = "scale", ids = { "C" }, factor = 2, at = { "x", 1 } } }), "a bad point is refused")
end)

test("flip inside a turned frame mirrors on the board, twice is the original", function()
	local d = turned(30)
	local c0 = table.clone(find(d, "C"))
	local b0 = wb(d, { "C" })
	run(d, { { op = "flip", ids = { "C" }, axis = "x" } })
	local c = find(d, "C")
	eq(c.flipX, true)
	near(c.rotation, -60, "mirrored about the board's vertical: -r - 2 * parent")
	local b1 = wb(d, { "C" })
	near(b1.x, b0.x, "alone: in place")
	near(b1.y, b0.y, "alone: in place")
	run(d, { { op = "flip", ids = { "C" }, axis = "x" } })
	c = find(d, "C")
	eq(c.flipX, nil, "toggled off")
	eq(c.rotation, nil, "rotation back")
	near(c.x, c0.x, "x back")
	near(c.y, c0.y, "y back")
end)

test("rotate 90 inside a turned frame turns about the board centre", function()
	local d = turned(30)
	local b0 = wb(d, { "C" })
	run(d, { { op = "rotate90", ids = { "C" }, by = 90 } })
	local b1 = wb(d, { "C" })
	near(b1.x + b1.w / 2, b0.x + b0.w / 2, "centre x kept")
	near(b1.y + b1.h / 2, b0.y + b0.h / 2, "centre y kept")
	eq(find(d, "C").rotation, 90)
end)

-- ── the Layers tree's drop ───────────────────────────────────────────────

local function kids(d: any, id: string?): string
	local list = if id then find(d, id).children else d.doc.children
	local out = {}
	for _, n in list do
		table.insert(out, n.id)
	end
	return table.concat(out, ",")
end
local function stack(): any
	return design({
		{ id = "S", type = "frame", x = 0, y = 0, width = 400, height = 400, children = {
			{ id = "A", type = "rectangle", x = 10, y = 10, width = 10, height = 10 },
			{ id = "B", type = "rectangle", x = 30, y = 10, width = 10, height = 10 },
			{ id = "C", type = "rectangle", x = 50, y = 10, width = 10, height = 10 },
			{ id = "D", type = "rectangle", x = 70, y = 10, width = 10, height = 10 },
			{ id = "F", type = "frame", layout = "vertical", x = 100, y = 100, width = 100, height = 200, children = {
				{ id = "x", type = "rectangle", width = 10, height = 10 },
				{ id = "y", type = "rectangle", width = 10, height = 10 },
				{ id = "z", type = "rectangle", width = 10, height = 10 },
			} },
		} },
	})
end

test("tree drop: several layers above a free sibling, their order kept", function()
	local d = stack()
	-- the tree lists S's children F, D, C, B, A; A and C dragged above D
	run(d, { { op = "layers_move", ids = { "C", "A" }, target = "D", where = "before" } })
	eq(kids(d, "S"), "B,D,A,C,F", "above D in paint order, A under C as before")
	near(find(d, "A").x, 10, "a reorder keeps x")
	run(d, { { op = "layers_move", ids = { "D" }, target = "A", where = "after" } })
	eq(kids(d, "S"), "B,D,A,C,F", "below A = just under it")
	run(d, { { op = "layers_move", ids = { "F" }, target = "B", where = "after" } })
	eq(kids(d, "S"), "F,B,D,A,C", "to the bottom")
end)

test("tree drop: a flex parent's rows as written", function()
	local d = stack()
	run(d, { { op = "layers_move", ids = { "z" }, target = "x", where = "before" } })
	eq(kids(d, "F"), "z,x,y")
	run(d, { { op = "layers_move", ids = { "z", "x" }, target = "y", where = "after" } })
	eq(kids(d, "F"), "y,z,x")
end)

test("tree drop: into a frame and out of a turned one, kept on the board", function()
	local d = stack()
	local b0 = wb(d, { "A" })
	run(d, { { op = "layers_move", ids = { "A" }, target = "F", where = "in" } })
	eq(kids(d, "F"), "x,y,z,A", "into F, last")
	local d2 = turned(30)
	local c0 = wb(d2, { "C" })
	run(d2, { { op = "layers_move", ids = { "C" }, target = "Q", where = "after" } })
	eq(find(d2, "C").rotation, 30, "the parent's turn carried over")
	local c1 = wb(d2, { "C" })
	near(c1.x, c0.x, "same place on the board")
	near(c1.y, c0.y, "same place on the board")
	ok(b0 ~= nil)
end)

test("tree drop refuses what can't be", function()
	local d = stack()
	local function refused(op: any, what: string)
		local before = U.deep_copy(d.doc)
		local okr, err = pcall(run, d, { op })
		ok(not okr, what .. " refused")
		eq(kids(d, "S"), "A,B,C,D,F", what .. ": nothing changed")
		ok(type(err) == "string" and #err > 0, what .. ": says why")
		d.doc = before
	end
	refused({ op = "layers_move", ids = { "F" }, target = "x", where = "before" }, "into itself")
	refused({ op = "layers_move", ids = { "A" }, target = "A", where = "before" }, "next to itself")
	refused({ op = "layers_move", ids = { "A" }, target = "B", where = "in" }, "into a rectangle")
	refused({ op = "layers_move", ids = { "A" }, target = "B", where = "middle" }, "a bad place")
	refused({ op = "layers_move", ids = { "I/k" }, target = "B", where = "before" }, "an Instance's inside")
end)

test("tree drop at the top level keeps the target's page", function()
	local d = design({
		{ id = "S", type = "frame", x = 0, y = 0, width = 100, height = 100, page = "p1", children = {
			{ id = "k", type = "rectangle", x = 5, y = 5, width = 5, height = 5 } } },
		{ id = "T", type = "frame", x = 0, y = 0, width = 100, height = 100, page = "p2", children = {} },
	}, { pages = { { id = "p1", name = "One" }, { id = "p2", name = "Two" } } })
	run(d, { { op = "layers_move", ids = { "k" }, target = "S", where = "before" } })
	eq(find(d, "k").page, "p1", "next to S: on S's page")
	run(d, { { op = "layers_move", ids = { "k" }, target = "T", where = "in" } })
	eq(find(d, "k").page, nil, "nested: no page")
end)

print(`p05_arrange: {passed} passed, {failures} failed`)
if failures > 0 then
	error("p05_arrange tests failed")
end
