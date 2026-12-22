--!nonstrict
-- Local picture codec for image editing (lane 18): PNG and JPEG in, PNG out,
-- in plain Luau (the service has no image library, no buffer type and works
-- in 2 s slices). A picture is { w, h, rows } where rows[y] is a string of
-- w * 4 bytes, RGBA 8-bit, straight (not premultiplied) alpha.
--
-- Large sources are box-downscaled while they decode so a picture never
-- holds more than M.MAX_PIXELS; the result says `scale` (1, 2, 4 or 8).
-- M.yield (optional) is called about every 0.2 s of work.

local M = {}

local byte, char, sub, concat, unpack = string.byte, string.char, string.sub, table.concat, table.unpack
local floor, min, max = math.floor, math.min, math.max
local band, bxor, rshift = bit32.band, bit32.bxor, bit32.rshift

M.MAX_PIXELS = 2048 * 2048
M.MAX_SIDE = 16384
M.MAX_PROGRESSIVE = 3 * 1024 * 1024
M.yield = nil :: (() -> ())?

local P2 = {}
for i = 0, 53 do
	P2[i] = 2 ^ i
end

local last = os.clock()
local function pause()
	local y = M.yield
	if y then
		local t = os.clock()
		if t - last > 0.2 then
			y()
			last = os.clock()
		end
	end
end
M.pause = pause

local function fail(msg: string)
	error({ image_error = msg }, 0)
end
M.fail = fail

function M.message(e: any): string
	if type(e) == "table" and e.image_error then
		return e.image_error
	end
	local s = tostring(e)
	return (string.gsub(s, "^[^%s:]+:%d+: ", ""))
end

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
M.str = str

