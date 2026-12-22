--!nonstrict
-- engine/type_sfnt.luau against real fonts: p09_typography_test.py writes
-- tests/type_fixtures.luau (base64 of a bundled TTF, a variable TTF when the
-- machine has one, WOFF copies made with zlib, raw DEFLATE streams) and runs
-- this beside an assembled copy.
local Sfnt = require("../engine/type_sfnt")
local F = require("./type_fixtures")

local failures = 0
local function check(ok: any, what: string)
	if ok then
		print("ok   " .. what)
	else
		failures += 1
		print("FAIL " .. what)
	end
end

-- base64
check(Sfnt.b64("") == "" and Sfnt.b64("f") == "Zg==" and Sfnt.b64("fo") == "Zm8=" and Sfnt.b64("foo") == "Zm9v", "base64 encodes RFC 4648 vectors")
check(Sfnt.unb64("Zm9vYmFy") == "foobar" and Sfnt.unb64("Zm9vYg==") == "foob" and Sfnt.unb64("Zm9vYmE=") == "fooba", "base64 decodes RFC 4648 vectors")
check(Sfnt.unb64("not base64!") == nil and Sfnt.unb64("abc") == nil, "base64 refuses junk")
local all = {}
for i = 0, 255 do
	table.insert(all, string.char(i))
end
local bin = table.concat(all)
check(Sfnt.unb64(Sfnt.b64(bin)) == bin, "base64 round-trips every byte")

