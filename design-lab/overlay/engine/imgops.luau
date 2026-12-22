--!nonstrict
-- Local image operations (lane 18) on imgcodec pictures ({ w, h, rows }):
--   M.cutout(img, params)        background removal: a soft mask from a
--                                border colour model, flood fill, cleanup,
--                                feather, brush strokes; edges refined at
--                                full resolution and colour-decontaminated
--   M.composite(img, mask, bg)   the subject over a picture or a colour
--   M.trace(img, params)         bitmap to stacked colour paths (SVG)
-- All work is bounded: analysis runs on a grid of at most M.GRID cells a
-- side; full-resolution passes copy untouched runs of a row as substrings.

local C = require("./imgcodec")
local M = {}

local byte, char, sub, rep, concat = string.byte, string.char, string.sub, string.rep, table.concat
local floor, min, max, sqrt, abs = math.floor, math.min, math.max, math.sqrt, math.abs
local pause = C.pause

M.GRID = 512

local function clamp01(v: number): number
	return if v < 0 then 0 elseif v > 1 then 1 else v
end

local function smooth(e0: number, e1: number, x: number): number
	local t = clamp01((x - e0) / (e1 - e0))
	return t * t * (3 - 2 * t)
end

local function num(v: any, lo: number, hi: number, default: number): number
	if type(v) ~= "number" or v ~= v then
		return default
	end
	return min(hi, max(lo, v))
end
M.num = num

-- YCbCr with luma down-weighted (shading on a backdrop matters less than hue)
local function ycc(r: number, g: number, b: number): (number, number, number)
	local y = 0.299 * r + 0.587 * g + 0.114 * b
	return y * 0.6, (b - y) * 0.564, (r - y) * 0.713
end

-- ── analysis grid ────────────────────────────────────────────────────────

function M.grid(img: any, side: number): any
	local w, h = img.w, img.h
	local k = min(1, side / max(w, h))
	local gw, gh = max(1, floor(w * k + 0.5)), max(1, floor(h * k + 0.5))
	local n = gw * gh
	local R, G, B, A = table.create(n, 0), table.create(n, 0), table.create(n, 0), table.create(n, 0)
	local sx, sy = w / gw, h / gh
	local taps = if sx >= 3 then 3 elseif sx >= 2 then 2 else 1
	for gy = 0, gh - 1 do
		local rows = {}
		for t = 0, taps - 1 do
			local yy = min(h - 1, floor((gy + (t + 0.5) / taps) * sy))
			rows[t + 1] = img.rows[yy + 1]
		end
		for gx = 0, gw - 1 do
			local r, g, b, a = 0, 0, 0, 0
			for t = 0, taps - 1 do
				local xx = min(w - 1, floor((gx + (t + 0.5) / taps) * sx))
				for _, row in rows do
					local pr, pg, pb, pa = byte(row, xx * 4 + 1, xx * 4 + 4)
					r += pr * pa
					g += pg * pa
					b += pb * pa
					a += pa
				end
			end
			local i = gy * gw + gx + 1
			if a > 0 then
				R[i], G[i], B[i] = r / a, g / a, b / a
			end
			A[i] = a / (taps * taps)
		end
		if gy % 16 == 0 then
			pause()
		end
	end
	return { w = gw, h = gh, r = R, g = G, b = B, a = A, sx = sx, sy = sy }
end

-- ── background model ─────────────────────────────────────────────────────

