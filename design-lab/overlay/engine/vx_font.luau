--!nonstrict
-- TrueType outlines for vector export (lane 22): enough of an sfnt to draw
-- and embed text. Reads head, hhea, maxp, hmtx, loca, glyf, cmap (formats 4
-- and 12), OS/2, post and kerning (GPOS pair adjustment, formats 1 and 2,
-- through extension lookups; else the old `kern` table). CFF fonts are
-- refused: export falls back for them. Pure: no I/O.
--
--   local f, err = Font.parse(bytes)
--   f:gid(codepoint)          -> glyph id (0 when missing)
--   f:advance(gid)            -> units
--   f:kern(left, right)       -> units (0 when none)
--   f:outline(gid)            -> { {"M",x,y} | {"L",x,y} | {"Q",cx,cy,x,y} | {"Z"} } in units, y up
--   f.upm, f.ascent, f.descent (positive, units), f.bbox, f.italic_angle, f.cap, f.bytes

local M = {}
M.__index = M

local function u8(s: string, at: number): number
	return string.byte(s, at + 1) or 0
end
local function u16(s: string, at: number): number
	local a, b = string.byte(s, at + 1, at + 2)
	return (a or 0) * 256 + (b or 0)
end
local function i16(s: string, at: number): number
	local v = u16(s, at)
	return if v >= 32768 then v - 65536 else v
end
local function u32(s: string, at: number): number
	local a, b, c, d = string.byte(s, at + 1, at + 4)
	return (((a or 0) * 256 + (b or 0)) * 256 + (c or 0)) * 256 + (d or 0)
end
M.u16, M.i16, M.u32 = u16, i16, u32

-- Base64 to bytes (standard alphabet, padding and whitespace ignored).
local B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local AT: { [number]: number } = {}
for i = 1, 64 do
	AT[string.byte(B64, i)] = i - 1
end
function M.unbase64(s: string): string
	local out = {}
	local bits, n = 0, 0
	local chunk = {}
	for i = 1, #s do
		local v = AT[string.byte(s, i)]
		if v then
			bits = bit32.bor(bit32.lshift(bit32.band(bits, 0xFFFF), 6), v)
			n += 6
			if n >= 8 then
				n -= 8
				table.insert(chunk, bit32.band(bit32.rshift(bits, n), 255))
				if #chunk >= 4096 then
					table.insert(out, string.char(table.unpack(chunk)))
					table.clear(chunk)
				end
			end
		end
	end
	if #chunk > 0 then
		table.insert(out, string.char(table.unpack(chunk)))
	end
	return table.concat(out)
end
function M.base64(s: string): string
	local out = {}
	for i = 1, #s, 3 do
		local a, b, c = string.byte(s, i, i + 2)
		local n = a * 65536 + (b or 0) * 256 + (c or 0)
		local q1, q2, q3, q4 = bit32.rshift(n, 18), bit32.band(bit32.rshift(n, 12), 63), bit32.band(bit32.rshift(n, 6), 63), bit32.band(n, 63)
		table.insert(out, string.sub(B64, q1 + 1, q1 + 1) .. string.sub(B64, q2 + 1, q2 + 1)
			.. (if b then string.sub(B64, q3 + 1, q3 + 1) else "=") .. (if c then string.sub(B64, q4 + 1, q4 + 1) else "="))
	end
	return table.concat(out)
end

