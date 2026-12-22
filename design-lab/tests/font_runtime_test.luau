--!nonstrict
-- The patched engine/webfonts against a fake service host: copied faces load
-- on first use, the nearest weight, through Text.style (so `$font-text`
-- Tokens resolved by Resolve load too), installed and app faces load nothing.
-- font_patch_test.py copies this beside a patched build and runs it there.

local Text = require("./engine/text")
local Webfonts = require("./engine/webfonts")
local Resolve = require("./engine/resolve")
local Layout = require("./engine/layout")

local calls = {}
local NAMES = { inter = "Inter", geist = "Geist", ["broken-sans"] = "Broken Sans" }
local zeron = {
	load_font = function(src)
		table.insert(calls, src)
		if string.find(src, "broken", 1, true) then
			error("not a font")
		end
		local stem = string.match(src, "fonts/lab/(.-)%-%d+i?%.%a+$")
		return { NAMES[stem] or stem }
	end,
	measure_text = function(s, o)
		return #s * (o.size or 12) * 0.5, o.line_height or 16
	end,
}
Text.use(zeron.measure_text)
Webfonts.init(zeron)

local failures = 0
local function check(ok, what)
	if ok then
		print("ok   " .. what)
	else
		failures += 1
		print("FAIL " .. what)
	end
end
local function last()
	return calls[#calls]
end

-- Registered without bytes: known by name, nothing loaded yet.
local fam, fell = Text.family("Inter")
check(fam == "Inter" and not fell, "a copied family is known by name")
check(#calls == 0, "nothing loads at start")
local fam2, fell2 = Text.family("Inst Sans")
check(fell2 == false and fam2 == "Inst Sans", "an installed family is known by name")

-- Nearest weight: 600 → 700 (Inter has 400 and 700).
Text.style({ type = "text", fontFamily = "Inter", fontWeight = 600, content = "x" })
check(last() == "fonts/lab/inter-700.ttf", "weight 600 loads the 700 face: " .. tostring(last()))
local n = #calls
Text.style({ type = "text", fontFamily = "inter", fontWeight = 700, content = "x" })
check(#calls == n, "a loaded face isn't loaded again")

-- Geist: 400 is the app's, 800 and 300 ship with the lab.
Text.style({ type = "text", fontFamily = "Geist", fontWeight = 400, content = "x" })
Text.style({ type = "text", fontFamily = "Geist", fontWeight = 500, content = "x" })
check(#calls == n, "Geist 400 and 500 are the app's own: nothing to load")
Text.style({ type = "text", fontFamily = "Geist", fontWeight = 800, content = "x" })
check(last() == "fonts/lab/geist-800.ttf", "Geist 800 loads its file")
n = #calls
Text.style({ type = "text", fontFamily = "Geist", fontWeight = 900, content = "x" })
check(#calls == n, "Geist 900 uses the loaded 800")
Text.style({ type = "text", fontFamily = "Geist", fontWeight = 250, content = "x" })
check(last() == "fonts/lab/geist-300.ttf", "Geist 250 loads 300")

-- A Token names the family and the weight: Resolve substitutes, layout loads.
local doc = {
	children = {
		{ id = "f1", type = "frame", layout = "vertical", children = {
			{ id = "t1", type = "text", content = "Hello", fontFamily = "$font-text", fontWeight = "$weight-body" },
		} },
	},
	tokens = {
		["font-text"] = { type = "string", value = "Inter" },
		["weight-body"] = { type = "number", value = 400 },
	},
}
local r = Resolve.new(doc)
local roots = r:roots(doc)
Layout.run(roots)
check(last() == "fonts/lab/inter-400.ttf", "$font-text with $weight-body loads Inter 400: " .. tostring(last()))
local t1 = roots[1].children[1]
check(t1.fontFamily == "Inter" and t1.__style and t1.__style.font == "Inter" and not t1.__style.fell,
	"the resolved text measures in Inter")

-- need(): what loaded since the last call, and what isn't local.
local now, missing = Webfonts.need({ ["Nope Sans"] = { 400 }, ["$font-missing"] = { 400 } })
table.sort(now)
check(table.concat(now, ",") == "Geist,Inter", "need reports families loaded since: " .. table.concat(now, ","))
check(#missing == 1 and missing[1] == "Nope Sans", "need reports missing families, not unresolved Tokens")
local now2 = Webfonts.need({})
check(#now2 == 0, "need reports each load once")

-- The windows: every copied face, and loaded ones with their files.
local files = {}
for _, f in Webfonts.bundled() do
	files[f.file] = f.key
end
check(files["fonts/lab/inter-400.ttf"] == "inter:400" and files["fonts/lab/geist-800.ttf"] == "geist:800",
	"bundled lists every copied face")
local with_file = 0
for _, k in Webfonts.loaded_keys do
	if k.file then
		with_file += 1
	end
end
check(with_file == 4, "loaded keys carry their files: " .. with_file)

-- A face that can't load: the family falls back to Geist again.
check(not Webfonts.ensure("Broken Sans", 400), "a broken face reports failure")
local _, fellb = Text.family("Broken Sans")
check(fellb, "a family with no loadable face falls back")

if failures > 0 then
	error(`{failures} font runtime check(s) failed`)
end
print("font runtime: all checks passed")
