--!nonstrict
-- Lane 15 probe inside an assembled copy (copied to <copy>/engine/ by
-- tests/p15_html_test.py): Export.html over a design whose child has a
-- shader effect, next to a sibling, with and without a still.
--   luau p15_html_probe.luau -a <mode>   mode: plain (no helper) | helper (a stand-in) | lane23
local MODE = ... or "plain"
local Text = require("./text")
Text.use(function(s, o)
	return #s * (o.size or 16) * 0.55, (o.line_height or (o.size or 16) * 1.25)
end)
local Export = require("./export")
local Scene = require("./scene")
local Layout = require("./layout")
local S = require("./lab_shader")

-- (the board's scene of a laid-out root)
local function scene(root: any, opts: any?): { any }
	Layout.run({ root })
	return Scene.items(root, opts or {})
end

local SRC = "/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(1.0); }\n"
local KEY = S.hash(SRC)
S._remember(KEY, SRC)

local function doc(effect: any): any
	return { children = {
		{ id = "hero", type = "frame", name = "Hero", x = 0, y = 0, width = 600, height = 360, fill = "#0f172a", children = {
			{ id = "card", type = "frame", name = "Card", x = 40, y = 40, width = 240, height = 160, fill = "#38bdf8",
				effect = { effect }, children = {
					{ id = "label", type = "text", name = "Label", x = 60, y = 60, content = "Inside", fontFamily = "Inter", fontSize = 20, fill = "#ffffff" },
					-- (a cropped picture under the effect: lane 12's crop, the right half)
					{ id = "inpic", type = "rectangle", name = "Inner picture", x = 60, y = 100, width = 120, height = 60,
						fill = { type = "image", url = "images/hero.png", mode = "fill", transform = { 2, 0, 0, 1, -1, 0 } } },
				} },
			{ id = "after", type = "rectangle", name = "After", x = 320, y = 40, width = 200, height = 160, fill = "#22c55e" },
			{ id = "croppic", type = "rectangle", name = "Cropped", x = 320, y = 220, width = 200, height = 100,
				fill = { type = "image", url = "images/hero.png", mode = "fill", transform = { 2, 0, 0, 1, -1, 0 } } },
		} },
	} }
end

local passed, failed = 0, 0
local function check(name: string, fn: () -> ())
	local ok, e = pcall(fn)
	if ok then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(e))
	end
end

local fx = { type = "shader", url = "shaders/glow.glsl", labKey = KEY, uniforms = {} }

check("the board's scene still has the output layer", function()
	local items = scene(doc(fx).children[1])
	local found
	for _, it in items do
		if it.fxo == "card" then found = it end
	end
	assert(found and found.id == "card~fx", "card~fx in the scene")
end)

-- (lane 12's size data for the cropped picture, as exports pass it)
local SIZES = { ["\0size\0images/hero.png"] = "400x200" }
local MODES = {
	{ "page", {} },
	{ "prototype", { prototype = true } },
	{ "fragment", { scaffold = false } },
	{ "tailwind fragment", { scaffold = false, css = "tailwind" } },
}
for _, mode in MODES do
	local what, base = mode[1], mode[2]
	check("Export.html (" .. what .. ") with an effect on a child, a sibling, crops, no still", function()
		S._helper_calls = 0
		local o = table.clone(base)
		o.sizes = SIZES
		local html = Export.html(doc(fx), nil, o)
		assert(type(html) == "string" and #html > 0)
		assert(string.find(html, "Inside", 1, true), "the effect's content is written")
		if MODE ~= "lane23" then
			-- (lane 23's normalizer may write the still in its own way)
			assert(not string.find(html, "~fx", 1, true), "no output layer as a node")
		end
		local function has(s: string): boolean
			return string.find(html, s, 1, true) ~= nil
		end
		if not o.css then
			-- (Tailwind fragments write no layer names)
			assert(has("Hero") or has("hero"), "the root")
			assert(has("Card") or has("card"), "the effect's layer")
			assert(has("After") or has("after"), "the sibling")
		end
		local _, pics = string.gsub(html, "images/hero%.png", "")
		assert(pics >= 2, "both cropped pictures (" .. pics .. ")")
		if MODE == "helper" then
			assert(S._helper_calls > 0, "lane 23's normalizer was used")
		end
	end)
end

check("without_outputs: counts fixed, the given list untouched", function()
	local items = scene(doc(fx).children[1])
	local n0 = #items
	local out = S.without_outputs(items)
	assert(#out == n0 - 1 and #items == n0)
	assert(out[1].n == n0 - 2, "the root holds one fewer")
	for _, it in out do
		assert(it.fxo == nil and it.fxl == nil and it.fxs == nil)
	end
	local plain = scene({ id = "x", type = "frame", x = 0, y = 0, width = 10, height = 10, children = {} })
	assert(S.without_outputs(plain) == plain, "nothing to drop: the same list")
end)

check("still contract: valid only for the current look", function()
	local items = scene(doc(fx).children[1])
	local out
	for _, it in items do
		if it.fxo then out = it end
	end
	assert(S.still_of(out) == nil, "no still yet")
	local url = "lab:custom/" .. KEY .. ".abcdef123456-" .. S.still_sig(out.fill[1].live)
	local withStill = table.clone(fx)
	withStill.labStill = url
	local images = { [url] = "img:still1" }
	local items2 = scene(doc(withStill).children[1], { images = images })
	for _, it in items2 do
		if it.fxo then out = it end
	end
	assert(S.still_of(out) == "img:still1", "the still for this look")
	local d = doc(withStill)
	d.children[1].children[1].width = 250
	local items3 = scene(d.children[1], { images = images })
	for _, it in items3 do
		if it.fxo then out = it end
	end
	assert(out.labStale and S.still_of(out) == nil, "a new size: out of date")
end)

print(`p15_html_probe ({MODE}): {passed} passed, {failed} failed`)
