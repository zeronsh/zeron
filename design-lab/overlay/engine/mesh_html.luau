--!strict
local SavedNames = require("./saved_names")
-- Lane 11: a mesh gradient as an HTML background layer. CSS has no mesh
-- gradients (the file format rasterizes them too), so each layer is a PNG, drawn and
-- encoded here in plain Luau: the service has no `buffer`, no image
-- library, and runs each call in 2 s slices (service/vm.rs), so nothing
-- below uses `buffer` and the work yields between parts.
--
-- Size: at most the export's scale in pixels a unit (`opts.mesh_scale`,
-- 2 by default), and no more than the mesh needs: the steepest colour
-- change over its grid sets a density of about 4 levels between
-- neighbouring pixels, which the browser's stretch fills in within a level
-- or two; a side curved into the box (an edge) gets the full scale. At
-- least 64 px on the long side.
--
-- An export (Export.html, wrapped by `wrap`) runs in three steps:
--   collect  Export.html once with every mesh layer a placeholder: which
--            meshes, over which boxes;
--   render   the layers, sized together within the export's pixels
--            (`opts.mesh_pixels`, 4 Mpx) and time (20 s across slices,
--            0.25 s between yields; 0.6 s in all where the caller can't
--            yield), each drawn in bands and deflated, yielding through
--            `zeron.sleep(0)` inside a service task;
--   final    Export.html again, every layer from the render.
-- Each export's context belongs to the coroutine running it, so
-- Export.html (or a hook inside it) may await in either run while other
-- exports run, and a first run that fails fails the export.
--
-- Nothing is lost silently: a layer drawn under its size says `!reduced`
-- in its marker, one that could not be drawn says `!stand-in` and is a
-- linear gradient, `M.last()` gives the counts and reasons, and the
-- service log gets a line. Each layer starts with
-- `/*mesh:<hash>@<w>x<h>[o<op>][!reduced|!stand-in]*/`.
local Mesh = require("../tab/mesh_paint")

local M = {}

local byte, char, concat, unpack = string.byte, string.char, table.concat, table.unpack
local floor, ceil, min, max, abs = math.floor, math.ceil, math.min, math.max, math.abs
local band, bor, lshift, rshift = bit32.band, bit32.bor, bit32.lshift, bit32.rshift

M.SCALE = 2 -- pixels a unit, unless the export says
M.MAX_SCALE = 8
M.MIN_LONG = 64 -- a layer's long side at least (or the box at scale)
M.LEVELS = 4 -- colour levels between neighbouring pixels the density aims for
M.LAYER_PIXELS = 1024 * 1024 -- one layer's most pixels
M.MAX_SIDE = 8192 -- one layer's longest side
M.EXPORT_PIXELS = 4 * 1024 * 1024 -- one export's mesh pixels, unless opts.mesh_pixels
M.MAX_EXPORT_PIXELS = 16 * 1024 * 1024 -- what opts.mesh_pixels may ask
M.MAX_LAYERS = 256 -- distinct layers drawn in one export
M.COST = 8e-6 -- seconds a pixel to draw and encode, planned (measured 3–8e-6 in a service-like sandbox)
M.TOTAL_SECONDS = 20 -- one export's own mesh work, across slices (not counting other tasks' turns)
M.WALL_SECONDS = 28 -- and its mesh time on the clock, others' turns too (a window's call waits 30 s)
M.SLICE = 0.25 -- work between yields (a slice is 2 s, the export needs its share)
M.SYNC_SECONDS = 0.6 -- mesh work in all where the caller can't yield
M.MISS_SECONDS = 0.3 -- layers the final step finds unplanned (the document changed)
M.CACHE = 32 -- layers kept
M.CACHE_BYTES = 16 * 1024 * 1024 -- their PNG and CSS bytes
M.BAND = 65536 -- pixels drawn at once
M.CHAIN = 8 -- match candidates a position
M.MIN_MATCH = 12 -- (a short match costs more than literals that code in a bit or two)
M.probe = nil :: ((any) -> ())? -- (tests) called at each checkpoint with the context

local zeron: any = nil -- the service's helpers (engine/ext/p11_mesh.luau), for sleep

-- The service's helpers: lets the render yield (`zeron.sleep(0):await()`).
function M.use(z: any)
	zeron = z
end

-- Sizing ----------------------------------------------------------------------------

