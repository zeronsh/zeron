--!nonstrict
-- A small software rasterizer for compositor pixel tests (lane 10,
-- reports/render.md section 4). Two renderers over one pixel model:
--   R.canvas(w, h): the zgx canvas as tiny-skia draws it (fill, stroke,
--     shadow, clip, restore; plain source-over, nothing else), driven by
--     tab/draw.luau through R.ui (ui.path, ui.linear);
--   R.reference(nodes, w, h, C): the same scene items composited as the format's
--     Skia renderer does, with real layers: blend modes per paint and per
--     shadow, knocked-out drop shadows, inner shadows, layer blur, background
--     blur, opacity groups, frame clips and sibling masks.
-- Pixels are straight-alpha floats. 1 unit = 1 pixel. Coverage is
-- supersampled 4 x 4 with the nonzero rule (or even-odd).
local R = {}

local SS = 4

-- Paths -------------------------------------------------------------------------------

local K = 0.5522847498

local PathMT = {}
PathMT.__index = PathMT

local function new_path()
	return setmetatable({ subs = {}, cur = nil, x = 0, y = 0 }, PathMT)
end

function PathMT:move(x, y)
	self.cur = { { x, y } }
	table.insert(self.subs, self.cur)
	self.x, self.y = x, y
	return self
end
function PathMT:line(x, y)
	if not self.cur then
		self:move(self.x, self.y)
	end
	table.insert(self.cur, { x, y })
	self.x, self.y = x, y
	return self
end
function PathMT:cubic(x1, y1, x2, y2, x, y)
	local x0, y0 = self.x, self.y
	for k = 1, 16 do
		local t = k / 16
		local u = 1 - t
		local px = u * u * u * x0 + 3 * u * u * t * x1 + 3 * u * t * t * x2 + t * t * t * x
		local py = u * u * u * y0 + 3 * u * u * t * y1 + 3 * u * t * t * y2 + t * t * t * y
		self:line(px, py)
	end
	return self
end
function PathMT:quad(x1, y1, x, y)
	local x0, y0 = self.x, self.y
	for k = 1, 12 do
		local t = k / 12
		local u = 1 - t
		self:line(u * u * x0 + 2 * u * t * x1 + t * t * x, u * u * y0 + 2 * u * t * y1 + t * t * y)
	end
	return self
end
function PathMT:close()
	if self.cur and #self.cur > 0 then
		local f = self.cur[1]
		self:line(f[1], f[2])
	end
	self.cur = nil
	return self
end
function PathMT:rect(x, y, w, h, r)
	r = math.min(r or 0, w / 2, h / 2)
	if r <= 0 then
		return self:move(x, y):line(x + w, y):line(x + w, y + h):line(x, y + h):close()
	end
	self:move(x + r, y):line(x + w - r, y)
	self:cubic(x + w - r + r * K, y, x + w, y + r - r * K, x + w, y + r)
	self:line(x + w, y + h - r)
	self:cubic(x + w, y + h - r + r * K, x + w - r + r * K, y + h, x + w - r, y + h)
	self:line(x + r, y + h)
	self:cubic(x + r - r * K, y + h, x, y + h - r + r * K, x, y + h - r)
	self:line(x, y + r)
	self:cubic(x, y + r - r * K, x + r - r * K, y, x + r, y)
	return self:close()
end
function PathMT:ellipse(x, y, w, h)
	local cx, cy, rx, ry = x + w / 2, y + h / 2, w / 2, h / 2
	self:move(cx + rx, cy)
	self:cubic(cx + rx, cy + ry * K, cx + rx * K, cy + ry, cx, cy + ry)
	self:cubic(cx - rx * K, cy + ry, cx - rx, cy + ry * K, cx - rx, cy)
	self:cubic(cx - rx, cy - ry * K, cx - rx * K, cy - ry, cx, cy - ry)
	self:cubic(cx + rx * K, cy - ry, cx + rx, cy - ry * K, cx + rx, cy)
	return self:close()
