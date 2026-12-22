--!nonstrict
-- Geometry for vector export (lane 22): an item's outline as absolute path
-- commands in its own space, the same curves tab/draw.luau gives the Canvas
-- ({ "M", x, y }, { "L", x, y }, { "C", ... }, { "Q", ... }, { "Z" }),
-- affine maps, and path data for SVG and PDF. Pure.

local Svg = require("./svg")

local M = {}
local K = 0.5522847498

function M.num(n: number): string
	if n ~= n or n == math.huge or n == -math.huge then
		return "0"
	end
	if math.abs(n - math.floor(n + 0.5)) < 0.0005 then
		return tostring(math.floor(n + 0.5))
	end
	local s = string.format("%.3f", n)
	s = string.gsub(s, "0+$", "")
	s = string.gsub(s, "%.$", "")
	if s == "-0" then
		s = "0"
	end
	return s
end
local num = M.num

-- Affine maps {a, b, c, d, e, f}: x' = a x + c y + e, y' = b x + d y + f.
function M.mul(m: any, n: any): any
	return {
		a = m.a * n.a + m.c * n.b,
		b = m.b * n.a + m.d * n.b,
		c = m.a * n.c + m.c * n.d,
		d = m.b * n.c + m.d * n.d,
		e = m.a * n.e + m.c * n.f + m.e,
		f = m.b * n.e + m.d * n.f + m.f,
	}
end
function M.translate(x: number, y: number): any
	return { a = 1, b = 0, c = 0, d = 1, e = x, f = y }
end
function M.apply(m: any, x: number, y: number): (number, number)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
function M.identity(m: any): boolean
	return m.a == 1 and m.b == 0 and m.c == 0 and m.d == 1
end
-- The item's map from its own space to the document's.
function M.local_map(it: any): any
	local xf = it.xf
	if xf then
		return { a = xf.a, b = xf.b, c = xf.c, d = xf.d, e = xf.e, f = xf.f }
	end
	return M.translate(it.box.x, it.box.y)
end

local function rrect(x: number, y: number, w: number, h: number, r: { number }?): { any }
	local tl, tr, br, bl = 0, 0, 0, 0
	if r then
		local m = math.max(0, math.min(w, h) / 2)
		tl, tr, br, bl = math.min(r[1] or 0, m), math.min(r[2] or 0, m), math.min(r[3] or 0, m), math.min(r[4] or 0, m)
	end
	local out = { { "M", x + tl, y }, { "L", x + w - tr, y } }
	if tr > 0 then
		table.insert(out, { "C", x + w - tr + tr * K, y, x + w, y + tr - tr * K, x + w, y + tr })
	end
	table.insert(out, { "L", x + w, y + h - br })
	if br > 0 then
		table.insert(out, { "C", x + w, y + h - br + br * K, x + w - br + br * K, y + h, x + w - br, y + h })
	end
	table.insert(out, { "L", x + bl, y + h })
	if bl > 0 then
		table.insert(out, { "C", x + bl - bl * K, y + h, x, y + h - bl + bl * K, x, y + h - bl })
	end
	table.insert(out, { "L", x, y + tl })
	if tl > 0 then
		table.insert(out, { "C", x, y + tl - tl * K, x + tl - tl * K, y, x + tl, y })
	end
	table.insert(out, { "Z" })
	return out
end
M.rrect = rrect

local function arc(out: { any }, x: number, y: number, w: number, h: number, a0: number, sw: number, first: boolean)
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

local function ellipse(w: number, h: number, sh: any, inset: number): { any }
	local x, y, ww, hh = inset, inset, w - 2 * inset, h - 2 * inset
	local sweep, start, inner = sh.sweep or 360, sh.start or 0, sh.inner or 0
	local out = {}
	if sweep >= 360 and inner <= 0 then
		arc(out, x, y, ww, hh, 0, 360, true)
		table.insert(out, { "Z" })
		return out
	end
	local a0, sw = -start, -sweep
	if inner > 0 then
		arc(out, x, y, ww, hh, a0, sw, true)
		local ix, iy = x + ww / 2 * (1 - inner), y + hh / 2 * (1 - inner)
		arc(out, ix, iy, ww * inner, hh * inner, a0 + sw, -sw, false)
	else
		table.insert(out, { "M", x + ww / 2, y + hh / 2 })
		arc(out, x, y, ww, hh, a0, sw, false)
	end
	table.insert(out, { "Z" })
	return out
