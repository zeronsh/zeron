--!strict
-- (design-lab p08) Shape geometry for polygons and ellipse arcs. The board
-- renderer (tab/draw.luau) and the arc handles (tab/arc_handles_p08.luau)
-- use it. It is pure (no `ui`) and covered by tests/p08_shapes_test.luau.
--
-- Polygons follow version 2.0.2: a regular polygon fills its w x h box, the
-- first vertex is at the top, and `cornerRadius` rounds every vertex with a
-- circular arc. The radius is capped at half the shortest edge.
--
-- Ellipse angles use the file's convention: degrees counter-clockwise from
-- +x, with y pointing up. `innerRadius` is a ratio from 0 to 1 of the outer
-- radius.

local M = {}

export type Cmd = { any }
export type Arc = { start: number, sweep: number, inner: number }

M.MIN_SIDES = 3
M.MAX_SIDES = 64
M.MAX_INNER = 0.99
local EPS = 1e-9

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end
M.finite = finite

function M.clamp_sides(v: any): number
	local n = if finite(v) then math.floor(v + 0.5) else 3
	return math.clamp(n, M.MIN_SIDES, M.MAX_SIDES)
end

-- A polygon's corner radius from a file value: a number, or the first entry
-- of a 4-corner list (the reference editor reads `cornerRadius[0]`).
function M.polygon_radius(v: any): number
	if type(v) == "table" then
		v = v[1]
	end
	return if finite(v) and v > 0 then v else 0
end

function M.vertices(w: number, h: number, sides: number): { { number } }
	local out = {}
	sides = M.clamp_sides(sides)
	for i = 0, sides - 1 do
		local t = -math.pi / 2 + i * 2 * math.pi / sides
		table.insert(out, { w / 2 + w / 2 * math.cos(t), h / 2 + h / 2 * math.sin(t) })
	end
	return out
end

-- Every edge moved out by `g` (in when negative), each corner where its two
-- moved edges meet (a miter), as draw.luau's polygon_cmds did.
function M.offset(pts: { { number } }, g: number): { { number } }
	if g == 0 then
		return pts
	end
	local n = #pts
	local moved = {}
	local function normal(p: { number }, q: { number }): (number, number)
		local dx, dy = q[1] - p[1], q[2] - p[2]
		local len = math.sqrt(dx * dx + dy * dy)
		if len == 0 then
			return 0, 0
		end
		return dy / len, -dx / len
	end
	for i = 1, n do
		local a, b, c = pts[(i - 2) % n + 1], pts[i], pts[i % n + 1]
		local n1x, n1y = normal(a, b)
		local n2x, n2y = normal(b, c)
		local dot = 1 + n1x * n2x + n1y * n2y
		if dot < 1e-6 then
			table.insert(moved, { b[1] + n1x * g, b[2] + n1y * g })
		else
			table.insert(moved, { b[1] + (n1x + n2x) * g / dot, b[2] + (n1y + n2y) * g / dot })
		end
	end
	return moved
end

local function shortest_edge(pts: { { number } }): number
	local n = #pts
	local d = math.huge
	for i = 1, n do
		local p, q = pts[i], pts[i % n + 1]
		d = math.min(d, math.sqrt((q[1] - p[1]) ^ 2 + (q[2] - p[2]) ^ 2))
	end
	return d
end
M.shortest_edge = shortest_edge

-- A circular arc from angle a0 sweeping `sw` radians about (cx, cy), as
-- cubics (at most 90 degrees each) appended to `out`. The start point is
-- already current.
local function arc_to(out: { Cmd }, cx: number, cy: number, r: number, a0: number, sw: number)
	local n = math.max(1, math.ceil(math.abs(sw) / (math.pi / 2) - 1e-9))
	local step = sw / n
	local k = 4 / 3 * math.tan(step / 4)
	local t = a0
	for _ = 1, n do
		local t2 = t + step
		local x1, y1 = cx + r * math.cos(t), cy + r * math.sin(t)
		local x2, y2 = cx + r * math.cos(t2), cy + r * math.sin(t2)
		table.insert(out, { "C", x1 - k * r * math.sin(t), y1 + k * r * math.cos(t), x2 + k * r * math.sin(t2), y2 - k * r * math.cos(t2), x2, y2 })
		t = t2
	end
end

