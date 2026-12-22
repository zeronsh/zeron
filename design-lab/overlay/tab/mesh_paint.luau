--!strict
-- Bézier mesh gradients (lane 11), pure: no ui, shared by the board, the
-- picker, the canvas handles and the HTML export (engine requires it as
-- "../tab/mesh_paint").
--
-- The paint is stored exactly as the format's file has it, so a design file round trip
-- keeps it byte for byte where nothing changed:
--   { type = "mesh_gradient", columns, rows, colors = { c, … },
--     points = { {x, y} | { position = {x, y}, leftHandle?, rightHandle?,
--                topHandle?, bottomHandle? }, … }, enabled?, opacity?, blendMode? }
-- Positions are fractions of the layer's box; handles are offsets from
-- their point in the same units. A missing handle is the default one
-- (a quarter of a cell along its axis). Colours may be "$tokens".
--
-- The surface between four neighbouring points is a bicubic patch whose
-- edges are the points' handle curves and whose inner (twist) controls
-- follow the parallelogram rule; colours blend bilinearly with smoothstep
-- weights across the patch, as the reference editor draws it (drawVertices, 32 steps).

local M = {}

M.PALETTE = { "#fa8f73", "#8c5cd9", "#47bad9", "#f2c76b" }
M.MIN_CELLS = 1
M.MAX_CELLS = 5 -- the grid picker's limit (6 points a side)
M.MAX_POINTS = 16 -- what an imported file may have along a side

-- Control points of a mesh point: 1 left, 2 right, 3 top, 4 bottom.
M.LEFT, M.RIGHT, M.TOP, M.BOTTOM = 1, 2, 3, 4
M.OPPOSITE = { 2, 1, 4, 3 }
local HKEY = { "l", "r", "t", "b" }
local DESIGN_FILE_KEY = { "leftHandle", "rightHandle", "topHandle", "bottomHandle" }

export type Vec = { number }
export type Point = { pos: Vec, l: Vec, r: Vec, t: Vec, b: Vec, color: any }
export type Mesh = { cols: number, rows: number, points: { Point } }
export type RGBA = { number } -- 0..255 each

local function finite(x: any): boolean
	return type(x) == "number" and x == x and x ~= math.huge and x ~= -math.huge
end

local function vec(v: any): Vec?
	if type(v) == "table" and finite(v[1]) and finite(v[2]) then
		return { v[1], v[2] }
	end
	return nil
end

function M.defaults(cols: number, rows: number): (number, number)
	return 0.25 / math.max(cols - 1, 1), 0.25 / math.max(rows - 1, 1)
end

local function grid_pos(i: number, cols: number, rows: number): Vec
	local col, row = (i - 1) % cols, (i - 1) // cols
	return { col / math.max(cols - 1, 1), row / math.max(rows - 1, 1) }
end
M.grid_pos = grid_pos

function M.is_mesh(p: any): boolean
	return type(p) == "table" and p.type == "mesh_gradient"
end

-- A file's mesh paint as points with every handle filled in, or nil (and
-- why) when the file format would drop it too.
function M.normalize(p: any): (Mesh?, string?)
	if not M.is_mesh(p) then
		return nil, "not a mesh gradient"
	end
	local cols, rows = p.columns, p.rows
	if not finite(cols) or not finite(rows) then
		return nil, "mesh gradient without columns and rows"
	end
	cols, rows = math.floor(cols), math.floor(rows)
	if cols < 2 or rows < 2 or cols > M.MAX_POINTS or rows > M.MAX_POINTS then
		return nil, "mesh gradient grid out of range"
	end
	local colors = if type(p.colors) == "table" then p.colors else nil
	local pts = if type(p.points) == "table" then p.points else {}
	if not colors or #colors ~= cols * rows or (#pts ~= 0 and #pts ~= #colors) then
		return nil, "mesh gradient colours and points do not match its grid"
	end
	local hx, hy = M.defaults(cols, rows)
	local out: { Point } = {}
	for i = 1, cols * rows do
		local d = pts[i]
		local pos: Vec?, l: Vec?, r: Vec?, t: Vec?, b: Vec?
		if type(d) == "table" and d[1] ~= nil then
			pos = vec(d)
		elseif type(d) == "table" then
			pos = vec(d.position)
			l, r, t, b = vec(d.leftHandle), vec(d.rightHandle), vec(d.topHandle), vec(d.bottomHandle)
		end
		table.insert(out, {
			pos = pos or grid_pos(i, cols, rows),
			l = l or { -hx, 0 },
			r = r or { hx, 0 },
			t = t or { 0, -hy },
			b = b or { 0, hy },
			color = colors[i] or "#000000",
		})
	end
	return { cols = cols, rows = rows, points = out }, nil
