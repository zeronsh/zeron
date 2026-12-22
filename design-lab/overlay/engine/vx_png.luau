--!nonstrict
-- A PNG's pixels for PDF (lane 22): zgx draws raster pieces as PNGs with
-- alpha; a PDF image holds colour and alpha apart (an SMask). Decodes 8-bit
-- RGBA / RGB / grey (alpha) PNGs, non-interlaced, as zgx writes them, and
-- run-length encodes the planes (RunLengthDecode) to keep them small. Pure.

local M = {}

local function bitreader(s: string, at: number)
	local pos, bit, cur = at, 0, 0
	local r = {}
	function r.bits(n: number): number
		local v, got = 0, 0
		while got < n do
			if bit == 0 then
				cur = string.byte(s, pos) or 0
				pos += 1
				bit = 8
			end
			local take = math.min(n - got, bit)
			local part = bit32.band(bit32.rshift(cur, 8 - bit), bit32.lshift(1, take) - 1)
			v = bit32.bor(v, bit32.lshift(part, got))
			got += take
			bit -= take
		end
		return v
	end
	function r.align()
		bit = 0
	end
	function r.pos(): number
		return pos
	end
	function r.skip(n: number)
		pos += n
	end
	return r
end

-- Huffman table from code lengths: decode by (len, code) lookup.
local function huffman(lengths: { number }, n: number): any
	local bl_count = table.create(17, 0)
	for i = 1, n do
		local l = lengths[i] or 0
		if l > 0 then
			bl_count[l] += 1
		end
	end
	local nc = {}
	local code = 0
	for bits = 1, 16 do
		code = bit32.lshift(code + (if bits > 1 then bl_count[bits - 1] else 0), 1)
		nc[bits] = code
	end
	local tab = {}
	for i = 1, n do
		local l = lengths[i] or 0
		if l > 0 then
			tab[l * 65536 + nc[l]] = i - 1
			nc[l] += 1
		end
	end
	return tab
end

local function decode_sym(r: any, tab: any): number
	local code, len = 0, 0
	while len < 16 do
		code = bit32.bor(bit32.lshift(code, 1), r.bits(1))
		len += 1
		local v = tab[len * 65536 + code]
		if v then
			return v
		end
	end
	error("bad Huffman code")
end

local LBASE = { 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258 }
local LEXT = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0 }
local DBASE = { 1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577 }
local DEXT = { 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13 }
local ORDER = { 16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15 }

local fixed_l, fixed_d = nil, nil

-- zlib data (with its 2-byte header) to bytes, as a byte array.
function M.inflate(s: string, at: number?, yield: (() -> ())?): { number }
	local r = bitreader(s, (at or 1) + 2)
	local out: { number } = {}
	local n = 0
	local steps = 0
	repeat
		local final = r.bits(1)
		local kind = r.bits(2)
		if kind == 0 then
			r.align()
			local p = r.pos()
			local len = string.byte(s, p) + string.byte(s, p + 1) * 256
			r.skip(4)
			p = r.pos()
			for i = 0, len - 1 do
				n += 1
				out[n] = string.byte(s, p + i)
			end
			r.skip(len)
		elseif kind == 1 or kind == 2 then
			local lt, dt
			if kind == 1 then
				if not fixed_l then
					local l = {}
					for i = 1, 288 do
						l[i] = if i <= 144 then 8 elseif i <= 256 then 9 elseif i <= 280 then 7 else 8
					end
					fixed_l = huffman(l, 288)
					local d = {}
					for i = 1, 30 do
						d[i] = 5
					end
					fixed_d = huffman(d, 30)
				end
				lt, dt = fixed_l, fixed_d
			else
				local hlit, hdist, hclen = r.bits(5) + 257, r.bits(5) + 1, r.bits(4) + 4
				local cl = table.create(19, 0)
				for i = 1, hclen do
					cl[ORDER[i] + 1] = r.bits(3)
				end
				local ct = huffman(cl, 19)
				local lens = {}
				local i = 1
				while i <= hlit + hdist do
					local sym = decode_sym(r, ct)
					if sym < 16 then
						lens[i] = sym
						i += 1
					elseif sym == 16 then
						local prev = lens[i - 1] or 0
						for _ = 1, 3 + r.bits(2) do
							lens[i] = prev
							i += 1
						end
					elseif sym == 17 then
						for _ = 1, 3 + r.bits(3) do
							lens[i] = 0
							i += 1
						end
					else
						for _ = 1, 11 + r.bits(7) do
							lens[i] = 0
							i += 1
						end
					end
				end
				lt = huffman(lens, hlit)
				dt = huffman(table.move(lens, hlit + 1, hlit + hdist, 1, {}), hdist)
			end
			while true do
				local sym = decode_sym(r, lt)
				if sym < 256 then
					n += 1
					out[n] = sym
				elseif sym == 256 then
					break
				else
					local li = sym - 256
					local len = LBASE[li] + r.bits(LEXT[li])
					local di = decode_sym(r, dt) + 1
					local dist = DBASE[di] + r.bits(DEXT[di])
					local from = n - dist
					for k = 1, len do
						out[n + k] = out[from + k]
					end
					n += len
				end
				steps += 1
				if yield and steps % 200000 == 0 then
					yield()
				end
			end
		else
			error("bad deflate block")
		end
	until final == 1
	return out
