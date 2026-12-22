--!nonstrict
local SavedNames = require("../engine/saved_names")
-- (design-lab vector pen, lane 07) Editable Bézier paths: SVG path data as
-- contours of anchor points with absolute in and out handles, and the point,
-- handle and segment operations the file and point editing share. Pure: no
-- ui, so the service (engine/vector_op.luau) and tests load it too.
--
-- A point { x, y, ix?, iy?, ox?, oy? }: `i*` is the handle of the segment
-- that ends here, `o*` of the one that starts here; nil is no handle (the
-- side of the segment is straight). Segment k of a contour runs from point k
-- to point k + 1 (the last of a closed contour back to point 1). Quadratics
-- and arcs become cubics on reading; the shape is kept, not the commands.

local M = {}

export type Pt = { x: number, y: number, ix: number?, iy: number?, ox: number?, oy: number? }
export type Contour = { pts: { Pt }, closed: boolean }
export type Path = { contours: { Contour } }
export type Affine = { a: number, b: number, c: number, d: number, e: number, f: number }

local EPS = 1e-9
-- Kappa for quarter circles, as tab/draw.luau draws rounded corners.
local K = 0.5522847498

local function cp(p: Pt): Pt
	return { x = p.x, y = p.y, ix = p.ix, iy = p.iy, ox = p.ox, oy = p.oy }
end

function M.clone(path: Path): Path
	local out = { contours = {} }
	for _, c in path.contours do
		local pts = {}
		for _, p in c.pts do
			table.insert(pts, cp(p))
		end
		table.insert(out.contours, { pts = pts, closed = c.closed })
	end
	return out
end

local function near(ax: number, ay: number, bx: number, by: number, eps: number?): boolean
	local e = eps or 1e-6
	return math.abs(ax - bx) <= e and math.abs(ay - by) <= e
end

-- A handle on its anchor is no handle.
local function tidy(p: Pt)
	if p.ix and p.iy and near(p.ix, p.iy, p.x, p.y, EPS) then
		p.ix, p.iy = nil, nil
	end
	if p.ox and p.oy and near(p.ox, p.oy, p.x, p.y, EPS) then
		p.ox, p.oy = nil, nil
	end
end

-- Reading ----------------------------------------------------------------------------------

-- An SVG arc (endpoint form) as cubics: { {c1x, c1y, c2x, c2y, x, y} }.
local function arc(x1: number, y1: number, rx: number, ry: number, phi: number, large: boolean, sweep: boolean, x2: number, y2: number): { { number } }
	if rx == 0 or ry == 0 or near(x1, y1, x2, y2, EPS) then
		return { { x1, y1, x2, y2, x2, y2, 1 } }
	end
	rx, ry = math.abs(rx), math.abs(ry)
	local cs, sn = math.cos(math.rad(phi)), math.sin(math.rad(phi))
	local dx, dy = (x1 - x2) / 2, (y1 - y2) / 2
	local x1p, y1p = cs * dx + sn * dy, -sn * dx + cs * dy
	local lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
	if lam > 1 then
		local s = math.sqrt(lam)
		rx, ry = rx * s, ry * s
	end
	local num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p
	local den = rx * rx * y1p * y1p + ry * ry * x1p * x1p
	local co = if den > 0 then math.sqrt(math.max(0, num / den)) else 0
	if large == sweep then
		co = -co
	end
	local cxp, cyp = co * rx * y1p / ry, -co * ry * x1p / rx
	local cx, cy = cs * cxp - sn * cyp + (x1 + x2) / 2, sn * cxp + cs * cyp + (y1 + y2) / 2
	local function ang(ux: number, uy: number, vx: number, vy: number): number
		return math.atan2(ux * vy - uy * vx, ux * vx + uy * vy)
	end
	local t1 = ang(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry)
	local dt = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry)
	if not sweep and dt > 0 then
		dt -= 2 * math.pi
	elseif sweep and dt < 0 then
		dt += 2 * math.pi
	end
	local n = math.max(1, math.ceil(math.abs(dt) / (math.pi / 2) - 1e-9))
	local step = dt / n
	local kk = 4 / 3 * math.tan(step / 4)
	local function pt(tt: number): (number, number, number, number)
		local ex, ey = rx * math.cos(tt), ry * math.sin(tt)
		local dxx, dyy = -rx * math.sin(tt), ry * math.cos(tt)
		return cs * ex - sn * ey + cx, sn * ex + cs * ey + cy, cs * dxx - sn * dyy, sn * dxx + cs * dyy
	end
	local out = {}
	local t = t1
	local px, py, tx, ty = pt(t)
	for k = 1, n do
		local t2 = t + step
		local qx, qy, ux, uy = pt(t2)
		if k == n then
			qx, qy = x2, y2
		end
		table.insert(out, { px + kk * tx, py + kk * ty, qx - kk * ux, qy - kk * uy, qx, qy })
		t, px, py, tx, ty = t2, qx, qy, ux, uy
	end
	return out
end