end
R.new_path = new_path

-- Coverage of a path on a w x h grid, 0..1 per pixel (flat array, row major).
function R.coverage(path, w, h, evenodd)
	local edges = {}
	for _, sub in path.subs do
		local n = #sub
		for k = 1, n do
			local a = sub[k]
			local b = sub[(k % n) + 1]
			if a[2] ~= b[2] then
				table.insert(edges, { a[1], a[2], b[1], b[2] })
			end
		end
	end
	local cov = table.create(w * h, 0)
	for row = 0, h * SS - 1 do
		local sy = (row + 0.5) / SS
		local xs = {}
		for _, e in edges do
			local y0, y1 = e[2], e[4]
			local dir = 1
			if y0 > y1 then
				y0, y1 = y1, y0
				dir = -1
			end
			if sy >= y0 and sy < y1 then
				local t = (sy - e[2]) / (e[4] - e[2])
				table.insert(xs, { e[1] + t * (e[3] - e[1]), dir })
			end
		end
		if #xs > 0 then
			table.sort(xs, function(p, q)
				return p[1] < q[1]
			end)
			local py = math.floor(row / SS)
			local wind = 0
			for k = 1, #xs - 1 do
				wind += xs[k][2]
				local inside = if evenodd then (k % 2 == 1) else wind ~= 0
				if inside then
					-- samples at x = (col*SS + s + 0.5)/SS inside [xs[k], xs[k+1])
					local x0, x1 = xs[k][1], xs[k + 1][1]
					local s0 = math.max(0, math.ceil(x0 * SS - 0.5))
					local s1 = math.min(w * SS - 1, math.ceil(x1 * SS - 0.5) - 1)
					for s = s0, s1 do
						local px = math.floor(s / SS)
						local idx = py * w + px + 1
						cov[idx] += 1 / (SS * SS)
					end
				end
			end
		end
	end
	return cov
end

-- Image operations ------------------------------------------------------------------

function R.gaussian(src, w, h, sigma)
	if sigma <= 0.01 then
		return table.clone(src)
	end
	local rad = math.ceil(sigma * 3)
	local ker, sum = {}, 0
	for k = -rad, rad do
		local v = math.exp(-(k * k) / (2 * sigma * sigma))
		ker[k] = v
		sum += v
	end
	for k = -rad, rad do
		ker[k] /= sum
	end
	local tmp = table.create(w * h, 0)
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local acc = 0
			for k = -rad, rad do
				local xx = x + k
				if xx >= 0 and xx < w then
					acc += src[y * w + xx + 1] * ker[k]
				end
			end
			tmp[y * w + x + 1] = acc
		end
	end
	local out = table.create(w * h, 0)
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local acc = 0
			for k = -rad, rad do
				local yy = y + k
				if yy >= 0 and yy < h then
					acc += tmp[yy * w + x + 1] * ker[k]
				end
			end
			out[y * w + x + 1] = acc
		end
	end
	return out
end

-- Grown (r > 0) or shrunk by a disc of whole pixels.
function R.morph(src, w, h, r)
	local n = math.floor(math.abs(r) + 0.5)
	if n == 0 then
		return src
	end
	local grow = r > 0
	local out = table.create(w * h, 0)
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local v = if grow then 0 else 1
			for dy = -n, n do
				for dx = -n, n do
					if dx * dx + dy * dy <= n * n then
						local xx, yy = x + dx, y + dy
						local s = if xx >= 0 and xx < w and yy >= 0 and yy < h then src[yy * w + xx + 1] else 0
						if grow then
							v = math.max(v, s)
						else
							v = math.min(v, s)
						end
					end
				end
			end
			out[y * w + x + 1] = v
		end
	end
	return out
end

function R.shift(src, w, h, dx, dy)
	local ix, iy = math.floor(dx + 0.5), math.floor(dy + 0.5)
	local out = table.create(w * h, 0)
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local sx, sy = x - ix, y - iy
			if sx >= 0 and sx < w and sy >= 0 and sy < h then
				out[y * w + x + 1] = src[sy * w + sx + 1]
			end
		end
	end
	return out
