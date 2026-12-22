--!nonstrict
-- Lane 12 pixel cases: the real HTML exporter (engine/export) on an assembled plugin, one picture
-- crop per case. Prints one line per case: "name<TAB>html". Run from the assembled plugin's
-- root by tests/p12_pixels_test.py, which renders the HTML and checks its pixels.
local Export = require("./engine/export")

-- quad.png is 200 x 100: red top left, blue top right, green bottom left, yellow bottom right
local SIZES = { ["\0size\0media:quad"] = "200x100" }

local CASES = {
	{ "plain", 200, 100, "fill", nil },
	{ "right_cover", 200, 100, "fill", { 2, 0, 0, 1, -1, 0 } },
	{ "right_fit", 200, 100, "contain", { 2, 0, 0, 1, -1, 0 } },
	{ "right_stretch", 200, 100, "stretch", { 2, 0, 0, 1, -1, 0 } },
	{ "mirror", 200, 100, "fill", { -1, 0, 0, 1, 1, 0 } },
	{ "turn", 100, 200, "fill", { 0, 1, -1, 0, 1, 0 } },
	{ "turn_fit", 200, 200, "contain", { 0, 1, -1, 0, 1, 0 } },
	{ "mirror_round", 200, 100, "fill", { -1, 0, 0, 1, 1, 0 }, 50 },
}

for _, c in CASES do
	local name, w, h, mode, t, radius = c[1], c[2], c[3], c[4], c[5], c[6]
	local node: any = {
		type = "frame", id = "c" .. name, name = name, x = 0, y = 0, width = w, height = h,
		fill = { type = "image", url = "media:quad", mode = mode, transform = t },
	}
	if radius then
		node.cornerRadius = radius
	end
	local doc = { version = "2.0", children = { node } }
	local ok, html = pcall(Export.html, doc, { node.id }, { css = "css", scaffold = false, sizes = SIZES })
	if not ok then
		error(`{name}: {html}`)
	end
	print(name .. "\t" .. string.gsub(html, "\n", " "))
end