end

local function round4(v: Vec): Vec
	return { math.floor(v[1] * 10000 + 0.5) / 10000, math.floor(v[2] * 10000 + 0.5) / 10000 }
end

local function near(a: Vec, b: Vec): boolean
	return math.abs(a[1] - b[1]) <= 1e-4 and math.abs(a[2] - b[2]) <= 1e-4
end

-- Back to the file's form (the format's own writer: default handles left out, a
-- point with only defaults written as {x, y}). `base` carries enabled,
-- opacity and blendMode over.
function M.to_paint(m: Mesh, base: any?): any
	local hx, hy = M.defaults(m.cols, m.rows)
	local defaults = { { -hx, 0 }, { hx, 0 }, { 0, -hy }, { 0, hy } }
	local colors, points = {}, {}
	for _, pt in m.points do
		table.insert(colors, pt.color)
		local plain = true
		local o: any = { position = round4(pt.pos) }
		for k = 1, 4 do
			local h = (pt :: any)[HKEY[k]]
			if not near(h, defaults[k]) then
				plain = false
				o[DESIGN_FILE_KEY[k]] = round4(h)
			end
		end
		table.insert(points, if plain then o.position else o)
	end
	local out: any = { type = "mesh_gradient", columns = m.cols, rows = m.rows, colors = colors, points = points }
	if type(base) == "table" then
		out.enabled, out.opacity, out.blendMode = base.enabled, base.opacity, base.blendMode
	end
	return out
end

function M.copy(m: Mesh): Mesh
	local pts = {}
	for _, p in m.points do
		table.insert(pts, { pos = table.clone(p.pos), l = table.clone(p.l), r = table.clone(p.r), t = table.clone(p.t), b = table.clone(p.b), color = p.color })
	end
	return { cols = m.cols, rows = m.rows, points = pts }
end

