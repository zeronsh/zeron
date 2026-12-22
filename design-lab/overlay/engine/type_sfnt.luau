--!nonstrict
-- Font files for Design Lab's custom fonts (lane 09): what a TrueType,
-- OpenType, collection or WOFF file holds, read in Luau so the service
-- needs no host help.
--   - `faces(bytes)`: each face's family (typographic, else legacy),
--     subfamily, weight, italic, own line height, variation axes (fvar,
--     hidden axes left out as the reference editor does) and named instances, licence and
--     embedding permission (OS/2 fsType);
--   - `unwrap(bytes)`: a WOFF 1.0 file as plain SFNT (zlib inflated here);
--     WOFF2 needs Brotli and a glyf transform, so it is refused by name;
--   - `renamed(bytes, family, sub)`: the face with name ids 1, 2, 4, 16, 17
--     set, so a family renamed in the Custom fonts dialog shapes under its
--     new name in the engine and every window;
--   - `b64(bytes)`: base64, for zeron.load_font and the store.

local M = {}

M.MAX_BYTES = 32 * 1024 * 1024
M.MAX_FACES = 64

local function u16(b: string, i: number): number
	return (string.unpack(">I2", b, i))
end
local function i16(b: string, i: number): number
	return (string.unpack(">i2", b, i))
end
local function u32(b: string, i: number): number
	return (string.unpack(">I4", b, i))
end
local function fixed(b: string, i: number): number
	return (string.unpack(">i4", b, i)) / 65536
end

-- "sfnt", "collection", "woff", "woff2" or nil.
function M.kind(b: any): string?
	if type(b) ~= "string" or #b < 12 then
		return nil
	end
	local m = string.sub(b, 1, 4)
	if m == "\0\1\0\0" or m == "OTTO" or m == "true" then
		return "sfnt"
	elseif m == "ttcf" then
		return "collection"
	elseif m == "wOFF" then
		return "woff"
	elseif m == "wOF2" then
		return "woff2"
	end
	return nil
end

-- The table directory of the face at `base` (1-based): { tag = { at, len } }.
function M.tables(b: string, base: number?): { [string]: { number } }?
	local at = base or 1
	if at + 11 > #b then
		return nil
	end
	local n = u16(b, at + 4)
	if n == 0 or n > 512 or at + 12 + n * 16 - 1 > #b then
		return nil
	end
	local out = {}
	for i = 0, n - 1 do
		local r = at + 12 + i * 16
		local tag = string.sub(b, r, r + 3)
		local off, len = u32(b, r + 8), u32(b, r + 12)
		if off + len > #b then
			return nil
		end
		out[tag] = { off + 1, len }
	end
	return out
end

-- UTF-16BE to UTF-8 (lone surrogates become U+FFFD).
local function utf16(s: string): string
	local out = {}
	local i = 1
	while i + 1 <= #s do
		local c = u16(s, i)
		i += 2
		if c >= 0xD800 and c <= 0xDBFF and i + 1 <= #s then
			local d = u16(s, i)
			if d >= 0xDC00 and d <= 0xDFFF then
				c = 0x10000 + (c - 0xD800) * 0x400 + (d - 0xDC00)
				i += 2
			else
				c = 0xFFFD
			end
		elseif c >= 0xD800 and c <= 0xDFFF then
			c = 0xFFFD
		end
		table.insert(out, utf8.char(c))
	end
	return table.concat(out)
end

local function latin(s: string): string
	local out = {}
	for i = 1, #s do
		local c = string.byte(s, i)
		table.insert(out, if c < 128 then string.char(c) else utf8.char(c))
	end
	return table.concat(out)
end

local function trim(s: string): string
	return (string.gsub(string.gsub(s, "^%s+", ""), "%s+$", ""))
end

