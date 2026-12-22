--!nocheck
-- Figma's binary format: a `fig-kiwi` (or `fig-jam.`) archive of two
-- compressed chunks, a Kiwi binary schema and a message in that schema
-- (github.com/evanw/kiwi). The schema travels with the file, so field names
-- come from the file itself. Decoding is generic; `want` limits which
-- NodeChange fields become tables (the rest are skipped, not kept).
local Codec = require("./fig_codec")
local M = {}

local byte, sub = string.byte, string.sub
local fail = Codec.fail
local P2 = {}
for i = 0, 63 do
	P2[i] = 2 ^ i
end

local KINDS = { [0] = "ENUM", "STRUCT", "MESSAGE" }
local BUILTIN = { "bool", "byte", "int", "uint", "float", "string", "int64", "uint64" }

-- ── archive ─────────────────────────────────────────────────────────────
function M.archive(data: string)
	local prelude = sub(data, 1, 8)
	if prelude ~= "fig-kiwi" and prelude ~= "fig-jam." and prelude ~= "fig-deck" then
		fail("not a Figma file (unexpected prelude)")
	end
	local version = Codec.u32(data, 9)
	local chunks = {}
	local p = 13
	local len = #data
	while p + 4 <= len do
		local n = Codec.u32(data, p)
		p += 4
		if p + n - 1 > len then
			fail("truncated Figma archive chunk")
		end
		table.insert(chunks, sub(data, p, p + n - 1))
		p += n
	end
	if #chunks < 2 then
		fail("Figma archive has no data chunk")
	end
	return { prelude = prelude, version = version, chunks = chunks }
end