-- inflate: Python's zlib output (dynamic, fixed and stored blocks)
for name, case in F.deflate do
	local raw = Sfnt.unb64(case.raw)
	local out, why = Sfnt.inflate(Sfnt.unb64(case.z), 1, #raw + 16)
	check(out == raw, "inflate " .. name .. (if why then " (" .. why .. ")" else ""))
end
local trunc = Sfnt.unb64(F.deflate.dynamic.z)
check(Sfnt.inflate(string.sub(trunc, 1, #trunc // 2), 1) == nil, "inflate reports a truncated stream")
check(Sfnt.inflate(Sfnt.unb64(F.deflate.dynamic.z), 1, 10) == nil, "inflate keeps to its size limit")

-- a static TrueType face
local ttf = Sfnt.unb64(F.ttf)
check(Sfnt.kind(ttf) == "sfnt", "a TTF is sfnt")
local faces, why = Sfnt.faces(ttf)
check(faces and #faces == 1, "one face" .. tostring(why))
local f = faces[1]
check(f.family == F.ttf_family, "family from the name table: " .. tostring(f.family))
check(f.weight == F.ttf_weight and f.italic == false, "weight and italic from OS/2: " .. tostring(f.weight))
check(type(f.lh) == "number" and f.lh > 0.8 and f.lh < 2, "own line height " .. tostring(f.lh))
check(f.variable == false and #f.axes == 0, "a static face has no axes")
check(type(f.embedding) == "string" and f.bundle ~= nil, "embedding read: " .. tostring(f.embedding))
check(f.license_url == nil or type(f.license_url) == "string", "licence url is text when present")

-- WOFF 1.0 (compressed and stored tables) unwraps to the same faces
for _, k in { "woff", "woff_stored" } do
	local w = Sfnt.unb64(F[k])
	check(Sfnt.kind(w) == "woff", k .. " is woff")
	local plain, err = Sfnt.unwrap(w)
	check(plain ~= nil, k .. " unwraps " .. tostring(err))
	local wf = plain and Sfnt.faces(plain)
	check(wf and wf[1].family == f.family and wf[1].weight == f.weight, k .. " keeps family and weight")
	local direct = Sfnt.faces(w)
	check(direct and direct[1].family == f.family, k .. " reads directly")
	-- every table identical to the original
	local t1, t2 = Sfnt.tables(ttf), plain and Sfnt.tables(plain)
	local same = t2 ~= nil
	for tag, r in t1 do
		local r2 = t2 and t2[tag]
		if not r2 or string.sub(ttf, r[1], r[1] + r[2] - 1) ~= string.sub(plain, r2[1], r2[1] + r2[2] - 1) then
			same = false
		end
	end
	check(same, k .. ": every table's bytes as the original's")
end

-- WOFF2 and junk
local w2, w2why = Sfnt.faces("wOF2" .. string.rep("\0", 60))
check(w2 == nil and string.find(w2why, "WOFF2", 1, true), "WOFF2 refused by name")
check(Sfnt.faces("hello world, not a font") == nil, "junk is not a font")
check(Sfnt.faces(string.sub(ttf, 1, 200)) == nil, "a truncated font is not a font")

-- renaming
local renamed, rwhy = Sfnt.renamed(ttf, "Brand Sans", "Regular")
check(renamed ~= nil, "renamed " .. tostring(rwhy))
local rf = renamed and Sfnt.faces(renamed)
check(rf and rf[1].family == "Brand Sans" and rf[1].sub == "Regular" and rf[1].weight == f.weight, "renamed face files under the new family")
check(rf and rf[1].full == "Brand Sans", "full name follows")
local r2 = Sfnt.renamed(ttf, "Ünïcode 字体", "Bold Italic")
local rf2 = r2 and Sfnt.faces(r2)
check(rf2 and rf2[1].family == "Ünïcode 字体" and rf2[1].sub == "Bold Italic", "renaming keeps non-ASCII names")
check(Sfnt.subfamily(700, true) == "Bold Italic" and Sfnt.subfamily(400, true) == "Italic" and Sfnt.subfamily(380, false) == "Regular", "subfamily names")

-- embedding permissions
local e0, b0 = Sfnt.embedding(0)
local e2, b2 = Sfnt.embedding(2)
local e8, b8 = Sfnt.embedding(8)
local e9, b9 = Sfnt.embedding(0x0208)
check(b0 and e0 == "Installable", "fsType 0 installable")
check(not b2 and string.find(e2, "Restricted", 1, true), "fsType 2 restricted: not bundled")
check(b8 and e8 == "Editable embedding", "fsType 8 editable")
check(not b9 and e9 == "Bitmap embedding only", "bitmap-only not bundled")
local e4, b4, v4 = Sfnt.embedding(4)
local _, _, v2 = Sfnt.embedding(2)
local _, _, v8 = Sfnt.embedding(8)
check(not b4 and v4 and string.find(e4, "Preview", 1, true), "fsType 4 preview and print: HTML yes, an editable copy no")
check(not v2 and v8 and select(3, Sfnt.embedding(0x0204)) == false, "view: restricted and bitmap-only no, editable yes")
-- by OS/2 version: before 3 several bits mean the least restrictive; from 3 they are malformed: the strictest
check(select(2, Sfnt.embedding(0x000C, 2)) and not select(2, Sfnt.embedding(0x000C, 4)) and select(3, Sfnt.embedding(0x000C, 4)), "8|4: editable at v2, preview-only at v4")
check(not select(3, Sfnt.embedding(0x0006, 4)) and select(3, Sfnt.embedding(0x0006, 1)), "4|2: preview at v1, restricted at v4")
check(not select(2, Sfnt.embedding(0x0001, 4)) and select(2, Sfnt.embedding(0x0001, 1)), "reserved bit 0: refused from v3, ignored before")
check(not select(2, Sfnt.embedding(nil)) and not select(3, Sfnt.embedding(nil)) and not select(2, Sfnt.embedding(false)), "no OS/2 table or a damaged one: no export")
check(not select(2, Sfnt.embedding(0x0208, 1)) and not select(3, Sfnt.embedding(0x0208, 1)), "bitmap-only wins over editable")
check(select(2, Sfnt.embedding(0x000C)) and select(2, Sfnt.embedding(0x0006)) == false and select(3, Sfnt.embedding(0x0006)), "several bits: the least restrictive")

-- a variable face (when the machine has one)
if F.var then
	local vf = Sfnt.faces(Sfnt.unb64(F.var))
	local v = vf and vf[1]
	check(v and v.variable, "variable face has fvar")
	local tags = {}
	for _, a in (v and v.axes or {}) do
		tags[a.tag] = a
	end
	for tag, range in F.var_axes do
		local a = tags[tag]
		check(a and math.abs(a.start - range[1]) < 0.01 and math.abs(a["end"] - range[2]) < 0.01, `axis {tag} {range[1]}-{range[2]}`)
	end
	check(v and #v.instances >= F.var_instances, "named instances: " .. tostring(v and #v.instances))
	check(v and v.instances[1] and type(v.instances[1].name) == "string" and next(v.instances[1].coords) ~= nil, "an instance has a name and coordinates")
else
	print("skip variable face: none installed")
end

-- a collection (two faces built by the driver)
if F.ttc then
	local cf = Sfnt.faces(Sfnt.unb64(F.ttc))
	check(cf and #cf == 2 and cf[1].family == f.family and cf[2].index == 1, "a collection lists each face")
end

print(if failures == 0 then "type_sfnt: all passed" else `type_sfnt: {failures} failed`)
if failures > 0 then
	error("failures")
end