-- The name table: { [id] = text }, English Windows names first, then Mac,
-- then Unicode, then any other Windows language.
function M.names(b: string, t: { [string]: { number } }): { [number]: string }
	local nt = t["name"]
	if not nt or nt[2] < 6 then
		return {}
	end
	local at, len = nt[1], nt[2]
	local count, strings = u16(b, at + 2), u16(b, at + 4)
	local best: { [number]: { any } } = {}
	for i = 0, count - 1 do
		local r = at + 6 + i * 12
		if r + 11 > at + len - 1 then
			break
		end
		local plat, enc, lang, id, slen, soff = u16(b, r), u16(b, r + 2), u16(b, r + 4), u16(b, r + 6), u16(b, r + 8), u16(b, r + 10)
		local s0 = at + strings + soff
		if s0 + slen - 1 > #b then
			continue
		end
		local raw = string.sub(b, s0, s0 + slen - 1)
		local rank, text
		if plat == 3 and (enc == 0 or enc == 1 or enc == 10) then
			rank, text = if lang == 0x409 then 0 else 3, utf16(raw)
		elseif plat == 1 and enc == 0 then
			rank, text = if lang == 0 then 1 else 4, latin(raw)
		elseif plat == 0 then
			rank, text = 2, utf16(raw)
		else
			continue
		end
		text = trim(text)
		if text ~= "" and (not best[id] or rank < best[id][1]) then
			best[id] = { rank, text }
		end
	end
	local out = {}
	for id, v in best do
		out[id] = v[2]
	end
	return out
end

-- What OS/2 fsType allows (OpenType spec, bits 0-3, 9): (why, project, view).
-- `project`: the bytes may travel inside an editable copy (a design file and its
-- fonts/, a project archive, code or handoff HTML): installable (0) or
-- editable (8) only. `view`: they may be embedded in a document opened
-- read-only: preview and print (4) as well. Restricted (2) and bitmap-only
-- (0x200): neither. `version` is the OS/2 table's: before 3 several usage
-- bits meant the least restrictive applies; from 3 at most one may be set,
-- so a font setting several (or reserved bit 0) is malformed and gets the
-- most restrictive. No OS/2 table (`fs` nil) or one too short to hold
-- fsType (`fs` false) gives no permission to export at all.
function M.embedding(fs: number | false | nil, version: number?): (string, boolean, boolean)
	if fs == nil then
		return "No embedding information (no OS/2 table): not bundled", false, false
	elseif fs == false then
		return "Damaged OS/2 table: not bundled", false, false
	end
	if bit32.band(fs, 0x0200) ~= 0 then
		return "Bitmap embedding only", false, false
	end
	local low = bit32.band(fs, 0x000F)
	local set = (if bit32.band(low, 2) ~= 0 then 1 else 0) + (if bit32.band(low, 4) ~= 0 then 1 else 0) + (if bit32.band(low, 8) ~= 0 then 1 else 0)
	local strict = (version or 0) >= 3 and (set > 1 or bit32.band(low, 1) ~= 0)
	local restricted = { "Restricted licence: not bundled", false, false }
	local preview = { "Preview and print only: not bundled with an editable copy", false, true }
	local editable = { "Editable embedding", true, true }
	local r
	if low == 0 then
		r = { "Installable", true, true }
	elseif strict then
		r = if bit32.band(low, 2) ~= 0 or bit32.band(low, 1) ~= 0 then restricted elseif bit32.band(low, 4) ~= 0 then preview else editable
		r = { r[1] .. " (malformed fsType: the strictest bit applies)", r[2], r[3] }
	elseif bit32.band(low, 8) ~= 0 then
		r = editable
	elseif bit32.band(low, 4) ~= 0 then
		r = preview
	elseif bit32.band(low, 2) ~= 0 then
		r = restricted
	else
		r = { "Installable", true, true } -- (bit 0 alone before version 3: reserved, ignored)
	end
	return r[1], r[2], r[3]
end

local function natural(b: string, t: any): number?
	local head, hhea, os2 = t["head"], t["hhea"], t["OS/2"]
	if not head or not hhea or head[2] < 20 or hhea[2] < 10 then
		return nil
	end
	local upem = u16(b, head[1] + 18)
	if upem == 0 then
		return nil
	end
	local asc, desc, gap = i16(b, hhea[1] + 4), i16(b, hhea[1] + 6), i16(b, hhea[1] + 8)
	if os2 and os2[2] >= 74 and bit32.band(u16(b, os2[1] + 62), 128) ~= 0 then
		asc, desc, gap = i16(b, os2[1] + 68), i16(b, os2[1] + 70), i16(b, os2[1] + 72)
	end
	return math.floor((asc - desc + gap) / upem * 10000 + 0.5) / 10000
