--!nonstrict
-- Lane 12 crops in Export.html beside other lanes' export hooks (11 meshes, 15 shader effects,
-- 23's shader HTML), in page and fragment mode. Copied into an assembled copy's engine/ by
-- tests/p12_export_mix_test.py and run there:
--   luau p12_export_mix.luau
-- Prints "<case>\t<html>" lines (one HTML per line). Upright, turned, mirrored and Fit crops
-- sit inside a layer with a shader effect and beside it, next to an uncropped sibling and a
-- mesh-filled one (one more mesh inside the effect's layer).
local Text = require("./text")
Text.use(function(s, o)
	return #s * (o.size or 16) * 0.55, (o.line_height or (o.size or 16) * 1.25)
end)
local Export = require("./export")
local okS, S = pcall(require, "./lab_shader")
if not okS then
	S = nil
end

local fx: any = nil
if S then
	local src = "/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(1.0); }\n"
	local key = S.hash(src)
	S._remember(key, src)
	fx = { type = "shader", url = "shaders/glow.glsl", labKey = key, uniforms = {} }
end

local RIGHT = { 2, 0, 0, 1, -1, 0 } -- the right half
local TURN = { 0, 1, -1, 0, 1, 0 } -- a quarter turn
local MIRROR = { -1, 0, 0, 1, 1, 0 }

local function pic(id: string, x: number, y: number, w: number, h: number, mode: string, t: any, extra: any?): any
	local n: any = { id = id, type = "rectangle", name = id, x = x, y = y, width = w, height = h,
		fill = { type = "image", url = "images/quad.png", mode = mode, transform = t } }
	for k, v in extra or {} do
		n[k] = v
	end
	return n
end

-- lane 11's mesh paint (the format's mesh_gradient); without lane 11 the export may draw it as a stand-in or not at all
local function mesh(): any
	return { type = "mesh_gradient", columns = 2, rows = 2, colors = { "#FF0000", "#FFD400", "#2962FF", "#FFFFFF" },
		points = { { 0, 0 }, { 1, 0 }, { 0, 1 }, { 1, 1 } } }
end

local function doc(effect: any): any
	return { version = "2.0", children = {
		{ id = "hero", type = "frame", name = "Hero", x = 0, y = 0, width = 900, height = 500, fill = "#0f172a", children = {
			{ id = "card", type = "frame", name = "Card", x = 20, y = 20, width = 420, height = 220, fill = "#38bdf8",
				effect = if effect then { effect } else nil, children = {
					pic("inright", 10, 10, 200, 100, "fill", RIGHT),
					pic("inturn", 220, 10, 100, 200, "fill", TURN),
					{ id = "inmesh", type = "rectangle", name = "Inmesh", x = 330, y = 10, width = 80, height = 200, fill = mesh() },
				} },
			{ id = "sibling", type = "rectangle", name = "Sibling", x = 460, y = 20, width = 120, height = 80, fill = "#22c55e" },
			pic("right", 460, 120, 200, 100, "fill", RIGHT),
			pic("turn", 680, 20, 100, 200, "fill", TURN),
			pic("turnfit", 20, 260, 200, 200, "contain", TURN),
			pic("mirror", 240, 260, 200, 100, "fill", MIRROR, { cornerRadius = 50 }),
			pic("fit", 460, 260, 200, 100, "contain", RIGHT),
			pic("plain", 680, 260, 200, 100, "fill", nil),
			{ id = "meshy", type = "rectangle", name = "Meshy", x = 790, y = 20, width = 100, height = 200, rotation = 30, fill = mesh() },
		} },
	} }
end

-- quad.png is 200 x 100 (red, blue / green, yellow)
local SIZES = { ["\0size\0images/quad.png"] = "200x100" }
-- a full link map, as a caller may pass it: url entries must not reach the scene (urls stay as written)
local FULL = { ["images/quad.png"] = "img:quad", ["\0size\0images/quad.png"] = "200x100", ["\0gif\0images/quad.png"] = nil }

local CASES = {
	{ "page", {}, SIZES, fx },
	{ "fragment", { scaffold = false }, SIZES, fx },
	{ "page_full_map", {}, FULL, fx },
	{ "fragment_no_effect", { scaffold = false }, SIZES, nil },
}
if S and fx then
	-- a still for the effect's current look, linked like a stored picture (lane 15's contract)
	table.insert(CASES, { "page_still", {}, SIZES, "still" })
end

for _, c in CASES do
	local name, base, sizes, effect = c[1], c[2], c[3], c[4]
	if effect == "still" then
		local still = table.clone(fx)
		still.labStill = "lab:custom/" .. fx.labKey .. ".abcdef123456-0"
		effect = still
	end
	local o = table.clone(base)
	o.sizes = sizes
	local ok, html = pcall(Export.html, doc(effect), nil, o)
	if not ok then
		error(`{name}: {html}`)
	end
	print(name .. "\t" .. string.gsub(html, "\n", " "))
end
