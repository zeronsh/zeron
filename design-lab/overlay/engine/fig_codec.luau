--!nocheck
-- Byte codecs for Figma files, pure Luau over strings (the service VM has no
-- `buffer` library): ZIP members, DEFLATE (raw or zlib), Zstandard frames and
-- base64. Every decoder takes an optional `yield` called every few hundred KB
-- so a large file never holds the service past its time slice.
local M = {}

local byte, char, sub = string.byte, string.char, string.sub
local band = bit32.band
local unpack = table.unpack

local P2 = {}
for i = 0, 53 do
	P2[i] = 2 ^ i
end

local function fail(msg: string): never
	error("bad_file: " .. msg, 0)
end
M.fail = fail

-- ── output buffer ───────────────────────────────────────────────────────
-- Bytes as fixed 64 KiB string pieces plus the open piece as numbers, so a
-- 30 MB result never sits in a table of numbers (16 bytes each in Luau).
local PIECE = 65536

local Out = {}
Out.__index = Out

local function newOut(limit: number?, yield)
	return setmetatable({ pieces = {}, cur = table.create(PIECE), n = 0, done = 0, limit = limit or 512 * 1048576, yield = yield, tick = 0 }, Out)
end

function Out:flush()
	local cur, n = self.cur, self.n
	local parts = table.create(n // 4096 + 1)
	for i = 1, n, 4096 do
		parts[#parts + 1] = char(unpack(cur, i, math.min(n, i + 4095)))
	end
	self.pieces[#self.pieces + 1] = table.concat(parts)
	self.done += n
	self.n = 0
	if self.done > self.limit then
		fail("decompressed data is larger than " .. (self.limit // 1048576) .. " MB")
	end
	self.tick += 1
	if self.yield and self.tick % 4 == 0 then
		self.yield()
	end
end

function Out:push(b: number)
	local n = self.n + 1
	self.cur[n] = b
	self.n = n
	if n == PIECE then
		self:flush()
	end
end

function Out:size(): number
	return self.done + self.n
end

-- Copies `len` bytes starting `dist` bytes back (overlap allowed).
function Out:copy(dist: number, len: number)
	local total = self.done + self.n
	if dist < 1 or dist > total then
		fail("back reference before the start of the data")
	end
	local s = total - dist
	local pieces = self.pieces
	for _ = 1, len do
		local done = self.done
		local b
		if s >= done then
			b = self.cur[s - done + 1]
		else
			b = byte(pieces[s // PIECE + 1], s % PIECE + 1)
		end
		local n = self.n + 1
		self.cur[n] = b
		self.n = n
		if n == PIECE then
			self:flush()
		end
		s += 1
	end
end

-- Appends a string slice quickly.
function Out:append(str: string, i: number, j: number)
	while i <= j do
		local room = PIECE - self.n
		local k = math.min(j, i + room - 1, i + 3999)
		local cur, n = self.cur, self.n
		local vals = { byte(str, i, k) }
		for q = 1, #vals do
			cur[n + q] = vals[q]
		end
		self.n = n + #vals
		if self.n == PIECE then
			self:flush()
		end
		i = k + 1
	end
end

function Out:result(): string
	if self.n > 0 then
		self:flush()
	end
	return table.concat(self.pieces)
end

M.newOut = newOut

-- ── DEFLATE (RFC 1951) ──────────────────────────────────────────────────
local LBASE = { 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258 }
local LEXT = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0 }
local DBASE = { 1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577 }
local DEXT = { 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13 }
local CLORDER = { 16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15 }

-- Canonical Huffman as a lookup keyed by (length, code): `fast` maps the
-- bit-reversed 9-bit prefix; longer codes fall back to `count`/`symbol`.
local function huffman(lengths, n)
	local count = table.create(16, 0)
	count[0] = 0
	for i = 0, n - 1 do
		local l = lengths[i] or 0
		count[l] = (count[l] or 0) + 1
	end
	count[0] = 0
	local offs = { [1] = 0 }
	for l = 1, 15 do
		offs[l + 1] = offs[l] + (count[l] or 0)
	end
	local symbol = {}
	for i = 0, n - 1 do
		local l = lengths[i] or 0
		if l ~= 0 then
			symbol[offs[l]] = i
			offs[l] += 1
		end
	end
	return { count = count, symbol = symbol }
end

local function inflate_into(src: string, pos: number, out, stopAt: number?)
	local bitbuf, bitcnt = 0, 0
	local len = #src
	local function need(n)
		while bitcnt < n do
			local b = byte(src, pos)
			if not b then
				fail("truncated DEFLATE stream")
			end
			pos += 1
			bitbuf += b * P2[bitcnt]
			bitcnt += 8
		end
	end
	local function bits(n)
		if n == 0 then
			return 0
		end
		need(n)
		local p = P2[n]
		local v = bitbuf % p
		bitbuf = (bitbuf - v) / p
		bitcnt -= n
		return v
	end
	local function decode(h)
		local code, first, index = 0, 0, 0
		local count, symbol = h.count, h.symbol
		for l = 1, 15 do
			if bitcnt == 0 then
				need(1)
			end
			local b = bitbuf % 2
			bitbuf = (bitbuf - b) / 2
			bitcnt -= 1
			code += b
			local c = count[l] or 0
			if code - c < first then
				return symbol[index + (code - first)]
			end
			index += c
			first = (first + c) * 2
			code *= 2
		end
		return fail("bad Huffman code in DEFLATE stream")
	end
	local fixedL, fixedD
	repeat
		local final = bits(1)
		local typ = bits(2)
		if typ == 0 then
			bitbuf, bitcnt = 0, 0
			local a, b, c, d = byte(src, pos, pos + 3)
			if not d then
				fail("truncated stored block")
			end
			local n = a + b * 256
			if n ~= 65535 - (c + d * 256) then
				fail("stored block length mismatch")
			end
			pos += 4
			if pos + n - 1 > len then
				fail("truncated stored block")
			end
			out:append(src, pos, pos + n - 1)
			pos += n
		elseif typ == 1 or typ == 2 then
			local lit, dist
			if typ == 1 then
				if not fixedL then
					local l = {}
					for i = 0, 143 do l[i] = 8 end
					for i = 144, 255 do l[i] = 9 end
					for i = 256, 279 do l[i] = 7 end
					for i = 280, 287 do l[i] = 8 end
					fixedL = huffman(l, 288)
					local d = {}
					for i = 0, 29 do d[i] = 5 end
					fixedD = huffman(d, 30)
				end
				lit, dist = fixedL, fixedD
			else
				local nlen = bits(5) + 257
				local ndist = bits(5) + 1
				local ncode = bits(4) + 4
				local cl = {}
				for i = 1, ncode do
					cl[CLORDER[i]] = bits(3)
				end
				local clh = huffman(cl, 19)
				local lengths = {}
				local i = 0
				while i < nlen + ndist do
					local sym = decode(clh)
					if sym < 16 then
						lengths[i] = sym
						i += 1
					else
						local rep, val = 0, 0
						if sym == 16 then
							if i == 0 then
								fail("repeat with no previous length")
							end
							val = lengths[i - 1]
							rep = 3 + bits(2)
						elseif sym == 17 then
							rep = 3 + bits(3)
						else
							rep = 11 + bits(7)
						end
						if i + rep > nlen + ndist then
							fail("too many code lengths")
						end
						for _ = 1, rep do
							lengths[i] = val
							i += 1
						end
					end
				end
				local ll, dl = {}, {}
				for k = 0, nlen - 1 do ll[k] = lengths[k] end
				for k = 0, ndist - 1 do dl[k] = lengths[nlen + k] end
				lit, dist = huffman(ll, nlen), huffman(dl, ndist)
			end
			while true do
				local sym = decode(lit)
				if sym < 256 then
					out:push(sym)
				elseif sym == 256 then
					break
				else
					sym -= 256
					if sym > 29 then
						fail("bad length symbol")
					end
					local n = LBASE[sym] + bits(LEXT[sym])
					local ds = decode(dist)
					if ds > 29 then
						fail("bad distance symbol")
					end
					out:copy(DBASE[ds + 1] + bits(DEXT[ds + 1]), n)
				end
			end
		else
			fail("invalid DEFLATE block type")
		end
	until final == 1
	return pos
end

-- Raw DEFLATE from `pos` (default 1): the bytes and the position after.
function M.inflate(src: string, pos: number?, yield, limit: number?): (string, number)
	local out = newOut(limit, yield)
	local after = inflate_into(src, pos or 1, out)
	return out:result(), after
end

-- A zlib stream (RFC 1950) or, when the header doesn't match, raw DEFLATE.
function M.unzlib(src: string, yield, limit: number?): string
	local a, b = byte(src, 1, 2)
	if a and b and band(a, 15) == 8 and (a * 256 + b) % 31 == 0 then
		return (M.inflate(src, 3, yield, limit))
	end
	return (M.inflate(src, 1, yield, limit))
end

-- ── Zstandard (RFC 8878) ────────────────────────────────────────────────
local LL_BASE, LL_BITS, ML_BASE, ML_BITS = {}, {}, {}, {}
do
	local llb = { 16, 18, 20, 22, 24, 28, 32, 40, 48, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536 }
	local llx = { 1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16 }
	for c = 0, 15 do
		LL_BASE[c], LL_BITS[c] = c, 0
	end
	for i = 1, 20 do
		LL_BASE[15 + i], LL_BITS[15 + i] = llb[i], llx[i]
	end
	local mlb = { 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 131, 259, 515, 1027, 2051, 4099, 8195, 16387, 32771, 65539 }
	local mlx = { 1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16 }
	for c = 0, 31 do
		ML_BASE[c], ML_BITS[c] = c + 3, 0
	end
	for i = 1, 21 do
		ML_BASE[31 + i], ML_BITS[31 + i] = mlb[i], mlx[i]
	end
end
local LL_DEFAULT = { 4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1, -1, -1, -1, -1 }
local ML_DEFAULT = { 1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1 }
local OF_DEFAULT = { 1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1 }

local function highbit(v: number): number
	local n = -1
	while v >= 1 do
		v = v // 2
		n += 1
	end
	return n
end

-- Backward bit reader over src[i..j] (the last byte holds the end marker).
-- `pos` counts the bits still unread; reading below 0 yields zeros.
local function backReader(src: string, i: number, j: number)
	if j < i then
		fail("empty bitstream")
	end
	local last = byte(src, j)
	if last == 0 then
		fail("bitstream without end marker")
	end
	local r = { src = src, base = i, pos = (j - i) * 8 + highbit(last) }
	return r
end

-- Reads n (0..24) bits ending at r.pos, MSB first in stream order.
local function rbits(r, n: number): number
	if n == 0 then
		return 0
	end
	local hi = r.pos
	local lo = hi - n
	r.pos = lo
	if hi <= 0 then
		return 0
	end
	local from = if lo < 0 then 0 else lo
	local b0 = from // 8
	local b1 = (hi - 1) // 8
	local src, base = r.src, r.base
	local v = 0
	for k = b1, b0, -1 do
		v = v * 256 + byte(src, base + k)
	end
	v = (v // P2[from - b0 * 8]) % P2[hi - from]
	if lo < 0 then
		v *= P2[-lo]
	end
	return v
end

local function rbitsWide(r, n: number): number
	if n <= 24 then
		return rbits(r, n)
	end
	local high = rbits(r, n - 24)
	return high * P2[24] + rbits(r, 24)
end

local function peekBits(r, n: number): number
	local p = r.pos
	local v = rbits(r, n)
	r.pos = p
	return v
end

-- FSE table description (forward bits) from src at pos: table, next pos.
local function readFseCounts(src: string, pos: number, maxSym: number, maxLog: number)
	local bitpos = 0
	local function fbits(n: number): number
		if n == 0 then
			return 0
		end
		local b0 = bitpos // 8
		local b1 = (bitpos + n - 1) // 8
		local v = 0
		for k = b1, b0, -1 do
			v = v * 256 + (byte(src, pos + k) or 0)
		end
		v = (v // P2[bitpos - b0 * 8]) % P2[n]
		bitpos += n
		return v
	end
	local log = fbits(4) + 5
	if log > maxLog then
		fail("FSE accuracy too high")
	end
	local remaining = P2[log] + 1
	local probs = {}
	local sym = 0
	while remaining > 1 and sym <= maxSym do
		local nb = highbit(remaining) + 1
		local v = fbits(nb)
		local lowMask = P2[nb - 1] - 1
		local threshold = P2[nb] - 1 - remaining
		if v % (lowMask + 1) < threshold then
			bitpos -= 1
			v = v % (lowMask + 1)
		elseif v > lowMask then
			v -= threshold
		end
		local prob = v - 1
		remaining -= math.abs(prob)
		probs[sym] = prob
		sym += 1
		if prob == 0 then
			while true do
				local rep = fbits(2)
				for _ = 1, rep do
					if sym > maxSym then
						break
					end
					probs[sym] = 0
					sym += 1
				end
				if rep ~= 3 then
					break
				end
			end
		end
	end
	if remaining ~= 1 or sym > maxSym + 1 then
		fail("corrupt FSE table description")
	end
	return probs, sym, log, pos + (bitpos + 7) // 8
end

local function buildFse(probs, nsym: number, log: number)
	local size = P2[log]
	local symbols, nbits, base = table.create(size), table.create(size), table.create(size)
	local desc = {}
	local high = size
	for s = 0, nsym - 1 do
		if probs[s] == -1 then
			high -= 1
			symbols[high] = s
			desc[s] = 1
		end
	end
	local step = (size // 2) + (size // 8) + 3
	local mask = size - 1
	local p = 0
	for s = 0, nsym - 1 do
		local f = probs[s] or 0
		if f > 0 then
			desc[s] = f
			for _ = 1, f do
				symbols[p] = s
				repeat
					p = band(p + step, mask)
				until p < high
			end
		end
	end
	if p ~= 0 then
		fail("corrupt FSE distribution")
	end
	for i = 0, size - 1 do
		local s = symbols[i]
		local d = desc[s]
		desc[s] = d + 1
		local nb = log - highbit(d)
		nbits[i] = nb
		base[i] = d * P2[nb] - size
	end
	return { log = log, sym = symbols, nb = nbits, base = base }
end

local function defaultTable(dist, log)
	local probs = {}
	for i, v in dist do
		probs[i - 1] = v
	end
	return buildFse(probs, #dist, log)
end

local LL_TABLE = defaultTable(LL_DEFAULT, 6)
local ML_TABLE = defaultTable(ML_DEFAULT, 6)
local OF_TABLE = defaultTable(OF_DEFAULT, 5)

local function rleTable(s: number)
	return { log = 0, sym = { [0] = s }, nb = { [0] = 0 }, base = { [0] = 0 } }
end

-- Huffman literals table: from weights to a direct lookup of maxBits bits.
local function buildHuf(weights, n)
	local total = 0
	for i = 0, n - 1 do
		local w = weights[i]
		if w > 0 then
			total += P2[w - 1]
		end
	end
	if total == 0 then
		fail("empty Huffman table")
	end
	local maxBits = highbit(total) + 1
	local left = P2[maxBits] - total
	local lastW = highbit(left) + 1
	if P2[lastW - 1] ~= left then
		fail("corrupt Huffman weights")
	end
	weights[n] = lastW
	n += 1
	if maxBits > 11 then
		fail("Huffman codes too long")
	end
	local start = {}
	local acc = 0
	for w = 1, maxBits do
		start[w] = acc
		local c = 0
		for i = 0, n - 1 do
			if weights[i] == w then
				c += 1
			end
		end
		acc += c * P2[w - 1]
	end
	local size = P2[maxBits]
	local sym, nb = table.create(size), table.create(size)
	for i = 0, n - 1 do
		local w = weights[i]
		if w > 0 then
			local k = P2[w - 1]
			local s = start[w]
			local bitsFor = maxBits + 1 - w
			for q = s, s + k - 1 do
				sym[q] = i
				nb[q] = bitsFor
			end
			start[w] = s + k
		end
	end
	return { max = maxBits, sym = sym, nb = nb }
end

local function readHufTable(src: string, pos: number)
	local hb = byte(src, pos)
	if not hb then
		fail("truncated Huffman header")
	end
	local weights = {}
	local n
	if hb >= 128 then
		n = hb - 127
		local nbytes = (n + 1) // 2
		for i = 0, n - 1 do
			local b = byte(src, pos + 1 + i // 2)
			weights[i] = if i % 2 == 0 then b // 16 else b % 16
		end
		return buildHuf(weights, n), pos + 1 + nbytes
	end
	-- FSE-compressed weights, two interleaved states
	local endp = pos + hb
	local probs, nsym, log, after = readFseCounts(src, pos + 1, 255, 6)
	local t = buildFse(probs, nsym, log)
	local r = backReader(src, after, endp)
	local s1 = rbits(r, log)
	local s2 = rbits(r, log)
	n = 0
	local sym, nbt, base = t.sym, t.nb, t.base
	while true do
		weights[n] = sym[s1]
		n += 1
		s1 = base[s1] + rbits(r, nbt[s1])
		if r.pos < 0 then
			weights[n] = sym[s2]
			n += 1
			break
		end
		weights[n] = sym[s2]
		n += 1
		s2 = base[s2] + rbits(r, nbt[s2])
		if r.pos < 0 then
			weights[n] = sym[s1]
			n += 1
			break
		end
		if n > 255 then
			fail("too many Huffman weights")
		end
	end
	return buildHuf(weights, n), endp + 1
end

local function hufStream(src, i, j, huf, count, lits, at)
	local r = backReader(src, i, j)
	local max, sym, nb = huf.max, huf.sym, huf.nb
	for k = 0, count - 1 do
		local v = peekBits(r, max)
		lits[at + k] = sym[v]
		r.pos -= nb[v]
	end
	if r.pos ~= 0 then
		fail("Huffman stream not fully consumed")
	end
end

local function decodeLiterals(src: string, pos: number, st)
	local b0 = byte(src, pos)
	local typ = b0 % 4
	local fmt = (b0 // 4) % 4
	local lits = {}
	if typ <= 1 then
		local size, hdr
		if fmt == 0 or fmt == 2 then
			size, hdr = b0 // 8, 1
		elseif fmt == 1 then
			size, hdr = b0 // 16 + byte(src, pos + 1) * 16, 2
		else
			size, hdr = b0 // 16 + byte(src, pos + 1) * 16 + byte(src, pos + 2) * 4096, 3
		end
		pos += hdr
		if typ == 0 then
			for k = 0, size - 1, 4000 do
				local vals = { byte(src, pos + k, pos + math.min(size - 1, k + 3999)) }
				for q = 1, #vals do
					lits[k + q] = vals[q]
				end
			end
			return lits, size, pos + size
		end
		local v = byte(src, pos)
		for k = 1, size do
			lits[k] = v
		end
		return lits, size, pos + 1
	end
	local regen, comp, hdr, streams
	local b1, b2, b3, b4 = byte(src, pos + 1, pos + 4)
	if fmt <= 1 then
		local h = b0 + b1 * 256 + b2 * 65536
		regen = (h // 16) % 1024
		comp = (h // 16384) % 1024
		hdr, streams = 3, if fmt == 0 then 1 else 4
	elseif fmt == 2 then
		local h = b0 + b1 * 256 + b2 * 65536 + b3 * 16777216
		regen = (h // 16) % 16384
		comp = (h // 262144) % 16384
		hdr, streams = 4, 4
	else
		local h = b0 + b1 * 256 + b2 * 65536 + b3 * 16777216 + b4 * 4294967296
		regen = (h // 16) % 262144
		comp = (h // 4194304) % 262144
		hdr, streams = 5, 4
	end
	pos += hdr
	local endp = pos + comp
	local huf
	if typ == 2 then
		huf, pos = readHufTable(src, pos)
		st.huf = huf
	else
		huf = st.huf
		if not huf then
			fail("treeless literals without a previous table")
		end
	end
	if streams == 1 then
		hufStream(src, pos, endp - 1, huf, regen, lits, 1)
	else
		local s1 = byte(src, pos) + byte(src, pos + 1) * 256
		local s2 = byte(src, pos + 2) + byte(src, pos + 3) * 256
		local s3 = byte(src, pos + 4) + byte(src, pos + 5) * 256
		local p = pos + 6
		local s4 = endp - p - s1 - s2 - s3
		if s4 < 1 then
			fail("bad literal jump table")
		end
		local seg = (regen + 3) // 4
		hufStream(src, p, p + s1 - 1, huf, seg, lits, 1)
		p += s1
		hufStream(src, p, p + s2 - 1, huf, seg, lits, 1 + seg)
		p += s2
		hufStream(src, p, p + s3 - 1, huf, seg, lits, 1 + 2 * seg)
		p += s3
		hufStream(src, p, endp - 1, huf, regen - 3 * seg, lits, 1 + 3 * seg)
	end
	return lits, regen, endp
end

local function seqTable(src, pos, mode, default, maxSym, maxLog, prev)
	if mode == 0 then
		return default, pos
	elseif mode == 1 then
		return rleTable(byte(src, pos)), pos + 1
	elseif mode == 2 then
		local probs, nsym, log, after = readFseCounts(src, pos, maxSym, maxLog)
		return buildFse(probs, nsym, log), after
	end
	if not prev then
		fail("repeat table without a previous one")
	end
	return prev, pos
end

local function decodeBlock(src: string, pos: number, endp: number, out, st)
	local lits, nlit
	lits, nlit, pos = decodeLiterals(src, pos, st)
	local b0 = byte(src, pos)
	local nseq
	if b0 == 0 then
		nseq, pos = 0, pos + 1
	elseif b0 < 128 then
		nseq, pos = b0, pos + 1
	elseif b0 < 255 then
		nseq, pos = (b0 - 128) * 256 + byte(src, pos + 1), pos + 2
	else
		nseq, pos = byte(src, pos + 1) + byte(src, pos + 2) * 256 + 0x7F00, pos + 3
	end
	local li = 1
	if nseq > 0 then
		local modes = byte(src, pos)
		pos += 1
		st.ll, pos = seqTable(src, pos, modes // 64, LL_TABLE, 35, 9, st.ll)
		st.of, pos = seqTable(src, pos, (modes // 16) % 4, OF_TABLE, 31, 8, st.of)
		st.ml, pos = seqTable(src, pos, (modes // 4) % 4, ML_TABLE, 52, 9, st.ml)
		local ll, of, ml = st.ll, st.of, st.ml
		local r = backReader(src, pos, endp - 1)
		local sl = rbits(r, ll.log)
		local so = rbits(r, of.log)
		local sm = rbits(r, ml.log)
		local rep = st.rep
		for q = 1, nseq do
			local ofc, llc, mlc = of.sym[so], ll.sym[sl], ml.sym[sm]
			if ofc > 31 or llc > 35 or mlc > 52 then
				fail("bad sequence code")
			end
			local offv = P2[ofc] + rbitsWide(r, ofc)
			local mlen = ML_BASE[mlc] + rbits(r, ML_BITS[mlc])
			local llen = LL_BASE[llc] + rbits(r, LL_BITS[llc])
			if q < nseq then
				sl = ll.base[sl] + rbits(r, ll.nb[sl])
				sm = ml.base[sm] + rbits(r, ml.nb[sm])
				so = of.base[so] + rbits(r, of.nb[so])
			end
			local offset
			if offv > 3 then
				offset = offv - 3
				rep[3], rep[2], rep[1] = rep[2], rep[1], offset
			else
				local idx = offv - 1
				if llen == 0 then
					idx += 1
				end
				if idx == 0 then
					offset = rep[1]
				else
					offset = if idx < 3 then rep[idx + 1] else rep[1] - 1
					if idx > 1 then
						rep[3] = rep[2]
					end
					rep[2] = rep[1]
					rep[1] = offset
				end
			end
			if li + llen - 1 > nlit then
				fail("literal length past the literals")
			end
			for k = li, li + llen - 1 do
				out:push(lits[k])
			end
			li += llen
			if mlen > 0 then
				out:copy(offset, mlen)
			end
		end
		if r.pos ~= 0 then
			fail("sequence stream not fully consumed")
		end
	end
	for k = li, nlit do
		out:push(lits[k])
	end
end

function M.is_zstd(src: string, pos: number?): boolean
	local a, b, c, d = byte(src, pos or 1, (pos or 1) + 3)
	return a == 0x28 and b == 0xB5 and c == 0x2F and d == 0xFD
end

-- Every frame in src (skippable frames ignored). Dictionaries unsupported.
function M.unzstd(src: string, yield, limit: number?): string
	local out = newOut(limit, yield)
	local pos, len = 1, #src
	while pos <= len do
		local a, b, c, d = byte(src, pos, pos + 3)
		if not d then
			fail("truncated Zstandard frame")
		end
		if d == 0x18 and c == 0x4D and b == 0x2A and a >= 0x50 and a <= 0x5F then
			local n = byte(src, pos + 4) + byte(src, pos + 5) * 256 + byte(src, pos + 6) * 65536 + byte(src, pos + 7) * 16777216
			pos += 8 + n
			continue
		end
		if not M.is_zstd(src, pos) then
			fail("not a Zstandard frame")
		end
		pos += 4
		local fhd = byte(src, pos)
		pos += 1
		local fcsFlag = fhd // 64
		local single = (fhd // 32) % 2 == 1
		local checksum = (fhd // 4) % 2 == 1
		local dictFlag = fhd % 4
		if (fhd // 8) % 2 == 1 then
			fail("reserved Zstandard header bit")
		end
		if not single then
			pos += 1
		end
		local dictSize = ({ 0, 1, 2, 4 })[dictFlag + 1]
		for k = 0, dictSize - 1 do
			if byte(src, pos + k) ~= 0 then
				fail("Zstandard dictionaries are not supported")
			end
		end
		pos += dictSize
		local fcsSize = if fcsFlag == 0 then (if single then 1 else 0) else ({ 2, 4, 8 })[fcsFlag]
		pos += fcsSize
		local st = { rep = { 1, 4, 8 } }
		while true do
			local h0, h1, h2 = byte(src, pos, pos + 2)
			if not h2 then
				fail("truncated Zstandard block")
			end
			local h = h0 + h1 * 256 + h2 * 65536
			pos += 3
			local last = h % 2 == 1
			local btype = (h // 2) % 4
			local bsize = h // 8
			if btype == 0 then
				if pos + bsize - 1 > len then
					fail("truncated raw block")
				end
				out:append(src, pos, pos + bsize - 1)
				pos += bsize
			elseif btype == 1 then
				local v = byte(src, pos)
				for _ = 1, bsize do
					out:push(v)
				end
				pos += 1
			elseif btype == 2 then
				if pos + bsize - 1 > len then
					fail("truncated compressed block")
				end
				decodeBlock(src, pos, pos + bsize, out, st)
				pos += bsize
			else
				fail("reserved Zstandard block type")
			end
			if last then
				break
			end
		end
		if checksum then
			pos += 4
		end
	end
	return out:result()
end

-- Zstandard, zlib or raw DEFLATE by their headers.
function M.decompress(src: string, yield, limit: number?): string
	if M.is_zstd(src) then
		return M.unzstd(src, yield, limit)
	end
	return M.unzlib(src, yield, limit)
end

-- ── ZIP ─────────────────────────────────────────────────────────────────
local function u16(s, p)
	local a, b = byte(s, p, p + 1)
	return a + b * 256
end
local function u32(s, p)
	local a, b, c, d = byte(s, p, p + 3)
	return a + b * 256 + c * 65536 + d * 16777216
end
M.u32 = u32

function M.is_zip(src: string): boolean
	return sub(src, 1, 4) == "PK\3\4"
end

-- { [name] = { method, csize, size, at } } from the central directory.
function M.zip_entries(src: string)
	local len = #src
	local eocd
	for p = len - 21, math.max(1, len - 65557), -1 do
		if byte(src, p) == 0x50 and sub(src, p, p + 3) == "PK\5\6" then
			eocd = p
			break
		end
	end
	if not eocd then
		fail("ZIP directory not found")
	end
	local count = u16(src, eocd + 10)
	local p = u32(src, eocd + 16) + 1
	local entries, order = {}, {}
	for _ = 1, count do
		if p + 46 > len + 1 or sub(src, p, p + 3) ~= "PK\1\2" then
			fail("corrupt ZIP directory")
		end
		local method = u16(src, p + 10)
		local csize = u32(src, p + 20)
		local size = u32(src, p + 24)
		local nlen, xlen, clen = u16(src, p + 28), u16(src, p + 30), u16(src, p + 32)
		local loc = u32(src, p + 42) + 1
		local name = sub(src, p + 46, p + 45 + nlen)
		if csize == 0xFFFFFFFF or size == 0xFFFFFFFF or loc == 0x100000000 then
			fail("ZIP64 archives are not supported")
		end
		if loc + 30 > len + 1 or sub(src, loc, loc + 3) ~= "PK\3\4" then
			fail("corrupt ZIP entry " .. name)
		end
		local at = loc + 30 + u16(src, loc + 26) + u16(src, loc + 28)
		entries[name] = { method = method, csize = csize, size = size, at = at, flags = u16(src, p + 8) }
		table.insert(order, name)
		p += 46 + nlen + xlen + clen
	end
	return entries, order
end

function M.zip_read(src: string, e, yield, limit: number?): string
	if e.flags % 2 == 1 then
		fail("encrypted ZIP entries are not supported")
	end
	if e.method == 0 then
		if e.csize > (limit or 512 * 1048576) then
			fail("ZIP entry is larger than " .. ((limit or 512 * 1048576) // 1048576) .. " MB")
		end
		if e.at + e.csize - 1 > #src then
			fail("ZIP entry is cut short")
		end
		return sub(src, e.at, e.at + e.csize - 1)
	elseif e.method == 8 then
		local data = M.inflate(src, e.at, yield, limit)
		return data
	end
	return fail("unsupported ZIP compression method " .. e.method)
end

-- ── base64 ──────────────────────────────────────────────────────────────
local ALPHA = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local ENC = {}
for i = 1, 64 do
	ENC[i - 1] = sub(ALPHA, i, i)
end
local ENC2 = {}
for i = 0, 4095 do
	ENC2[i] = ENC[i // 64] .. ENC[i % 64]
end

function M.encode64(s: string, yield): string
	local n = #s
	local out = table.create(n // 3 + 2)
	local k = 0
	local whole = n - n % 3
	for i = 1, whole, 3 do
		local a, b, c = byte(s, i, i + 2)
		local v = a * 65536 + b * 256 + c
		k += 1
		out[k] = ENC2[v // 4096] .. ENC2[v % 4096]
		if yield and i % 3000000 == 1 and i > 1 then
			yield()
		end
	end
	local rest = n - whole
	if rest == 1 then
		local v = byte(s, n) * 65536
		k += 1
		out[k] = ENC2[v // 4096] .. "=="
	elseif rest == 2 then
		local a, b = byte(s, n - 1, n)
		local v = a * 65536 + b * 256
		k += 1
		out[k] = ENC2[v // 4096] .. ENC[(v // 64) % 64] .. "="
	end
	return table.concat(out)
end

local DEC = {}
for i = 1, 64 do
	DEC[byte(ALPHA, i)] = i - 1
end
DEC[byte("-")], DEC[byte("_")] = 62, 63

-- Bytes from base64 (whitespace, padding and URL-safe letters allowed).
function M.decode64(s: string, yield): string
	if string.find(s, "[^%w%+/%-_]") then
		s = string.gsub(s, "[%s=]", "")
		if string.find(s, "[^%w%+/%-_]") then
			fail("invalid base64 text")
		end
	end
	local n = #s
	if n % 4 == 1 then
		fail("invalid base64 length")
	end
	local out = table.create(n // 4 + 2)
	local k = 0
	local whole = n - n % 4
	for i = 1, whole, 4 do
		local a, b, c, d = byte(s, i, i + 3)
		local v = DEC[a] * 262144 + DEC[b] * 4096 + DEC[c] * 64 + DEC[d]
		k += 1
		out[k] = char(v // 65536, (v // 256) % 256, v % 256)
		if yield and i % 4000000 == 1 and i > 1 then
			yield()
		end
	end
	local rest = n - whole
	if rest > 0 then
		local a, b, c = byte(s, whole + 1, n)
		local v = DEC[a] * 262144 + DEC[b] * 4096 + (if c then DEC[c] * 64 else 0)
		k += 1
		out[k] = if rest == 2 then char(v // 65536) else char(v // 65536, (v // 256) % 256)
	end
	return table.concat(out)
end

return M