end

-- fvar: axes { tag, start, end, default, name } and instances { name, coords }.
local function variations(b: string, t: any, names: { [number]: string }): ({ any }, { any })
	local fv = t["fvar"]
	if not fv or fv[2] < 16 then
		return {}, {}
	end
	local at = fv[1]
	local axes_off, count, axis_size = u16(b, at + 4), u16(b, at + 8), u16(b, at + 10)
	local icount, isize = u16(b, at + 12), u16(b, at + 14)
	if axis_size < 20 or count > 64 then
		return {}, {}
	end
	local all, axes = {}, {}
	for i = 0, count - 1 do
		local r = at + axes_off + i * axis_size
		if r + 19 > at + fv[2] - 1 then
			break
		end
		local a = {
			tag = string.sub(b, r, r + 3),
			start = fixed(b, r + 4),
			default = fixed(b, r + 8),
			["end"] = fixed(b, r + 12),
			hidden = bit32.band(u16(b, r + 16), 1) ~= 0,
			name = names[u16(b, r + 18)],
		}
		table.insert(all, a)
		if not a.hidden then
			table.insert(axes, { tag = a.tag, start = a.start, ["end"] = a["end"], default = a.default, name = a.name })
		end
	end
	local instances = {}
	local base = at + axes_off + count * axis_size
	if isize >= 4 + 4 * count then
		for i = 0, math.min(icount, 256) - 1 do
			local r = base + i * isize
			if r + 3 + 4 * count > at + fv[2] - 1 then
				break
			end
			local coords = {}
			for k, a in all do
				coords[a.tag] = fixed(b, r + 4 + (k - 1) * 4)
			end
			local nm = names[u16(b, r)]
			if nm then
				table.insert(instances, { name = nm, coords = coords })
			end
		end
	end
	return axes, instances
end

local function face_at(b: string, base: number): any?
	local t = M.tables(b, base)
	if not t or not t["name"] then
		return nil
	end
	local names = M.names(b, t)
	local family = names[16] or names[1]
	if not family then
		return nil
	end
	local sub = names[17] or names[2] or "Regular"
	local os2, head = t["OS/2"], t["head"]
	local weight, fs: any, vendor, sel, os2v = 400, nil, nil, 0, nil
	if os2 and os2[2] < 10 then
		fs = false -- (an OS/2 table too short to hold fsType)
	end
	if os2 and os2[2] >= 10 then
		os2v = u16(b, os2[1])
		weight = u16(b, os2[1] + 4)
		fs = u16(b, os2[1] + 8)
		if os2[2] >= 64 then
			vendor = trim(string.gsub(string.sub(b, os2[1] + 58, os2[1] + 61), "%z", ""))
			sel = u16(b, os2[1] + 62)
		end
	end
	if weight < 1 or weight > 1000 then
		weight = 400
	end
	local low = string.lower(sub)
	local italic = bit32.band(sel, 1) ~= 0 or (head ~= nil and head[2] >= 46 and bit32.band(u16(b, head[1] + 44), 2) ~= 0)
		or string.find(low, "italic", 1, true) ~= nil or string.find(low, "oblique", 1, true) ~= nil
	local axes, instances = variations(b, t, names)
	local embed, allowed, view = M.embedding(fs, os2v)
	return {
		family = family,
		sub = sub,
		full = names[4],
		postscript = names[6],
		weight = weight,
		italic = italic,
		lh = natural(b, t),
		axes = axes,
		instances = instances,
		variable = t["fvar"] ~= nil,
		license = names[13],
		license_url = names[14],
		copyright = names[0],
		designer = names[9],
		vendor = if vendor ~= "" then vendor else nil,
		fs_type = if type(fs) == "number" then fs else nil,
		os2_version = os2v,
		embedding = embed,
		bundle = allowed,
		view = view,
		cff = t["CFF "] ~= nil or t["CFF2"] ~= nil,
	}
end