-- The steepest colour change over the mesh, in levels a box unit (`w`, `h`
-- the box): the largest channel difference between neighbouring vertices
-- of an 8-step grid over their distance. Also whether the mesh's outline
-- runs inside the box (a curved-in side: an edge that wants full scale).
function M.slope(m: any, colors: { any }, w: number, h: number): (number, boolean)
	local xs: { number }, ys: { number }, cc: any, gw: number, gh: number = Mesh.tessellate(m, colors, 8, w, h)
	local cr, cg, cb, ca = cc[1], cc[2], cc[3], cc[4]
	local most = 0
	local function edge(i: number, j: number)
		local dx, dy = xs[i] - xs[j], ys[i] - ys[j]
		local d = math.sqrt(dx * dx + dy * dy)
		if d < 1e-6 then
			return
		end
		local dc = max(abs(cr[i] - cr[j]), abs(cg[i] - cg[j]), abs(cb[i] - cb[j]), abs(ca[i] - ca[j]))
		-- (a fold squeezes vertices together: count at most a pixel's worth)
		most = max(most, dc / max(d, 1))
	end
	local edge_in = false
	for r = 0, gh - 1 do
		for c = 0, gw - 1 do
			local i = r * gw + c + 1
			if (r == 0 or c == 0 or r == gh - 1 or c == gw - 1) and xs[i] > 0.5 and ys[i] > 0.5 and xs[i] < w - 0.5 and ys[i] < h - 0.5 then
				edge_in = true
			end
			if c < gw - 1 then
				edge(i, i + 1)
			end
			if r < gh - 1 then
				edge(i, i + gw)
			end
		end
	end
	return most, edge_in
end

local function pixels_at(w: number, h: number, d: number): (number, number)
	return max(1, ceil(w * d)), max(1, ceil(h * d))
end

-- The density floor for a w × h box at `s`: 64 px on the long side.
local function floor_of(w: number, h: number, s: number): number
	return min(s, M.MIN_LONG / max(w, h))
end

-- Within one layer's limits (pixels, side; rounding up included).
local function capped(w: number, h: number, d: number): number
	d = min(d, M.MAX_SIDE / max(w, h))
	if w * h * d * d > M.LAYER_PIXELS then
		d = math.sqrt(M.LAYER_PIXELS / (w * h))
	end
	while true do
		local pw, ph = pixels_at(w, h, d)
		if pw * ph <= M.LAYER_PIXELS then
			return d
		end
		d *= 0.99
	end
end

-- The raster size a w × h box wants: (pixels across, down, pixels a unit).
-- `budget` (pixels) shrinks it, not below the floor.
function M.size(m: any, colors: { any }, w: number, h: number, at_scale: number?, budget: number?): (number, number, number)
	local s: number = at_scale or M.SCALE
	local most, edge_in = M.slope(m, colors, w, h)
	local fl = floor_of(w, h, s)
	local d: number = if edge_in then s else math.clamp(most / M.LEVELS, fl, s)
	if budget and w * h * d * d > budget then
		d = max(fl, math.sqrt(budget / (w * h)))
	end
	d = capped(w, h, d)
	local pw, ph = pixels_at(w, h, d)
	return pw, ph, d
end

-- Strings from bytes ------------------------------------------------------------------

-- A string from bytes t[i..j].
local function str(t: { number }, i: number, j: number): string
	if j < i then
		return ""
	end
	if j - i < 4096 then
		return char(unpack(t, i, j))
	end
	local parts = {}
	local k = i
	while k <= j do
		local e = min(k + 4095, j)
		parts[#parts + 1] = char(unpack(t, k, e))
		k = e + 1
	end
	return concat(parts)
end

local CRC: { number } = {}
for i = 0, 255 do
	local c = i
	for _ = 1, 8 do
		c = if band(c, 1) == 1 then bit32.bxor(0xEDB88320, rshift(c, 1)) else rshift(c, 1)
	end
	CRC[i] = c
end
local function crc32(s: string): number
	local c = 0xFFFFFFFF
	for i = 1, #s do
		c = bit32.bxor(CRC[band(bit32.bxor(c, byte(s, i)), 0xFF)], rshift(c, 8))
	end
	return bit32.bxor(c, 0xFFFFFFFF)
end

local B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local B64C: { number } = {}
for i = 1, 64 do
	B64C[i - 1] = byte(B64, i)
end

-- Base64 of a string, without `buffer`.
function M.base64(s: string): string
	local n = #s
	local parts = {}
	local t = table.create(4096, 0)
	local k = 0
	local full = n - n % 3
	for i = 1, full, 3 do
		local a, b, c = byte(s, i, i + 2)
		local v = a * 65536 + b * 256 + c
		t[k + 1] = B64C[v // 262144]
		t[k + 2] = B64C[(v // 4096) % 64]
		t[k + 3] = B64C[(v // 64) % 64]
		t[k + 4] = B64C[v % 64]
		k += 4
		if k >= 4092 then
			parts[#parts + 1] = char(unpack(t, 1, k))
			k = 0
		end
	end
	if n > full then
		local a, b = byte(s, full + 1, full + 2)
		local v = a * 65536 + (b or 0) * 256
		t[k + 1] = B64C[v // 262144]
		t[k + 2] = B64C[(v // 4096) % 64]
		t[k + 3] = if b then B64C[(v // 64) % 64] else 61
		t[k + 4] = 61
		k += 4
	end
	parts[#parts + 1] = char(unpack(t, 1, k))
	return concat(parts)
end

-- Deflate ---------------------------------------------------------------------------

local function reverse(code: number, len: number): number
	local r = 0
	for _ = 1, len do
		r = bor(lshift(r, 1), band(code, 1))
		code = rshift(code, 1)
	end
	return r
end

-- Length and distance codes (RFC 1951 3.2.5).
local LEN_BASE = { 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258 }
local LEN_EXTRA = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0 }
local DIST_BASE = { 1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577 }
local DIST_EXTRA = { 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13 }
local LEN_IX = table.create(259, 0) -- length -> code index (1-based)
for i = 1, 28 do
	for l = LEN_BASE[i], LEN_BASE[i + 1] - 1 do
		LEN_IX[l + 1] = i
	end
end
LEN_IX[258 + 1] = 29
local function dist_ix(d: number): number
	local lo, hi = 1, 30
	while lo < hi do
		local mid = (lo + hi + 1) // 2
		if DIST_BASE[mid] <= d then
			lo = mid
		else
			hi = mid - 1
		end
	end
	return lo
end
local CL_ORDER = { 16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15 }

-- Huffman code lengths for `freq` (1-based, symbol s at s + 1), at most
-- `limit` bits: halving the counts until the tree fits.
local function lengths(freq: { number }, limit: number): { number }
	local n = #freq
	local f = table.clone(freq)
	while true do
		local nodes: { any } = {}
		for s = 1, n do
			if f[s] > 0 then
				table.insert(nodes, { w = f[s], s = s })
			end
		end
		local len = table.create(n, 0)
		if #nodes == 0 then
			len[1] = 1
			len[2] = 1
			return len
		elseif #nodes == 1 then
			len[nodes[1].s] = 1
			len[if nodes[1].s == 1 then 2 else 1] = 1
			return len
		end
		while #nodes > 1 do
			table.sort(nodes, function(a: any, b: any)
				return a.w > b.w
			end)
			local a = table.remove(nodes) :: any
			local b = table.remove(nodes) :: any
			table.insert(nodes, { w = a.w + b.w, l = a, r = b })
		end
		local most = 0
		local function walk(node: any, depth: number)
			if node.s then
				len[node.s] = depth
				most = max(most, depth)
			else
				walk(node.l, depth + 1)
				walk(node.r, depth + 1)
			end
		end
		walk(nodes[1], 0)
		if most <= limit then
			return len
		end
		for s = 1, n do
			if f[s] > 0 then
				f[s] = f[s] // 2 + 1
			end
		end
	end
end

-- Canonical codes for `len`, bit-reversed for LSB-first output.
local function codes(len: { number }): { number }
	local count = table.create(16, 0)
	for _, l in len do
		if l > 0 then
			count[l] += 1
		end
	end
	local next_code = table.create(16, 0)
	local code = 0
	for bits = 1, 15 do
		code = lshift(code + (count[bits - 1] or 0), 1)
		next_code[bits] = code
	end
	local out = table.create(#len, 0)
	for s, l in len do
		if l > 0 then
			out[s] = reverse(next_code[l], l)
			next_code[l] += 1
		end
	end
	return out
end

local BLOCK = 65536 -- tokens a block

-- `raw` as raw deflate data (no zlib header): greedy LZ77 with a lazy
-- step over a 32 KiB window (hash chains, plus the byte `back` behind and
-- the pixel behind), blocks of dynamic Huffman codes. `check` is called
-- every few thousand bytes (it may yield).
local function deflate(raw: string, back: number, check: () -> ()): string
	local n = #raw
	local parts: { string } = {}
	local ob = table.create(32768, 0)
	local oc = 0
	local acc, nbits = 0, 0
	local function put(v: number, len: number) -- (len <= 15: acc stays under 31 bits)
		acc = bor(acc, lshift(v, nbits))
		nbits += len
		if nbits >= 16 then
			ob[oc + 1] = band(acc, 0xFF)
			ob[oc + 2] = band(rshift(acc, 8), 0xFF)
			oc += 2
			acc = rshift(acc, 16)
			nbits -= 16
			if oc >= 32000 then
				parts[#parts + 1] = str(ob, 1, oc)
				oc = 0
			end
		end
	end

	local tk_a = table.create(BLOCK, 0) -- literal (0..255) or 256 + length
	local tk_d = table.create(BLOCK, 0) -- distance, 0 for a literal
	local nt = 0
	local function flush(final: boolean)
		local lf = table.create(286, 0)
		local df = table.create(30, 0)
		for t = 1, nt do
			local a = tk_a[t]
			if a < 256 then
				lf[a + 1] += 1
			else
				lf[256 + LEN_IX[a - 256 + 1] + 1] += 1
				local di = dist_ix(tk_d[t])
				df[di] += 1
			end
		end
		lf[257] += 1 -- end of block
		local ll = lengths(lf, 15)
		local dl = lengths(df, 15)
		local lc, dc = codes(ll), codes(dl)
		local hlit = 286
		while hlit > 257 and ll[hlit] == 0 do
			hlit -= 1
		end
		local hdist = 30
		while hdist > 1 and dl[hdist] == 0 do
			hdist -= 1
		end
		-- the code lengths, run-length coded (16 repeat, 17/18 zeros)
		local seq = table.create(hlit + hdist, 0)
		for s = 1, hlit do
			seq[s] = ll[s]
		end
		for s = 1, hdist do
			seq[hlit + s] = dl[s]
		end
		local rs, rx = {}, {}
		local i = 1
		local total = hlit + hdist
		while i <= total do
			local v = seq[i]
			local run = 1
			while i + run <= total and seq[i + run] == v do
				run += 1
			end
			if v == 0 and run >= 3 then
				local r = min(run, 138)
				if r >= 11 then
					table.insert(rs, 18)
					table.insert(rx, r - 11)
				else
					table.insert(rs, 17)
					table.insert(rx, r - 3)
				end
				i += r
			elseif v ~= 0 and run >= 4 then
				table.insert(rs, v)
				table.insert(rx, 0)
				local r = min(run - 1, 6)
				table.insert(rs, 16)
				table.insert(rx, r - 3)
				i += 1 + r
			else
				table.insert(rs, v)
				table.insert(rx, 0)
				i += 1
			end
		end
		local cf = table.create(19, 0)
		for _, s in rs do
			cf[s + 1] += 1
		end
		local cl = lengths(cf, 7)
		local cc = codes(cl)
		local hclen = 19
		while hclen > 4 and cl[CL_ORDER[hclen] + 1] == 0 do
			hclen -= 1
		end
		put(if final then 1 else 0, 1)
		put(2, 2)
		put(hlit - 257, 5)
		put(hdist - 1, 5)
		put(hclen - 4, 4)
		for k = 1, hclen do
			put(cl[CL_ORDER[k] + 1], 3)
		end
		for k, s in rs do
			put(cc[s + 1], cl[s + 1])
			if s == 16 then
				put(rx[k], 2)
			elseif s == 17 then
				put(rx[k], 3)
			elseif s == 18 then
				put(rx[k], 7)
			end
		end
		for t = 1, nt do
			local a = tk_a[t]
			if a < 256 then
				put(lc[a + 1], ll[a + 1])
			else
				local len = a - 256
				local li = LEN_IX[len + 1]
				local sym = 256 + li
				put(lc[sym + 1], ll[sym + 1])
				if LEN_EXTRA[li] > 0 then
					put(len - LEN_BASE[li], LEN_EXTRA[li])
				end
				local d = tk_d[t]
				local di = dist_ix(d)
				put(dc[di], dl[di])
				if DIST_EXTRA[di] > 0 then
					put(d - DIST_BASE[di], DIST_EXTRA[di])
				end
			end
		end
		put(lc[257], ll[257])
		nt = 0
		check()
	end

	-- hash chains over 1-based positions: head[h] the last position with
	-- that hash, prev[p % 32768] the one before it (0: none)
	local head = table.create(32768, 0)
	local prev = table.create(32768, 0)
	local chain = M.CHAIN
	local min_match = M.MIN_MATCH
	local function insert(k: number)
		local h = (byte(raw, k) * 1031 + byte(raw, k + 1) * 37 + byte(raw, k + 2)) % 32768 + 1
		prev[k % 32768 + 1] = head[h]
		head[h] = k
	end
	local function longest(at: number): (number, number)
		local lim = n - at + 1
		if lim > 258 then
			lim = 258
		elseif lim < 3 then
			return 0, 0
		end
		local best, dist = 0, 0
		local h = (byte(raw, at) * 1031 + byte(raw, at + 1) * 37 + byte(raw, at + 2)) % 32768 + 1
		local c = at - back
		local next_c = at - 4
		local walk = head[h]
		local k = -2 -- the byte `back` behind, the pixel behind, then the chain
		while true do
			if c >= 1 and c < at and at - c <= 32768 and byte(raw, c + best) == byte(raw, at + best) then
				local l = 0
				while l < lim and byte(raw, c + l) == byte(raw, at + l) do
					l += 1
				end
				if l > best then
					best, dist = l, at - c
					if l >= lim then
						break
					end
				end
			end
			if k == -2 then
				c = next_c
			elseif k == -1 then
				c = walk
			else
				if c < 1 then
					break
				end
				c = prev[c % 32768 + 1]
				if k >= chain or c < 1 or at - c > 32768 then
					break
				end
			end
			k += 1
		end
		return best, dist
	end

	local i = 1
	local pend_l, pend_d = 0, 0 -- the match found at i (looked ahead)
	local have = false
	local tick = 0
	while i <= n do
		local best, dist
		if have then
			best, dist = pend_l, pend_d
			have = false
		else
			best, dist = longest(i)
		end
		if best >= min_match and best < 258 and i < n then
			if i + 2 <= n then
				insert(i)
			end
			local nl, nd = longest(i + 1)
			if nl > best then
				-- a literal now, the longer match next
				nt += 1
				tk_a[nt], tk_d[nt] = byte(raw, i), 0
				i += 1
				pend_l, pend_d, have = nl, nd, true
			else
				nt += 1
				tk_a[nt], tk_d[nt] = 256 + best, dist
				local stop = min(i + best - 1, n - 2)
				for k = i + 1, stop do
					insert(k)
				end
				i += best
			end
		elseif best >= min_match then
			nt += 1
			tk_a[nt], tk_d[nt] = 256 + best, dist
			local stop = min(i + best - 1, n - 2)
			for k = i, stop do
				insert(k)
			end
			i += best
		else
			if i + 2 <= n then
				insert(i)
			end
			nt += 1
			tk_a[nt], tk_d[nt] = byte(raw, i), 0
			i += 1
		end
		if nt >= BLOCK then
			flush(false)
		end
		tick += 1
		if tick >= 4096 then
			tick = 0
			check()
		end
	end
	flush(true)
	while nbits > 0 do
		oc += 1
		ob[oc] = band(acc, 0xFF)
		acc = rshift(acc, 8)
		nbits = max(0, nbits - 8)
	end
	parts[#parts + 1] = str(ob, 1, oc)
	return concat(parts)
end

local function adler(s: string): number
	local s1, s2 = 1, 0
	for i = 1, #s do
		s1 += byte(s, i)
		if s1 >= 65521 then
			s1 -= 65521
		end
		s2 += s1
		if s2 >= 65521 then
			s2 -= 65521
		end
	end
	return s2 * 65536 + s1
end

-- `raw` as a zlib stream (tests and other encoders).
function M.zlib(raw: string, back: number?): string
	return "\120\1" .. deflate(raw, back or 4, function() end) .. string.pack(">I4", adler(raw))
end

local function chunk(kind: string, data: string): string
	return string.pack(">I4", #data) .. kind .. data .. string.pack(">I4", crc32(kind .. data))
end

local function png_of(w: number, h: number, raw: string, sum: number, check: () -> ()): string
	local z = "\120\1" .. deflate(raw, w * 4 + 1, check) .. string.pack(">I4", sum)
	return "\137PNG\r\n\26\n" .. chunk("IHDR", string.pack(">I4I4BBBBB", w, h, 8, 6, 0, 0, 0)) .. chunk("IDAT", z) .. chunk("IEND", "")
end

-- Rows -----------------------------------------------------------------------------

-- Filters row `cur` (w * 4 channel values) against `prev` into `t` (Sub on
-- the first row, Paeth below: a smooth gradient predicts to within a level
-- or two); returns the row's bytes and the running Adler sums.
local function filter(cur: { number }, prev: { number }, t: { number }, stride: number, first: boolean, s1: number, s2: number): (string, number, number)
	if first then
		t[1] = 1
		for i = 1, stride do
			local a = if i > 4 then cur[i - 4] else 0
			t[i + 1] = (cur[i] - a) % 256
		end
	else
		t[1] = 4
		for i = 1, min(4, stride) do
			t[i + 1] = (cur[i] - prev[i]) % 256
		end
		for i = 5, stride do
			local a, b, c = cur[i - 4], prev[i], prev[i - 4]
			local p = a + b - c
			local pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
			local pred = if pa <= pb and pa <= pc then a elseif pb <= pc then b else c
			t[i + 1] = (cur[i] - pred) % 256
		end
	end
	for i = 1, stride + 1 do
		s1 += t[i]
		if s1 >= 65521 then
			s1 -= 65521
		end
		s2 += s1
		if s2 >= 65521 then
			s2 -= 65521
		end
	end
	return str(t, 1, stride + 1), s1, s2
end

-- A picture { w, h, rows } (RGBA strings, as lane 18's imgcodec) as a PNG.
function M.encode_png(img: any, check: (() -> ())?): string
	local w, h, rows = img.w, img.h, img.rows
	local stride = w * 4
	local cur, prev = table.create(stride, 0), table.create(stride, 0)
	local t = table.create(stride + 1, 0)
	local lines = table.create(h)
	local s1, s2 = 1, 0
	local tick = check or function() end
	for y = 1, h do
		local row = rows[y]
		for i = 1, stride do
			cur[i] = byte(row, i) or 0
		end
		lines[y], s1, s2 = filter(cur, prev, t, stride, y == 1, s1, s2)
		cur, prev = prev, cur
		if y % 32 == 0 then
			tick()
		end
	end
	return png_of(w, h, concat(lines), s2 * 65536 + s1, tick)
end

-- The mesh drawn into w × h pixels (straight alpha; uncovered pixels clear,
-- triangles in the format's strip order, later over earlier where a curved grid
-- folds: as tab/mesh_paint's raster) and encoded as a PNG, in bands of
-- M.BAND pixels, calling `check` between parts.
local function mesh_png(m: any, colors: { any }, w: number, h: number, check: () -> ()): string
	local steps = Mesh.steps(m, max(w, h))
	local xs: { number }, ys: { number }, cc: any, gw: number, gh: number = Mesh.tessellate(m, colors, steps, w, h)
	local cr, cg, cb, ca = cc[1], cc[2], cc[3], cc[4]
	local bh = max(1, M.BAND // w) -- rows a band
	local bands = (h + bh - 1) // bh
	-- triangles in order, filed under each band they touch
	local T0, T1, T2 = {}, {}, {}
	local file: { { number } } = {}
	for b = 1, bands do
		file[b] = {}
	end
	local nt = 0
	local function add(i0: number, i1: number, i2: number)
		local y0, y1, y2 = ys[i0], ys[i1], ys[i2]
		local lo = max(0, floor(min(y0, y1, y2)))
		local hi = min(h - 1, ceil(max(y0, y1, y2)))
		if lo > hi then
			return
		end
		nt += 1
		T0[nt], T1[nt], T2[nt] = i0, i1, i2
		for b = lo // bh + 1, hi // bh + 1 do
			local f = file[b]
			f[#f + 1] = nt
		end
	end
	for e = 0, gh - 2 do
		for t = 0, gw - 2 do
			local k = e * gw + t + 1
			add(k, k + gw, k + 1)
			add(k + gw, k + 1, k + gw + 1)
		end
	end
	check()
	local size = bh * w
	local R, G, B, A = table.create(size, 0), table.create(size, 0), table.create(size, 0), table.create(size, 0)
	local stride = w * 4
	local cur, prev = table.create(stride, 0), table.create(stride, 0)
	local t = table.create(stride + 1, 0)
	local lines = table.create(h)
	local s1, s2 = 1, 0
	local eps = -1e-6
	for b = 1, bands do
		local top = (b - 1) * bh
		local bottom = min(h, top + bh) - 1
		for k = 1, size do
			R[k], G[k], B[k], A[k] = 0, 0, 0, 0
		end
		for _, ti in file[b] do
			local i0, i1, i2 = T0[ti], T1[ti], T2[ti]
			local x0, y0, x1, y1, x2, y2 = xs[i0], ys[i0], xs[i1], ys[i1], xs[i2], ys[i2]
			local area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)
			if abs(area) >= 1e-12 then
				local minx = max(0, floor(min(x0, x1, x2)))
				local maxx = min(w - 1, ceil(max(x0, x1, x2)))
				local miny = max(top, floor(min(y0, y1, y2)))
				local maxy = min(bottom, ceil(max(y0, y1, y2)))
				if minx <= maxx and miny <= maxy then
					local inv = 1 / area
					local r0, r1, r2 = cr[i0], cr[i1], cr[i2]
					local g0, g1, g2 = cg[i0], cg[i1], cg[i2]
					local b0, b1, b2 = cb[i0], cb[i1], cb[i2]
					local a0, a1, a2 = ca[i0], ca[i1], ca[i2]
					for py = miny, maxy do
						local cy = py + 0.5
						local base = (py - top) * w + 1
						for px = minx, maxx do
							local cx = px + 0.5
							local w0 = ((x1 - cx) * (y2 - cy) - (x2 - cx) * (y1 - cy)) * inv
							local w1 = ((x2 - cx) * (y0 - cy) - (x0 - cx) * (y2 - cy)) * inv
							local w2 = 1 - w0 - w1
							if w0 >= eps and w1 >= eps and w2 >= eps then
								local o = base + px
								local v = floor(w0 * r0 + w1 * r1 + w2 * r2 + 0.5)
								R[o] = if v < 0 then 0 elseif v > 255 then 255 else v
								v = floor(w0 * g0 + w1 * g1 + w2 * g2 + 0.5)
								G[o] = if v < 0 then 0 elseif v > 255 then 255 else v
								v = floor(w0 * b0 + w1 * b1 + w2 * b2 + 0.5)
								B[o] = if v < 0 then 0 elseif v > 255 then 255 else v
								v = floor(w0 * a0 + w1 * a1 + w2 * a2 + 0.5)
								A[o] = if v < 0 then 0 elseif v > 255 then 255 else v
							end
						end
					end
				end
			end
		end
		for y = top, bottom do
			local base = (y - top) * w
			for x = 1, w do
				local o, j = base + x, x * 4
				cur[j - 3], cur[j - 2], cur[j - 1], cur[j] = R[o], G[o], B[o], A[o]
			end
			lines[y + 1], s1, s2 = filter(cur, prev, t, stride, y == 0, s1, s2)
			cur, prev = prev, cur
		end
		file[b] = nil :: any
		check()
	end
	R, G, B, A = nil :: any, nil :: any, nil :: any, nil :: any
	return png_of(w, h, concat(lines), s2 * 65536 + s1, check)
end

-- Contexts --------------------------------------------------------------------------

local TIMEOUT = { mesh_timeout = true }

export type Report = {
	layers: number, -- distinct layers in the export
	drawn: number, -- drawn now (not from the cache)
	reduced: number, -- drawn under the size they want
	stand_ins: number, -- drawn as a linear gradient
	pixels: number,
	seconds: number, -- on the clock
	waited: number, -- of which other tasks ran (between this export's slices)
	yields: number,
	longest: number, -- the longest stretch between yields, seconds
	yielding: boolean, -- whether the caller could yield
	notes: { string },
}

type Ctx = {
	mode: string, -- "collect", "render", "final" or "direct"
	scale: number,
	pixels: number, -- pixels the export may spend
	spent: number,
	reqs: { any },
	by_key: { [string]: any },
	started: number,
	waited: number, -- seconds since `started` that other tasks ran
	slice_at: number,
	limit: number,
	can_yield: boolean,
	rate: number, -- seconds a pixel, as measured (M.COST until a layer is drawn)
	deadline: number?, -- os.clock() past which this work stops (a caller's remaining time, M.image)
	report: Report,
}

local function options(opts: any?): (number, number)
	local function num(v: any): number?
		local n = tonumber(v)
		if n and n == n and n > 0 and n < math.huge then
			return n
		end
		return nil
	end
	local s = if type(opts) == "table" then num(opts.mesh_scale) else nil
	local px = if type(opts) == "table" then num(opts.mesh_pixels) else nil
	return if s then min(s, M.MAX_SCALE) else M.SCALE, if px then min(max(px, 4096), M.MAX_EXPORT_PIXELS) else M.EXPORT_PIXELS
end

-- Contexts belong to the coroutine running the export: Export.html (or a
-- hook it calls, such as image_crop.doc_links) may await, and another
-- export may run meanwhile in its own task, so nothing here is module-wide.
local active: { [thread]: Ctx } = setmetatable({}, { __mode = "k" }) :: any -- inside a wrapped Export.html
local direct: { [thread]: Ctx } = setmetatable({}, { __mode = "k" }) :: any -- begin() without the wrap
local reports: { [thread]: Report } = setmetatable({}, { __mode = "k" }) :: any
local last_report: Report? = nil

local function done(rep: Report)
	reports[coroutine.running()] = rep
	last_report = rep
end

local function new_ctx(mode: string, opts: any?, can_yield: boolean): Ctx
	local s, px = options(opts)
	local now = os.clock()
	return {
		mode = mode,
		scale = s,
		pixels = px,
		spent = 0,
		reqs = {},
		by_key = {},
		started = now,
		waited = 0,
		slice_at = now,
		limit = if can_yield then M.TOTAL_SECONDS else M.SYNC_SECONDS,
		can_yield = can_yield,
		rate = M.COST,
		deadline = nil,
		report = { layers = 0, drawn = 0, reduced = 0, stand_ins = 0, pixels = 0, seconds = 0, waited = 0, yields = 0, longest = 0, yielding = can_yield, notes = {} },
	}
end

local function try_yield(ctx: Ctx): boolean
	if not ctx.can_yield then
		return false
	end
	if not (zeron and coroutine.isyieldable()) then
		ctx.can_yield = false
		return false
	end
	local t = os.clock()
	local ok = pcall(function()
		zeron.sleep(0):await()
	end)
	if not ok then -- (not in a task: await refuses before yielding)
		ctx.can_yield = false
		return false
	end
	ctx.waited += os.clock() - t
	ctx.report.yields += 1
	return true
end

-- This export's own mesh work so far (other tasks' turns between its slices
-- left out, so two exports at once fit their layers as each would alone).
local function work(ctx: Ctx): number
	return os.clock() - ctx.started - ctx.waited
end

local function past_time(ctx: Ctx): boolean
	return work(ctx) > ctx.limit or (ctx.can_yield and os.clock() - ctx.started > M.WALL_SECONDS)
		or (ctx.deadline ~= nil and os.clock() >= ctx.deadline)
end

local function checker(ctx: Ctx): () -> ()
	return function()
		local t = os.clock()
		local run = t - ctx.slice_at
		if run > ctx.report.longest then
			ctx.report.longest = run
		end
		if run > M.SLICE and try_yield(ctx) then
			ctx.slice_at = os.clock()
		end
		if M.probe then
			M.probe(ctx)
		end
		if past_time(ctx) then
			error(TIMEOUT, 0)
		end
	end
end

local function note(ctx: Ctx, s: string)
	local n = ctx.report.notes
	if #n < 8 and not table.find(n, s) then
		table.insert(n, s)
	end
end

-- Cache -----------------------------------------------------------------------------

type Kept = { key: string, png: string, w: number, h: number, css: string?, bytes: number }
local kept: { Kept } = {}
local kept_bytes = 0

local function cached(key: string): Kept?
	for i, k in kept do
		if k.key == key then
			table.remove(kept, i)
			table.insert(kept, k)
			return k
		end
	end
	return nil
end

local function keep(k: Kept)
	table.insert(kept, k)
	kept_bytes += k.bytes
	while #kept > 1 and (#kept > M.CACHE or kept_bytes > M.CACHE_BYTES) do
		kept_bytes -= (table.remove(kept, 1) :: Kept).bytes
	end
end

-- Requests --------------------------------------------------------------------------

local function op_of(p: any): number
	return if type(p.op) == "number" and p.op < 1 then max(0, p.op) else 1
end

-- What a layer is: its paint, box, baked colours and keys.
local function request(ctx: Ctx, p: any, box: any?): any
	local bw = if box and type(box.w) == "number" and box.w > 0 and box.w < math.huge then box.w else 1
	local bh = if box and type(box.h) == "number" and box.h > 0 and box.h < math.huge then box.h else 1
	local op = op_of(p)
	local key = string.format("%s|%.4f|%.4f|%.4f", tostring(p.mkey or "?"), bw, bh, op)
	local r = ctx.by_key[key]
	if r then
		return r
	end
	local colors = p.colors
	if op < 1 and type(colors) == "table" then
		colors = {}
		for _, c in p.colors do
			table.insert(colors, { c[1], c[2], c[3], floor(c[4] * op + 0.5) })
		end
	end
	local ident = tostring(p.mkey)
	if not p.mkey then
		local ok, k = pcall(Mesh.key, p.mesh, colors)
		ident = "mesh:" .. (if ok then k else "?")
	end
	r = {
		p = p,
		mesh = p.mesh,
		colors = colors,
		bw = bw,
		bh = bh,
		op = op,
		key = key,
		ident = ident,
		tag = string.format("%s@%gx%g%s", if p.mkey then ident else "mesh", bw, bh, if op < 1 then string.format("o%.3f", op) else ""),
	}
	ctx.by_key[key] = r
	table.insert(ctx.reqs, r)
	return r
end

-- The size each request wants, then all of them within `pixels`:
-- densities shrink together, not below the floor; past what even the
-- floors fit, stand-ins.
local function plan(ctx: Ctx, reqs: { any }, pixels: number)
	local total = 0
	for i, r in reqs do
		if i > M.MAX_LAYERS then
			r.stand = "more than " .. M.MAX_LAYERS .. " mesh layers"
		elseif not r.stand then
			local ok, w, h, d = pcall(M.size, r.mesh, r.colors, r.bw, r.bh, ctx.scale)
			if ok then
				r.want_w, r.want_h, r.d = w, h, d
				r.fl = min(d, capped(r.bw, r.bh, floor_of(r.bw, r.bh, ctx.scale)))
				total += w * h
			else
				r.stand = "unreadable mesh: " .. tostring(w)
			end
		end
	end
	local function at(k: number): number
		local sum = 0
		for _, r in reqs do
			if not r.stand then
				local pw, ph = pixels_at(r.bw, r.bh, max(r.fl, r.d * k))
				sum += pw * ph
			end
		end
		return sum
	end
	local k = 1
	if total > pixels then
		local lo, hi = 0, 1
		for _ = 1, 24 do
			local mid = (lo + hi) / 2
			if at(mid) <= pixels then
				lo = mid
			else
				hi = mid
			end
		end
		k = lo
	end
	local left = pixels
	for _, r in reqs do
		if not r.stand then
			local d = if k >= 1 then r.d else max(r.fl, r.d * k)
			local pw, ph = pixels_at(r.bw, r.bh, d)
			if k >= 1 then
				pw, ph = r.want_w, r.want_h
			end
			if pw * ph > left then
				r.stand = "past the export's mesh pixels"
			else
				left -= pw * ph
				r.w, r.h = pw, ph
				if pw * ph < r.want_w * r.want_h then
					r.reduced = true
				end
			end
		end
	end
end

-- Draws a planned request (or takes it from the cache).
local function draw(ctx: Ctx, r: any, check: () -> ())
	if r.stand or r.kept then
		return
	end
	local ckey = string.format("%s|%s|%dx%d", r.ident, r.key, r.w, r.h)
	local k = cached(ckey)
	if not k then
		-- what this machine has drawn so far says how long it takes: a layer
		-- that wouldn't finish in the time left is made smaller first (marked),
		-- or a stand-in if even its floor wouldn't
		local left_t = (ctx.limit - work(ctx)) * 0.85
		if ctx.can_yield then
			left_t = min(left_t, (M.WALL_SECONDS - (os.clock() - ctx.started)) * 0.85)
		end
		if ctx.deadline then
			left_t = min(left_t, (ctx.deadline - os.clock()) * 0.85)
		end
		if r.w * r.h * ctx.rate > left_t then
			local px = floor(max(0, left_t) / ctx.rate)
			local d = max(r.fl, min(r.d, math.sqrt(px / (r.bw * r.bh))))
			local pw, ph = pixels_at(r.bw, r.bh, d)
			while pw * ph > px and d > r.fl do
				d = max(r.fl, d * 0.97)
				pw, ph = pixels_at(r.bw, r.bh, d)
			end
			if pw * ph > px then
				r.stand = "past the export's mesh time"
				return
			end
			r.w, r.h, r.reduced = pw, ph, true
			ckey = string.format("%s|%s|%dx%d", r.ident, r.key, r.w, r.h)
			k = cached(ckey)
		end
	end
	if not k then
		local t0, w0 = os.clock(), ctx.waited
		local ok, png = pcall(mesh_png, r.mesh, r.colors, r.w, r.h, check)
		if ok and r.w * r.h >= 4096 then
			ctx.rate = max(1e-7, (os.clock() - t0 - (ctx.waited - w0)) / (r.w * r.h))
		end
		if not ok then
			r.stand = if (png :: any) == TIMEOUT then "past the export's mesh time" else "could not draw: " .. tostring(png)
			return
		end
		local made: Kept = { key = ckey, png = png :: string, w = r.w :: number, h = r.h :: number, bytes = #(png :: string) }
		keep(made)
		k = made
		ctx.report.drawn += 1
		ctx.report.pixels += r.w * r.h
	end
	r.kept = k
end

-- The CSS layer for a request.
local function css_of(ctx: Ctx, r: any): string
	local rep = ctx.report
	if not r.counted then
		r.counted = true
		rep.layers += 1
		if r.stand then
			rep.stand_ins += 1
			note(ctx, r.stand)
		elseif r.reduced then
			rep.reduced += 1
			note(ctx, "reduced to fit the export's mesh pixels or time")
		end
	end
	if r.stand then
		local ok, stops = pcall(Mesh.stand_in, r.colors)
		local list = if ok and type(stops) == "table" and #stops > 0 then stops else { "transparent", "transparent" }
		return `/*{r.tag}!stand-in*/linear-gradient(90deg, {table.concat(list, ", ")})`
	end
	local k = r.kept :: Kept
	if r.reduced then
		return `/*{r.tag}!reduced*/url("data:image/png;base64,{M.base64(k.png)}") center / 100% 100% no-repeat`
	end
	if not k.css then
		local css = `/*{r.tag}*/url("data:image/png;base64,{M.base64(k.png)}") center / 100% 100% no-repeat`
		k.css = css
		k.bytes += #css
		kept_bytes += #css
	end
	return k.css :: string
end

-- A request drawn now, within `seconds` (no yield): its size as that time
-- and the export's pixels left allow, marked when that is less.
local function draw_now(ctx: Ctx, r: any, seconds: number)
	local left = max(0, ctx.pixels - ctx.spent)
	local px = min(left, floor(max(0, seconds) / ctx.rate))
	plan(ctx, { r }, px)
	if r.w then
		ctx.spent += r.w * r.h
	end
	local saved_limit, saved_start, saved_waited, saved_yield = ctx.limit, ctx.started, ctx.waited, ctx.can_yield
	ctx.limit, ctx.started, ctx.waited, ctx.can_yield = max(seconds, 0.02), os.clock(), 0, false
	draw(ctx, r, checker(ctx))
	ctx.limit, ctx.started, ctx.waited, ctx.can_yield = saved_limit, saved_start, saved_waited, saved_yield
end

local function finish(ctx: Ctx)
	local rep = ctx.report
	rep.seconds = os.clock() - ctx.started
	rep.waited = ctx.waited
	done(rep)
	if rep.reduced > 0 or rep.stand_ins > 0 then
		print(`Design Lab HTML export: {rep.layers} mesh layers, {rep.reduced} reduced, {rep.stand_ins} as linear stand-ins ({table.concat(rep.notes, "; ")})`)
	end
end

-- The export --------------------------------------------------------------------------

-- An export starts (Export.html calls this first): for an Export.html that
-- isn't wrapped, its scale and budget (layers drawn as they come, no yields).
function M.begin(opts: any?)
	local co = coroutine.running()
	if active[co] then
		return
	end
	direct[co] = new_ctx("direct", opts, false)
end

-- Whether a document holds a mesh paint anywhere (or an old import's
-- stashed the file format mesh).
local function has_mesh(doc: any): boolean
	local stack, seen = { doc }, {}
	while #stack > 0 do
		local t = table.remove(stack)
		if type(t) == "table" and not seen[t] then
			seen[t] = true
			if t.type == "mesh_gradient" or (t.type == "gradient" and type(t[SavedNames.KEY]) == "table" and t[SavedNames.KEY].mesh ~= nil) then
				return true
			end
			for _, v in t do
				if type(v) == "table" then
					table.insert(stack, v)
				end
			end
		end
	end
	return false
end

-- Export.html wrapped: collect, render (yielding), final.
function M.wrap(html: (any, any, any) -> string): (any, any, any) -> string
	return function(doc: any, ids: any, opts: any): string
		local co = coroutine.running()
		if active[co] or not has_mesh(doc) then
			return html(doc, ids, opts) -- (no mesh, or an export inside an export: as it is)
		end
		local ctx = new_ctx("collect", opts, zeron ~= nil)
		active[co] = ctx
		local ok, err = pcall(html, doc, ids, opts)
		active[co] = nil
		if not ok then
			error(err, 0) -- (the export fails as it would unwrapped; nothing drawn or kept for it)
		end
		if #ctx.reqs > 0 then
			-- a fresh slice, then the layers
			try_yield(ctx)
			ctx.mode = "render"
			ctx.started = os.clock()
			ctx.waited = 0
			ctx.slice_at = ctx.started
			ctx.limit = if ctx.can_yield then M.TOTAL_SECONDS else M.SYNC_SECONDS
			ctx.report.yielding = ctx.can_yield
			-- (planned at M.COST a pixel; `draw` refits each layer to the rate
			-- this machine shows, so a slow one still keeps the time)
			local px = min(ctx.pixels, floor(ctx.limit / M.COST))
			plan(ctx, ctx.reqs, px)
			local check = checker(ctx)
			for _, r in ctx.reqs do
				if r.w then
					ctx.spent += r.w * r.h
				end
				draw(ctx, r, check)
			end
			try_yield(ctx)
		end
		ctx.mode = "final"
		active[co] = ctx
		local ok2, out = pcall(html, doc, ids, opts)
		active[co] = nil
		finish(ctx)
		if not ok2 then
			error(out, 0)
		end
		return out
	end
end

-- The CSS background layer for mesh paint `p` over `box`.
function M.css(p: any, box: any?): string
	local co = coroutine.running()
	local ctx = active[co]
	if ctx and ctx.mode == "collect" then
		local r = request(ctx, p, box)
		return `/*{r.tag}*/none`
	end
	if ctx and ctx.mode == "final" then
		local r = request(ctx, p, box)
		if not (r.kept or r.stand) then -- (not planned: the document changed while it rendered)
			draw_now(ctx, r, M.MISS_SECONDS)
		end
		return css_of(ctx, r)
	end
	-- not wrapped: drawn now, within the direct context's time
	local d = direct[co] or new_ctx("direct", nil, false)
	direct[co] = d
	local r = request(d, p, box)
	if not (r.kept or r.stand) then
		draw_now(d, r, d.limit - work(d))
	end
	local css = css_of(d, r)
	d.report.seconds = os.clock() - d.started
	done(d.report)
	return css
end

-- For other exports (lane 22's SVG/PDF): the PNG of mesh paint `p` over
-- `box` (opacity baked in) at `at_scale` pixels a unit at most, its size
-- and how it went: (png or nil, w, h, flag) with flag nil, "reduced" or
-- the reason it could not be drawn. Yields inside a service task.
-- `limits` (optional) is the caller's own budget left: `seconds`, checked
-- at every checkpoint of the drawing (and before it starts), and `pixels`,
-- the most the layer may have. Without it, as before.
function M.image(p: any, box: any?, at_scale: number?, limits: any?): (string?, number, number, string?)
	local ctx = new_ctx("render", { mesh_scale = at_scale }, zeron ~= nil and active[coroutine.running()] == nil)
	local px = min(ctx.pixels, floor(ctx.limit / M.COST))
	if type(limits) == "table" then
		local secs, cap = tonumber(limits.seconds), tonumber(limits.pixels)
		if secs then
			if not (secs > 0) then
				return nil, 0, 0, "past the export's mesh time"
			end
			ctx.deadline = os.clock() + secs
			px = min(px, floor(secs / M.COST))
		end
		if cap then
			px = min(px, if cap > 0 then floor(cap) else 0)
		end
	end
	local r = request(ctx, p, box)
	plan(ctx, { r }, px)
	draw(ctx, r, checker(ctx))
	ctx.report.seconds = os.clock() - ctx.started
	done(ctx.report)
	if r.stand then
		return nil, 0, 0, r.stand
	end
	local k = r.kept :: Kept
	return k.png, k.w, k.h, if r.reduced then "reduced" else nil
end

-- How this task's last export's mesh layers went (any task's, if it had none).
function M.last(): Report?
	return reports[coroutine.running()] or last_report
end

-- (tests) the cache emptied, no export open
function M.forget()
	table.clear(kept)
	kept_bytes = 0
	table.clear(direct)
	table.clear(active)
end

-- (tests) the step of the export this task is in ("collect" or "final"), if any
function M.step(): string?
	local ctx = active[coroutine.running()]
	return if ctx then ctx.mode else nil
end

-- (tests) bytes the cache holds
function M.kept_bytes(): number
	return kept_bytes
end

return M
