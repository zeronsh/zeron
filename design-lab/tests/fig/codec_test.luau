--!nocheck
-- luau tests/fig/codec_test.luau -a OVERLAY_ENGINE_DIR FIXTURE_DIR
-- Zstandard, zlib, raw and stored DEFLATE against CPython's encoders, then
-- the Kiwi archive, schema and message of the generated Figma files.
local engine, fx = ...
local Codec = require(engine .. "/fig_codec")
local Kiwi = require(engine .. "/fig_kiwi")
local cases = require(fx .. "/codec_cases")

local passed, failed = 0, 0
local function check(name, ok, msg)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(msg))
	end
end

local names = {}
for name in cases do
	table.insert(names, name)
end
table.sort(names)
local t0 = os.clock()
local bytes = 0
for _, name in names do
	local c = cases[name]
	local comp = Codec.decode64(c.c)
	local want = Codec.decode64(c.d)
	local ok, got = pcall(function()
		if name:match("^zstd") then
			return Codec.unzstd(comp)
		elseif name:match("^raw") then
			return (Codec.inflate(comp))
		end
		return Codec.unzlib(comp)
	end)
	check(name, ok and got == want, if ok then `length {#got} want {#want}` else got)
	bytes += c.n
end
print(string.format("codecs: %d cases, %.1f MB in %.2fs", #names, bytes / 1048576, os.clock() - t0))

-- auto-detection and base64 round trip
check("decompress detects zstd", Codec.decompress(Codec.decode64(cases.zstd_text_3.c)) == Codec.decode64(cases.zstd_text_3.d))
check("decompress detects zlib", Codec.decompress(Codec.decode64(cases.zlib_runs.c)) == Codec.decode64(cases.zlib_runs.d))
for _, s in { "", "a", "ab", "abc", "abcd", string.rep("\0\255x", 1001) } do
	check("base64 " .. #s, Codec.decode64(Codec.encode64(s)) == s)
end

-- corrupt input fails with a message instead of looping or crashing
local okc, err = pcall(Codec.unzstd, "\40\181\47\253\0\0\0\5")
check("truncated zstd fails", not okc and tostring(err):match("bad_file"), err)
okc, err = pcall(Codec.inflate, "\255\255\255")
check("bad deflate fails", not okc and tostring(err):match("bad_file"), err)

-- size caps: small inputs that would grow to 8 MiB stop at the limit
local bombs = require(fx .. "/bombs")
local MiB = 1048576
local function capped(name, f)
	local t0 = os.clock()
	local ok, e = pcall(f)
	check(name .. " stops at the limit", not ok and tostring(e):match("bad_file") and tostring(e):match("larger than"), e)
	check(name .. " stops early", os.clock() - t0 < 5, os.clock() - t0)
end
capped("zlib bomb", function()
	return Codec.unzlib(Codec.decode64(bombs.zlib), nil, MiB)
end)
capped("deflate bomb", function()
	return Codec.inflate(Codec.decode64(bombs.raw), 1, nil, MiB)
end)
capped("zstd bomb", function()
	return Codec.unzstd(Codec.decode64(bombs.zstd), nil, MiB)
end)
check("zstd bomb decodes under a higher limit", #Codec.unzstd(Codec.decode64(bombs.zstd), nil, 9 * MiB) == 8 * MiB)
do
	local z = Codec.decode64(bombs.zip)
	local e = Codec.zip_entries(z)["canvas.fig"]
	capped("zip bomb", function()
		return Codec.zip_read(z, e, nil, MiB)
	end)
	local s = Codec.decode64(bombs.zip_stored)
	local se = Codec.zip_entries(s)["canvas.fig"]
	local okS, errS = pcall(Codec.zip_read, s, se, nil, 256 * 1024)
	check("stored entry over the limit refused", not okS and tostring(errS):match("bad_file"), errS)
	check("stored entry under the limit read", #Codec.zip_read(s, se, nil, MiB) == 300 * 1024)
end
capped("kiwi data bomb", function()
	return Kiwi.read(Codec.decode64(bombs.kiwi), nil, nil, MiB)
end)
-- broken containers say so instead of failing inside the reader
for name, want in { zip_cut = "ZIP", zip_local_bad = "ZIP", huge_schema = "Kiwi" } do
	local okb, errb = pcall(function()
		local data = Codec.decode64(bombs[name])
		if Codec.is_zip(data) or name:match("^zip") then
			local es = Codec.zip_entries(data)
			return Codec.zip_read(data, es["canvas.fig"], nil, MiB)
		end
		return Kiwi.read(data, nil, nil, MiB)
	end)
	check(name .. " explained", not okb and tostring(errb):match("bad_file") and tostring(errb):find(want, 1, true), errb)
end
do
	local okc2, errc2 = pcall(function()
		local data = Codec.decode64(bombs.zip_stored_cut)
		return Codec.zip_read(data, Codec.zip_entries(data)["canvas.fig"], nil, MiB)
	end)
	check("stored entry cut short", not okc2 and tostring(errc2):match("cut short"), errc2)
end

-- Kiwi: the generated archives
for _, which in { "raw_fig", "old_fig" } do
	local data = Codec.decode64(require(fx .. "/" .. which))
	local a = Kiwi.archive(data)
	check(which .. " prelude", a.prelude == "fig-kiwi")
	local r = Kiwi.read(data)
	local m = r.message
	check(which .. " message", m.type == "NODE_CHANGES" and #m.nodeChanges > 20, #(m.nodeChanges or {}))
	local hero
	for _, n in m.nodeChanges do
		if n.name == "Hero" then
			hero = n
		end
	end
	check(which .. " hero", hero and hero.type == "FRAME" and hero.size.x == 400 and hero.stackMode == "VERTICAL")
	check(which .. " floats", hero and math.abs(hero.fillPaints[1].color.r - 1) < 1e-6 and hero.stackSpacing == 12)
	check(which .. " guid", hero and hero.guid.sessionID == 1 and hero.guid.localID == 2)
	check(which .. " blobs", #m.blobs == 3 and #m.blobs[1].bytes == 12 + 36 + 84 + 24)
end

-- selective decode: unwanted NodeChange fields are skipped
local data = Codec.decode64(require(fx .. "/raw_fig"))
local r = Kiwi.read(data, { NodeChange = { guid = true, name = true, type = true } })
local n1 = r.message.nodeChanges[6]
check("want keeps", n1.name ~= nil and n1.guid ~= nil)
check("want skips", n1.fillPaints == nil and n1.size == nil)

-- the ZIP export
local zip = Codec.decode64(require(fx .. "/zip_fig"))
check("zip detect", Codec.is_zip(zip))
local entries = Codec.zip_entries(zip)
check("zip canvas", entries["canvas.fig"] and entries["canvas.fig"].method == 8)
local canvas = Codec.zip_read(zip, entries["canvas.fig"])
check("zip canvas bytes", canvas == data)
local img
for name, e in entries do
	if name:match("^images/") then
		img = Codec.zip_read(zip, e)
	end
end
check("zip image", img and img:sub(2, 4) == "PNG")

-- kiwi float edge values
local function enc(v)
	-- the same packing the fixture writer uses, here for exactly representable values
	if v == 0 then
		return "\0"
	end
	local sign = if v < 0 then 1 else 0
	v = math.abs(v)
	local e = math.floor(math.log(v, 2))
	local m = v / 2 ^ e - 1
	local bits = sign * 2 ^ 31 + (e + 127) * 2 ^ 23 + math.floor(m * 2 ^ 23 + 0.5)
	bits = bit32.bor(bit32.rshift(bits, 23), bit32.lshift(bits, 9))
	return string.char(bits % 256, (bits // 256) % 256, (bits // 65536) % 256, bits // 16777216)
end
for _, v in { 1, -1, 0.5, 400, -2.25, 1e-3 } do
	local got = Kiwi._float(Kiwi._reader(enc(v)))
	check("float " .. v, math.abs(got - v) <= math.abs(v) * 1e-6, got)
end

print(`codec_test: {passed} passed, {failed} failed`)
if failed > 0 then
	error("codec_test failed")
end