-- Every face in a font file: { face } (one for a plain font, each member of
-- a collection up to MAX_FACES). Errors name the problem.
function M.faces(b: string): ({ any }?, string?)
	local k = M.kind(b)
	if k == "woff2" then
		return nil, "WOFF2 files need converting to TTF or OTF first"
	elseif k == "woff" then
		local plain, why = M.unwrap(b)
		if not plain then
			return nil, why
		end
		b = plain
		k = M.kind(b)
	end
	if k == "sfnt" then
		local f = face_at(b, 1)
		if not f then
			return nil, "This file is not a valid font"
		end
		return { f }, nil
	elseif k == "collection" then
		local n = u32(b, 9)
		local out = {}
		for i = 0, math.min(n, M.MAX_FACES) - 1 do
			if 13 + i * 4 + 3 > #b then
				break
			end
			local f = face_at(b, u32(b, 13 + i * 4) + 1)
			if f then
				f.index = i
				table.insert(out, f)
			end
		end
		if #out == 0 then
			return nil, "This collection holds no readable font"
		end
		return out, nil
	end
	return nil, "This file is not a valid font"
end

-- ── inflate (RFC 1951), for WOFF 1.0 tables ─────────────────────────────

local LBASE = { 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258 }
local LEXT = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0 }
local DBASE = { 1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577 }
local DEXT = { 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13 }
local ORDER = { 17, 18, 19, 1, 9, 8, 10, 7, 11, 6, 12, 5, 13, 4, 14, 3, 15, 2, 16 }

-- A canonical Huffman decoder from code lengths: { counts, symbols }.
local function huffman(lengths: { number }, n: number): any
	local counts = table.create(16, 0)
	for i = 1, n do
		local l = lengths[i]
		if l > 0 then
			counts[l] += 1
		end
	end
	local offs = table.create(16, 0)
	for l = 1, 15 do
		offs[l + 1] = offs[l] + counts[l]
	end
	local symbols = table.create(n, 0)
	for i = 1, n do
		local l = lengths[i]
		if l > 0 then
			offs[l] += 1
			symbols[offs[l]] = i - 1
		end
	end
	return { counts = counts, symbols = symbols }
end

