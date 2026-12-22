--!nonstrict
-- Lane 08 shapes: rounded polygons (the format's geometry), ellipse arc handles,
-- the offline icon catalog, SVG paste and the shape sections of Properties.
-- Modules load from an assembled plugin with a stub `ui`. Run through
--   python3 -B design-lab/tests/p08_patch_test.py
-- which passes "path" "source" pairs after -a.

local args = { ... }
local SRC = {}
for i = 1, #args, 2 do
	SRC[args[i]] = args[i + 1]
end

-- A stub of the host's `ui`: states, paths that record, a clipboard.
local CLIP = { text = nil }
local function state(_name, v)
	local s = { v = v }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
	end
	return s
end
local function path()
	local p = { cmds = {} }
	for _, k in { "move", "line", "ellipse", "rect", "cubic", "quad", "close" } do
		p[k] = function(self, ...)
			table.insert(self.cmds, { k, ... })
			return self
		end
	end
	return p
end
local UI = {
	state = state,
	use_state = function(v)
		return state("", v)
	end,
	path = path,
	clipboard = {
		read = function()
			return CLIP.text
		end,
		read_type = function(mime)
			return (CLIP.types or {})[mime]
		end,
	},
	component = function(fn)
		return function(p)
			return fn(p)
		end
	end,
}
for _, k in { "div", "row", "column", "button", "input", "svg", "text", "scroll" } do
	UI[k] = function(t)
		t = t or {}
		t.__k = k
		return t
	end
end

local cache = {}
local function resolve(from, rel)
	local dir = string.match(from, "^(.*)/[^/]+$") or ""
	local parts = {}
	for p in string.gmatch(dir, "[^/]+") do
		table.insert(parts, p)
	end
	for p in string.gmatch(rel, "[^/]+") do
		if p == ".." then
			table.remove(parts)
		elseif p ~= "." then
			table.insert(parts, p)
		end
	end
	return table.concat(parts, "/")
end
local STUBS = {
	["tab/pointer"] = { ui = UI },
	["tab/kit"] = {
		pair = function(a, b)
			return { __k = "pair", a, b }
		end,
		icon = function(name)
			return { __k = "icon", name = name }
		end,
		text = function(_L, s)
			return { __k = "text", s = s }
		end,
		seg = function(_L, o)
			return { __k = "seg", o = o }
		end,
	},
	["tab/look"] = { UI = "ui" },
}
local function load(path_)
	if cache[path_] ~= nil then
		return cache[path_]
	end
	if STUBS[path_] then
		return STUBS[path_]
	end
	local src = SRC[path_] or error("source not passed: " .. path_)
	local f, err = loadstring(src, path_)
	assert(f, err)
	local env = setmetatable({
		ui = UI,
		require = function(rel)
			return load(resolve(path_, rel))
		end,
	}, { __index = getfenv(1) })
	setfenv(f, env)
	local r = f()
	cache[path_] = r
	return r
end

local passed, failed = 0, 0
local function check(name, cond, detail)
	if cond then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. (if detail then ": " .. tostring(detail) else ""))
	end
end
local function near(a, b, eps)
	return math.abs(a - b) <= (eps or 1e-6)
end

local Geom = load("tab/shape_geom_p08")
local Catalog = load("engine/icon_catalog_p08")
local P08 = load("tab/canvas_p08")
local Props = load("tab/shape_props_p08")

-- Polygons ---------------------------------------------------------------------

