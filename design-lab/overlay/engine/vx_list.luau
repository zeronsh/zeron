--!nonstrict
-- A frame's scene items as a display list for vector export (lane 22), in
-- the Canvas's order (tab/draw.luau draw_root): shadows, fills, text or
-- icon, then what's inside (clipped by a clipping frame), then the stroke.
-- Coordinates are the document's, minus the frame's top left. Both writers
-- (engine/vx_svg.luau, engine/vx_pdf.luau) read the same list.
--
-- ops:
--   { k = "push", op = alpha?, clip = cmds?, blur = r? }  ... { k = "pop" }
--   { k = "fill", cmds, rule, paint }      paint: {k="solid", r,g,b,a} | {k="linear", x1,y1,x2,y2, stops} | {k="radial", m, stops}
--   { k = "stroke", cmds, paint, width, dash?, cap?, join?, clip? = {cmds, outside?} }
--   { k = "shadow", cmds, x, y, blur, spread, paint, inner? , outline? }
--   { k = "image", src, x, y, w, h (the item's own box), m (map), mode, a, clip = cmds }
--   { k = "text", it, lay, face?, m, paint, cmds? (outline), deco = {{x,y,w,t}} }
--   { k = "slot", slot, id, x, y, w, h, why, a }     raster pieces the window draws
--
-- opts: { target = "svg" | "pdf", fonts = vx_fonts, measure = fn?, outline = bool,
--         slots = bool (pieces may be drawn), image_ok = fn(src) -> bool }
-- report: { warnings = { [text] = true }, slots = { ... }, missing = { ... } }

local Geom = require("./vx_geom")
local Text = require("./vx_text")
-- (lane 10's compositor says which items only pixels show: reports/render.md)
local ok_c, Composite = pcall(function() return require("./composite") end)
if not ok_c or type(Composite) ~= "table" or type(Composite.support) ~= "function" then
	Composite = nil
end

local M = {}

local function warn(report: any, text: string)
	if not report.warnings[text] then
		report.warnings[text] = true
		table.insert(report.order, text)
	end
end
M.warn = warn

local function stops_of(p: any, a: number): { any }
	local out = {}
	for _, s in p.stops or {} do
		local r, g, b, al = Geom.rgba(s.color, a * (p.op or 1))
		table.insert(out, { pos = s.pos or 0, r = r, g = g, b = b, a = al })
	end
	return out
end

-- Lane 11's pure mesh module (reports/11-contract.md): the format's mesh raster
-- for SVG; PDF writes the patches themselves as a Type 7 shading.
local ok_mp, MeshPaint = pcall(function() return require("../tab/mesh_paint") end)
if not ok_mp or type(MeshPaint) ~= "table" or type(MeshPaint.png_base64) ~= "function" then
	MeshPaint = nil
end
-- Lane 11's engine/mesh_html.luau (18f23fd2a): a mesh as a deflated PNG in
-- plain Luau, no `buffer` (the service has none), yielding inside a task.
-- (M.MeshHtml, so tests can take it away)
local ok_mh, MeshHtml = pcall(function() return require("./mesh_html") end)
if not ok_mh or type(MeshHtml) ~= "table" or type(MeshHtml.image) ~= "function" or type(MeshHtml.base64) ~= "function" then
	MeshHtml = nil
end
M.MeshHtml = MeshHtml
-- tab/mesh_paint's raster and PNG need Luau's `buffer` (a function, so
-- tests can take it away).
function M.has_buffer(): boolean
	return type(buffer) == "table" and type(buffer.create) == "function"
end
-- Whether this engine can raster a mesh for SVG now (else the window's piece).
function M.mesh_raster_ok(): boolean
	return M.MeshHtml ~= nil or (MeshPaint ~= nil and M.has_buffer())
end

-- One export's mesh rasters, shared by every layer of every frame in it:
-- pixels, seconds on the clock (other tasks' turns included) and layers.
M.MESH_SCALE = 2 -- pixels a point for an SVG mesh, unless opts.mesh_scale
M.MESH_PIXELS = 4 * 1024 * 1024
M.MAX_MESH_PIXELS = 16 * 1024 * 1024
M.MESH_SECONDS = 20
M.MESH_LAYERS = 256
M.MESH_COST = 8e-6 -- seconds a pixel, until this export has measured its own
M.MESH_MIN_LONG = 16 -- a raster's long side at least, else left out
M.clock = os.clock -- (tests may step it)
M.MASK_ROWS = 8 -- mask rows between deadline checks
function M.mesh_budget(opts: any?): any
	local o = if type(opts) == "table" then opts else {}
	local px, sc = tonumber(o.mesh_pixels), tonumber(o.mesh_scale)
	return {
		pixels = if px and px > 0 and px < math.huge then math.min(px, M.MAX_MESH_PIXELS) else M.MESH_PIXELS,
		scale = if sc and sc > 0 and sc < math.huge then math.min(sc, 8) else M.MESH_SCALE,
		seconds = M.MESH_SECONDS, layers = M.MESH_LAYERS,
		spent = 0, used = 0, count = 0, failed = 0, started = nil, rate = nil,
	}
end

-- Seconds this export's meshes have left (0 when none).
local function time_left(b: any): number
	b.started = b.started or M.clock()
	return math.max(0, b.seconds - (M.clock() - b.started))
end

-- What a layer may still take: (pixels, nil) or (nil, why it's left out).
local function allowance(b: any): (number?, string?)
	if b.count >= b.layers then
		return nil, `more than {b.layers} mesh layers in one export`
	end
	local t_left = time_left(b)
	if t_left <= 0 then
		return nil, "past the export's mesh time"
	end
	local px = math.min(b.pixels - b.spent, math.floor(t_left / (b.rate or M.MESH_COST)))
	if px < M.MESH_MIN_LONG * M.MESH_MIN_LONG then
		return nil, if b.pixels - b.spent < M.MESH_MIN_LONG * M.MESH_MIN_LONG then "past the export's mesh pixels" else "past the export's mesh time"
	end
	return px, nil
end

-- What a layer cost, drawn or not: its time and its place among the layers
-- always, its pixels when drawn.
local function charge(b: any, px: number, t0: number)
	b.count += 1
	b.spent += px
	b.used += M.clock() - t0
	if px == 0 then
		b.failed += 1
	end
	if b.spent >= 4096 then
		b.rate = math.max(M.MESH_COST * 0.1, b.used / b.spent)
	end
end

-- The largest density (pixels a point) at most `s` whose w x h raster
-- fits `px` pixels, rounding up included.
local function fit_scale(w: number, h: number, s: number, px: number): number
	local d = math.min(s, math.sqrt(px / (w * h)))
	while d > 0 and math.ceil(w * d) * math.ceil(h * d) > px do
		d *= 0.98
	end
	return d
end

-- A paint over item `it` (its own size) under map `m`, in document space.
local function paint_of(p: any, it: any, m: any, a: number): any
	if p.k == "mesh" and type(p.mesh) == "table" and type(p.colors) == "table" then
		local f = a * (p.op or 1)
		local colors = {}
		for i, c in p.colors do
			colors[i] = { c[1] or 0, c[2] or 0, c[3] or 0, math.floor((c[4] or 255) * f + 0.5) }
		end
		return { k = "mesh", mesh = p.mesh, colors = colors, m = m, w = math.max(it.box.w, 0.01), h = math.max(it.box.h, 0.01), blend = p.blend }
	end
	if p.k == "solid" then
		local r, g, b, al = Geom.rgba(p.color, a * (p.op or 1))
		return { k = "solid", r = r, g = g, b = b, a = al, blend = p.blend }
	end
	if p.k == "linear" or p.k == "radial" then
		local stops = stops_of(p, a)
		if #stops == 0 then
			return nil
		end
		if #stops == 1 then
			local s = stops[1]
			return { k = "solid", r = s.r, g = s.g, b = s.b, a = s.a, blend = p.blend }
		end
		local w, h = it.box.w, it.box.h
		local c = p.center or {}
		local cx, cy = c.x or 0.5, c.y or 0.5
		if p.k == "linear" then
			local len = (p.size and (p.size.h or p.size.height)) or 1
			local r = math.rad(p.rot or 0)
			local dx, dy = -math.sin(r), -math.cos(r)
			local x1, y1 = Geom.apply(m, (cx - dx * len / 2) * w, (cy - dy * len / 2) * h)
			local x2, y2 = Geom.apply(m, (cx + dx * len / 2) * w, (cy + dy * len / 2) * h)
			return { k = "linear", x1 = x1, y1 = y1, x2 = x2, y2 = y2, stops = stops, blend = p.blend }
		end
		local sw = (p.size and (p.size.w or p.size.width)) or 1
		local sh = (p.size and (p.size.h or p.size.height)) or 1
		local rx, ry = math.max(0.01, sw * w / 2), math.max(0.01, sh * h / 2)
		local t = math.rad(-(p.rot or 0))
		-- unit circle -> ellipse turned about its centre -> document
		local u = { a = math.cos(t) * rx, b = math.sin(t) * rx, c = -math.sin(t) * ry, d = math.cos(t) * ry, e = cx * w, f = cy * h }
		return { k = "radial", m = Geom.mul(m, u), stops = stops, blend = p.blend }
	end
	return nil
end
M.paint_of = paint_of

-- A mesh on a stroke or text: its linear stand-in, as the board draws it,
-- said in the warnings.
local function flat(p: any, report: any, what: string): any
	if p.k == "mesh" then
		warn(report, `A mesh gradient on {what} is drawn as its linear stand-in, as on the board`)
		return p.stand or { k = "solid", color = "#808080FF" }
	end
	return p
end
M.flat = flat

local function bez(a: number, b: number, c: number, d: number, t: number): number
	local u = 1 - t
	return u * u * u * a + 3 * u * u * t * b + 3 * u * t * t * c + t * t * t * d
end
-- The cubic's control points over [t0, t1] (blossoms), one coordinate.
local function seg(p: { number }, t0: number, t1: number): { number }
	local function blossom(a: number, b: number, c: number): number
		local l1 = { p[1] + (p[2] - p[1]) * a, p[2] + (p[3] - p[2]) * a, p[3] + (p[4] - p[3]) * a }
		local l2 = { l1[1] + (l1[2] - l1[1]) * b, l1[2] + (l1[3] - l1[2]) * b }
		return l2[1] + (l2[2] - l2[1]) * c
	end
	return { blossom(t0, t0, t0), blossom(t0, t0, t1), blossom(t0, t1, t1), blossom(t1, t1, t1) }
end
local function smooth(t: number): number
	return t * t * (3 - 2 * t)
end

-- A mesh paint as bicubic patches in document space: { pts = 16 {x, y}
-- (net[row][col], rows along v), cols = 4 {r, g, b, a} 0..1 (u0v0, u1v0,
-- u0v1, u1v1) }. Each of the mesh's patches (lane 11's control net: edges
-- from the handles, twists by the parallelogram rule) is cut `sub` × `sub`
-- so the colours follow the format's smoothstep blend between corners.
function M.mesh_patches(p: any, sub: number?): { any }
	local n = sub or 4
	local mesh, colors = p.mesh, p.colors
	local cols, rows = mesh.cols, mesh.rows
	local P = mesh.points
	local out = {}
	for pr = 0, rows - 2 do
		for pc = 0, cols - 2 do
			local i00 = pr * cols + pc + 1
			local i01, i10, i11 = i00 + 1, i00 + cols, i00 + cols + 1
			local q00, q01, q10, q11 = P[i00], P[i01], P[i10], P[i11]
			local C, T, D, K = q00.pos, q01.pos, q10.pos, q11.pos
			local j = { C[1] + q00.r[1], C[2] + q00.r[2] }
			local N = { T[1] + q01.l[1], T[2] + q01.l[2] }
			local F = { D[1] + q10.r[1], D[2] + q10.r[2] }
			local L = { K[1] + q11.l[1], K[2] + q11.l[2] }
			local te = { C[1] + q00.b[1], C[2] + q00.b[2] }
			local ne = { D[1] + q10.t[1], D[2] + q10.t[2] }
			local ie = { T[1] + q01.b[1], T[2] + q01.b[2] }
			local oe = { K[1] + q11.t[1], K[2] + q11.t[2] }
			local ce = { j[1] + te[1] - C[1], j[2] + te[2] - C[2] }
			local ue = { N[1] + ie[1] - T[1], N[2] + ie[2] - T[2] }
			local fe = { F[1] + ne[1] - D[1], F[2] + ne[2] - D[2] }
			local me = { L[1] + oe[1] - K[1], L[2] + oe[2] - K[2] }
			local net = { { C, j, N, T }, { te, ce, ue, ie }, { ne, fe, me, oe }, { D, F, L, K } }
			local c00, c01, c10, c11 = colors[i00], colors[i01], colors[i10], colors[i11]
			local function color(u: number, v: number): { number }
				local su, sv = smooth(u), smooth(v)
				local w00, w01, w10, w11 = (1 - sv) * (1 - su), (1 - sv) * su, sv * (1 - su), sv * su
				local c = {}
				for k = 1, 4 do
					c[k] = (w00 * c00[k] + w01 * c01[k] + w10 * c10[k] + w11 * c11[k]) / 255
				end
				return c
			end
			for sv = 0, n - 1 do
				local v0, v1 = sv / n, (sv + 1) / n
				for su = 0, n - 1 do
					local u0, u1 = su / n, (su + 1) / n
					-- rows cut along u, then each column along v
					local cutu = {}
					for r = 1, 4 do
						local row = net[r]
						local xs = seg({ row[1][1], row[2][1], row[3][1], row[4][1] }, u0, u1)
						local ys = seg({ row[1][2], row[2][2], row[3][2], row[4][2] }, u0, u1)
						cutu[r] = { xs, ys }
					end
					local pts = {}
					local grid = {}
					for c = 1, 4 do
						local xs = seg({ cutu[1][1][c], cutu[2][1][c], cutu[3][1][c], cutu[4][1][c] }, v0, v1)
						local ys = seg({ cutu[1][2][c], cutu[2][2][c], cutu[3][2][c], cutu[4][2][c] }, v0, v1)
						for r = 1, 4 do
							grid[r] = grid[r] or {}
							grid[r][c] = { Geom.apply(p.m, xs[r] * p.w, ys[r] * p.h) }
						end
					end
					for r = 1, 4 do
						for c = 1, 4 do
							table.insert(pts, grid[r][c])
						end
					end
					table.insert(out, { pts = pts, cols = { color(u0, v0), color(u1, v0), color(u0, v1), color(u1, v1) } })
				end
			end
		end
	end
	return out
end
M._bez = bez

-- A mesh paint's alpha as a grey raster, straight alpha: { w, h, bytes (one
-- a pixel, top row first) }, or nil and why. PDF puts it in a soft mask:
-- viewers draw image soft masks alike, while some (poppler) draw a Type 7
-- shading inside a soft mask as opaque. Lane 11's tessellation and
-- MeshPaint.raster's triangle rule, in plain tables (no `buffer`), at most
-- 256 px on the long side, within the export's mesh budget `b`.
M.MASK_LONG = 256
function M.mesh_alpha(p: any, b: any?): (any, string?)
	if not MeshPaint or type(MeshPaint.tessellate) ~= "function" or type(MeshPaint.raster_size) ~= "function" then
		return nil, "lane 11's mesh module isn't in this build"
	end
	b = b or M.mesh_budget()
	local px, why = allowance(b)
	if not px then
		return nil, why
	end
	local long = math.clamp(math.ceil(math.max(p.w, p.h)), 32, M.MASK_LONG)
	local rw, rh = MeshPaint.raster_size(p.w, p.h, long)
	while rw * rh > px and long > M.MESH_MIN_LONG do
		long = math.max(M.MESH_MIN_LONG, math.floor(long * 0.9))
		rw, rh = MeshPaint.raster_size(p.w, p.h, long)
	end
	if rw * rh > px then
		return nil, "past the export's mesh pixels"
	end
	local t0 = M.clock()
	local deadline = t0 + time_left(b)
	local ok, xs, ys, cc, gw, gh = pcall(MeshPaint.tessellate, p.mesh, p.colors, MeshPaint.steps(p.mesh, math.max(rw, rh)), rw, rh)
	if not ok then
		charge(b, 0, t0)
		return nil, "unreadable mesh: " .. tostring(xs)
	end
	local late = false
	local ca = cc[4]
	local a = table.create(rw * rh, 0)
	local function tri(i0: number, i1: number, i2: number)
		local x0, y0, x1, y1, x2, y2 = xs[i0], ys[i0], xs[i1], ys[i1], xs[i2], ys[i2]
		local area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)
		if math.abs(area) < 1e-12 then
			return
		end
		local minx, maxx = math.max(0, math.floor(math.min(x0, x1, x2))), math.min(rw - 1, math.ceil(math.max(x0, x1, x2)))
		local miny, maxy = math.max(0, math.floor(math.min(y0, y1, y2))), math.min(rh - 1, math.ceil(math.max(y0, y1, y2)))
		local inv = 1 / area
		for py = miny, maxy do
			if (py - miny) % M.MASK_ROWS == 0 and M.clock() >= deadline then
				late = true
				return
			end
			local cy = py + 0.5
			for qx = minx, maxx do
				local cx = qx + 0.5
				local w0 = ((x1 - cx) * (y2 - cy) - (x2 - cx) * (y1 - cy)) * inv
				local w1 = ((x2 - cx) * (y0 - cy) - (x0 - cx) * (y2 - cy)) * inv
				local w2 = 1 - w0 - w1
				if w0 >= -1e-6 and w1 >= -1e-6 and w2 >= -1e-6 then
					a[py * rw + qx + 1] = math.clamp(math.floor(w0 * ca[i0] + w1 * ca[i1] + w2 * ca[i2] + 0.5), 0, 255)
				end
			end
		end
	end
	for e = 0, gh - 2 do
		for t = 0, gw - 2 do
			local n = e * gw + t + 1
			tri(n, n + gw, n + 1)
			tri(n + gw, n + 1, n + gw + 1)
			if late then
				charge(b, 0, t0)
				return nil, "past the export's mesh time"
			end
		end
	end
	local parts = {}
	for i = 1, #a, 4096 do
		table.insert(parts, string.char(table.unpack(a, i, math.min(#a, i + 4095))))
	end
	charge(b, rw * rh, t0)
	return { w = rw, h = rh, bytes = table.concat(parts) }, nil
end

-- A stroke's dash as SVG and PDF take it: lengths 0 or more (0 with a
-- round or square cap is a dot), nil when nothing would show a gap (an
-- all-zero array is invalid in PDF; lane 12's board draws such as solid).
function M.dash(d: any): { number }?
	if type(d) ~= "table" or #d == 0 then
		return nil
	end
	local out, sum, gaps = {}, 0, 0
	for i, v in d do
		local n = tonumber(v)
		if not n or n ~= n or n < 0 or n == math.huge then
			return nil
		end
		table.insert(out, n)
		sum += n
		if i % 2 == 0 or #d % 2 == 1 then
			gaps += n
		end
	end
	if sum <= 0 or gaps <= 0 then
		return nil
	end
	return out
end

-- the format's raster of a mesh paint (lane 11) for SVG, within the export's mesh
-- budget `b`: (PNG base64, w, h, nil | "reduced") or (nil, 0, 0, why it's
-- left out). The paint's colours already hold its opacity and the layer's
-- (paint_of), so nothing applies it again; the writer places the raster
-- over the paint's box under its map, once.
function M.mesh_png(p: any, b: any?): (string?, number, number, string?)
	b = b or M.mesh_budget()
	local px, why = allowance(b)
	if not px then
		return nil, 0, 0, why
	end
	local MH = M.MeshHtml
	if MH then
		-- the size this mesh wants at the export's scale, then what fits
		local ok, ww, wh = pcall(MH.size, p.mesh, p.colors, p.w, p.h, b.scale)
		if not ok then
			return nil, 0, 0, "unreadable mesh: " .. tostring(ww)
		end
		local s = b.scale
		if ww * wh > px then
			s = fit_scale(p.w, p.h, b.scale, px)
			if math.max(math.ceil(p.w * s), math.ceil(p.h * s)) < M.MESH_MIN_LONG then
				return nil, 0, 0, "past the export's mesh pixels"
			end
		end
		local t0 = M.clock()
		-- (no mkey: lane 11's cache keys the layer by its own content, never
		-- by an id another document may share; the export's time left and
		-- pixels left go with it, checked while it draws)
		local okc, png, w, h, flag = pcall(MH.image, { mesh = p.mesh, colors = p.colors }, { w = p.w, h = p.h }, s,
			{ seconds = time_left(b), pixels = px })
		if not okc then
			charge(b, 0, t0)
			return nil, 0, 0, "could not draw: " .. tostring(png)
		end
		if type(png) ~= "string" then
			charge(b, 0, t0)
			return nil, 0, 0, tostring(flag or "could not draw")
		end
		if w * h > b.pixels - b.spent then
			charge(b, 0, t0)
			return nil, 0, 0, "past the export's mesh pixels"
		end
		charge(b, w * h, t0)
		return MH.base64(png), w, h, if flag or w * h < ww * wh then "reduced" else nil
	end
	if not (MeshPaint and M.has_buffer()) then
		return nil, 0, 0, "no mesh raster in this build"
	end
	local long = math.clamp(math.ceil(math.max(p.w, p.h) * b.scale), 64, 768)
	local rw, rh = MeshPaint.raster_size(p.w, p.h, long)
	local full = rw * rh
	while rw * rh > px and long > M.MESH_MIN_LONG do
		long = math.max(M.MESH_MIN_LONG, math.floor(long * 0.9))
		rw, rh = MeshPaint.raster_size(p.w, p.h, long)
	end
	if rw * rh > px then
		return nil, 0, 0, "past the export's mesh pixels"
	end
	-- (tab/mesh_paint's PNG has no checkpoints: only what the time left
	-- should finish at this export's rate)
	if rw * rh * (b.rate or M.MESH_COST) > time_left(b) then
		charge(b, 0, M.clock())
		return nil, 0, 0, "past the export's mesh time"
	end
	local t0 = M.clock()
	local ok, b64 = pcall(MeshPaint.png_base64, p.mesh, p.colors, rw, rh)
	charge(b, if ok then rw * rh else 0, t0)
	if not ok then
		return nil, 0, 0, "could not draw: " .. tostring(b64)
	end
	return b64, rw, rh, if rw * rh < full then "reduced" else nil
end
M.MESH_REDUCED = "A mesh gradient is drawn at a lower resolution to fit the export's limits"

local BLEND_PDF = {
	multiply = "Multiply", screen = "Screen", overlay = "Overlay", darken = "Darken", lighten = "Lighten",
	colorDodge = "ColorDodge", colorBurn = "ColorBurn", hardLight = "HardLight", softLight = "SoftLight",
	difference = "Difference", exclusion = "Exclusion", hue = "Hue", saturation = "Saturation",
	color = "Color", luminosity = "Luminosity",
}
M.BLEND_PDF = BLEND_PDF

-- A custom shader fill with its stored still (lane 15: `live = "custom/…"`,
-- `src` the still at the document's export time): exported as that image.
-- Shaders that sample the board (`filter/…`) need the window's capture.
-- A project shader's board-sampling paint (`filter/…` with lane 15's
-- `labInputs`) draws its stored still too, until it has a frame.
local function still_of(p: any): boolean
	if type(p.live) ~= "string" or type(p.src) ~= "string" or string.sub(p.src, 1, 4) ~= "img:" then
		return false
	end
	return string.sub(p.live, 1, 7) == "custom/" or (string.sub(p.live, 1, 7) == "filter/" and p.labInputs ~= nil)
end
M.still_of = still_of

-- A cropped picture's placement (lane 12's image_crop.geometry: crops,
-- mirrors and turns as the Canvas draws them), for a picture `pw` x `ph`
-- pixels in the op's box: { m = picture pixels -> document (op.m included),
-- w, h, clip = the Fit crop's rect in document space or nil }. Nil when the
-- op has no crop or a full upright one (placed as before); false when it
-- has one this build can't place (said by the writer, never drawn whole).
local Crop: any = nil
function M.crop_place(op: any, pw: number?, ph: number?): any
	local c = op.crop
	if type(c) ~= "table" then
		return nil
	end
	if c.m == nil and (c.x or 0) == 0 and (c.y or 0) == 0 and (c.w or 1) == 1 and (c.h or 1) == 1 then
		return nil
	end
	if Crop == nil then
		local ok, got = pcall(function()
			return require("./image_crop")
		end)
		Crop = if ok and type(got) == "table" and type(got.geometry) == "function" then got else false
	end
	if not Crop then
		return false
	end
	local iw, ih = pw or op.iw, ph or op.ih
	local okg, g = pcall(Crop.geometry, c, op.mode, op.w, op.h, iw, ih)
	if not okg or type(g) ~= "table" or type(g.m) ~= "table" then
		return false
	end
	local gm = g.m
	local m = Geom.mul(op.m, { a = gm[1], b = gm[2], c = gm[3], d = gm[4], e = gm[5], f = gm[6] })
	local clip = nil
	if g.clip then
		local r = g.clip
		clip = Geom.map({ { "M", r.x, r.y }, { "L", r.x + r.w, r.y }, { "L", r.x + r.w, r.y + r.h }, { "L", r.x, r.y + r.h }, { "Z" } }, op.m)
	end
	return { m = m, w = g.w, h = g.h, clip = clip }
end
M.CROP_WARN = "A cropped picture is left out: this build can't place its crop"

-- A shader effect on the item (lane 15's `fx` entry), when one runs.
local function shader_fx(it: any): boolean
	for _, e in it.fx or {} do
		if e.k == "shader" and e.enabled ~= false then
			return true
		end
	end
	return false
end

function M.build(frame: any, opts: any): ({ any }, any)
	local items = frame.items or {}
	local ops = {}
	local report = { warnings = {}, order = {}, slots = {}, faces = {}, live_text = {} }
	local target = opts.target or "svg"
	local origin = Geom.translate(-(frame.x or 0), -(frame.y or 0))
	local stack = {}
	local alpha = 1
	local i, count = 1, #items
	local function close_to(idx: number)
		while #stack > 0 and stack[#stack].last <= idx do
			local top = table.remove(stack)
			alpha = top.alpha
			if top.clipped then
				table.insert(ops, { k = "pop" })
			end
			if top.stroke then
				for _, s in top.stroke do
					table.insert(ops, s)
				end
			end
			table.insert(ops, { k = "pop" })
		end
	end
	-- A raster piece the window draws (`mode`): "full" the item and what's
	-- inside it, in its place; "shadow" its drop shadows alone (before its
	-- fill), "inner" its inner shadows alone (after its fill), "backdrop"
	-- what's behind it with its background blur, clipped to its shape (before
	-- everything of it). The last three keep the item's fill, text and
	-- children as vectors. `a`: the opacity of what holds it (the drawing
	-- carries the item's own), 1 for a backdrop (drawn whole).
	local function slot(it: any, why: string, a: number, extra: any?): any
		if not opts.slots then
			return nil
		end
		local x, y, w, h = Geom.box(it)
		local mode = (extra and extra.mode) or "full"
		local pad = 0
		if mode == "full" or mode == "shadow" then
			for _, e in it.fx or {} do
				if e.k == "shadow" and not e.inner then
					pad = math.max(pad, 1.5 * (e.blur or 0) + math.abs(e.spread or 0) + math.max(math.abs(e.x or 0), math.abs(e.y or 0)))
				elseif e.k == "blur" and mode == "full" then
					pad = math.max(pad, 1.5 * (e.radius or 0))
				end
			end
			pad = math.ceil(pad)
		end
		local s = { slot = #report.slots + 1, id = it.id, x = x - pad - (frame.x or 0), y = y - pad - (frame.y or 0), w = w + 2 * pad, h = h + 2 * pad, pad = pad, why = why, a = a,
			ids = extra and extra.ids, fxl = extra and extra.fxl, mode = mode }
		table.insert(report.slots, s)
		table.insert(ops, { k = "slot", slot = s.slot, id = s.id, x = s.x, y = s.y, w = s.w, h = s.h, why = why, a = a, mode = mode,
			clip = extra and extra.clip, rule = extra and extra.rule })
		return s
	end
	while i <= count do
		local it = items[i]
		local n = it.n or 0
		if it.hidden then
			close_to(i + n)
			i += n + 1
			continue
		end
		-- (a shader effect's output item, lane 15: drawn with its source below)
		if it.fxo then
			close_to(i + n)
			i += n + 1
			continue
		end
		local m = Geom.mul(origin, Geom.local_map(it))
		local a = alpha * (it.op or 1)
		-- (lane 15: a shader effect with a stored still, `fxs`: its output
		-- item's still in place of the subtree, turned and stacked as drawn)
		if it.fxs and shader_fx(it) then
			local out = nil
			for j = i + n + 1, count do
				if items[j].fxo == it.id then
					out = items[j]
					break
				end
			end
			local p = out and out.fill and out.fill[1]
			local src = p and p.src
			if type(src) == "string" and string.sub(src, 1, 4) == "img:" and not (opts.image_ok and not opts.image_ok(src)) then
				local om = Geom.mul(origin, Geom.local_map(out))
				local bw, bh = out.box.w, out.box.h
				local box = Geom.map({ { "M", 0, 0 }, { "L", bw, 0 }, { "L", bw, bh }, { "L", 0, bh }, { "Z" } }, om)
				table.insert(ops, { k = "image", src = src, w = bw, h = bh, m = om, mode = "stretch", a = alpha * (out.op or 1), clip = box })
				warn(report, "A shader effect is exported as its stored still")
				if out.labStale then
					warn(report, "A shader still is out of date: update it in the shader's settings")
				end
				close_to(i + n)
				i += n + 1
				continue
			end
		end
		-- what this item needs drawn as pixels
		local why = nil
		local extra = nil
		if shader_fx(it) then
			-- the source and its output item, as the board composes them
			why = "a shader effect"
			extra = { ids = if it.fxl then { it.id, it.id .. "~fx" } else { it.id }, fxl = it.fxl }
		end
		for _, p in it.fill or {} do
			if why == "a shader effect" then
				break
			end
			if p.live and not still_of(p) then
				why = "a live shader fill"
			elseif p.k == "mesh" and target == "svg" and not M.mesh_raster_ok() then
				why = "a mesh gradient"
			elseif p.k == "angular" then
				why = "an angular gradient"
			elseif p.blend and target == "pdf" and not BLEND_PDF[p.blend] then
				why = "a blend mode"
			elseif p.k == "image" and type(p.src) == "string" and string.sub(p.src, 1, 4) == "img:" and opts.image_ok and not opts.image_ok(p.src) then
				why = "an image format PDF can't hold"
			end
		end
		if it.stroke then
			for _, p in it.stroke.fill or {} do
				if p.k == "angular" or p.k == "image" then
					why = why or "a stroke paint"
				end
			end
		end
		if it.t == "text" and it.text and (it.text.s or "") ~= "" and target == "pdf" and not it.icon then
			local face = opts.fonts and opts.fonts.face_for(it.text.font, it.text.weight, it.text.italic, it.text.s)
			if not face and not opts.standard_ok(it.text.s) then
				why = why or "characters outside the standard PDF fonts"
			end
		end
		local blur_r, bg_r, inner_sh, soft_drop = nil, nil, false, false
		for _, e in it.fx or {} do
			if e.k == "blur" and (e.radius or 0) > 0 then
				blur_r = e.radius
			elseif e.k == "bgblur" and (e.radius or 0) > 0 then
				bg_r = e.radius
			elseif e.k == "shadow" and e.inner then
				inner_sh = true
			elseif e.k == "shadow" and ((e.blur or 0) > 0) then
				soft_drop = true
			end
		end
		if not why and blur_r and target == "pdf" then
			why = "a layer blur"
		end
		if not why and Composite then
			local ok_s, sup = pcall(Composite.support, it)
			if ok_s and type(sup) == "table" and sup.level == "raster" then
				why = (type(sup.why) == "table" and type(sup.why[1]) == "string" and sup.why[1]) or "an effect only pixels show"
			end
		end
		if why and slot(it, why, alpha, extra) then
			warn(report, `Embedded as pixels: {why}`)
			close_to(i + n)
			i += n + 1
			continue
		elseif why then
			warn(report, `Left as an approximation (no pixels in this export): {why}`)
		end
		local outline = Geom.outline(it, 0)
		local doc_outline = if outline then Geom.map(outline, m) else nil
		local rule = if it.shape and it.shape.rule == "evenodd" then "evenodd" else "nonzero"
		-- a background blur: what's behind, blurred inside the shape, as pixels
		if bg_r then
			if doc_outline and slot(it, "a background blur", 1, { mode = "backdrop", clip = doc_outline, rule = rule }) then
				warn(report, "Embedded as pixels: a background blur, with what's behind it")
			else
				warn(report, "A background blur is left out (no pixels in this export)")
			end
		end
		-- the item's own group: its blur reaches what's inside (SVG)
		local blur = if target == "svg" then blur_r else nil
		table.insert(ops, { k = "push", blur = blur, id = it.id, name = it.name })
		-- PDF in the window: soft drop shadows as one piece of pixels, exact
		local shadow_piece = false
		if target == "pdf" and soft_drop and opts.effect_pieces and outline then
			shadow_piece = slot(it, "a soft shadow", alpha, { mode = "shadow" }) ~= nil
			if shadow_piece then
				warn(report, "Embedded as pixels: a soft shadow")
			end
		end
		-- shadows
		for _, e in it.fx or {} do
			if e.k == "shadow" and outline and not (target == "pdf" and (e.inner or shadow_piece)) then
				local sp = Geom.outline(it, if e.inner then -(e.spread or 0) else (e.spread or 0))
				local r, g, b, al = Geom.rgba(e.color or "#00000040", a)
				-- (PDF has no blur: contours of the outline grown about its edge,
				-- alpha building up as a Gaussian edge does)
				local layers = nil
				if target == "pdf" and not e.inner then
					layers = {}
					local eb = e.blur or 0
					local sigma = eb / 2
					local layers_n = if eb > 0 then math.clamp(math.ceil(eb / 1.5), 2, 12) else 1
					local done = 0
					for li = 1, layers_n do
						local z = if layers_n == 1 then 0 else 2.2 - 4.4 * (li - 0.5) / layers_n
						local target_a = if layers_n == 1 then 1 else 1 - 0.5 * (1 + math.tanh(z * 0.85))
						local step = if done < 1 then (target_a - done) / (1 - done) else 0
						done = target_a
						if step > 0.002 then
							local grown, exact = Geom.outline(it, (e.spread or 0) + sigma * z)
							local cmds = if exact and grown then grown else outline
							if not exact then
								-- (one soft copy where the outline can't grow)
								step = if li == math.ceil(layers_n / 2) then 0.55 else 0
							end
							table.insert(layers, { cmds = Geom.map(Geom.map(cmds, m), Geom.translate(e.x or 0, e.y or 0)), a = step })
						end
					end
				end
				table.insert(ops, {
					k = "shadow", inner = e.inner == true, cmds = Geom.map(sp or outline, m), outline = doc_outline, layers = layers,
					x = e.x or 0, y = e.y or 0, blur = e.blur or 0, spread = e.spread or 0,
					paint = { k = "solid", r = r, g = g, b = b, a = al }, rule = rule, blend = e.blend,
				})
			end
		end
		-- fills
		if it.fill and it.t ~= "text" and doc_outline then
			for _, p in it.fill do
				if p.live and not still_of(p) then
					continue
				elseif p.live then
					warn(report, "A shader fill is exported as its stored still")
					if p.labStale then
						warn(report, "A shader still is out of date: update it in the shader's settings")
					end
				end
				if p.k == "image" then
					local src = p.src or ""
					if string.sub(src, 1, 4) == "img:" then
						table.insert(ops, { k = "image", src = src, w = it.box.w, h = it.box.h, m = m, mode = p.mode or "cover", a = a * (p.op or 1), clip = doc_outline,
							rule = rule, crop = p.crop, iw = p.iw, ih = p.ih })
					else
						warn(report, "A missing image is left out")
					end
				else
					local pt = paint_of(if p.k == "angular" then { k = "solid", color = (p.stops and p.stops[1] and p.stops[1].color) or "#808080FF", op = p.op } else p, it, m, a)
					if pt then
						table.insert(ops, { k = "fill", cmds = doc_outline, rule = rule, paint = pt })
					end
				end
			end
		end
		-- PDF: inner shadows as pixels over the fill, inside the shape
		if target == "pdf" and inner_sh and outline then
			if slot(it, "an inner shadow", alpha, { mode = "inner", clip = doc_outline, rule = rule }) then
				warn(report, "Embedded as pixels: an inner shadow")
			else
				warn(report, "An inner shadow is left out (no pixels in this export)")
			end
		end
		-- text
		if it.t == "text" and it.text and (it.text.s or "") ~= "" then
			local t = it.text
			local face = opts.fonts and opts.fonts.face_for(t.font, t.weight, t.italic, t.s or "")
			local lay = Text.layout(it, face, opts.measure)
			local paint = nil
			for _, p in it.fill or {} do
				if not p.live and p.k ~= "image" then
					paint = paint_of(if p.k == "angular" then { k = "solid", color = p.stops[1].color } else flat(p, report, "text"), it, m, a)
					if paint then
						break
					end
				end
			end
			paint = paint or { k = "solid", r = 0, g = 0, b = 0, a = a }
			local op: any = { k = "text", it = it, lay = lay, face = face, m = m, paint = paint, deco = Text.decorations(lay, t) }
			if face then
				report.faces[face.key or t.font] = true
				if target == "svg" and opts.outline ~= false then
					op.cmds = Geom.map(Text.outline(lay, face), m)
				end
			else
				report.live_text[t.font or "?"] = (opts.fallback_name and opts.fallback_name(t)) or true
			end
			table.insert(ops, op)
		end
		-- icons
		if it.icon then
			local ic = it.icon
			local parts = ic.parts or (if ic.d then { { d = ic.d } } else nil)
			if parts then
				local f = Geom.mul(m, Geom.fit_vb(ic.vb or { x = 0, y = 0, w = 24, h = 24 }, it.box.w, it.box.h, false))
				local scale = math.sqrt(math.abs(f.a * f.d - f.b * f.c))
				local r, g, b, al = Geom.rgba(ic.color or "#000000FF", a)
				for _, part in parts do
					local cmds = Geom.map(Geom.parse(part.d or ""), f)
					local pa = al * (part.op or 1)
					local pt = { k = "solid", r = r, g = g, b = b, a = pa }
					if not part.nofill then
						table.insert(ops, { k = "fill", cmds = cmds, rule = part.rule or "nonzero", paint = pt })
					end
					if part.sw then
						table.insert(ops, { k = "stroke", cmds = cmds, paint = pt, width = part.sw * scale, cap = part.cap or "round", join = part.join or "round" })
					end
				end
			else
				warn(report, "An icon without its drawing is left out")
			end
		end
		-- the stroke, after what's inside
		local strokes = nil
		if it.stroke and outline then
			strokes = {}
			local s = it.stroke
			local pt = nil
			for _, p in s.fill or {} do
				pt = paint_of(flat(p, report, "a stroke"), it, m, a)
				if pt then
					break
				end
			end
			local w = s.w or { 1, 1, 1, 1 }
			local t, r, b, l = w[1] or 0, w[2] or 0, w[3] or 0, w[4] or 0
			if pt and t == r and r == b and b == l and t > 0 then
				local grow = if s.align == "inside" then -t / 2 elseif s.align == "outside" then t / 2 else 0
				local grown, exact = Geom.outline(it, grow)
				local st: any = { k = "stroke", paint = pt, width = t, dash = M.dash(s.dash), cap = s.cap, join = s.join }
				if exact and grown then
					st.cmds = Geom.map(grown, m)
				else
					-- (a path: the centre line, twice as wide, clipped to one side)
					st.cmds = doc_outline
					if s.align ~= "center" then
						st.width = t * 2
						st.clip = { cmds = doc_outline, outside = s.align == "outside", rule = rule }
					end
				end
				table.insert(strokes, st)
			elseif pt then
				local bw, bh = it.box.w, it.box.h
				local function side(x1: number, y1: number, x2: number, y2: number, width: number)
					if width > 0 then
						-- (lane 12's 080: a dashed side keeps its dash and cap)
						table.insert(strokes, { k = "stroke", cmds = Geom.map({ { "M", x1, y1 }, { "L", x2, y2 } }, m), paint = pt, width = width, cap = s.cap or "butt", dash = M.dash(s.dash) })
					end
				end
				side(0, t / 2, bw, t / 2, t)
				side(bw - r / 2, 0, bw - r / 2, bh, r)
				side(0, bh - b / 2, bw, bh - b / 2, b)
				side(l / 2, 0, l / 2, bh, l)
			end
		end
		if n > 0 then
			local clipped = false
			if it.clip and doc_outline then
				table.insert(ops, { k = "push", clip = doc_outline, rule = rule })
				clipped = true
			end
			table.insert(stack, { last = i + n, alpha = alpha, clipped = clipped, stroke = strokes })
			alpha = a
		else
			for _, st in strokes or {} do
				table.insert(ops, st)
			end
			table.insert(ops, { k = "pop" })
		end
		close_to(i)
		i += 1
	end
	close_to(math.huge)
	for f, std in report.live_text do
		-- (a document font that may not leave the Lab: said by name, with what stands in)
		local why = opts.fonts and opts.fonts.withheld and opts.fonts.withheld(f)
		if why and target == "svg" then
			warn(report, `Text in {f} stays live text, sans-serif where {f} isn't installed: {why}`)
		elseif why then
			warn(report, `Text in {f} uses {if type(std) == "string" then std else "a standard PDF font"}: {why}`)
		else
			warn(report, if target == "svg" then `Text in {f} stays live text: no outlines for this font here` else `Text in {f} uses a standard PDF font matched to its widths`)
		end
	end
	return ops, report
end

return M
