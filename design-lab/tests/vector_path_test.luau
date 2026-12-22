--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- tab/vector_path.luau (lane 07): parsing, writing, segment and point
-- operations, shape conversion and the viewBox refit. Run from the repo root:
--   luau design-lab/tests/vector_path_test.luau -a "$(cat design-lab/overlay/tab/vector_path.luau)"

local SRC = ...
assert(type(SRC) == "string" and #SRC > 0, "pass vector_path.luau's source after -a")
local V = (loadstring(SRC, "vector_path") :: any)()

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
		print("FAIL " .. name .. (if detail then ": " .. tostring(detail) else ""))
	end
end
-- A block that needs a later part of the lane: SKIP (not a failure) when
-- the plugin under test predates it (tests/vector_acceptance.py).
local function needs(what, ok)
	if not ok then
		print("SKIP " .. what)
	end
	return ok
end
local function close(a, b, eps)
	return math.abs(a - b) <= (eps or 1e-6)
end
local function count(path)
	return V.count_points(path)
end
-- Samples a path's curves (for "the shape didn't change" checks).
local function samples(path)
	local out = {}
	for _, c in path.contours do
		for k = 1, V.seg_count(c) do
			local q = V.bezier(c, k)
			for s = 0, 8 do
				local x, y = V.eval(q, s / 8)
				table.insert(out, { x, y })
			end
		end
	end
	return out
end
-- Every sample of `a` lies on `b` (within eps).
local function on(a, b, eps)
	for _, p in samples(a) do
		local n = V.nearest(b, p[1], p[2])
		if not n or n.d > (eps or 1e-4) then
			return false, n and n.d
		end
	end
	return true
end

-- 045: subpixel positions survive, open and closed, M L Z
do
	local p = V.parse("M10.25 20.125 L30.5 40.0626 L5 5 Z")
	check("parse closed", #p.contours == 1 and p.contours[1].closed and count(p) == 3)
	check("subpixel kept", V.serialize(p) == "M10.25 20.125 L30.5 40.063 L5 5 Z", V.serialize(p))
	local o = V.parse("M0 0 L10 0 L10 10")
	check("open", not o.contours[1].closed and V.serialize(o) == "M0 0 L10 0 L10 10")
	-- a closing point equal to the start merges with it
	local m = V.parse("M0 0 L10 0 L10 10 L0 0 Z")
	check("closing duplicate merged", count(m) == 3 and V.serialize(m) == "M0 0 L10 0 L10 10 Z", V.serialize(m))
	check("num trims", V.num(1.5000) == "1.5" and V.num(-0.0001) == "0" and V.num(2) == "2")
end

-- relative commands, H V S Q T A, implicit repeats, multiple subpaths
do
	local p = V.parse("m10 10 h10 v10 h-10 z m30 0 c0 -10 20 -10 20 0 s-20 10 -20 0")
	check("two contours", #p.contours == 2, #p.contours)
	check("rel square", p.contours[1].closed and count({ contours = { p.contours[1] } }) == 4)
	local c2 = p.contours[2]
	check("S reflects", close(c2.pts[2].ox, 60) and close(c2.pts[2].oy, 20), `{c2.pts[2].ox},{c2.pts[2].oy}`)
	local q = V.parse("M0 0 Q10 10 20 0 T40 0")
	check("Q to C", close(q.contours[1].pts[1].ox, 20 / 3) and close(q.contours[1].pts[1].oy, 20 / 3))
	check("T reflects", close(q.contours[1].pts[3].ix, 40 - 20 / 3) and close(q.contours[1].pts[3].iy, -20 / 3), `{q.contours[1].pts[3].ix},{q.contours[1].pts[3].iy}`)
	local a = V.parse("M0 50 A50 50 0 0 1 100 50")
	local x0, y0, x1, y1 = V.bounds(a)
	check("arc bounds", close(x0, 0, 1e-6) and close(x1, 100, 1e-6) and close(y0, 0, 0.05) and close(y1, 50, 1e-6), `{x0} {y0} {x1} {y1}`)
	local imp = V.parse("M0 0 10 0 10 10")
	check("implicit L after M", count(imp) == 3)
	local _, err = V.parse("M0 0 L10 x")
	check("error reported", err ~= nil)
	local after = V.parse("M0 0 L10 0 L10 10 Z L20 20")
	check("draw after Z starts at start", #after.contours == 2 and after.contours[2].pts[1].x == 0 and after.contours[2].pts[2].x == 20)
end

-- round trip keeps curves exactly
do
	local d = "M0 0 C10 -10 30 -10 40 0 C50 10 50 30 40 40 L0 40 Z"
	local p = V.parse(d)
	check("roundtrip", V.serialize(p) == d, V.serialize(p))
	local cz = V.parse("M0 0 L40 0 C40 20 20 40 0 40 C-10 30 -10 10 0 0 Z")
	check("curved closing kept", V.serialize(cz) == "M0 0 L40 0 C40 20 20 40 0 40 C-10 30 -10 10 0 0 Z", V.serialize(cz))
end

-- bounds use curve extrema, not handles
do
	local p = V.parse("M0 0 C0 -40 100 -40 100 0")
	local x0, y0, x1, y1 = V.bounds(p)
	check("tight bounds", close(y0, -30) and close(y1, 0) and close(x0, 0) and close(x1, 100), `{y0}`)
	local tb = V.tight_box(V.parse("M5 0 L5 10"))
	check("flat side 1 wide", tb[1] == 4.5 and tb[3] == 1 and tb[4] == 10)
end

-- 046: drag-drawn handles mirror
do
	local p = { contours = { { pts = { { x = 0, y = 0 }, { x = 50, y = 0 } }, closed = false } } }
	V.pull(p, 1, 2, 70, 20)
	local q = p.contours[1].pts[2]
	check("pull out", q.ox == 70 and q.oy == 20 and q.ix == 30 and q.iy == -20)
	check("mode mirror", V.point_mode(q) == "mirror")
	check("cubic written", V.serialize(p) == "M0 0 C0 0 30 -20 50 0", V.serialize(p))
end

-- 047/048: insert keeps the curve; move points; delete keeps closed
do
	local d = "M0 0 C10 -10 30 -10 40 0 L40 40 L0 40 Z"
	local p = V.parse(d)
	local before = V.clone(p)
	local at = V.insert(p, 1, 1, 0.3)
	check("insert index", at == 2 and count(p) == 5)
	check("insert keeps curve", on(p, before) and on(before, p))
	local ins = V.insert(p, 1, 3, 0.5) -- on L40 0 → 40 40 (after the insert, segment 3)
	check("insert on line", p.contours[1].pts[ins].x == 40 and close(p.contours[1].pts[ins].y, 20))
	V.move_points(p, { ["1:" .. ins] = true }, 5, 0)
	check("move", p.contours[1].pts[ins].x == 45)
	local r = V.delete(p, { pts = { ["1:" .. ins] = true } })
	check("delete point", r == "points" and count(p) == 5 and p.contours[1].closed)
	-- deleting down to one point drops the contour
	local tri = V.parse("M0 0 L10 0 L5 5 Z")
	V.delete(tri, { pts = { ["1:1"] = true, ["1:2"] = true } })
	check("contour gone", #tri.contours == 0)
	-- open end deletion shortens and drops the dangling handle
	local op = V.parse("M0 0 C5 -5 10 -5 15 0 L30 0")
	V.delete(op, { pts = { ["1:3"] = true } })
	check("open end delete", count(op) == 2 and op.contours[1].pts[2].ox == nil)
end

-- 048: holes stay separate contours through edits; segments cut and reconnect
do
	local p = V.parse("M0 0 L100 0 L100 100 L0 100 Z M25 25 L25 75 L75 75 L75 25 Z")
	V.move_points(p, { ["2:1"] = true }, 1, 1)
	check("hole kept", #p.contours == 2 and p.contours[2].closed and p.contours[1].closed)
	-- delete a segment: closed opens
	local q = V.parse("M0 0 L10 0 L10 10 L0 10 Z")
	V.delete(q, { segs = { ["1:2"] = true } })
	check("segment delete opens", #q.contours == 1 and not q.contours[1].closed and count(q) == 4, V.serialize(q))
	check("opened at the gap", q.contours[1].pts[1].x == 10 and q.contours[1].pts[1].y == 10, V.serialize(q))
	-- an open contour splits in two
	local s = V.parse("M0 0 L10 0 L20 0 L30 0")
	V.delete(s, { segs = { ["1:2"] = true } })
	check("segment delete splits", #s.contours == 2 and V.serialize(s) == "M0 0 L10 0 M20 0 L30 0", V.serialize(s))
	-- reconnect: join the two ends back
	local key = V.connect(s, { c = 1, i = 2 }, { c = 2, i = 1 })
	check("join contours", #s.contours == 1 and V.serialize(s) == "M0 0 L10 0 L20 0 L30 0" and key == "1:3", tostring(key) .. V.serialize(s))
	-- join reverses as needed
	local t2 = V.parse("M0 0 L10 0 M30 0 L20 0")
	V.connect(t2, { c = 1, i = 2 }, { c = 2, i = 2 })
	check("join reversed", V.serialize(t2) == "M0 0 L10 0 L20 0 L30 0", V.serialize(t2))
	-- the ends of one contour close it; coincident ends merge
	local u = V.parse("M0 0 L10 0 L10 10 L0 0")
	V.connect(u, { c = 1, i = 1 }, { c = 1, i = 4 })
	check("join closes and merges", u.contours[1].closed and count(u) == 3, V.serialize(u))
	local _, why = V.connect(u, { c = 1, i = 1 }, { c = 1, i = 2 })
	check("join refuses closed", why ~= nil)
	-- cut at a point: closed opens there
	local w = V.parse("M0 0 L10 0 L10 10 L0 10 Z")
	V.cut_at(w, 1, 2)
	check("cut closed", not w.contours[1].closed and count(w) == 5 and V.serialize(w) == "M10 0 L10 10 L0 10 L0 0 L10 0", V.serialize(w))
	local x = V.parse("M0 0 L10 0 L20 0")
	V.cut_at(x, 1, 2)
	check("cut open splits", #x.contours == 2 and V.serialize(x) == "M0 0 L10 0 M10 0 L20 0")
	check("cut open end refuses", not V.cut_at(x, 1, 1))
	local y = V.parse("M0 0 C0 -20 40 -20 40 0")
	local before = V.clone(y)
	V.cut_segment(y, 1, 1, 0.5)
	check("cut segment", #y.contours == 2 and on(y, before))
end

-- 049: smooth/corner, mirror/angle/free handles
do
	local p = V.parse("M0 0 L50 50 L100 0")
	check("corner", V.point_mode(p.contours[1].pts[2]) == "straight")
	V.toggle_smooth(p, 1, 2)
	local q = p.contours[1].pts[2]
	check("smooth", V.point_mode(q) == "mirror" and close(q.iy, 50) and close(q.oy, 50), `{q.ix},{q.iy}`)
	V.set_handle(p, 1, 2, "out", 80, 50, "angle")
	check("angle keeps other length", V.point_mode(q) == "angle" and close(q.ix, 50 - math.sqrt((q.ix - 50) ^ 2)), `{q.ix}`)
	V.set_handle(p, 1, 2, "out", 70, 70, "free")
	check("free", V.point_mode(q) == "free")
	V.set_mode(p, 1, 2, "mirror")
	check("set mirror", V.point_mode(q) == "mirror")
	V.toggle_smooth(p, 1, 2)
	check("back to corner", q.ix == nil and q.ox == nil)
	-- end points get smooth handles too
	V.set_mode(p, 1, 1, "mirror")
	check("end smooth", p.contours[1].pts[1].ox ~= nil)
end

-- 050: bend, isolate neighbours, straighten
do
	local base = V.parse("M0 0 L100 0 C130 0 160 30 160 60")
	-- make point 2 smooth so the neighbour follows
	V.set_mode(base, 1, 2, "mirror")
	local bent = V.bend(base, 1, 1, 0.5, 50, -40, false)
	local q = V.bezier(bent.contours[1], 1)
	local mx, my = V.eval(q, 0.5)
	check("bend hits target", close(mx, 50, 1e-6) and close(my, -40, 1e-6), `{mx},{my}`)
	check("neighbour follows", V.point_mode(bent.contours[1].pts[2]) ~= "free")
	local iso = V.bend(base, 1, 1, 0.5, 50, -40, true)
	local b2 = base.contours[1].pts[2]
	local i2 = iso.contours[1].pts[2]
	check("isolate keeps neighbour", i2.ox == b2.ox and i2.oy == b2.oy)
	check("base untouched", base.contours[1].pts[1].ox == nil)
	V.straighten(iso, 1, 1)
	check("straighten", iso.contours[1].pts[1].ox == nil and iso.contours[1].pts[2].ix == nil)
	-- the far end of the neighbour segment never moves
	check("adjacent anchor stable", iso.contours[1].pts[3].x == 160 and bent.contours[1].pts[3].y == 60)
end

-- shapes as paths
do
	local r = V.from_shape({ type = "rectangle", cornerRadius = 8 }, 100, 50)
	local x0, y0, x1, y1 = V.bounds(r)
	check("rect bounds", close(x0, 0) and close(y0, 0) and close(x1, 100) and close(y1, 50))
	check("rect points", count(r) == 8 and r.contours[1].closed)
	local sq = V.from_shape({ type = "rectangle" }, 10, 10)
	check("square 4 points", count(sq) == 4, V.serialize(sq))
	local e = V.from_shape({ type = "ellipse" }, 100, 60)
	local ex0, ey0, ex1, ey1 = V.bounds(e)
	check("ellipse bounds", close(ex0, 0, 1e-6) and close(ex1, 100, 1e-6) and close(ey0, 0, 1e-6) and close(ey1, 60, 1e-6), `{ex0} {ey0} {ex1} {ey1}`)
	check("ellipse 4 points", count(e) == 4 and e.contours[1].closed, count(e))
	local ring = V.from_shape({ type = "ellipse", innerRadius = 0.5 }, 100, 100)
	check("ring two contours", #ring.contours == 2)
	local pie = V.from_shape({ type = "ellipse", sweepAngle = 90 }, 100, 100)
	check("pie closed", pie.contours[1].closed and count(pie) >= 3)
	local poly = V.from_shape({ type = "polygon", polygonCount = 6 }, 100, 100)
	check("hexagon", count(poly) == 6)
	check("text not a shape", V.from_shape({ type = "text" }, 1, 1) == nil)
end

-- 051: refit, auto and fixed viewBox
do
	-- a 24-unit icon drawn 48 wide: moving a point out grows the box at the same scale
	local p = V.parse("M0 0 L24 0 L24 24 Z")
	V.move_points(p, { ["1:2"] = true }, 6, 0) -- (30, 0)
	local f = V.refit(p, { 0, 0, 24, 24 }, 48, 48, true, 0)
	check("auto viewBox", f.viewBox[1] == 0 and f.viewBox[3] == 30 and f.width == 60 and f.height == 48 and f.dx == 0)
	-- moving the left edge shifts the node
	local q = V.parse("M0 0 L24 0 L24 24 Z")
	V.move_points(q, { ["1:1"] = true, ["1:3"] = false }, -4, 0)
	local g = V.refit(q, { 0, 0, 24, 24 }, 48, 48, true, 0)
	check("auto shift", g.viewBox[1] == -4 and g.dx == -8 and g.width == 56, `{g.dx} {g.width}`)
	-- rotated 90°: the shift turns with the node (Skia's rotate(-rot))
	local h = V.refit(q, { 0, 0, 24, 24 }, 48, 48, true, 90)
	check("rotated shift", close(h.dx, 0, 1e-6) and close(h.dy, 8, 1e-6), `{h.dx} {h.dy}`)
	-- flipped: the far side stays
	local fl = V.refit(q, { 0, 0, 24, 24 }, 48, 48, true, 0, true)
	check("flipped shift", close(fl.dx, 0, 1e-6), fl.dx)
	local fx = V.refit(q, { 0, 0, 24, 24 }, 48, 48, false, 0)
	check("fixed keeps", fx.viewBox[3] == 24 and fx.width == 48 and fx.dx == 0)
	check("is_auto tight", V.is_auto({ geometry = "M0 0 L10 10", viewBox = { 0, 0, 10, 10 } }))
	check("is_auto fixed", not V.is_auto({ geometry = "M0 0 L10 10", viewBox = { 0, 0, 24, 24 } }))
	check("is_auto marked fixed", not V.is_auto({ geometry = "M0 0 L10 10", viewBox = { 0, 0, 10, 10 }, [SavedNames.KEY] = { vbFixed = true } }))
	check("is_auto kept from the file format", V.is_auto({ geometry = "M0 0 L10 10", viewBox = { 1, 1, 5, 5 }, [SavedNames.KEY] = { keep = { viewBox = { w = { 1, 1, 5, 5 }, p = {} } } } }))
	check("is_auto none", V.is_auto({ geometry = "M0 0 L10 10" }))
	local vw = V.view_of(nil, 30, 20)
	check("no viewBox draws at own coordinates", vw[1] == 0 and vw[3] == 30 and vw[4] == 20)
end

-- duplicate, reverse
do
	local p = V.parse("M0 0 L10 0 L20 0 L30 0")
	local made = V.duplicate(p, { ["1:2"] = true, ["1:3"] = true }, 0, 10)
	check("duplicate run", #p.contours == 2 and #made == 2 and V.serialize({ contours = { p.contours[2] } }) == "M10 10 L20 10")
	local c = V.parse("M0 0 L10 0 L10 10 Z")
	local whole = V.duplicate(c, { ["1:1"] = true, ["1:2"] = true, ["1:3"] = true }, 5, 5)
	check("duplicate closed", #c.contours == 2 and c.contours[2].closed and #whole == 3)
	local r = V.parse("M0 0 C0 -10 10 -10 10 0 L20 0")
	local before = V.clone(r)
	V.reverse(r.contours[1])
	check("reverse same shape", r.contours[1].pts[1].x == 20 and on(r, before) and on(before, r))
end

-- reverse path direction: every contour or some, the shape kept
if needs("reverse path direction (V.reverse_path)", V.reverse_path ~= nil) then
	local function area(c)
		local a = 0
		for i, p in c.pts do
			local q = c.pts[i % #c.pts + 1]
			a += p.x * q.y - q.x * p.y
		end
		return a / 2
	end
	local p = V.parse("M0 0 L20 0 L20 20 L0 20 Z M5 5 L15 5 L15 15 L5 15 Z M30 0 C30 -10 40 -10 40 0 L50 0")
	local before = V.clone(p)
	check("reverse_path count", V.reverse_path(p) == 3)
	check("reverse_path keeps the shape", on(p, before) and on(before, p))
	check("closed: winding flips", area(p.contours[1]) * area(before.contours[1]) < 0 and area(p.contours[2]) * area(before.contours[2]) < 0)
	check("closed: point 1 stays first", p.contours[1].pts[1].x == 0 and p.contours[1].pts[1].y == 0)
	check("open: ends swap", p.contours[3].pts[1].x == 50 and p.contours[3].pts[#p.contours[3].pts].x == 30)
	-- the index map says where each point went
	local ok = true
	for ci, c in before.contours do
		for i, q in c.pts do
			local j = V.reversed_index(#c.pts, c.closed == true, i)
			local r = p.contours[ci].pts[j]
			if not (close(r.x, q.x) and close(r.y, q.y)) then
				ok = false
			end
		end
	end
	check("reversed_index maps every point", ok)
	-- only some contours (a hole under nonzero)
	local h = V.parse("M0 0 L20 0 L20 20 L0 20 Z M5 5 L15 5 L15 15 L5 15 Z")
	local a1, a2 = area(h.contours[1]), area(h.contours[2])
	check("reverse one contour", V.reverse_path(h, { [2] = true }) == 1 and area(h.contours[1]) == a1 and area(h.contours[2]) == -a2)
	check("reverse handles swap", (function()
		local q = V.parse("M0 0 C0 -10 10 -10 10 0")
		V.reverse_path(q)
		return V.serialize(q) == "M10 0 C10 -10 0 -10 0 0"
	end)(), nil)
	check("reverse a lone point: nothing", V.reverse_path(V.parse("M3 3")) == 0)
end

-- a refit keeps the points where they were under any linear map, skew too
if needs("refit under any linear map (V.lin_of)", V.lin_of ~= nil) then
	-- box → parent: x, y, then `lin`, then flips about the box centre
	local function place(lin, x, y, w, h, fx, fy, vb, px, py)
		local bx = (px - vb[1]) * (w / vb[3])
		local by = (py - vb[2]) * (h / vb[4])
		if fx then
			bx = w - bx
		end
		if fy then
			by = h - by
		end
		return x + lin[1] * bx + lin[3] * by, y + lin[2] * bx + lin[4] * by
	end
	local cases = {
		{ name = "skew x", lin = { 1, 0, 0.6, 1 } },
		{ name = "skew y + scale", lin = { 1.5, 0.4, 0, 0.8 } },
		{ name = "rotated skew", lin = { 0.866, 0.5, -0.2, 1.1 } },
		{ name = "skew with flips", lin = { 1, 0.3, 0.5, 1 }, fx = true, fy = true },
	}
	for _, k in cases do
		local p = V.parse("M2 3 C5 -4 14 -1 18 6 L12 16 Z")
		local vb, w, h = { 0, 0, 20, 20 }, 40, 30
		local fit = V.refit(p, vb, w, h, true, k.lin, k.fx, k.fy)
		local ok = true
		for _, c in p.contours do
			for _, q in c.pts do
				local ax, ay = place(k.lin, 100, 50, w, h, k.fx, k.fy, vb, q.x, q.y)
				local bx, by = place(k.lin, 100 + fit.dx, 50 + fit.dy, fit.width, fit.height, k.fx, k.fy, fit.viewBox, q.x, q.y)
				if not (close(ax, bx, 1e-4) and close(ay, by, 1e-4)) then
					ok = false
				end
			end
		end
		check(`refit under {k.name}`, ok)
	end
	-- a rotation as a map gives what the angle gives
	local q = V.parse("M2 3 L18 6 L12 16 Z")
	local by_angle = V.refit(q, { 0, 0, 20, 20 }, 40, 40, true, 30)
	local by_map = V.refit(q, { 0, 0, 20, 20 }, 40, 40, true, V.lin_of(30))
	check("rotation as a map", close(by_angle.dx, by_map.dx) and close(by_angle.dy, by_map.dy))
	check("singular map falls back", V.lin_of({ 1, 2, 2, 4 })[1] == 1 and V.lin_of({ 1, 2, 2, 4 })[2] == 0)
end

-- an icon's drawing as one path, placed as the board draws it
if needs("icon conversion (V.from_icon)", V.from_icon ~= nil) then
	local stroked = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = {
		{ d = "M4 12h16", sw = 2, nofill = true, cap = "round", join = "round" },
		{ d = "M12 4v16", sw = 2, nofill = true, cap = "round", join = "round" },
	} }
	local p, st = V.from_icon(stroked, 48, 24)
	check("icon: stroked parts in one path", p ~= nil and #p.contours == 2, st)
	check("icon: stroke style", st and st.kind == "stroke" and close(st.thickness, 2) and st.cap == "round" and st.join == "round", st and st.thickness)
	-- 24×24 into 48×24: scale 1, centred (12 across)
	check("icon: fitted and centred", p and close(p.contours[1].pts[1].x, 16) and close(p.contours[1].pts[1].y, 12) and close(p.contours[2].pts[1].x, 24) and close(p.contours[2].pts[1].y, 4))
	local big = V.from_icon(stroked, 96, 96)
	local _, bst = V.from_icon(stroked, 96, 96)
	check("icon: stroke scales with the box", big and close(bst.thickness, 8))
	local filled = { vb = { x = 0, y = 0, w = 10, h = 10 }, parts = { { d = "M0 0h10v10h-10Z M3 3h4v4h-4Z", rule = "evenodd" } } }
	local fp, fst = V.from_icon(filled, 20, 20)
	check("icon: filled with its winding", fp and fst.kind == "fill" and fst.rule == "evenodd" and fst.thickness == nil and close(fp.contours[1].pts[2].x, 20))
	local arc = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z" } } }
	local ap = V.from_icon(arc, 24, 24)
	check("icon: arcs read", ap and V.count_points(ap) >= 4)
	local mixed = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M0 0h4v4Z" }, { d = "M4 12h16", sw = 2, nofill = true } } }
	local mp, mwhy = V.from_icon(mixed, 24, 24)
	check("icon: strokes and fills mixed refused", mp == nil and mwhy == "This icon mixes strokes and fills", mwhy)
	local toned = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M0 0h4v4Z", op = 0.4 }, { d = "M8 0h4v4Z" } } }
	check("icon: tones refused", V.from_icon(toned, 24, 24) == nil)
	local widths = { vb = { x = 0, y = 0, w = 24, h = 24 }, parts = { { d = "M4 12h16", sw = 2, nofill = true }, { d = "M12 4v16", sw = 1, nofill = true } } }
	check("icon: differing strokes refused", V.from_icon(widths, 24, 24) == nil)
	check("icon: not loaded", V.from_icon({ vb = { x = 0, y = 0, w = 24, h = 24 } }, 24, 24) == nil)
	check("icon convertible", V.CONVERTIBLE.icon == true)
end

print(`vector_path: {passed} passed, {failed} failed`)
if failed > 0 then
	error("vector_path tests failed")
end