-- Bytes (numbers) out[i..j] as a string, in pieces string.char can take.
local function chars_of(out: { number }, n: number): string
	local parts = table.create(n // 4096 + 1)
	for i = 1, n, 4096 do
		table.insert(parts, string.char(table.unpack(out, i, math.min(n, i + 4095))))
	end
	return table.concat(parts)
end

-- Inflates a raw DEFLATE stream from `src` at byte `pos` (1-based) into a
-- string of at most `limit` bytes. (Plain strings and tables: the engine's
-- Luau has no `buffer` library.)
-- (`yield`, optional, is called after each DEFLATE block, so a long
-- decompression can await between parts)
function M.inflate(src: string, pos: number?, limit: number?, yield: (() -> ())?): (string?, string?)
	local max = limit or M.MAX_BYTES
	local byte = string.byte
	local inlen = #src
	local p = (pos or 1) - 1 -- byte offset
	local bitbuf, bitcnt = 0, 0
	local out: { number } = table.create(math.min(max, math.max(1024, inlen * 3)))
	local olen = 0
	local function need(n: number)
		while bitcnt < n do
			if p >= inlen then
				error("truncated", 0)
			end
			bitbuf += bit32.lshift(byte(src, p + 1), bitcnt)
			p += 1
			bitcnt += 8
		end
	end
	local function bits(n: number): number
		if n == 0 then
			return 0
		end
		need(n)
		local v = bit32.band(bitbuf, bit32.lshift(1, n) - 1)
		bitbuf = bit32.rshift(bitbuf, n)
		bitcnt -= n
		return v
	end
	local function grow(extra: number)
		if olen + extra > max then
			error("too large", 0)
		end
	end
	local function decode(h: any): number
		local code, first, index = 0, 0, 0
		for l = 1, 15 do
			code = bit32.bor(code, bits(1))
			local count = h.counts[l]
			if code - count < first then
				return h.symbols[index + (code - first) + 1]
			end
			index += count
			first += count
			first = bit32.lshift(first, 1)
			code = bit32.lshift(code, 1)
		end
		error("bad code", 0)
	end
	local fixed_l, fixed_d = nil, nil
	local ok, why = pcall(function()
		local final = 0
		repeat
			final = bits(1)
			local typ = bits(2)
			if typ == 0 then
				bitbuf, bitcnt = 0, 0
				if p + 4 > inlen then
					error("truncated", 0)
				end
				local len = byte(src, p + 1) + byte(src, p + 2) * 256
				p += 4
				if p + len > inlen then
					error("truncated", 0)
				end
				grow(len)
				for i = 0, len - 1, 4096 do
					local piece = { byte(src, p + i + 1, p + math.min(len, i + 4096)) }
					table.move(piece, 1, #piece, olen + 1, out)
					olen += #piece
				end
				p += len
			elseif typ == 1 or typ == 2 then
				local lh, dh
				if typ == 1 then
					if not fixed_l then
						local l = table.create(288, 0)
						for i = 1, 144 do
							l[i] = 8
						end
						for i = 145, 256 do
							l[i] = 9
						end
						for i = 257, 280 do
							l[i] = 7
						end
						for i = 281, 288 do
							l[i] = 8
						end
						fixed_l = huffman(l, 288)
						local d = table.create(30, 5)
						fixed_d = huffman(d, 30)
					end
					lh, dh = fixed_l, fixed_d
				else
					local hlit, hdist, hclen = bits(5) + 257, bits(5) + 1, bits(4) + 4
					local cl = table.create(19, 0)
					for i = 1, hclen do
						cl[ORDER[i]] = bits(3)
					end
					local ch = huffman(cl, 19)
					local lens = table.create(hlit + hdist, 0)
					local i = 1
					while i <= hlit + hdist do
						local sym = decode(ch)
						if sym < 16 then
							lens[i] = sym
							i += 1
						else
							local rep, val = 0, 0
							if sym == 16 then
								if i == 1 then
									error("bad lengths", 0)
								end
								val, rep = lens[i - 1], 3 + bits(2)
							elseif sym == 17 then
								rep = 3 + bits(3)
							else
								rep = 11 + bits(7)
							end
							if i + rep - 1 > hlit + hdist then
								error("bad lengths", 0)
							end
							for _ = 1, rep do
								lens[i] = val
								i += 1
							end
						end
					end
					local ll, dl = table.create(hlit, 0), table.create(hdist, 0)
					for k = 1, hlit do
						ll[k] = lens[k]
					end
					for k = 1, hdist do
						dl[k] = lens[hlit + k]
					end
					lh, dh = huffman(ll, hlit), huffman(dl, hdist)
				end
				while true do
					local sym = decode(lh)
					if sym < 256 then
						grow(1)
						olen += 1
						out[olen] = sym
					elseif sym == 256 then
						break
					else
						sym -= 257
						if sym >= 29 then
							error("bad length", 0)
						end
						local len = LBASE[sym + 1] + bits(LEXT[sym + 1])
						local ds = decode(dh)
						if ds >= 30 then
							error("bad distance", 0)
						end
						local dist = DBASE[ds + 1] + bits(DEXT[ds + 1])
						if dist > olen then
							error("bad distance", 0)
						end
						grow(len)
						local from = olen - dist
						for _ = 1, len do
							from += 1
							olen += 1
							out[olen] = out[from]
						end
					end
				end
			else
				error("bad block", 0)
			end
			if yield then
				yield()
			end
		until final == 1
	end)
	if not ok then
		return nil, tostring(why)
	end
	return chars_of(out, olen), nil
end

-- A WOFF 1.0 file as an SFNT font.
function M.unwrap(b: string, yield: (() -> ())?): (string?, string?)
	if M.kind(b) ~= "woff" then
		return if M.kind(b) == "sfnt" or M.kind(b) == "collection" then b else nil, "This file is not a valid font"
	end
	if #b < 44 then
		return nil, "This WOFF file is truncated"
	end
	local flavor = string.sub(b, 5, 8)
	local n = u16(b, 13)
	if n == 0 or n > 512 or 44 + n * 20 > #b then
		return nil, "This WOFF file is truncated"
	end
	local entries = {}
	for i = 0, n - 1 do
		local r = 45 + i * 20
		table.insert(entries, {
			tag = string.sub(b, r, r + 3),
			off = u32(b, r + 4),
			comp = u32(b, r + 8),
			orig = u32(b, r + 12),
			sum = u32(b, r + 16),
		})
	end
	table.sort(entries, function(a, c)
		return a.tag < c.tag
	end)
	local sel = 0
	while bit32.lshift(1, sel + 1) <= n do
		sel += 1
	end
	local range = bit32.lshift(1, sel) * 16
	local head = { flavor, string.pack(">I2I2I2I2", n, range, sel, n * 16 - range) }
	local body, at = {}, 12 + n * 16
	local total = at
	for _, e in entries do
		if e.off + e.comp > #b or e.orig > M.MAX_BYTES then
			return nil, "This WOFF file is truncated"
		end
		local data
		if e.comp < e.orig then
			-- zlib: a 2-byte header, then DEFLATE
			local raw, why = M.inflate(b, e.off + 3, e.orig, yield)
			if not raw or #raw ~= e.orig then
				return nil, "This WOFF file could not be decompressed (" .. tostring(why or "size") .. ")"
			end
			data = raw
		else
			data = string.sub(b, e.off + 1, e.off + e.orig)
		end
		table.insert(head, e.tag .. string.pack(">I4I4I4", e.sum, at, #data))
		local pad = (4 - #data % 4) % 4
		table.insert(body, data .. string.rep("\0", pad))
		at += #data + pad
		total = at
		if total > M.MAX_BYTES then
			return nil, "This font is larger than 32 MiB"
		end
	end
	return table.concat(head) .. table.concat(body), nil
end

-- ── one face of a collection ────────────────────────────────────────────

-- Member `index` (from 0) of a collection as a standalone font: its tables
-- copied after a new directory (shared tables are copied for each face).
-- A plain font comes back as it is.
function M.extract(b: string, index: number?): (string?, string?)
	local k = M.kind(b)
	if k == "sfnt" then
		return b, nil
	elseif k ~= "collection" then
		return nil, "This file is not a valid font"
	end
	local i = index or 0
	local n = u32(b, 9)
	if i < 0 or i >= n or 13 + i * 4 + 3 > #b then
		return nil, "No such face in the collection"
	end
	local base = u32(b, 13 + i * 4) + 1
	if base + 11 > #b then
		return nil, "This collection holds no readable font"
	end
	local count = u16(b, base + 4)
	if count == 0 or count > 512 or base + 12 + count * 16 - 1 > #b then
		return nil, "This collection holds no readable font"
	end
	local recs = {}
	for t = 0, count - 1 do
		local r = base + 12 + t * 16
		local off, len = u32(b, r + 8), u32(b, r + 12)
		if off + len > #b then
			return nil, "This collection holds no readable font"
		end
		table.insert(recs, { tag = string.sub(b, r, r + 3), sum = u32(b, r + 4), off = off, len = len })
	end
	table.sort(recs, function(a, c)
		return a.tag < c.tag
	end)
	local pow, sel = 1, 0
	while pow * 2 <= count do
		pow *= 2
		sel += 1
	end
	local head = string.sub(b, base, base + 3) .. string.pack(">I2I2I2I2", count, pow * 16, sel, count * 16 - pow * 16)
	local dir, body = {}, {}
	local at = 12 + count * 16
	for _, r in recs do
		local data = string.sub(b, r.off + 1, r.off + r.len)
		table.insert(dir, r.tag .. string.pack(">I4I4I4", r.sum, at, r.len))
		local padded = data .. string.rep("\0", (4 - #data % 4) % 4)
		table.insert(body, padded)
		at += #padded
	end
	return head .. table.concat(dir) .. table.concat(body), nil
end

-- ── renaming ────────────────────────────────────────────────────────────

local function be16(s: string): string
	local out = {}
	for _, c in utf8.codes(s) do
		if c >= 0x10000 then
			c -= 0x10000
			table.insert(out, string.pack(">I2I2", 0xD800 + bit32.rshift(c, 10), 0xDC00 + bit32.band(c, 0x3FF)))
		else
			table.insert(out, string.pack(">I2", c))
		end
	end
	return table.concat(out)
end

-- `b` (one SFNT face) filed under `family`/`sub`: name ids 1, 2, 4, 16 and
-- 17 rewritten (Windows English), and 6 (the PostScript name, which font
-- databases key faces by) when `ps` is given; other names kept. The new name
-- table goes at the end; the engine's parser doesn't check table checksums.
function M.renamed(b: string, family: string, sub: string, ps: string?): (string?, string?)
	if M.kind(b) ~= "sfnt" then
		return nil, "Only single fonts can be renamed"
	end
	local n = u16(b, 5)
	local dir_at, name = nil, nil
	for i = 0, n - 1 do
		local r = 13 + i * 16
		if string.sub(b, r, r + 3) == "name" then
			dir_at = r
			local off, len = u32(b, r + 8), u32(b, r + 12)
			name = string.sub(b, off + 1, off + len)
		end
	end
	if not dir_at or not name or #name < 6 then
		return nil, "This font has no name table"
	end
	local count, strings = u16(name, 3), u16(name, 5)
	local recs = {}
	local replace = { [1] = true, [2] = true, [4] = true, [6] = ps ~= nil, [16] = true, [17] = true }
	for i = 0, count - 1 do
		local r = 7 + i * 12
		if r + 11 > #name then
			break
		end
		local plat, enc, lang, id, len, off = u16(name, r), u16(name, r + 2), u16(name, r + 4), u16(name, r + 6), u16(name, r + 8), u16(name, r + 10)
		if not replace[id] then
			table.insert(recs, { plat, enc, lang, id, string.sub(name, strings + off + 1, strings + off + len) })
		end
	end
	local full = if sub == "Regular" then family else family .. " " .. sub
	table.insert(recs, { 3, 1, 0x409, 1, be16(family) })
	table.insert(recs, { 3, 1, 0x409, 2, be16(sub) })
	table.insert(recs, { 3, 1, 0x409, 4, be16(full) })
	table.insert(recs, { 3, 1, 0x409, 16, be16(family) })
	table.insert(recs, { 3, 1, 0x409, 17, be16(sub) })
	if ps then
		local p = string.sub(string.gsub(ps, "[^%w%-]", ""), 1, 63)
		table.insert(recs, { 1, 0, 0, 6, p })
		table.insert(recs, { 3, 1, 0x409, 6, be16(p) })
	end
	table.sort(recs, function(a, c)
		for k = 1, 4 do
			if a[k] ~= c[k] then
				return a[k] < c[k]
			end
		end
		return false
	end)
	local heads, store, used = {}, {}, 0
	for _, r in recs do
		table.insert(heads, string.pack(">I2I2I2I2I2I2", r[1], r[2], r[3], r[4], #r[5], used))
		table.insert(store, r[5])
		used += #r[5]
	end
	local tbl = string.pack(">I2I2I2", 0, #recs, 6 + 12 * #recs) .. table.concat(heads) .. table.concat(store)
	local padded = tbl .. string.rep("\0", (4 - #tbl % 4) % 4)
	local sum = 0
	for i = 1, #padded, 4 do
		sum = (sum + u32(padded, i)) % 4294967296
	end
	local base = b .. string.rep("\0", (4 - #b % 4) % 4)
	local at = #base
	local dir = string.pack(">I4I4I4", sum, at, #tbl)
	return string.sub(base, 1, dir_at + 3) .. dir .. string.sub(base, dir_at + 16) .. padded, nil
end

-- The subfamily name a style gets when its family is renamed.
local WEIGHT_NAMES = { [100] = "Thin", [200] = "ExtraLight", [300] = "Light", [400] = "Regular", [500] = "Medium", [600] = "SemiBold", [700] = "Bold", [800] = "ExtraBold", [900] = "Black" }
function M.subfamily(weight: number?, italic: boolean?): string
	local w = math.clamp(math.floor((weight or 400) / 100 + 0.5) * 100, 100, 900)
	local s = WEIGHT_NAMES[w]
	if italic then
		return if s == "Regular" then "Italic" else s .. " Italic"
	end
	return s
end

-- ── base64 ──────────────────────────────────────────────────────────────

local ALPHA = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local ENC = {}
local DEC = {}
for i = 1, 64 do
	ENC[i - 1] = string.byte(ALPHA, i)
	DEC[string.byte(ALPHA, i)] = i - 1
end

-- Bytes to base64 (padded), 12 bytes a step. (Strings only: the engine's
-- Luau has no `buffer` library.)
-- `yield` (optional) is called about every 400 KB, so a long encode can
-- await between parts (a service call has 2 s of work at a time).
function M.b64(s: string, yield: (() -> ())?): string
	local n = #s
	local byte, char, E = string.byte, string.char, ENC
	local out = table.create(n // 12 + 2)
	local k = 0
	local big = n - n % 12
	for i = 1, big, 12 do
		local a1, a2, a3, b1, b2, b3, c1, c2, c3, d1, d2, d3 = byte(s, i, i + 11)
		local va, vb = a1 * 65536 + a2 * 256 + a3, b1 * 65536 + b2 * 256 + b3
		local vc, vd = c1 * 65536 + c2 * 256 + c3, d1 * 65536 + d2 * 256 + d3
		k += 1
		out[k] = char(E[va // 262144], E[(va // 4096) % 64], E[(va // 64) % 64], E[va % 64],
			E[vb // 262144], E[(vb // 4096) % 64], E[(vb // 64) % 64], E[vb % 64],
			E[vc // 262144], E[(vc // 4096) % 64], E[(vc // 64) % 64], E[vc % 64],
			E[vd // 262144], E[(vd // 4096) % 64], E[(vd // 64) % 64], E[vd % 64])
		if yield and k % 32768 == 0 then
			yield()
		end
	end
	local i = big + 1
	while i + 2 <= n do
		local a1, a2, a3 = byte(s, i, i + 2)
		local v = a1 * 65536 + a2 * 256 + a3
		k += 1
		out[k] = char(E[v // 262144], E[(v // 4096) % 64], E[(v // 64) % 64], E[v % 64])
		i += 3
	end
	local rest = n - i + 1
	if rest > 0 then
		local a1, a2 = byte(s, i, i + 1)
		local v = a1 * 65536 + (if rest == 2 then a2 * 256 else 0)
		k += 1
		out[k] = char(E[v // 262144], E[(v // 4096) % 64], if rest == 2 then E[(v // 64) % 64] else 61, 61)
	end
	return table.concat(out)
end

-- Base64 to bytes (whitespace ignored), or nil when it isn't base64.
-- (`yield` as for b64, about every 500 KB of text)
function M.unb64(s: string, yield: (() -> ())?): string?
	if type(s) ~= "string" then
		return nil
	end
	s = string.gsub(s, "%s", "")
	if #s % 4 ~= 0 or not string.find(s, "^[%w%+/]*=?=?$") then
		return nil
	end
	local body = string.gsub(s, "=+$", "")
	local n = #body
	local tail = n % 4
	if tail == 1 then
		return nil
	end
	local whole = n - tail
	local byte, char, D = string.byte, string.char, DEC
	local out = table.create(whole // 16 + 2)
	local k = 0
	local big = whole - whole % 16
	for i = 1, big, 16 do
		local a1, a2, a3, a4, b1, b2, b3, b4, c1, c2, c3, c4, d1, d2, d3, d4 = byte(body, i, i + 15)
		local va = D[a1] * 262144 + D[a2] * 4096 + D[a3] * 64 + D[a4]
		local vb = D[b1] * 262144 + D[b2] * 4096 + D[b3] * 64 + D[b4]
		local vc = D[c1] * 262144 + D[c2] * 4096 + D[c3] * 64 + D[c4]
		local vd = D[d1] * 262144 + D[d2] * 4096 + D[d3] * 64 + D[d4]
		k += 1
		out[k] = char(va // 65536, (va // 256) % 256, va % 256, vb // 65536, (vb // 256) % 256, vb % 256,
			vc // 65536, (vc // 256) % 256, vc % 256, vd // 65536, (vd // 256) % 256, vd % 256)
		if yield and k % 32768 == 0 then
			yield()
		end
	end
	for i = big + 1, whole, 4 do
		local c1, c2, c3, c4 = byte(body, i, i + 3)
		local v = D[c1] * 262144 + D[c2] * 4096 + D[c3] * 64 + D[c4]
		k += 1
		out[k] = char(v // 65536, (v // 256) % 256, v % 256)
	end
	if tail > 0 then
		local c1, c2, c3 = byte(body, whole + 1, n)
		local v = D[c1] * 262144 + D[c2] * 4096 + (if c3 then D[c3] else 0) * 64
		k += 1
		out[k] = if tail == 2 then char(v // 65536) else char(v // 65536, (v // 256) % 256)
	end
	return table.concat(out)
end

return M