local function cmap_of(s: string, base: number): ((number) -> number)?
	local n = u16(s, base + 2)
	local best, best_score = nil, -1
	for i = 0, n - 1 do
		local rec = base + 4 + i * 8
		local pid, eid, off = u16(s, rec), u16(s, rec + 2), u32(s, rec + 4)
		local sub = base + off
		local fmt = u16(s, sub)
		local score = -1
		if fmt == 12 and (pid == 0 or (pid == 3 and eid == 10)) then
			score = 3
		elseif fmt == 4 and (pid == 0 or (pid == 3 and (eid == 1 or eid == 0))) then
			score = 2
		end
		if score > best_score then
			best, best_score = sub, score
		end
	end
	if not best then
		return nil
	end
	local fmt = u16(s, best)
	local memo: { [number]: number } = {}
	if fmt == 4 then
		local segx2 = u16(s, best + 6)
		local ends = best + 14
		local starts = ends + segx2 + 2
		local deltas = starts + segx2
		local ranges = deltas + segx2
		return function(cp: number): number
			if memo[cp] then
				return memo[cp]
			end
			local g = 0
			if cp <= 0xFFFF then
				for k = 0, segx2 / 2 - 1 do
					local e = u16(s, ends + k * 2)
					if cp <= e then
						local st = u16(s, starts + k * 2)
						if cp >= st then
							local delta = u16(s, deltas + k * 2)
							local ro = u16(s, ranges + k * 2)
							if ro == 0 then
								g = (cp + delta) % 65536
							else
								local at = ranges + k * 2 + ro + (cp - st) * 2
								local v = u16(s, at)
								g = if v ~= 0 then (v + delta) % 65536 else 0
							end
						end
						break
					end
				end
			end
			memo[cp] = g
			return g
		end
	elseif fmt == 12 then
		local groups = u32(s, best + 12)
		return function(cp: number): number
			if memo[cp] then
				return memo[cp]
			end
			local g = 0
			local lo, hi = 0, groups - 1
			while lo <= hi do
				local mid = (lo + hi) // 2
				local rec = best + 16 + mid * 12
				local st, en = u32(s, rec), u32(s, rec + 4)
				if cp < st then
					hi = mid - 1
				elseif cp > en then
					lo = mid + 1
				else
					g = u32(s, rec + 8) + cp - st
					break
				end
			end
			memo[cp] = g
			return g
		end
	end
	return nil
end

-- Coverage table: glyph -> index (or nil).
local function coverage(s: string, at: number): (number) -> number?
	local fmt = u16(s, at)
	local map: { [number]: number } = {}
	if fmt == 1 then
		for i = 0, u16(s, at + 2) - 1 do
			map[u16(s, at + 4 + i * 2)] = i
		end
	elseif fmt == 2 then
		for i = 0, u16(s, at + 2) - 1 do
			local r = at + 4 + i * 6
			local st, en, idx = u16(s, r), u16(s, r + 2), u16(s, r + 4)
			for g = st, en do
				map[g] = idx + g - st
			end
		end
	end
	return function(g: number): number?
		return map[g]
	end
end
local function class_def(s: string, at: number): (number) -> number
	local map: { [number]: number } = {}
	local fmt = u16(s, at)
	if fmt == 1 then
		local first = u16(s, at + 2)
		for i = 0, u16(s, at + 4) - 1 do
			map[first + i] = u16(s, at + 6 + i * 2)
		end
	elseif fmt == 2 then
		for i = 0, u16(s, at + 2) - 1 do
			local r = at + 4 + i * 6
			local st, en, c = u16(s, r), u16(s, r + 2), u16(s, r + 4)
			for g = st, en do
				map[g] = c
			end
		end
	end
	return function(g: number): number
		return map[g] or 0
	end
end
-- A ValueRecord's x advance (the only field a horizontal kern changes).
local function value_size(vf: number): number
	local n = 0
	for b = 0, 7 do
		if bit32.btest(vf, bit32.lshift(1, b)) then
			n += 2
		end
	end
	return n
end
local function x_advance(s: string, at: number, vf: number): number
	if not bit32.btest(vf, 4) then
		return 0
	end
	local off = 0
	if bit32.btest(vf, 1) then
		off += 2
	end
	if bit32.btest(vf, 2) then
		off += 2
	end
	return i16(s, at + off)
end