end

local function u32(s: string, at: number): number
	local a, b, c, d = string.byte(s, at, at + 3)
	return ((a * 256 + b) * 256 + c) * 256 + d
end

-- Run-length encoding (PDF RunLengthDecode) of a byte array slice view.
local function rle(get: (number) -> number, total: number): string
	local parts = {}
	local buf = {}
	local function flush()
		if #buf > 0 then
			table.insert(parts, string.char(table.unpack(buf)))
			table.clear(buf)
		end
	end
	local i = 1
	local lit = {}
	local function flush_lit()
		local k = 1
		while k <= #lit do
			local m = math.min(128, #lit - k + 1)
			table.insert(buf, m - 1)
			for j = k, k + m - 1 do
				table.insert(buf, lit[j])
			end
			k += m
			if #buf > 3000 then
				flush()
			end
		end
		table.clear(lit)
	end
	while i <= total do
		local v = get(i)
		local run = 1
		while i + run <= total and run < 128 and get(i + run) == v do
			run += 1
		end
		if run >= 3 then
			flush_lit()
			table.insert(buf, 257 - run)
			table.insert(buf, v)
			if #buf > 3000 then
				flush()
			end
			i += run
		else
			table.insert(lit, v)
			i += 1
		end
	end
	flush_lit()
	table.insert(buf, 128)
	flush()
	return table.concat(parts)
end
M.rle = rle

-- { w, h, rgb (RunLength), alpha (RunLength or nil when opaque) } of PNG bytes.
function M.planes(png: string, yield: (() -> ())?): (any, string?)
	if string.sub(png, 1, 8) ~= "\137PNG\r\n\26\n" then
		return nil, "not a PNG"
	end
	local at = 9
	local w, h, depth, ctype, interlace = 0, 0, 0, 0, 0
	local idat = {}
	while at < #png do
		local len = u32(png, at)
		local kind = string.sub(png, at + 4, at + 7)
		local data_at = at + 8
		if kind == "IHDR" then
			w, h = u32(png, data_at), u32(png, data_at + 4)
			depth, ctype = string.byte(png, data_at + 8), string.byte(png, data_at + 9)
			interlace = string.byte(png, data_at + 12)
		elseif kind == "IDAT" then
			table.insert(idat, string.sub(png, data_at, data_at + len - 1))
		elseif kind == "IEND" then
			break
		end
		at = data_at + len + 4
	end
	if depth ~= 8 or interlace ~= 0 then
		return nil, "PNG layout not supported"
	end
	local ch = if ctype == 6 then 4 elseif ctype == 2 then 3 elseif ctype == 0 then 1 elseif ctype == 4 then 2 else 0
	if ch == 0 then
		return nil, "PNG colour type not supported"
	end
	local raw = M.inflate(table.concat(idat), 1, yield)
	local stride = w * ch
	local px = table.create(stride * h, 0)
	local prev_row = 0
	for y = 0, h - 1 do
		local f = raw[y * (stride + 1) + 1]
		local base = y * (stride + 1) + 1
		local row = y * stride
		for x = 1, stride do
			local v = raw[base + x]
			local a = if x > ch then px[row + x - ch] else 0
			local b = if y > 0 then px[prev_row + x] else 0
			local c = if x > ch and y > 0 then px[prev_row + x - ch] else 0
			if f == 1 then
				v += a
			elseif f == 2 then
				v += b
			elseif f == 3 then
				v += (a + b) // 2
			elseif f == 4 then
				local p = a + b - c
				local pa, pb, pc = math.abs(p - a), math.abs(p - b), math.abs(p - c)
				v += if pa <= pb and pa <= pc then a elseif pb <= pc then b else c
			end
			px[row + x] = v % 256
		end
		prev_row = row
		if yield and y % 64 == 0 then
			yield()
		end
	end
	local npx = w * h
	local colour, alpha
	if ch >= 3 then
		colour = rle(function(i: number): number
			local p = (i - 1) // 3
			return px[p * ch + ((i - 1) % 3) + 1]
		end, npx * 3)
	else
		colour = rle(function(i: number): number
			return px[((i - 1) // 3) * ch + 1]
		end, npx * 3)
	end
	local opaque = true
	if ch == 4 or ch == 2 then
		for p = 0, npx - 1 do
			if px[p * ch + ch] ~= 255 then
				opaque = false
				break
			end
		end
		if not opaque then
			alpha = rle(function(i: number): number
				return px[(i - 1) * ch + ch]
			end, npx)
		end
	end
	return { w = w, h = h, rgb = colour, alpha = alpha }
end

return M