do
	local v = Geom.vertices(100, 100, 3)
	check("triangle starts at the top", near(v[1][1], 50) and near(v[1][2], 0))
	check("three vertices", #v == 3)
	check("sides clamp low", Geom.clamp_sides(2) == 3)
	check("sides clamp high", Geom.clamp_sides(200) == 64)
	check("sides round", Geom.clamp_sides(5.6) == 6)
	-- the same outline as SVG path data (HTML export): inscribed, rounded
	local d = Geom.svg_d(100, 100, 3, 0)
	check("svg_d sharp triangle", string.sub(d, 1, 8) == "M50 0 L9" and string.find(d, "C", 1, true) == nil and string.sub(d, -1) == "Z", d)
	local dr = Geom.svg_d(100, 80, 6, 8)
	check("svg_d rounds corners with curves", string.find(dr, "C", 1, true) ~= nil and string.find(dr, "-0 ", 1, true) == nil, dr)
	check("svg_d two decimals at most", string.find(dr, "%.%d%d%d") == nil, dr)
	check("sides from junk", Geom.clamp_sides("x") == 3)
	check("radius from a list", Geom.polygon_radius({ 7, 1, 1, 1 }) == 7)
	check("radius from junk", Geom.polygon_radius("big") == 0 and Geom.polygon_radius(-3) == 0)

	local plain = Geom.polygon(100, 100, 5, 0, 0)
	local ls = 0
	for _, c in plain do
		if c[1] == "L" then
			ls += 1
		end
	end
	check("no radius: straight pentagon", plain[1][1] == "M" and ls == 4 and plain[#plain][1] == "Z", #plain)

	-- a rounded triangle: each corner is an arc of radius 10, tangent to both edges
	local r = 10
	local cmds = Geom.polygon(100, 100, 3, r, 0)
	local starts, ends = {}, {}
	local last = nil
	for _, c in cmds do
		if c[1] == "M" or c[1] == "L" then
			table.insert(starts, { c[2], c[3] })
			if last then
				table.insert(ends, last)
			end
		elseif c[1] == "C" then
			last = { c[6], c[7] }
		end
	end
	table.insert(ends, last)
	check("rounded triangle: three corners", #starts == 3 and #ends == 3, #starts)
	local pts = Geom.vertices(100, 100, 3)
	local function on_segment(p, a, b)
		local cross = (b[1] - a[1]) * (p[2] - a[2]) - (b[2] - a[2]) * (p[1] - a[1])
		local len = math.sqrt((b[1] - a[1]) ^ 2 + (b[2] - a[2]) ^ 2)
		return math.abs(cross / len) < 1e-6
	end
	for i = 1, 3 do
		local a, b, c = pts[(i - 2) % 3 + 1], pts[i], pts[i % 3 + 1]
		check(`corner {i} starts on its incoming edge`, on_segment(starts[i], a, b))
		check(`corner {i} ends on its outgoing edge`, on_segment(ends[i], b, c))
		-- equal tangent lengths from the vertex
		local d1 = math.sqrt((starts[i][1] - b[1]) ^ 2 + (starts[i][2] - b[2]) ^ 2)
		local d2 = math.sqrt((ends[i][1] - b[1]) ^ 2 + (ends[i][2] - b[2]) ^ 2)
		check(`corner {i} tangents are symmetric`, near(d1, d2, 1e-6))
		-- 60 degree corner: tangent length r / tan(30)
		check(`corner {i} tangent length`, near(d1, r / math.tan(math.rad(30)), 1e-6), d1)
	end

	-- huge radius: capped at half the shortest edge, arcs meet mid-edge
	local capped = Geom.polygon(100, 100, 4, 1e6, 0)
	local edge = Geom.shortest_edge(Geom.vertices(100, 100, 4))
	local first_l = capped[1]
	local v4 = Geom.vertices(100, 100, 4)
	local mid = { (v4[4][1] + v4[1][1]) / 2, (v4[4][2] + v4[1][2]) / 2 }
	check("radius capped: tangent at the edge middle", near(first_l[2], mid[1], 1e-6) and near(first_l[3], mid[2], 1e-6), `{first_l[2]},{first_l[3]} vs {mid[1]},{mid[2]} edge {edge}`)

	-- an outside stroke: edges out by 2, radius 10 + 2
	local grown = Geom.polygon(100, 100, 6, 10, 2)
	local inner = Geom.polygon(100, 100, 6, 10, -2)
	check("stroke offsets keep the corner count", #grown == #inner and #grown == #Geom.polygon(100, 100, 6, 10, 0))
	-- a radius smaller than the inset vanishes (sharp inner corners)
	local sharp = Geom.polygon(100, 100, 6, 1, -4)
	local cs = 0
	for _, c in sharp do
		if c[1] == "C" then
			cs += 1
		end
	end
	check("inset past the radius: sharp corners", cs == 0, cs)
	check("stretched box keeps the top vertex", near(Geom.vertices(200, 50, 3)[1][1], 100) and near(Geom.vertices(200, 50, 3)[1][2], 0))
end

-- Ellipse arcs --------------------------------------------------------------------

do
	local full = Geom.arc_of({})
	check("defaults: full ellipse", full.start == 0 and full.sweep == 360 and full.inner == 0 and Geom.is_full(full))
	local junk = Geom.arc_of({ startAngle = "x", sweepAngle = 900, innerRadius = 4 })
	check("junk values clamp", junk.start == 0 and junk.sweep == 360 and junk.inner == Geom.MAX_INNER)

	local h = Geom.arc_handles(100, 60, full)
	check("sweep handle at the right edge", near(h.sweep[1], 100) and near(h.sweep[2], 30))
	check("start handle halfway into the ring", near(h.start[1], 75) and near(h.start[2], 30))
	check("ratio handle at the centre", near(h.ratio[1], 50) and near(h.ratio[2], 30))

	for _, deg in { 0, 30, 90, 135, 200, 270, 359 } do
		local x, y = Geom.arc_point(120, 40, deg, 1)
		local back, ratio = Geom.arc_polar(120, 40, x, y)
		check(`polar round trip {deg}`, near(back, deg % 360, 1e-6) and near(ratio, 1, 1e-9), back)
	end
	local x90, y90 = Geom.arc_point(100, 100, 90, 1)
	check("90 degrees is the top (y up in the file)", near(x90, 50) and near(y90, 0))

	local function at(deg)
		local x, y = Geom.arc_point(100, 100, deg, 1)
		return x, y
	end
	local s = Geom.arc_drag("sweep", { start = 0, sweep = 350, inner = 0 }, 100, 100, at(5))
	check("sweep past the start reaches a full turn", s.sweep == 360, s.sweep)
	local z = Geom.arc_drag("sweep", { start = 0, sweep = 10, inner = 0 }, 100, 100, at(355))
	check("sweep back past the start stops at zero", z.sweep == 0, z.sweep)
	local m = Geom.arc_drag("sweep", { start = 30, sweep = 100, inner = 0 }, 100, 100, at(120))
	check("sweep measured from the start", near(m.sweep, 90, 1e-6), m.sweep)
	local open1 = Geom.arc_drag("sweep", full, 100, 100, at(355))
	check("a full ellipse opens backwards", near(open1.sweep, 355, 1e-6), open1.sweep)
	local open2 = Geom.arc_drag("sweep", full, 100, 100, at(5))
	check("past the start a full ellipse stays full", open2.sweep == 360, open2.sweep)
	local sx22, sy22 = at(22)
	local snapped = Geom.arc_drag("start", full, 100, 100, sx22, sy22, true)
	check("Shift snaps the start to 15 degrees", snapped.start == 15, snapped.start)
	local st = Geom.arc_drag("start", { start = 0, sweep = 180, inner = 0.2 }, 100, 100, at(200))
	check("start drag keeps sweep and ratio", near(st.start, 200, 1e-6) and st.sweep == 180 and st.inner == 0.2)
	local rr = Geom.arc_drag("ratio", { start = 0, sweep = 180, inner = 0 }, 100, 100, Geom.arc_point(100, 100, 90, 0.5))
	check("ratio along the middle ray", near(rr.inner, 0.5, 1e-6), rr.inner)
	local rneg = Geom.arc_drag("ratio", { start = 0, sweep = 180, inner = 0.3 }, 100, 100, Geom.arc_point(100, 100, 270, 0.5))
	check("ratio behind the centre is zero", rneg.inner == 0, rneg.inner)
	local rmax = Geom.arc_drag("ratio", full, 100, 100, Geom.arc_point(100, 100, 180, 3))
	check("ratio caps below one", rmax.inner == Geom.MAX_INNER, rmax.inner)

	local p = Geom.arc_patch({ start = 360, sweep = 360, inner = 0 })
	check("default arc clears its keys", p.startAngle == "__null" and p.sweepAngle == "__null" and p.innerRadius == "__null")
	local q = Geom.arc_patch({ start = -90, sweep = 123.4567, inner = 0.123456 })
	check("arc patch rounds and wraps", q.startAngle == 270 and q.sweepAngle == 123.46 and q.innerRadius == 0.1235, `{q.startAngle} {q.sweepAngle} {q.innerRadius}`)
end

-- Icons -----------------------------------------------------------------------------

do
	local heart = Catalog.svg("lucide:heart")
	check("lucide heart draws offline", type(heart) == "string" and string.find(heart, "<svg", 1, true) == 1 and string.find(heart, "<path", 1, true) ~= nil)
	check("Older icon names resolve", Catalog.svg("lucide:home") ~= nil and Catalog.svg("lucide:trash-2") ~= nil)
	check("the Lab's own set", Catalog.svg("zeron:bell") ~= nil)
	check("fonts not shipped stay unresolved", Catalog.svg("material-symbols:home") == nil and Catalog.svg("ph:house") == nil)
	check("junk names", Catalog.svg("heart") == nil and Catalog.svg(nil :: any) == nil and Catalog.svg("lucide:") == nil)
	local fams = Catalog.families()
	check("two families", #fams == 2 and fams[1].id == "lucide" and fams[1].count > 300 and fams[2].count > 100, fams[1].count)
	local arrows = Catalog.search("arrow", "lucide", 10)
	check("prefix matches first", #arrows == 10 and string.sub(arrows[1].label, 1, 5) == "arrow", arrows[1] and arrows[1].label)
	local exact = Catalog.search("heart", "lucide", 5)
	check("exact name first", exact[1].name == "lucide:heart", exact[1] and exact[1].name)
	local tagged = Catalog.search("pulse", "lucide", 5)
	local has_activity = false
	for _, it in tagged do
		if it.name == "lucide:activity" then
			has_activity = true
		end
	end
	check("tags match", has_activity)
	check("words match across dashes", Catalog.search("arrow down", "lucide", 3)[1].label == "arrow-down")
	check("empty query lists the family", #Catalog.search("", "zeron", 1000) == fams[2].count)
	check("no match", #Catalog.search("zzzqqq", "lucide") == 0)
	check("weight scale", Catalog.weight_scale(400) == 1 and Catalog.weight_scale(200) == 0.5 and Catalog.weight_scale(9999) == 2.25 and Catalog.weight_scale(nil) == 1)
	local IconBrowser = load("tab/icon_browser_p08")
	local thin = IconBrowser.preview_svg("lucide:heart", 200)
	check("preview tints and thins", string.find(thin, 'stroke-width="1"', 1, true) ~= nil and string.find(thin, "currentColor", 1, true) == nil)
	local zsvg = IconBrowser.preview_svg("zeron:action-configure", nil)
	check("preview drops css variables", zsvg ~= nil and string.find(zsvg, "var(", 1, true) == nil)
end

-- Tools and paste ------------------------------------------------------------------------

do
	local poly = P08.make("polygon", 80, 60)
	check("polygon tool node", poly.type == "polygon" and poly.polygonCount == 3 and poly.width == 80 and poly.height == 60)
	local icon = P08.make("icon", 30, 50)
	check("icon tool node is square", icon.type == "icon" and icon.icon == "lucide:heart" and icon.width == 50 and icon.height == 50)
	check("other tools fall through", P08.make("rectangle", 1, 1) == nil)
	check("whole points without lane 04's snapping", P08.px(1.4) == 1 and P08.px(-2.6) == -3)
	local x, y, w, h = P08.icon_rect("icon", false, 100, 40)
	check("icon click is 24 about the press", x == 88 and y == 28 and w == 24 and h == 24)
	check("icon drag keeps its rect", P08.icon_rect("icon", true, 1, 1) == nil and P08.icon_rect("polygon", false, 1, 1) == nil)

	check("svg", P08.is_svg('<svg xmlns="http://www.w3.org/2000/svg"></svg>'))
	check("svg after xml decl and comment", P08.is_svg('<?xml version="1.0"?>\n<!-- made by x -->\n<svg width="1"/>'))
	check("svg after doctype", P08.is_svg('<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "x">\n<svg>'))
	check("svg after BOM", P08.is_svg("\239\187\191  <SVG viewBox='0 0 1 1'>"))
	check("not svg: other root", not P08.is_svg("<html><svg></svg></html>"))
	check("not svg: prefix only", not P08.is_svg("<svgx>") and not P08.is_svg("svg") and not P08.is_svg(nil))
	check("not svg: open comment", not P08.is_svg("<!-- <svg>"))

	local summary = P08.summary({ "masks were dropped", "masks were dropped", "filters (blur, shadow, …) were dropped", "a", "b" }, 2)
	check("summary dedups and counts the rest", summary == "Masks were dropped. Filters (blur, shadow, …) were dropped. 3 more.", summary)

	local index = { by = {
		f = { it = { t = "frame", box = { x = 100, y = 50, w = 200, h = 100 } }, bounds = { 100, 50, 200, 100 } },
		r = { it = { t = "rectangle", box = { x = 0, y = 0, w = 10, h = 10 } } },
	} }
	local parent, px, py = P08.place(index, { "f" }, { x = 0, y = 0, zoom = 1 }, { w = 800, h = 600 }, 40, 20)
	check("into the selected frame, centred", parent == "f" and px == 180 and py == 90, `{parent} {px} {py}`)
	local p2, qx, qy = P08.place(index, { "r" }, { x = -100, y = 0, zoom = 2 }, { w = 800, h = 600 }, 40, 20)
	check("else the view's centre", p2 == "" and qx == 230 and qy == 140, `{p2} {qx} {qy}`)
	local p3 = P08.place(index, { "f/inner" }, nil, nil, 1, 1)
	check("never into an instance's inside", p3 == "")

	-- a real paste through the converter
	local edits, toasts, selected = {}, {}, nil
	local source = { edit = function(ops, label, eo)
		table.insert(edits, { ops = ops, label = label })
		if eo and eo.done then
			eo.done(true, { ids = { "new1" } })
		end
	end }
	local svg = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><defs><filter id="b"><feGaussianBlur stdDeviation="2"/></filter></defs><rect width="40" height="20" fill="#f00" filter="url(#b)"/></svg>'
	local ctx = { source = source, selection = { "f" }, index = index, view = { x = 0, y = 0, zoom = 1 }, size = { w = 800, h = 600 },
		select = function(ids) selected = ids end, toast = function(o) table.insert(toasts, o) end, text = svg }
	local took = P08.paste_svg(ctx)
	check("SVG paste handled", took)
	local op = edits[1] and edits[1].ops[1]
	check("one insert into the frame", op and op.op == "insert" and op.parent == "f" and edits[1].label == "Paste SVG")
	check("editable layers", op and op.node.type == "frame" and type(op.node.children) == "table" and op.node.children[1].type == "rectangle")
	check("pasted layer selected", selected and selected[1] == "new1")
	check("unsupported filter surfaced", toasts[1] and string.find(toasts[1].body or "", "ilters", 1, true) ~= nil, toasts[1] and toasts[1].body)

	-- not SVG: the Lab's paste goes on
	ctx.text = "just words"
	check("plain text falls through", P08.paste_svg(ctx) == false)
	-- the Lab copied after the SVG: its layers win, unless forced
	CLIP.text = svg
	P08.note_lab_copy()
	ctx.text = svg
	local before = #edits
	check("Lab copy is newer", P08.paste_svg(ctx) == false and #edits == before)
	P08.force_svg_once()
	check("Paste SVG forces it once", P08.paste_svg(ctx) == true and #edits == before + 1)
	check("force lasts one paste", P08.paste_svg(ctx) == false)
	check("clipboard probe", P08.clipboard_svg() == true)
	CLIP.text = nil
	check("no clipboard grant: no probe", P08.clipboard_svg() == false)
	P08.note_lab_copy()
	-- layers copied in a Lab (the clip mark beside their SVG): never an SVG paste
	do
		local mctx = table.clone(ctx)
		mctx.text = nil
		CLIP.text = svg
		CLIP.types = { [P08.LAB_CLIP] = '{"zeronDesignClip":1}' }
		local n0 = #edits
		check("a Lab clip is left to the Lab's paste", P08.paste_svg(mctx) == false and #edits == n0)
		P08.force_svg_once()
		check("Paste SVG still forces it", P08.paste_svg(mctx) == true and #edits == n0 + 1)
		CLIP.types = nil
		CLIP.text = nil
		P08.note_lab_copy()
	end

	-- a converter that fails, or finds nothing to draw
	toasts = {}
	ctx.text = "<svg></svg>"
	ctx.convert = function()
		error("boom")
	end
	check("converter error is handled", P08.paste_svg(ctx) == true and toasts[1].tone == "danger")
	toasts = {}
	ctx.convert = function()
		return nil, { "the SVG couldn't be read: bad" }
	end
	check("unreadable SVG explains", P08.paste_svg(ctx) == true and toasts[1].tone == "danger" and string.find(toasts[1].body, "couldn't be read", 1, true) ~= nil)
	toasts = {}
	ctx.convert = nil
	ctx.text = string.rep(" ", 10) .. "<svg>" .. string.rep("x", P08.MAX_SVG)
	check("oversize SVG refused", P08.paste_svg(ctx) == true and toasts[1].title == "SVG too large to paste")

	-- Import SVG file: the file's text goes in through the next paste, named after it
	toasts, edits = {}, {}
	ctx.text = "just words" -- the clipboard holds no SVG; the import doesn't need it
	P08.note_lab_copy()
	P08.import_once(svg, "logo")
	check("import handled", P08.paste_svg(ctx) == true)
	local iop = edits[1] and edits[1].ops[1]
	check("import inserts, named after the file", iop and iop.op == "insert" and edits[1].label == "Import SVG" and iop.node.name == "logo", edits[1] and edits[1].label)
	check("import warnings say imported", toasts[1] and string.find(toasts[1].title, "Imported SVG", 1, true) == 1, toasts[1] and toasts[1].title)
	check("import is used once", P08.paste_svg(ctx) == false and #edits == 1)
	toasts = {}
	P08.import_once("<html></html>", "page")
	check("a non-SVG file is refused", P08.paste_svg(ctx) == true and toasts[1].title == "Not an SVG file" and toasts[1].body == "page" and #edits == 1)
end

-- Arc handles -------------------------------------------------------------------------------

do
	P08.SEND_MS = 0
	local n = { it = { id = "e1", t = "ellipse", box = { x = 10, y = 20, w = 100, h = 60 }, shape = { k = "ellipse", start = 0, sweep = 360, inner = 0 } },
		m = { a = 1, b = 0, c = 0, d = 1, e = 10, f = 20 } }
	local index = { by = { e1 = n, r1 = { it = { id = "r1", t = "rectangle", box = { w = 10, h = 10 } }, m = n.m } } }
	local view = { x = 5, y = 7, zoom = 2 }
	check("one ellipse selected", P08.arc_target(index, { "e1" }, view) == n)
	check("not with two", P08.arc_target(index, { "e1", "r1" }, view) == nil)
	check("not a rectangle", P08.arc_target(index, { "r1" }, view) == nil)
	check("not when tiny on screen", P08.arc_target(index, { "e1" }, { x = 0, y = 0, zoom = 0.1 }) == nil)
	local pts = P08.arc_points(n, view)
	-- sweep at the right edge (Canvas 110, 50 -> view 225, 107), pulled 12 px in
	check("sweep handle inset from the outline", near(pts.sweep[1], 213) and near(pts.sweep[2], 107), `{pts.sweep[1]},{pts.sweep[2]}`)
	check("ratio handle at the centre", near(pts.ratio[1], 125) and near(pts.ratio[2], 107))
	local part, hit = P08.arc_hit(index, { "e1" }, view, pts.sweep[1] + 2, pts.sweep[2] - 2)
	check("hit the sweep handle", part == "sweep" and hit == n, part)
	check("miss away from handles", P08.arc_hit(index, { "e1" }, view, 0, 0) == nil)

	local edits = {}
	local source = { edit = function(ops, label, eo)
		table.insert(edits, { ops = ops, label = label, join = eo and eo.join })
	end }
	local d = { moved = true }
	P08.arc_begin(d, n, "sweep")
	-- drag the end to 90 degrees (the top of the ellipse, Canvas 60, 20)
	P08.arc_drag(d, 60, 20, {}, source)
	P08.arc_drag(d, 10, 50, {}, source) -- 180 degrees
	P08.arc_finish(d, source)
	check("drag sends edits", #edits >= 2, #edits)
	check("first edit opens the undo step", edits[1].join == false and edits[1].label == "Edit arc")
	check("later edits join it", edits[2].join == true)
	local last = edits[#edits].ops[1]
	check("final sweep 180", last.id == "e1" and near(last.props.sweepAngle, 180, 0.01), last.props.sweepAngle)
	check("start and ratio stay default", last.props.startAngle == "__null" and last.props.innerRadius == "__null")
	-- the drop keeps the dragged arc until the scene has it
	local kept = P08.arc_points(n, view)
	check("handles stay where dropped", near(kept.sweep[2], 107) and kept.sweep[1] < 100, `{kept.sweep[1]},{kept.sweep[2]}`)
	n.it.shape = { k = "ellipse", start = 0, sweep = 180, inner = 0 }
	check("then follow the scene", P08.same_arc(P08.arc_state:peek().arc, { start = 0, sweep = 180, inner = 0 }))
	-- Shift snaps, a cancel clears
	local d2 = { moved = true }
	P08.arc_begin(d2, n, "start")
	P08.arc_drag(d2, 60 + 50 * math.cos(math.rad(22)) * 0.5, 50 - 30 * math.sin(math.rad(22)) * 0.5, { shift = true }, source)
	check("Shift snaps the start", P08.arc_state:peek().arc.start == 15, P08.arc_state:peek().arc.start)
	P08.arc_cancel()
	check("cancel clears", P08.arc_state:peek() == nil)
	-- a rotated ellipse: handles and drag follow its transform
	local c, s = math.cos(math.rad(30)), math.sin(math.rad(30))
	local rot = { it = { id = "e2", t = "ellipse", box = { w = 100, h = 100 }, shape = { k = "ellipse" } }, m = { a = c, b = -s, c = s, d = c, e = 0, f = 0 } }
	local ri = { by = { e2 = rot } }
	local d3 = { moved = true }
	P08.arc_begin(d3, rot, "sweep")
	local lx, ly, wx, wy
	for _, deg in { 350, 300, 250, 200, 150, 90 } do
		lx, ly = Geom.arc_point(100, 100, deg, 1)
		wx, wy = P08.apply(rot.m, lx, ly)
		P08.arc_drag(d3, wx, wy, {}, source)
	end
	check("rotated ellipse: drag in its own frame", near(P08.arc_state:peek().arc.sweep, 90, 1e-6), P08.arc_state:peek().arc.sweep)
	local bx, by = P08.invert(rot.m, wx, wy)
	check("inverse transform", near(bx, lx, 1e-9) and near(by, ly, 1e-9))
	P08.arc_cancel()
	check("index remembered for the palette", P08.last_index == ri or P08.last_index == index)
	-- drawing: three handles on a recording canvas
	local drawn = { fills = 0, strokes = 0 }
	local canvas = { fill = function() drawn.fills += 1 end, stroke = function() drawn.strokes += 1 end }
	P08.arc_draw(canvas, index, { "e1" }, view, { accent = "#0D99FF" }, false)
	check("three handles drawn", drawn.fills == 3 and drawn.strokes == 3, `{drawn.fills} {drawn.strokes}`)
	drawn = { fills = 0, strokes = 0 }
	P08.arc_draw(canvas, index, { "e1" }, view, { accent = "#0D99FF" }, true)
	check("hidden while busy", drawn.fills == 0)
end

-- Properties ---------------------------------------------------------------------------------

do
	local updates, made = {}, {}
	local function helpers(nodes)
		local sel = {}
		for i, nd in nodes do
			sel[i] = { id = "n" .. i, node = nd }
		end
		return {
			sel = sel,
			all = function(pred)
				for _, s in sel do
					if not pred(s) then
						return false
					end
				end
				return true
			end,
			shared = function(fn)
				local first = fn(sel[1])
				for i = 2, #sel do
					if fn(sel[i]) ~= first then
						return nil, true
					end
				end
				return first, false
			end,
			value_num = function(o)
				made[o.tip] = o
				return { __k = "num", tip = o.tip }
			end,
			update = function(make, label)
				local out = {}
				for _, s in sel do
					out[s.id] = if type(make) == "function" then make(s) else make
				end
				table.insert(updates, { props = out, label = label })
			end,
			sec = function(title, acts, body, o)
				return { __k = "sec", title = title, acts = acts, body = body, id = o and o.id }
			end,
			act = function(icon, label, fn)
				return { __k = "act", icon = icon, label = label, fn = fn }
			end,
			check = function(label, get, set)
				return { __k = "check", label = label, get = get, set = set }
			end,
			Kit = STUBS["tab/kit"],
			L = {},
		}
	end
	local arc = Props.sections(helpers({ { type = "ellipse" }, { type = "ellipse", sweepAngle = 90 } }))
	check("ellipses get an Arc section", #arc == 1 and arc[1].title == "Arc" and arc[1].id == "p08-arc")
	check("Reset arc shows when shaped", arc[1].acts and #arc[1].acts == 1)
	check("start wraps, zero clears", made["Start angle"].set(nil, -90) == 270 and made["Start angle"].set(nil, 720) == "__null")
	check("sweep clamps, full clears", made["Sweep angle"].set(nil, 400) == "__null" and made["Sweep angle"].set(nil, -45) == -45)
	check("inner as a percentage", made["Inner radius"].set(nil, 50) == 0.5 and made["Inner radius"].set(nil, 0) == "__null" and made["Inner radius"].set(nil, 150) == 0.99)
	check("inner shown as a percentage", made["Inner radius"].get({ node = { innerRadius = 0.25 } }) == 25)
	arc[1].acts[1].fn()
	local u = updates[#updates]
	check("reset clears the three keys", u.label == "Reset arc" and u.props.n1.sweepAngle == "__null" and u.props.n1.startAngle == "__null" and u.props.n1.innerRadius == "__null")
	local plain = Props.sections(helpers({ { type = "ellipse" } }))
	check("no Reset on a plain ellipse", #plain[1].acts == 0)

	local poly = Props.sections(helpers({ { type = "polygon", polygonCount = 6, cornerRadius = 4 } }))
	check("polygons get a Polygon section", #poly == 1 and poly[1].title == "Polygon")
	check("sides clamp", made["Sides"].set(nil, 1) == 3 and made["Sides"].set(nil, 99) == 64 and made["Sides"].get({ node = { polygonCount = 6 } }) == 6)
	check("polygon radius", made["Corner radius"].set(nil, 0) == "__null" and made["Corner radius"].get({ node = { cornerRadius = { 5, 0, 0, 0 } } }) == 5)
	check("a bound radius shows its variable", made["Corner radius"].get({ node = { cornerRadius = "$r" } }) == "$r")
	check("mixed types: no shape section", #Props.sections(helpers({ { type = "polygon" }, { type = "ellipse" } })) == 0)

	local icons = Props.sections(helpers({ { type = "icon", icon = "lucide:heart", name = "heart" }, { type = "icon", icon = "lucide:star", name = "Logo" } }))
	check("icons get an Icon section", #icons == 1 and icons[1].title == "Icon")
	local browser = icons[1].body[1]
	check("icon browser mounted", browser and browser.id == "icon-browser")
	-- swap through the browser's grid buttons
	local function find(node, id)
		if type(node) ~= "table" then
			return nil
		end
		if node.id == id then
			return node
		end
		for _, c in node do
			local f = find(c, id)
			if f then
				return f
			end
		end
		return nil
	end
	local grid = find(browser, "icon-browser-grid")
	check("the grid scrolls in a clipped box", grid ~= nil and grid.__k == "scroll" and grid.max_h == 196)
	local cell = find(browser, "icon-browser-lucide:airplay")
	check("grid lists lucide icons", cell ~= nil and cell.label == "Use icon airplay")
	local bell = find(browser, "icon-browser-lucide:bell")
	bell.on_click()
	u = updates[#updates]
	check("swap keeps custom names, renames icon-named ones", u.label == "Replace icon" and u.props.n1.icon == "lucide:bell" and u.props.n1.name == "bell" and u.props.n2.name == nil)

	local inc = Props.include_stroke(helpers({ { type = "frame", layout = "vertical" } }))
	check("include stroke check", inc.label == "Include stroke in layout" and inc.get() == false)
	inc.set(true)
	check("include stroke on", updates[#updates].props.n1.layoutIncludeStroke == true)
	inc.set(false)
	check("include stroke off clears", updates[#updates].props.n1.layoutIncludeStroke == "__null")
	check("greyed polygon radius", Props.greyed_radius({ { node = { type = "polygon", cornerRadius = 6 } } }) == "6")
	check("greyed mixed", Props.greyed_radius({ { node = { type = "polygon", cornerRadius = 6 } }, { node = { type = "polygon" } } }) == "Mixed")
end

print(`p08 shapes: {passed} passed, {failed} failed`)
if failed > 0 then
	error("p08 shapes test failed")
end
