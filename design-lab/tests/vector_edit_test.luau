--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 07 gestures end to end, headless: tab/vector_edit.luau driven by
-- pointer and key events as the board sends them, its edits run by the real
-- engine (engine/edit + engine/ops + engine/vector_op) on an in-memory
-- Design, the index rebuilt from the file after each edit as the scene does.
-- tests/vector_pen_test.py copies this file into a private assembled plugin
-- (requires resolve from there) and runs it.

local Edit = require("./engine/edit")
local Ops = require("./engine/ops")
local DesignFile = require("./engine/design_file")
local VE = require("./tab/vector_edit")
local V = require("./tab/vector_path")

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
-- A block that needs a later part of the lane: SKIP (not a failure) when
-- the plugin under test predates it (tests/vector_acceptance.py runs this
-- suite against other lanes' combined outputs).
local function needs(what, ok)
	if not ok then
		print("SKIP " .. what)
	end
	return ok
end
local function close(a, b, eps)
	return a ~= nil and b ~= nil and math.abs(a - b) <= (eps or 1e-6)
end

-- A small state like zgx's.
local function state(v)
	local s = { v = v }
	function s:peek()
		return self.v
	end
	function s:get()
		return self.v
	end
	function s:set(x)
		self.v = x
	end
	return s
end

-- The Design, its scene index and the world around the controller --------------------------

local design = { did = "d1", name = "t", version = 1, doc = { children = {} } }
local root_v = 1
local index = { by = {} }
local sent = {}
local timers = {}
local toasts = {}
local clock = 0
local selection = {}

local function find(id)
	local function walk(list)
		for _, n in list do
			if n.id == id then
				return n
			end
			if n.children then
				local f = walk(n.children)
				if f then
					return f
				end
			end
		end
		return nil
	end
	return walk(design.doc.children)
end

-- scene.luau's map: translate(x, y) then rotate(-rot) (top-left), flips about the centre.
local function node_m(n)
	local a = math.rad(-(tonumber(n.rotation) or 0))
	local m = { a = math.cos(a), b = math.sin(a), c = -math.sin(a), d = math.cos(a), e = tonumber(n.x) or 0, f = tonumber(n.y) or 0 }
	if n.flipX or n.flipY then
		local w, h = tonumber(n.width) or 0, tonumber(n.height) or 0
		local sx, sy = if n.flipX then -1 else 1, if n.flipY then -1 else 1
		local fl = { a = sx, b = 0, c = 0, d = sy, e = w / 2 - sx * w / 2, f = h / 2 - sy * h / 2 }
		m = VE.compose(m, fl)
	end
	return m
end

local function reindex()
	index = { by = {} }
	for _, n in design.doc.children do
		local shape = nil
		if n.type == "path" then
			local vb = n.viewBox
			shape = { k = "path", d = n.geometry or "", vb = if vb then { x = vb[1], y = vb[2], w = vb[3], h = vb[4] } else nil, rule = n.fillRule or "nonzero" }
		elseif n.type == "rectangle" then
			shape = { k = "rect" }
		elseif n.type == "ellipse" then
			shape = { k = "ellipse" }
		end
		index.by[n.id] = { id = n.id, root = 1, m = node_m(n), it = { t = n.type, box = { w = n.width, h = n.height }, shape = shape } }
	end
end

local function run(ops)
	local draft = Edit.draft(design)
	local ok, made = pcall(Ops.run, draft, ops)
	if not ok then
		return false, if type(made) == "table" and made.draft_error then made.draft_error else tostring(made)
	end
	root_v += 1
	reindex()
	return true, made
end

local live_now = nil
local tool = state("move")
local env = {
	ui = {
		now = function()
			return clock
		end,
		after = function(_ms, fn)
			table.insert(timers, fn)
		end,
		path = function()
			local p = { ops = {} }
			local function rec(name)
				return function(self, ...)
					table.insert(self.ops, { name, ... })
					return self
				end
			end
			p.move, p.line, p.cubic, p.close, p.ellipse, p.rect = rec("move"), rec("line"), rec("cubic"), rec("close"), rec("ellipse"), rec("rect")
			return p
		end,
	},
	ix = function()
		return index
	end,
	view = function()
		return { x = 0, y = 0, zoom = 1 }
	end,
	root_v = function()
		return root_v
	end,
	send = function(ops, label, opts)
		table.insert(sent, { ops = ops, label = label })
		local ok, res = run(ops)
		if opts and opts.done then
			opts.done(ok, res)
		end
		if not ok then
			print("edit failed: " .. tostring(res))
		end
	end,
	insert = function(node, parent, x, y, label, after)
		local ok, made = run({ { op = "insert", node = node, parent = if parent ~= "" then parent else nil, at = { x = x, y = y } } })
		table.insert(sent, { label = label, inserted = node, at = { x, y } })
		if ok and after then
			after(made)
		end
	end,
	drop_target = function()
		return ""
	end,
	select = function(ids)
		selection = ids
	end,
	sel = function()
		return selection
	end,
	live = function(per)
		live_now = per
	end,
	tool = tool,
	cursor = state("default"),
	source = {
		node = function(id, done)
			local n = find(id)
			done(if n then { node = DesignFile and table.clone(n) } else nil)
		end,
	},
	toast = function(title)
		table.insert(toasts, title)
	end,
	rev = state(0),
}
local ctl = VE.new(env)

local function ev(x, y, mods)
	local e = { local_x = x, local_y = y }
	for k, v in mods or {} do
		e[k] = v
	end
	return e
end
local function flush()
	for _ = 1, 4 do
		local list = timers
		timers = {}
		for _, fn in list do
			fn()
		end
	end
end
-- A press, optional drags and a release at Canvas points (view at 0, zoom 1).
local function gesture(x, y, mods, moves)
	clock += 1000
	local took = ctl.press(ev(x, y, mods), x, y)
	for _, m in moves or {} do
		ctl.move(ev(m[1], m[2], mods), m[1], m[2])
	end
	ctl.release(ev(x, y))
	flush()
	ctl.sync()
	flush()
	return took
end
local function key(k, mods)
	local e = { key = k }
	for a, b in mods or {} do
		e[a] = b
	end
	local r = ctl.key(e, selection)
	flush()
	ctl.sync()
	flush()
	return r
end
-- A node's anchors on the Canvas, as drawn.
-- A node of a file export by id (pages wrap the roots).
local function design_file_find(list, pid)
	for _, n in list or {} do
		if n.id == pid then
			return n
		end
		local f = design_file_find(n.children, pid)
		if f then
			return f
		end
	end
	return nil
end
local function anchors(id)
	local n = find(id)
	local path = V.parse(n.geometry)
	local vb = V.view_of(n.viewBox, n.width, n.height)
	local m = VE.compose(node_m(n), V.to_box(vb, n.width, n.height))
	local out = {}
	for _, c in path.contours do
		for _, p in c.pts do
			local x, y = VE.ap(m, p.x, p.y)
			table.insert(out, { x, y })
		end
	end
	return out
end

-- 045/046: drawing with the pen -----------------------------------------------------------
tool:set("pen")
check("pen takes the press", gesture(10.25, 10.5))
gesture(100, 10, nil, { { 110, 20 }, { 130, 40 } }) -- (drag: symmetric handles)
gesture(100.75, 100)
check("drafting", ctl.drafting())
-- Backspace takes the last point back, then it's placed again
key("Backspace")
check("backspace removes last", #ctl.session().path.contours[1].pts == 2)
gesture(100.75, 100)
gesture(10.25, 10.5) -- the first point: closes
check("closed and finished", not ctl.active() and #design.doc.children == 1, #design.doc.children)
local drawn = design.doc.children[1]
check("a path", drawn and drawn.type == "path" and drawn.name == "Vector")
check("cubic segment", drawn and string.find(drawn.geometry, "C", 1, true) ~= nil, drawn and drawn.geometry)
check("closed geometry", drawn and string.find(drawn.geometry, "Z", 1, true) ~= nil)
check("subpixel position", drawn and (drawn.x % 1 ~= 0 or string.find(drawn.geometry, "%.75") ~= nil), drawn and `{drawn.x} {drawn.geometry}`)
check("closed gets a fill", drawn and drawn.fill == "#D9D9D9")
check("tool back to move", tool:peek() == "move")
check("drawn path selected", selection[1] == drawn.id)
local pts0 = anchors(drawn.id)
check("first anchor where clicked", close(pts0[1][1], 10.25, 1e-3) and close(pts0[1][2], 10.5, 1e-3), `{pts0[1][1]},{pts0[1][2]}`)
check("mirrored handles from the drag", (function()
	local p = V.parse(drawn.geometry).contours[1].pts[2]
	return V.point_mode(p) == "mirror"
end)())
check("one undo step for the drawing", sent[#sent].label == "Draw path")

-- an open path: Enter finishes
tool:set("pen")
gesture(300, 300)
gesture(340, 300)
key("Enter")
check("open path", #design.doc.children == 2 and not string.find(design.doc.children[2].geometry, "Z", 1, true))
check("open path stroked, no fill", design.doc.children[2].fill == nil and design.doc.children[2].stroke ~= nil)
-- a lone point is dropped
tool:set("pen")
gesture(500, 500)
key("Escape")
check("single point dropped", #design.doc.children == 2)

-- 047: point editing -----------------------------------------------------------------------
local id = drawn.id
selection = { id }
check("Enter edits points", key("Enter") and ctl.editing_id() == id)
check("loaded", ctl.session().path ~= nil and V.count_points(ctl.session().path) == 3)
-- marquee picks points
gesture(0, 0, nil, { { 50, 50 } })
check("marquee", ctl.selection_counts() == 1)
-- Ctrl+A
key("a", { cmd = true })
check("select all", ctl.selection_counts() == 3)
-- drag one point; the others stay put on the board
gesture(700, 700) -- (empty: clears the point selection)
local before = anchors(id)
local p3 = before[3]
gesture(p3[1], p3[2], nil, { { p3[1] + 20, p3[2] + 30 } })
local after = anchors(id)
check("moved point", close(after[3][1], p3[1] + 20, 1e-3) and close(after[3][2], p3[2] + 30, 1e-3), `{after[3][1]},{after[3][2]}`)
check("others stay (auto refit)", close(after[1][1], before[1][1], 1e-3) and close(after[2][2], before[2][2], 1e-3))
check("box grew", find(id).height > drawn.height - 1e-9)
check("one vector edit", sent[#sent].ops[1].op == "vector" and sent[#sent].label == "Move points")
check("live preview until the scene", live_now ~= nil and live_now[1].shapes[id] ~= nil)
check("auto viewBox kept for the file format", find(id)[SavedNames.KEY] and find(id)[SavedNames.KEY].keep and find(id)[SavedNames.KEY].keep.viewBox ~= nil)
-- the file format export writes no viewBox for an auto path
do
	local out = DesignFile.toDesignFile(design.doc)
	local pn = out and design_file_find(out.children, id)
	check("the file format export: auto viewBox", pn and pn.viewBox == nil and pn.geometry ~= nil, pn and pn.viewBox and table.concat(pn.viewBox, ","))
end
-- Shift+click adds, a click on a selected one of several selects it alone
local a1 = anchors(id)
gesture(a1[1][1], a1[1][2])
gesture(a1[2][1], a1[2][2], { shift = true })
check("shift adds", ctl.selection_counts() == 2)
-- arrows nudge, one edit after a pause
local b2 = anchors(id)
key("ArrowRight", {})
key("ArrowRight", { shift = true })
local n2 = anchors(id)
check("nudge", close(n2[1][1], b2[1][1] + 11, 1e-3) and close(n2[2][1], b2[2][1] + 11, 1e-3), `{n2[1][1]} {b2[1][1]}`)
check("nudge label", sent[#sent].label == "Nudge points")

-- 049: smooth and corner, handles
local a3 = anchors(id)
clock += 5000
gesture(a3[1][1], a3[1][2])
gesture(a3[1][1], a3[1][2], { clicks = 2 }) -- double-click
local pts = V.parse(find(id).geometry).contours[1].pts
check("double-click smooths", V.point_mode(pts[1]) == "mirror", V.point_mode(pts[1]))
check("smooth label", sent[#sent].label == "Smooth point")
-- drag its out handle with Alt: free
local sess = ctl.session()
local hk = nil
for k in ctl.shown_handles() do
	if string.find(k, "^1:1:out") then
		hk = k
	end
end
check("handles shown for the selected point", hk ~= nil)
do
	local p = sess.path.contours[1].pts[1]
	local m = VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height))
	local hx, hy = VE.ap(m, p.ox, p.oy)
	gesture(hx, hy, { alt = true }, { { hx + 15, hy - 10 } })
	local q = V.parse(find(id).geometry).contours[1].pts[1]
	check("alt breaks symmetry", V.point_mode(q) == "free", V.point_mode(q))
	check("handle label", sent[#sent].label == "Move handle")
end
-- inspector: point type
ctl.set_mode("mirror")
check("set mirror", V.point_mode(V.parse(find(id).geometry).contours[1].pts[1]) == "mirror")
ctl.set_mode("straight")
check("set corner", V.point_mode(V.parse(find(id).geometry).contours[1].pts[1]) == "straight")
clock += 5000
-- Ctrl+drag a point pulls symmetric handles
do
	local a = anchors(id)
	gesture(a[3][1], a[3][2], { ctrl = true }, { { a[3][1] + 30, a[3][2] } })
	local q = V.parse(find(id).geometry).contours[1].pts[3]
	check("ctrl pulls symmetric", V.point_mode(q) == "mirror" and sent[#sent].label == "Pull handles", V.point_mode(q))
end

-- 050: bend, isolate, straighten ------------------------------------------------------------
do
	-- segment 3 runs from point 3 back to point 1 (closing)
	local path = V.parse(find(id).geometry)
	local m = VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height))
	local sp = V.transform(path, m)
	local q = V.bezier(sp.contours[1], 3)
	local mx, my = V.eval(q, 0.5)
	clock += 5000
	gesture(mx, my, { ctrl = true }, { { mx + 10, my + 25 } })
	local bent = V.transform(V.parse(find(id).geometry), VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height)))
	local nr = V.nearest(bent, mx + 10, my + 25)
	check("bend through the pointer", nr and nr.d < 0.05, nr and nr.d)
	check("bend label", sent[#sent].label == "Bend segment")
	local a = anchors(id)
	check("bend keeps anchors", close(a[1][1], anchors(id)[1][1]) and #a == 3)
	-- Ctrl+double-click straightens it
	local nb = V.nearest(bent, mx + 10, my + 25)
	clock += 5000
	gesture(nb.x, nb.y)
	gesture(nb.x, nb.y, { ctrl = true, clicks = 2 })
	local c = V.parse(find(id).geometry).contours[1]
	check("straighten", c.pts[3].ox == nil and c.pts[1].ix == nil and sent[#sent].label == "Straighten segment", find(id).geometry)
end
-- bend without moving neighbours (Ctrl+Alt)
do
	ctl.select_all()
	ctl.set_mode("mirror")
	local path = V.parse(find(id).geometry)
	local before_out = path.contours[1].pts[2].ox
	local m = VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height))
	local sp = V.transform(path, m)
	local q = V.bezier(sp.contours[1], 1)
	local mx, my = V.eval(q, 0.5)
	clock += 5000
	gesture(mx, my, { ctrl = true, alt = true }, { { mx, my - 20 } })
	local after_p = V.parse(find(id).geometry).contours[1].pts[2]
	check("isolated bend keeps the neighbour handle", close(after_p.ox, before_out, 1e-3), `{after_p.ox} {before_out}`)
end

-- 048: insert, delete, cut, join -----------------------------------------------------------
do
	local path = V.parse(find(id).geometry)
	local m = VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height))
	local sp = V.transform(path, m)
	local q = V.bezier(sp.contours[1], 2)
	local mx, my = V.eval(q, 0.4)
	local before_shape = V.clone(sp)
	clock += 5000
	gesture(mx, my, { alt = true })
	local after_sp = V.transform(V.parse(find(id).geometry), VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height)))
	check("alt+click inserts", V.count_points(after_sp) == 4 and sent[#sent].label == "Insert point", V.count_points(after_sp))
	local same = true
	for s = 0, 10 do
		local x, y = V.eval(V.bezier(before_shape.contours[1], 2), s / 10)
		if V.nearest(after_sp, x, y).d > 1e-3 then
			same = false
		end
	end
	check("insert keeps the curve", same)
	key("Delete")
	check("delete point keeps closed", V.count_points(V.parse(find(id).geometry)) == 3 and string.find(find(id).geometry, "Z", 1, true) ~= nil and sent[#sent].label == "Delete points")
	-- X cuts at a point: the closed path opens
	key("x")
	check("cut mode", ctl.session().cut == true)
	local a = anchors(id)
	clock += 5000
	gesture(a[2][1], a[2][2])
	local g = find(id).geometry
	check("cut opens", not string.find(g, "Z", 1, true) and V.count_points(V.parse(g)) == 4 and sent[#sent].label == "Cut path", g)
	key("Escape") -- leaves cut mode, stays editing
	check("esc leaves cut", ctl.session() and not ctl.session().cut)
	-- Ctrl+J with the open contour selected closes it again (coincident ends merge)
	key("a", { cmd = true })
	key("j", { cmd = true })
	local g2 = find(id).geometry
	check("join closes", string.find(g2, "Z", 1, true) ~= nil and V.count_points(V.parse(g2)) == 3 and sent[#sent].label == "Join points", g2)
	-- deleting a segment opens it, Ctrl+D duplicates points
	local sp2 = V.transform(V.parse(g2), VE.compose(node_m(find(id)), V.to_box(V.view_of(find(id).viewBox, find(id).width, find(id).height), find(id).width, find(id).height)))
	local sx, sy = V.eval(V.bezier(sp2.contours[1], 1), 0.5)
	clock += 5000
	gesture(sx, sy)
	key("Backspace")
	check("delete segment opens", not string.find(find(id).geometry, "Z", 1, true) and sent[#sent].label == "Delete segments", find(id).geometry)
	key("a", { cmd = true })
	key("d", { cmd = true })
	check("duplicate points", #V.parse(find(id).geometry).contours == 2 and sent[#sent].label == "Duplicate points")
	-- the pen continues an open end
	tool:set("pen")
	local ends = anchors(id)
	local last = ends[#ends]
	gesture(last[1], last[2])
	check("pen resumes from an end", ctl.drafting())
	gesture(last[1] + 40, last[2] + 40)
	key("Enter")
	check("pen added a point to the path", V.count_points(V.parse(find(id).geometry)) == #ends + 1 and sent[#sent].label == "Draw path")
end

-- 051: winding and viewBox ------------------------------------------------------------------
do
	ctl.set_rule("evenodd")
	check("even-odd", find(id).fillRule == "evenodd" and sent[#sent].label == "Winding")
	ctl.set_rule("nonzero")
	check("nonzero clears", find(id).fillRule == nil)
	ctl.set_auto(false)
	check("fixed marked", find(id)[SavedNames.KEY] and find(id)[SavedNames.KEY].vbFixed == true and (find(id)[SavedNames.KEY].keep == nil or find(id)[SavedNames.KEY].keep.viewBox == nil))
	local vb0 = table.clone(find(id).viewBox)
	local w0 = find(id).width
	local a = anchors(id)
	clock += 5000
	gesture(a[1][1], a[1][2], nil, { { a[1][1] - 200, a[1][2] } })
	check("fixed keeps viewBox and box", find(id).viewBox[3] == vb0[3] and find(id).width == w0)
	check("is_auto sees fixed", not V.is_auto(find(id)))
	local out = DesignFile.toDesignFile(design.doc)
	local pn = out and design_file_find(out.children, id)
	check("the file format export keeps a fixed viewBox", pn and type(pn.viewBox) == "table")
	ctl.set_auto(true)
	check("auto refits", find(id).viewBox[3] ~= vb0[3] and V.is_auto(find(id)))
end

-- leaving the mode ---------------------------------------------------------------------------
key("Escape")
check("esc exits", not ctl.active() and selection[1] == id)

-- shapes become paths in place -----------------------------------------------------------
do
	run({ { op = "insert", node = { type = "rectangle", name = "Card", width = 100, height = 60, cornerRadius = 12, fill = "#ff0000" }, at = { x = 400, y = 50 } } })
	local rect = design.doc.children[#design.doc.children]
	local rid = rect.id
	reindex()
	selection = { rid }
	check("double-click enters a shape", (function()
		clock += 5000
		return ctl.enter(rid)
	end)())
	check("shape points", V.count_points(ctl.session().path) == 8)
	-- drag the top-left corner's first point
	local path = ctl.session().path
	local p = path.contours[1].pts[1]
	local cx, cy = 400 + p.x, 50 + p.y
	local others = {}
	for i = 2, 8 do
		local q = path.contours[1].pts[i]
		table.insert(others, { 400 + q.x, 50 + q.y })
	end
	-- (5 left keeps clear of the snap guide at the left edge)
	gesture(cx, cy, nil, { { cx - 5, cy - 10 } })
	local n = find(rid)
	local now = anchors(rid)
	local stay = #now == 8
	for k = 2, 8 do
		if not (close(now[k][1], others[k - 1][1], 1e-3) and close(now[k][2], others[k - 1][2], 1e-3)) then
			stay = false
		end
	end
	check("converted corners stay on the board", stay)
	check("dragged corner point", close(now[1][1], cx - 5, 1e-3) and close(now[1][2], cy - 10, 1e-3), `{now[1][1]},{now[1][2]}`)
	check("converted in place", n and n.type == "path" and n.id == rid and n.name == "Card" and n.fill == "#ff0000", n and n.type)
	check("shape keys gone", n and n.cornerRadius == nil)
	check("position follows the refit", n and n.x <= 400 and close(n.y, 40, 1e-3), n and `{n.x},{n.y}`)
	key("Escape")
end

-- a rotated path keeps its points on the board ------------------------------------------
do
	run({ { op = "insert", node = { type = "path", name = "Turned", width = 40, height = 20, rotation = 30, geometry = "M0 0 L40 0 L40 20 Z", viewBox = { 0, 0, 40, 20 } }, at = { x = 600, y = 100 } } })
	local tn = design.doc.children[#design.doc.children]
	reindex()
	selection = { tn.id }
	ctl.enter(tn.id)
	local before_r = anchors(tn.id)
	local p1 = before_r[1]
	clock += 5000
	gesture(p1[1], p1[2], nil, { { p1[1] - 25, p1[2] - 15 } })
	local after_r = anchors(tn.id)
	check("rotated: moved point", close(after_r[1][1], p1[1] - 25, 1e-3) and close(after_r[1][2], p1[2] - 15, 1e-3), `{after_r[1][1]},{after_r[1][2]}`)
	check("rotated: others stay", close(after_r[2][1], before_r[2][1], 1e-3) and close(after_r[3][2], before_r[3][2], 1e-3), `{after_r[2][1]} {before_r[2][1]}`)
	key("Escape")
end

-- an undo while editing reloads the points --------------------------------------------------
do
	local tn = design.doc.children[#design.doc.children]
	selection = { tn.id }
	ctl.enter(tn.id)
	local saved = tn.geometry
	tn.geometry = "M0 0 L40 0 L20 30 L0 20 Z"
	root_v += 1
	reindex()
	ctl.sync()
	check("reloaded after an outside change", V.count_points(ctl.session().path) == 4)
	tn.geometry = saved
	reindex()
	-- another layer picked elsewhere ends the mode
	selection = { drawn.id }
	ctl.sync()
	check("selection elsewhere exits", not ctl.active() and selection[1] == drawn.id)
end

-- pixel rounding through lane 04's Cam.px ------------------------------------------------
do
	local snap = true
	-- (lane 04's own rounding when it is in this build)
	local okm, CamMath = pcall(function()
		return require("./tab/cam_math")
	end)
	local real = okm and type(CamMath) == "table" and type(CamMath.px) == "function"
	print(if real then "vector_edit: Cam.px from lane 04's cam_math" else "vector_edit: Cam.px stand-in (lane 04 not in this build)")
	VE.set_cam({
		px = function(v)
			if real then
				return CamMath.px(v, snap)
			end
			return if snap then math.floor(v + 0.5) else math.floor(v * 100 + 0.5) / 100
		end,
		snap_objects = function()
			return false
		end,
	})
	selection = {}
	tool:set("pen")
	gesture(600.4, 600.6)
	gesture(700.3, 600.2, nil, { { 715.37, 610.71 } })
	key("Enter")
	local pn = design.doc.children[#design.doc.children]
	local a = anchors(pn.id)
	check("pixel snap: anchors on whole points", #a == 2 and a[1][1] == 600 and a[1][2] == 601 and a[2][1] == 700 and a[2][2] == 600, a[1] and `{a[1][1]},{a[1][2]} {a[2] and a[2][1]},{a[2] and a[2][2]}`)
	check("pixel snap: handles keep fractions", string.find(pn.geometry, "%.", 1) ~= nil, pn.geometry)
	-- dragging a point lands it on the grid; snapping to points off
	selection = { pn.id }
	key("Enter")
	gesture(800, 800) -- (clears the point selection)
	gesture(700, 600, nil, { { 690.3, 590.8 } })
	local a2 = anchors(pn.id)
	check("pixel snap: dragged anchor whole", a2[2] and a2[2][1] == 690 and a2[2][2] == 591, a2[2] and `{a2[2][1]},{a2[2][2]}`)
	check("pixel snap: other anchor stays", a2[1] and a2[1][1] == 600 and a2[1][2] == 601)
	key("Escape")
	-- preference off: hundredths kept
	snap = false
	tool:set("pen")
	gesture(620.257, 640.123)
	gesture(660.5, 640)
	key("Enter")
	local pf = design.doc.children[#design.doc.children]
	local b = anchors(pf.id)
	check("pixel snap off: hundredths kept", b[1] and close(b[1][1], 620.26, 1e-6) and close(b[1][2], 640.12, 1e-6), b[1] and `{b[1][1]},{b[1][2]}`)
	VE.set_cam(nil)
end

-- errors ----------------------------------------------------------------------------------
do
	local ok, err = run({ { op = "vector", id = drawn.id, geometry = "M0 0 Lx" } })
	check("bad geometry refused", not ok and string.find(err, "parse", 1, true) ~= nil, err)
	local ok2 = run({ { op = "vector", id = drawn.id, viewBox = { 0, 0, -1, 5 } } })
	check("bad viewBox refused", not ok2)
	run({ { op = "insert", node = { type = "text", content = "hi" }, at = { x = 0, y = 0 } } })
	local tx = design.doc.children[#design.doc.children]
	local ok3, err3 = run({ { op = "vector", id = tx.id, geometry = "M0 0 L1 1" } })
	check("text refused", not ok3, err3)
	local ok4 = run({ { op = "vector", id = "a/b", geometry = "M0 0 L1 1" } })
	check("inside an instance refused", not ok4)
	reindex()
	check("text not editable", not ctl.enter(tx.id))
	if needs("instance guards (VE.editable_item)", VE.editable_item ~= nil) then
	-- an Instance shows its Component's resolved type on the board; its points
	-- (the Component's, maybe a linked library's) aren't edited through it
	local box = { w = 10, h = 10 }
	index.by["i1"] = { id = "i1", root = 1, m = node_m({}), it = { t = "rectangle", inst = "c1", box = box, shape = { k = "rect" } } }
	index.by["i2"] = { id = "i2", root = 1, m = node_m({}), it = { t = "instance", box = box } }
	index.by["i1/p"] = { id = "i1/p", root = 1, m = node_m({}), it = { t = "path", box = box, shape = { k = "path", d = "M0 0 L1 1" } } }
	check("instance not editable", not ctl.enter("i1") and not ctl.active())
	check("instance says detach", toasts[#toasts] == "Detach the instance to edit its points", toasts[#toasts])
	check("missing instance not editable", not ctl.enter("i2") and toasts[#toasts] == "This instance's component is missing", toasts[#toasts])
	check("inside an instance not editable", not ctl.enter("i1/p") and not ctl.active())
	check("Enter on an instance does nothing", not ctl.key({ key = "Enter" }, { "i1" }) and not ctl.active())
	check("Enter on a missing instance does nothing", not ctl.key({ key = "Enter" }, { "i2" }) and not ctl.active())
	check("a Component's own layer is editable", (VE.editable_item("c1r", { t = "rectangle", comp = true })))
	check("a plain path is editable", (VE.editable_item("p", { t = "path" })))
	end
	reindex()
end

-- 046 closing curve, 046/049 Shift on a handle, 048 a handle deleted alone --------------
do
	key("Escape")
	selection = {}
	tool:set("pen")
	local n0 = #design.doc.children
	clock += 5000
	gesture(900, 900)
	clock += 5000
	gesture(1000, 900)
	clock += 5000
	gesture(950, 980)
	clock += 5000
	-- back on the first point with a drag: closes, and the drag shapes the closing curve
	gesture(900, 900, nil, { { 910, 880 }, { 920, 860 } })
	local nd = design.doc.children[#design.doc.children]
	check("closing drag makes one more path", #design.doc.children == n0 + 1 and nd.type == "path", #design.doc.children)
	local cp = V.parse(nd.geometry).contours[1]
	check("closing drag closes", cp.closed == true and #cp.pts == 3, nd.geometry)
	local p1 = cp.pts[1]
	check("closing drag shapes the closing curve", p1.ix ~= nil and p1.ox ~= nil and V.point_mode(p1) == "mirror", V.point_mode(p1))
	local function map(nid)
		local n = find(nid)
		return VE.compose(node_m(n), V.to_box(V.view_of(n.viewBox, n.width, n.height), n.width, n.height))
	end
	local m = map(nd.id)
	local ox, oy = VE.ap(m, p1.ox, p1.oy)
	check("closing handle follows the drag", close(ox, 920, 1e-3) and close(oy, 860, 1e-3), `{ox},{oy}`)
	-- edit its points; Shift on a handle drag keeps it on 45°
	selection = { nd.id }
	check("Enter edits the new path", key("Enter") and ctl.editing_id() == nd.id)
	clock += 5000
	gesture(900, 900) -- (select point 1: its handles show)
	local hx, hy = VE.ap(map(nd.id), V.parse(find(nd.id).geometry).contours[1].pts[1].ox, V.parse(find(nd.id).geometry).contours[1].pts[1].oy)
	clock += 5000
	gesture(hx, hy, { shift = true }, { { 900 + 40, 900 + 33 } })
	local q = V.parse(find(nd.id).geometry).contours[1].pts[1]
	local m2 = map(nd.id)
	local ax, ay = VE.ap(m2, q.x, q.y)
	local qx, qy = VE.ap(m2, q.ox, q.oy)
	local ang = math.deg(math.atan2(qy - ay, qx - ax))
	check("shift keeps a handle on 45°", math.abs(ang / 45 - math.floor(ang / 45 + 0.5)) < 1e-3 and sent[#sent].label == "Move handle", ang)
	-- click the handle alone and Delete: only that handle goes
	clock += 5000
	gesture(qx, qy)
	local before_n = V.count_points(V.parse(find(nd.id).geometry))
	key("Delete")
	local r = V.parse(find(nd.id).geometry).contours[1]
	check("delete a handle keeps the point", V.count_points({ contours = { r } }) == before_n and r.closed == true)
	check("delete a handle removes only it", r.pts[1].ox == nil and r.pts[1].ix ~= nil, `{tostring(r.pts[1].ox)} {tostring(r.pts[1].ix)}`)
	key("Escape")
	selection = {}
	for i = #design.doc.children, 1, -1 do
		if design.doc.children[i].id == nd.id then
			table.remove(design.doc.children, i)
		end
	end
	reindex()
end

-- reverse path direction while editing: one undo step, the selection follows -------------
if needs("reverse path direction (controller reverse)", ctl.reverse ~= nil) then
	selection = { drawn.id }
	ctl.enter(drawn.id)
	flush()
	local s = ctl.session()
	local c = s.path.contours[1]
	local n, closed = #c.pts, c.closed == true
	local before = anchors(drawn.id)
	local g0 = find(drawn.id).geometry
	s.sel = { pts = { ["1:2"] = true }, segs = {}, handles = {} }
	local nsent = #sent
	check("reverse runs", ctl.reverse())
	flush()
	check("reverse is one vector edit", #sent == nsent + 1 and sent[#sent].label == "Reverse path direction", sent[#sent] and sent[#sent].label)
	check("reverse changed the geometry", find(drawn.id).geometry ~= g0)
	local after = anchors(drawn.id)
	local same = #after == #before
	-- (contour 1 holds the selected point: only it turns; the rest stay)
	for i, p in before do
		local q = after[if i <= n then V.reversed_index(n, closed, i) else i]
		if not q or not (close(q[1], p[1], 1e-3) and close(q[2], p[2], 1e-3)) then
			same = false
		end
	end
	check("reverse keeps every anchor on the board", same)
	if #s.path.contours > 1 then
		check("other contours untouched", V.serialize({ contours = { ctl.session().path.contours[2] } }) == V.serialize({ contours = { V.parse(g0).contours[2] } }))
	end
	local want = `1:{V.reversed_index(n, closed, 2)}`
	check("selection follows the point", ctl.session() and ctl.session().sel.pts[want] == true, want)
	-- twice: back where it was
	ctl.reverse()
	flush()
	check("reversed twice is the original", find(drawn.id).geometry == g0, find(drawn.id).geometry)
	key("Escape")
	flush()
end

-- a layer's own map from the board, skew kept ------------------------------------------------
if needs("refit under any layer map (VE.own_lin)", VE.own_lin ~= nil) then
	-- parent skewed (as an import could leave it), the layer rotated 90° and flipped in x
	local pm = { a = 1, b = 0, c = 0.5, d = 1, e = 10, f = 20 }
	local own = VE.compose({ a = 0, b = -1, c = 1, d = 0, e = 5, f = 6 }, { a = -1, b = 0, c = 0, d = 1, e = 8, f = 0 })
	local n = { m = VE.compose(pm, own) }
	local l = VE.own_lin(n, { m = pm }, true, false)
	check("own map without the parent's skew", l and close(l[1], 0) and close(l[2], -1) and close(l[3], 1) and close(l[4], 0), l and table.concat(l, ","))
	local l2 = VE.own_lin({ m = VE.compose({ a = 1, b = 0, c = 0.4, d = 1, e = 0, f = 0 }, { a = 1, b = 0, c = 0, d = 1, e = 3, f = 4 }) }, nil, false, false)
	check("own skew kept", l2 and close(l2[3], 0.4) and close(l2[1], 1), l2 and table.concat(l2, ","))
	check("no map: identity", (function()
		local l3 = VE.own_lin({}, nil, false, false)
		return l3 and l3[1] == 1 and l3[4] == 1 and l3[2] == 0
	end)())
end

-- a file line (a path in the Lab, stashed as the format's "line") -------------------------------
if needs("the file format line export (V.reverse_path, VE.editable_item)", V.reverse_path ~= nil and VE.editable_item ~= nil) then
	local vu = DesignFile.fromDesignFile({ version = "2.0", children = {
		{ type = "line", id = "ln1", x = 10, y = 20, width = 100, height = 50, stroke = { thickness = 2, fill = "#000000" } },
		{ type = "line", id = "ln2", x = 10, y = 90, width = 100, height = 50, stroke = { thickness = 2, fill = "#000000" } },
	} })
	for _, n in vu.children do
		table.insert(design.doc.children, n)
	end
	reindex()
	check("a file line is editable", (VE.editable_item("ln1", index.by.ln1.it)))
	-- only its winding changes: still the format's line
	run({ { op = "vector", id = "ln2", fillRule = "evenodd" } })
	-- its points change (a bend in the middle): a path from now on
	local okl, errl = run({ { op = "vector", id = "ln1", geometry = "M0 0 L0.5 0.8 L1 1", viewBox = { 0, 0, 1, 1 }, auto = false } })
	check("line points edited", okl, errl)
	local out = DesignFile.toDesignFile(design.doc)
	local l1 = out and design_file_find(out.children, "ln1")
	local l2 = out and design_file_find(out.children, "ln2")
	check("edited line exports as a path", l1 and l1.type == "path" and type(l1.geometry) == "string" and string.find(l1.geometry, "0.8", 1, true) ~= nil, l1 and l1.type)
	check("untouched line exports as a line", l2 and l2.type == "line" and l2.geometry == nil, l2 and l2.type)
	-- reversing a line changes its points too
	local d = find("ln2")
	local p = V.parse(d.geometry)
	V.reverse_path(p)
	run({ { op = "vector", id = "ln2", geometry = V.serialize(p) } })
	local out2 = DesignFile.toDesignFile(design.doc)
	local r2 = out2 and design_file_find(out2.children, "ln2")
	check("reversed line exports as a path", r2 and r2.type == "path", r2 and r2.type)
	for i = #design.doc.children, 1, -1 do
		local id = design.doc.children[i].id
		if id == "ln1" or id == "ln2" then
			table.remove(design.doc.children, i)
		end
	end
	reindex()
end

-- an icon becomes a path in place: same box on the board, the icon's paint ---------------
if needs("icon conversion (V.from_icon)", V.from_icon ~= nil) then
	table.insert(design.doc.children, { type = "icon", id = "ic1", name = "Plus", icon = "lucide:plus", weight = 400, x = 300, y = 40, width = 48, height = 24, rotation = 30, fill = "#FF0000" })
	reindex()
	local ic = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = {
		{ d = "M4 12h16", sw = 2, nofill = true },
		{ d = "M12 4v16", sw = 2, nofill = true },
	} }
	local node = find("ic1")
	-- where the icon's points sit on the board before
	local p, st = V.from_icon(ic, 48, 24)
	local m0 = node_m(node)
	local want = {}
	for _, c in p.contours do
		for _, q in c.pts do
			local x, y = VE.ap(m0, q.x, q.y)
			table.insert(want, { x, y })
		end
	end
	local fit = V.refit(p, { 0, 0, 48, 24 }, 48, 24, true, 30, false, false)
	local ok, err = run({ { op = "vector", id = "ic1", geometry = fit.geometry, viewBox = fit.viewBox, width = fit.width, height = fit.height, dx = fit.dx, dy = fit.dy, auto = true, fillRule = st.rule, icon = { kind = st.kind, thickness = st.thickness, cap = st.cap, join = st.join } } })
	check("icon converted", ok, err)
	node = find("ic1")
	check("icon now a path, same id and name", node.type == "path" and node.name == "Plus")
	check("icon keys gone", node.icon == nil and node.weight == nil)
	check("icon colour strokes the path", node.fill == nil and node.stroke and node.stroke.fill == "#FF0000" and close(node.stroke.thickness, 2) and node.stroke.cap == "round" and node.stroke.join == "round" and node.stroke.align == "center")
	local got = anchors("ic1")
	local same = #got == #want
	for i, q in want do
		if not got[i] or not (close(got[i][1], q[1], 1e-3) and close(got[i][2], q[2], 1e-3)) then
			same = false
		end
	end
	check("icon points stay on the board (rotated)", same)
	local out = DesignFile.toDesignFile(design.doc)
	local pn = out and design_file_find(out.children, "ic1")
	check("converted icon exports as a path", pn and pn.type == "path" and pn.icon == nil and pn.iconFontName == nil, pn and pn.type)
	-- a filled icon keeps its fill
	table.insert(design.doc.children, { type = "icon", id = "ic2", icon = "mdi:square", x = 0, y = 400, width = 20, height = 20, fill = "#00FF00" })
	reindex()
	local fp, fst = V.from_icon({ vb = { x = 0, y = 0, w = 10, h = 10 }, parts = { { d = "M0 0h10v10h-10Z" } } }, 20, 20)
	local ff = V.refit(fp, { 0, 0, 20, 20 }, 20, 20, true, 0)
	run({ { op = "vector", id = "ic2", geometry = ff.geometry, viewBox = ff.viewBox, width = ff.width, height = ff.height, dx = ff.dx, dy = ff.dy, auto = true, icon = { kind = fst.kind } } })
	check("filled icon keeps its fill", find("ic2").type == "path" and find("ic2").fill == "#00FF00" and find("ic2").stroke == nil)
	local okb = run({ { op = "vector", id = "ic2", geometry = "M0 0 L1 1" } })
	check("converted icon edits as a path", okb)
	-- an icon without its paint is refused
	table.insert(design.doc.children, { type = "icon", id = "ic3", icon = "lucide:x", x = 0, y = 0, width = 24, height = 24 })
	local okc = run({ { op = "vector", id = "ic3", geometry = "M0 0 L1 1" } })
	check("icon without its paint refused", not okc and find("ic3").type == "icon")
	for i = #design.doc.children, 1, -1 do
		local id = design.doc.children[i].id
		if id == "ic1" or id == "ic2" or id == "ic3" then
			table.remove(design.doc.children, i)
		end
	end
	reindex()
end

-- the overlay draws points and handles ------------------------------------------------------
do
	selection = { drawn.id }
	ctl.enter(drawn.id)
	ctl.select_all()
	local calls = { fill = 0, stroke = 0, line = 0 }
	local c = {}
	function c:fill()
		calls.fill += 1
	end
	function c:stroke()
		calls.stroke += 1
	end
	function c:line()
		calls.line += 1
	end
	function c:rect() end
	ctl.draw(c, { accent = "#0d99ff", handle = "#ffffff", marquee = "#0d99ff22", guide = "#ff00ff" })
	check("overlay draws every point", calls.fill >= V.count_points(ctl.session().path))
	key("Escape")
end

print(`vector_edit: {passed} passed, {failed} failed`)
if failed > 0 then
	error("vector_edit tests failed")
end