local function kmeans(pts: { { number } }, k: number, iters: number): { any }
	if #pts == 0 then
		return {}
	end
	-- farthest-point start
	local cents = { table.clone(pts[1]) }
	local dmin = table.create(#pts, math.huge)
	while #cents < k do
		local last = cents[#cents]
		local best, bi = -1, 1
		for i, p in pts do
			local d = (p[1] - last[1]) ^ 2 + (p[2] - last[2]) ^ 2 + (p[3] - last[3]) ^ 2
			if d < dmin[i] then
				dmin[i] = d
			end
			if dmin[i] > best then
				best, bi = dmin[i], i
			end
		end
		if best <= 1 then
			break
		end
		table.insert(cents, table.clone(pts[bi]))
	end
	local assign = table.create(#pts, 1)
	for _ = 1, iters do
		local sums = {}
		for c = 1, #cents do
			sums[c] = { 0, 0, 0, 0 }
		end
		for i, p in pts do
			local best, bc = math.huge, 1
			for c, q in cents do
				local d = (p[1] - q[1]) ^ 2 + (p[2] - q[2]) ^ 2 + (p[3] - q[3]) ^ 2
				if d < best then
					best, bc = d, c
				end
			end
			assign[i] = bc
			local s = sums[bc]
			s[1] += p[1]
			s[2] += p[2]
			s[3] += p[3]
			s[4] += 1
		end
		for c, s in sums do
			if s[4] > 0 then
				cents[c] = { s[1] / s[4], s[2] / s[4], s[3] / s[4] }
			end
		end
	end
	local out = {}
	for c, q in cents do
		local n, var = 0, 0
		for i, p in pts do
			if assign[i] == c then
				n += 1
				var += (p[1] - q[1]) ^ 2 + (p[2] - q[2]) ^ 2 + (p[3] - q[3]) ^ 2
			end
		end
		if n > 0 then
			table.insert(out, { c = q, n = n, spread = sqrt(var / n) })
		end
	end
	table.sort(out, function(a, b)
		return a.n > b.n
	end)
	return out, assign
end
M.kmeans = kmeans

-- Background colours from the picture's border: { {y,cb,cr, rgb={r,g,b}, tol} },
-- or `transparent = true` when the border is already clear.
function M.background(gr: any, tolerance: number): any
	local gw, gh = gr.w, gr.h
	local pts, rgbs, clear, total = {}, {}, 0, 0
	local ring = max(1, floor(min(gw, gh) / 100))
	local function visit(i: number)
		total += 1
		if gr.a[i] < 40 then
			clear += 1
			return
		end
		local r, g, b = gr.r[i], gr.g[i], gr.b[i]
		local y, cb, cr = ycc(r, g, b)
		table.insert(pts, { y, cb, cr })
		table.insert(rgbs, { r, g, b })
	end
	for t = 0, ring - 1 do
		for x = 0, gw - 1 do
			visit(t * gw + x + 1)
			visit((gh - 1 - t) * gw + x + 1)
		end
		for y = ring, gh - 1 - ring do
			visit(y * gw + t + 1)
			visit(y * gw + gw - 1 - t + 1)
		end
	end
	if total == 0 or clear / total > 0.6 then
		return { transparent = true, models = {} }
	end
	local clusters = kmeans(pts, 4, 8)
	local models = {}
	local opaque = #pts
	for ci, cl in clusters do
		if cl.n / opaque >= 0.1 or ci == 1 then
			local r, g, b, n = 0, 0, 0, 0
			-- the clusters' RGB: the mean of members closest to this centre
			for i, p in pts do
				local best, bc = math.huge, 0
				for cj, other in clusters do
					local d = (p[1] - other.c[1]) ^ 2 + (p[2] - other.c[2]) ^ 2 + (p[3] - other.c[3]) ^ 2
					if d < best then
						best, bc = d, cj
					end
				end
				if bc == ci then
					local q = rgbs[i]
					r += q[1]
					g += q[2]
					b += q[3]
					n += 1
				end
			end
			if n > 0 then
				table.insert(models, {
					y = cl.c[1], cb = cl.c[2], cr = cl.c[3],
					rgb = { r / n, g / n, b / n },
					tol = tolerance + min(cl.spread * 1.5, tolerance),
					share = cl.n / opaque,
				})
			end
		end
	end
	return { transparent = false, models = models, clear = clear / total }
end

-- Distance to the nearest background model in tolerance units, and its index.
local function bgdist(models: { any }, r: number, g: number, b: number): (number, number)
	local y, cb, cr = ycc(r, g, b)
	local best, bi = math.huge, 1
	for i, m in models do
		local d = sqrt((y - m.y) ^ 2 + (cb - m.cb) ^ 2 + (cr - m.cr) ^ 2) / m.tol
		if d < best then
			best, bi = d, i
		end
	end
	return best, bi
end
M.bgdist = bgdist

-- ── masks on the grid ────────────────────────────────────────────────────

local LO, HI = 0.65, 1.35

local function blur(a: { number }, w: number, h: number, r: number): { number }
	if r < 1 then
		return a
	end
	local tmp = table.create(w * h, 0)
	local out = table.create(w * h, 0)
	local span = 2 * r + 1
	for y = 0, h - 1 do
		local base = y * w
		local s = 0
		for k = -r, r do
			s += a[base + min(w - 1, max(0, k)) + 1]
		end
		for x = 0, w - 1 do
			tmp[base + x + 1] = s / span
			s += a[base + min(w - 1, x + r + 1) + 1] - a[base + max(0, x - r) + 1]
		end
	end
	for x = 0, w - 1 do
		local s = 0
		for k = -r, r do
			s += tmp[min(h - 1, max(0, k)) * w + x + 1]
		end
		for y = 0, h - 1 do
			out[y * w + x + 1] = s / span
			s += tmp[min(h - 1, y + r + 1) * w + x + 1] - tmp[max(0, y - r) * w + x + 1]
		end
	end
	return out
end
M.blur = blur

-- 3x3 min (erode) or max (dilate), `times` passes.
local function morph(a: { number }, w: number, h: number, times: number, grow: boolean): { number }
	for _ = 1, times do
		local out = table.create(w * h, 0)
		for y = 0, h - 1 do
			for x = 0, w - 1 do
				local v = a[y * w + x + 1]
				for dy = -1, 1 do
					local yy = y + dy
					if yy >= 0 and yy < h then
						for dx = -1, 1 do
							local xx = x + dx
							if xx >= 0 and xx < w then
								local u = a[yy * w + xx + 1]
								if grow then
									if u > v then v = u end
								elseif u < v then
									v = u
								end
							end
						end
					end
				end
				out[y * w + x + 1] = v
			end
		end
		a = out
		pause()
	end
	return a
end

local function morph_max(a: { number }, w: number, h: number, r: number): { number }
	local tmp, out = table.create(w * h, 0), table.create(w * h, 0)
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local v = 0
			for k = max(0, x - r), min(w - 1, x + r) do
				local u = a[y * w + k + 1]
				if u > v then v = u end
			end
			tmp[y * w + x + 1] = v
		end
	end
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local v = 0
			for k = max(0, y - r), min(h - 1, y + r) do
				local u = tmp[k * w + x + 1]
				if u > v then v = u end
			end
			out[y * w + x + 1] = v
		end
	end
	pause()
	return out
end

-- Connected parts of cells where pred(i); returns label array and sizes.
local function components(w: number, h: number, pred: (number) -> boolean): ({ number }, { number })
	local n = w * h
	local label = table.create(n, 0)
	local sizes = {}
	local queue = table.create(1024)
	local id = 0
	for start = 1, n do
		if label[start] == 0 and pred(start) then
			id += 1
			label[start] = id
			local qh, qt = 1, 1
			queue[1] = start
			local size = 0
			while qh <= qt do
				local i = queue[qh]
				qh += 1
				size += 1
				local x = (i - 1) % w
				local function try(j: number)
					if label[j] == 0 and pred(j) then
						label[j] = id
						qt += 1
						queue[qt] = j
					end
				end
				if x > 0 then try(i - 1) end
				if x < w - 1 then try(i + 1) end
				if i > w then try(i - w) end
				if i <= n - w then try(i + w) end
			end
			sizes[id] = size
		end
	end
	return label, sizes
end
M.components = components

-- ── subject on a busy backdrop ───────────────────────────────────────────
-- When the border has no few colours to model, the subject is told from the
-- backdrop by two colour models learnt in turns (GrabCut-like, on the grid):
-- seeded by the border ring (backdrop) and the middle of the picture
-- (subject), each cell scored by its distance to either, smoothed, kept to
-- the parts that reach the middle, then the models learnt again from the
-- confident cells. Returns the soft alpha.
local function sigmoid(x: number): number
	return 1 / (1 + math.exp(-x))
end

-- (on a grid of at most SUBJECT cells a side; the answer is scaled back up)
local SUBJECT = 256
local subject_at

function M.subject(gr: any): { number }
	local W, H = gr.w, gr.h
	local k = max(1, math.ceil(max(W, H) / SUBJECT))
	if k == 1 then
		return subject_at(gr)
	end
	local gw, gh = math.ceil(W / k), math.ceil(H / k)
	local small = { w = gw, h = gh, r = table.create(gw * gh, 0), g = table.create(gw * gh, 0), b = table.create(gw * gh, 0), a = table.create(gw * gh, 0) }
	for y = 0, gh - 1 do
		for x = 0, gw - 1 do
			local r, g, b, a, wsum, c = 0, 0, 0, 0, 0, 0
			for yy = y * k, min(H - 1, y * k + k - 1) do
				for xx = x * k, min(W - 1, x * k + k - 1) do
					local i = yy * W + xx + 1
					local al = gr.a[i]
					r += gr.r[i] * al
					g += gr.g[i] * al
					b += gr.b[i] * al
					wsum += al
					a += al
					c += 1
				end
			end
			local j = y * gw + x + 1
			if wsum > 0 then
				small.r[j], small.g[j], small.b[j] = r / wsum, g / wsum, b / wsum
			end
			small.a[j] = a / c
		end
	end
	pause()
	local s = subject_at(small)
	local out = table.create(W * H, 0)
	for y = 0, H - 1 do
		local sy = math.clamp((y + 0.5) / k - 0.5, 0, gh - 1)
		local j0 = floor(sy)
		local j1, fy = min(gh - 1, j0 + 1), sy - j0
		for x = 0, W - 1 do
			local sx = math.clamp((x + 0.5) / k - 0.5, 0, gw - 1)
			local i0 = floor(sx)
			local i1, fx = min(gw - 1, i0 + 1), sx - i0
			local top = s[j0 * gw + i0 + 1] * (1 - fx) + s[j0 * gw + i1 + 1] * fx
			local bot = s[j1 * gw + i0 + 1] * (1 - fx) + s[j1 * gw + i1 + 1] * fx
			-- (scaled up, the edge is steepened back to about a cell)
			local t = math.clamp((top * (1 - fy) + bot * fy - 0.3) / 0.4, 0, 1)
			out[y * W + x + 1] = t * t * (3 - 2 * t)
		end
	end
	return out
end

subject_at = function(gr: any): { number }
	local gw, gh = gr.w, gr.h
	local n = gw * gh
	local Y, U, V = table.create(n, 0), table.create(n, 0), table.create(n, 0)
	for i = 1, n do
		Y[i], U[i], V[i] = ycc(gr.r[i], gr.g[i], gr.b[i])
	end
	local ring = max(2, floor(min(gw, gh) * 0.04))
	local cx, cy, rx, ry = gw / 2, gh * 0.55, gw * 0.3, gh * 0.36
	-- elliptical distance from the middle: 0 there, 1 on the seed ellipse
	local E = table.create(n, 0)
	for i = 1, n do
		local x, y = (i - 1) % gw, (i - 1) // gw
		E[i] = sqrt(((x + 0.5 - cx) / rx) ^ 2 + ((y + 0.5 - cy) / ry) ^ 2)
	end
	local function sample(pred: (number) -> boolean, cap: number): { { number } }
		local m = 0
		for i = 1, n do
			if pred(i) then
				m += 1
			end
		end
		local step, c, pts = max(1, m // cap), 0, {}
		for i = 1, n do
			if pred(i) then
				c += 1
				if c % step == 0 then
					pts[#pts + 1] = { Y[i], U[i], V[i] }
				end
			end
		end
		return pts
	end
	-- a colour's cost under a mixture of round Gaussians (the clusters):
	-- the best cluster's negative log likelihood, its share counted
	local function mixture(cl: { any }): { any }
		local total = 0
		for _, c in cl do
			total += c.n
		end
		local out = {}
		for _, c in cl do
			local sd = c.spread / 1.732 + 3
			table.insert(out, { q = c.c, k = 1 / (2 * sd * sd), base = 3 * math.log(sd) - math.log(c.n / total) })
		end
		return out
	end
	local function near(cl: { any }, i: number): number
		local y, u, v = Y[i], U[i], V[i]
		local best = math.huge
		for _, c in cl do
			local q = c.q
			local d = ((y - q[1]) ^ 2 + (u - q[2]) ^ 2 + (v - q[3]) ^ 2) * c.k + c.base
			if d < best then
				best = d
			end
		end
		return best
	end
	local opaque = function(i: number): boolean
		return gr.a[i] >= 40
	end
	-- (GrabCut's start: outside a middle box that runs to the bottom edge is
	-- backdrop; inside it is undecided)
	local x0, x1, y0 = floor(gw * 0.14), gw - floor(gw * 0.14), floor(gh * 0.07)
	local function outside(i: number): boolean
		local x, y = (i - 1) % gw, (i - 1) // gw
		return x < x0 or x >= x1 or y < y0
	end
	local bc = kmeans(sample(function(i)
		local x, y = (i - 1) % gw, (i - 1) // gw
		return opaque(i) and (outside(i) or x < ring or y < ring or x >= gw - ring or y >= gh - ring)
	end, 5000), 10, 6)
	bc = mixture(bc)
	pause()
	-- subject seeds: middle cells least like the border
	local db0 = table.create(n, 0)
	local mids = {}
	for i = 1, n do
		db0[i] = near(bc, i)
		if not outside(i) and opaque(i) then
			mids[#mids + 1] = db0[i]
		end
	end
	table.sort(mids)
	local cut = mids[math.max(1, math.floor(#mids * 0.6))] or 0
	local lab = table.create(n, -1)
	for i = 1, n do
		if outside(i) then
			lab[i] = 0
		elseif opaque(i) and E[i] < 0.4 then
			-- (the middle of the picture, and what is least like the border)
			lab[i] = 1
		end
	end
	pause()
	local r = max(1, floor(min(gw, gh) / 120))
	local p = table.create(n, 0)
	local keep = table.create(n, 1)
	for round = 1, 6 do
		local fc = mixture(kmeans(sample(function(i)
			return lab[i] == 1
		end, 4000), 6, 6))
		if round > 1 then
			bc = mixture(kmeans(sample(function(i)
				return lab[i] == 0 and opaque(i)
			end, 5000), 10, 6))
		end
		if #fc == 0 or #bc == 0 then
			break
		end
		pause()
		for i = 1, n do
			if not opaque(i) then
				p[i] = 0
			else
				-- colour evidence, and a mild pull towards the middle
				-- (a colour neither model explains leans to the backdrop)
				local prior = if outside(i) then -1.5 else 0.6 * (1 - math.min(E[i], 2)) - 0.35
				p[i] = sigmoid(math.clamp(near(bc, i) - near(fc, i), -8, 8) * 0.7 + prior)
			end
		end
		pause()
		local raw = p
		p = blur(blur(p, gw, gh, r), gw, gh, r)
		-- the parts that reach the middle, and the holes inside them
		local label, sizes = components(gw, gh, function(i)
			return p[i] >= 0.5
		end)
		local core = {}
		for i = 1, n do
			local l = label[i]
			if l > 0 and E[i] < 0.5 then
				core[l] = true
			end
		end
		local biggest = 0
		for l in core do
			biggest = max(biggest, sizes[l])
		end
		for i = 1, n do
			local l = label[i]
			keep[i] = if l > 0 and core[l] and sizes[l] >= biggest * 0.05 then 1 else 0
		end
		local hl, hs = components(gw, gh, function(i)
			return keep[i] == 0
		end)
		local touch = {}
		for x = 0, gw - 1 do
			touch[hl[x + 1]] = true
			touch[hl[(gh - 1) * gw + x + 1]] = true
		end
		for y = 0, gh - 1 do
			touch[hl[y * gw + 1]] = true
			touch[hl[y * gw + gw]] = true
		end
		for i = 1, n do
			local l = hl[i]
			if l > 0 and not touch[l] and hs[l] < n * 0.02 then
				keep[i] = 1
			end
		end
		pause()
		-- learn again from the confident cells
		local fg = morph(keep, gw, gh, 2, false)
		local bgk = morph(keep, gw, gh, 2, true)
		for i = 1, n do
			-- (the subject is learnt again only from cells it clearly owns)
			lab[i] = if fg[i] >= 1 and raw[i] > 0.7 then 1 elseif bgk[i] <= 0 or raw[i] < 0.2 then 0 else -1
		end
	end
	-- the kept parts, softened over about a cell at their edges
	return blur(keep, gw, gh, 1)
end

-- Distance from point to segment.
local function segdist(px: number, py: number, ax: number, ay: number, bx: number, by: number): number
	local dx, dy = bx - ax, by - ay
	local L = dx * dx + dy * dy
	local t = if L > 0 then clamp01(((px - ax) * dx + (py - ay) * dy) / L) else 0
	local qx, qy = ax + t * dx - px, ay + t * dy - py
	return sqrt(qx * qx + qy * qy)
end

-- Paints strokes on the grid: keep/erase coverage; returns (keep, erase) arrays or nil.
-- stroke = { mode = "keep"|"erase", r = radius in source px, pts = {x1,y1,x2,y2,...} in 0..1 }
function M.strokes(list: any, gw: number, gh: number, sw: number, sh: number): ({ number }?, { number }?)
	if type(list) ~= "table" or #list == 0 then
		return nil, nil
	end
	local keep, erase = table.create(gw * gh, 0), table.create(gw * gh, 0)
	local count = 0
	for _, s in list do
		if type(s) ~= "table" or type(s.pts) ~= "table" or #s.pts < 2 then
			continue
		end
		local into = if s.mode == "erase" then erase else keep
		local other = if s.mode == "erase" then keep else erase
		local rg = num(s.r, 1, 400, 24) * gw / sw
		local pts = s.pts
		local npts = #pts // 2
		for k = 1, max(1, npts - 1) do
			count += 1
			if count > 20000 then
				break
			end
			local ax, ay = num(pts[k * 2 - 1], -1, 2, 0) * gw, num(pts[k * 2], -1, 2, 0) * gh
			local bx, by = ax, ay
			if k < npts then
				bx, by = num(pts[k * 2 + 1], -1, 2, 0) * gw, num(pts[k * 2 + 2], -1, 2, 0) * gh
			end
			local x0, x1 = max(0, floor(min(ax, bx) - rg - 1)), min(gw - 1, floor(max(ax, bx) + rg + 1))
			local y0, y1 = max(0, floor(min(ay, by) - rg - 1)), min(gh - 1, floor(max(ay, by) + rg + 1))
			for y = y0, y1 do
				for x = x0, x1 do
					local d = segdist(x + 0.5, y + 0.5, ax, ay, bx, by)
					local cov = clamp01(rg + 0.5 - d)
					if cov > 0 then
						local i = y * gw + x + 1
						if cov > into[i] then
							into[i] = cov
						end
						-- (a later stroke wins over an earlier opposite one)
						other[i] = min(other[i], 1 - cov)
					end
				end
			end
		end
	end
	return keep, erase
end

-- The cutout mask on the grid: { a = alpha 0..1, lock = 0..1, models, ... }
-- params: tolerance 1..100 (25), contiguous (true), feather px 0..40 (1),
-- edge px -10..10 (0), cleanup % 0..5 (0.15), strokes.
-- `gr` is a grid made elsewhere (the native `zeron.image` grid); `img` then
-- only gives the picture's size.
function M.mask(img: any, params: any, gr: any?): any
	params = params or {}
	gr = gr or M.grid(img, M.GRID)
	local gw, gh = gr.w, gr.h
	local n = gw * gh
	local tolerance = 6 + num(params.tolerance, 1, 100, 25) * 1.6
	local bg = M.background(gr, tolerance)
	local a = table.create(n, 1)
	local fgd = nil
	local models = bg.models
	local warnings = {}
	local busy = false
	local dist = table.create(n, 0)
	if bg.transparent then
		-- (its own alpha is kept by the full-resolution pass; brushes still apply)
		table.insert(warnings, "The picture's background is already transparent")
	else
		for i = 1, n do
			dist[i] = bgdist(models, gr.r[i], gr.g[i], gr.b[i])
			if gr.a[i] < 40 then
				dist[i] = 0
			end
		end
		pause()
		-- how much of the border the backdrop colours explain: a busy one
		-- (foliage, a street, bokeh) needs the subject model instead
		local seen, fits = 0, 0
		for x = 0, gw - 1 do
			for _, i in { x + 1, (gh - 1) * gw + x + 1 } do
				if gr.a[i] >= 40 then
					seen += 1
					if dist[i] < 1 then
						fits += 1
					end
				end
			end
		end
		for y = 1, gh - 2 do
			for _, i in { y * gw + 1, y * gw + gw } do
				if gr.a[i] >= 40 then
					seen += 1
					if dist[i] < 1 then
						fits += 1
					end
				end
			end
		end
		busy = if params.subject ~= nil then params.subject == true else (seen > 0 and fits / seen < 0.7)
	end
	if busy then
		a = M.subject(gr)
		table.insert(warnings, "The backdrop is busy: check the edges, and brush where needed")
	elseif not bg.transparent then
		local reached
		-- local foreground contrast: the largest distance nearby, for unmixing edges
		fgd = morph_max(dist, gw, gh, 2)
		if params.contiguous == false then
			reached = nil
		else
			reached = table.create(n, false)
			local queue = table.create(4096)
			local qt = 0
			local function seed(i: number)
				if not reached[i] and dist[i] < HI then
					reached[i] = true
					qt += 1
					queue[qt] = i
				end
			end
			for x = 0, gw - 1 do
				seed(x + 1)
				seed((gh - 1) * gw + x + 1)
			end
			for y = 0, gh - 1 do
				seed(y * gw + 1)
				seed(y * gw + gw)
			end
			local qh = 1
			while qh <= qt do
				local i = queue[qh]
				qh += 1
				local x = (i - 1) % gw
				if x > 0 then seed(i - 1) end
				if x < gw - 1 then seed(i + 1) end
				if i > gw then seed(i - gw) end
				if i <= n - gw then seed(i + gw) end
			end
		end
		for i = 1, n do
			if reached == nil or reached[i] then
				a[i] = smooth(LO, HI, dist[i])
			else
				a[i] = 1
			end
		end
		pause()
		-- speckles: foreground parts smaller than cleanup% of the picture
		local cleanup = num(params.cleanup, 0, 5, 0.15) / 100
		if cleanup > 0 then
			local label, sizes = components(gw, gh, function(i)
				return a[i] >= 0.5
			end)
			local minsize = max(2, n * cleanup)
			for i = 1, n do
				local l = label[i]
				if l > 0 and sizes[l] < minsize then
					a[i] = 0
				end
			end
			-- and pinholes of background inside the subject
			local hl, hs = components(gw, gh, function(i)
				return a[i] < 0.5
			end)
			local touch = {}
			for x = 0, gw - 1 do
				touch[hl[x + 1]] = true
				touch[hl[(gh - 1) * gw + x + 1]] = true
			end
			for y = 0, gh - 1 do
				touch[hl[y * gw + 1]] = true
				touch[hl[y * gw + gw]] = true
			end
			for i = 1, n do
				local l = hl[i]
				if l > 0 and not touch[l] and hs[l] < minsize * 0.25 then
					a[i] = 1
				end
			end
			pause()
		end
	end
	if not busy and not bg.transparent and params.subject == nil then
		-- the colour model kept (almost) nothing: the backdrop shares the
		-- subject's colours, so try the subject model
		local kept = 0
		for i = 1, n do
			kept += a[i]
		end
		if kept / n < 0.02 then
			busy = true
			fgd = nil
			a = M.subject(gr)
			table.insert(warnings, "The backdrop is busy: check the edges, and brush where needed")
		end
	end
	local scale = img.w / gw
	local edge = num(params.edge, -10, 10, 0)
	local steps = floor(abs(edge) / scale + 0.5)
	if steps > 0 and not bg.transparent then
		a = morph(a, gw, gh, min(steps, 8), edge > 0)
	end
	local feather = num(params.feather, 0, 40, 1)
	local r = floor(feather / scale + 0.5)
	if r > 0 and not bg.transparent then
		a = blur(a, gw, gh, min(r, 24))
	end
	-- the edge band: cells whose 3x3 neighbourhood is not all one answer
	local band = table.create(n, 0)
	if not bg.transparent then
		local hi_a, lo_a = morph(a, gw, gh, 1, true), morph(a, gw, gh, 1, false)
		for i = 1, n do
			if hi_a[i] - lo_a[i] > 0.03 or (a[i] > 0.015 and a[i] < 0.985) then
				band[i] = 1
			end
		end
	end
	local keep, erase = M.strokes(params.strokes, gw, gh, img.w, img.h)
	local lock = nil
	if keep then
		lock = table.create(n, 0)
		for i = 1, n do
			local k, e = keep[i], 1 - erase[i]
			local v = a[i]
			if k > 0 then
				v = max(v, k)
			end
			if e < 1 then
				v = min(v, e)
			end
			a[i] = v
			lock[i] = max(k, 1 - e)
		end
	end
	local fg = 0
	for i = 1, n do
		fg += a[i]
	end
	return {
		w = gw, h = gh, a = a, lock = lock, models = models, band = band, fgd = fgd,
		transparent = bg.transparent, coverage = fg / n, warnings = warnings,
		refine = params.refine ~= false and not bg.transparent and not busy,
		decontaminate = params.decontaminate ~= false and not bg.transparent and not busy,
		busy = busy,
		sw = img.w, sh = img.h,
	}
end

-- ── full resolution ──────────────────────────────────────────────────────

-- Per output row: calls emit(y, row) with RGBA bytes for (img, mask).
-- `mode` "cut" (alpha) or "over" with bg rows (opaque result).
local function pass(img: any, mask: any, over: any?): { string }
	local w, h, rows = img.w, img.h, img.rows
	local gw, gh, A, lock = mask.w, mask.h, mask.a, mask.lock
	local BAND, FGD = mask.band, mask.fgd
	local models, refine, decon = mask.models, mask.refine, mask.decontaminate
	local kx, ky = gw / w, gh / h
	-- column interpolation
	local ix, wx = table.create(w, 0), table.create(w, 0)
	for x = 0, w - 1 do
		local gx = (x + 0.5) * kx - 0.5
		local i0 = floor(gx)
		local t = gx - i0
		if i0 < 0 then
			i0, t = 0, 0
		elseif i0 >= gw - 1 then
			i0, t = max(0, gw - 2), if gw > 1 then 1 else 0
		end
		ix[x + 1], wx[x + 1] = i0, t
	end
	local arow = table.create(gw, 0)
	local lrow = if lock then table.create(gw, 0) else nil
	local brow, frow = table.create(gw, 0), table.create(gw, 1)
	local out = table.create(h)
	local t = table.create(w * 4, 0)
	local single = gw == 1
	for y = 0, h - 1 do
		local gy = (y + 0.5) * ky - 0.5
		local j0 = floor(gy)
		local ty = gy - j0
		if j0 < 0 then
			j0, ty = 0, 0
		elseif j0 >= gh - 1 then
			j0, ty = max(0, gh - 2), if gh > 1 then 1 else 0
		end
		local j1 = min(gh - 1, j0 + 1)
		for gx = 1, gw do
			arow[gx] = A[j0 * gw + gx] * (1 - ty) + A[j1 * gw + gx] * ty
			if lrow then
				lrow[gx] = lock[j0 * gw + gx] * (1 - ty) + lock[j1 * gw + gx] * ty
			end
			if refine then
				brow[gx] = max(BAND[j0 * gw + gx], BAND[j1 * gw + gx])
				frow[gx] = FGD[j0 * gw + gx] * (1 - ty) + FGD[j1 * gw + gx] * ty
			end
		end
		local row = rows[y + 1]
		local bgrow = if over then over.rows[y + 1] else nil
		local parts = {}
		local run_kind, run_start = nil, 0 -- "copy" (source) or "clear" or "bg"
		local pn = 0 -- computed pixels pending (bytes in t)
		local function flush_px()
			if pn > 0 then
				parts[#parts + 1] = C.str(t, 1, pn)
				pn = 0
			end
		end
		local function end_run(x: number)
			if run_kind then
				local s0, s1 = run_start * 4 + 1, x * 4
				if run_kind == "copy" then
					parts[#parts + 1] = sub(row, s0, s1)
				elseif run_kind == "bg" then
					parts[#parts + 1] = sub(bgrow, s0, s1)
				else
					parts[#parts + 1] = rep("\0", s1 - s0 + 1)
				end
				run_kind = nil
			end
		end
		for x = 0, w - 1 do
			local i0, f = ix[x + 1], wx[x + 1]
			local ag = if single then arow[1] else arow[i0 + 1] * (1 - f) + arow[i0 + 2] * f
			local lk = if lrow then (if single then lrow[1] else lrow[i0 + 1] * (1 - f) + lrow[i0 + 2] * f) else 0
			local kind = nil
			local inband = refine and lk < 0.99 and (brow[i0 + 1] > 0 or (not single and brow[i0 + 2] > 0))
			if ag >= 0.985 and not inband then
				kind = if over then "src_over" else "copy"
			elseif ag <= 0.015 and not inband then
				kind = if over then "bg" else "clear"
			end
			if kind == "copy" or kind == "clear" or kind == "bg" then
				if run_kind ~= kind then
					flush_px()
					end_run(x)
					run_kind, run_start = kind, x
				end
				continue
			end
			end_run(x)
			local r, g, b, sa = byte(row, x * 4 + 1, x * 4 + 4)
			local a = ag
			if kind == nil and inband then
				-- unmix: this pixel's distance from the backdrop against the
				-- distance of the foreground next to it
				local d = bgdist(models, r, g, b)
				local fd = if single then frow[1] else frow[i0 + 1] * (1 - f) + frow[i0 + 2] * f
				local ar = clamp01((d - 0.35) / max(fd - 0.35, 0.65))
				if ag <= 0.015 then
					ar = min(ar, smooth(LO, HI, d))
				end
				a = ar * (1 - lk) + ag * lk
			end
			if kind == "src_over" then
				a = 1
			end
			local alpha = a * sa / 255
			if decon and alpha > 0.004 and alpha < 0.996 and a < 0.996 then
				local _, bi = bgdist(models, r, g, b)
				local B = models[bi].rgb
				local aa = max(a, 0.15)
				r = (r - (1 - aa) * B[1]) / aa
				g = (g - (1 - aa) * B[2]) / aa
				b = (b - (1 - aa) * B[3]) / aa
				r = if r < 0 then 0 elseif r > 255 then 255 else r
				g = if g < 0 then 0 elseif g > 255 then 255 else g
				b = if b < 0 then 0 elseif b > 255 then 255 else b
			end
			if bgrow then
				local br, bgc, bb = byte(bgrow, x * 4 + 1, x * 4 + 3)
				t[pn + 1] = floor(r * alpha + br * (1 - alpha) + 0.5)
				t[pn + 2] = floor(g * alpha + bgc * (1 - alpha) + 0.5)
				t[pn + 3] = floor(b * alpha + bb * (1 - alpha) + 0.5)
				t[pn + 4] = 255
			else
				local a8 = floor(alpha * 255 + 0.5)
				if a8 == 0 then
					t[pn + 1], t[pn + 2], t[pn + 3], t[pn + 4] = 0, 0, 0, 0
				else
					t[pn + 1], t[pn + 2], t[pn + 3], t[pn + 4] = floor(r + 0.5), floor(g + 0.5), floor(b + 0.5), a8
				end
			end
			pn += 4
		end
		flush_px()
		end_run(w)
		out[y + 1] = concat(parts)
		if y % 8 == 0 then
			pause()
		end
	end
	return out
end

-- What the native pass needs of a mask (plain data).
function M.wire(mask: any): any
	local models = {}
	for i, m in mask.models do
		models[i] = { y = m.y, cb = m.cb, cr = m.cr, rgb = m.rgb, tol = m.tol }
	end
	return { w = mask.w, h = mask.h, a = mask.a, lock = mask.lock, band = mask.band, fgd = mask.fgd,
		models = models, refine = mask.refine, decontaminate = mask.decontaminate }
end

M.pass = pass

function M.cutout(img: any, params: any): (any, any)
	local mask = M.mask(img, params)
	local rows = pass(img, mask, nil)
	local out = { w = img.w, h = img.h, rows = rows, scale = img.scale }
	return out, mask
end

-- A picture resized to cover w x h (centred crop), bilinear.
function M.cover(src: any, w: number, h: number): any
	local k = max(w / src.w, h / src.h)
	local ox, oy = (src.w * k - w) / 2, (src.h * k - h) / 2
	local ix, wx = table.create(w, 0), table.create(w, 0)
	for x = 0, w - 1 do
		local sx = (x + 0.5 + ox) / k - 0.5
		local i0 = max(0, min(src.w - 1, floor(sx)))
		ix[x + 1], wx[x + 1] = i0, clamp01(sx - i0)
	end
	local rows = table.create(h)
	local t = table.create(w * 4, 0)
	for y = 0, h - 1 do
		local sy = (y + 0.5 + oy) / k - 0.5
		local j0 = max(0, min(src.h - 1, floor(sy)))
		local j1 = min(src.h - 1, j0 + 1)
		local fy = clamp01(sy - j0)
		local r0, r1 = src.rows[j0 + 1], src.rows[j1 + 1]
		for x = 0, w - 1 do
			local i0, fx = ix[x + 1], wx[x + 1]
			local i1 = min(src.w - 1, i0 + 1)
			local a1, a2, a3, a4 = byte(r0, i0 * 4 + 1, i0 * 4 + 4)
			local b1, b2, b3, b4 = byte(r0, i1 * 4 + 1, i1 * 4 + 4)
			local c1, c2, c3, c4 = byte(r1, i0 * 4 + 1, i0 * 4 + 4)
			local d1, d2, d3, d4 = byte(r1, i1 * 4 + 1, i1 * 4 + 4)
			local o = x * 4
			local u, v = 1 - fx, 1 - fy
			t[o + 1] = floor((a1 * u + b1 * fx) * v + (c1 * u + d1 * fx) * fy + 0.5)
			t[o + 2] = floor((a2 * u + b2 * fx) * v + (c2 * u + d2 * fx) * fy + 0.5)
			t[o + 3] = floor((a3 * u + b3 * fx) * v + (c3 * u + d3 * fx) * fy + 0.5)
			t[o + 4] = floor((a4 * u + b4 * fx) * v + (c4 * u + d4 * fx) * fy + 0.5)
		end
		rows[y + 1] = C.str(t, 1, w * 4)
		if y % 16 == 0 then
			pause()
		end
	end
	return { w = w, h = h, rows = rows }
end

function M.solid(w: number, h: number, hex: string): any
	local r = tonumber(sub(hex, 2, 3), 16) or 255
	local g = tonumber(sub(hex, 4, 5), 16) or 255
	local b = tonumber(sub(hex, 6, 7), 16) or 255
	local row = rep(char(r, g, b, 255), w)
	local rows = table.create(h, row)
	return { w = w, h = h, rows = rows }
end

-- The subject (by a cutout mask) over `bg` (a picture already w x h, opaque
-- where it matters). The result is opaque.
function M.composite(img: any, mask: any, bg: any): any
	-- (an opaque backdrop under transparent bg pixels: white)
	local rows = pass(img, mask, bg)
	return { w = img.w, h = img.h, rows = rows, scale = img.scale }
end

-- ── tracing ──────────────────────────────────────────────────────────────

local function hex(r: number, g: number, b: number): string
	return string.format("#%02x%02x%02x", floor(r + 0.5), floor(g + 0.5), floor(b + 0.5))
end

local function fmt(v: number): string
	local s = string.format("%.1f", v)
	if sub(s, -2) == ".0" then
		s = sub(s, 1, -3)
	end
	if s == "-0" then
		s = "0"
	end
	return s
end

-- Closed-polygon Ramer-Douglas-Peucker on flat {x1,y1,...}; keeps index 1.
local function rdp(pts: { number }, tol: number): { number }
	local n = #pts // 2
	if n <= 4 then
		return pts
	end
	-- split at the point farthest from the first
	local far, fi = -1, 1
	for i = 2, n do
		local d = (pts[i * 2 - 1] - pts[1]) ^ 2 + (pts[i * 2] - pts[2]) ^ 2
		if d > far then
			far, fi = d, i
		end
	end
	local keep = table.create(n, false)
	keep[1], keep[fi] = true, true
	local stack = { 1, fi, fi, n + 1 }
	while #stack > 0 do
		local b = table.remove(stack)
		local a = table.remove(stack)
		local bi = if b > n then 1 else b
		local ax, ay, bx, by = pts[a * 2 - 1], pts[a * 2], pts[bi * 2 - 1], pts[bi * 2]
		local best, idx = -1, 0
		for i = a + 1, b - 1 do
			local d = segdist(pts[i * 2 - 1], pts[i * 2], ax, ay, bx, by)
			if d > best then
				best, idx = d, i
			end
		end
		if idx > 0 and best > tol then
			keep[idx] = true
			table.insert(stack, a)
			table.insert(stack, idx)
			table.insert(stack, idx)
			table.insert(stack, b)
		end
	end
	local out = {}
	for i = 1, n do
		if keep[i] then
			out[#out + 1] = pts[i * 2 - 1]
			out[#out + 1] = pts[i * 2]
		end
	end
	return out
end
M.rdp = rdp

-- Boundary loops of mask cells (inside on the right, y down): flat corner lists.
local DX, DY = { [0] = 1, 0, -1, 0 }, { [0] = 0, 1, 0, -1 }
local function loops(inside: (number, number) -> boolean, w: number, h: number): { { number } }
	local W1 = w + 1
	local outs = {} -- point -> bitmask of outgoing directions
	local starts = {}
	local function add(px: number, py: number, d: number)
		local p = py * W1 + px
		local m = outs[p]
		if not m then
			outs[p] = 2 ^ d
			starts[#starts + 1] = p
		else
			outs[p] = m + 2 ^ d
		end
	end
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			if inside(x, y) then
				if y == 0 or not inside(x, y - 1) then add(x, y, 0) end
				if x == w - 1 or not inside(x + 1, y) then add(x + 1, y, 1) end
				if y == h - 1 or not inside(x, y + 1) then add(x + 1, y + 1, 2) end
				if x == 0 or not inside(x - 1, y) then add(x, y + 1, 3) end
			end
		end
		if y % 32 == 0 then
			pause()
		end
	end
	local result = {}
	for _, p0 in starts do
		while outs[p0] and outs[p0] > 0 do
			local loop = {}
			local p = p0
			local dir = -1
			local guard = 0
			repeat
				local m = outs[p]
				if not m or m == 0 then
					break
				end
				local nd = -1
				if dir < 0 then
					for d = 0, 3 do
						if floor(m / 2 ^ d) % 2 == 1 then
							nd = d
							break
						end
					end
				else
					for _, d in { (dir + 1) % 4, dir, (dir + 3) % 4 } do
						if floor(m / 2 ^ d) % 2 == 1 then
							nd = d
							break
						end
					end
				end
				if nd < 0 then
					break
				end
				outs[p] = m - 2 ^ nd
				local px, py = p % W1, p // W1
				if nd ~= dir then
					loop[#loop + 1] = px
					loop[#loop + 1] = py
				end
				dir = nd
				p = (py + DY[nd]) * W1 + px + DX[nd]
				guard += 1
			until p == p0 or guard > 4 * w * h + 8
			if #loop >= 6 then
				result[#result + 1] = loop
			end
		end
	end
	return result
end
M.loops = loops

local function area(pts: { number }): number
	local s = 0
	local n = #pts // 2
	for i = 1, n do
		local j = i % n + 1
		s += pts[i * 2 - 1] * pts[j * 2] - pts[j * 2 - 1] * pts[i * 2]
	end
	return s / 2
end

-- A loop as path data: lines at corners, Catmull-Rom curves elsewhere.
local function path_of(pts: { number }, k: number, corner: number, tension: number): string
	local n = #pts // 2
	local function P(i: number): (number, number)
		i = (i - 1) % n + 1
		return pts[i * 2 - 1], pts[i * 2]
	end
	local sharp = table.create(n, false)
	for i = 1, n do
		local ax, ay = P(i - 1)
		local bx, by = P(i)
		local cx, cy = P(i + 1)
		local ux, uy, vx, vy = bx - ax, by - ay, cx - bx, cy - by
		local lu, lv = sqrt(ux * ux + uy * uy), sqrt(vx * vx + vy * vy)
		if lu > 0 and lv > 0 then
			local cos = (ux * vx + uy * vy) / (lu * lv)
			sharp[i] = cos < corner
		else
			sharp[i] = true
		end
	end
	local x0, y0 = P(1)
	local d = { "M", fmt(x0 * k), fmt(y0 * k) }
	for i = 1, n do
		local ax, ay = P(i - 1)
		local bx, by = P(i)
		local cx, cy = P(i + 1)
		local ex, ey = P(i + 2)
		local s1, s2 = sharp[(i - 1) % n + 1], sharp[i % n + 1]
		if tension <= 0 or (s1 and s2) then
			table.insert(d, "L")
			table.insert(d, fmt(cx * k))
			table.insert(d, fmt(cy * k))
		else
			local h1x, h1y = bx, by
			local h2x, h2y = cx, cy
			if not s1 then
				h1x, h1y = bx + (cx - ax) * tension / 6, by + (cy - ay) * tension / 6
			end
			if not s2 then
				h2x, h2y = cx - (ex - bx) * tension / 6, cy - (ey - by) * tension / 6
			end
			table.insert(d, "C")
			table.insert(d, fmt(h1x * k))
			table.insert(d, fmt(h1y * k))
			table.insert(d, fmt(h2x * k))
			table.insert(d, fmt(h2y * k))
			table.insert(d, fmt(cx * k))
			table.insert(d, fmt(cy * k))
		end
	end
	table.insert(d, "Z")
	return concat(d, " ")
end

-- params: colors 2..24 (6), detail 1..10 (6), smooth 0..10 (5),
-- background "auto"|"keep"|"drop" (auto). Returns { svg, layers, w, h, warnings }.
function M.trace_side(params: any): number
	return 120 + floor(num((params or {}).detail, 1, 10, 6)) * 56
end

function M.trace(img: any, params: any, gr: any?): any
	params = params or {}
	local ncol = floor(num(params.colors, 2, 24, 6))
	local detail = floor(num(params.detail, 1, 10, 6))
	local smoothness = num(params.smooth, 0, 10, 5)
	gr = gr or M.grid(img, M.trace_side(params))
	local gw, gh = gr.w, gr.h
	local n = gw * gh
	-- colour classes
	local opaque = {}
	for i = 1, n do
		if gr.a[i] >= 128 then
			opaque[#opaque + 1] = i
		end
	end
	if #opaque == 0 then
		C.fail("The picture is fully transparent: nothing to trace")
	end
	local step = max(1, #opaque // 6000)
	local sample = {}
	for j = 1, #opaque, step do
		local i = opaque[j]
		sample[#sample + 1] = { gr.r[i], gr.g[i], gr.b[i] }
	end
	local clusters = kmeans(sample, ncol, 10)
	-- merge near-duplicates
	local cents = {}
	for _, cl in clusters do
		local dup = false
		for _, c in cents do
			if (c[1] - cl.c[1]) ^ 2 + (c[2] - cl.c[2]) ^ 2 + (c[3] - cl.c[3]) ^ 2 < 64 then
				dup = true
				break
			end
		end
		if not dup then
			cents[#cents + 1] = cl.c
		end
	end
	local label = table.create(n, 0)
	for i = 1, n do
		if gr.a[i] >= 128 then
			local r, g, b = gr.r[i], gr.g[i], gr.b[i]
			local best, bc = math.huge, 1
			for c, q in cents do
				local d = (r - q[1]) ^ 2 + (g - q[2]) ^ 2 + (b - q[3]) ^ 2
				if d < best then
					best, bc = d, c
				end
			end
			label[i] = bc
		end
		if i % 65536 == 0 then
			pause()
		end
	end
	-- speckles merge into their surroundings
	local minsize = max(2, floor(n * 0.00012 * (11 - detail)))
	for _ = 1, 2 do
		local s2 = {}
		-- (components by equal label)
		local seen = table.create(n, 0)
		local id = 0
		local queue = table.create(1024)
		for start = 1, n do
			if seen[start] == 0 then
				id += 1
				local L = label[start]
				seen[start] = id
				local qh, qt = 1, 1
				queue[1] = start
				while qh <= qt do
					local i = queue[qh]
					qh += 1
					local x = (i - 1) % gw
					local function try(j: number)
						if seen[j] == 0 and label[j] == L then
							seen[j] = id
							qt += 1
							queue[qt] = j
						end
					end
					if x > 0 then try(i - 1) end
					if x < gw - 1 then try(i + 1) end
					if i > gw then try(i - gw) end
					if i <= n - gw then try(i + gw) end
				end
				s2[id] = qt
			end
		end
		local changed = false
		for i = 1, n do
			if s2[seen[i]] < minsize then
				local x = (i - 1) % gw
				local votes = {}
				local function vote(j: number)
					if s2[seen[j]] >= minsize then
						votes[label[j]] = (votes[label[j]] or 0) + 1
					end
				end
				if x > 0 then vote(i - 1) end
				if x < gw - 1 then vote(i + 1) end
				if i > gw then vote(i - gw) end
				if i <= n - gw then vote(i + gw) end
				local best, bl = 0, nil
				for l, v in votes do
					if v > best then
						best, bl = v, l
					end
				end
				if bl and bl ~= label[i] then
					label[i] = bl
					changed = true
				end
			end
		end
		pause()
		if not changed then
			break
		end
	end
	-- order classes by area, find the backdrop
	local counts, border = {}, {}
	for i = 1, n do
		local l = label[i]
		counts[l] = (counts[l] or 0) + 1
	end
	local nb = 0
	local function bvote(i: number)
		local l = label[i]
		border[l] = (border[l] or 0) + 1
		nb += 1
	end
	for x = 0, gw - 1 do
		bvote(x + 1)
		bvote((gh - 1) * gw + x + 1)
	end
	for y = 1, gh - 2 do
		bvote(y * gw + 1)
		bvote(y * gw + gw)
	end
	local order = {}
	for l in counts do
		if l > 0 then
			order[#order + 1] = l
		end
	end
	table.sort(order, function(a, b)
		return counts[a] > counts[b]
	end)
	local drop = {}
	local mode = params.background
	if mode ~= "keep" then
		local top, tl = 0, nil
		for l, v in border do
			if l > 0 and v > top then
				top, tl = v, l
			end
		end
		if tl and (mode == "drop" or top / nb >= 0.6) then
			drop[tl] = true
		end
	end
	local rank = {}
	local kept = {}
	for _, l in order do
		if not drop[l] then
			kept[#kept + 1] = l
			rank[l] = #kept
		end
	end
	if #kept == 0 then
		C.fail("Nothing is left to trace once the background is dropped")
	end
	-- stacked layers: layer k covers every class ranked k or later
	local k = img.w / gw
	local tol = 0.45 + smoothness * 0.17
	local corner = 0.2 - smoothness * 0.05 -- cos below this is a corner
	local tension = if smoothness <= 0 then 0 else min(1, 0.4 + smoothness * 0.08)
	local layers = {}
	local total_pts = 0
	local minloop = max(1.5, minsize * 0.5)
	for li, l in kept do
		local function inside(x: number, y: number): boolean
			local r = rank[label[y * gw + x + 1]]
			return r ~= nil and r >= li
		end
		local parts = {}
		for _, loop in loops(inside, gw, gh) do
			if abs(area(loop)) >= minloop then
				local simple = rdp(loop, tol)
				if #simple >= 6 then
					total_pts += #simple // 2
					parts[#parts + 1] = path_of(simple, k, corner, tension)
				end
			end
		end
		pause()
		if #parts > 0 then
			local c = cents[l]
			table.insert(layers, { color = hex(c[1], c[2], c[3]), d = concat(parts, " "), area = counts[l] / n })
		end
	end
	local svg = { `<svg xmlns="http://www.w3.org/2000/svg" width="{img.w}" height="{img.h}" viewBox="0 0 {img.w} {img.h}">` }
	for _, ly in layers do
		svg[#svg + 1] = `<path fill="{ly.color}" fill-rule="evenodd" d="{ly.d}"/>`
	end
	svg[#svg + 1] = "</svg>"
	local warnings = {}
	if total_pts > 40000 then
		table.insert(warnings, "This trace has many points. Lower the detail or colours for a lighter result.")
	end
	return {
		svg = concat(svg, "\n"), layers = layers, w = img.w, h = img.h, points = total_pts,
		grid = { w = gw, h = gh }, dropped = next(drop) ~= nil, warnings = warnings,
	}
end

return M
