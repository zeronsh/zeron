--!nonstrict
-- Strokes with a width of their own on each side (the file format `strokeWidth` as
-- { top, right, bottom, left }), as draw.luau draws them.
--
-- Solid: one even-odd ring between the outer and inner edge, placed inside,
-- centred on or outside the box like a uniform stroke, so corners meet
-- without overlapping (no darker corners at partial opacity). Rounded
-- rectangles round both edges. Dashed: each side its own dashed line along
-- the middle of its band, with the stroke's cap. A turned layer draws each
-- side along its own transformed edge.

local M = {}

local function bands(w: { number }, align: string?): ({ number }, { number })
	-- (outer offsets, inner insets) for top, right, bottom, left
	local out, inset = {}, {}
	for i = 1, 4 do
		local x = math.max(w[i] or 0, 0)
		if align == "outside" then
			out[i], inset[i] = x, 0
		elseif align == "center" then
			out[i], inset[i] = x / 2, x / 2
		else
			out[i], inset[i] = 0, x
		end
	end
	return out, inset
end
M.bands = bands

-- The four side segments (x1, y1, x2, y2, width) in the layer's own units,
-- each along the middle of its band and spanning the outer corners.
function M.segments(bw: number, bh: number, w: { number }, align: string?): { { number } }
	local o, n = bands(w, align)
	local t, r, b, l = w[1] or 0, w[2] or 0, w[3] or 0, w[4] or 0
	local yt = (-o[1] + n[1]) / 2
	local xr = bw + (o[2] - n[2]) / 2
	local yb = bh + (o[3] - n[3]) / 2
	local xl = (-o[4] + n[4]) / 2
	local x0, x1 = -o[4], bw + o[2]
	local y0, y1 = -o[1], bh + o[3]
	local out = {}
	if t > 0 then
		table.insert(out, { x0, yt, x1, yt, t })
	end
	if r > 0 then
		table.insert(out, { xr, y0, xr, y1, r })
	end
	if b > 0 then
		table.insert(out, { x1, yb, x0, yb, b })
	end
	if l > 0 then
		table.insert(out, { xl, y1, xl, y0, l })
	end
	return out
end

-- Outer and inner rectangles { x, y, w, h, radius } (inner nil when the
-- widths meet), in the layer's own units.
function M.ring(bw: number, bh: number, w: { number }, align: string?, radius: number?): ({ number }, { number }?)
	local o, n = bands(w, align)
	local r = radius or 0
	local avg_o = (o[1] + o[2] + o[3] + o[4]) / 4
	local avg_n = (n[1] + n[2] + n[3] + n[4]) / 4
	local ow, oh = bw + o[4] + o[2], bh + o[1] + o[3]
	local outer = { -o[4], -o[1], ow, oh, if r > 0 then math.min(r + avg_o, math.min(ow, oh) / 2) else 0 }
	local iw, ih = bw - n[4] - n[2], bh - n[1] - n[3]
	if iw <= 0 or ih <= 0 then
		return outer, nil
	end
	return outer, { n[4], n[1], iw, ih, if r > 0 then math.max(0, math.min(r - avg_n, math.min(iw, ih) / 2)) else 0 }
end

-- Draw stroke `s` (scene: { w, align, dash, cap, join }) of item `it` with
-- paint `paint`, mapped by `m`. `apply(m, x, y)` is draw.luau's.
function M.sides(c: any, it: any, m: any, s: any, paint: any, apply: any)
	local bw, bh = it.box.w, it.box.h
	local w = s.w or { 1, 1, 1, 1 }
	local upright = math.abs(m.b) < 1e-9 and math.abs(m.c) < 1e-9 and math.abs(m.a - 1) < 1e-9 and math.abs(m.d - 1) < 1e-9
	local sh = it.shape
	local radius = 0
	if sh and sh.k == "rect" and sh.r and sh.r[1] == sh.r[2] and sh.r[2] == sh.r[3] and sh.r[3] == sh.r[4] then
		radius = sh.r[1] or 0
	end
	if not s.dash and upright then
		local outer, inner = M.ring(bw, bh, w, s.align, radius)
		local path = ui.path():rect(m.e + outer[1], m.f + outer[2], outer[3], outer[4], outer[5])
		if inner then
			path = path:rect(m.e + inner[1], m.f + inner[2], inner[3], inner[4], inner[5])
		end
		c:fill(path, paint, "evenodd")
		return
	end
	local opts = { cap = if s.dash then (s.cap or "butt") else "butt", dash = s.dash }
	for _, seg in M.segments(bw, bh, w, s.align) do
		local ax, ay = apply(m, seg[1], seg[2])
		local bx, by = apply(m, seg[3], seg[4])
		c:line(ax, ay, bx, by, paint, seg[5], opts)
	end
end

return M
