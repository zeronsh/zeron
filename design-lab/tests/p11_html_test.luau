--!nonstrict
-- Lane 11: engine/mesh_html.luau, the HTML export's mesh layers, on an
-- assembled plugin (design-lab/build/design-lab). Synthetic fixtures only.
-- Checks the sizing (scale, content, inward edges, layer and export
-- budgets), cold and warm output, opacity, the marker, the HTML export of
-- a turned and a skewed element, and stress limits (a 16x16 mesh, a
-- 20000 unit box, 40 meshes in one export) in the plain CLI. `-a dump <w> <h> <scale>
-- <fixture>` prints a layer's PNG and the full-scale reference raster for
-- tests/p11_html_accuracy_test.py instead.
local L = require("./file_format/lib")
local DesignFile, U = L.DesignFile, L.U
local B = "../build/design-lab/"
local MH = require(B .. "engine/mesh_html")
local MS = require(B .. "engine/mesh_scene")
local Mesh = require(B .. "tab/mesh_paint")

local args = { ... }
-- (the plain CLI, no service: layers drawn directly, without the one-slice
-- limit a caller that can't yield gets; tests/p11_service_test.py covers
-- the service's slices, budgets and marks)
MH.SYNC_SECONDS = 120
local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

local function curved(): any
	local m = Mesh.default(3, 3, { "#FF0000", "#FFD400", "#00C853", "#2962FF", "#FFFFFF", "#AA00FF", "#00E5FF", "#FF4081", "#000000" })
	m = Mesh.move_point(m, 5, 0.62, 0.4)
	m = Mesh.move_handle(m, 5, Mesh.RIGHT, 0.9, 0.2, true)
	m = Mesh.move_handle(m, 2, Mesh.BOTTOM, 0.3, 0.45, false)
	m = Mesh.move_handle(m, 8, Mesh.TOP, 0.7, 0.55, false)
	return m
end
local function soft(): any -- two colours, straight: needs few pixels
	return Mesh.default(2, 2, { "#3366FF", "#3366FF", "#FF9933", "#FF9933" })
end
local function dented(): any -- a side pulled into the box: a sharp edge
	local m = curved()
	return Mesh.move_point(m, 2, 0.5, 0.2)
end
local function big(): any -- 16x16 points (an import's most), shuffled colours
	local cols = {}
	for i = 1, 256 do
		local v = (i * 2654435761) % 4294967296
		table.insert(cols, string.format("#%06X", v % 16777216))
	end
	local m = Mesh.default(16, 16, cols)
	for i = 18, 238, 7 do
		local p = m.points[i]
		m = Mesh.move_point(m, i, p.pos[1] + 0.01, p.pos[2] - 0.008)
	end
	return m
end
local FIX = { curved = curved, soft = soft, dented = dented, big = big }
local function paint(m, op)
	local colors = Mesh.rgba(m)
	return { k = "mesh", mesh = m, colors = colors, mkey = "mesh:" .. MS.hash(Mesh.key(m, colors)), op = op, stand = { k = "linear" } }
end
local function png_size(css)
	local b64 = string.match(css, "base64,([^\"]+)\"")
	return b64 and #b64 * 3 // 4 or 0
end

-- dump for the accuracy test ---------------------------------------------------------------
if args[1] == "dump" then
	local bw, bh, scale = tonumber(args[2]), tonumber(args[3]), tonumber(args[4])
	local fx = FIX[args[5] or "curved"]()
	local P = paint(fx)
	MH.LEVELS = tonumber(args[6]) or MH.LEVELS
	MH.begin({ mesh_scale = scale })
	local t0 = os.clock()
	local css = MS.css(P, { w = bw, h = bh })
	print(string.format("TIME %.3f", os.clock() - t0))
	print("TAG " .. string.match(css, "^/%*(.-)%*/"))
	print("PNG " .. string.match(css, "base64,([^\"]+)\""))
	-- the old export: at most 128 px on the long side, stored PNG
	local ow, oh = Mesh.raster_size(bw, bh, math.min(128, math.max(8, math.ceil(math.max(bw, bh)))))
	print("OLD " .. Mesh.png_base64(P.mesh, P.colors, ow, oh))
	-- the reference: the format's raster at the export's device pixels
	local rw, rh = math.ceil(bw * scale), math.ceil(bh * scale)
	local rgba = Mesh.raster(P.mesh, P.colors, rw, rh)
	print(`REF {rw} {rh} {buffer.len(rgba)}`)
	print(Mesh.base64(buffer.tostring(rgba)))
	return
end

-- sizing ------------------------------------------------------------------------------------
do
	local C = curved()
	local cc = Mesh.rgba(C)
	local w, h, d = MH.size(C, cc, 400, 300, 2)
	check(math.max(w, h) > 128, `a curved six-colour mesh past the old 128 px cap ({w}x{h})`)
	check(w <= 800 and h <= 600 and d <= 2, "never past the export's scale")
	local w1, h1 = MH.size(C, cc, 400, 300, 1)
	check(w1 <= 400 and h1 <= 300 and w1 <= w, "a lower scale: no more pixels")
	local S = soft()
	local sw, sh, sd = MH.size(S, Mesh.rgba(S), 1000, 1000, 2)
	check(sd < 1 and sw >= 64, `a soft two-colour mesh needs well under the scale ({sw}x{sh}, {sd})`)
	local D = dented()
	local _, _, dd = MH.size(D, Mesh.rgba(D), 400, 300, 2)
	check(dd == 2, `a side pulled into the box: full scale for its edge ({dd})`)
	local tw, th = MH.size(C, cc, 4, 3, 2)
	check(tw == 8 and th == 6, `a tiny box: its device pixels ({tw}x{th})`)
	local hw, hh, hd = MH.size(C, cc, 20000, 20000, 2)
	check(hw * hh <= MH.LAYER_PIXELS and hw >= 64, `a 20000 unit box within one layer's pixels ({hw}x{hh})`)
	local lw, lh = MH.size(C, cc, 20000, 20, 2)
	check(lw * lh <= MH.LAYER_PIXELS and lh >= 1, `a long thin box ({lw}x{lh})`)
	local bw2, bh2 = MH.size(C, cc, 400, 300, 2, 10000)
	check(bw2 * bh2 <= 10000 * 1.05 or math.max(bw2, bh2) <= 64, `an export's budget shrinks the layer ({bw2}x{bh2})`)
end

-- the layer -----------------------------------------------------------------------------------
do
	local P = paint(curved())
	MH.forget()
	MH.begin()
	local t0 = os.clock()
	local cold = MS.css(P, { w = 400, h = 300 })
	local t_cold = os.clock() - t0
	t0 = os.clock()
	local warm = MS.css(P, { w = 400, h = 300 })
	local t_warm = os.clock() - t0
	check(cold == warm, "warm export: the same layer")
	check(t_warm < t_cold / 10, string.format("warm export from the cache (%.3fs vs %.3fs)", t_warm, t_cold))
	MH.forget()
	MH.begin()
	check(MS.css(P, { w = 400, h = 300 }) == cold, "cold again: the same bytes")
	check(string.match(cold, "^/%*mesh:%x+@400x300%*/url%(\"data:image/png;base64,iVBORw0KGgo") ~= nil, "marker, then the PNG")
	check(string.find(cold, "center / 100% 100% no-repeat", 1, true) ~= nil, "stretched over the box")
	local lw, lh = MH.size(P.mesh, P.colors, 400, 300, 2)
	check(png_size(cold) < lw * lh * 4 // 4, `compressed: {png_size(cold)} bytes for {lw}x{lh} ({lw * lh * 4} raw)`)
	local half = MS.css(paint(curved(), 0.5), { w = 400, h = 300 })
	check(string.match(half, "^/%*mesh:%x+@400x300o0%.500%*/") ~= nil, "opacity in the marker")
	check(half ~= cold, "opacity in the pixels")
	local s2 = MS.css(P, { w = 400.5, h = 300.25 })
	check(string.match(s2, "^/%*mesh:%x+@400%.5x300%.25%*/") ~= nil, "fractional boxes in the marker")
	local D = paint(dented())
	MH.begin()
	local two = MS.css(D, { w = 400, h = 300 })
	MH.begin({ mesh_scale = 1 })
	local one = MS.css(D, { w = 400, h = 300 })
	check(one ~= two and png_size(one) < png_size(two), "the export's scale reaches the layer")
	check(MS.css(P, { w = 400, h = 300 }) == cold, "a smooth mesh already under scale 1: the same layer")
end

-- the HTML export: turned and skewed elements keep a local, untransformed layer
do
	local MESH = { type = "mesh_gradient", columns = 3, rows = 3,
		colors = { "#FF0000", "#FFD400", "#00C853", "#2962FF", "#FFFFFF", "#AA00FF", "#00E5FF", "#FF4081", "#000000" },
		points = { { 0, 0 }, { 0.5, 0 }, { 1, 0 }, { 0, 0.5 }, { position = { 0.62, 0.4 }, rightHandle = { 0.28, -0.2 } }, { 1, 0.5 }, { 0, 1 }, { 0.5, 1 }, { 1, 1 } } }
	local DOC = { version = "2.26", children = {
		{ type = "frame", id = "f", name = "Screen", width = 800, height = 600, layout = "none", children = {
			{ type = "rectangle", id = "a", x = 10, y = 10, width = 300, height = 200, fill = U.deep_copy(MESH) },
			{ type = "rectangle", id = "b", x = 400, y = 300, width = 300, height = 200, rotation = 30, fill = U.deep_copy(MESH) },
		} },
	} }
	local d = DesignFile.fromDesignFile(U.deep_copy(DOC))
	local Export = require(B .. "engine/export")
	MH.forget()
	local html = Export.html(L.stored(d), nil, { scaffold = true })
	local tags = {}
	for t in string.gmatch(html, "/%*(mesh:%x+@[%d%.]+x[%d%.]+)%*/") do
		table.insert(tags, t)
	end
	check(#tags == 2, `two mesh layers ({#tags})`)
	check(tags[1] == tags[2] and string.find(tags[1] or "", "@300x200", 1, true), "the turned element's layer is its own box, as the plain one")
	check(string.find(html, "rotate(", 1, true) ~= nil, "the turn is the element's transform")
	local urls = {}
	for u in string.gmatch(html, "data:image/png;base64,([^\"&]+)") do
		table.insert(urls, u)
	end
	check(#urls == 2 and urls[1] == urls[2], "the same pixels for both (cached)")
	local html2 = Export.html(L.stored(d), nil, { scaffold = true })
	check(html2 == html, "a warm export: the same document")
	MH.forget()
	check(Export.html(L.stored(d), nil, { scaffold = true }) == html, "a cold export: the same document")
end

-- stress ----------------------------------------------------------------------------------------
do
	local G = paint(big())
	MH.forget()
	MH.begin()
	local t0 = os.clock()
	local css = MS.css(G, { w = 1200, h = 900 })
	local t = os.clock() - t0
	local w, h = MH.size(G.mesh, G.colors, 1200, 900, 2)
	check(w and w * h <= MH.LAYER_PIXELS, `a 16x16 mesh within a layer ({w}x{h})`)
	check(t < 20, string.format("a 16x16 mesh at 1200x900 in %.2fs", t))
	check(png_size(css) < 4 * 1024 * 1024, `its PNG {png_size(css)} bytes`)
	print(string.format("  16x16 at 1200x900: %dx%d, %.2fs, %d KiB, heap %d KiB", w, h, t, png_size(css) // 1024, gcinfo()))

	MH.forget()
	MH.begin()
	t0 = os.clock()
	local huge = MS.css(paint(curved()), { w = 20000, h = 20000 })
	t = os.clock() - t0
	check(string.find(huge, "iVBORw0KGgo", 1, true) ~= nil and t < 20, string.format("a 20000 unit box: %.2fs, %d KiB", t, png_size(huge) // 1024))
	print(string.format("  20000x20000: %.2fs, %d KiB", t, png_size(huge) // 1024))

	-- 40 meshes in one export: within its budget, later layers at the floor
	MH.forget()
	MH.begin({ mesh_pixels = 2 * 1024 * 1024 })
	t0 = os.clock()
	local total, n = 0, 0
	local base = curved()
	for i = 1, 40 do
		local m = Mesh.move_point(base, 5, 0.3 + i * 0.01, 0.4)
		local css2 = MS.css(paint(m), { w = 500, h = 400 })
		total += png_size(css2)
		if string.find(css2, "iVBORw0KGgo", 1, true) or string.find(css2, "!stand-in*/linear-gradient", 1, true) then
			n += 1 -- (a PNG, or past the budget a stand-in that says so)
		end
	end
	local rep = MH.last()
	check(rep.pixels <= 2 * 1024 * 1024, `the export's pixels within its budget ({rep.pixels})`)
	check(rep.reduced + rep.stand_ins == 0 or rep.reduced > 0, `past it: marked ({rep.reduced} reduced, {rep.stand_ins} stand-ins)`)
	t = os.clock() - t0
	check(n == 40 and t < 60, string.format("40 meshes at 500x400 in %.2fs, %d KiB", t, total // 1024))
	print(string.format("  40 meshes at 500x400: %.2fs, %d KiB", t, total // 1024))
	check(total < 12 * 1024 * 1024, "within share's 15 MiB page with room")
end

print(`p11_html: {passed} passed, {failed} failed`)
if failed > 0 then
	error("p11_html failed")
end