-- Bytes s[i..j] into t[at..].
local function load(t: { number }, s: string, i: number, j: number, at: number)
	local k = i
	while k <= j do
		local e = min(k + 4095, j)
		local chunk = { byte(s, k, e) }
		table.move(chunk, 1, #chunk, at + (k - i), t)
		k = e + 1
	end
end

-- ── base64 ───────────────────────────────────────────────────────────────

local A64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local ENC = {}
for i = 0, 63 do
	ENC[i] = sub(A64, i + 1, i + 1)
end
local ENC2 = {}
for i = 0, 4095 do
	ENC2[i] = ENC[i // 64] .. ENC[i % 64]
end

function M.encode64(s: string): string
	local n = #s
	local out = table.create(n // 3 + 2)
	local k = 0
	local whole = n - n % 3
	for i = 1, whole, 3 do
		local a, b, c = byte(s, i, i + 2)
		local v = a * 65536 + b * 256 + c
		k += 1
		out[k] = ENC2[v // 4096] .. ENC2[v % 4096]
		if i % 393216 == 1 then
			pause()
		end
	end
	local r = n - whole
	if r == 1 then
		local v = byte(s, n) * 65536
		k += 1
		out[k] = ENC2[v // 4096] .. "=="
	elseif r == 2 then
		local a, b = byte(s, n - 1, n)
		local v = a * 65536 + b * 256
		k += 1
		out[k] = ENC2[v // 4096] .. ENC[(v // 64) % 64] .. "="
	end
	return concat(out)
end

local DEC = {}
for i = 0, 63 do
	DEC[byte(A64, i + 1)] = i
end
DEC[byte("-")] = 62
DEC[byte("_")] = 63

function M.decode64(s: string): string
	s = string.gsub(s, "[^%w%+/%-_]", "")
	local n = #s
	local out = table.create(n // 4 + 2)
	local k = 0
	local whole = n - n % 4
	for i = 1, whole, 4 do
		local a, b, c, d = byte(s, i, i + 3)
		local v = DEC[a] * 262144 + DEC[b] * 4096 + DEC[c] * 64 + DEC[d]
		k += 1
		out[k] = char(v // 65536, (v // 256) % 256, v % 256)
		if i % 524288 == 1 then
			pause()
		end
	end
	local r = n - whole
	if r >= 2 then
		local a, b, c = byte(s, whole + 1, n)
		local v = DEC[a] * 262144 + DEC[b] * 4096 + (if c then DEC[c] * 64 else 0)
		k += 1
		out[k] = if r == 2 then char(v // 65536) else char(v // 65536, (v // 256) % 256)
	end
	return concat(out)
end

-- ── what a file is ───────────────────────────────────────────────────────

function M.sniff(b: string): string?
	if sub(b, 1, 8) == "\137PNG\r\n\26\n" then
		return "png"
	elseif sub(b, 1, 3) == "\255\216\255" then
		return "jpeg"
	elseif sub(b, 1, 4) == "RIFF" and sub(b, 9, 12) == "WEBP" then
		return "webp"
	elseif sub(b, 1, 4) == "GIF8" then
		return "gif"
	end
	return nil
end

-- ── rows out, downscaled by a whole factor ───────────────────────────────

-- sink(t) takes one full-width row as 4*w byte numbers (it may reuse t).
local function row_sink(w: number, h: number, f: number)
	local ow, oh = (w + f - 1) // f, (h + f - 1) // f
	local rows = table.create(oh)
	local acc, cnt, y = nil, 0, 0
	local function put(t: { number })
		if f == 1 then
			y += 1
			rows[y] = str(t, 1, w * 4)
			return
		end
		if not acc then
			acc = table.create(ow * 5, 0)
		end
		-- premultiplied box sums: acc[o*5+1..4] = sum r*a, g*a, b*a, a; +5 = n
		for x = 0, w - 1 do
			local o = (x // f) * 5
			local i = x * 4
			local a = t[i + 4]
			acc[o + 1] += t[i + 1] * a
			acc[o + 2] += t[i + 2] * a
			acc[o + 3] += t[i + 3] * a
			acc[o + 4] += a
			acc[o + 5] += 1
		end
		cnt += 1
		if cnt == f then
			y += 1
			local o8 = table.create(ow * 4)
			for x = 0, ow - 1 do
				local o = x * 5
				local a, n = acc[o + 4], acc[o + 5]
				if a > 0 then
					o8[x * 4 + 1] = floor(acc[o + 1] / a + 0.5)
					o8[x * 4 + 2] = floor(acc[o + 2] / a + 0.5)
					o8[x * 4 + 3] = floor(acc[o + 3] / a + 0.5)
				else
					o8[x * 4 + 1], o8[x * 4 + 2], o8[x * 4 + 3] = 0, 0, 0
				end
				o8[x * 4 + 4] = floor(a / n + 0.5)
				acc[o + 1], acc[o + 2], acc[o + 3], acc[o + 4], acc[o + 5] = 0, 0, 0, 0, 0
			end
			rows[y] = str(o8, 1, ow * 4)
			cnt = 0
		end
	end
	local function finish()
		if f > 1 and cnt > 0 then
			-- (the last partial band: average what came)
			local o8 = table.create(ow * 4)
			for x = 0, ow - 1 do
				local o = x * 5
				local a, n = acc[o + 4], acc[o + 5]
				if a > 0 then
					o8[x * 4 + 1] = floor(acc[o + 1] / a + 0.5)
					o8[x * 4 + 2] = floor(acc[o + 2] / a + 0.5)
					o8[x * 4 + 3] = floor(acc[o + 3] / a + 0.5)
				else
					o8[x * 4 + 1], o8[x * 4 + 2], o8[x * 4 + 3] = 0, 0, 0
				end
				o8[x * 4 + 4] = if n > 0 then floor(a / n + 0.5) else 0
			end
			y += 1
			rows[y] = str(o8, 1, ow * 4)
			cnt = 0
		end
		while y < oh do
			y += 1
			rows[y] = string.rep("\0", ow * 4)
		end
		return { w = ow, h = oh, rows = rows, scale = f }
	end
	return put, finish
end

local function factor(w: number, h: number): number
	if w < 1 or h < 1 or w > M.MAX_SIDE or h > M.MAX_SIDE then
		fail(`This image is {w}×{h} pixels, which local editing can't read`)
	end
	local f = 1
	while (w // f) * (h // f) > M.MAX_PIXELS and f < 8 do
		f *= 2
	end
	if ((w + f - 1) // f) * ((h + f - 1) // f) > M.MAX_PIXELS * 1.1 then
		fail(`This image is {w}×{h} pixels, too large to edit locally`)
	end
	return f
end
M.factor = factor

-- ── inflate (RFC 1951), streamed to sink(string) in 64 KiB parts ──────────

local LBASE = { 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258 }
local LEXT = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0 }
local DBASE = { 1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577 }
local DEXT = { 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13 }
local CLORDER = { 16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15 }

local function reverse(code: number, len: number): number
	local r = 0
	for _ = 1, len do
		r = r * 2 + code % 2
		code = code // 2
	end
	return r
end

-- lengths[1..n] for symbols 0..n-1
local function huff(lengths: { number }, n: number)
	local count = table.create(16, 0)
	for i = 1, n do
		local l = lengths[i]
		if l > 0 then
			count[l] += 1
		end
	end
	local offs = table.create(16, 0)
	for l = 2, 15 do
		offs[l] = offs[l - 1] + count[l - 1]
	end
	local symbol = {}
	-- (canonical codes start at 0 for the shortest length)
	local first = table.create(16, 0)
	do
		local c = 0
		for l = 1, 15 do
			first[l] = c
			c = (c + count[l]) * 2
		end
	end
	local fast = {}
	local fill = table.clone(first)
	for s = 0, n - 1 do
		local l = lengths[s + 1]
		if l > 0 then
			offs[l] += 1
			symbol[offs[l]] = s
			local c = fill[l]
			fill[l] += 1
			if l <= 9 then
				local r = reverse(c, l)
				local step = P2[l]
				while r < 512 do
					fast[r] = s * 16 + l
					r += step
				end
			end
		end
	end
	return { fast = fast, count = count, symbol = symbol }
end

local fixed_lit, fixed_dist
local function fixed()
	if not fixed_lit then
		local l = table.create(288)
		for i = 1, 144 do l[i] = 8 end
		for i = 145, 256 do l[i] = 9 end
		for i = 257, 280 do l[i] = 7 end
		for i = 281, 288 do l[i] = 8 end
		fixed_lit = huff(l, 288)
		local d = table.create(30, 5)
		fixed_dist = huff(d, 30)
	end
	return fixed_lit, fixed_dist
end

function M.inflate(s: string, start: number, sink: (string) -> (), limit: number?)
	local pos, n = start, #s
	local bb, bc = 0, 0
	local out = table.create(131072, 0)
	local op = 0
	local total = 0
	local cap = limit or math.huge
	local function need(k: number)
		while bc < k do
			local b = byte(s, pos)
			if not b then
				if pos > n + 8 then
					fail("The PNG data ends early")
				end
				b = 0
			end
			pos += 1
			bb += b * P2[bc]
			bc += 8
		end
	end
	local function bits(k: number): number
		if k == 0 then
			return 0
		end
		need(k)
		local v = bb % P2[k]
		bb = (bb - v) / P2[k]
		bc -= k
		return v
	end
	local function decode(t): number
		need(15)
		local e = t.fast[bb % 512]
		if e then
			local l = e % 16
			bb = floor(bb / P2[l])
			bc -= l
			return (e - l) / 16
		end
		local count, symbol = t.count, t.symbol
		local code, first, index = 0, 0, 0
		for l = 1, 15 do
			code += bb % 2
			bb = floor(bb / 2)
			bc -= 1
			local c = count[l]
			if code - c < first then
				return symbol[index + (code - first) + 1]
			end
			index += c
			first = (first + c) * 2
			code *= 2
		end
		fail("The PNG data is damaged")
		return 0
	end
	local function flush(keep: number)
		local emit = op - keep
		if emit > 0 then
			total += emit
			if total > cap then
				fail("The PNG data is larger than its size says")
			end
			sink(str(out, 1, emit))
			table.move(out, emit + 1, op, 1)
			op = keep
			pause()
		end
	end
	repeat
		local final = bits(1)
		local kind = bits(2)
		if kind == 0 then
			local drop = bc % 8
			bits(drop)
			local len = bits(16)
			local nlen = bits(16)
			if len + nlen ~= 65535 then
				fail("The PNG data is damaged")
			end
			while len > 0 and bc >= 8 do
				op += 1
				out[op] = bits(8)
				len -= 1
			end
			if pos + len - 1 > n then
				fail("The PNG data ends early")
			end
			while len > 0 do
				local take = min(len, 4096)
				local chunk = { byte(s, pos, pos + take - 1) }
				table.move(chunk, 1, take, op + 1, out)
				op += take
				pos += take
				len -= take
				if op >= 98304 then
					flush(32768)
				end
			end
		elseif kind == 1 or kind == 2 then
			local lit, dist
			if kind == 1 then
				lit, dist = fixed()
			else
				local hlit, hdist, hclen = bits(5) + 257, bits(5) + 1, bits(4) + 4
				local cl = table.create(19, 0)
				for i = 1, hclen do
					cl[CLORDER[i] + 1] = bits(3)
				end
				local clh = huff(cl, 19)
				local lens = table.create(hlit + hdist, 0)
				local i = 1
				while i <= hlit + hdist do
					local sym = decode(clh)
					if sym < 16 then
						lens[i] = sym
						i += 1
					else
						local rep, val = 0, 0
						if sym == 16 then
							if i == 1 then
								fail("The PNG data is damaged")
							end
							val, rep = lens[i - 1], 3 + bits(2)
						elseif sym == 17 then
							rep = 3 + bits(3)
						else
							rep = 11 + bits(7)
						end
						if i + rep - 1 > hlit + hdist then
							fail("The PNG data is damaged")
						end
						for _ = 1, rep do
							lens[i] = val
							i += 1
						end
					end
				end
				local ll = table.move(lens, 1, hlit, 1, table.create(hlit))
				local dl = table.move(lens, hlit + 1, hlit + hdist, 1, table.create(hdist))
				lit, dist = huff(ll, hlit), huff(dl, hdist)
			end
			while true do
				local sym = decode(lit)
				if sym < 256 then
					op += 1
					out[op] = sym
				elseif sym == 256 then
					break
				else
					sym -= 256
					if sym > 29 then
						fail("The PNG data is damaged")
					end
					local len = LBASE[sym] + bits(LEXT[sym])
					local ds = decode(dist) + 1
					if ds > 30 then
						fail("The PNG data is damaged")
					end
					local d = DBASE[ds] + bits(DEXT[ds])
					if d > op then
						fail("The PNG data is damaged")
					end
					local from = op - d
					if d >= len then
						table.move(out, from + 1, from + len, op + 1)
						op += len
					else
						for _ = 1, len do
							op += 1
							from += 1
							out[op] = out[from]
						end
					end
				end
				if op >= 98304 then
					flush(32768)
				end
			end
		else
			fail("The PNG data is damaged")
		end
	until final == 1
	flush(0)
	return pos
end

-- ── CRC-32 and Adler-32 ──────────────────────────────────────────────────

local CRC = {}
for i = 0, 255 do
	local c = i
	for _ = 1, 8 do
		if c % 2 == 1 then
			c = bxor(0xEDB88320, rshift(c, 1))
		else
			c = rshift(c, 1)
		end
	end
	CRC[i] = c
end

function M.crc32(s: string, crc: number?): number
	local c = bxor(crc or 0, 0xFFFFFFFF)
	for i = 1, #s do
		c = bxor(CRC[band(bxor(c, byte(s, i)), 0xFF)], rshift(c, 8))
	end
	return bxor(c, 0xFFFFFFFF)
end

-- ── PNG decode ───────────────────────────────────────────────────────────

local ADAM7 = {
	{ 0, 0, 8, 8 }, { 4, 0, 8, 8 }, { 0, 4, 4, 8 }, { 2, 0, 4, 4 }, { 0, 2, 2, 4 }, { 1, 0, 2, 2 }, { 0, 1, 1, 2 },
}

function M.decode_png(s: string): any
	if sub(s, 1, 8) ~= "\137PNG\r\n\26\n" then
		fail("This isn't a PNG")
	end
	local pos = 9
	local w, h, depth, ctype, interlace
	local palette, trns = nil, nil
	local idat = {}
	while pos + 8 <= #s do
		local len = string.unpack(">I4", s, pos)
		local typ = sub(s, pos + 4, pos + 7)
		local d0 = pos + 8
		if d0 + len - 1 > #s then
			fail("The PNG ends early")
		end
		if typ == "IHDR" then
			local comp, filt
			w, h, depth, ctype, comp, filt, interlace = string.unpack(">I4I4BBBBB", s, d0)
			if comp ~= 0 or filt ~= 0 then
				fail("This PNG uses an unknown compression")
			end
		elseif typ == "PLTE" then
			palette = {}
			for i = 0, len // 3 - 1 do
				local r, g, b = byte(s, d0 + i * 3, d0 + i * 3 + 2)
				palette[i] = { r, g, b, 255 }
			end
		elseif typ == "tRNS" then
			trns = sub(s, d0, d0 + len - 1)
		elseif typ == "IDAT" then
			idat[#idat + 1] = sub(s, d0, d0 + len - 1)
		elseif typ == "IEND" then
			break
		end
		pos = d0 + len + 4
	end
	if not w then
		fail("The PNG has no header")
	end
	local chans = ({ [0] = 1, [2] = 3, [3] = 1, [4] = 2, [6] = 4 })[ctype]
	local okdepth = ({ [0] = { 1, 2, 4, 8, 16 }, [2] = { 8, 16 }, [3] = { 1, 2, 4, 8 }, [4] = { 8, 16 }, [6] = { 8, 16 } })[ctype]
	if not chans or not okdepth or not table.find(okdepth, depth) then
		fail("This PNG's colour format isn't supported")
	end
	if ctype == 3 then
		if not palette then
			fail("The PNG has no palette")
		end
		if trns then
			for i = 1, #trns do
				if palette[i - 1] then
					palette[i - 1][4] = byte(trns, i)
				end
			end
		end
	end
	local key = nil -- tRNS colour key (8-bit view)
	if trns and (ctype == 0 or ctype == 2) then
		local vals = {}
		for i = 1, #trns - 1, 2 do
			local v = string.unpack(">I2", trns, i)
			vals[#vals + 1] = if depth == 16 then v // 256 elseif depth < 8 then v * (255 // (P2[depth] - 1)) else v
		end
		key = vals
	end
	local f = factor(w, h)
	if interlace == 1 and w * h > M.MAX_PIXELS // 2 then
		fail("Interlaced PNGs over 2 megapixels can't be edited locally. Save it without interlacing.")
	end
	local bitspp = chans * depth
	local bpp = max(1, bitspp // 8)
	local scale8 = if depth < 8 then 255 // (P2[depth] - 1) else 1
	local z = concat(idat)
	idat = nil :: any
	local cmf, flg = byte(z, 1, 2)
	if not cmf or cmf % 16 ~= 8 or (cmf * 256 + flg) % 31 ~= 0 or band(flg, 32) ~= 0 then
		fail("The PNG data is damaged")
	end

	-- expands one unfiltered scanline (bytes cur[1..stride]) of `pw` pixels into rgba[1..4pw]
	local function expand(cur: { number }, pw: number, rgba: { number })
		if depth == 8 then
			if ctype == 6 then
				table.move(cur, 1, pw * 4, 1, rgba)
				return
			elseif ctype == 2 then
				for x = 0, pw - 1 do
					local r, g, b = cur[x * 3 + 1], cur[x * 3 + 2], cur[x * 3 + 3]
					rgba[x * 4 + 1], rgba[x * 4 + 2], rgba[x * 4 + 3] = r, g, b
					rgba[x * 4 + 4] = if key and r == key[1] and g == key[2] and b == key[3] then 0 else 255
				end
				return
			elseif ctype == 0 then
				for x = 0, pw - 1 do
					local v = cur[x + 1]
					rgba[x * 4 + 1], rgba[x * 4 + 2], rgba[x * 4 + 3] = v, v, v
					rgba[x * 4 + 4] = if key and v == key[1] then 0 else 255
				end
				return
			elseif ctype == 4 then
				for x = 0, pw - 1 do
					local v = cur[x * 2 + 1]
					rgba[x * 4 + 1], rgba[x * 4 + 2], rgba[x * 4 + 3], rgba[x * 4 + 4] = v, v, v, cur[x * 2 + 2]
				end
				return
			elseif ctype == 3 then
				for x = 0, pw - 1 do
					local p = palette[cur[x + 1]] or palette[0]
					rgba[x * 4 + 1], rgba[x * 4 + 2], rgba[x * 4 + 3], rgba[x * 4 + 4] = p[1], p[2], p[3], p[4]
				end
				return
			end
		end
		-- generic: samples at 8 bits
		local function sample(k: number): number -- k-th sample, 0-based
			if depth == 16 then
				return cur[k * 2 + 1]
			end
			local bit = k * depth
			local b = cur[bit // 8 + 1]
			local shift = 8 - depth - bit % 8
			return (b // P2[shift]) % P2[depth]
		end
		for x = 0, pw - 1 do
			local r, g, b, a
			if ctype == 3 then
				local p = palette[sample(x)] or palette[0]
				r, g, b, a = p[1], p[2], p[3], p[4]
			elseif ctype == 0 then
				local v = sample(x) * scale8
				r, g, b, a = v, v, v, if key and v == key[1] then 0 else 255
			elseif ctype == 4 then
				local v = sample(x * 2)
				r, g, b, a = v, v, v, sample(x * 2 + 1)
			elseif ctype == 2 then
				r, g, b = sample(x * 3), sample(x * 3 + 1), sample(x * 3 + 2)
				a = if key and r == key[1] and g == key[2] and b == key[3] then 0 else 255
			else
				r, g, b, a = sample(x * 4), sample(x * 4 + 1), sample(x * 4 + 2), sample(x * 4 + 3)
			end
			rgba[x * 4 + 1], rgba[x * 4 + 2], rgba[x * 4 + 3], rgba[x * 4 + 4] = r, g, b, a
		end
	end

	local function unfilter(ft: number, cur: { number }, prev: { number }, stride: number)
		if ft == 0 then
			return
		elseif ft == 1 then
			for i = bpp + 1, stride do
				cur[i] = (cur[i] + cur[i - bpp]) % 256
			end
		elseif ft == 2 then
			for i = 1, stride do
				cur[i] = (cur[i] + prev[i]) % 256
			end
		elseif ft == 3 then
			for i = 1, bpp do
				cur[i] = (cur[i] + prev[i] // 2) % 256
			end
			for i = bpp + 1, stride do
				cur[i] = (cur[i] + (cur[i - bpp] + prev[i]) // 2) % 256
			end
		elseif ft == 4 then
			for i = 1, bpp do
				cur[i] = (cur[i] + prev[i]) % 256
			end
			for i = bpp + 1, stride do
				local a, b, c = cur[i - bpp], prev[i], prev[i - bpp]
				local p = a + b - c
				local pa, pb, pc = math.abs(p - a), math.abs(p - b), math.abs(p - c)
				local pr = if pa <= pb and pa <= pc then a elseif pb <= pc then b else c
				cur[i] = (cur[i] + pr) % 256
			end
		else
			fail("The PNG data is damaged")
		end
	end

	-- the scanline stream: (pw, ph) per pass, each row 1 + stride bytes
	local passes = {}
	if interlace == 1 then
		for _, p in ADAM7 do
			local pw = (w - p[1] + p[3] - 1) // p[3]
			local ph = (h - p[2] + p[4] - 1) // p[4]
			if pw > 0 and ph > 0 then
				passes[#passes + 1] = { pw = pw, ph = ph, p = p }
			end
		end
	else
		passes[1] = { pw = w, ph = h }
	end
	local pi, prow = 1, 0
	local stride = (passes[1].pw * bitspp + 7) // 8
	local cur, prev = table.create(stride, 0), table.create(stride, 0)
	local rgba = table.create(w * 4, 0)
	local put, finish
	local full = nil -- interlaced: packed pixels
	if interlace == 1 then
		full = table.create(w * h, 0)
	else
		put, finish = row_sink(w, h, f)
	end
	local pend, pstart = "", 1
	local function take(chunk: string)
		if pi > #passes then
			return
		end
		if pstart > #pend then
			pend, pstart = chunk, 1
		else
			pend, pstart = sub(pend, pstart) .. chunk, 1
		end
		while pi <= #passes do
			local need = stride + 1
			if #pend - pstart + 1 < need then
				break
			end
			local ft = byte(pend, pstart)
			load(cur, pend, pstart + 1, pstart + stride, 1)
			pstart += need
			unfilter(ft, cur, prev, stride)
			local pass = passes[pi]
			expand(cur, pass.pw, rgba)
			if full then
				local p = pass.p
				local y = p[2] + prow * p[4]
				for x = 0, pass.pw - 1 do
					local i = x * 4
					full[y * w + p[1] + x * p[3] + 1] = ((rgba[i + 1] * 256 + rgba[i + 2]) * 256 + rgba[i + 3]) * 256 + rgba[i + 4]
				end
			else
				put(rgba)
			end
			cur, prev = prev, cur
			prow += 1
			if prow >= pass.ph then
				pi += 1
				prow = 0
				if pi <= #passes then
					stride = (passes[pi].pw * bitspp + 7) // 8
					for i = 1, stride do
						prev[i] = 0
					end
				end
			end
		end
	end
	local size_cap = 0
	for _, p in passes do
		size_cap += p.ph * ((p.pw * bitspp + 7) // 8 + 1)
	end
	M.inflate(z, 3, take, size_cap + 64)
	if pi <= #passes then
		fail("The PNG data ends early")
	end
	if full then
		put, finish = row_sink(w, h, f)
		local t = table.create(w * 4, 0)
		for y = 0, h - 1 do
			for x = 0, w - 1 do
				local v = full[y * w + x + 1]
				t[x * 4 + 4] = v % 256
				v = v // 256
				t[x * 4 + 3] = v % 256
				v = v // 256
				t[x * 4 + 2] = v % 256
				t[x * 4 + 1] = v // 256
			end
			put(t)
		end
	end
	local img = finish()
	img.source_w, img.source_h = w, h
	return img
end

-- ── PNG encode (filters chosen per row, fixed-Huffman LZ77) ──────────────

local LIT_CODE, LIT_LEN = {}, {}
for s = 0, 287 do
	local code, len
	if s < 144 then
		code, len = 0x30 + s, 8
	elseif s < 256 then
		code, len = 0x190 + s - 144, 9
	elseif s < 280 then
		code, len = s - 256, 7
	else
		code, len = 0xC0 + s - 280, 8
	end
	LIT_CODE[s], LIT_LEN[s] = reverse(code, len), len
end
local DIST_CODE = {}
for d = 0, 29 do
	DIST_CODE[d] = reverse(d, 5)
end
local LEN_SYM, LEN_EXTRA, LEN_EB = {}, {}, {}
for i = 1, 29 do
	local base, eb = LBASE[i], LEXT[i]
	local top = if i == 29 then 258 else LBASE[i + 1] - 1
	if i == 28 then
		top = 257
	end
	for l = base, top do
		LEN_SYM[l], LEN_EXTRA[l], LEN_EB[l] = 256 + i, l - base, eb
	end
end
LEN_SYM[258], LEN_EXTRA[258], LEN_EB[258] = 285, 0, 0

local function dist_index(d: number): number
	local lo, hi = 1, 30
	while lo < hi do
		local mid = (lo + hi + 1) // 2
		if DBASE[mid] <= d then
			lo = mid
		else
			hi = mid - 1
		end
	end
	return lo
end

function M.deflate(raw: string): string
	local n = #raw
	local parts = {}
	local ob = table.create(70000, 0)
	local oc = 0
	local bb, bc = 0, 0
	local function put(v: number, k: number)
		bb += v * P2[bc]
		bc += k
		while bc >= 8 do
			local b = bb % 256
			oc += 1
			ob[oc] = b
			bb = (bb - b) / 256
			bc -= 8
		end
	end
	put(1, 1) -- final
	put(1, 2) -- fixed Huffman
	local head = table.create(65536, 0)
	local i = 1
	while i <= n do
		local b1, b2, b3 = byte(raw, i, i + 2)
		local matched = 0
		local cand = 0
		if b3 then
			local hsh = (b1 * 1031 + b2 * 37 + b3) % 65536 + 1
			cand = head[hsh]
			head[hsh] = i
			if cand > 0 and i - cand <= 32768 and byte(raw, cand) == b1 and byte(raw, cand + 1) == b2 and byte(raw, cand + 2) == b3 then
				local len = 3
				local lim = min(258, n - i + 1)
				while len < lim and byte(raw, cand + len) == byte(raw, i + len) do
					len += 1
				end
				matched = len
			end
		end
		if matched >= 3 then
			local sym = LEN_SYM[matched]
			put(LIT_CODE[sym], LIT_LEN[sym])
			if LEN_EB[matched] > 0 then
				put(LEN_EXTRA[matched], LEN_EB[matched])
			end
			local d = i - cand
			local di = dist_index(d)
			put(DIST_CODE[di - 1], 5)
			if DEXT[di] > 0 then
				put(d - DBASE[di], DEXT[di])
			end
			-- (a few positions inside the match go in the table too)
			local last_i = min(i + matched - 1, n - 2)
			local k = i + 1
			while k <= last_i and k <= i + 3 do
				local c1, c2, c3 = byte(raw, k, k + 2)
				head[(c1 * 1031 + c2 * 37 + c3) % 65536 + 1] = k
				k += 1
			end
			i += matched
		else
			put(LIT_CODE[b1], LIT_LEN[b1])
			i += 1
		end
		if oc >= 65536 then
			parts[#parts + 1] = str(ob, 1, oc)
			oc = 0
			pause()
		end
	end
	put(LIT_CODE[256], LIT_LEN[256])
	if bc > 0 then
		put(0, 8 - bc)
	end
	parts[#parts + 1] = str(ob, 1, oc)
	return concat(parts)
end

local function chunk(typ: string, data: string): string
	return string.pack(">I4", #data) .. typ .. data .. string.pack(">I4", M.crc32(typ .. data))
end

-- rows: RGBA strings. Fully transparent pixels should already be zeroed.
function M.encode_png(img: any): string
	local w, h, rows = img.w, img.h, img.rows
	local stride = w * 4
	local cur, prev = table.create(stride, 0), table.create(stride, 0)
	local sub_t, up_t = table.create(stride + 1, 0), table.create(stride + 1, 0)
	local lines = table.create(h)
	local a1, a2 = 1, 0
	for y = 1, h do
		load(cur, rows[y], 1, stride, 1)
		local ss, su = 0, 0
		sub_t[1], up_t[1] = 1, 2
		for i = 1, stride do
			local v = cur[i]
			local s = (v - (if i > 4 then cur[i - 4] else 0)) % 256
			local u = (v - prev[i]) % 256
			sub_t[i + 1], up_t[i + 1] = s, u
			ss += if s < 128 then s else 256 - s
			su += if u < 128 then u else 256 - u
		end
		local t = if su < ss then up_t else sub_t
		for i = 1, stride + 1 do
			local v = t[i]
			a1 = (a1 + v) % 65521
			a2 = (a2 + a1) % 65521
		end
		lines[y] = str(t, 1, stride + 1)
		cur, prev = prev, cur
		if y % 16 == 0 then
			pause()
		end
	end
	local raw = concat(lines)
	lines = nil :: any
	local z = "\120\1" .. M.deflate(raw) .. string.pack(">I4", a2 * 65536 + a1)
	return "\137PNG\r\n\26\n"
		.. chunk("IHDR", string.pack(">I4I4BBBBB", w, h, 8, 6, 0, 0, 0))
		.. chunk("IDAT", z)
		.. chunk("IEND", "")
end

-- ── JPEG decode (baseline and progressive Huffman) ───────────────────────

local ZZ = {
	0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
	28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61,
	54, 47, 55, 62, 63,
}
local AAN = { 1.0, 1.387039845, 1.306562965, 1.175875602, 1.0, 0.785694958, 0.541196100, 0.275899379 }

local function jhuff(counts: { number }, vals: { number })
	local fast = {}
	local maxcode, valptr, mincode = {}, {}, {}
	local code, k = 0, 1
	for l = 1, 16 do
		local c = counts[l]
		valptr[l] = k
		mincode[l] = code
		if l <= 9 then
			for j = 0, c - 1 do
				local cc = code + j
				local shift = 9 - l
				local base = cc * P2[shift]
				for f = 0, P2[shift] - 1 do
					fast[base + f] = vals[k + j] * 32 + l
				end
			end
		end
		code += c
		k += c
		maxcode[l] = if c > 0 then code - 1 else -1
		code *= 2
	end
	return { fast = fast, maxcode = maxcode, valptr = valptr, mincode = mincode, vals = vals }
end

local function idct(blk: { number }, q: { number }, out: { number }, ostride: number, obase: number, ws: { number })
	for c = 0, 7 do
		-- columns
		local i0, i1, i2, i3 = blk[c + 1], blk[c + 9], blk[c + 17], blk[c + 25]
		local i4, i5, i6, i7 = blk[c + 33], blk[c + 41], blk[c + 49], blk[c + 57]
		if i1 == 0 and i2 == 0 and i3 == 0 and i4 == 0 and i5 == 0 and i6 == 0 and i7 == 0 then
			local dc = i0 * q[c + 1]
			ws[c + 1], ws[c + 9], ws[c + 17], ws[c + 25], ws[c + 33], ws[c + 41], ws[c + 49], ws[c + 57] = dc, dc, dc, dc, dc, dc, dc, dc
		else
			local t0, t1, t2, t3 = i0 * q[c + 1], i2 * q[c + 17], i4 * q[c + 33], i6 * q[c + 49]
			local t10, t11 = t0 + t2, t0 - t2
			local t13 = t1 + t3
			local t12 = (t1 - t3) * 1.414213562 - t13
			t0, t3 = t10 + t13, t10 - t13
			t1, t2 = t11 + t12, t11 - t12
			local t4, t5, t6, t7 = i1 * q[c + 9], i3 * q[c + 25], i5 * q[c + 41], i7 * q[c + 57]
			local z13, z10, z11, z12 = t6 + t5, t6 - t5, t4 + t7, t4 - t7
			t7 = z11 + z13
			local t11b = (z11 - z13) * 1.414213562
			local z5 = (z10 + z12) * 1.847759065
			local t10b = 1.082392200 * z12 - z5
			local t12b = -2.613125930 * z10 + z5
			t6 = t12b - t7
			t5 = t11b - t6
			t4 = t10b + t5
			ws[c + 1], ws[c + 57] = t0 + t7, t0 - t7
			ws[c + 9], ws[c + 49] = t1 + t6, t1 - t6
			ws[c + 17], ws[c + 41] = t2 + t5, t2 - t5
			ws[c + 33], ws[c + 25] = t3 + t4, t3 - t4
		end
	end
	for r = 0, 7 do
		local b = r * 8
		local t0, t1, t2, t3 = ws[b + 1], ws[b + 3], ws[b + 5], ws[b + 7]
		local t10, t11 = t0 + t2, t0 - t2
		local t13 = t1 + t3
		local t12 = (t1 - t3) * 1.414213562 - t13
		t0, t3 = t10 + t13, t10 - t13
		t1, t2 = t11 + t12, t11 - t12
		local t4, t5, t6, t7 = ws[b + 2], ws[b + 4], ws[b + 6], ws[b + 8]
		local z13, z10, z11, z12 = t6 + t5, t6 - t5, t4 + t7, t4 - t7
		t7 = z11 + z13
		local t11b = (z11 - z13) * 1.414213562
		local z5 = (z10 + z12) * 1.847759065
		local t10b = 1.082392200 * z12 - z5
		local t12b = -2.613125930 * z10 + z5
		t6 = t12b - t7
		t5 = t11b - t6
		t4 = t10b + t5
		local o = obase + r * ostride
		local v
		v = floor((t0 + t7) / 8 + 128.5); out[o + 1] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t1 + t6) / 8 + 128.5); out[o + 2] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t2 + t5) / 8 + 128.5); out[o + 3] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t3 - t4) / 8 + 128.5); out[o + 4] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t3 + t4) / 8 + 128.5); out[o + 5] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t2 - t5) / 8 + 128.5); out[o + 6] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t1 - t6) / 8 + 128.5); out[o + 7] = if v < 0 then 0 elseif v > 255 then 255 else v
		v = floor((t0 - t7) / 8 + 128.5); out[o + 8] = if v < 0 then 0 elseif v > 255 then 255 else v
	end
end

local function exif_orientation(s: string, d0: number, len: number): number
	if sub(s, d0, d0 + 5) ~= "Exif\0\0" then
		return 1
	end
	local t = d0 + 6
	local order = sub(s, t, t + 1)
	local fmt2, fmt4
	if order == "II" then
		fmt2, fmt4 = "<I2", "<I4"
	elseif order == "MM" then
		fmt2, fmt4 = ">I2", ">I4"
	else
		return 1
	end
	local ok, o = pcall(function()
		local ifd = t + string.unpack(fmt4, s, t + 4)
		local count = string.unpack(fmt2, s, ifd)
		for i = 0, count - 1 do
			local e = ifd + 2 + i * 12
			if e + 12 > d0 + len then
				break
			end
			if string.unpack(fmt2, s, e) == 0x0112 then
				return string.unpack(fmt2, s, e + 8)
			end
		end
		return 1
	end)
	return if ok and type(o) == "number" and o >= 1 and o <= 8 then o else 1
end

function M.decode_jpeg(s: string): any
	local n = #s
	local pos = 3
	local qt = {}
	local hts = {} -- [class*16 + id]
	local frame = nil
	local restart = 0
	local adobe = nil
	local orient = 1
	local eobrun = 0
	local progressive = false
	local coeffs = nil -- progressive / non-interleaved: per component block arrays
	local function u16(p: number): number
		return byte(s, p) * 256 + byte(s, p + 1)
	end

	local function prepare(fr)
		local hmax, vmax = 1, 1
		for _, c in fr.comps do
			hmax, vmax = max(hmax, c.h), max(vmax, c.v)
		end
		fr.hmax, fr.vmax = hmax, vmax
		fr.mcux = (fr.w + 8 * hmax - 1) // (8 * hmax)
		fr.mcuy = (fr.h + 8 * vmax - 1) // (8 * vmax)
		for _, c in fr.comps do
			c.bw = (math.ceil(fr.w * c.h / hmax) + 7) // 8 -- blocks in the component itself
			c.bh = (math.ceil(fr.h * c.v / vmax) + 7) // 8
			c.bpl = fr.mcux * c.h -- padded blocks per line
			c.bpc = fr.mcuy * c.v
			c.pred = 0
		end
	end

	-- output: rows of the whole picture via the row sink
	local put, finish, f
	local function color_rows(fr, y0: number, y1: number, planes, pstride: number, pbase_y: number)
		-- planes[ci] = sample array for the current band, `pstride` wide per component, rows from pbase_y
		local w = fr.w
		local t = table.create(w * 4, 255)
		local nc = #fr.comps
		local transform = if nc == 3 then (adobe == nil or adobe ~= 0) else (nc == 4 and adobe == 2)
		for y = y0, y1 do
			for ci, c in fr.comps do
				c.rowbase = (((y - pbase_y) * c.v) // fr.vmax) * c.pw
				c.xs = c.h / fr.hmax
			end
			if nc == 1 then
				local c = fr.comps[1]
				local p, rb = planes[1], c.rowbase
				for x = 0, w - 1 do
					local v = p[rb + (x * c.h) // fr.hmax + 1]
					t[x * 4 + 1], t[x * 4 + 2], t[x * 4 + 3] = v, v, v
				end
			else
				local c1, c2, c3 = fr.comps[1], fr.comps[2], fr.comps[3]
				local p1, p2, p3 = planes[1], planes[2], planes[3]
				local h1, h2, h3, hm = c1.h, c2.h, c3.h, fr.hmax
				local r1, r2, r3 = c1.rowbase + 1, c2.rowbase + 1, c3.rowbase + 1
				local c4, p4, h4, r4 = fr.comps[4], planes[4], nil, nil
				if c4 then
					h4, r4 = c4.h, c4.rowbase + 1
				end
				for x = 0, w - 1 do
					local Y, Cb, Cr = p1[r1 + (x * h1) // hm], p2[r2 + (x * h2) // hm], p3[r3 + (x * h3) // hm]
					local r, g, b
					if transform then
						Cb -= 128
						Cr -= 128
						r = Y + 1.402 * Cr
						g = Y - 0.344136 * Cb - 0.714136 * Cr
						b = Y + 1.772 * Cb
					else
						r, g, b = Y, Cb, Cr
					end
					if c4 then
						local k = p4[r4 + (x * h4) // hm]
						-- (Adobe CMYK is stored inverted)
						r, g, b = r * k / 255, g * k / 255, b * k / 255
					end
					r, g, b = floor(r + 0.5), floor(g + 0.5), floor(b + 0.5)
					t[x * 4 + 1] = if r < 0 then 0 elseif r > 255 then 255 else r
					t[x * 4 + 2] = if g < 0 then 0 elseif g > 255 then 255 else g
					t[x * 4 + 3] = if b < 0 then 0 elseif b > 255 then 255 else b
				end
			end
			put(t)
		end
	end

	-- one MCU row of IDCT output for every component: planes sized pw x (8*v)
	local ws = table.create(64, 0)
	local function band_from(fr, my: number, get: (c: any, bx: number, by: number) -> { number })
		local planes = {}
		for ci, c in fr.comps do
			c.pw = c.bpl * 8
			local plane = c.plane
			if not plane then
				plane = table.create(c.pw * c.v * 8, 0)
				c.plane = plane
			end
			for vy = 0, c.v - 1 do
				local by = my * c.v + vy
				for bx = 0, c.bpl - 1 do
					local blk = get(c, bx, by)
					idct(blk, c.dq, plane, c.pw, vy * 8 * c.pw + bx * 8, ws)
				end
			end
			planes[ci] = plane
		end
		local y0 = my * 8 * fr.vmax
		local y1 = min(fr.h - 1, y0 + 8 * fr.vmax - 1)
		if y0 <= y1 then
			color_rows(fr, y0, y1, planes, 0, y0)
		end
		pause()
	end

	-- bit reader over entropy-coded data
	local bb, bc = 0, 0
	local marker_hit = false
	local function reset_bits()
		bb, bc = 0, 0
		marker_hit = false
	end
	local function fill()
		while bc <= 24 do
			local b = 0
			if not marker_hit then
				b = byte(s, pos) or 0
				if b == 0xFF then
					local nx = byte(s, pos + 1)
					if nx == 0 then
						pos += 2
					elseif nx == 0xFF then
						pos += 1 -- (fill bytes)
						b = 0xFF
					else
						marker_hit = true
						b = 0
					end
				else
					pos += 1
				end
				if pos > n + 1 then
					marker_hit = true
				end
			end
			bb = bb * 256 + b
			bc += 8
		end
	end
	local function getbits(k: number): number
		if k == 0 then
			return 0
		end
		if bc < k then
			fill()
		end
		bc -= k
		local v = floor(bb / P2[bc])
		bb -= v * P2[bc]
		return v
	end
	local function getbit(): number
		return getbits(1)
	end
	local function hdecode(t): number
		if bc < 16 then
			fill()
		end
		local look = floor(bb / P2[bc - 9])
		local e = t.fast[look]
		if e then
			local l = e % 32
			bc -= l
			bb = bb % P2[bc]
			return (e - l) / 32
		end
		for l = 10, 16 do
			local code = floor(bb / P2[bc - l])
			if code <= t.maxcode[l] then
				bc -= l
				bb = bb % P2[bc]
				return t.vals[t.valptr[l] + code - t.mincode[l]]
			end
		end
		fail("The JPEG data is damaged")
		return 0
	end
	local function extend(v: number, k: number): number
		if k == 0 then
			return 0
		end
		if v < P2[k - 1] then
			return v - P2[k] + 1
		end
		return v
	end

	local blk = table.create(64, 0)
	local function decode_baseline(c, out: { number })
		for i = 1, 64 do
			out[i] = 0
		end
		local t = hdecode(c.dct)
		local diff = if t == 0 then 0 else extend(getbits(t), t)
		c.pred += diff
		out[1] = c.pred
		local k = 2
		local act = c.act
		while k <= 64 do
			local rs = hdecode(act)
			local r, sz = rs // 16, rs % 16
			if sz == 0 then
				if r ~= 15 then
					break
				end
				k += 16
			else
				k += r
				if k > 64 then
					fail("The JPEG data is damaged")
				end
				out[ZZ[k] + 1] = extend(getbits(sz), sz)
				k += 1
			end
		end
	end

	local function prog_block(c, out: { number }, off: number, ss: number, se: number, ah: number, al: number)
		if ss == 0 then
			if ah == 0 then
				local t = hdecode(c.dct)
				local diff = if t == 0 then 0 else extend(getbits(t), t)
				c.pred += diff
				out[off + 1] = c.pred * P2[al]
			elseif getbit() == 1 then
				out[off + 1] += P2[al]
			end
			return
		end
		if ah == 0 then
			if eobrun > 0 then
				eobrun -= 1
				return
			end
			local k = ss
			while k <= se do
				local rs = hdecode(c.act)
				local r, sz = rs // 16, rs % 16
				if sz == 0 then
					if r < 15 then
						eobrun = P2[r] - 1 + getbits(r)
						break
					end
					k += 16
				else
					k += r
					if k > 63 then
						fail("The JPEG data is damaged")
					end
					out[off + ZZ[k + 1] + 1] = extend(getbits(sz), sz) * P2[al]
					k += 1
				end
			end
			return
		end
		local bit = P2[al]
		local function refine(i: number)
			local v = out[i]
			if getbit() == 1 and band(v, bit) == 0 then
				out[i] = if v > 0 then v + bit else v - bit
			end
		end
		if eobrun > 0 then
			eobrun -= 1
			for k = ss, se do
				local i = off + ZZ[k + 1] + 1
				if out[i] ~= 0 then
					refine(i)
				end
			end
			return
		end
		local k = ss
		repeat
			local rs = hdecode(c.act)
			local r, sz = rs // 16, rs % 16
			local sv = 0
			if sz == 0 then
				if r < 15 then
					eobrun = P2[r] - 1
					if r > 0 then
						eobrun += getbits(r)
					end
					r = 64
				end
			else
				sv = if getbit() == 1 then bit else -bit
			end
			while k <= se do
				local i = off + ZZ[k + 1] + 1
				k += 1
				if out[i] ~= 0 then
					refine(i)
				else
					if r == 0 then
						if sv ~= 0 then
							out[i] = sv
						end
						break
					end
					r -= 1
				end
			end
		until k > se
	end

	local function find_marker()
		-- skip to the next marker (after entropy data)
		while pos <= n do
			if byte(s, pos) == 0xFF then
				local nx = byte(s, pos + 1)
				if nx and nx ~= 0 and not (nx >= 0xD0 and nx <= 0xD7) and nx ~= 0xFF then
					return
				end
			end
			pos += 1
		end
	end

	local function expect_restart()
		-- align and consume RSTn
		reset_bits()
		while pos <= n and byte(s, pos) ~= 0xFF do
			pos += 1
		end
		local nx = byte(s, pos + 1)
		if nx and nx >= 0xD0 and nx <= 0xD7 then
			pos += 2
		end
		eobrun = 0
		for _, c in frame.comps do
			c.pred = 0
		end
	end

	local function scan(d0: number, len: number)
		local fr = frame
		if not fr then
			fail("The JPEG data is damaged")
		end
		local ns = byte(s, d0)
		local sc = {}
		for i = 0, ns - 1 do
			local id, tb = byte(s, d0 + 1 + i * 2, d0 + 2 + i * 2)
			local comp
			for _, c in fr.comps do
				if c.id == id then
					comp = c
				end
			end
			if not comp then
				fail("The JPEG data is damaged")
			end
			comp.dct = hts[tb // 16]
			comp.act = hts[16 + tb % 16]
			sc[#sc + 1] = comp
		end
		local p = d0 + 1 + ns * 2
		local ss, se, a = byte(s, p, p + 2)
		local ah, al = a // 16, a % 16
		pos = d0 + len - 2
		reset_bits()
		eobrun = 0
		for _, c in sc do
			c.pred = 0
			if (ss == 0 and ah == 0 and not c.dct) or (se > 0 and not c.act) then
				fail("The JPEG is missing a Huffman table")
			end
		end
		local interleaved = #sc > 1
		local count = 0
		local function tick()
			if restart > 0 then
				count += 1
				if count % restart == 0 then
					expect_restart()
				end
			end
		end
		if not coeffs and not progressive and interleaved and #sc == #fr.comps then
			-- streamed baseline: decode and emit an MCU row at a time
			local rowblocks = {}
			for _, c in fr.comps do
				local cnt = c.bpl * c.v
				local list = table.create(cnt)
				for i = 1, cnt do
					list[i] = table.create(64, 0)
				end
				rowblocks[c] = list
			end
			for my = 0, fr.mcuy - 1 do
				for mx = 0, fr.mcux - 1 do
					for _, c in sc do
						local list = rowblocks[c]
						for vy = 0, c.v - 1 do
							for hx = 0, c.h - 1 do
								decode_baseline(c, list[vy * c.bpl + mx * c.h + hx + 1])
							end
						end
					end
					tick()
				end
				band_from(fr, my, function(c, bx, by)
					return rowblocks[c][(by % c.v) * c.bpl + bx + 1]
				end)
			end
			fr.emitted = true
			find_marker()
			return
		end
		-- stored coefficients
		if not coeffs then
			if fr.w * fr.h > M.MAX_PROGRESSIVE then
				fail(`This {if progressive then "progressive" else "multi-scan"} JPEG is {fr.w}×{fr.h}. Local editing reads these up to 3 megapixels; save it as a PNG or baseline colour JPEG.`)
			end
			coeffs = {}
			for _, c in fr.comps do
				coeffs[c] = table.create(c.bpl * c.bpc * 64, 0)
			end
		end
		local function one(c, bx: number, by: number)
			local store = coeffs[c]
			local off = (by * c.bpl + bx) * 64
			if progressive then
				prog_block(c, store, off, ss, se, ah, al)
			else
				decode_baseline(c, blk)
				table.move(blk, 1, 64, off + 1, store)
			end
		end
		if interleaved then
			for my = 0, fr.mcuy - 1 do
				for mx = 0, fr.mcux - 1 do
					for _, c in sc do
						for vy = 0, c.v - 1 do
							for hx = 0, c.h - 1 do
								one(c, mx * c.h + hx, my * c.v + vy)
							end
						end
					end
					tick()
				end
				pause()
			end
		else
			local c = sc[1]
			for by = 0, c.bh - 1 do
				for bx = 0, c.bw - 1 do
					one(c, bx, by)
					tick()
				end
				pause()
			end
		end
		find_marker()
	end

	if sub(s, 1, 2) ~= "\255\216" then
		fail("This isn't a JPEG")
	end
	while pos < n do
		if byte(s, pos) ~= 0xFF then
			pos += 1
			continue
		end
		local m = byte(s, pos + 1)
		if m == 0xFF then
			pos += 1
			continue
		end
		pos += 2
		if m == 0xD8 or (m >= 0xD0 and m <= 0xD7) or m == 0x01 then
			continue
		end
		if m == 0xD9 then
			break
		end
		local len = u16(pos)
		local d0 = pos + 2
		local dend = pos + len
		if m == 0xDB then
			local p = d0
			while p < dend do
				local pq, id = byte(s, p) // 16, byte(s, p) % 16
				p += 1
				local t = table.create(64, 0)
				for k = 1, 64 do
					if pq == 0 then
						t[ZZ[k] + 1] = byte(s, p)
						p += 1
					else
						t[ZZ[k] + 1] = u16(p)
						p += 2
					end
				end
				qt[id] = t
			end
		elseif m == 0xC4 then
			local p = d0
			while p < dend do
				local tc = byte(s, p)
				local counts, total = {}, 0
				for l = 1, 16 do
					counts[l] = byte(s, p + l)
					total += counts[l]
				end
				local vals = { byte(s, p + 17, p + 16 + total) }
				hts[(tc // 16) * 16 + tc % 16] = jhuff(counts, vals)
				p += 17 + total
			end
		elseif m == 0xC0 or m == 0xC1 or m == 0xC2 then
			progressive = m == 0xC2
			local prec = byte(s, d0)
			if prec ~= 8 then
				fail("This JPEG uses 12-bit samples, which local editing can't read")
			end
			local h, w, nc = u16(d0 + 1), u16(d0 + 3), byte(s, d0 + 5)
			if nc ~= 1 and nc ~= 3 and nc ~= 4 then
				fail("This JPEG's colour format isn't supported")
			end
			local comps = {}
			for i = 0, nc - 1 do
				local id, hv, tq = byte(s, d0 + 6 + i * 3, d0 + 8 + i * 3)
				comps[#comps + 1] = { id = id, h = hv // 16, v = hv % 16, tq = tq }
			end
			frame = { w = w, h = h, comps = comps }
			prepare(frame)
			f = factor(w, h)
			put, finish = row_sink(w, h, f)
		elseif m >= 0xC3 and m <= 0xCF and m ~= 0xC4 and m ~= 0xC8 and m ~= 0xCC then
			fail("This JPEG uses lossless or arithmetic coding, which local editing can't read")
		elseif m == 0xDD then
			restart = u16(d0)
		elseif m == 0xE1 then
			if orient == 1 then
				orient = exif_orientation(s, d0, len - 2)
			end
		elseif m == 0xEE then
			if sub(s, d0, d0 + 4) == "Adobe" then
				adobe = byte(s, d0 + 11)
			end
		elseif m == 0xDA then
			if not frame then
				fail("The JPEG data is damaged")
			end
			for _, c in frame.comps do
				local q = qt[c.tq]
				if not q then
					fail("The JPEG is missing a quantization table")
				end
				local dq = table.create(64)
				for r = 0, 7 do
					for col = 0, 7 do
						dq[r * 8 + col + 1] = q[r * 8 + col + 1] * AAN[r + 1] * AAN[col + 1]
					end
				end
				c.dq = dq
			end
			scan(d0, len)
			continue
		end
		pos = dend
	end
	if not frame then
		fail("The JPEG has no image")
	end
	if not frame.emitted then
		if not coeffs then
			fail("The JPEG has no image data")
		end
		for my = 0, frame.mcuy - 1 do
			band_from(frame, my, function(c, bx, by)
				local store = coeffs[c]
				local off = (by * c.bpl + bx) * 64
				table.move(store, off + 1, off + 64, 1, blk)
				return blk
			end)
		end
	end
	coeffs = nil
	local img = finish()
	img.source_w, img.source_h = frame.w, frame.h
	if orient ~= 1 then
		img = M.orient(img, orient)
	end
	return img
end

-- EXIF orientation 2..8 applied to the pixels.
function M.orient(img: any, o: number): any
	local w, h, rows = img.w, img.h, img.rows
	local swap = o >= 5
	local nw, nh = if swap then h else w, if swap then w else h
	local out = table.create(nh)
	local t = table.create(nw * 4, 0)
	for y = 0, nh - 1 do
		for x = 0, nw - 1 do
			local sx, sy
			if o == 2 then
				sx, sy = w - 1 - x, y
			elseif o == 3 then
				sx, sy = w - 1 - x, h - 1 - y
			elseif o == 4 then
				sx, sy = x, h - 1 - y
			elseif o == 5 then
				sx, sy = y, x
			elseif o == 6 then
				sx, sy = y, h - 1 - x
			elseif o == 7 then
				sx, sy = w - 1 - y, h - 1 - x
			else
				sx, sy = w - 1 - y, x
			end
			local row = rows[sy + 1]
			local i = sx * 4
			t[x * 4 + 1], t[x * 4 + 2], t[x * 4 + 3], t[x * 4 + 4] = byte(row, i + 1, i + 4)
		end
		out[y + 1] = str(t, 1, nw * 4)
		if y % 32 == 0 then
			pause()
		end
	end
	return { w = nw, h = nh, rows = out, scale = img.scale, source_w = img.source_w, source_h = img.source_h }
end

-- Any supported picture from its bytes.
function M.decode(bytes: string): any
	local kind = M.sniff(bytes)
	if kind == "png" then
		return M.decode_png(bytes)
	elseif kind == "jpeg" then
		return M.decode_jpeg(bytes)
	elseif kind == "webp" then
		fail("Local editing reads PNG and JPEG. Convert this WebP to PNG, then try again.")
	elseif kind == "gif" then
		fail("Animated GIFs can't be edited locally. Use a PNG or JPEG.")
	end
	fail("This file isn't a PNG or JPEG")
	return nil
end

return M