local function gpos_kern(s: string, base: number): ((number, number) -> number)?
	local feats, lookups = base + u16(s, base + 6), base + u16(s, base + 8)
	local wanted: { [number]: boolean } = {}
	for i = 0, u16(s, feats) - 1 do
		local rec = feats + 2 + i * 6
		if string.sub(s, rec + 1, rec + 4) == "kern" then
			local f = feats + u16(s, rec + 4)
			for j = 0, u16(s, f + 2) - 1 do
				wanted[u16(s, f + 4 + j * 2)] = true
			end
		end
	end
	local subs = {}
	for li = 0, u16(s, lookups) - 1 do
		if wanted[li] then
			local l = lookups + u16(s, lookups + 2 + li * 2)
			local kind = u16(s, l)
			for k = 0, u16(s, l + 4) - 1 do
				local st = l + u16(s, l + 6 + k * 2)
				local t = kind
				if t == 9 then
					t = u16(s, st + 2)
					st = st + u32(s, st + 4)
				end
				if t == 2 then
					table.insert(subs, st)
				end
			end
		end
	end
	if #subs == 0 then
		return nil
	end
	local parsed = {}
	for _, st in subs do
		local fmt = u16(s, st)
		local cov = coverage(s, st + u16(s, st + 2))
		local vf1, vf2 = u16(s, st + 4), u16(s, st + 6)
		local sz1, sz2 = value_size(vf1), value_size(vf2)
		if fmt == 1 then
			table.insert(parsed, function(a: number, b: number): number?
				local i = cov(a)
				if not i then
					return nil
				end
				local set = st + u16(s, st + 10 + i * 2)
				local n = u16(s, set)
				local rec = 2 + sz1 + sz2
				local lo, hi = 0, n - 1
				while lo <= hi do
					local mid = (lo + hi) // 2
					local r = set + 2 + mid * rec
					local g = u16(s, r)
					if g == b then
						return x_advance(s, r + 2, vf1)
					elseif g < b then
						lo = mid + 1
					else
						hi = mid - 1
					end
				end
				return nil
			end)
		elseif fmt == 2 then
			local c1, c2 = class_def(s, st + u16(s, st + 8)), class_def(s, st + u16(s, st + 10))
			local n2 = u16(s, st + 14)
			table.insert(parsed, function(a: number, b: number): number?
				if not cov(a) then
					return nil
				end
				local r = st + 16 + (c1(a) * n2 + c2(b)) * (sz1 + sz2)
				return x_advance(s, r, vf1)
			end)
		end
	end
	local memo: { [number]: number } = {}
	return function(a: number, b: number): number
		local key = a * 65536 + b
		local hit = memo[key]
		if hit then
			return hit
		end
		local v = 0
		for _, f in parsed do
			local got = f(a, b)
			if got then
				v = got
				break
			end
		end
		memo[key] = v
		return v
	end
end

local function kern_table(s: string, base: number): ((number, number) -> number)?
	if u16(s, base) ~= 0 then
		return nil
	end
	local map: { [number]: number } = {}
	local at = base + 4
	for _ = 1, u16(s, base + 2) do
		local len, cov = u16(s, at + 2), u16(s, at + 4)
		if bit32.rshift(cov, 8) == 0 and bit32.btest(cov, 1) then
			local n = u16(s, at + 6)
			for i = 0, n - 1 do
				local r = at + 14 + i * 6
				map[u16(s, r) * 65536 + u16(s, r + 2)] = i16(s, r + 4)
			end
		end
		at += len
	end
	return function(a: number, b: number): number
		return map[a * 65536 + b] or 0
	end
end

