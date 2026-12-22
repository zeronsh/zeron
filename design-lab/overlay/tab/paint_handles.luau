--!strict
-- Lane 11: on-canvas paint handles while a gradient or mesh paint's picker
-- is open for one layer (the format's gradient and mesh editing states).
--
--   Linear: both ends drag (the other end stays put); stops slide along
--   the line; a click on the line adds a stop with the colour there.
--   Radial and angular: the centre (the radius end stays), the radius end
--   (turns and sizes), the ellipse end (the other axis); stops slide along
--   the radius, or around the ellipse for angular.
--   Mesh: points select (Shift adds), drag (snapping to the box edges,
--   Ctrl off); a selected point shows its handles and its neighbours'
--   handles toward it; handles drag mirrored or independently; the grid
--   outline shows on request. A click on nothing clears the points.
--
-- The picker opens a session (`open`) with the paint and how to commit it;
-- the canvas hands presses, moves and releases over (`press`, `move`,
-- `release`, `hover`) and draws `draw` in screen points. Drags commit as
-- live edits joined into one undo step (at most one every 30 ms).
local Mesh = require("./mesh_paint")

local M = {}

-- zgx's ui, looked up when first needed (tests set their own).
local ui_ref: any = nil
local function UI(): any
	if ui_ref == nil then
		ui_ref = (require :: any)("./pointer").ui
	end
	return ui_ref
end
function M.use_ui(u: any)
	ui_ref = u
end

M.HANDLE_R = 6 -- screen points
M.HIT_R = 10.5
M.STOP_SIZE = 14
M.STOP_OFFSET = 16
M.POINT_R = 6
M.POINT_SEL_R = 7
M.CP_R = 4
M.SNAP = 8
M.FLUSH_MS = 30

export type Session = {
	token: number,
	id: string,
	slot: string,
	paint: any,
	resolve: (any) -> any,
	commit: (np: any, live: boolean) -> (),
}

local S: Session? = nil
local serial = 0
local points_by: { [string]: { [number]: boolean } } = {}
local stop_by: { [string]: number? } = {}
M.mirrored = true
M.outline = true
local drag: any = nil
local work: any = nil -- the paint as the current drag has it

local rev_state: any = nil
local function rev(): any
	if rev_state == nil then
		local ok, st = pcall(function()
			return UI().state("design-lab.paint-handles", 0)
		end)
		rev_state = if ok then st else { get = function() return 0 end, peek = function() return 0 end, set = function() end }
	end
	return rev_state
end
local function bump()
	local r = rev()
	r:set(r:peek() + 1)
end
-- Read in a draw function: the overlay draws again when a session changes.
function M.revision(): number
	return rev():get()
end

function M.kind(p: any): string?
	if type(p) ~= "table" then
		return nil
	end
	if p.type == "mesh_gradient" then
		return "mesh"
	elseif p.type == "gradient" then
		local k = p.gradientType or "linear"
		if k == "linear" or k == "radial" or k == "angular" then
			return k
		end
	end
	return nil
end

local function key(): string
	return if S then `{S.id}|{S.slot}` else ""
end

-- A picker for `target` ({ ids, slot }) opened (or rebuilt) with `paint`.
-- Returns a token for `close`.
function M.open(target: any, paint: any, resolve: (any) -> any, commit: (np: any, live: boolean) -> ()): number
	serial += 1
	local ids = type(target) == "table" and target.ids
	local rp = resolve(paint)
	if type(ids) ~= "table" or #ids ~= 1 or not M.kind(rp) then
		if S then
			S = nil
			bump()
		end
		return serial
	end
	local same = S and S.id == ids[1] and S.slot == target.slot
	S = { token = serial, id = ids[1], slot = tostring(target.slot), paint = rp, resolve = resolve, commit = commit }
	if not same then
		drag, work = nil, nil
	elseif drag == nil then
		work = nil
	end
	bump()
	return serial
end

function M.close(token: number)
	if S and S.token == token then
		S = nil
		drag, work = nil, nil
		bump()
	end
end

function M.resolver(): ((any) -> any)?
	local s = S
	return if s then s.resolve else nil
end

function M.session(): Session?
	return S
end

function M.active(): boolean
	return S ~= nil
end

local function current(): any
	return work or (S and S.paint)
end
M.current = current

-- Mesh points selected in the open session.
function M.points(): { [number]: boolean }
	return points_by[key()] or {}
end
function M.set_points(set: { [number]: boolean })
	points_by[key()] = set
	bump()
end
function M.selected_stop(): number?
	return stop_by[key()]
end
function M.select_stop(i: number?)
	stop_by[key()] = i
	bump()
end
function M.set_mirrored(on: boolean)
	M.mirrored = on
	bump()
end
function M.set_outline(on: boolean)
	M.outline = on
	bump()
end

-- Geometry -------------------------------------------------------------------------------

local function apply(m: any, x: number, y: number): (number, number)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end

local function invert(m: any, x: number, y: number): (number, number)
	local det = m.a * m.d - m.b * m.c
	if math.abs(det) < 1e-12 then
		return 0, 0
	end
	local px, py = x - m.e, y - m.f
	return (m.d * px - m.c * py) / det, (-m.b * px + m.a * py) / det
end

-- The node under edit in a canvas index: its map and size.
local function node_of(ix: any): any?
	if not S or type(ix) ~= "table" or type(ix.by) ~= "table" then
		return nil
	end
	local n = ix.by[S.id]
	if not n or not n.it or not n.it.box then
		return nil
	end
	return { m = n.m, w = n.it.box.w, h = n.it.box.h }
end

-- box fractions -> screen, and back
local function to_screen(nd: any, v: any, u: number, w: number): (number, number)
	local wx, wy = apply(nd.m, u * nd.w, w * nd.h)
	return v.x + wx * v.zoom, v.y + wy * v.zoom
end
local function from_screen(nd: any, v: any, sx: number, sy: number): (number, number)
	local wx, wy = (sx - v.x) / v.zoom, (sy - v.y) / v.zoom
	local lx, ly = invert(nd.m, wx, wy)
	return if nd.w ~= 0 then lx / nd.w else 0, if nd.h ~= 0 then ly / nd.h else 0
end
M.to_screen, M.from_screen = to_screen, from_screen

local function num(x: any, d: number): number
	return if type(x) == "number" and x == x then x else d
end

-- A gradient's frame in box fractions (the board's convention: rotation
-- counter-clockwise, 0 = bottom to top; `size` the ellipse across and
-- the line's length / the radius' diameter).
function M.frame(g: any): any
	local cx = num(type(g.center) == "table" and g.center.x, 0.5)
	local cy = num(type(g.center) == "table" and g.center.y, 0.5)
	local sw = num(type(g.size) == "table" and (g.size.width or g.size.w), 1)
	local sh = num(type(g.size) == "table" and (g.size.height or g.size.h), 1)
	local r = math.rad(num(g.rotation, 0))
	local ux, uy = -math.sin(r), -math.cos(r) -- "up"
	local rx, ry = math.cos(r), -math.sin(r) -- "right"
	local ex, ey = cx + ux * sh / 2, cy + uy * sh / 2
	local lx, ly = cx + rx * sw / 2, cy + ry * sw / 2
	local kind = M.kind(g) or "linear"
	local p0x, p0y, p1x, p1y
	if kind == "linear" then
		p0x, p0y, p1x, p1y = 2 * cx - ex, 2 * cy - ey, ex, ey
	else
		p0x, p0y, p1x, p1y = cx, cy, ex, ey
	end
	return { kind = kind, cx = cx, cy = cy, ex = ex, ey = ey, lx = lx, ly = ly, sw = sw, sh = sh,
		rot = num(g.rotation, 0), p0x = p0x, p0y = p0y, p1x = p1x, p1y = p1y }