end

local function polygon(w: number, h: number, sides: number, g: number): { any }
	sides = math.max(3, sides)
	local pts = {}
	for i = 0, sides - 1 do
		local t = -math.pi / 2 + i * 2 * math.pi / sides
		table.insert(pts, { w / 2 + w / 2 * math.cos(t), h / 2 + h / 2 * math.sin(t) })
	end
	if g ~= 0 then
		local moved = {}
		for i = 1, sides do
			local a, b, c = pts[(i - 2) % sides + 1], pts[i], pts[i % sides + 1]
			local function normal(p: { number }, q: { number }): (number, number)
				local dx, dy = q[1] - p[1], q[2] - p[2]
				local len = math.sqrt(dx * dx + dy * dy)
				if len == 0 then
					return 0, 0
				end
				return dy / len, -dx / len
			end
			local n1x, n1y = normal(a, b)
			local n2x, n2y = normal(b, c)
			local dot = 1 + n1x * n2x + n1y * n2y
			if dot < 1e-6 then
				table.insert(moved, { b[1] + n1x * g, b[2] + n1y * g })
			else
				table.insert(moved, { b[1] + (n1x + n2x) * g / dot, b[2] + (n1y + n2y) * g / dot })
			end
		end
		pts = moved
	end
	local out = {}
	for i, q in pts do
		table.insert(out, { if i == 1 then "M" else "L", q[1], q[2] })
	end
	table.insert(out, { "Z" })
	return out
end

local parsed: { [string]: { any } } = {}
local parsed_n = 0
function M.parse(d: string): { any }
	local hit = parsed[d]
	if hit then
		return hit
	end
	local ok, segs = pcall(Svg._parse_path, d)
	local out = if ok and type(segs) == "table" then segs else {}
	if parsed_n > 2000 then
		table.clear(parsed)
		parsed_n = 0
	end
	parsed[d] = out
	parsed_n += 1
	return out
end

-- A view box fitted into w × h: stretched, or `meet` and centred.
function M.fit_vb(vb: any?, w: number, h: number, stretch: boolean): any
	if not vb or not vb.w or vb.w == 0 or vb.h == 0 then
		return M.translate(0, 0)
	end
	local sx, sy = w / vb.w, h / vb.h
	if not stretch then
		local s = math.min(sx, sy)
		sx, sy = s, s
	end
	local ox, oy = (w - vb.w * sx) / 2, (h - vb.h * sy) / 2
	return { a = sx, b = 0, c = 0, d = sy, e = ox - vb.x * sx, f = oy - vb.y * sy }
end