-- A fresh grid, colours taken in turn from `colors` (the format's default palette
-- when none).
function M.default(cols: number, rows: number, colors: { any }?): Mesh
	local pal = if colors and #colors > 0 then colors else M.PALETTE
	local hx, hy = M.defaults(cols, rows)
	local pts = {}
	for i = 1, cols * rows do
		table.insert(pts, { pos = grid_pos(i, cols, rows), l = { -hx, 0 }, r = { hx, 0 }, t = { 0, -hy }, b = { 0, hy }, color = pal[(i - 1) % #pal + 1] })
	end
	return { cols = cols, rows = rows, points = pts }
end

-- The grid picker: `cells` across and down (1 to 5 each). Points are laid
-- out afresh, colours carried over in reading order, as the reference editor does.
function M.resize(m: Mesh, cells_x: number, cells_y: number): Mesh
	local cx = math.clamp(math.floor(cells_x), M.MIN_CELLS, M.MAX_CELLS) + 1
	local cy = math.clamp(math.floor(cells_y), M.MIN_CELLS, M.MAX_CELLS) + 1
	if cx == m.cols and cy == m.rows then
		return m
	end
	local colors = {}
	for _, p in m.points do
		table.insert(colors, p.color)
	end
	return M.default(cx, cy, colors)
end

local function each_selected(m: Mesh, sel: { [number]: boolean }, f: (i: number, p: Point) -> ())
	for i, p in m.points do
		if sel[i] then
			f(i, p)
		end
	end
end

function M.reset_curve(m: Mesh, sel: { [number]: boolean }): Mesh
	local out = M.copy(m)
	local hx, hy = M.defaults(m.cols, m.rows)
	each_selected(out, sel, function(_, p)
		p.l, p.r, p.t, p.b = { -hx, 0 }, { hx, 0 }, { 0, -hy }, { 0, hy }
	end)
	return out
end

function M.reset_position(m: Mesh, sel: { [number]: boolean }): Mesh
	local out = M.copy(m)
	each_selected(out, sel, function(i, p)
		p.pos = grid_pos(i, m.cols, m.rows)
	end)
	return out
end

-- Shuffles the colours of the selected points, or of all of them.
function M.shuffle(m: Mesh, sel: { [number]: boolean }?, rand: ((n: number) -> number)?): Mesh
	local out = M.copy(m)
	local idx = {}
	for i in out.points do
		if not sel or next(sel) == nil or sel[i] then
			table.insert(idx, i)
		end
	end
	local colors = {}
	for _, i in idx do
		table.insert(colors, out.points[i].color)
	end
	local pick = rand or function(n: number): number
		return math.random(n)
	end
	for k = #colors, 2, -1 do
		local j = pick(k)
		colors[k], colors[j] = colors[j], colors[k]
	end
	for k, i in idx do
		out.points[i].color = colors[k]
	end
	return out
end

function M.set_colors(m: Mesh, sel: { [number]: boolean }, color: any): Mesh
	local out = M.copy(m)
	each_selected(out, sel, function(_, p)
		p.color = color
	end)
	return out
end

function M.handle(p: Point, cp: number): Vec
	return (p :: any)[HKEY[cp]]
end

-- The handles the canvas shows for a selection (the format's
-- getEditableControlPoints): a selected point's own handles toward each
-- neighbour, and the neighbour's handle back toward it unless that
-- neighbour is selected too.
function M.editable(m: Mesh, sel: { [number]: boolean }): { { i: number, cp: number } }
	local out = {}
	local cols, rows = m.cols, m.rows
	for i = 1, cols * rows do
		if not sel[i] then
			continue
		end
		local row, col = (i - 1) // cols, (i - 1) % cols
		if col > 0 then
			table.insert(out, { i = i, cp = M.LEFT })
			if not sel[i - 1] then
				table.insert(out, { i = i - 1, cp = M.RIGHT })
			end
		end
		if col < cols - 1 then
			table.insert(out, { i = i, cp = M.RIGHT })
			if not sel[i + 1] then
				table.insert(out, { i = i + 1, cp = M.LEFT })
			end
		end
		if row > 0 then
			table.insert(out, { i = i, cp = M.TOP })
			if not sel[i - cols] then
				table.insert(out, { i = i - cols, cp = M.BOTTOM })
			end
		end
		if row < rows - 1 then
			table.insert(out, { i = i, cp = M.BOTTOM })
			if not sel[i + cols] then
				table.insert(out, { i = i + cols, cp = M.TOP })
			end
		end
	end
	return out
end

-- Moves point i to (x, y) (box fractions).
function M.move_point(m: Mesh, i: number, x: number, y: number): Mesh
	local out = M.copy(m)
	if out.points[i] then
		out.points[i].pos = { x, y }
	end
	return out
end

-- Puts handle cp of point i at (x, y) (box fractions, absolute). Mirrored:
-- the opposite handle turns the other way by the same offset.
function M.move_handle(m: Mesh, i: number, cp: number, x: number, y: number, mirrored: boolean): Mesh
	local out = M.copy(m)
	local p = out.points[i]
	if not p then
		return out
	end
	local d = { x - p.pos[1], y - p.pos[2] }
	(p :: any)[HKEY[cp]] = d
	if mirrored then
		(p :: any)[HKEY[M.OPPOSITE[cp]]] = { -d[1], -d[2] }
	end
	return out
end

-- Colours ------------------------------------------------------------------------------

function M.parse(c: any): RGBA?
	if type(c) ~= "string" or string.sub(c, 1, 1) ~= "#" then
		return nil
	end
	local h = string.sub(c, 2)
	if #h == 3 or #h == 4 then
		h = string.gsub(h, ".", "%0%0")
	end
	if #h == 6 then
		h ..= "ff"
	end
	if #h ~= 8 then
		return nil
	end
	local r, g, b, a = tonumber(string.sub(h, 1, 2), 16), tonumber(string.sub(h, 3, 4), 16), tonumber(string.sub(h, 5, 6), 16), tonumber(string.sub(h, 7, 8), 16)
	if not (r and g and b and a) then
		return nil
	end
	return { r, g, b, a }
end

-- Resolved colours for each point (`resolve` turns a "$token" into its
-- hex); an unreadable one is black, as the reference editor falls back.
function M.rgba(m: Mesh, resolve: ((any) -> any)?): { RGBA }
	local out = {}
	for _, p in m.points do
		local c = p.color
		if resolve then
			c = resolve(c)
		end
		table.insert(out, M.parse(c) or { 0, 0, 0, 255 })
	end
	return out
end

local function hex(c: RGBA): string
	return string.format("#%02X%02X%02X%02X", c[1], c[2], c[3], c[4])
end
M.hex = hex

-- Two to five stops standing in for a mesh where only a linear gradient
-- can be drawn (an old renderer, a swatch): the unique colours in order.
function M.stand_in(colors: { RGBA }): { string }
	local seen, out = {}, {}
	for _, c in colors do
		local h = hex(c)
		if not seen[h] then
			seen[h] = true
			table.insert(out, h)
		end
	end
	if #out == 1 then
		table.insert(out, out[1])
	end
	return out
end

-- A short identity for a mesh with its colours (cache key).
function M.key(m: Mesh, colors: { RGBA }): string
	local parts = { tostring(m.cols), tostring(m.rows) }
	local function n(x: number)
		table.insert(parts, string.format("%.4f", x))
	end
	for i, p in m.points do
		n(p.pos[1])
		n(p.pos[2])
		for k = 1, 4 do
			local h = (p :: any)[HKEY[k]]
			n(h[1])
			n(h[2])
		end
		local c = colors[i]
		table.insert(parts, string.format("%02x%02x%02x%02x", c[1], c[2], c[3], c[4]))
	end
	return table.concat(parts, ",")
end

-- Geometry ---------------------------------------------------------------------------

local function bez(a: number, b: number, c: number, d: number, t: number): number
	local u = 1 - t
	return u * u * u * a + 3 * u * u * t * b + 3 * u * t * t * c + t * t * t * d
end
M.bez = bez

local function smooth(t: number): number
	return t * t * (3 - 2 * t)
end

-- The mesh as a vertex grid: `sub` steps a patch side, positions scaled
-- by (w, h). Returns xs, ys, colours (r, g, b, a arrays) and the grid width
-- and height in vertices. the format's A3t.
function M.tessellate(m: Mesh, colors: { RGBA }, sub: number, w: number, h: number)
	local cols, rows = m.cols, m.rows
	local gw, gh = (cols - 1) * sub + 1, (rows - 1) * sub + 1
	local n = gw * gh
	local xs, ys = table.create(n, 0), table.create(n, 0)
	local cr, cg, cb, ca = table.create(n, 0), table.create(n, 0), table.create(n, 0), table.create(n, 0)
	local P = m.points
	for pr = 0, rows - 2 do
		for pc = 0, cols - 2 do
			local i00 = pr * cols + pc + 1
			local i01, i10, i11 = i00 + 1, i00 + cols, i00 + cols + 1
			local q00, q01, q10, q11 = P[i00], P[i01], P[i10], P[i11]
			local y, bq, x, S = colors[i00], colors[i01], colors[i10], colors[i11]
			-- the 4×4 control net, x then y
			local Cx, Cy = q00.pos[1], q00.pos[2]
			local Tx, Ty = q01.pos[1], q01.pos[2]
			local Dx, Dy = q10.pos[1], q10.pos[2]
			local Kx, Ky = q11.pos[1], q11.pos[2]
			local jx, jy = Cx + q00.r[1], Cy + q00.r[2]
			local Nx, Ny = Tx + q01.l[1], Ty + q01.l[2]
			local Fx, Fy = Dx + q10.r[1], Dy + q10.r[2]
			local Lx, Ly = Kx + q11.l[1], Ky + q11.l[2]
			local tex, tey = Cx + q00.b[1], Cy + q00.b[2]
			local nex, ney = Dx + q10.t[1], Dy + q10.t[2]
			local iex, iey = Tx + q01.b[1], Ty + q01.b[2]
			local oex, oey = Kx + q11.t[1], Ky + q11.t[2]
			local cex, cey = jx + tex - Cx, jy + tey - Cy
			local uex, uey = Nx + iex - Tx, Ny + iey - Ty
			local fex, fey = Fx + nex - Dx, Fy + ney - Dy
			local mex, mey = Lx + oex - Kx, Ly + oey - Ky
			for r = 0, sub do
				for a = 0, sub do
					if (pc > 0 and a == 0) or (pr > 0 and r == 0) then
						continue
					end
					local vv, uu = r / sub, a / sub
					local px = bez(bez(Cx, jx, Nx, Tx, uu), bez(tex, cex, uex, iex, uu), bez(nex, fex, mex, oex, uu), bez(Dx, Fx, Lx, Kx, uu), vv)
					local py = bez(bez(Cy, jy, Ny, Ty, uu), bez(tey, cey, uey, iey, uu), bez(ney, fey, mey, oey, uu), bez(Dy, Fy, Ly, Ky, uu), vv)
					local idx = (pr * sub + r) * gw + (pc * sub + a) + 1
					local sv, su = smooth(vv), smooth(uu)
					local w00, w01, w10, w11 = (1 - sv) * (1 - su), (1 - sv) * su, sv * (1 - su), sv * su
					xs[idx], ys[idx] = px * w, py * h
					cr[idx] = w00 * y[1] + w01 * bq[1] + w10 * x[1] + w11 * S[1]
					cg[idx] = w00 * y[2] + w01 * bq[2] + w10 * x[2] + w11 * S[2]
					cb[idx] = w00 * y[3] + w01 * bq[3] + w10 * x[3] + w11 * S[3]
					ca[idx] = w00 * y[4] + w01 * bq[4] + w10 * x[4] + w11 * S[4]
				end
			end
		end
	end
	return xs, ys, { cr, cg, cb, ca }, gw, gh
end

-- Steps a patch side for a raster of `size` pixels: about four pixels a
-- step, between 4 and 32 (the format's).
function M.steps(m: Mesh, size: number): number
	local cells = math.max(m.cols - 1, m.rows - 1, 1)
	return math.clamp(math.floor(size / (cells * 4)), 4, 32)
end

-- Raster ----------------------------------------------------------------------------

-- The mesh drawn into a w × h RGBA buffer (straight alpha). Uncovered
-- pixels stay clear. Triangles go in the format's strip order, later over
-- earlier where a curved grid folds.
function M.raster(m: Mesh, colors: { RGBA }, w: number, h: number, sub: number?): buffer
	w = if w < 1 then 1 else math.floor(w)
	h = if h < 1 then 1 else math.floor(h)
	local buf = buffer.create(w * h * 4)
	local s = sub or M.steps(m, math.max(w, h))
	local xs: { number }, ys: { number }, cc: any, gw: number, gh: number = M.tessellate(m, colors, s, w, h)
	local cr, cg, cb, ca = cc[1], cc[2], cc[3], cc[4]
	local function tri(i0: number, i1: number, i2: number)
		local x0, y0, x1, y1, x2, y2 = xs[i0], ys[i0], xs[i1], ys[i1], xs[i2], ys[i2]
		local area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)
		if math.abs(area) < 1e-12 then
			return
		end
		local minx = math.max(0, math.floor(math.min(x0, x1, x2)))
		local maxx = math.min(w - 1, math.ceil(math.max(x0, x1, x2)))
		local miny = math.max(0, math.floor(math.min(y0, y1, y2)))
		local maxy = math.min(h - 1, math.ceil(math.max(y0, y1, y2)))
		if minx > maxx or miny > maxy then
			return
		end
		local inv = 1 / area
		local eps = -1e-6
		for py = miny, maxy do
			local cy = py + 0.5
			for px = minx, maxx do
				local cx = px + 0.5
				local w0 = ((x1 - cx) * (y2 - cy) - (x2 - cx) * (y1 - cy)) * inv
				local w1 = ((x2 - cx) * (y0 - cy) - (x0 - cx) * (y2 - cy)) * inv
				local w2 = 1 - w0 - w1
				if w0 >= eps and w1 >= eps and w2 >= eps then
					local o = (py * w + px) * 4
					buffer.writeu8(buf, o, math.clamp(math.floor(w0 * cr[i0] + w1 * cr[i1] + w2 * cr[i2] + 0.5), 0, 255))
					buffer.writeu8(buf, o + 1, math.clamp(math.floor(w0 * cg[i0] + w1 * cg[i1] + w2 * cg[i2] + 0.5), 0, 255))
					buffer.writeu8(buf, o + 2, math.clamp(math.floor(w0 * cb[i0] + w1 * cb[i1] + w2 * cb[i2] + 0.5), 0, 255))
					buffer.writeu8(buf, o + 3, math.clamp(math.floor(w0 * ca[i0] + w1 * ca[i1] + w2 * ca[i2] + 0.5), 0, 255))
				end
			end
		end
	end
	for e = 0, gh - 2 do
		for t = 0, gw - 2 do
			local n = e * gw + t + 1
			tri(n, n + gw, n + 1)
			tri(n + gw, n + 1, n + gw + 1)
		end
	end
	return buf
end

-- PNG and base64 ---------------------------------------------------------------------

local CRC: { number } = {}
for i = 0, 255 do
	local c = i
	for _ = 1, 8 do
		if bit32.band(c, 1) == 1 then
			c = bit32.bxor(0xEDB88320, bit32.rshift(c, 1))
		else
			c = bit32.rshift(c, 1)
		end
	end
	CRC[i] = c
end

local function crc32(b: buffer, from: number, len: number): number
	local c = 0xFFFFFFFF
	for i = from, from + len - 1 do
		c = bit32.bxor(CRC[bit32.band(bit32.bxor(c, buffer.readu8(b, i)), 0xFF)], bit32.rshift(c, 8))
	end
	return bit32.bxor(c, 0xFFFFFFFF)
end

local function be32(b: buffer, at: number, v: number)
	buffer.writeu8(b, at, bit32.band(bit32.rshift(v, 24), 0xFF))
	buffer.writeu8(b, at + 1, bit32.band(bit32.rshift(v, 16), 0xFF))
	buffer.writeu8(b, at + 2, bit32.band(bit32.rshift(v, 8), 0xFF))
	buffer.writeu8(b, at + 3, bit32.band(v, 0xFF))
end

-- An RGBA buffer as an uncompressed PNG (stored deflate blocks): no
-- library, and decoders take it as any other PNG.
function M.png(rgba: buffer, w: number, h: number): string
	local raw_len = (w * 4 + 1) * h
	local blocks = math.max(1, math.ceil(raw_len / 65535))
	local z_len = 2 + raw_len + blocks * 5 + 4
	local total = 8 + (12 + 13) + (12 + z_len) + 12
	local b = buffer.create(total)
	buffer.writestring(b, 0, "\137PNG\r\n\26\n")
	-- IHDR
	be32(b, 8, 13)
	buffer.writestring(b, 12, "IHDR")
	be32(b, 16, w)
	be32(b, 20, h)
	buffer.writeu8(b, 24, 8) -- bit depth
	buffer.writeu8(b, 25, 6) -- RGBA
	buffer.writeu8(b, 26, 0)
	buffer.writeu8(b, 27, 0)
	buffer.writeu8(b, 28, 0)
	be32(b, 29, crc32(b, 12, 17))
	-- IDAT
	local at = 33
	be32(b, at, z_len)
	buffer.writestring(b, at + 4, "IDAT")
	local z = at + 8
	buffer.writeu8(b, z, 0x78)
	buffer.writeu8(b, z + 1, 0x01)
	local o = z + 2
	local s1, s2 = 1, 0
	local left = raw_len
	local row_bytes = w * 4
	local pos = 0 -- position in the raw (filtered) stream
	local function raw_byte(k: number): number
		local row, col = k // (row_bytes + 1), k % (row_bytes + 1)
		if col == 0 then
			return 0
		end
		return buffer.readu8(rgba, row * row_bytes + col - 1)
	end
	while left > 0 or pos == 0 do
		local n = math.min(left, 65535)
		local last = if left - n <= 0 then 1 else 0
		buffer.writeu8(b, o, last)
		buffer.writeu8(b, o + 1, bit32.band(n, 0xFF))
		buffer.writeu8(b, o + 2, bit32.rshift(n, 8))
		buffer.writeu8(b, o + 3, bit32.band(bit32.bnot(n), 0xFF))
		buffer.writeu8(b, o + 4, bit32.band(bit32.rshift(bit32.bnot(n), 8), 0xFF))
		o += 5
		for k = pos, pos + n - 1 do
			local v = raw_byte(k)
			buffer.writeu8(b, o, v)
			o += 1
			s1 = (s1 + v) % 65521
			s2 = (s2 + s1) % 65521
		end
		pos += n
		left -= n
		if n == 0 then
			break
		end
	end
	be32(b, o, s2 * 65536 + s1)
	o += 4
	be32(b, o, crc32(b, at + 4, z_len + 4))
	o += 4
	-- IEND
	be32(b, o, 0)
	buffer.writestring(b, o + 4, "IEND")
	be32(b, o + 8, crc32(b, o + 4, 4))
	return buffer.tostring(b)
end

local B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local B64C = {}
for i = 1, 64 do
	B64C[i - 1] = string.byte(B64, i)
end

function M.base64(s: string): string
	local n = #s
	local out = buffer.create(((n + 2) // 3) * 4)
	local o = 0
	for i = 1, n, 3 do
		local a, b, c = string.byte(s, i, i + 2)
		local v = a * 65536 + (b or 0) * 256 + (c or 0)
		buffer.writeu8(out, o, B64C[bit32.rshift(v, 18)])
		buffer.writeu8(out, o + 1, B64C[bit32.band(bit32.rshift(v, 12), 63)])
		buffer.writeu8(out, o + 2, if b then B64C[bit32.band(bit32.rshift(v, 6), 63)] else 61)
		buffer.writeu8(out, o + 3, if c then B64C[bit32.band(v, 63)] else 61)
		o += 4
	end
	return buffer.tostring(out)
end

-- A raster size for a box: `long` pixels on its longer side, the shorter
-- in proportion (at least 2).
function M.raster_size(w: number, h: number, long: number): (number, number)
	if not (w > 0) or not (h > 0) then
		return long, long
	end
	if w >= h then
		return long, math.max(2, math.floor(long * h / w + 0.5))
	end
	return math.max(2, math.floor(long * w / h + 0.5)), long
end

-- The mesh as a base64 PNG of the given size.
function M.png_base64(m: Mesh, colors: { RGBA }, w: number, h: number): string
	return M.base64(M.png(M.raster(m, colors, w, h), w, h))
end

-- The grid lines, as cubic segments in box fractions:
-- { x0, y0, c1x, c1y, c2x, c2y, x1, y1 } (the format's outline path).
function M.outline(m: Mesh): { { number } }
	local out = {}
	local P, cols, rows = m.points, m.cols, m.rows
	for row = 0, rows - 1 do
		for col = 0, cols - 2 do
			local a, b = P[row * cols + col + 1], P[row * cols + col + 2]
			table.insert(out, { a.pos[1], a.pos[2], a.pos[1] + a.r[1], a.pos[2] + a.r[2], b.pos[1] + b.l[1], b.pos[2] + b.l[2], b.pos[1], b.pos[2] })
		end
	end
	for col = 0, cols - 1 do
		for row = 0, rows - 2 do
			local a, b = P[row * cols + col + 1], P[(row + 1) * cols + col + 1]
			table.insert(out, { a.pos[1], a.pos[2], a.pos[1] + a.b[1], a.pos[2] + a.b[2], b.pos[1] + b.t[1], b.pos[2] + b.t[2], b.pos[1], b.pos[2] })
		end
	end
	return out
end

return M