function M.parse(bytes: string): (any, string?)
	if type(bytes) ~= "string" or #bytes < 12 then
		return nil, "not a font"
	end
	local tag = string.sub(bytes, 1, 4)
	if tag == "OTTO" then
		return nil, "CFF outlines aren't supported"
	elseif tag == "ttcf" then
		return nil, "font collections aren't supported"
	elseif tag ~= "\0\1\0\0" and tag ~= "true" then
		return nil, "not a TrueType font"
	end
	local t: { [string]: number } = {}
	local lens: { [string]: number } = {}
	for i = 0, u16(bytes, 4) - 1 do
		local rec = 12 + i * 16
		local name = string.sub(bytes, rec + 1, rec + 4)
		t[name] = u32(bytes, rec + 8)
		lens[name] = u32(bytes, rec + 12)
	end
	for _, need in { "head", "hhea", "maxp", "hmtx", "loca", "glyf", "cmap" } do
		if not t[need] then
			return nil, `the font has no {need} table`
		end
	end
	local s = bytes
	local head, hhea = t.head, t.hhea
	local self: any = setmetatable({ bytes = bytes }, M)
	self.upm = u16(s, head + 18)
	if self.upm <= 0 then
		return nil, "bad unitsPerEm"
	end
	self.bbox = { i16(s, head + 36), i16(s, head + 38), i16(s, head + 40), i16(s, head + 42) }
	self.long_loca = i16(s, head + 50) == 1
	self.ascent, self.descent = i16(s, hhea + 4), -i16(s, hhea + 6)
	self.gap = i16(s, hhea + 8)
	self.nmetrics = u16(s, hhea + 34)
	self.nglyphs = u16(s, t.maxp + 4)
	self.cap = math.floor(self.ascent * 0.7)
	self.weight = 400
	if t["OS/2"] then
		local o = t["OS/2"]
		self.weight = u16(s, o + 4)
		self.fstype = u16(s, o + 8) -- embedding permissions (OS/2 fsType)
		local fs = u16(s, o + 62)
		if bit32.btest(fs, 128) then
			-- USE_TYPO_METRICS: what the shaper (swash) reads then
			self.ascent, self.descent = i16(s, o + 68), -i16(s, o + 70)
			self.gap = i16(s, o + 72)
		end
		if u16(s, o) >= 2 and (lens["OS/2"] or 0) >= 90 then
			local cap = i16(s, o + 88)
			if cap > 0 then
				self.cap = cap
			end
		end
	end
	self.italic_angle = if t.post then i16(s, t.post + 4) + u16(s, t.post + 6) / 65536 else 0
	self.t = t
	self.lens = lens
	self.gid_of = cmap_of(s, t.cmap)
	if not self.gid_of then
		return nil, "the font has no Unicode cmap"
	end
	self.kern_of = (if t.GPOS then gpos_kern(s, t.GPOS) else nil) or (if t.kern then kern_table(s, t.kern) else nil)
	self.cache = {}
	return self
end

function M.gid(self: any, cp: number): number
	return self.gid_of(cp)
end

function M.advance(self: any, g: number): number
	local h = self.t.hmtx
	if g < self.nmetrics then
		return u16(self.bytes, h + g * 4)
	end
	return u16(self.bytes, h + (self.nmetrics - 1) * 4)
end

function M.kern(self: any, a: number, b: number): number
	if not self.kern_of or a == 0 or b == 0 then
		return 0
	end
	return self.kern_of(a, b)
end

local function loca(self: any, g: number): (number, number)
	local s, l = self.bytes, self.t.loca
	if self.long_loca then
		return u32(s, l + g * 4), u32(s, l + g * 4 + 4)
	end
	return u16(s, l + g * 2) * 2, u16(s, l + g * 2 + 2) * 2
end