function M.map(cmds: { any }, m: any): { any }
	if m.a == 1 and m.b == 0 and m.c == 0 and m.d == 1 and m.e == 0 and m.f == 0 then
		return cmds
	end
	local out = table.create(#cmds)
	for _, k in cmds do
		if k[1] == "Z" then
			table.insert(out, k)
		else
			local t = { k[1] }
			for j = 2, #k, 2 do
				t[j], t[j + 1] = M.apply(m, k[j], k[j + 1])
			end
			table.insert(out, t)
		end
	end
	return out
end

-- The item's outline in its own space, grown by `out` (negative: inset),
-- or nil when it has no shape. `exact` is false for shapes whose grown
-- outline is only the original (paths): strokes then clip instead.
function M.outline(it: any, out: number?): ({ any }?, boolean)
	local sh = it.shape
	if not sh then
		return nil, false
	end
	local g = out or 0
	local w, h = it.box.w, it.box.h
	if sh.k == "rect" then
		local rr = nil
		if sh.r then
			rr = {}
			for i = 1, 4 do
				rr[i] = math.max(0, (sh.r[i] or 0) + g)
			end
		end
		return rrect(-g, -g, w + 2 * g, h + 2 * g, rr), true
	elseif sh.k == "ellipse" then
		-- (a part ring grown isn't an offset of its edge: exact only when whole)
		local whole = (sh.sweep or 360) >= 360 and (sh.inner or 0) <= 0
		return ellipse(w, h, sh, -g), whole or g == 0
	elseif sh.k == "polygon" then
		return polygon(w, h, sh.sides or 3, g), true
	elseif sh.k == "path" then
		return M.map(M.parse(sh.d or ""), M.fit_vb(sh.vb, w, h, true)), g == 0
	end
	return nil, false
end

-- Bounds of commands (control points included: a safe box).
function M.bounds(cmds: { any }): (number, number, number, number)
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, k in cmds do
		for j = 2, #k, 2 do
			x0, x1 = math.min(x0, k[j]), math.max(x1, k[j])
			y0, y1 = math.min(y0, k[j + 1]), math.max(y1, k[j + 1])
		end
	end
	if x0 > x1 then
		return 0, 0, 0, 0
	end
	return x0, y0, x1 - x0, y1 - y0
end

-- The item's upright box in the document (its corners mapped).
function M.box(it: any): (number, number, number, number)
	local m = M.local_map(it)
	local w, h = it.box.w, it.box.h
	local xs, ys = {}, {}
	for _, p in { { 0, 0 }, { w, 0 }, { w, h }, { 0, h } } do
		local x, y = M.apply(m, p[1], p[2])
		table.insert(xs, x)
		table.insert(ys, y)
	end
	local x0, y0 = math.min(table.unpack(xs)), math.min(table.unpack(ys))
	return x0, y0, math.max(table.unpack(xs)) - x0, math.max(table.unpack(ys)) - y0
end

function M.svg_d(cmds: { any }): string
	local out = table.create(#cmds)
	for _, k in cmds do
		local op = k[1]
		if op == "Z" then
			table.insert(out, "Z")
		else
			local parts = { op }
			for j = 2, #k do
				table.insert(parts, num(k[j]))
			end
			table.insert(out, table.concat(parts, " "))
		end
	end
	return table.concat(out, " ")
end

-- PDF path operators (y flipped by the page's own matrix: none here, the
-- caller sets `1 0 0 -1 0 H cm`). Quadratics become cubics.
function M.pdf_path(cmds: { any }): string
	local out = table.create(#cmds)
	local cx, cy = 0, 0
	for _, k in cmds do
		local op = k[1]
		if op == "M" then
			cx, cy = k[2], k[3]
			table.insert(out, `{num(cx)} {num(cy)} m`)
		elseif op == "L" then
			cx, cy = k[2], k[3]
			table.insert(out, `{num(cx)} {num(cy)} l`)
		elseif op == "C" then
			cx, cy = k[6], k[7]
			table.insert(out, `{num(k[2])} {num(k[3])} {num(k[4])} {num(k[5])} {num(cx)} {num(cy)} c`)
		elseif op == "Q" then
			local qx, qy, x, y = k[2], k[3], k[4], k[5]
			local c1x, c1y = cx + 2 / 3 * (qx - cx), cy + 2 / 3 * (qy - cy)
			local c2x, c2y = x + 2 / 3 * (qx - x), y + 2 / 3 * (qy - y)
			cx, cy = x, y
			table.insert(out, `{num(c1x)} {num(c1y)} {num(c2x)} {num(c2y)} {num(x)} {num(y)} c`)
		elseif op == "Z" then
			table.insert(out, "h")
		end
	end
	return table.concat(out, "\n")
end

-- "#RRGGBBAA" (or #RGB, #RRGGBB) to r, g, b in 0..1 and alpha.
function M.rgba(c: string?, op: number?): (number, number, number, number)
	c = c or "#000000FF"
	local hex = string.match(c, "^#(%x+)$") or "000000"
	if #hex == 3 or #hex == 4 then
		hex = string.gsub(hex, "%x", "%0%0")
	end
	local r = tonumber(string.sub(hex, 1, 2), 16) or 0
	local g = tonumber(string.sub(hex, 3, 4), 16) or 0
	local b = tonumber(string.sub(hex, 5, 6), 16) or 0
	local a = if #hex >= 8 then (tonumber(string.sub(hex, 7, 8), 16) or 255) / 255 else 1
	return r / 255, g / 255, b / 255, a * (op or 1)
end

-- Unicode codepoints of a UTF-8 string (invalid bytes as U+FFFD).
function M.codepoints(s: string): { number }
	local out = {}
	local ok = pcall(function()
		for _, cp in utf8.codes(s) do
			table.insert(out, cp)
		end
	end)
	if not ok then
		out = {}
		for i = 1, #s do
			local b = string.byte(s, i)
			table.insert(out, if b < 128 then b else 0xFFFD)
		end
	end
	return out
end

return M