-- SVG path data as a Path. A second result: an error when the data stopped
-- parsing (what was read so far is kept).
function M.parse(d: string): (Path, string?)
	local path: Path = { contours = {} }
	if type(d) ~= "string" then
		return path, "geometry is not a string"
	end
	local i, n = 1, #d
	local err: string? = nil
	local function skip()
		while i <= n do
			local b = string.byte(d, i)
			-- space, comma, tab, newline, return, form feed
			if b == 32 or b == 44 or b == 9 or b == 10 or b == 13 or b == 12 then
				i += 1
			else
				break
			end
		end
	end
	local function number(): number?
		skip()
		local s, e = string.find(d, "^[-+]?%d*%.?%d+[eE][-+]?%d+", i)
		if not s then
			s, e = string.find(d, "^[-+]?%d*%.?%d+", i)
		end
		if not s then
			s, e = string.find(d, "^[-+]?%d+%.", i)
		end
		if not s or not e then
			return nil
		end
		i = e + 1
		return tonumber(string.sub(d, s, e))
	end
	local function flag(): boolean?
		skip()
		local ch = string.sub(d, i, i)
		if ch == "0" or ch == "1" then
			i += 1
			return ch == "1"
		end
		return nil
	end
	local cur: Contour? = nil
	local cx, cy, sx, sy = 0, 0, 0, 0
	local lcx: number?, lcy: number? = nil, nil
	local lqx: number?, lqy: number? = nil, nil
	local cmd: string? = nil
	local function contour(): Contour
		if cur == nil then
			-- (drawing after Z without M: a new contour from the start point)
			local c: Contour = { pts = { { x = cx, y = cy } }, closed = false }
			table.insert(path.contours, c)
			cur = c
			return c
		end
		return cur :: Contour
	end
	local function last(c: Contour): Pt
		return c.pts[#c.pts]
	end
	local function cubic(x1: number, y1: number, x2: number, y2: number, x: number, y: number)
		local c = contour()
		local p = last(c)
		p.ox, p.oy = x1, y1
		local q: Pt = { x = x, y = y, ix = x2, iy = y2 }
		table.insert(c.pts, q)
		tidy(p)
		tidy(q)
		cx, cy = x, y
	end
	while true do
		skip()
		if i > n then
			break
		end
		local ch = string.sub(d, i, i)
		if string.find(ch, "^[MmLlHhVvCcSsQqTtAaZz]") then
			cmd = ch
			i += 1
		elseif not string.find(ch, "^[-+%.%d]") or cmd == nil then
			err = `unexpected "{ch}" at {i}`
			break
		end
		local c0 = cmd :: string
		local rel = string.lower(c0) == c0
		local up = string.upper(c0)
		local ox, oy = if rel then cx else 0, if rel then cy else 0
		if up == "Z" then
			local c = cur
			if c then
				c.closed = true
				local pts = c.pts
				if #pts > 1 then
					local a, z = pts[1], pts[#pts]
					if near(a.x, a.y, z.x, z.y) then
						a.ix, a.iy = z.ix, z.iy
						table.remove(pts)
						tidy(a)
					end
				end
			end
			cur = nil
			cx, cy = sx, sy
			lcx, lqx = nil, nil
			cmd = nil
			continue
		end
		local a = number()
		if a == nil then
			err = `expected a number at {i}`
			break
		end
		if up == "M" then
			local b = number()
			if b == nil then
				err = `expected a number at {i}`
				break
			end
			cx, cy = ox + a, oy + b
			sx, sy = cx, cy
			local c: Contour = { pts = { { x = cx, y = cy } }, closed = false }
			table.insert(path.contours, c)
			cur = c
			cmd = if rel then "l" else "L"
			lcx, lqx = nil, nil
		elseif up == "L" or up == "H" or up == "V" then
			local x, y = cx, cy
			if up == "L" then
				local b = number()
				if b == nil then
					err = `expected a number at {i}`
					break
				end
				x, y = ox + a, oy + b
			elseif up == "H" then
				x = ox + a
			else
				y = oy + a
			end
			local c = contour()
			table.insert(c.pts, { x = x, y = y })
			cx, cy = x, y
			lcx, lqx = nil, nil
		elseif up == "C" or up == "S" then
			local x1, y1, x2, y2, x, y
			if up == "C" then
				local b, c1, d1, e1, f1 = number(), number(), number(), number(), number()
				if f1 == nil then
					err = `expected a number at {i}`
					break
				end
				x1, y1, x2, y2, x, y = ox + a, oy + (b :: number), ox + (c1 :: number), oy + (d1 :: number), ox + (e1 :: number), oy + f1
			else
				local b, c1, d1 = number(), number(), number()
				if d1 == nil then
					err = `expected a number at {i}`
					break
				end
				x1, y1 = cx, cy
				if lcx and lcy then
					x1, y1 = 2 * cx - lcx, 2 * cy - lcy
				end
				x2, y2, x, y = ox + a, oy + (b :: number), ox + (c1 :: number), oy + d1
			end
			cubic(x1, y1, x2, y2, x, y)
			lcx, lcy = x2, y2
			lqx = nil
		elseif up == "Q" or up == "T" then
			local qx, qy, x, y
			if up == "Q" then
				local b, c1, d1 = number(), number(), number()
				if d1 == nil then
					err = `expected a number at {i}`
					break
				end
				qx, qy, x, y = ox + a, oy + (b :: number), ox + (c1 :: number), oy + d1
			else
				local b = number()
				if b == nil then
					err = `expected a number at {i}`
					break
				end
				qx, qy = cx, cy
				if lqx and lqy then
					qx, qy = 2 * cx - lqx, 2 * cy - lqy
				end
				x, y = ox + a, oy + b
			end
			local x0, y0 = cx, cy
			cubic(x0 + 2 / 3 * (qx - x0), y0 + 2 / 3 * (qy - y0), x + 2 / 3 * (qx - x), y + 2 / 3 * (qy - y), x, y)
			lqx, lqy = qx, qy
			lcx = nil
		elseif up == "A" then
			local ry, phi = number(), number()
			local large, sweep = flag(), flag()
			local x2, y2 = number(), number()
			if ry == nil or phi == nil or large == nil or sweep == nil or x2 == nil or y2 == nil then
				err = `bad arc at {i}`
				break
			end
			local tx, ty = ox + x2, oy + y2
			for _, s in arc(cx, cy, a, ry, phi, large, sweep, tx, ty) do
				if s[7] then
					local c = contour()
					table.insert(c.pts, { x = tx, y = ty })
					cx, cy = tx, ty
				else
					cubic(s[1], s[2], s[3], s[4], s[5], s[6])
				end
			end
			lcx, lqx = nil, nil
		end
	end
	return path, err
end

-- Writing ----------------------------------------------------------------------------------

-- At most `prec` decimals (3: a thousandth of a unit), no trailing zeros.
function M.num(v: number, prec: number?): string
	local p = prec or 3
	if v ~= v or v == math.huge or v == -math.huge then
		return "0"
	end
	local s = string.format(`%.{p}f`, v)
	if string.find(s, "%.") then
		s = string.gsub(s, "0+$", "")
		s = string.gsub(s, "%.$", "")
	end
	if s == "-0" then
		s = "0"
	end
	return s
end

function M.serialize(path: Path, prec: number?): string
	local out = {}
	local function n(v: number): string
		return M.num(v, prec)
	end
	for _, c in path.contours do
		local pts = c.pts
		if #pts == 0 then
			continue
		end
		table.insert(out, `M{n(pts[1].x)} {n(pts[1].y)}`)
		local count = #pts
		local function seg(a: Pt, b: Pt)
			if a.ox or b.ix then
				table.insert(out, `C{n(a.ox or a.x)} {n(a.oy or a.y)} {n(b.ix or b.x)} {n(b.iy or b.y)} {n(b.x)} {n(b.y)}`)
			else
				table.insert(out, `L{n(b.x)} {n(b.y)}`)
			end
		end
		for k = 1, count - 1 do
			seg(pts[k], pts[k + 1])
		end
		if c.closed then
			local a, b = pts[count], pts[1]
			if count > 1 and (a.ox or b.ix) then
				seg(a, b)
			end
			table.insert(out, "Z")
		end
	end
	return table.concat(out, " ")
end

-- Segments ---------------------------------------------------------------------------------

function M.seg_count(c: Contour): number
	local n = #c.pts
	if n < 2 then
		return 0
	end
	return if c.closed then n else n - 1
end

function M.next_index(c: Contour, k: number): number
	return if k == #c.pts then 1 else k + 1
end

function M.prev_index(c: Contour, k: number): number?
	if k > 1 then
		return k - 1
	end
	return if c.closed and #c.pts > 1 then #c.pts else nil
end

-- Segment k as a cubic: p0, c1, c2, p3 (a straight side's handle on its
-- anchor), and whether it bends at all.
function M.bezier(c: Contour, k: number): ({ number }, boolean)
	local a, b = c.pts[k], c.pts[M.next_index(c, k)]
	local curved = a.ox ~= nil or b.ix ~= nil
	return { a.x, a.y, a.ox or a.x, a.oy or a.y, b.ix or b.x, b.iy or b.y, b.x, b.y }, curved
end

function M.eval(q: { number }, t: number): (number, number)
	local u = 1 - t
	local b0, b1, b2, b3 = u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t
	return b0 * q[1] + b1 * q[3] + b2 * q[5] + b3 * q[7], b0 * q[2] + b1 * q[4] + b2 * q[6] + b3 * q[8]
end

-- de Casteljau: the two halves of q at t.
function M.split_bezier(q: { number }, t: number): ({ number }, { number })
	local function lerp(a: number, b: number): number
		return a + (b - a) * t
	end
	local x01, y01 = lerp(q[1], q[3]), lerp(q[2], q[4])
	local x12, y12 = lerp(q[3], q[5]), lerp(q[4], q[6])
	local x23, y23 = lerp(q[5], q[7]), lerp(q[6], q[8])
	local xa, ya = lerp(x01, x12), lerp(y01, y12)
	local xb, yb = lerp(x12, x23), lerp(y12, y23)
	local xm, ym = lerp(xa, xb), lerp(ya, yb)
	return { q[1], q[2], x01, y01, xa, ya, xm, ym }, { xm, ym, xb, yb, x23, y23, q[7], q[8] }
end

-- The nearest point of the path's segments to (x, y): { c, k, t, x, y, d }.
function M.nearest(path: Path, x: number, y: number): any?
	local best: any = nil
	for ci, c in path.contours do
		for k = 1, M.seg_count(c) do
			local q = M.bezier(c, k)
			local STEPS = 32
			local bt, bd = 0, math.huge
			for s = 0, STEPS do
				local t = s / STEPS
				local px, py = M.eval(q, t)
				local dd = (px - x) ^ 2 + (py - y) ^ 2
				if dd < bd then
					bt, bd = t, dd
				end
			end
			-- (refine: halving brackets around the sample)
			local lo, hi = math.max(0, bt - 1 / STEPS), math.min(1, bt + 1 / STEPS)
			for _ = 1, 24 do
				local m1, m2 = lo + (hi - lo) / 3, hi - (hi - lo) / 3
				local x1, y1 = M.eval(q, m1)
				local x2, y2 = M.eval(q, m2)
				if (x1 - x) ^ 2 + (y1 - y) ^ 2 < (x2 - x) ^ 2 + (y2 - y) ^ 2 then
					hi = m2
				else
					lo = m1
				end
			end
			local t = (lo + hi) / 2
			local px, py = M.eval(q, t)
			local dd = (px - x) ^ 2 + (py - y) ^ 2
			if dd > bd then
				t = bt
				px, py = M.eval(q, t)
				dd = bd
			end
			if not best or dd < best.d2 then
				best = { c = ci, k = k, t = t, x = px, y = py, d2 = dd }
			end
		end
	end
	if best then
		best.d = math.sqrt(best.d2)
	end
	return best
end

-- Bounds -----------------------------------------------------------------------------------

-- The tight bounds of the path's curves (not its handles): x0, y0, x1, y1;
-- nil without points.
function M.bounds(path: Path): (number?, number?, number?, number?)
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	local any = false
	local function add(x: number, y: number)
		any = true
		x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	end
	local function extrema(p0: number, p1: number, p2: number, p3: number, out: { number })
		local a = -p0 + 3 * p1 - 3 * p2 + p3
		local b = 2 * (p0 - 2 * p1 + p2)
		local c = p1 - p0
		if math.abs(a) < 1e-12 then
			if math.abs(b) > 1e-12 then
				table.insert(out, -c / b)
			end
		else
			local disc = b * b - 4 * a * c
			if disc >= 0 then
				local r = math.sqrt(disc)
				table.insert(out, (-b + r) / (2 * a))
				table.insert(out, (-b - r) / (2 * a))
			end
		end
	end
	for _, c in path.contours do
		for _, p in c.pts do
			add(p.x, p.y)
		end
		for k = 1, M.seg_count(c) do
			local q, curved = M.bezier(c, k)
			if curved then
				local ts = {}
				extrema(q[1], q[3], q[5], q[7], ts)
				extrema(q[2], q[4], q[6], q[8], ts)
				for _, t in ts do
					if t > 0 and t < 1 then
						add(M.eval(q, t))
					end
				end
			end
		end
	end
	if not any then
		return nil, nil, nil, nil
	end
	return x0, y0, x1, y1
end

-- The viewBox the reference editor gives a path without one (engine/design_file.luau
-- tight_view_box): its tight bounds, a flat side 1 wide and centred.
function M.tight_box(path: Path): { number }?
	local x0, y0, x1, y1 = M.bounds(path)
	if x0 == nil then
		return nil
	end
	-- (on the 0.001 grid the geometry is written with, out to the curve: a
	-- point on a whole Canvas pixel stays exactly there after a refit)
	local x, y = math.floor((x0 :: number) * 1000 + 1e-6) / 1000, math.floor((y0 :: number) * 1000 + 1e-6) / 1000
	local w = math.ceil((x1 :: number) * 1000 - 1e-6) / 1000 - x
	local h = math.ceil((y1 :: number) * 1000 - 1e-6) / 1000 - y
	if w <= 1e-9 then
		x, w = x - 0.5, 1
	end
	if h <= 1e-9 then
		y, h = y - 0.5, 1
	end
	local function r6(v: number): number
		return math.floor(v * 1e6 + 0.5) / 1e6
	end
	return { r6(x), r6(y), r6(w), r6(h) }
end

function M.transform(path: Path, m: Affine): Path
	local out = M.clone(path)
	local function ap(x: number, y: number): (number, number)
		return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
	end
	for _, c in out.contours do
		for _, p in c.pts do
			p.x, p.y = ap(p.x, p.y)
			if p.ix and p.iy then
				p.ix, p.iy = ap(p.ix, p.iy)
			end
			if p.ox and p.oy then
				p.ox, p.oy = ap(p.ox, p.oy)
			end
		end
	end
	return out
end

function M.count_points(path: Path): number
	local n = 0
	for _, c in path.contours do
		n += #c.pts
	end
	return n
end

-- Points -----------------------------------------------------------------------------------

-- "straight" (no handles), "mirror" (opposite, equal), "angle" (opposite,
-- unequal) or "free".
function M.point_mode(p: Pt): string
	local hasi, haso = p.ix ~= nil, p.ox ~= nil
	if not hasi and not haso then
		return "straight"
	end
	if not (hasi and haso) then
		return "free"
	end
	local ax, ay = (p.ix :: number) - p.x, (p.iy :: number) - p.y
	local bx, by = (p.ox :: number) - p.x, (p.oy :: number) - p.y
	local la, lb = math.sqrt(ax * ax + ay * ay), math.sqrt(bx * bx + by * by)
	if la < EPS or lb < EPS then
		return "free"
	end
	local cross = (ax * by - ay * bx) / (la * lb)
	local dot = (ax * bx + ay * by) / (la * lb)
	if math.abs(cross) > 1e-3 or dot > -0.999 then
		return "free"
	end
	return if math.abs(la - lb) <= math.max(1e-3, 1e-3 * math.max(la, lb)) then "mirror" else "angle"
end

-- Handles a smooth point gets from its neighbours (a third of the way to
-- each, along the line through them).
function M.auto_handles(c: Contour, i: number): (number?, number?, number?, number?)
	local p = c.pts[i]
	local pi = M.prev_index(c, i)
	local ni = if i < #c.pts then i + 1 elseif c.closed and #c.pts > 1 then 1 else nil
	local prev = if pi then c.pts[pi] else nil
	local nxt = if ni then c.pts[ni] else nil
	if not prev and not nxt then
		return nil
	end
	local dx, dy
	if prev and nxt then
		dx, dy = nxt.x - prev.x, nxt.y - prev.y
	elseif nxt then
		dx, dy = nxt.x - p.x, nxt.y - p.y
	else
		local pp = prev :: Pt
		dx, dy = p.x - pp.x, p.y - pp.y
	end
	local len = math.sqrt(dx * dx + dy * dy)
	if len < EPS then
		return nil
	end
	dx, dy = dx / len, dy / len
	local li = if prev then math.sqrt((p.x - prev.x) ^ 2 + (p.y - prev.y) ^ 2) / 3 else nil
	local lo = if nxt then math.sqrt((nxt.x - p.x) ^ 2 + (nxt.y - p.y) ^ 2) / 3 else nil
	li = li or lo
	lo = lo or li
	return p.x - dx * (li :: number), p.y - dy * (li :: number), p.x + dx * (lo :: number), p.y + dy * (lo :: number)
end

-- Sets point i's mode: straight drops its handles, mirror and angle line them
-- up (a point without handles gets smooth ones), free changes nothing.
function M.set_mode(path: Path, ci: number, i: number, mode: string)
	local c = path.contours[ci]
	local p = c and c.pts[i]
	if not p then
		return
	end
	if mode == "straight" then
		p.ix, p.iy, p.ox, p.oy = nil, nil, nil, nil
		return
	end
	if mode ~= "mirror" and mode ~= "angle" then
		return
	end
	if not p.ix and not p.ox then
		local ix, iy, ox, oy = M.auto_handles(c, i)
		if ix then
			p.ix, p.iy, p.ox, p.oy = ix, iy, ox, oy
			if mode == "mirror" then
				-- (mirrored: both handles the mean length)
				local li = math.sqrt((ix - p.x) ^ 2 + (iy - p.y) ^ 2)
				local lo = math.sqrt((ox - p.x) ^ 2 + (oy - p.y) ^ 2)
				local l = (li + lo) / 2
				if li > EPS and lo > EPS then
					p.ix, p.iy = p.x + (ix - p.x) / li * l, p.y + (iy - p.y) / li * l
					p.ox, p.oy = p.x + (ox - p.x) / lo * l, p.y + (oy - p.y) / lo * l
				end
			end
		end
		return
	end
	local li = if p.ix then math.sqrt(((p.ix :: number) - p.x) ^ 2 + ((p.iy :: number) - p.y) ^ 2) else 0
	local lo = if p.ox then math.sqrt(((p.ox :: number) - p.x) ^ 2 + ((p.oy :: number) - p.y) ^ 2) else 0
	local dx, dy = 0, 0
	if p.ox then
		dx += ((p.ox :: number) - p.x)
		dy += ((p.oy :: number) - p.y)
	end
	if p.ix then
		dx -= ((p.ix :: number) - p.x)
		dy -= ((p.iy :: number) - p.y)
	end
	local len = math.sqrt(dx * dx + dy * dy)
	if len < EPS then
		local ix, iy, ox, oy = M.auto_handles(c, i)
		if ix then
			p.ix, p.iy, p.ox, p.oy = ix, iy, ox, oy
		end
		return
	end
	dx, dy = dx / len, dy / len
	if mode == "mirror" then
		local l = if li > 0 and lo > 0 then (li + lo) / 2 else math.max(li, lo)
		li, lo = l, l
	else
		li = if li > 0 then li else lo
		lo = if lo > 0 then lo else li
	end
	p.ix, p.iy = p.x - dx * li, p.y - dy * li
	p.ox, p.oy = p.x + dx * lo, p.y + dy * lo
end

-- Double-click: a point with handles becomes a corner, a corner smooth.
function M.toggle_smooth(path: Path, ci: number, i: number): string
	local p = path.contours[ci].pts[i]
	if p.ix or p.ox then
		M.set_mode(path, ci, i, "straight")
		return "straight"
	end
	M.set_mode(path, ci, i, "mirror")
	return "mirror"
end

-- Moves one handle of point i to (hx, hy); `mode` says what the opposite
-- one does: "mirror" (reflected), "angle" (turns, keeps its length) or
-- "free" (stays).
function M.set_handle(path: Path, ci: number, i: number, which: string, hx: number, hy: number, mode: string)
	local p = path.contours[ci].pts[i]
	local dx, dy = hx - p.x, hy - p.y
	if which == "in" then
		p.ix, p.iy = hx, hy
	else
		p.ox, p.oy = hx, hy
	end
	if mode == "mirror" then
		if which == "in" then
			p.ox, p.oy = p.x - dx, p.y - dy
		else
			p.ix, p.iy = p.x - dx, p.y - dy
		end
	elseif mode == "angle" then
		local len = math.sqrt(dx * dx + dy * dy)
		local ox, oy = if which == "in" then p.ox else p.ix, if which == "in" then p.oy else p.iy
		if ox and oy and len > EPS then
			local l2 = math.sqrt((ox - p.x) ^ 2 + (oy - p.y) ^ 2)
			if which == "in" then
				p.ox, p.oy = p.x - dx / len * l2, p.y - dy / len * l2
			else
				p.ix, p.iy = p.x - dx / len * l2, p.y - dy / len * l2
			end
		end
	end
	tidy(p)
end

-- Pulls both handles out of point i to (hx, hy) and its reflection.
function M.pull(path: Path, ci: number, i: number, hx: number, hy: number)
	M.set_handle(path, ci, i, "out", hx, hy, "mirror")
end

-- Moves the points (and their handles) keyed "c:i" in `set` by dx, dy.
function M.move_points(path: Path, set: { [string]: boolean }, dx: number, dy: number)
	for ci, c in path.contours do
		for i, p in c.pts do
			if set[`{ci}:{i}`] then
				p.x += dx
				p.y += dy
				if p.ix then
					p.ix = (p.ix :: number) + dx
					p.iy = (p.iy :: number) + dy
				end
				if p.ox then
					p.ox = (p.ox :: number) + dx
					p.oy = (p.oy :: number) + dy
				end
			end
		end
	end
end

-- Inserts a point on segment k at t, keeping the curve: its index.
function M.insert(path: Path, ci: number, k: number, t: number): number
	local c = path.contours[ci]
	local nk = M.next_index(c, k)
	local a, b = c.pts[k], c.pts[nk]
	local q, curved = M.bezier(c, k)
	local np: Pt
	if curved then
		local l, r = M.split_bezier(q, t)
		a.ox, a.oy = l[3], l[4]
		np = { x = l[7], y = l[8], ix = l[5], iy = l[6], ox = r[3], oy = r[4] }
		b.ix, b.iy = r[5], r[6]
		tidy(a)
		tidy(b)
		tidy(np)
	else
		np = { x = a.x + (b.x - a.x) * t, y = a.y + (b.y - a.y) * t }
	end
	local at = k + 1
	table.insert(c.pts, at, np)
	return at
end

-- Removes segment k's handles: a straight line.
function M.straighten(path: Path, ci: number, k: number)
	local c = path.contours[ci]
	local a, b = c.pts[k], c.pts[M.next_index(c, k)]
	a.ox, a.oy = nil, nil
	b.ix, b.iy = nil, nil
end

-- Bends segment k so that its point at t goes to (tx, ty) (from `base`,
-- the path as the drag started, so a drag doesn't drift). Each handle moves
-- by the least that does it. A smooth end turns its other handle with it
-- (the neighbouring segment follows) unless `isolate`.
function M.bend(base: Path, ci: number, k: number, t: number, tx: number, ty: number, isolate: boolean): Path
	local path = M.clone(base)
	local c = path.contours[ci]
	local nk = M.next_index(c, k)
	local a, b = c.pts[k], c.pts[nk]
	local amode, bmode = M.point_mode(a), M.point_mode(b)
	t = math.clamp(t, 0.02, 0.98)
	local q = M.bezier(c, k)
	local curved = a.ox ~= nil or b.ix ~= nil
	if not curved then
		-- (a line as the cubic that draws it: handles at a third and two)
		q[3], q[4] = a.x + (b.x - a.x) / 3, a.y + (b.y - a.y) / 3
		q[5], q[6] = a.x + (b.x - a.x) * 2 / 3, a.y + (b.y - a.y) * 2 / 3
	end
	local px, py = M.eval(q, t)
	local dx, dy = tx - px, ty - py
	local u = 1 - t
	local b1, b2 = 3 * u * u * t, 3 * u * t * t
	local den = b1 * b1 + b2 * b2
	local w1, w2 = b1 / den, b2 / den
	a.ox, a.oy = q[3] + dx * w1, q[4] + dy * w1
	b.ix, b.iy = q[5] + dx * w2, q[6] + dy * w2
	if not isolate then
		if (amode == "mirror" or amode == "angle") and a.ix then
			M.set_handle(path, ci, k, "out", a.ox :: number, a.oy :: number, amode)
		end
		if (bmode == "mirror" or bmode == "angle") and b.ox then
			M.set_handle(path, ci, nk, "in", b.ix :: number, b.iy :: number, bmode)
		end
	end
	tidy(a)
	tidy(b)
	return path
end

function M.reverse(c: Contour)
	local n = #c.pts
	local out = {}
	for k = n, 1, -1 do
		local p = c.pts[k]
		table.insert(out, { x = p.x, y = p.y, ix = p.ox, iy = p.oy, ox = p.ix, oy = p.iy })
	end
	if c.closed and n > 1 then
		-- (keep point 1 first: the closing segment flips too)
		table.insert(out, 1, table.remove(out) :: Pt)
	end
	c.pts = out
end

-- Where point `i` of an `n`-point contour lands once reversed (point 1 of
-- a closed contour stays first).
function M.reversed_index(n: number, closed: boolean, i: number): number
	if closed then
		return if i == 1 then 1 else n - i + 2
	end
	return n - i + 1
end

-- The path direction reversed: every contour, or those in `only` (a set of
-- contour indices). The shape is unchanged; the winding of each contour
-- flips (holes under nonzero), and so do start and end of open ones
-- (where markers and the format's resume go).
function M.reverse_path(path: Path, only: { [number]: boolean }?): number
	local count = 0
	for ci, c in path.contours do
		if (only == nil or only[ci]) and #c.pts > 1 then
			M.reverse(c)
			count += 1
		end
	end
	return count
end

function M.is_end(path: Path, ci: number, i: number): boolean
	local c = path.contours[ci]
	return c ~= nil and not c.closed and (i == 1 or i == #c.pts)
end

-- Joins two end points (Ctrl+J): the ends of one open contour close it,
-- ends of two contours make one. Coincident ends merge into one point.
-- The joined point's key "c:i" afterwards, or nil and why not.
function M.connect(path: Path, a: { c: number, i: number }, b: { c: number, i: number }): (string?, string?)
	if not M.is_end(path, a.c, a.i) or not M.is_end(path, b.c, b.i) then
		return nil, "Select two end points of open paths"
	end
	if a.c == b.c then
		local c = path.contours[a.c]
		if a.i == b.i or #c.pts < 2 then
			return nil, "Select two different end points"
		end
		local first, last = c.pts[1], c.pts[#c.pts]
		if #c.pts > 2 and near(first.x, first.y, last.x, last.y, 1e-6) then
			first.ix, first.iy = last.ix, last.iy
			table.remove(c.pts)
		end
		c.closed = true
		return `{a.c}:1`, nil
	end
	local A, B = path.contours[a.c], path.contours[b.c]
	if a.i == 1 and #A.pts > 1 then
		M.reverse(A)
	end
	if b.i ~= 1 then
		M.reverse(B)
	end
	local tail = A.pts[#A.pts]
	local head = B.pts[1]
	local joined = #A.pts
	local start = 1
	if near(tail.x, tail.y, head.x, head.y, 1e-6) then
		tail.ox, tail.oy = head.ox, head.oy
		start = 2
	else
		joined = #A.pts + 1
	end
	for k = start, #B.pts do
		table.insert(A.pts, B.pts[k])
	end
	table.remove(path.contours, b.c)
	local ac = if b.c < a.c then a.c - 1 else a.c
	return `{ac}:{joined}`, nil
end

-- Cuts the path at point i (the X tool): a closed contour opens there, an
-- open one splits in two. False at an open end (nothing to cut).
function M.cut_at(path: Path, ci: number, i: number): boolean
	local c = path.contours[ci]
	local n = #c.pts
	if n < 2 then
		return false
	end
	if c.closed then
		local pts = {}
		for k = i, n do
			table.insert(pts, c.pts[k])
		end
		for k = 1, i - 1 do
			table.insert(pts, c.pts[k])
		end
		local first = pts[1]
		local tail = cp(first)
		tail.ox, tail.oy = nil, nil
		first.ix, first.iy = nil, nil
		table.insert(pts, tail)
		c.pts = pts
		c.closed = false
		return true
	end
	if i <= 1 or i >= n then
		return false
	end
	local left, right = {}, {}
	for k = 1, i do
		table.insert(left, c.pts[k])
	end
	local dup = cp(c.pts[i])
	dup.ix, dup.iy = nil, nil
	table.insert(right, dup)
	for k = i + 1, n do
		table.insert(right, c.pts[k])
	end
	left[#left].ox, left[#left].oy = nil, nil
	c.pts = left
	table.insert(path.contours, ci + 1, { pts = right, closed = false })
	return true
end

-- Cuts segment k at t (a point goes in there first).
function M.cut_segment(path: Path, ci: number, k: number, t: number): boolean
	local at = M.insert(path, ci, k, t)
	return M.cut_at(path, ci, at)
end

-- Deletes from the path: `sel.handles` ("c:i:in" / "c:i:out") first if any,
-- else `sel.segs` ("c:k"), else `sel.pts` ("c:i"). A closed contour keeps
-- closing over a deleted point; an open one closes the gap; a deleted
-- segment opens a closed contour or splits an open one. Contours left with
-- one point go. What it removed: "handles", "segments", "points" or nil.
function M.delete(path: Path, sel: { pts: { [string]: boolean }?, segs: { [string]: boolean }?, handles: { [string]: boolean }? }): string?
	local handles = sel.handles or {}
	if next(handles) ~= nil then
		for ci, c in path.contours do
			for i, p in c.pts do
				if handles[`{ci}:{i}:in`] then
					p.ix, p.iy = nil, nil
				end
				if handles[`{ci}:{i}:out`] then
					p.ox, p.oy = nil, nil
				end
			end
		end
		return "handles"
	end
	local segs = sel.segs or {}
	if next(segs) ~= nil then
		local out = {}
		for ci, c in path.contours do
			local n = #c.pts
			local cut = {}
			local any = false
			for k = 1, M.seg_count(c) do
				if segs[`{ci}:{k}`] then
					cut[k] = true
					any = true
				end
			end
			if not any then
				table.insert(out, c)
				continue
			end
			-- Walk from just after a cut segment, breaking at every cut.
			local order = {}
			local startk = 1
			if c.closed then
				for k = 1, n do
					if cut[k] then
						startk = k % n + 1
						break
					end
				end
				for s = 0, n - 1 do
					table.insert(order, (startk - 1 + s) % n + 1)
				end
			else
				for k = 1, n do
					table.insert(order, k)
				end
			end
			local run: { Pt } = {}
			local function flush()
				if #run >= 2 then
					table.insert(out, { pts = run, closed = false })
				end
				run = {}
			end
			for idx, k in order do
				local p = cp(c.pts[k])
				if #run == 0 then
					p.ix, p.iy = nil, nil
				end
				table.insert(run, p)
				local last_one = idx == #order
				if cut[k] or last_one then
					p.ox, p.oy = nil, nil
					flush()
				end
			end
		end
		path.contours = out
		return "segments"
	end
	local pts = sel.pts or {}
	if next(pts) == nil then
		return nil
	end
	local out = {}
	for ci, c in path.contours do
		local keep = {}
		for i, p in c.pts do
			if not pts[`{ci}:{i}`] then
				table.insert(keep, p)
			end
		end
		if #keep == #c.pts then
			table.insert(out, c)
		elseif #keep >= 2 then
			if not c.closed then
				keep[1].ix, keep[1].iy = nil, nil
				keep[#keep].ox, keep[#keep].oy = nil, nil
			end
			table.insert(out, { pts = keep, closed = c.closed })
		end
	end
	path.contours = out
	return "points"
end

-- Copies of the selected points' runs (with the segments between selected
-- neighbours) as new contours, moved by dx, dy: their keys.
function M.duplicate(path: Path, set: { [string]: boolean }, dx: number, dy: number): { string }
	local made = {}
	local n0 = #path.contours
	for ci = 1, n0 do
		local c = path.contours[ci]
		local n = #c.pts
		local all = n > 0
		for i = 1, n do
			if not set[`{ci}:{i}`] then
				all = false
				break
			end
		end
		local runs: { { number } } = {}
		if all then
			local r = {}
			for i = 1, n do
				table.insert(r, i)
			end
			table.insert(runs, r)
		else
			-- (start after an unselected point so a closed run isn't cut)
			local start = 1
			if c.closed then
				for i = 1, n do
					if not set[`{ci}:{i}`] then
						start = i % n + 1
						break
					end
				end
			end
			local r = {}
			for s = 0, n - 1 do
				local i = if c.closed then (start - 1 + s) % n + 1 else s + 1
				if set[`{ci}:{i}`] then
					table.insert(r, i)
				elseif #r > 0 then
					table.insert(runs, r)
					r = {}
				end
			end
			if #r > 0 then
				table.insert(runs, r)
			end
		end
		for _, r in runs do
			local pts = {}
			for j, i in r do
				local p = cp(c.pts[i])
				if not all then
					if j == 1 then
						p.ix, p.iy = nil, nil
					end
					if j == #r then
						p.ox, p.oy = nil, nil
					end
				end
				table.insert(pts, p)
			end
			local copy: Contour = { pts = pts, closed = all and c.closed }
			table.insert(path.contours, copy)
			local nc = #path.contours
			local s: { [string]: boolean } = {}
			for j = 1, #pts do
				s[`{nc}:{j}`] = true
				table.insert(made, `{nc}:{j}`)
			end
			M.move_points(path, s, dx, dy)
		end
	end
	return made
end

-- Shapes -----------------------------------------------------------------------------------

local function from_cmds(cmds: { { any } }): Path
	local parts = {}
	for _, k in cmds do
		local op = k[1]
		if op == "Z" then
			table.insert(parts, "Z")
		else
			local nums = {}
			for j = 2, #k do
				table.insert(nums, string.format("%.17g", k[j]))
			end
			table.insert(parts, op .. table.concat(nums, " "))
		end
	end
	return (M.parse(table.concat(parts, " ")))
end

local function arc_cmds(out: { { any } }, x: number, y: number, w: number, h: number, a0: number, sw: number, first: boolean)
	local cx, cy, rx, ry = x + w / 2, y + h / 2, w / 2, h / 2
	local n = math.max(1, math.ceil(math.abs(sw) / 90))
	local step = math.rad(sw / n)
	local t = math.rad(a0)
	local px, py = cx + rx * math.cos(t), cy + ry * math.sin(t)
	table.insert(out, { if first then "M" else "L", px, py })
	local kk = 4 / 3 * math.tan(step / 4)
	for _ = 1, n do
		local t2 = t + step
		local x2, y2 = cx + rx * math.cos(t2), cy + ry * math.sin(t2)
		table.insert(out, { "C", px - kk * rx * math.sin(t), py + kk * ry * math.cos(t), x2 + kk * rx * math.sin(t2), y2 - kk * ry * math.cos(t2), x2, y2 })
		t, px, py = t2, x2, y2
	end
end

-- A shape node's outline in its own w × h box, as tab/draw.luau draws it:
-- a rectangle (or frame) with its corner radii, an ellipse with its start,
-- sweep and inner radius, a regular polygon. nil for other types.
function M.from_shape(node: any, w: number, h: number): Path?
	local t = node.type
	local cmds: { { any } } = {}
	if t == "rectangle" or t == "frame" then
		local r = node.cornerRadius
		local rr = { 0, 0, 0, 0 }
		if type(r) == "number" then
			rr = { r, r, r, r }
		elseif type(r) == "table" then
			rr = { tonumber(r[1]) or 0, tonumber(r[2]) or 0, tonumber(r[3]) or 0, tonumber(r[4]) or 0 }
		end
		local m = math.max(0, math.min(w, h) / 2)
		local tl, tr, br, bl = math.clamp(rr[1], 0, m), math.clamp(rr[2], 0, m), math.clamp(rr[3], 0, m), math.clamp(rr[4], 0, m)
		table.insert(cmds, { "M", tl, 0 })
		table.insert(cmds, { "L", w - tr, 0 })
		if tr > 0 then
			table.insert(cmds, { "C", w - tr + tr * K, 0, w, tr - tr * K, w, tr })
		end
		table.insert(cmds, { "L", w, h - br })
		if br > 0 then
			table.insert(cmds, { "C", w, h - br + br * K, w - br + br * K, h, w - br, h })
		end
		table.insert(cmds, { "L", bl, h })
		if bl > 0 then
			table.insert(cmds, { "C", bl - bl * K, h, 0, h - bl + bl * K, 0, h - bl })
		end
		table.insert(cmds, { "L", 0, tl })
		if tl > 0 then
			table.insert(cmds, { "C", 0, tl - tl * K, tl - tl * K, 0, tl, 0 })
		end
		table.insert(cmds, { "Z" })
	elseif t == "ellipse" then
		local sweep = math.clamp(tonumber(node.sweepAngle) or 360, -360, 360)
		local start = tonumber(node.startAngle) or 0
		local inner = math.clamp(tonumber(node.innerRadius) or 0, 0, 0.999)
		if math.abs(sweep) >= 360 and inner <= 0 then
			arc_cmds(cmds, 0, 0, w, h, 0, 360, true)
		elseif inner > 0 and math.abs(sweep) >= 360 then
			-- (a ring: two contours, the inner one reversed; even-odd or not)
			arc_cmds(cmds, 0, 0, w, h, 0, 360, true)
			table.insert(cmds, { "Z" })
			local ix, iy = w / 2 * (1 - inner), h / 2 * (1 - inner)
			arc_cmds(cmds, ix, iy, w * inner, h * inner, 0, -360, true)
		else
			local a0, sw = -start, -sweep
			if inner > 0 then
				arc_cmds(cmds, 0, 0, w, h, a0, sw, true)
				local ix, iy = w / 2 * (1 - inner), h / 2 * (1 - inner)
				arc_cmds(cmds, ix, iy, w * inner, h * inner, a0 + sw, -sw, false)
			else
				table.insert(cmds, { "M", w / 2, h / 2 })
				arc_cmds(cmds, 0, 0, w, h, a0, sw, false)
			end
		end
		table.insert(cmds, { "Z" })
	elseif t == "polygon" then
		local sides = math.clamp(math.floor(tonumber(node.polygonCount) or 3), 3, 64)
		for i = 0, sides - 1 do
			local a = -math.pi / 2 + i * 2 * math.pi / sides
			table.insert(cmds, { if i == 0 then "M" else "L", w / 2 + w / 2 * math.cos(a), h / 2 + h / 2 * math.sin(a) })
		end
		table.insert(cmds, { "Z" })
	else
		return nil
	end
	return from_cmds(cmds)
end

M.CONVERTIBLE = { rectangle = true, ellipse = true, polygon = true, path = true, icon = true }

-- An icon's drawing (the board item's `icon`: vb, parts) as one path in its
-- box, placed as the board draws it (fitted whole, centred), and its paint:
-- { kind = "stroke", thickness (box units), cap, join } or { kind = "fill" },
-- with the winding. nil and why not when one path can't paint it the same:
-- parts that mix strokes and fills, differ in stroke, or carry tones.
function M.from_icon(ic: any, w: number, h: number): (Path?, any)
	if type(ic) ~= "table" or type(ic.parts) ~= "table" or #ic.parts == 0 then
		return nil, "This icon's drawing isn't loaded yet"
	end
	local vb = if type(ic.vb) == "table" then ic.vb else { x = 0, y = 0, w = 24, h = 24 }
	local vw, vh = tonumber(vb.w) or 0, tonumber(vb.h) or 0
	if vw <= 0 or vh <= 0 or not (w > 0) or not (h > 0) then
		return nil, "This icon has no size"
	end
	local s = math.min(w / vw, h / vh)
	local f = { a = s, b = 0, c = 0, d = s, e = (w - vw * s) / 2 - (tonumber(vb.x) or 0) * s, f = (h - vh * s) / 2 - (tonumber(vb.y) or 0) * s }
	local kind, sw, cap, join = nil, nil, nil, nil
	local evenodd = true
	local out: Path = { contours = {} }
	for _, part in ic.parts do
		if part.op ~= nil then
			return nil, "This icon has several tones"
		end
		local k = if part.sw and part.nofill then "stroke" elseif not part.sw and not part.nofill then "fill" else "both"
		if k == "both" or (kind ~= nil and kind ~= k) then
			return nil, "This icon mixes strokes and fills"
		end
		if k == "stroke" and sw ~= nil and (math.abs(part.sw - sw) > 1e-9 or part.cap ~= cap or part.join ~= join) then
			return nil, "This icon's strokes differ"
		end
		kind, sw, cap, join = k, part.sw, part.cap, part.join
		if part.rule ~= "evenodd" then
			evenodd = false
		end
		local p, err = M.parse(part.d or "")
		if err then
			return nil, "Some of this icon couldn't be read"
		end
		for _, c in M.transform(p, f).contours do
			table.insert(out.contours, c)
		end
	end
	if M.count_points(out) == 0 then
		return nil, "This icon has no points"
	end
	local style: any = { kind = kind, rule = if evenodd and kind == "fill" then "evenodd" else "nonzero" }
	if kind == "stroke" then
		style.thickness = math.floor((sw :: number) * s * 1000 + 0.5) / 1000
		-- (the board draws an icon's strokes round unless it says otherwise)
		style.cap = if cap == "square" then "square" elseif cap == "butt" then nil else "round"
		style.join = if join == "bevel" then "bevel" elseif join == "miter" then nil else "round"
	end
	return out, style
end

-- Fitting the node box ---------------------------------------------------------------------

-- How a path's geometry maps onto its node box: tab/draw.luau stretches the
-- viewBox over the box; a path without one draws at its own coordinates.
function M.view_of(vb: any, w: number, h: number): { number }
	if type(vb) == "table" and #vb == 4 and tonumber(vb[3]) and tonumber(vb[4]) and vb[3] ~= 0 and vb[4] ~= 0 then
		return { vb[1], vb[2], vb[3], vb[4] }
	end
	return { 0, 0, if w > 0 then w else 1, if h > 0 then h else 1 }
end

-- Geometry (viewBox units) → the node's box (0..w, 0..h).
function M.to_box(vb: { number }, w: number, h: number): Affine
	local sx, sy = w / vb[3], h / vb[4]
	return { a = sx, b = 0, c = 0, d = sy, e = -vb[1] * sx, f = -vb[2] * sy }
end

-- What an edit writes. `path` is in the node's current viewBox `vb` over a
-- w × h box (rotation `rot` degrees, flips). Auto: the viewBox becomes the
-- path's tight bounds at the same scale, the box grows or shrinks with it
-- and moves (dx, dy in the parent's units) so nothing moves on the board.
-- Fixed: viewBox and box stay.
-- The layer's own linear map, box → parent, without its flips: from a
-- rotation in degrees (scene.luau: about the top-left, Skia's rotate(-rot))
-- or as given ({a, b, c, d}, column-major as {a, b, c, d, e, f} maps), so
-- a skewed or scaled map, wherever it comes from, keeps the points too.
function M.lin_of(rot: any): { number }
	if type(rot) == "table" then
		local a, b, c, d = tonumber(rot[1] or rot.a), tonumber(rot[2] or rot.b), tonumber(rot[3] or rot.c), tonumber(rot[4] or rot.d)
		if a and b and c and d and a == a and b == b and c == c and d == d and math.abs(a * d - b * c) > 1e-12 then
			return { a, b, c, d }
		end
		return { 1, 0, 0, 1 }
	end
	local r = math.rad(-(tonumber(rot) or 0))
	local cs, sn = math.cos(r), math.sin(r)
	return { cs, sn, -sn, cs }
end

-- `rot`: degrees, or the layer's linear map without flips (M.lin_of).
function M.refit(path: Path, vb: { number }, w: number, h: number, auto: boolean, rot: any, flip_x: boolean?, flip_y: boolean?): any
	local geometry = M.serialize(path)
	if not auto then
		return { geometry = geometry, viewBox = { vb[1], vb[2], vb[3], vb[4] }, width = w, height = h, dx = 0, dy = 0 }
	end
	local tb = M.tight_box(path)
	if not tb then
		return { geometry = geometry, viewBox = { vb[1], vb[2], vb[3], vb[4] }, width = w, height = h, dx = 0, dy = 0, empty = true }
	end
	local sx, sy = w / vb[3], h / vb[4]
	if sx ~= sx or sx == 0 or math.abs(sx) == math.huge then
		sx = 1
	end
	if sy ~= sy or sy == 0 or math.abs(sy) == math.huge then
		sy = 1
	end
	local nw, nh = tb[3] * sx, tb[4] * sy
	local lx, ly = (tb[1] - vb[1]) * sx, (tb[2] - vb[2]) * sy
	if flip_x then
		lx = w - nw - lx
	end
	if flip_y then
		ly = h - nh - ly
	end
	local l = M.lin_of(rot)
	local dx, dy = l[1] * lx + l[3] * ly, l[2] * lx + l[4] * ly
	local function r6(v: number): number
		return math.floor(v * 1e6 + 0.5) / 1e6
	end
	return { geometry = geometry, viewBox = tb, width = r6(nw), height = r6(nh), dx = r6(dx), dy = r6(dy) }
end

-- Whether a node's viewBox follows its geometry (the format's default: a path
-- without a viewBox fits its tight bounds). Fixed when the Lab marked it
-- so (`[KEY].vbFixed`); auto when the file format import kept "no viewBox" for it, or
-- when it has none or it equals the tight bounds.
function M.is_auto(node: any): boolean
	if type(node) ~= "table" then
		return true
	end
	local st = node[SavedNames.KEY]
	if type(st) == "table" and st.vbFixed == true then
		return false
	end
	local vb = node.viewBox
	if type(vb) ~= "table" or #vb ~= 4 then
		return true
	end
	if type(st) == "table" and type(st.keep) == "table" and type(st.keep.viewBox) == "table" then
		local e = st.keep.viewBox
		if type(e.p) == "table" and e.p.viewBox == nil and type(e.w) == "table" then
			local same = true
			for k = 1, 4 do
				if math.abs((tonumber(e.w[k]) or 0) - (tonumber(vb[k]) or 0)) > 1e-6 then
					same = false
				end
			end
			if same then
				return true
			end
		end
	end
	if type(node.geometry) ~= "string" then
		return true
	end
	local tb = M.tight_box((M.parse(node.geometry)))
	if not tb then
		return true
	end
	local tol = 1e-3 * math.max(1, math.abs(tb[3]), math.abs(tb[4]))
	for k = 1, 4 do
		if math.abs(tb[k] - (tonumber(vb[k]) or 0)) > tol then
			return false
		end
	end
	return true
end

return M