end

-- Stops as { color, pos } (plain colours spaced evenly).
function M.stops(g: any, resolve: ((any) -> any)?): { any }
	local raw = if type(g.colors) == "table" then g.colors else {}
	local out = {}
	for i, s in raw do
		local even = (i - 1) / math.max(#raw - 1, 1)
		local c, p
		if type(s) == "table" then
			c, p = s.color, num(if resolve then resolve(s.position) else s.position, even)
		else
			c, p = s, even
		end
		if resolve then
			c = resolve(c)
		end
		table.insert(out, { color = c, pos = p, i = i })
	end
	return out
end

-- Where stop t sits, in box fractions (the format's colorStopAnchorPos).
function M.stop_at(f: any, t: number): (number, number)
	if f.kind == "angular" then
		local a = t * math.pi * 2
		local c, s = math.cos(a), math.sin(a)
		return f.cx + c * (f.ex - f.cx) + s * (f.lx - f.cx), f.cy + c * (f.ey - f.cy) + s * (f.ly - f.cy)
	end
	return f.p0x + (f.p1x - f.p0x) * t, f.p0y + (f.p1y - f.p0y) * t
end

-- The stop place nearest to a point (box fractions), in pixels (w, h).
function M.t_at(f: any, x: number, y: number, w: number, h: number): number
	if f.kind == "angular" then
		local vx, vy = (f.ex - f.cx) * w, (f.ey - f.cy) * h
		local qx, qy = (f.lx - f.cx) * w, (f.ly - f.cy) * h
		local dx, dy = (x - f.cx) * w, (y - f.cy) * h
		local det = vx * qy - vy * qx
		if math.abs(det) < 1e-9 then
			return 0
		end
		local a = (dx * qy - dy * qx) / det
		local b = (vx * dy - vy * dx) / det
		local ang = math.atan2(b, a)
		if ang < 0 then
			ang += math.pi * 2
		end
		return ang / (math.pi * 2)
	end
	local ax, ay = (f.p1x - f.p0x) * w, (f.p1y - f.p0y) * h
	local len2 = ax * ax + ay * ay
	if len2 < 1e-9 then
		return 0
	end
	return math.clamp((((x - f.p0x) * w) * ax + ((y - f.p0y) * h) * ay) / len2, 0, 1)
end

-- The colour of a gradient at t (the format's q8), resolved stops.
function M.color_at(stops: { any }, t: number): string
	local function rgba(c: any): { number }
		local v = Mesh.parse(c) or { 0, 0, 0, 255 }
		return v
	end
	if #stops == 0 then
		return "#000000FF"
	end
	local lo, hi = nil, nil
	for _, s in stops do
		if s.pos <= t and (lo == nil or s.pos > lo.pos) then
			lo = s
		end
		if s.pos >= t and (hi == nil or s.pos < hi.pos) then
			hi = s
		end
	end
	if lo == nil then
		return Mesh.hex(rgba((hi :: any).color))
	end
	if hi == nil or lo == hi or hi.pos == lo.pos then
		return Mesh.hex(rgba(lo.color))
	end
	local f = (t - lo.pos) / (hi.pos - lo.pos)
	local a, b = rgba(lo.color), rgba(hi.color)
	local out = {}
	for k = 1, 4 do
		out[k] = math.floor(a[k] + (b[k] - a[k]) * f + 0.5)
	end
	return Mesh.hex(out)
end

local function deg(rad: number): number
	return math.deg(rad)
end

-- To 1/scale (written as the file keeps it: 0.7, not 0.7000000000000001).
local function round(x: number, scale: number): number
	return math.floor(x * scale + 0.5) / scale
end

local function with_geometry(g: any, cx: number, cy: number, sw: number, sh: number, rot: number): any
	local out = table.clone(g)
	out.center = { x = round(cx, 10000), y = round(cy, 10000) }
	out.size = { width = round(sw, 10000), height = round(sh, 10000) }
	out.rotation = round(rot, 100)
	return out
end

-- Dragging gradient handle `what` to (x, y) box fractions; `start` is the
-- gradient's frame when the drag began. the format's drag rules.
function M.drag_gradient(g: any, start: any, what: string, x: number, y: number): any
	local f = start
	if what == "p1" or what == "p0" then
		local ax, ay, bx, by
		if what == "p1" then
			ax, ay, bx, by = f.p0x, f.p0y, x, y
		else
			ax, ay, bx, by = x, y, f.p1x, f.p1y
		end
		local hx, hy = (bx - ax) / 2, (by - ay) / 2
		local len = math.max(math.sqrt(hx * hx + hy * hy) * 2, 0.001)
		return with_geometry(g, (ax + bx) / 2, (ay + by) / 2, f.sw, len, -deg(math.atan2(hx, -hy)))
	elseif what == "center" then
		local e, t = f.ex - x, f.ey - y
		local n = math.max(math.sqrt(e * e + t * t) * 2, 0.001)
		local i = if f.sh ~= 0 then n / f.sh else 1
		return with_geometry(g, x, y, f.sw * i, n, -deg(math.atan2(e, -t)))
	elseif what == "radius" then
		local e, t = x - f.cx, y - f.cy
		local n = math.max(math.sqrt(e * e + t * t) * 2, 0.001)
		return with_geometry(g, f.cx, f.cy, f.sw, n, -deg(math.atan2(e, -t)))
	elseif what == "ellipse" then
		local r = math.rad(f.rot)
		local rx, ry = math.cos(r), -math.sin(r)
		local t = -((x - f.cx) * rx + (y - f.cy) * ry)
		return with_geometry(g, f.cx, f.cy, t * 2, f.sh, f.rot)
	end
	return g
end

-- The gradient with stop `i` (1-based in its colours) moved to t; plain
-- colours become { color, position }.
function M.move_stop(g: any, i: number, t: number): any
	local out = table.clone(g)
	local raw = if type(g.colors) == "table" then g.colors else {}
	local colors = {}
	for k, s in raw do
		local even = (k - 1) / math.max(#raw - 1, 1)
		colors[k] = if type(s) == "table" then table.clone(s) else { color = s, position = even }
	end
	if colors[i] then
		colors[i].position = round(math.clamp(t, 0, 1), 1000)
	end
	out.colors = colors
	return out
end

function M.add_stop(g: any, t: number, color: string): (any, number)
	local out = M.move_stop(g, 0, 0)
	table.insert(out.colors, { color = color, position = round(math.clamp(t, 0, 1), 1000) })
	return out, #out.colors
end

function M.remove_stop(g: any, i: number): any?
	local raw = if type(g.colors) == "table" then g.colors else {}
	if #raw <= 2 or not raw[i] then
		return nil
	end
	local out = M.move_stop(g, 0, 0)
	table.remove(out.colors, i)
	return out
end

-- Handles of a gradient in screen points: { what, x, y }.
local function grad_handles(nd: any, v: any, f: any): { any }
	local out = {}
	local function add(what: string, u: number, w: number)
		local sx, sy = to_screen(nd, v, u, w)
		table.insert(out, { what = what, x = sx, y = sy })
	end
	if f.kind == "linear" then
		add("p1", f.p1x, f.p1y)
		add("p0", f.p0x, f.p0y)
	else
		add("center", f.cx, f.cy)
		add("radius", f.ex, f.ey)
		add("ellipse", 2 * f.cx - f.lx, 2 * f.cy - f.ly)
	end
	return out
end

-- A stop marker's screen place: off its anchor, to one side of the line
-- (around the ellipse for angular, outward).
local function stop_marker(nd: any, v: any, f: any, t: number): (number, number, number, number)
	local ux, uy = M.stop_at(f, t)
	local ax, ay = to_screen(nd, v, ux, uy)
	local nx, ny
	if f.kind == "angular" then
		local cx, cy = to_screen(nd, v, f.cx, f.cy)
		nx, ny = ax - cx, ay - cy
	else
		local x0, y0 = to_screen(nd, v, f.p0x, f.p0y)
		local x1, y1 = to_screen(nd, v, f.p1x, f.p1y)
		nx, ny = -(y1 - y0), x1 - x0
	end
	local l = math.sqrt(nx * nx + ny * ny)
	if l < 1e-9 then
		nx, ny, l = 0, -1, 1
	end
	return ax + nx / l * M.STOP_OFFSET, ay + ny / l * M.STOP_OFFSET, ax, ay
end

-- Mesh handles and points in screen points.
local function mesh_marks(nd: any, v: any, m: any, sel: { [number]: boolean }): ({ any }, { any })
	local cps = {}
	for _, e in Mesh.editable(m, sel) do
		local p = m.points[e.i]
		local h = Mesh.handle(p, e.cp)
		local sx, sy = to_screen(nd, v, p.pos[1] + h[1], p.pos[2] + h[2])
		local px, py = to_screen(nd, v, p.pos[1], p.pos[2])
		table.insert(cps, { i = e.i, cp = e.cp, x = sx, y = sy, px = px, py = py })
	end
	local pts = {}
	for i, p in m.points do
		local sx, sy = to_screen(nd, v, p.pos[1], p.pos[2])
		table.insert(pts, { i = i, x = sx, y = sy })
	end
	return cps, pts
end

local function d2(ax: number, ay: number, bx: number, by: number): number
	return (ax - bx) * (ax - bx) + (ay - by) * (ay - by)
end

-- What a press at screen (sx, sy) would take: a target table or nil.
function M.hit(ix: any, v: any, sx: number, sy: number): any?
	local nd = node_of(ix)
	local p = current()
	if not nd or not p or not v then
		return nil
	end
	local kind = M.kind(p)
	if kind == "mesh" then
		local m = Mesh.normalize(p)
		if not m then
			return nil
		end
		local sel = M.points()
		local cps, pts = mesh_marks(nd, v, m, sel)
		local best, bd = nil, (M.HIT_R * 0.8) ^ 2
		for _, c in cps do
			local dd = d2(sx, sy, c.x, c.y)
			if dd <= bd then
				best, bd = { what = "cp", i = c.i, cp = c.cp }, dd
			end
		end
		if best then
			return best
		end
		bd = M.HIT_R ^ 2
		for _, q in pts do
			local dd = d2(sx, sy, q.x, q.y)
			if dd <= bd then
				best, bd = { what = "point", i = q.i }, dd
			end
		end
		return best
	end
	local f = M.frame(p)
	local best, bd = nil, M.HIT_R ^ 2
	for _, h in grad_handles(nd, v, f) do
		local dd = d2(sx, sy, h.x, h.y)
		if dd <= bd then
			best, bd = { what = h.what }, dd
		end
	end
	if best then
		return best
	end
	bd = (M.STOP_SIZE / 2 + 3) ^ 2
	for _, s in M.stops(p, M.resolver()) do
		local mx, my = stop_marker(nd, v, f, s.pos)
		local dd = d2(sx, sy, mx, my)
		if dd <= bd then
			best, bd = { what = "stop", i = s.i }, dd
		end
	end
	if best then
		return best
	end
	-- near the line (or the angular ellipse): a new stop
	local ux, uy = from_screen(nd, v, sx, sy)
	local t = M.t_at(f, ux, uy, nd.w, nd.h)
	local mx, my, ax, ay = stop_marker(nd, v, f, t)
	if d2(sx, sy, ax, ay) <= 36 or d2(sx, sy, mx, my) <= (M.STOP_SIZE / 2) ^ 2 then
		return { what = "line", t = t }
	end
	return nil
end

-- Snapping to the box: edges, middles and corners (Ctrl: none).
local function snap(nd: any, v: any, u: number, w: number, free: boolean): (number, number)
	if free then
		return u, w
	end
	local tol = M.SNAP / math.max(v.zoom, 1e-6)
	local function one(x: number, size: number): number
		for _, k in { 0, 0.5, 1 } do
			if math.abs((x - k) * size) <= tol then
				return k
			end
		end
		return x
	end
	return one(u, math.abs(nd.w)), one(w, math.abs(nd.h))
end

local function same(a: any, b: any): boolean
	if a == b then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		return false
	end
	for k, v in a do
		if not same(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end
M.same = same

local pending: any = nil
local flushing = false
local function flush()
	flushing = false
	if pending ~= nil and S then
		local np = pending
		pending = nil
		S.commit(np, true)
	end
end
local function send(np: any)
	if same(np, current()) then
		return
	end
	work = np
	pending = np
	if not flushing then
		flushing = true
		flush()
		flushing = true
		local ok = pcall(function()
			UI().after(M.FLUSH_MS, flush)
		end)
		if not ok then
			flushing = false
			flush()
		end
	end
	bump()
end
M._send = send

-- A press on the board (screen points). True: taken (the canvas starts a
-- "paint" drag and leaves selection alone).
function M.press(ix: any, v: any, sx: number, sy: number, shift: boolean): boolean
	if not S then
		return false
	end
	local p = current()
	local h = M.hit(ix, v, sx, sy)
	local kind = M.kind(p)
	if kind == "mesh" then
		local sel = M.points()
		if not h then
			if next(sel) ~= nil then
				M.set_points({})
				return true
			end
			return false
		end
		if h.what == "point" then
			local set: { [number]: boolean } = if shift then table.clone(sel) else {}
			if shift and sel[h.i] then
				set[h.i] = nil
			else
				set[h.i] = true
			end
			M.set_points(set)
		end
		drag = { kind = "mesh", target = h, x = sx, y = sy, moved = false }
		return true
	end
	if not h then
		return false
	end
	if h.what == "line" then
		local stops = M.stops(p, S.resolve)
		local np, i = M.add_stop(p, h.t, M.color_at(stops, h.t))
		M.select_stop(i)
		send(np)
		drag = { kind = "gradient", target = { what = "stop", i = i }, start = M.frame(np), x = sx, y = sy, moved = true }
		return true
	end
	if h.what == "stop" then
		M.select_stop(h.i)
	end
	drag = { kind = "gradient", target = h, start = M.frame(p), x = sx, y = sy, moved = false }
	return true
end

function M.dragging(): boolean
	return drag ~= nil
end

function M.move(ix: any, v: any, sx: number, sy: number, ctrl: boolean)
	local d = drag
	local nd = node_of(ix)
	if not d or not nd or not S then
		return
	end
	if not d.moved and d2(sx, sy, d.x, d.y) < 9 then
		return
	end
	d.moved = true
	local p = current()
	local u, w = from_screen(nd, v, sx, sy)
	if d.kind == "mesh" then
		local m = Mesh.normalize(p)
		if not m then
			return
		end
		local t = d.target
		if t.what == "point" then
			u, w = snap(nd, v, u, w, ctrl)
			m = Mesh.move_point(m, t.i, u, w)
		else
			m = Mesh.move_handle(m, t.i, t.cp, u, w, M.mirrored)
		end
		send(Mesh.to_paint(m, p))
		return
	end
	local t = d.target
	if t.what == "stop" then
		send(M.move_stop(p, t.i, M.t_at(d.start, u, w, nd.w, nd.h)))
	else
		if t.what == "center" or t.what == "p0" or t.what == "p1" then
			u, w = snap(nd, v, u, w, ctrl)
		end
		send(M.drag_gradient(p, d.start, t.what, u, w))
	end
end

function M.release()
	if drag and drag.moved then
		flush()
	end
	drag = nil
	bump()
end

-- The cursor over the board while a session is open (nil: the canvas's).
function M.hover(ix: any, v: any, sx: number, sy: number): string?
	if not S then
		return nil
	end
	local h = M.hit(ix, v, sx, sy)
	if not h then
		return nil
	end
	return if h.what == "line" then "copy" else "grab"
end

-- Delete or Backspace with a stop selected removes it (two stay).
function M.key(k: any): boolean
	if not S or type(k) ~= "table" or k.editing then
		return false
	end
	if k.key ~= "Delete" and k.key ~= "Backspace" then
		if k.key == "Escape" and next(M.points()) ~= nil then
			M.set_points({})
			return true
		end
		return false
	end
	local p = current()
	local i = M.selected_stop()
	if M.kind(p) and M.kind(p) ~= "mesh" and i then
		local np = M.remove_stop(p, i)
		if np then
			M.select_stop(nil)
			S.commit(np, false)
		end
		return true
	end
	return false
end

-- Drawing (screen points) --------------------------------------------------------------------

local function ring(c: any, x: number, y: number, r: number, fill: string, edge: string)
	c:circle(x, y, r + 1.5, edge)
	c:circle(x, y, r, fill)
end

function M.draw(c: any, ix: any, v: any, L: any)
	M.revision()
	local nd = node_of(ix)
	local p = current()
	if not nd or not p or not v then
		return
	end
	local accent = (L and L.accent) or "#0D99FF"
	local ui = UI()
	local kind = M.kind(p)
	if kind == "mesh" then
		local m = Mesh.normalize(p)
		if not m then
			return
		end
		local sel = M.points()
		local busy = drag ~= nil and drag.moved
		if M.outline and not busy then
			local path = ui.path()
			for _, s in Mesh.outline(m) do
				local x0, y0 = to_screen(nd, v, s[1], s[2])
				local c1x, c1y = to_screen(nd, v, s[3], s[4])
				local c2x, c2y = to_screen(nd, v, s[5], s[6])
				local x1, y1 = to_screen(nd, v, s[7], s[8])
				path = path:move(x0, y0):cubic(c1x, c1y, c2x, c2y, x1, y1)
			end
			c:stroke(path, "#FFFFFF66", 2)
			c:stroke(path, "#0000004D", 1)
		end
		local cps, pts = mesh_marks(nd, v, m, sel)
		if not busy then
			for _, q in cps do
				c:line(q.px, q.py, q.x, q.y, "#00000080", 1)
			end
			for _, q in cps do
				ring(c, q.x, q.y, M.CP_R, "#000000", "#FFFFFF")
			end
		end
		local colors = Mesh.rgba(m, M.resolver())
		for _, q in pts do
			local on = sel[q.i] == true
			local r = if on then M.POINT_SEL_R else M.POINT_R
			if on then
				c:circle(q.x, q.y, r + 3.5, accent)
			end
			c:circle(q.x, q.y, r + (if on then 2 else 1.5), if on then "#FFFFFF" else "#FFFFFFE6")
			c:circle(q.x, q.y, r, Mesh.hex(colors[q.i]))
		end
		return
	end
	local f = M.frame(p)
	-- the line, or the ellipse and its radius
	local x0, y0 = to_screen(nd, v, f.p0x, f.p0y)
	local x1, y1 = to_screen(nd, v, f.p1x, f.p1y)
	if kind ~= "linear" then
		local path = ui.path()
		for k = 0, 64 do
			local a = k / 64 * math.pi * 2
			local ux = f.cx + math.cos(a) * (f.ex - f.cx) + math.sin(a) * (f.lx - f.cx)
			local uy = f.cy + math.cos(a) * (f.ey - f.cy) + math.sin(a) * (f.ly - f.cy)
			local sx, sy = to_screen(nd, v, ux, uy)
			path = if k == 0 then path:move(sx, sy) else path:line(sx, sy)
		end
		c:stroke(path, "#00000059", 3)
		c:stroke(path, "#FFFFFF", 1)
		local ex, ey = to_screen(nd, v, 2 * f.cx - f.lx, 2 * f.cy - f.ly)
		c:line(x0, y0, ex, ey, "#00000059", 3)
		c:line(x0, y0, ex, ey, "#FFFFFFCC", 1)
	end
	c:line(x0, y0, x1, y1, "#00000059", 3)
	c:line(x0, y0, x1, y1, "#FFFFFF", 1.5)
	for _, h in grad_handles(nd, v, f) do
		ring(c, h.x, h.y, M.HANDLE_R, "#FFFFFF", accent)
	end
	local chosen = M.selected_stop()
	local half = M.STOP_SIZE / 2
	for _, s in M.stops(p, M.resolver()) do
		local mx, my, ax, ay = stop_marker(nd, v, f, s.pos)
		c:line(ax, ay, mx, my, "#FFFFFFCC", 1)
		local edge = if chosen == s.i then accent else "#FFFFFF"
		c:rect(mx - half - 2, my - half - 2, M.STOP_SIZE + 4, M.STOP_SIZE + 4, "#00000040", 5)
		c:rect(mx - half - 1.5, my - half - 1.5, M.STOP_SIZE + 3, M.STOP_SIZE + 3, edge, 4.5)
		c:rect(mx - half, my - half, M.STOP_SIZE, M.STOP_SIZE, if type(s.color) == "string" then s.color else "#000000", 3)
	end
end

-- The board's overlay element for these handles (canvas.luau mounts one
-- per Design canvas, over the selection marks).
function M.layer(tab_id: any, view: any, ix: any, look: () -> any): any
	local ui = UI()
	return ui.canvas {
		id = `design-paint-handles-{tab_id}`,
		w_full = true,
		h_full = true,
		absolute = true,
		left = 0,
		top = 0,
		pointer_events = "none",
		draw = function(c: any)
			local v = view:get()
			local i = ix:get()
			M.draw(c, i, v, look())
		end,
	}
end

return M