-- ── reader ──────────────────────────────────────────────────────────────
local function reader(s: string)
	return { s = s, p = 1, n = #s }
end

local function rbyte(r): number
	local b = byte(r.s, r.p)
	if not b then
		fail("unexpected end of Kiwi data")
	end
	r.p += 1
	return b
end

local function varuint(r): number
	local v, shift = 0, 0
	local s, p = r.s, r.p
	while true do
		local b = byte(s, p)
		if not b then
			fail("unexpected end of Kiwi data")
		end
		p += 1
		v += (b % 128) * P2[shift]
		shift += 7
		if b < 128 or shift >= 35 then
			break
		end
	end
	r.p = p
	return v
end

local function varint(r): number
	local v = varuint(r)
	if v % 2 == 1 then
		return -((v - 1) / 2) - 1
	end
	return v / 2
end

local function varuint64(r): number
	local v, shift = 0, 0
	while true do
		local b = rbyte(r)
		if shift == 56 then
			v += b * P2[56]
			break
		end
		v += (b % 128) * P2[shift]
		shift += 7
		if b < 128 then
			break
		end
	end
	return v
end

local function varint64(r): number
	local v = varuint64(r)
	if v % 2 == 1 then
		return -((v - 1) / 2) - 1
	end
	return v / 2
end

local function float(r): number
	local s, p = r.s, r.p
	local b0 = byte(s, p)
	if not b0 then
		fail("unexpected end of Kiwi data")
	end
	if b0 == 0 then
		r.p = p + 1
		return 0
	end
	local b1, b2, b3 = byte(s, p + 1, p + 3)
	if not b3 then
		fail("unexpected end of Kiwi data")
	end
	r.p = p + 4
	local bits = b0 + b1 * 256 + b2 * 65536 + b3 * 16777216
	-- the exponent travels in the low byte: rotate it back into place
	bits = bit32.bor(bit32.lshift(bits, 23), bit32.rshift(bits, 9))
	local sign = if bits >= 0x80000000 then -1 else 1
	local exp = bit32.band(bit32.rshift(bits, 23), 0xFF)
	local mant = bit32.band(bits, 0x7FFFFF)
	if exp == 0 then
		return sign * mant * 2 ^ -149
	elseif exp == 255 then
		return if mant == 0 then sign * math.huge else 0 / 0
	end
	return sign * (1 + mant / 8388608) * 2 ^ (exp - 127)
end

local function str(r): string
	local s, p = r.s, r.p
	local e = string.find(s, "\0", p, true)
	if not e then
		fail("unterminated Kiwi string")
	end
	r.p = e + 1
	return sub(s, p, e - 1)
end

local function bytes(r): string
	local n = varuint(r)
	local p = r.p
	if p + n - 1 > r.n then
		fail("Kiwi byte array past the end")
	end
	r.p = p + n
	return sub(r.s, p, p + n - 1)
end

-- ── schema ──────────────────────────────────────────────────────────────
function M.schema(data: string)
	local r = reader(data)
	local count = varuint(r)
	if count > r.n - r.p + 1 then
		fail("Kiwi schema longer than the data")
	end
	local defs, byName = {}, {}
	for i = 1, count do
		local name = str(r)
		local kind = KINDS[rbyte(r)]
		if not kind then
			fail("bad Kiwi definition kind")
		end
		local nf = varuint(r)
		if nf > r.n - r.p + 1 then
			fail("Kiwi schema longer than the data")
		end
		local fields = {}
		for _ = 1, nf do
			local fname = str(r)
			local ftype = varint(r)
			local isArray = rbyte(r) % 2 == 1
			local value = varuint(r)
			table.insert(fields, { name = fname, type = ftype, array = isArray, value = value })
		end
		defs[i] = { name = name, kind = kind, fields = fields }
		byName[name] = defs[i]
	end
	for _, d in defs do
		d.byValue = {}
		for _, f in d.fields do
			if d.kind == "ENUM" then
				d.byValue[f.value] = f.name
			else
				local t = f.type
				if t < 0 then
					local b = BUILTIN[-t]
					if not b then
						fail("bad Kiwi builtin type")
					end
					f.type = b
				else
					local ref = defs[t + 1]
					if not ref then
						fail("bad Kiwi type reference")
					end
					f.type = ref
				end
				d.byValue[f.value] = f
			end
		end
	end
	return { defs = defs, byName = byName }
end

-- ── values ──────────────────────────────────────────────────────────────
local decodeDef

local function decodeOne(r, t, yield, want)
	if type(t) == "string" then
		if t == "bool" then
			return rbyte(r) ~= 0
		elseif t == "byte" then
			return rbyte(r)
		elseif t == "int" then
			return varint(r)
		elseif t == "uint" then
			return varuint(r)
		elseif t == "float" then
			return float(r)
		elseif t == "string" then
			return str(r)
		elseif t == "int64" then
			return varint64(r)
		else
			return varuint64(r)
		end
	end
	return decodeDef(r, t, want, yield)
end

local function decodeField(r, f, yield, want)
	if f.array then
		if f.type == "byte" then
			return bytes(r)
		end
		local n = varuint(r)
		if n > r.n - r.p + 1 then
			fail("Kiwi array longer than the data")
		end
		local out = table.create(n)
		local t = f.type
		for i = 1, n do
			out[i] = decodeOne(r, t, yield, want)
		end
		return out
	end
	return decodeOne(r, f.type, yield, want)
end

-- Skips one value without building it.
local skipOne
local function skipField(r, f)
	if f.array then
		if f.type == "byte" then
			bytes(r)
			return
		end
		local n = varuint(r)
		if n > r.n - r.p + 1 then
			fail("Kiwi array longer than the data")
		end
		for _ = 1, n do
			skipOne(r, f.type)
		end
		return
	end
	skipOne(r, f.type)
end
function skipOne(r, t)
	if type(t) == "string" then
		if t == "bool" or t == "byte" then
			rbyte(r)
		elseif t == "float" then
			if rbyte(r) ~= 0 then
				r.p += 3
			end
		elseif t == "string" then
			str(r)
		elseif t == "int64" or t == "uint64" then
			varuint64(r)
		else
			varuint(r)
		end
		return
	end
	if t.kind == "ENUM" then
		varuint(r)
	elseif t.kind == "STRUCT" then
		for _, f in t.fields do
			skipField(r, f)
		end
	else
		while true do
			local id = varuint(r)
			if id == 0 then
				break
			end
			local f = t.byValue[id]
			if not f then
				fail(`unknown field {id} in {t.name}`)
			end
			skipField(r, f)
		end
	end
end

local ticks = 0
function decodeDef(r, t, want, yield)
	if t.kind == "ENUM" then
		local v = varuint(r)
		return t.byValue[v] or v
	end
	local out = {}
	if t.kind == "STRUCT" then
		for _, f in t.fields do
			out[f.name] = decodeField(r, f, yield, want)
		end
		return out
	end
	while true do
		local id = varuint(r)
		if id == 0 then
			break
		end
		local f = t.byValue[id]
		if not f then
			fail(`unknown field {id} in {t.name}`)
		end
		local w = want and want[t.name]
		if w and not w[f.name] then
			skipField(r, f)
		else
			out[f.name] = decodeField(r, f, yield, want)
		end
	end
	ticks += 1
	if yield and ticks % 2000 == 0 then
		yield()
	end
	return out
end

-- Decodes the root message. `want = { NodeChange = { field = true } }`.
function M.decode(schema, data: string, root: string?, want, yield)
	local def = schema.byName[root or "Message"]
	if not def then
		fail("schema has no " .. (root or "Message"))
	end
	return decodeDef(reader(data), def, want, yield)
end

-- A whole Figma buffer (archive bytes): { message, version, prelude }.
function M.read(data: string, want, yield, limit: number?)
	local a = M.archive(data)
	local schemaBytes = Codec.decompress(a.chunks[1], yield, limit)
	local schema = M.schema(schemaBytes)
	local body = Codec.decompress(a.chunks[2], yield, limit)
	local message = M.decode(schema, body, "Message", want, yield)
	return { message = message, version = a.version, prelude = a.prelude, extra = #a.chunks - 2 }
end

-- Low-level, for tests and the fixture writer.
M._reader, M._float, M._varuint, M._varint = reader, float, varuint, varint
return M