end

-- Pixels --------------------------------------------------------------------------------

local function parse(hex)
	local h = string.sub(hex, 2)
	if #h == 6 then
		h ..= "ff"
	end
	local function b(i)
		return (tonumber(string.sub(h, i, i + 1), 16) or 0) / 255
	end
	return { r = b(1), g = b(3), b = b(5), a = b(7) }
end
R.parse = parse

local function image(w, h)
	local px = table.create(w * h)
	for k = 1, w * h do
		px[k] = { r = 0, g = 0, b = 0, a = 0 }
	end
	return { w = w, h = h, px = px }
end
R.image = image

local function over(d, s)
	local ao = s.a + d.a * (1 - s.a)
	if ao <= 0 then
		return { r = 0, g = 0, b = 0, a = 0 }
	end
	return {
		r = (s.r * s.a + d.r * d.a * (1 - s.a)) / ao,
		g = (s.g * s.a + d.g * d.a * (1 - s.a)) / ao,
		b = (s.b * s.a + d.b * d.a * (1 - s.a)) / ao,
		a = ao,
	}
end
R.over = over

-- A paint's colour at a pixel centre: a hex string or a fake brush.
local function sample(paint, x, y)
	if type(paint) == "string" then
		return parse(paint)
	end
	if type(paint) == "table" and paint.kind == "pixels" then
		-- (a bitmap drawn at this canvas's scale, placed where it was drawn)
		local img = paint.img
		local px = img.px[math.clamp(math.floor(y), 0, img.h - 1) * img.w + math.clamp(math.floor(x), 0, img.w - 1) + 1]
		return { r = px.r, g = px.g, b = px.b, a = px.a * (paint.op or 1) }
	end
	if type(paint) == "table" and paint.kind == "linear" then
		local dx, dy = paint.x2 - paint.x1, paint.y2 - paint.y1
		local len2 = dx * dx + dy * dy
		local t = if len2 > 0 then ((x - paint.x1) * dx + (y - paint.y1) * dy) / len2 else 0
		t = math.clamp(t, 0, 1)
		local n = #paint.colors
		if n == 1 then
			return parse(paint.colors[1])
		end
		local f = t * (n - 1)
		local k = math.min(n - 2, math.floor(f)) -- (t = 1: the last segment's end)
		local u = f - k
		local a, b = parse(paint.colors[k + 1]), parse(paint.colors[k + 2])
		-- (premultiplied interpolation, as tiny-skia's premultiplied stops)
		local aa = a.a + (b.a - a.a) * u
		if aa <= 0 then
			return { r = 0, g = 0, b = 0, a = 0 }
		end
		return {
			r = (a.r * a.a + (b.r * b.a - a.r * a.a) * u) / aa,
			g = (a.g * a.a + (b.g * b.a - a.g * a.a) * u) / aa,
			b = (a.b * a.a + (b.b * b.a - a.b * a.a) * u) / aa,
			a = aa,
		}
	end
	if type(paint) == "table" and paint.colors then
		return parse(paint.colors[1])
	end
	return { r = 0, g = 0, b = 0, a = 0 }
end
R.sample = sample

-- The fake `ui` draw.luau and tab/fx.luau build paths and brushes with.
R.ui = setmetatable({
	path = new_path,
	linear = function(x1, y1, x2, y2, colors)
		return { kind = "linear", x1 = x1, y1 = y1, x2 = x2, y2 = y2, colors = colors }
	end,
	radial = function(_cx, _cy, _r, colors)
		return { kind = "flat", colors = colors }
	end,
	conic = function(_cx, _cy, colors)
		return { kind = "flat", colors = colors }
	end,
	after = function() end,
}, { __index = function()
	return function()
		return new_path()
	end
end })

-- The zgx canvas ------------------------------------------------------------------------

-- A copy of `src` blurred by a Gaussian of `sigma`, premultiplied.
local function blur_image(src, sigma)
	local w, h = src.w, src.h
	local ch = { r = table.create(w * h, 0), g = table.create(w * h, 0), b = table.create(w * h, 0), a = table.create(w * h, 0) }
	for k, p in src.px do
		ch.r[k], ch.g[k], ch.b[k], ch.a[k] = p.r * p.a, p.g * p.a, p.b * p.a, p.a
	end
	for name, arr in ch do
		ch[name] = R.gaussian(arr, w, h, sigma)
	end
	local out = image(w, h)
	for k = 1, w * h do
		local a = ch.a[k]
		if a > 1e-6 then
			out.px[k] = { r = ch.r[k] / a, g = ch.g[k] / a, b = ch.b[k] / a, a = math.min(1, a) }
		end
	end
	return out
end
R.blur_image = blur_image

-- `features`: a host's `c:features()` (render-native.md): then the canvas
-- draws `c:layer{}` / `c:mask()` / `c:end_layer()` as isolated layers, as the
-- native backends do. `text_marks`: texts draw as small marks in their colour,
-- so their order shows in pixels.
function R.canvas(w, h, features, text_marks)
	local img = image(w, h)
	local masks = {}
	local c = { img = img, ops = {}, texts = 0 }
	local function mask_at(k)
		local m = 1
		for _, mk in masks do
			m *= mk[k]
		end
		return m
	end
	local function paint_cov(cov, paint_at)
		for y = 0, h - 1 do
			for x = 0, w - 1 do
				local k = y * w + x + 1
				local a = cov[k]
				if a > 0 then
					a *= mask_at(k)
					if a > 0 then
						local s = paint_at(x + 0.5, y + 0.5)
						c.img.px[k] = over(c.img.px[k], { r = s.r, g = s.g, b = s.b, a = s.a * a })
					end
				end
			end
		end
	end
	function c:fill(path, paint, rule)
		table.insert(self.ops, "fill")
		local cov = R.coverage(path, w, h, rule == "evenodd")
		paint_cov(cov, function(x, y)
			return sample(paint, x, y)
		end)
	end
	function c:shadow(path, o)
		table.insert(self.ops, "shadow")
		local cov = R.coverage(path, w, h)
		cov = R.morph(cov, w, h, o.spread or 0)
		cov = R.gaussian(cov, w, h, (o.blur or 0) / 2)
		cov = R.shift(cov, w, h, o.x or 0, o.y or 0)
		local col = parse(o.color or "#0000005a")
		paint_cov(cov, function()
			return col
		end)
	end
	function c:clip(path)
		table.insert(self.ops, "clip")
		table.insert(masks, R.coverage(path, w, h))
	end
	function c:restore()
		table.insert(self.ops, "restore")
		assert(#masks > 0, "restore without clip")
		table.remove(masks)
	end
	function c:stroke(path, paint, width)
		table.insert(self.ops, "stroke")
		-- (distance to the outline's segments, sampled at pixel centres)
		local segs = {}
		for _, sub in path.subs do
			for k = 1, #sub - 1 do
				table.insert(segs, { sub[k][1], sub[k][2], sub[k + 1][1], sub[k + 1][2] })
			end
		end
		local cov = table.create(w * h, 0)
		for y = 0, h - 1 do
			for x = 0, w - 1 do
				local best = math.huge
				for sy = 0, SS - 1 do
					for sx = 0, SS - 1 do
						local px, py = x + (sx + 0.5) / SS, y + (sy + 0.5) / SS
						local d = math.huge
						for _, s in segs do
							local ex, ey = s[3] - s[1], s[4] - s[2]
							local l2 = ex * ex + ey * ey
							local t = if l2 > 0 then math.clamp(((px - s[1]) * ex + (py - s[2]) * ey) / l2, 0, 1) else 0
							local qx, qy = s[1] + t * ex - px, s[2] + t * ey - py
							d = math.min(d, qx * qx + qy * qy)
						end
						if d <= (width / 2) ^ 2 then
							cov[y * w + x + 1] += 1 / (SS * SS)
						end
						best = math.min(best, d)
					end
				end
			end
		end
		paint_cov(cov, function(x, y)
			return sample(paint, x, y)
		end)
	end
	function c:line() end
	function c:rect() end
	function c:circle() end
	function c:image() end
	function c:text(s, x, y, opts)
		self.texts += 1
		table.insert(self.ops, "text")
		if text_marks then
			local col = (type(opts) == "table" and opts.color) or "#000000"
			local p = R.ui.path():rect(x, y, 6, 4)
			self:fill(p, col)
			table.remove(self.ops)
		end
	end
	local layers = {}
	if features then
		function c:features()
			return features
		end
		function c:layer(o)
			table.insert(self.ops, "layer")
			o = o or {}
			local fresh = image(w, h)
			if (o.backdrop_blur or 0) > 0 then
				local blurred = blur_image(c.img, o.backdrop_blur / 2)
				local cov = if o.clip then R.coverage(o.clip, w, h) else nil
				for k, p in blurred.px do
					local a = p.a * (if cov then cov[k] else 1)
					fresh.px[k] = { r = p.r, g = p.g, b = p.b, a = a }
				end
			end
			table.insert(layers, { spec = o, img = c.img, masks = masks })
			masks = {}
			c.img = fresh
		end
		function c:mask()
			table.insert(self.ops, "mask")
			local top = assert(layers[#layers], "mask outside a layer")
			assert(not top.content, "one mask per layer")
			assert(#masks == 0, "mask with clips open in the layer")
			top.content = c.img
			c.img = image(w, h)
		end
		function c:end_layer()
			table.insert(self.ops, "end_layer")
			local top = assert(table.remove(layers), "end_layer without a layer")
			assert(#masks == 0, "end_layer with clips open in the layer")
			local content = top.content or c.img
			local mask = if top.content then c.img else nil
			local o = top.spec
			if (o.blur or 0) > 0 then
				content = blur_image(content, o.blur / 2)
			end
			c.img = top.img
			masks = top.masks
			local C = assert(R.C, "R.C: the composite module, for layer blends")
			local mode = C.mode(o.blend)
			local op = o.opacity or 1
			for k, s in content.px do
				local a = s.a * op * (if mask then mask.px[k].a else 1) * mask_at(k)
				if a > 0 then
					c.img.px[k] = C.over(c.img.px[k], { r = s.r, g = s.g, b = s.b, a = a }, mode)
				end
			end
		end
		function c:layer_depth()
			return #layers
		end
	end
	function c:measure_text()
		return 0, 0
	end
	function c:depth()
		return #masks
	end
	return c
end

-- Comparison --------------------------------------------------------------------------------

-- Largest and mean difference of premultiplied channels (0..255 scale).
function R.diff(a, b)
	local worst, sum, n = 0, 0, 0
	local at = 0
	for k = 1, #a.px do
		local p, q = a.px[k], b.px[k]
		for _, ch in { "r", "g", "b" } do
			local d = math.abs(p[ch] * p.a - q[ch] * q.a) * 255
			sum += d
			n += 1
			if d > worst then
				worst = d
				at = k
			end
		end
		local d = math.abs(p.a - q.a) * 255
		sum += d
		n += 1
		if d > worst then
			worst = d
			at = k
		end
	end
	return worst, sum / n, at
end

-- The pixel at x, y as a hex string (tests).
function R.at(img, x, y)
	local p = img.px[y * img.w + x + 1]
	return string.format("#%02x%02x%02x%02x", math.floor(p.r * 255 + 0.5), math.floor(p.g * 255 + 0.5), math.floor(p.b * 255 + 0.5), math.floor(p.a * 255 + 0.5))
end

-- A binary PPM (P6) of the image over white, for evidence.
function R.ppm(img)
	local parts = { `P6\n{img.w} {img.h}\n255\n` }
	for _, p in img.px do
		local function ch(v)
			return string.char(math.clamp(math.floor((v * p.a + (1 - p.a)) * 255 + 0.5), 0, 255))
		end
		table.insert(parts, ch(p.r) .. ch(p.g) .. ch(p.b))
	end
	return table.concat(parts)
end

-- The reference compositor -----------------------------------------------------------

-- the format's Skia renderer on the scene items (only untransformed rects and
-- ellipses with solid or linear paints: the fixtures).
function R.reference(nodes, w, h, C)
	local function shape_cov(it, grow)
		local p = new_path()
		local b = it.box
		local g = grow or 0
		local sh = it.shape
		if sh.k == "ellipse" then
			p:ellipse(b.x - g, b.y - g, b.w + 2 * g, b.h + 2 * g)
		else
			local r = if sh.r then math.max(0, (sh.r[1] or 0) + g) else 0
			p:rect(b.x - g, b.y - g, b.w + 2 * g, b.h + 2 * g, r)
		end
		return R.coverage(p, w, h)
	end
	local function paint_at(p, it, x, y, op)
		if p.k == "solid" then
			local c = parse(p.color)
			c.a *= (p.op or 1) * op
			return c
		end
		-- linear, the format's geometry (as draw.luau's brush)
		local b = it.box
		local c = p.center or {}
		local cx, cy = c.x or 0.5, c.y or 0.5
		local len = (p.size and p.size.h) or 1
		local r = math.rad(p.rot or 0)
		local dx, dy = -math.sin(r), -math.cos(r)
		local x1, y1 = b.x + (cx - dx * len / 2) * b.w, b.y + (cy - dy * len / 2) * b.h
		local x2, y2 = b.x + (cx + dx * len / 2) * b.w, b.y + (cy + dy * len / 2) * b.h
		local ddx, ddy = x2 - x1, y2 - y1
		local t = math.clamp(((x - x1) * ddx + (y - y1) * ddy) / (ddx * ddx + ddy * ddy), 0, 1)
		local stops = C.resample(p.stops, 65)
		local k = math.clamp(math.floor(t * 64 + 0.5), 0, 64)
		local s = parse(stops[k + 1].color)
		s.a *= (p.op or 1) * op
		return s
	end
	local function comp(dst, k, s, mode, cov)
		if cov <= 0 or s.a <= 0 then
			return
		end
		local src = { r = s.r, g = s.g, b = s.b, a = s.a * cov }
		dst.px[k] = C.over(dst.px[k], src, mode)
	end

	local root = image(w, h)

	local function draw_range(dst, first, last, clipcov)
		local i = first
		local maskcov = nil
		while i <= last do
			local it = nodes[i]
			local n = it.n or 0
			if it.hidden then
				i += n + 1
				continue
			end
			if it.mask then
				maskcov = shape_cov(it, 0)
				i += n + 1
				continue
			end
			local clip = clipcov
			if maskcov then
				clip = table.create(w * h, 0)
				for k = 1, w * h do
					clip[k] = (if clipcov then clipcov[k] else 1) * maskcov[k]
				end
			end
			local st = C.stack(it.fx)
			local layered = (it.op or 1) < 1 or st.blur ~= nil
			local target = if layered then image(w, h) else dst
			local cov = if it.shape then shape_cov(it, 0) else nil
			-- (a frame with no paint of its own: its children's silhouettes)
			local sil = cov
			local painted = it.fill and #it.fill > 0
			if it.shape and not painted and n > 0 then
				sil = table.create(w * h, 0)
				for j = i + 1, i + n do
					local o = nodes[j]
					if o.shape and o.fill and #o.fill > 0 then
						local oc = shape_cov(o, 0)
						for k = 1, w * h do
							sil[k] = math.max(sil[k], oc[k])
						end
					end
				end
			end
			local function clipped(k)
				return if clip then clip[k] else 1
			end
			-- background blur: the backdrop under it, blurred, inside it
			if st.bgblur and cov then
				local chans = {}
				for _, ch in { "r", "g", "b", "a" } do
					local plane = table.create(w * h, 0)
					for k = 1, w * h do
						local p = root.px[k]
						plane[k] = if ch == "a" then p.a else p[ch] * p.a
					end
					chans[ch] = R.gaussian(plane, w, h, st.bgblur / 2)
				end
				for k = 1, w * h do
					local a = cov[k] * clipped(k)
					if a > 0 then
						local ba = chans.a[k]
						local blurred = if ba > 0 then { r = chans.r[k] / ba, g = chans.g[k] / ba, b = chans.b[k] / ba, a = ba } else { r = 0, g = 0, b = 0, a = 0 }
						local d = target.px[k]
						-- (replace the backdrop by its blur under the shape)
						local pa = d.a * (1 - a) + blurred.a * a
						if pa > 0 then
							target.px[k] = {
								r = (d.r * d.a * (1 - a) + blurred.r * blurred.a * a) / pa,
								g = (d.g * d.a * (1 - a) + blurred.g * blurred.a * a) / pa,
								b = (d.b * d.a * (1 - a) + blurred.b * blurred.a * a) / pa,
								a = pa,
							}
						end
					end
				end
			end
			-- drop shadows
			if sil and #st.drops > 0 then
				local opaque = C.opaque(it, 1) and not (n > 0 and not painted)
				for _, e in st.drops do
					local col = parse(e.color)
					local sc = R.shift(R.gaussian(R.morph(sil, w, h, e.spread or 0), w, h, (e.blur or 0) / 2), w, h, e.x or 0, e.y or 0)
					for k = 1, w * h do
						local a = sc[k]
						if not opaque then
							a *= 1 - sil[k]
						end
						comp(target, k, col, C.mode(e.blend), a * clipped(k))
					end
				end
			end
			-- fills
			if cov and painted then
				for y = 0, h - 1 do
					for x = 0, w - 1 do
						local k = y * w + x + 1
						local a = cov[k] * clipped(k)
						if a > 0 then
							for _, p in it.fill do
								comp(target, k, paint_at(p, it, x + 0.5, y + 0.5, 1), C.mode(p.blend), a)
							end
						end
					end
				end
			end
			-- inner shadows
			if cov and #st.inners > 0 then
				for _, e in st.inners do
					local col = parse(e.color)
					local inner = R.shift(R.gaussian(R.morph(cov, w, h, -(e.spread or 0)), w, h, (e.blur or 0) / 2), w, h, e.x or 0, e.y or 0)
					for k = 1, w * h do
						comp(target, k, col, C.mode(e.blend), cov[k] * (1 - inner[k]) * clipped(k))
					end
				end
			end
			-- children
			if n > 0 then
				local cc = clip
				if it.clip and cov then
					cc = table.create(w * h, 0)
					for k = 1, w * h do
						cc[k] = cov[k] * clipped(k)
					end
				end
				draw_range(target, i + 1, i + n, cc)
			end
			if layered then
				local layer = target
				if st.blur then
					local chans = {}
					for _, ch in { "r", "g", "b", "a" } do
						local plane = table.create(w * h, 0)
						for k = 1, w * h do
							local p = layer.px[k]
							plane[k] = if ch == "a" then p.a else p[ch] * p.a
						end
						chans[ch] = R.gaussian(plane, w, h, st.blur / 2)
					end
					for k = 1, w * h do
						local ba = chans.a[k]
						layer.px[k] = if ba > 0 then { r = chans.r[k] / ba, g = chans.g[k] / ba, b = chans.b[k] / ba, a = ba } else { r = 0, g = 0, b = 0, a = 0 }
					end
				end
				local op = it.op or 1
				for k = 1, w * h do
					local p = layer.px[k]
					if p.a > 0 then
						dst.px[k] = over(dst.px[k], { r = p.r, g = p.g, b = p.b, a = p.a * op })
					end
				end
			end
			i += n + 1
		end
	end
	draw_range(root, 1, #nodes, nil)
	return root
end

return R
