-- Lane 11: mesh gradient model, editing operations, raster and PNG.
-- luau design-lab/tests/p11_mesh_test.luau [png]  (with "png": prints a
-- base64 PNG of a curved 3x3 mesh for p11_mesh_png_test.py)
local M = require("../overlay/tab/mesh_paint")

local function near(a, b, eps)
	return math.abs(a - b) <= (eps or 1e-6)
end

-- A design file paint: compact points, one with custom handles.
local file_fields = {
	type = "mesh_gradient", columns = 3, rows = 2, opacity = 0.8,
	colors = { "#ff0000", "#00ff00", "#0000ff", "#ffffff", "$brand", "#000000" },
	points = {
		{ 0, 0 }, { 0.5, 0 }, { 1, 0 },
		{ 0, 1 }, { position = { 0.5, 0.9 }, leftHandle = { -0.2, 0.1 }, topHandle = { 0, -0.4 } }, { 1, 1 },
	},
}
local m = assert(M.normalize(file_fields))
assert(m.cols == 3 and m.rows == 2 and #m.points == 6)
assert(near(m.points[2].r[1], 0.125) and near(m.points[2].b[2], 0.25), "default handles are a quarter cell")
assert(near(m.points[5].l[1], -0.2) and near(m.points[5].r[1], 0.125) and near(m.points[5].t[2], -0.4))
assert(m.points[5].color == "$brand")

-- Round trip keeps the file's form: plain points stay arrays, custom
-- handles only where they differ, enabled/opacity/blend carried.
local back = M.to_paint(m, file_fields)
assert(back.opacity == 0.8 and back.columns == 3 and back.rows == 2)
assert(back.points[1][1] == 0 and back.points[1][2] == 0, "default point written as {x, y}")
assert(back.points[5].position[2] == 0.9 and back.points[5].leftHandle[1] == -0.2 and back.points[5].rightHandle == nil)
assert(back.colors[5] == "$brand")

-- Missing points: positions on the grid. Bad data: dropped as the reference editor does.
local bare = assert(M.normalize({ type = "mesh_gradient", columns = 2, rows = 2, colors = { "#000", "#111", "#222", "#333" } }))
assert(bare.points[4].pos[1] == 1 and bare.points[4].pos[2] == 1)
assert(M.normalize({ type = "mesh_gradient", columns = 2, rows = 2, colors = { "#000" } }) == nil)
assert(M.normalize({ type = "mesh_gradient", columns = 1, rows = 2, colors = { "#000", "#fff" } }) == nil)
assert(M.normalize({ type = "mesh_gradient", columns = 2, rows = 2, colors = { "#0", "#1", "#2", "#3" }, points = { { 0, 0 } } }) == nil)
assert(M.normalize({ type = "gradient" }) == nil)
print("mesh model and the file format round trip passed")

-- Grid size keeps colours in reading order; defaults use the format's palette.
local d = M.default(3, 3)
assert(d.points[1].color == "#fa8f73" and d.points[5].color == "#fa8f73" and d.points[4].color == "#f2c76b")
local big = M.resize(d, 4, 2)
assert(big.cols == 5 and big.rows == 3 and big.points[2].color == "#8c5cd9")
assert(M.resize(d, 9, 0).cols == 6 and M.resize(d, 9, 0).rows == 2, "grid clamps to 1..5 cells")
assert(M.resize(d, 2, 2) == d, "same size is a no-op")

-- Point tools.
local sel = { [5] = true }
local moved = M.move_point(d, 5, 0.3, 0.7)
assert(moved.points[5].pos[1] == 0.3 and d.points[5].pos[1] == 0.5, "edits copy")
assert(M.reset_position(moved, sel).points[5].pos[1] == 0.5)
local bent = M.move_handle(d, 5, M.RIGHT, 0.8, 0.6, true)
assert(near(bent.points[5].r[1], 0.3) and near(bent.points[5].r[2], 0.1))
assert(near(bent.points[5].l[1], -0.3) and near(bent.points[5].l[2], -0.1), "mirrored handle")
local free = M.move_handle(d, 5, M.TOP, 0.5, 0.1, false)
assert(near(free.points[5].t[2], -0.4) and near(free.points[5].b[2], 0.125), "independent handle")
local reset = M.reset_curve(bent, sel)
assert(near(reset.points[5].r[1], 0.125) and near(reset.points[5].l[1], -0.125))
local ed = M.editable(d, sel)
assert(#ed == 8, "a middle point shows its four handles and four neighbour handles")
local ed2 = M.editable(d, { [1] = true, [2] = true })
-- point 1: right (2 selected: no neighbour handle), bottom + 4.top; point 2: left, right, 3.left, bottom, 5.top
assert(#ed2 == 8)
local colored = M.set_colors(d, { [1] = true, [9] = true }, "#123456")
assert(colored.points[1].color == "#123456" and colored.points[9].color == "#123456" and colored.points[2].color ~= "#123456")
local seq = { 1, 1, 1, 1, 1, 1, 1, 1 }
local k = 0
local sh = M.shuffle(d, nil, function(n)
	k += 1
	return seq[k] or 1
end)
local count = {}
for _, p in sh.points do
	count[p.color] = (count[p.color] or 0) + 1
end
assert(count["#fa8f73"] == 3 and count["#8c5cd9"] == 2, "a shuffle keeps the colours")
local only = M.shuffle(d, { [1] = true, [2] = true }, function()
	return 1
end)
assert(only.points[1].color == "#8c5cd9" and only.points[2].color == "#fa8f73" and only.points[3].color == d.points[3].color)
print("grid size, point, handle, reset and shuffle passed")

-- Tessellation matches the corners exactly and blends between them.
local two = M.default(2, 2, { "#ff0000", "#00ff00", "#0000ff", "#ffffff" })
local cols = M.rgba(two)
local xs, ys, cc, gw, gh = M.tessellate(two, cols, 8, 100, 50)
assert(gw == 9 and gh == 9)
assert(near(xs[1], 0) and near(ys[1], 0) and near(xs[gw * gh], 100) and near(ys[gw * gh], 50))
assert(near(cc[1][1], 255) and near(cc[2][gw], 255) and near(cc[3][(gh - 1) * gw + 1], 255))
local mid = 4 * gw + 5
assert(near(cc[1][mid], 255 / 4 + 255 / 4) and near(xs[mid], 50, 1e-6), "centre: bilinear smoothstep mix")
-- Multi-patch: shared edge vertices written once, positions continuous.
local x3, _, _, g3 = M.tessellate(d, M.rgba(d), 4, 1, 1)
assert(g3 == 9 and near(x3[5], 0.5) and near(x3[9], 1))

-- Raster: corners, clear outside a mesh pulled in from the edges.
local buf = M.raster(two, cols, 64, 32)
local function px(b, w, x, y)
	local o = (y * w + x) * 4
	return buffer.readu8(b, o), buffer.readu8(b, o + 1), buffer.readu8(b, o + 2), buffer.readu8(b, o + 3)
end
local r, g, b, a = px(buf, 64, 0, 0)
assert(r > 240 and g < 15 and b < 15 and a == 255, "top-left red")
r, g, b = px(buf, 64, 63, 31)
assert(r > 240 and g > 240 and b > 240, "bottom-right white")
local inset = M.copy(two)
inset.points[1].pos = { 0.5, 0.5 }
local ib = M.raster(inset, cols, 32, 32)
local _, _, _, ia = px(ib, 32, 1, 1)
assert(ia == 0, "outside the mesh stays clear")

-- Curved meshes are deterministic and keyed.
local k1 = M.key(bent, M.rgba(bent))
assert(k1 ~= M.key(d, M.rgba(d)) and k1 == M.key(M.copy(bent), M.rgba(bent)))
assert(#M.stand_in(M.rgba(d)) == 4 and #M.stand_in({ { 1, 2, 3, 255 } }) == 2)
assert(#M.outline(d) == 12)
local rw, rh = M.raster_size(300, 100, 96)
assert(rw == 96 and rh == 32)

-- PNG: chunk layout, stored deflate across blocks, base64 padding.
local png = M.png(buffer.create(4 * 200 * 100), 200, 100)
assert(string.sub(png, 1, 8) == "\137PNG\r\n\26\n" and string.sub(png, 13, 16) == "IHDR" and string.sub(png, -8, -5) == "IEND")
assert(M.base64("M") == "TQ==" and M.base64("Ma") == "TWE=" and M.base64("Man") == "TWFu")

local t0 = os.clock()
local big_png = M.png_base64(bent, M.rgba(bent), 96, 96)
local ms = (os.clock() - t0) * 1000
assert(#big_png > 1000)
print(string.format("tessellation, raster and PNG passed (96x96 curved mesh in %.1f ms)", ms))

if ({ ... })[1] == "png" then
	print("PNG " .. M.png_base64(bent, M.rgba(bent), 80, 60))
end
