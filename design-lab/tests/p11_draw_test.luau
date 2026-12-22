--!nonstrict
-- Lane 11: tab/mesh_draw.luau on a recording canvas (assembled plugin at
-- design-lab/build/design-lab). Checks the triangles (count, placement
-- through a turn, the two gradients of each), native layers when the host
-- has them, blend emulation over a backdrop, strokes, final pictures vs
-- the board's bitmaps (budget, zoom, coalescing), determinism, and lane
-- 22's API. `-a dump <scale> <turn>` prints the draw commands and the format's
-- raster for tests/p11_draw_accuracy_test.py instead.
local B = "../build/design-lab/"
local MD = require(B .. "tab/mesh_draw")
local Mesh = require(B .. "tab/mesh_paint")

local args = { ... }
local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

-- a fake ui: paths record their points, gradients their ends and stops
local function new_path()
	local p = { pts = {}, cmds = {} }
	function p:move(x, y)
		table.insert(self.cmds, { "M", x, y })
		table.insert(self.pts, { x, y })
		return self
	end
	function p:line(x, y)
		table.insert(self.cmds, { "L", x, y })
		table.insert(self.pts, { x, y })
		return self
	end
	function p:cubic(a, b, c, d, x, y)
		table.insert(self.cmds, { "C", a, b, c, d, x, y })
		return self
	end
	function p:close()
		table.insert(self.cmds, { "Z" })
		return self
	end
	return p
end
local jobs = {}
local effects = {}
local timers = {}
local fake = {
	path = new_path,
	linear = function(x1, y1, x2, y2, stops)
		return { k = "linear", x1 = x1, y1 = y1, x2 = x2, y2 = y2, stops = stops }
	end,
	render_canvas = function(draw, o)
		local job = { draw = draw, o = o }
		table.insert(jobs, job)
		return { after = function(_, ok, err)
			job.ok, job.err = ok, err
		end }
	end,
	decode_image = function(b64)
		return { after = function(_, ok)
			ok({ bitmap = b64 })
		end }
	end,
	effect = function(f)
		table.insert(effects, f)
		f()
	end,
	after = function(_, f)
		table.insert(timers, f)
	end,
}
MD.use_ui(fake)

local function recorder(features)
	local calls = {}
	local c = setmetatable({}, { __index = function(_, k)
		if k == "features" then
			return if features then function()
				return features
			end else nil
		end
		return function(_, ...)
			table.insert(calls, { k, ... })
		end
	end })
	return c, calls
end
local function count(calls, kind)
	local n = 0
	for _, c in calls do
		if c[1] == kind then
			n += 1
		end
	end
	return n
end

-- a curved 3x3 mesh of six colours
local function curved(): any
	local m = Mesh.default(3, 3, { "#FF0000", "#FFD400", "#00C853", "#2962FF", "#FFFFFF", "#AA00FF", "#00E5FF", "#FF4081", "#000000" })
	m = Mesh.move_point(m, 5, 0.62, 0.4)
	m = Mesh.move_handle(m, 5, Mesh.RIGHT, 0.9, 0.2, true)
	m = Mesh.move_handle(m, 2, Mesh.BOTTOM, 0.3, 0.45, false)
	m = Mesh.move_handle(m, 8, Mesh.TOP, 0.7, 0.55, false)
	return m
end
local function paint(m, op, blend)
	local colors = Mesh.rgba(m)
	return { k = "mesh", mesh = m, colors = colors, mkey = "mesh:" .. Mesh.key(m, colors), op = op, blend = blend, stand = { k = "linear" } }
end
local function turn(deg, x, y)
	local r = math.rad(deg)
	return { a = math.cos(r), b = math.sin(r), c = -math.sin(r), d = math.cos(r), e = x or 0, f = y or 0 }
end
local function bounds(it, m)
	local xs, ys = {}, {}
	for _, pt in { { 0, 0 }, { it.box.w, 0 }, { 0, it.box.h }, { it.box.w, it.box.h } } do
		table.insert(xs, m.a * pt[1] + m.c * pt[2] + m.e)
		table.insert(ys, m.b * pt[1] + m.d * pt[2] + m.f)
	end
	local x0, y0 = math.min(table.unpack(xs)), math.min(table.unpack(ys))
	return x0, y0, math.max(table.unpack(xs)) - x0, math.max(table.unpack(ys)) - y0
end
local function shape_path(it, m, out)
	local p = new_path()
	p.out = out
	return p
end

local M = curved()
local P = paint(M)
local IT = { id = "r", box = { w = 200, h = 160 }, shape = { k = "rect", r = { 12, 12, 12, 12 } } }

