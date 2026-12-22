--!nonstrict
-- Fonts vector export can outline and embed (lane 22): the built-in subsets
-- of the app's own faces (engine/vx_font_data.luau, written at build time
-- from apps/zgx/fonts) and document fonts registered from their bytes
-- (lane 09's TypeFonts.bundle). A face is used only when it is the face the
-- Canvas draws with: same family, italic alike, weight within 50.

local Font = require("./vx_font")
local Png = require("./vx_png")

local M = {}

local ok_data, DATA = pcall(function() return require("./vx_font_data") end)
local faces: { [string]: { any } } = {} -- built-in (and non-document) faces, shared

local function add_to(into: { [string]: { any } }, family: string, weight: number, italic: boolean, entry: any)
	local key = string.lower(family)
	local list = into[key] or {}
	into[key] = list
	for i, f in list do
		if f.weight == weight and f.italic == italic then
			list[i] = entry
			return
		end
	end
	table.insert(list, entry)
end
local function add(family: string, weight: number, italic: boolean, entry: any)
	add_to(faces, family, weight, italic, entry)
end

if ok_data and type(DATA) == "table" then
	for _, f in DATA.faces or {} do
		add(f.family, f.weight, f.italic == true, { family = f.family, weight = f.weight, italic = f.italic == true, b64 = f.b64, z64 = f.z64, source = "built-in", subset = f.subset })
	end
end

-- zlib base64 to the bytes it holds.
function M.inflated(z64: string): string
	local bytes = Png.inflate(Font.unbase64(z64), 1)
	local parts = {}
	for i = 1, #bytes, 4096 do
		table.insert(parts, string.char(table.unpack(bytes, i, math.min(#bytes, i + 4095))))
	end
	return table.concat(parts)
end

-- Why a face's own OS/2 fsType keeps it out of an export file (outlines in
-- SVG, a subset embedded in PDF), or nil when it may go: installable,
-- editable or preview & print (the least restrictive bit wins); never
-- restricted-only, bitmap-only, or no-subsetting (PDF embeds subsets).
function M.denied(fstype: number?): string?
	local fs = fstype or 0
	if bit32.btest(fs, 0x200) then
		return "its font file allows bitmaps only"
	elseif bit32.btest(fs, 0x100) then
		return "its font file doesn't allow subsetting"
	end
	local lic = bit32.band(fs, 0xF)
	if lic == 0 or bit32.btest(lic, 0x8) or bit32.btest(lic, 0x4) then
		return nil
	end
	return "its font file doesn't allow embedding"
end

-- The face in `list` the Canvas draws at `weight` / `italic` (parsed on
-- first use), or nil: same italic, weight within 50.
local function pick(list: { any }?, weight: number?, italic: boolean?): any
	if not list then
		return nil
	end
	local want = weight or 400
	local best, gap = nil, math.huge
	for _, f in list do
		if f.italic == (italic == true) then
			local d = math.abs(f.weight - want)
			if d < gap then
				best, gap = f, d
			end
		end
	end
	if not best or gap >= 50 then
		return nil
	end
	if not best.font then
		if best.failed then
			return nil
		end
		local font = nil
		pcall(function()
			font = Font.parse(if best.z64 then M.inflated(best.z64) else Font.unbase64(best.b64))
		end)
		if not font then
			best.failed = true
			return nil
		end
		best.font = font
		font.family = best.family
		font.key = string.lower(best.family) .. ":" .. best.weight .. (if best.italic then "i" else "")
		font.subset = best.subset
	end
	return best.font
end

local function parse_bytes(data: string): (any, string?)
	local bytes = data
	if string.sub(data, 1, 4) ~= "\0\1\0\0" and string.sub(data, 1, 4) ~= "true" and string.sub(data, 1, 4) ~= "OTTO" then
		bytes = Font.unbase64(data)
	end
	return Font.parse(bytes)
end

-- One export's fonts: the built-in faces plus its own document's, and the
-- document families it may not use, why. Exports never share these, so two
-- documents with the same family name, exported at once (one waiting on
-- another), each get their own face or fallback. Called with a dot, as
-- opts.fonts: face(family, weight, italic), face_for(..., s), withheld(f),
-- register(family, weight, italic, data), families().
function M.set(): any
	local own: { [string]: { any } } = {}
	local held: { [string]: string } = {}
	local S: any = {}
	function S.face(family: string?, weight: number?, italic: boolean?): any
		if type(family) ~= "string" then
			return nil
		end
		local key = string.lower(family)
		return pick(own[key], weight, italic) or pick(faces[key], weight, italic)
	end
	function S.face_for(family: string?, weight: number?, italic: boolean?, s: string): any
		local face = S.face(family, weight, italic)
		if face and M.covers(face, s) then
			return face
		end
		return nil
	end
	function S.withheld(family: string?): string?
		return if type(family) == "string" then held[string.lower(family)] else nil
	end
	function S.withhold(family: string, why: string)
		held[string.lower(family)] = why
	end
	-- A document face from its bytes (or base64); one whose own file denies
	-- embedding is refused and its family withheld, whatever let it through.
	function S.register(family: string, weight: number?, italic: boolean?, data: string): (boolean, string?)
		if type(family) ~= "string" or family == "" or type(data) ~= "string" then
			return false, "bad font"
		end
		local font, err = parse_bytes(data)
		if not font then
			return false, err
		end
		local why = M.denied(font.fstype)
		if why then
			held[string.lower(family)] = why
			return false, why
		end
		local w = weight or font.weight or 400
		add_to(own, family, w, italic == true, { family = family, weight = w, italic = italic == true, font = font, source = "document" })
		return true
	end
	function S.families(): { string }
		local out, seen = {}, {}
		for _, t in { own, faces } do
			for key, list in t do
				if list[1] and not seen[key] then
					seen[key] = true
					table.insert(out, list[1].family)
				end
			end
		end
		table.sort(out)
		return out
	end
	function S.covers(face: any, str: string): boolean
		return M.covers(face, str)
	end
	return S
end

-- A document's export fonts (a fresh set): every face lane 09 bundles for
-- it, and the families its bundle skipped (not "missing") withheld.
-- Returns the set, how many faces were added and the families that failed.
function M.for_document(did: string?, doc: any): (any, number, { string })
	local S = M.set()
	local n, bad = 0, {}
	local ok, TypeFonts = pcall(function() return require("./type_fonts") end)
	if not ok or type(TypeFonts) ~= "table" or type(TypeFonts.bundle) ~= "function" then
		return S, 0, bad
	end
	local got, list, skipped = pcall(TypeFonts.bundle, did, doc)
	if not got or type(list) ~= "table" then
		return S, 0, bad
	end
	for _, sk in (if type(skipped) == "table" then skipped else {}) do
		if type(sk) == "table" and type(sk.family) == "string" and sk.why ~= "missing" then
			S.withhold(sk.family, "its font file doesn't allow embedding")
		end
	end
	for _, f in list do
		if type(f) == "table" and type(f.family) == "string" and type(f.base64) == "string" then
			if S.register(f.family, tonumber(f.weight) or 400, f.italic == true, f.base64) then
				n += 1
			else
				table.insert(bad, f.family)
			end
		end
	end
	return S, n, bad
end

-- The module's own set (built-in faces, plus faces registered here): the
-- calls below keep their meaning for callers outside an export.
local default = M.set()

function M.withheld(family: string?): string?
	return default.withheld(family)
end

-- A face from its bytes (or base64): a document face (the default) goes in
-- the module's own set and is checked like any; others are shared.
function M.register(family: string, weight: number?, italic: boolean?, data: string, source: string?): (boolean, string?)
	if (source or "document") == "document" then
		return default.register(family, weight, italic, data)
	end
	if type(family) ~= "string" or family == "" or type(data) ~= "string" then
		return false, "bad font"
	end
	local font, err = parse_bytes(data)
	if not font then
		return false, err
	end
	local w = weight or font.weight or 400
	add(family, w, italic == true, { family = family, weight = w, italic = italic == true, font = font, source = source })
	return true
end

-- The module's own set becomes this document's (callers outside an export).
function M.from_document(did: string?, doc: any): (number, { string })
	local S, n, bad = M.for_document(did, doc)
	default = S
	return n, bad
end

-- The parsed face the Canvas draws `family` at `weight` / `italic` with, or
-- nil (no bytes for it here).
function M.face(family: string?, weight: number?, italic: boolean?): any
	return default.face(family, weight, italic)
end

-- Whether a face has a glyph for every character of `s` (the Canvas falls
-- back to another font for the rest: then this face isn't what it draws).
function M.covers(face: any, s: string): boolean
	local ok, res = pcall(function()
		for _, cp in utf8.codes(s) do
			if cp ~= 10 and cp ~= 13 and cp ~= 9 and cp ~= 32 and face:gid(cp) == 0 then
				return false
			end
		end
		return true
	end)
	return ok and res == true
end

function M.face_for(family: string?, weight: number?, italic: boolean?, s: string): any
	return default.face_for(family, weight, italic, s)
end

function M.families(): { string }
	return default.families()
end

return M
