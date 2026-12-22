--!strict
-- Lane 11: mesh gradient paints drawn with the canvas's own primitives.
--
-- The mesh is cut into the format's grid of small triangles (32 steps a patch
-- side), each placed through the layer's full map (rotation and skew
-- included) and filled natively: a linear gradient from one corner's colour
-- to the next, and over it the third corner's colour fading in across the
-- triangle. That is exact on two sides and within a level or two inside
-- (the error is λ1·λ2 of the smallest colour step); each opaque triangle is
-- grown a little so neighbours meet without antialiasing seams. No pixel is
-- computed in Luau.
--
--   Final pictures (exports, agent screenshots, thumbnails, Play): the
--   triangles themselves, recorded with the drawing, rasterized at whatever
--   size the picture is: the same on a cold first draw as on any later one.
--   The board: the same triangles made once into a bitmap at the board's
--   zoom (`ui.render_canvas`, rasterized off the main thread), cached within
--   a byte budget and placed as an image (the GPU board's direct path).
--   Until a bitmap is made: the nearest one made, else lighter triangles.
--   Blend: the host's native layer (`c:layer { blend }`) where it has one;
--   else each colour blended over the opaque solid fill of what holds the
--   layer (W3C formulas); else normal.
--   Opacity: the bitmap's own, or a native layer's; else in the colours.
--   Strokes: the mesh through the stroke as a native mask where there is
--   one; else inside a ring cut for rectangles (rounded or not) and full
--   ellipses; else the caller draws the stand-in gradient.
local Mesh = require("./mesh_paint")

local M = {}

M.STEPS = 32 -- the format's steps a patch side
M.FINAL_TRIS = 20000 -- most triangles in a final picture (large grids get fewer steps)
M.BOARD_TRIS = 1600 -- the board's triangles while its bitmap is made
M.GROW = 0.5 -- canvas units each opaque triangle is grown by (seams)
M.DPR = 2 -- device pixels a point (board bitmaps are made for HiDPI)
M.MAX_SIDE = 4096 -- a bitmap's longest side
M.MAX_PIXELS = 4096 * 1024 -- a bitmap's most pixels (16 MiB)
M.BUDGET = 64 * 1024 * 1024 -- bytes of bitmaps kept
M.PARALLEL = 2 -- bitmaps made at once

-- ui (the window's); a test sets its own.
local ui_ref: any = nil
local function UI(): any
	return ui_ref or (ui :: any)
end
function M.use_ui(u: any)
	ui_ref = u
end

M.notify = nil :: ((mkey: string) -> ())?
-- Whether the drawing is the board's (draw.luau sets Motion.on_board).
M.on_board = function(): boolean
	return false
end

-- A final picture drawn as the board draws (an export capture inside
-- Motion.board, lane 22): `MeshDraw.final(draw, ...)` runs `draw(...)` with
-- meshes as triangles at the picture's own resolution, never a board bitmap.
local final_depth = 0
function M.final(fn: (...any) -> (), ...: any)
	final_depth += 1
	local ok, err = pcall(fn, ...)
	final_depth -= 1
	if not ok then
		error(err, 0)
	end
end
local function board(): boolean
	return final_depth == 0 and M.on_board()
end
M.board = board

-- Colours --------------------------------------------------------------------------------

local function hex(r: number, g: number, b: number, a: number): string
	return string.format(
		"#%02X%02X%02X%02X",
		math.clamp(math.floor(r + 0.5), 0, 255),
		math.clamp(math.floor(g + 0.5), 0, 255),
		math.clamp(math.floor(b + 0.5), 0, 255),
		math.clamp(math.floor(a + 0.5), 0, 255)
	)
end

-- W3C separable blend functions on 0..1 channels.
local function sep(mode: string, cb: number, cs: number): number
	if mode == "multiply" then
		return cb * cs
	elseif mode == "screen" then
		return cb + cs - cb * cs
	elseif mode == "overlay" then
		return sep("hardLight", cs, cb)
	elseif mode == "darken" then
		return math.min(cb, cs)
	elseif mode == "lighten" then
		return math.max(cb, cs)
	elseif mode == "colorDodge" then
		if cb <= 0 then
			return 0
		elseif cs >= 1 then
			return 1
		end
		return math.min(1, cb / (1 - cs))
	elseif mode == "colorBurn" then
		if cb >= 1 then
			return 1
		elseif cs <= 0 then
			return 0
		end
		return 1 - math.min(1, (1 - cb) / cs)
	elseif mode == "hardLight" then
		if cs <= 0.5 then
			return cb * 2 * cs
		end
		local s = 2 * cs - 1
		return cb + s - cb * s
	elseif mode == "softLight" then
		if cs <= 0.5 then
			return cb - (1 - 2 * cs) * cb * (1 - cb)
		end
		local d = if cb <= 0.25 then ((16 * cb - 12) * cb + 4) * cb else math.sqrt(cb)
		return cb + (2 * cs - 1) * (d - cb)
	elseif mode == "difference" then
		return math.abs(cb - cs)
	elseif mode == "exclusion" then
		return cb + cs - 2 * cb * cs
	elseif mode == "plus" then
		return math.min(1, cb + cs)
	end
	return cs
end
local function lum(c: { number }): number
	return 0.3 * c[1] + 0.59 * c[2] + 0.11 * c[3]
end
local function clip_color(c: { number }): { number }
	local l = lum(c)
	local n, x = math.min(c[1], c[2], c[3]), math.max(c[1], c[2], c[3])
	local out = { c[1], c[2], c[3] }
	for k = 1, 3 do
		if n < 0 then
			out[k] = l + (out[k] - l) * l / (l - n)
		end
		if x > 1 then
			out[k] = l + (out[k] - l) * (1 - l) / (x - l)
		end
	end
	return out
end
local function set_lum(c: { number }, l: number): { number }
	local d = l - lum(c)
	return clip_color({ c[1] + d, c[2] + d, c[3] + d })
end
local function sat(c: { number }): number
	return math.max(c[1], c[2], c[3]) - math.min(c[1], c[2], c[3])
end
local function set_sat(c: { number }, s: number): { number }
	local idx = { 1, 2, 3 }
	table.sort(idx, function(a: number, b: number): boolean
		return c[a] < c[b]
	end)
	local lo, mid, hi = idx[1], idx[2], idx[3]
	local out = { 0, 0, 0 }
	if c[hi] > c[lo] then
		out[mid] = (c[mid] - c[lo]) * s / (c[hi] - c[lo])
		out[hi] = s
	end
	return out
end

local MODES = {
	multiply = true, screen = true, overlay = true, darken = true, lighten = true, colorDodge = true,
	colorBurn = true, hardLight = true, softLight = true, difference = true, exclusion = true, plus = true,
	hue = true, saturation = true, color = true, luminosity = true,
}
local ALIAS = { linearDodge = "plus" }
-- A paint's blend as lane 10's canonical name; nil for normal or unknown.
function M.mode(name: any): string?
	if type(name) ~= "string" then
		return nil
	end
	local n = ALIAS[name] or name
	return if MODES[n] then n else nil
end

-- `src` (RGBA 0..255) blended over an opaque backdrop `dst`: B(Cb, Cs) with
-- the source's alpha kept (it is composited over the backdrop next).
function M.blend_over(mode: string, dst: { number }, src: { number }): { number }
	local cb = { dst[1] / 255, dst[2] / 255, dst[3] / 255 }
	local cs = { src[1] / 255, src[2] / 255, src[3] / 255 }
	local r: { number }
	if mode == "hue" then
		r = set_lum(set_sat(cs, sat(cb)), lum(cb))
	elseif mode == "saturation" then
		r = set_lum(set_sat(cb, sat(cs)), lum(cb))
	elseif mode == "color" then
		r = set_lum(cs, lum(cb))
	elseif mode == "luminosity" then
		r = set_lum(cb, lum(cs))
	else
		r = { sep(mode, cb[1], cs[1]), sep(mode, cb[2], cs[2]), sep(mode, cb[3], cs[3]) }
	end
	return { r[1] * 255, r[2] * 255, r[3] * 255, src[4] }
end

-- The opaque solid colour under item `it` of `nodes` (draw_root's list):
-- the nearest layer holding it whose top fill is an opaque solid; nil when
-- none is known.
local index_of: { [any]: { [any]: number } } = setmetatable({}, { __mode = "k" }) :: any
local function opaque_solid(f: any, layer_op: number?): { number }?
	if type(f) == "table" and f.k == "solid" and (f.op or 1) >= 1 and (layer_op or 1) >= 1 and not f.blend then
		local c = Mesh.parse(f.color)
		if c and c[4] >= 255 then
			return c
		end
	end
	return nil
end
function M.backdrop(nodes: any, it: any, p: any?): { number }?
	-- (the item's own fills under the mesh first)
	if type(it) == "table" and type(it.fill) == "table" and p ~= nil then
		local at = table.find(it.fill, p)
		if at then
			for j = at - 1, 1, -1 do
				local c = opaque_solid(it.fill[j], nil)
				if c then
					return c
				end
			end
		end
	end
	if type(nodes) ~= "table" or type(it) ~= "table" or it.id == nil then
		return nil
	end
	local ix = index_of[nodes]
	if not ix then
		local built: { [any]: number } = {}
		for i, n in nodes do
			if n.id ~= nil then
				built[n.id] = i
			end
		end
		index_of[nodes] = built
		ix = built
	end
	local i = ix[it.id]
	if not i then
		return nil
	end
	for j = i - 1, 1, -1 do
		local n = nodes[j]
		if j + (n.n or 0) >= i then
			local f = n.fill
			local c = opaque_solid(if type(f) == "table" then f[#f] else nil, n.op)
			if c then
				return c
			end
		end
	end
	return nil
end

-- The host's native layer flags (lane 10's `c:features()`), or nil.
function M.features(c: any): any?
	local f = c.features
	if type(f) ~= "function" then
		return nil
	end
	local ok, got = pcall(f, c)
	if ok and type(got) == "table" and (tonumber(got.version) or 0) >= 1 then
		return got
	end
	return nil
end

-- Geometry -------------------------------------------------------------------------------

-- Steps a patch side for at most `budget` triangles.
function M.steps_for(m: any, budget: number): number
	local patches = math.max((m.cols - 1) * (m.rows - 1), 1)
	return math.clamp(math.floor(math.sqrt(budget / (2 * patches))), 2, M.STEPS)
end

-- The mesh's triangles: { x0, y0, x1, y1, x2, y2, c0, c1, c2 } in canvas
-- units through `map` (from the w × h box), colours RGBA 0..255 through `fx`.
function M.triangles(m: any, colors: { any }, steps: number, w: number, h: number, map: any, fx: ((c: { number }) -> { number })?): { any }
	local xs: { number }, ys: { number }, cc: any, gw: number, gh: number = Mesh.tessellate(m, colors, steps, w, h)
	local n = gw * gh
	local px, py = table.create(n, 0), table.create(n, 0)
	local col: { any } = table.create(n, false)
	local a, b, c, d, e, f = map.a, map.b, map.c, map.d, map.e, map.f
	local cr, cg, cbl, ca = cc[1], cc[2], cc[3], cc[4]
	for i = 1, n do
		local x, y = xs[i], ys[i]
		px[i], py[i] = a * x + c * y + e, b * x + d * y + f
		local v = { cr[i], cg[i], cbl[i], ca[i] }
		col[i] = if fx then fx(v) else v
	end
	local out = table.create(2 * (gw - 1) * (gh - 1))
	for r = 0, gh - 2 do
		for t = 0, gw - 2 do
			local k = r * gw + t + 1
			local k1, k2, k3 = k + gw, k + 1, k + gw + 1
			table.insert(out, { px[k], py[k], px[k1], py[k1], px[k2], py[k2], col[k], col[k1], col[k2] })
			table.insert(out, { px[k1], py[k1], px[k2], py[k2], px[k3], py[k3], col[k1], col[k2], col[k3] })
		end
	end
	return out
end

local function dist(p: { number }, q: { number }): number
	return math.abs(p[1] - q[1]) + math.abs(p[2] - q[2]) + math.abs(p[3] - q[3]) + math.abs(p[4] - q[4])
end

-- One triangle onto `c`, grown by `grow` canvas units when it's opaque.
local function draw_tri(c: any, u: any, t: any, grow: number)
	local x0, y0, x1, y1, x2, y2 = t[1], t[2], t[3], t[4], t[5], t[6]
	local c0, c1, c2 = t[7], t[8], t[9]
	if math.abs((x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)) < 1e-9 then
		return
	end
	-- (the side with the smallest colour step goes first: the error is λ1·λ2 of it)
	local d01, d12, d20 = dist(c0, c1), dist(c1, c2), dist(c2, c0)
	if d12 < d01 and d12 <= d20 then
		x0, y0, x1, y1, x2, y2, c0, c1, c2 = x1, y1, x2, y2, x0, y0, c1, c2, c0
		d01 = d12
	elseif d20 < d01 then
		x0, y0, x1, y1, x2, y2, c0, c1, c2 = x2, y2, x0, y0, x1, y1, c2, c0, c1
		d01 = d20
	end
	local g = if c0[4] >= 254.5 and c1[4] >= 254.5 and c2[4] >= 254.5 then grow else 0
	local ax, ay, bx, by, qx, qy = x0, y0, x1, y1, x2, y2
	if g > 0 then
		local gx, gy = (x0 + x1 + x2) / 3, (y0 + y1 + y2) / 3
		local function out(x: number, y: number): (number, number)
			local dx, dy = x - gx, y - gy
			local l = math.sqrt(dx * dx + dy * dy)
			if l < 1e-9 then
				return x, y
			end
			local k = math.min(2 * g, 0.3 * l) / l
			return x + dx * k, y + dy * k
		end
		ax, ay = out(x0, y0)
		bx, by = out(x1, y1)
		qx, qy = out(x2, y2)
	end
	local path = u.path():move(ax, ay):line(bx, by):line(qx, qy):close()
	if d01 < 0.5 and dist(c0, c2) < 0.5 then
		c:fill(path, hex(c0[1], c0[2], c0[3], c0[4]))
		return
	end
	-- c0 to c1: nothing of c1 along the side c0-c2, all of it at c1
	local ex, ey = x2 - x0, y2 - y0
	local el = math.sqrt(ex * ex + ey * ey)
	local nx, ny = -ey / el, ex / el
	local dn = (x1 - x0) * nx + (y1 - y0) * ny
	c:fill(path, u.linear(x0, y0, x0 + nx * dn, y0 + ny * dn, { hex(c0[1], c0[2], c0[3], c0[4]), hex(c1[1], c1[2], c1[3], c1[4]) }))
	-- c2 over it: none along the side c0-c1, all at c2
	local fx, fy = x1 - x0, y1 - y0
	local fl = math.sqrt(fx * fx + fy * fy)
	local mx, my = -fy / fl, fx / fl
	local dm = (x2 - x0) * mx + (y2 - y0) * my
	c:fill(path, u.linear(x0, y0, x0 + mx * dm, y0 + my * dm, { hex(c2[1], c2[2], c2[3], 0), hex(c2[1], c2[2], c2[3], c2[4]) }))
end

-- Paint `p`'s triangles onto `c` for the w × h box placed by `map`: how many.
function M.draw_mesh(c: any, p: any, w: number, h: number, map: any, steps: number, grow: number, fx: ((c: { number }) -> { number })?): number
	local u = UI()
	local tris = M.triangles(p.mesh, p.colors, steps, w, h, map, fx)
	for _, t in tris do
		draw_tri(c, u, t, grow)
	end
	return #tris
end

-- How a paint's colours change: blended over a known backdrop, faded.
local function colour_fx(mode: string?, under: { number }?, op: number): ((c: { number }) -> { number })?
	if not (mode and under) and op >= 1 then
		return nil
	end
	return function(v: { number }): { number }
		local out = v
		if mode and under then
			out = M.blend_over(mode, under, out)
		end
		if op < 1 then
			out = { out[1], out[2], out[3], out[4] * op }
		end
		return out
	end
end

-- Board bitmaps ----------------------------------------------------------------------------

type Entry = { bm: any, bytes: number, used: number }
local cache: { [string]: any } = {} -- key -> Entry | "busy" | "failed"
local by_base: { [string]: { [string]: boolean } } = {}
local bytes_kept = 0
local tick = 0
local queue: { any } = {}
local running = 0
local views: { [any]: boolean } = {}
local shown: { [string]: boolean } = {} -- mkeys drawn on a board

local function evict()
	while bytes_kept > M.BUDGET do
		local old, at = nil, math.huge
		for k, e in cache do
			if type(e) == "table" and e.used < at then
				old, at = k, e.used
			end
		end
		if not old then
			return
		end
		bytes_kept -= cache[old].bytes
		cache[old] = nil
	end
end

local function pump()
	while running < M.PARALLEL and #queue > 0 do
		local job = table.remove(queue, 1)
		running += 1
		local u = UI()
		local settled = false
		local function done(bm: any)
			if settled then
				return
			end
			settled = true
			running -= 1
			if cache[job.key] == "busy" then
				if bm then
					tick += 1
					cache[job.key] = { bm = bm, bytes = job.bytes, used = tick }
					bytes_kept += job.bytes
					evict()
					if M.notify then
						M.notify(job.mkey)
					end
				else
					cache[job.key] = "failed"
				end
			end
			pump()
		end
		local ok = pcall(function()
			u.render_canvas(job.draw, { width = job.w, height = job.h, scale = job.scale, x = job.x, y = job.y }):after(function(b64: string)
				local ok2 = pcall(function()
					u.decode_image(b64):after(done, function()
						done(nil)
					end)
				end)
				if not ok2 then
					done(nil)
				end
			end, function()
				done(nil)
			end)
		end)
		if not ok then
			done(nil)
		end
	end
end

-- Device pixels a canvas unit on the board: its views' highest zoom by the
-- device scale, to the power of two above.
function M.bucket(): number
	local z = 0
	for v in views do
		local ok, cur = pcall(function(): any
			return v:peek()
		end)
		if ok and type(cur) == "table" and type(cur.zoom) == "number" then
			z = math.max(z, cur.zoom)
		end
	end
	if z <= 0 then
		z = 1
	end
	return math.clamp(2 ^ math.ceil(math.log(z * M.DPR, 2) - 1e-9), 0.25, 32)
end

-- A board's view (canvas.luau, inside its component): its zoom picks the
-- bitmaps' resolution; a zoom into another power of two draws the meshes it
-- showed again. Returns its cleanup.
function M.watch(view: any): () -> ()
	views[view] = true
	local last = M.bucket()
	local u = UI()
	pcall(function()
		u.effect(function()
			local _ = view:get()
			local now = M.bucket()
			if now ~= last then
				last = now
				u.after(0, function()
					local tell = M.notify
					if tell then
						for mkey in shown do
							tell(mkey)
						end
					end
				end)
			end
		end)
	end)
	return function()
		views[view] = nil
	end
end

local function shape_key(sh: any): string
	if type(sh) ~= "table" then
		return "-"
	end
	local r = sh.r
	return `{sh.k}:{if type(r) == "table" then table.concat(r, ",") else ""}:{sh.sweep or ""}:{sh.inner or ""}:{sh.start or ""}:{if sh.d then #tostring(sh.d) else ""}:{tostring(sh.d)}`
end

-- Paint `p` (a scene `k = "mesh"` record) as item `it`'s fill (`m` its map,
-- `op` its opacity, `nodes` the list it's drawn from): true once drawn.
function M.fill(c: any, it: any, m: any, op: number, p: any, shape_path: any, canvas_bounds: any, nodes: any?): boolean
	if type(p.mesh) ~= "table" or type(p.colors) ~= "table" then
		return false
	end
	local w, h = it.box.w, it.box.h
	if not (w > 0 and h > 0) then
		return true
	end
	local feats = M.features(c)
	local mode = M.mode(p.blend)
	local native_blend = mode ~= nil and feats ~= nil and feats.layer == true and feats.blend == true
	local under = if mode and not native_blend then M.backdrop(nodes, it, p) else nil
	local emulate = if under then mode else nil
	local opacity = op * (p.op or 1)
	local path = shape_path(it, m, 0)
	local function clipped(cv: any, steps: number, grow: number, fx: any)
		if path then
			cv:clip(path)
		end
		M.draw_mesh(cv, p, w, h, m, steps, grow, fx)
		if path then
			cv:restore()
		end
	end

	if board() then
		local x, y, bw, bh = canvas_bounds(it, m)
		if not (bw > 0 and bh > 0) then
			return true
		end
		local scale = math.min(M.bucket(), M.MAX_SIDE / math.max(bw, bh), math.sqrt(M.MAX_PIXELS / (bw * bh)))
		local base = string.format(
			"%s|%s|%.3f,%.3f|%.5f,%.5f,%.5f,%.5f|%s",
			p.mkey, shape_key(it.shape), w, h, m.a, m.b, m.c, m.d,
			if emulate and under then emulate .. table.concat(under, ",") else ""
		)
		local key = string.format("%s#%.4f", base, scale)
		shown[p.mkey] = true
		local got = cache[key]
		local entry: any = if type(got) == "table" then got else nil
		if not entry then
			for k in by_base[base] or {} do
				local e = cache[k]
				if type(e) == "table" and (entry == nil or e.used > entry.used) then
					entry = e
				end
			end
			if got == nil then
				-- (one waiting a mesh: a turn or a resize in progress keeps
				-- only its latest)
				for i = #queue, 1, -1 do
					if queue[i].mkey == p.mkey then
						cache[queue[i].key] = nil
						table.remove(queue, i)
					end
				end
				cache[key] = "busy"
				local set = by_base[base] or {}
				by_base[base] = set
				set[key] = true
				-- (drawn at the item's place, with its turn and outline baked in)
				local fx = colour_fx(emulate, under, 1)
				local grow = math.min(M.GROW, 0.5 / scale)
				table.insert(queue, {
					key = key, mkey = p.mkey, x = x, y = y, w = bw, h = bh, scale = scale,
					bytes = math.ceil(bw * scale) * math.ceil(bh * scale) * 4,
					draw = function(c2: any)
						clipped(c2, M.steps_for(p.mesh, M.FINAL_TRIS), grow, fx)
					end,
				})
				pump()
			end
		end
		if native_blend then
			c:layer({ blend = mode })
		end
		if entry then
			tick += 1
			entry.used = tick
			c:image(entry.bm, x, y, bw, bh, { fit = "fill", opacity = opacity })
		else
			clipped(c, M.steps_for(p.mesh, M.BOARD_TRIS), M.GROW, colour_fx(emulate, under, opacity))
		end
		if native_blend then
			c:end_layer()
		end
		return true
	end

	-- A final picture: the triangles at the format's grid, now.
	local isolate = opacity < 1 and feats ~= nil and feats.layer == true
	if isolate or native_blend then
		c:layer({ opacity = if isolate then opacity else nil, blend = if native_blend then mode else nil })
	end
	clipped(c, M.steps_for(p.mesh, M.FINAL_TRIS), M.GROW, colour_fx(emulate, under, if isolate then 1 else opacity))
	if isolate or native_blend then
		c:end_layer()
	end
	return true
end

-- Strokes ----------------------------------------------------------------------------------

local K = 0.5522847498

-- A closed contour of a rectangle (corner radii r: top left, top right,
-- bottom right, bottom left) or an ellipse in the box (x, y, w, h), through
-- `m`, added to `path`; `back` runs it the other way round.
local function contour(path: any, shape: any, x: number, y: number, w: number, h: number, m: any, back: boolean): any
	local function P(px: number, py: number): (number, number)
		return m.a * px + m.c * py + m.e, m.b * px + m.d * py + m.f
	end
	-- a start point, then cubics { c1x, c1y, c2x, c2y, x, y }
	local pts: { { number } }
	if shape.k == "ellipse" then
		local cx, cy, rx, ry = x + w / 2, y + h / 2, w / 2, h / 2
		pts = {
			{ cx + rx, cy },
			{ cx + rx, cy + ry * K, cx + rx * K, cy + ry, cx, cy + ry },
			{ cx - rx * K, cy + ry, cx - rx, cy + ry * K, cx - rx, cy },
			{ cx - rx, cy - ry * K, cx - rx * K, cy - ry, cx, cy - ry },
			{ cx + rx * K, cy - ry, cx + rx, cy - ry * K, cx + rx, cy },
		}
	else
		local r = shape.r or {}
		local lim = math.max(0, math.min(w, h) / 2)
		local tl, tr = math.clamp(r[1] or 0, 0, lim), math.clamp(r[2] or 0, 0, lim)
		local br, bl = math.clamp(r[3] or 0, 0, lim), math.clamp(r[4] or 0, 0, lim)
		local function line(ax: number, ay: number, bx: number, by: number): { number }
			return { ax + (bx - ax) / 3, ay + (by - ay) / 3, ax + 2 * (bx - ax) / 3, ay + 2 * (by - ay) / 3, bx, by }
		end
		pts = {
			{ x + tl, y },
			line(x + tl, y, x + w - tr, y),
			{ x + w - tr + tr * K, y, x + w, y + tr - tr * K, x + w, y + tr },
			line(x + w, y + tr, x + w, y + h - br),
			{ x + w, y + h - br + br * K, x + w - br + br * K, y + h, x + w - br, y + h },
			line(x + w - br, y + h, x + bl, y + h),
			{ x + bl - bl * K, y + h, x, y + h - bl + bl * K, x, y + h - bl },
			line(x, y + h - bl, x, y + tl),
			{ x, y + tl - tl * K, x + tl - tl * K, y, x + tl, y },
		}
	end
	if back then
		local n = #pts
		local rev: { { number } } = { { pts[n][5], pts[n][6] } }
		for k = n, 2, -1 do
			local s, prev = pts[k], pts[k - 1]
			local ex, ey = if #prev == 2 then prev[1] else prev[5], if #prev == 2 then prev[2] else prev[6]
			table.insert(rev, { s[3], s[4], s[1], s[2], ex, ey })
		end
		pts = rev
	end
	local sx, sy = P(pts[1][1], pts[1][2])
	path = path:move(sx, sy)
	for k = 2, #pts do
		local s = pts[k]
		local ax, ay = P(s[1], s[2])
		local bx, by = P(s[3], s[4])
		local ex, ey = P(s[5], s[6])
		path = path:cubic(ax, ay, bx, by, ex, ey)
	end
	return path:close()
end
M.contour = contour

-- Paint `p` as item `it`'s stroke `s`: true once drawn; false leaves it to
-- the caller (the stand-in gradient).
function M.stroke(c: any, it: any, m: any, op: number, p: any, s: any, shape_path: any, nodes: any?): boolean
	if type(p.mesh) ~= "table" or type(p.colors) ~= "table" then
		return false
	end
	local wd = s.w or { 1, 1, 1, 1 }
	local t = wd[1] or 0
	if t <= 0 or not (t == wd[2] and t == wd[3] and t == wd[4]) then
		return false
	end
	local inner = if s.align == "inside" then -t elseif s.align == "outside" then 0 else -t / 2
	local outer = inner + t
	local bw, bh = it.box.w, it.box.h
	-- (the mesh spans the stroke's outer box)
	local map = {
		a = m.a, b = m.b, c = m.c, d = m.d,
		e = m.e - outer * (m.a + m.c), f = m.f - outer * (m.b + m.d),
	}
	local W, H = bw + 2 * outer, bh + 2 * outer
	local feats = M.features(c)
	local mode = M.mode(p.blend)
	local native_blend = mode ~= nil and feats ~= nil and feats.layer == true and feats.blend == true
	local under = if mode and not native_blend then M.backdrop(nodes, it, p) else nil
	local fx = colour_fx(if under then mode else nil, under, op * (p.op or 1))
	local steps = M.steps_for(p.mesh, if board() then M.BOARD_TRIS else M.FINAL_TRIS)
	if feats and feats.layer and feats.mask then
		local line = shape_path(it, m, (inner + outer) / 2)
		if not line then
			return false
		end
		c:layer({ blend = if native_blend then mode else nil })
		M.draw_mesh(c, p, W, H, map, steps, M.GROW, fx)
		c:mask()
		local opts = if s.join or s.cap or s.dash then { join = s.join, cap = s.cap, dash = s.dash } else nil
		c:stroke(line, "#000000FF", t, opts)
		c:end_layer()
		return true
	end
	local sh = it.shape
	if s.dash or type(sh) ~= "table" then
		return false
	end
	if not (sh.k == "rect" or (sh.k == "ellipse" and (sh.sweep or 360) >= 360 and (sh.inner or 0) <= 0)) then
		return false
	end
	local function grown(g: number): any
		if sh.k ~= "rect" then
			return sh
		end
		local r = sh.r or { 0, 0, 0, 0 }
		return { k = "rect", r = { math.max(0, (r[1] or 0) + g), math.max(0, (r[2] or 0) + g), math.max(0, (r[3] or 0) + g), math.max(0, (r[4] or 0) + g) } }
	end
	local u = UI()
	local ring = contour(u.path(), grown(outer), -outer, -outer, bw + 2 * outer, bh + 2 * outer, m, false)
	if bw + 2 * inner > 0 and bh + 2 * inner > 0 then
		ring = contour(ring, grown(inner), -inner, -inner, bw + 2 * inner, bh + 2 * inner, m, true)
	end
	if native_blend then
		c:layer({ blend = mode })
	end
	c:clip(ring)
	M.draw_mesh(c, p, W, H, map, steps, M.GROW, fx)
	c:restore()
	if native_blend then
		c:end_layer()
	end
	return true
end

-- Export (lane 22) ------------------------------------------------------------------------

-- A promise already settled with `v` (`:await()`, `:after(ok)`).
local function settled(v: any): any
	return {
		await = function(_self: any): any
			return v
		end,
		after = function(self: any, ok: ((any) -> ())?, _err: any?): any
			if ok then
				ok(v)
			end
			return self
		end,
	}
end

-- Whether paint `p` can be drawn as a final picture at w × h: settled at
-- once (the triangles need nothing loaded); false for a record without a
-- usable mesh. Draw inside `MeshDraw.final` when inside Motion.board.
function M.ready(p: any, _w: number?, _h: number?): any
	return settled(type(p) == "table" and type(p.mesh) == "table" and type(p.colors) == "table" and (p.mesh.cols or 0) >= 2 and (p.mesh.rows or 0) >= 2)
end

-- (older callers poll this: anything but nil is ready)
function M.bitmap(p: any, _w: number?, _h: number?): any?
	return if type(p) == "table" and type(p.mesh) == "table" then true else nil
end

-- Paint `p` alone over a w × h box as a PNG (base64), `scale` pixels a
-- unit (within 32 MiB of raster): a promise, from `ui.render_canvas`.
function M.png(p: any, w: number, h: number, scale: number?): any
	local s = scale or 1
	local most = 8 * 1024 * 1024
	if math.ceil(w * s) * math.ceil(h * s) > most then
		s = math.floor(math.sqrt(most / (w * h)) * 1000) / 1000
		while s > 0.001 and math.ceil(w * s) * math.ceil(h * s) > most do
			s -= 0.001
		end
	end
	local id = { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
	return UI().render_canvas(function(c: any)
		M.draw_mesh(c, p, w, h, id, M.steps_for(p.mesh, M.FINAL_TRIS), M.GROW, nil)
	end, { width = w, height = h, scale = s })
end

-- (tests) every bitmap forgotten; bytes kept.
function M.forget()
	table.clear(cache)
	table.clear(by_base)
	table.clear(queue)
	table.clear(shown)
	bytes_kept, running, tick = 0, 0, 0
end
function M.kept(): number
	return bytes_kept
end
function M.cached(key: string): any
	return cache[key]
end

return M