-- dump for the accuracy test -------------------------------------------------------------
if args[1] == "dump" then
	local scale, deg = tonumber(args[2]) or 1, tonumber(args[3]) or 0
	local w, h = 200, 160
	local map = turn(deg, 0, 0)
	map = { a = map.a * scale, b = map.b * scale, c = map.c * scale, d = map.d * scale, e = 0, f = 0 }
	local x0, y0, bw, bh = bounds(IT, map)
	map.e, map.f = -x0, -y0
	print(`SIZE {math.ceil(bw)} {math.ceil(bh)}`)
	print(`MAP {map.a} {map.b} {map.c} {map.d} {map.e} {map.f}`)
	local c, calls = recorder(nil)
	MD.draw_mesh(c, P, w, h, map, MD.steps_for(P.mesh, MD.FINAL_TRIS), MD.GROW, nil)
	for _, k in calls do
		if k[1] == "fill" then
			local pts = {}
			for _, pt in k[2].pts do
				table.insert(pts, string.format("%.4f %.4f", pt[1], pt[2]))
			end
			local b = k[3]
			if type(b) == "string" then
				print("S " .. table.concat(pts, " ") .. " " .. b)
			else
				print(string.format("G %s %.5f %.5f %.5f %.5f %s %s", table.concat(pts, " "), b.x1, b.y1, b.x2, b.y2, b.stops[1], b.stops[2]))
			end
		end
	end
	-- the format's raster (the reference) in the box
	local rgba = Mesh.raster(P.mesh, P.colors, w, h)
	local hexes = table.create(h)
	for y = 0, h - 1 do
		local row = table.create(w)
		for x = 0, w - 1 do
			local o = (y * w + x) * 4
			table.insert(row, string.format("%02x%02x%02x%02x", buffer.readu8(rgba, o), buffer.readu8(rgba, o + 1), buffer.readu8(rgba, o + 2), buffer.readu8(rgba, o + 3)))
		end
		table.insert(hexes, table.concat(row))
	end
	print("REF " .. w .. " " .. h)
	for _, r in hexes do
		print(r)
	end
	return
end