-- Contours of a simple glyph as quadratic commands, or a composite's parts.
local function glyph_cmds(self: any, g: number, depth: number): { any }
	if g < 0 or g >= self.nglyphs or depth > 8 then
		return {}
	end
	local s = self.bytes
	local a, b = loca(self, g)
	if b <= a then
		return {}
	end
	local at = self.t.glyf + a
	local nc = i16(s, at)
	local out = {}
	if nc >= 0 then
		local ends = {}
		for i = 0, nc - 1 do
			ends[i + 1] = u16(s, at + 10 + i * 2)
		end
		local npts = if nc > 0 then ends[nc] + 1 else 0
		local p = at + 10 + nc * 2
		p += 2 + u16(s, p)
		local flags = table.create(npts)
		local i = 1
		while i <= npts do
			local f = u8(s, p)
			p += 1
			flags[i] = f
			i += 1
			if bit32.btest(f, 8) then
				local r = u8(s, p)
				p += 1
				for _ = 1, r do
					flags[i] = f
					i += 1
				end
			end
		end
		local xs, ys = table.create(npts), table.create(npts)
		local v = 0
		for k = 1, npts do
			local f = flags[k]
			if bit32.btest(f, 2) then
				local d = u8(s, p)
				p += 1
				v += if bit32.btest(f, 16) then d else -d
			elseif not bit32.btest(f, 16) then
				v += i16(s, p)
				p += 2
			end
			xs[k] = v
		end
		v = 0
		for k = 1, npts do
			local f = flags[k]
			if bit32.btest(f, 4) then
				local d = u8(s, p)
				p += 1
				v += if bit32.btest(f, 32) then d else -d
			elseif not bit32.btest(f, 32) then
				v += i16(s, p)
				p += 2
			end
			ys[k] = v
		end
		local first = 1
		for c = 1, nc do
			local last = ends[c] + 1
			local n = last - first + 1
			if n >= 2 then
				local function pt(k: number): (number, number, boolean)
					local idx = first + ((k - 1) % n)
					return xs[idx], ys[idx], bit32.btest(flags[idx], 1)
				end
				local f = nil
				for k = 1, n do
					local _, _, on = pt(k)
					if on then
						f = k
						break
					end
				end
				local sx, sy, from, count
				if f then
					sx, sy = pt(f)
					from, count = f + 1, n - 1
				else
					-- all off-curve: start between the last and the first
					local ax, ay = pt(n)
					local bx, by = pt(1)
					sx, sy = (ax + bx) / 2, (ay + by) / 2
					from, count = 1, n
				end
				table.insert(out, { "M", sx, sy })
				local cx, cy, pending = 0, 0, false
				for k = from, from + count - 1 do
					local x, y, on = pt(k)
					if on then
						if pending then
							table.insert(out, { "Q", cx, cy, x, y })
							pending = false
						else
							table.insert(out, { "L", x, y })
						end
					else
						if pending then
							table.insert(out, { "Q", cx, cy, (cx + x) / 2, (cy + y) / 2 })
						end
						cx, cy, pending = x, y, true
					end
				end
				if pending then
					table.insert(out, { "Q", cx, cy, sx, sy })
				end
				table.insert(out, { "Z" })
			end
			first = last + 1
		end
	else
		local p = at + 10
		while true do
			local flags, gi = u16(s, p), u16(s, p + 2)
			p += 4
			local dx, dy
			if bit32.btest(flags, 1) then
				dx, dy = i16(s, p), i16(s, p + 2)
				p += 4
			else
				dx, dy = u8(s, p), u8(s, p + 1)
				if dx >= 128 then
					dx -= 256
				end
				if dy >= 128 then
					dy -= 256
				end
				p += 2
			end
			local ma, mb, mc, md = 1, 0, 0, 1
			if bit32.btest(flags, 8) then
				ma = i16(s, p) / 16384
				md = ma
				p += 2
			elseif bit32.btest(flags, 64) then
				ma, md = i16(s, p) / 16384, i16(s, p + 2) / 16384
				p += 4
			elseif bit32.btest(flags, 128) then
				ma, mb, mc, md = i16(s, p) / 16384, i16(s, p + 2) / 16384, i16(s, p + 4) / 16384, i16(s, p + 6) / 16384
				p += 8
			end
			if not bit32.btest(flags, 2) then
				dx, dy = 0, 0 -- point matching: rare, left at the origin
			end
			for _, cmd in glyph_cmds(self, gi, depth + 1) do
				local c = { cmd[1] }
				for k = 2, #cmd, 2 do
					local x, y = cmd[k], cmd[k + 1]
					c[k] = ma * x + mc * y + dx
					c[k + 1] = mb * x + md * y + dy
				end
				table.insert(out, c)
			end
			if not bit32.btest(flags, 32) then
				break
			end
		end
	end
	return out
end

function M.outline(self: any, g: number): { any }
	local hit = self.cache[g]
	if hit then
		return hit
	end
	local cmds = glyph_cmds(self, g, 0)
	self.cache[g] = cmds
	return cmds
end

return M