-- The rounded outline of a closed polygon `pts` (the format's $tt): each vertex
-- replaced by a tangent arc of radius min(r, shortest edge / 2).
function M.rounded(pts: { { number } }, r: number): { Cmd }
	local n = #pts
	local out: { Cmd } = {}
	if n < 3 then
		return out
	end
	local d = shortest_edge(pts)
	if r <= 0 or d < EPS then
		for i, q in pts do
			table.insert(out, { if i == 1 then "M" else "L", q[1], q[2] })
		end
		table.insert(out, { "Z" })
		return out
	end
	local f = math.min(r, d / 2)
	local first = true
	for i = 1, n do
		local p, v, q = pts[(i - 2) % n + 1], pts[i], pts[i % n + 1]
		local ax, ay = p[1] - v[1], p[2] - v[2]
		local ox, oy = q[1] - v[1], q[2] - v[2]
		local al, ol = math.sqrt(ax * ax + ay * ay), math.sqrt(ox * ox + oy * oy)
		local function plain()
			table.insert(out, { if first then "M" else "L", v[1], v[2] })
			first = false
		end
		if al < EPS or ol < EPS then
			plain()
			continue
		end
		ax, ay, ox, oy = ax / al, ay / al, ox / ol, oy / ol
		local c = math.acos(math.clamp(ax * ox + ay * oy, -1, 1)) / 2
		if c < 1e-6 or c > math.pi / 2 - 1e-6 then
			plain()
			continue
		end
		local l = f / math.tan(c)
		local dx, dy = v[1] + ax * l, v[2] + ay * l
		local mx, my = v[1] + ox * l, v[2] + oy * l
		local hx, hy = ax + ox, ay + oy
		local hl = math.sqrt(hx * hx + hy * hy)
		hx, hy = hx / hl, hy / hl
		local g = f / math.sin(c)
		local cx, cy = v[1] + hx * g, v[2] + hy * g
		local a0 = math.atan2(dy - cy, dx - cx)
		local sw = math.atan2(my - cy, mx - cx) - a0
		if sw > math.pi then
			sw -= 2 * math.pi
		elseif sw < -math.pi then
			sw += 2 * math.pi
		end
		table.insert(out, { if first then "M" else "L", dx, dy })
		first = false
		arc_to(out, cx, cy, f, a0, sw)
	end
	table.insert(out, { "Z" })
	return out
end

-- A polygon outline in a w x h box: `sides`, corners rounded by `radius`,
-- edges moved by `grow` (a stroke's centre line: out for outside strokes, in
-- for inside ones). The rounding follows the moved edges with radius
-- `radius + grow`, as an offset curve does.
function M.polygon(w: number, h: number, sides: number, radius: number?, grow: number?): { Cmd }
	local g = grow or 0
	local pts = M.offset(M.vertices(w, h, sides), g)
	local r = radius or 0
	if r > 0 then
		-- (capped on the shape itself, then offset with the stroke)
		local cap = shortest_edge(M.vertices(w, h, sides)) / 2
		r = math.max(0, math.min(r, cap) + g)
	end
	return M.rounded(pts, r)
end

-- The same outline as SVG path data (HTML export), two decimals.
function M.svg_d(w: number, h: number, sides: number, radius: number?): string
	local function n(v: number): string
		local r = math.floor(v * 100 + 0.5) / 100
		if r == 0 then
			r = 0 -- (no "-0")
		end
		return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
	end
	local parts = {}
	for _, c in M.polygon(w, h, sides, radius, 0) do
		local s = c[1]
		for i = 2, #c do
			s ..= (if i == 2 then "" else " ") .. n(c[i])
		end
		table.insert(parts, s)
	end
	return table.concat(parts, " ")
end

-- Ellipse arcs -------------------------------------------------------------

local function wrap360(a: number): number
	local r = a % 360
	if r < 0 then
		r += 360
	end
	return r
end
M.wrap360 = wrap360

-- The arc a node draws, from its file keys.
function M.arc_of(node: any): Arc
	local start = if finite(node.startAngle) then node.startAngle else 0
	local sweep = if finite(node.sweepAngle) then node.sweepAngle else 360
	local inner = if finite(node.innerRadius) then node.innerRadius else 0
	return { start = start, sweep = math.clamp(sweep, -360, 360), inner = math.clamp(inner, 0, M.MAX_INNER) }
end

function M.is_full(a: Arc): boolean
	return math.abs(a.sweep) >= 360 - 1e-6
end

-- A point of the ellipse in its w x h box at `deg` (file angle) and radius
-- ratio `ratio` (1 = the outline), in local box coordinates (y down).
function M.arc_point(w: number, h: number, deg: number, ratio: number): (number, number)
	local t = math.rad(deg)
	return w / 2 + ratio * w / 2 * math.cos(t), h / 2 - ratio * h / 2 * math.sin(t)
end

-- The three handles in local coordinates: `sweep` at the arc's end on the
-- outline, `start` at its start halfway into the ring, `ratio` on the inner
-- edge in the middle of the arc (the centre while there is no hole).
function M.arc_handles(w: number, h: number, a: Arc): { [string]: { number } }
	local x1, y1 = M.arc_point(w, h, a.start + a.sweep, 1)
	local mid = a.inner + (1 - a.inner) * 0.5
	local x2, y2 = M.arc_point(w, h, a.start, mid)
	local x3, y3 = M.arc_point(w, h, a.start + a.sweep / 2, a.inner)
	return { sweep = { x1, y1 }, start = { x2, y2 }, ratio = { x3, y3 } }
end

-- A local point as (file angle in [0, 360), radius ratio) of the ellipse.
function M.arc_polar(w: number, h: number, lx: number, ly: number): (number, number)
	local rx, ry = math.max(w / 2, EPS), math.max(h / 2, EPS)
	local u, v = (lx - w / 2) / rx, -(ly - h / 2) / ry
	return wrap360(math.deg(math.atan2(v, u))), math.sqrt(u * u + v * v)
end

local function snap(v: number, step: number): number
	return math.floor(v / step + 0.5) * step
end

-- A handle dragged to local (lx, ly): the new arc. `prev` keeps the sweep
-- continuous so dragging past the start reaches a full turn (or zero)
-- instead of jumping. `fine` snaps angles to 15 degrees and the ratio to 5%.
function M.arc_drag(part: string, prev: Arc, w: number, h: number, lx: number, ly: number, fine: boolean?): Arc
	local deg = M.arc_polar(w, h, lx, ly)
	local out: Arc = { start = prev.start, sweep = prev.sweep, inner = prev.inner }
	if part == "start" then
		out.start = if fine then wrap360(snap(deg, 15)) else wrap360(deg)
	elseif part == "sweep" then
		local d = wrap360(deg - prev.start)
		if fine then
			d = wrap360(snap(d, 15))
		end
		-- the turn nearest the previous sweep, then kept in [0, 360] (so a
		-- full ellipse opens either way, and passing the start stops there)
		local best, gap = d, math.huge
		for _, c in { d - 360, d, d + 360 } do
			local gg = math.abs(c - prev.sweep)
			if gg < gap then
				best, gap = c, gg
			end
		end
		out.sweep = math.clamp(best, 0, 360)
	elseif part == "ratio" then
		-- along the arc's middle ray (the handle's own line)
		local mid = math.rad(prev.start + prev.sweep / 2)
		local rx, ry = math.max(w / 2, EPS), math.max(h / 2, EPS)
		local u, v = (lx - w / 2) / rx, -(ly - h / 2) / ry
		local along = u * math.cos(mid) + v * math.sin(mid)
		local r = math.clamp(if along > 0 then along else 0, 0, M.MAX_INNER)
		out.inner = if fine then math.clamp(snap(r, 0.05), 0, M.MAX_INNER) else r
	end
	return out
end

local function round(v: number, places: number): number
	local k = 10 ^ places
	return math.floor(v * k + 0.5) / k
end

-- The file keys for an arc: defaults cleared ("__null", the edit op's unset).
function M.arc_patch(a: Arc): { [string]: any }
	local start = round(wrap360(a.start), 2)
	local sweep = round(math.clamp(a.sweep, -360, 360), 2)
	local inner = round(math.clamp(a.inner, 0, M.MAX_INNER), 4)
	return {
		startAngle = if start == 0 or start == 360 then "__null" else start,
		sweepAngle = if math.abs(sweep) >= 360 then "__null" else sweep,
		innerRadius = if inner <= 0 then "__null" else inner,
	}
end

return M