-- triangles -------------------------------------------------------------------------------
local steps = MD.steps_for(M, MD.FINAL_TRIS)
check(steps == 32, "the format's 32 steps for a 3x3 mesh in a final picture")
check(MD.steps_for(Mesh.default(9, 9), MD.FINAL_TRIS) < 32, "a large grid gets fewer steps")
check(MD.steps_for(M, MD.BOARD_TRIS) < steps, "lighter on the board")
local tris = MD.triangles(M, P.colors, 4, 200, 160, turn(0), nil)
check(#tris == 2 * 8 * 8, "2 triangles a cell")
local rt = MD.triangles(M, P.colors, 4, 200, 160, turn(90, 300, 0), nil)
-- (a turn of 90° about the origin, then 300 across: (x, y) -> (300 - y, x))
local ok_turn = true
for i, t in tris do
	local r = rt[i]
	for k = 0, 2 do
		local x, y = t[1 + 2 * k], t[2 + 2 * k]
		if math.abs(r[1 + 2 * k] - (300 - y)) > 1e-6 or math.abs(r[2 + 2 * k] - x) > 1e-6 then
			ok_turn = false
		end
	end
end
check(ok_turn, "every vertex through the turn")
local sk = MD.triangles(M, P.colors, 4, 200, 160, { a = 1, b = 0, c = 0.5, d = 1, e = 0, f = 0 }, nil)
check(math.abs(sk[1][4] - tris[1][4]) < 1e-9 and math.abs(sk[1][3] - (tris[1][3] + 0.5 * tris[1][4])) < 1e-9, "skew moves x by y")

-- each gradient: the first runs c0 (0) to c1 (1) and is 0 along v0-v2; the
-- second fades c2 in, 0 along v0-v1
local c, calls = recorder(nil)
MD.draw_mesh(c, P, 200, 160, turn(30, 50, 10), 4, 0, nil)
check(count(calls, "fill") >= 2 * 8 * 8, "fills drawn")
local good = 0
local grads = 0
for i = 1, #calls - 1 do
	local a, b = calls[i], calls[i + 1]
	if a[1] == "fill" and b[1] == "fill" and type(a[3]) == "table" and type(b[3]) == "table" and a[2] == b[2] then
		grads += 1
		local pts = a[2].pts
		local function param(g, x, y)
			local dx, dy = g.x2 - g.x1, g.y2 - g.y1
			return ((x - g.x1) * dx + (y - g.y1) * dy) / (dx * dx + dy * dy)
		end
		local g1, g2 = a[3], b[3]
		local p0 = param(g1, pts[1][1], pts[1][2])
		local p1 = param(g1, pts[2][1], pts[2][2])
		local p2 = param(g1, pts[3][1], pts[3][2])
		local q0 = param(g2, pts[1][1], pts[1][2])
		local q1 = param(g2, pts[2][1], pts[2][2])
		local q2 = param(g2, pts[3][1], pts[3][2])
		if math.abs(p0) < 1e-6 and math.abs(p1 - 1) < 1e-6 and math.abs(p2) < 1e-6 and math.abs(q0) < 1e-6 and math.abs(q1) < 1e-6 and math.abs(q2 - 1) < 1e-6 and string.sub(g2.stops[1], 8, 9) == "00" then
			good += 1
		end
	end
end
check(grads > 50 and good == grads, `barycentric gradients ({good}/{grads})`)
local flat = paint(Mesh.default(2, 2, { "#336699", "#336699", "#336699", "#336699" }))
c, calls = recorder(nil)
MD.draw_mesh(c, flat, 100, 100, turn(0), 4, 0.5, nil)
check(count(calls, "fill") == 32 and type(calls[1][3]) == "string" and calls[1][3] == "#336699FF", "one colour: solid fills")

-- final pictures ----------------------------------------------------------------------------
MD.forget()
local c1, k1 = recorder(nil)
check(MD.fill(c1, IT, turn(20, 40, 30), 1, P, shape_path, bounds, nil), "final drawn")
check(k1[1][1] == "clip" and k1[#k1][1] == "restore" and count(k1, "image") == 0 and #jobs == 0, "final: triangles clipped to the outline, no bitmap")
local c2, k2 = recorder(nil)
MD.fill(c2, IT, turn(20, 40, 30), 1, P, shape_path, bounds, nil)
local same = #k1 == #k2
for i = 1, math.min(#k1, #k2) do
	local a, b = k1[i], k2[i]
	if a[1] ~= b[1] or (type(a[3]) == "string" and a[3] ~= b[3]) or (type(a[3]) == "table" and (a[3].x2 ~= b[3].x2 or a[3].stops[2] ~= b[3].stops[2])) then
		same = false
		break
	end
end
check(same, "cold and warm final pictures record the same commands")
-- opacity folds into colours without native layers; a layer isolates it when there is one
local half = paint(M, 0.5)
local c3, k3 = recorder(nil)
MD.fill(c3, IT, turn(0), 1, half, shape_path, bounds, nil)
check(count(k3, "layer") == 0 and string.sub(k3[2][3].stops[1], 8, 9) == "80", "opacity in the colours")
local feats = { version = 1, layer = true, blend = true, mask = true }
local c4, k4 = recorder(feats)
MD.fill(c4, IT, turn(0), 1, paint(M, 0.5, "multiply"), shape_path, bounds, nil)
check(k4[1][1] == "layer" and k4[1][2].opacity == 0.5 and k4[1][2].blend == "multiply" and k4[#k4][1] == "end_layer", "native layer: opacity and blend")
check(string.sub(k4[3][3].stops[1], 8, 9) == "FF", "native layer: colours untouched")
-- blend without native layers: over the solid fill of what holds it
local nodes = {
	{ id = "f", n = 1, fill = { { k = "solid", color = "#808080FF" } } },
	{ id = "r", box = IT.box, shape = IT.shape, fill = { paint(M, nil, "multiply") } },
}
local c5, k5 = recorder(nil)
MD.fill(c5, nodes[2], turn(0), 1, nodes[2].fill[1], shape_path, bounds, nodes)
local first = k5[2][3]
local plain = MD.triangles(M, P.colors, 32, 200, 160, turn(0), nil)[1][7]
local want = string.format("#%02X", math.floor(plain[1] * 128 / 255 + 0.5))
check(count(k5, "layer") == 0 and string.sub(first.stops[1], 1, 3) == want, `multiply over the frame's grey ({first.stops[1]} vs {want}..)`)
local own = paint(M, nil, "screen")
local item_own = { id = "o", box = IT.box, fill = { { k = "solid", color = "#000000FF" }, own } }
local bk = MD.backdrop(nil, item_own, own)
check(bk and bk[1] == 0 and bk[4] == 255, "the item's own solid under the mesh is its backdrop")
check(MD.backdrop(nil, { id = "o", fill = { own, { k = "solid", color = "#000000FF" } } }, own) == nil, "a solid over the mesh isn't")
check(MD.backdrop(nodes, { id = "zz" }) == nil and MD.backdrop({ { id = "r" } }, { id = "r" }) == nil, "no backdrop known: normal")
local bo = MD.blend_over("screen", { 0, 0, 255, 255 }, { 255, 0, 0, 200 })
check(math.abs(bo[1] - 255) < 1e-6 and math.abs(bo[3] - 255) < 1e-6 and bo[4] == 200, "screen formula")
local lu = MD.blend_over("luminosity", { 255, 0, 0, 255 }, { 128, 128, 128, 255 })
check(lu[1] > lu[2] and math.abs(0.3 * lu[1] + 0.59 * lu[2] + 0.11 * lu[3] - 128) < 1, "luminosity keeps the backdrop's hue")
check(MD.mode("linearDodge") == "plus" and MD.mode("normal") == nil and MD.mode("bogus") == nil, "blend names")

-- strokes -------------------------------------------------------------------------------------
local S = { w = { 6, 6, 6, 6 }, align = "inside" }
local c6, k6 = recorder(nil)
check(MD.stroke(c6, IT, turn(15, 10, 10), 1, P, S, shape_path, nil), "stroke without native mask: ring clip")
local ring = k6[1][2]
local moves = 0
for _, cmd in ring.cmds do
	if cmd[1] == "M" then
		moves += 1
	end
end
check(k6[1][1] == "clip" and moves == 2 and k6[#k6][1] == "restore", "ring: outer and inner contours")
check(not MD.stroke(c6, IT, turn(0), 1, P, { w = { 2, 2, 2, 2 }, dash = { 4, 2 } }, shape_path, nil), "dashed without a mask: the stand-in")
check(not MD.stroke(c6, IT, turn(0), 1, P, { w = { 1, 2, 1, 2 } }, shape_path, nil), "sides of their own widths: the stand-in")
check(not MD.stroke(c6, { id = "x", box = IT.box, shape = { k = "path", d = "M0 0" } }, turn(0), 1, P, S, shape_path, nil), "a path without a mask: the stand-in")
local c7, k7 = recorder(feats)
check(MD.stroke(c7, { id = "x", box = IT.box, shape = { k = "path", d = "M0 0" } }, turn(0), 1, P, { w = { 4, 4, 4, 4 }, align = "center", dash = { 4, 2 } }, shape_path, nil), "native mask: any outline, dashes too")
local mi, si = 0, 0
for i, k in k7 do
	if k[1] == "mask" then
		mi = i
	elseif k[1] == "stroke" then
		si = i
	end
end
check(k7[1][1] == "layer" and mi > 1 and si > mi and k7[si][4] == 4 and k7[si][5].dash and k7[si][2].out == 0 and k7[#k7][1] == "end_layer", "native mask: layer, mesh, mask, stroke, end")
local ell = { id = "e", box = { w = 80, h = 60 }, shape = { k = "ellipse" } }
local c8, k8 = recorder(nil)
check(MD.stroke(c8, ell, turn(0), 1, P, { w = { 3, 3, 3, 3 }, align = "outside" }, shape_path, nil), "ellipse ring")
local cubics = 0
for _, cmd in k8[1][2].cmds do
	if cmd[1] == "C" then
		cubics += 1
	end
end
check(cubics == 8, "ellipse ring: two four-arc contours")

-- the board ---------------------------------------------------------------------------------
MD.forget()
table.clear(jobs)
MD.on_board = function()
	return true
end
local zoom = { zoom = 1 }
local view = { peek = function()
	return zoom
end, get = function()
	return zoom
end }
local stop = MD.watch(view)
check(MD.bucket() == 2, "zoom 1 on a HiDPI board: 2 pixels a unit")
local told = {}
MD.notify = function(k)
	table.insert(told, k)
end
local cb, kb = recorder(nil)
check(MD.fill(cb, IT, turn(0, 5, 5), 1, P, shape_path, bounds, nil), "board drawn while its bitmap is made")
check(count(kb, "image") == 0 and count(kb, "fill") > 100 and count(kb, "fill") < 4000, "meanwhile: lighter triangles, never the stand-in")
check(#jobs == 1 and jobs[1].o.scale == 2 and jobs[1].o.width == 200 and jobs[1].o.x == 5, "one bitmap asked at the board's zoom, where the layer is")
MD.fill(cb, IT, turn(0, 5, 5), 1, P, shape_path, bounds, nil)
check(#jobs == 1, "asked once")
-- the bitmap's own drawing is the final one
local cj, kj = recorder(nil)
jobs[1].draw(cj)
check(kj[1][1] == "clip" and count(kj, "fill") >= 2 * 4 * 32 * 32, "the bitmap: the format's full grid")
jobs[1].ok("PNG1")
check(told[1] == P.mkey, "arrival redraws the roots showing it")
table.clear(kb)
MD.fill(cb, IT, turn(0, 70, 5), 0.5, P, shape_path, bounds, nil)
check(#kb == 1 and kb[1][1] == "image" and kb[1][2].bitmap == "PNG1" and kb[1][3] == 70 and kb[1][7].opacity == 0.5, "moved: the same bitmap, where it is now, faded")
check(MD.kept() == 400 * 320 * 4, "bytes counted")
-- zoom in: a sharper one asked, the old one shown meanwhile, the board told
zoom.zoom = 3
for _, f in effects do
	f()
end
for _, f in timers do
	f()
end
table.clear(timers)
check(MD.bucket() == 8 and #told == 2, "zoom into another power of two redraws")
table.clear(kb)
MD.fill(cb, IT, turn(0, 5, 5), 1, P, shape_path, bounds, nil)
check(#jobs == 2 and jobs[2].o.scale == 8 and #kb == 1 and kb[1][1] == "image" and kb[1][2].bitmap == "PNG1", "sharper asked; the nearest shown meanwhile")
-- a turn in progress keeps only its latest bitmap waiting
MD.PARALLEL = 0
for deg = 1, 5 do
	MD.fill(cb, IT, turn(deg, 5, 5), 1, P, shape_path, bounds, nil)
end
MD.PARALLEL = 2
check(#jobs == 2, "none started while held")
jobs[2].ok("PNG2")
check(#jobs == 3, "after one lands, the next starts")
local deg5 = jobs[3]
local cz, kz = recorder(nil)
deg5.draw(cz)
check(#jobs == 3, "only the latest turn waited")
-- budget: bitmaps past it go, least recently drawn first
MD.BUDGET = 400 * 320 * 4 * 2
deg5.ok("PNG3")
check(MD.kept() <= MD.BUDGET, "within the budget")
MD.BUDGET = 64 * 1024 * 1024
-- an export capture inside Motion.board: the final drawing
table.clear(kb)
local before = #jobs
MD.final(function()
	MD.fill(cb, IT, turn(33, 5, 5), 1, P, shape_path, bounds, nil)
end)
check(#jobs == before and count(kb, "image") == 0 and count(kb, "fill") >= 2 * 4 * 32 * 32, "MeshDraw.final: full triangles inside Motion.board")
-- a failed render: drawn as triangles, not asked again
MD.forget()
table.clear(jobs)
MD.fill(cb, IT, turn(0), 1, P, shape_path, bounds, nil)
jobs[1].err("boom")
table.clear(kb)
MD.fill(cb, IT, turn(0), 1, P, shape_path, bounds, nil)
check(#jobs == 1 and count(kb, "image") == 0 and count(kb, "fill") > 0, "failed: triangles, no retry loop")
-- native blend on the board: the bitmap inside a layer
local cn, kn = recorder(feats)
MD.forget()
table.clear(jobs)
local bp = paint(M, nil, "screen")
MD.fill(cn, IT, turn(0), 1, bp, shape_path, bounds, nil)
jobs[1].ok("PNG4")
table.clear(kn)
MD.fill(cn, IT, turn(0), 1, bp, shape_path, bounds, nil)
check(#kn == 3 and kn[1][1] == "layer" and kn[1][2].blend == "screen" and kn[2][1] == "image" and kn[3][1] == "end_layer", "board blend: the bitmap in a native layer")
stop()
MD.on_board = function()
	return false
end
MD.notify = nil

-- lane 22 ------------------------------------------------------------------------------------
check(MD.ready(P, 200, 160):await() == true, "ready: at once")
local got
MD.ready(P, 200, 160):after(function(v)
	got = v
end)
check(got == true and MD.ready({ k = "mesh" }):await() == false, "ready: after, and false without a mesh")
check(MD.bitmap(P, 10, 10) ~= nil, "older polling ends at once")
table.clear(jobs)
MD.png(P, 200, 160, 4)
check(#jobs == 1 and jobs[1].o.scale == 4 and jobs[1].o.width == 200, "png at the asked scale")
MD.png(P, 4000, 4000, 4)
check(jobs[2].o.scale < 4 and math.ceil(4000 * jobs[2].o.scale) ^ 2 <= 8 * 1024 * 1024, "png within the raster cap")

print(`lane 11 mesh draw: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures")
end
