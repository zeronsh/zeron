--!nonstrict
-- Lane 08 shapes through save and export on an assembled plugin: a design file
-- written and read back keeps polygon corner radii, ellipse arcs, icons and
-- "include stroke in layout"; the HTML export draws a polygon as the reference editor and the
-- board do (vertices on the inscribed ellipse, rounded corners) and lays out
-- an include-stroke frame with its strokes counted. PNG and PDF come from the
-- board's own drawing (tab/draw), which p08_shapes_test checks.
-- Copied to the plugin root by tests/p08_patch_test.py and run there.

local DesignFile = require("./engine/design_file")
local Export = require("./engine/export")
local Text = require("./engine/text")
local Geom = require("./tab/shape_geom_p08")

Text.use(function(s, o)
	return #s * o.size * 0.5, o.size * 1.25
end)

local failures, passed = 0, 0
local function check(what: string, ok: any, got: any?)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. what .. (if got ~= nil then ": " .. tostring(got) else ""))
	end
end

local function by_id(list: any, id: string): any
	for _, n in list or {} do
		if n.id == id then
			return n
		end
		local f = by_id(n.children, id)
		if f then
			return f
		end
	end
	return nil
end

-- the file format: write, read back --------------------------------------------------------------------
do
	local d = { children = {
		{ id = "p1", type = "polygon", name = "P", x = 0, y = 0, width = 80, height = 60, polygonCount = 5, cornerRadius = 6, fill = "#FF0000" },
		{ id = "p2", type = "polygon", name = "Q", x = 100, y = 0, width = 80, height = 60, polygonCount = 6, cornerRadius = { 4, 4, 4, 4 }, fill = "#FF0000" },
		{ id = "e1", type = "ellipse", name = "E", x = 0, y = 100, width = 50, height = 50, startAngle = 30, sweepAngle = 200, innerRadius = 0.5, fill = "#00FF00" },
		{ id = "i1", type = "icon", name = "bell", x = 0, y = 200, width = 24, height = 24, icon = "lucide:bell", weight = 600, fill = "#000000" },
		{ id = "f1", type = "frame", name = "F", x = 200, y = 0, width = "fit_content", height = "fit_content", layout = "vertical", gap = 4,
			layoutIncludeStroke = true, stroke = { align = "outside", thickness = 3, fill = "#000000" }, children = {
				{ id = "c1", type = "rectangle", width = 10, height = 10, stroke = { align = "outside", thickness = 2, fill = "#000000" } },
			} },
	} }
	local file_fields = DesignFile.toDesignFile(d)
	local back = DesignFile.fromDesignFile(file_fields)
	local list = back and back.children
	check("the file format read back", type(list) == "table" and #list == 5)
	local p1, p2 = by_id(list, "p1"), by_id(list, "p2")
	check("polygon sides kept", p1 and p1.type == "polygon" and p1.polygonCount == 5, p1 and p1.polygonCount)
	check("polygon radius kept", p1 and p1.cornerRadius == 6, p1 and p1.cornerRadius)
	local r2 = p2 and p2.cornerRadius
	check("polygon radius list kept", type(r2) == "table" and r2[1] == 4 and r2[4] == 4 or r2 == 4, r2)
	local e1 = by_id(list, "e1")
	check("arc kept", e1 and e1.startAngle == 30 and e1.sweepAngle == 200 and e1.innerRadius == 0.5)
	local i1 = by_id(list, "i1")
	check("icon kept", i1 and i1.type == "icon" and i1.icon == "lucide:bell" and i1.weight == 600)
	local f1 = by_id(list, "f1")
	check("include stroke kept", f1 and f1.layoutIncludeStroke == true)
	check("frame stroke kept", f1 and f1.stroke and f1.stroke.thickness == 3 and f1.stroke.align == "outside")
	local c1 = by_id(list, "c1")
	check("child stroke kept", c1 and c1.stroke and c1.stroke.thickness == 2 and c1.stroke.align == "outside")
	-- a second trip changes nothing more
	local again = DesignFile.fromDesignFile(DesignFile.toDesignFile(back))
	local q1 = by_id(again and again.children, "p1")
	check("second trip stable", q1 and q1.cornerRadius == 6 and by_id(again.children, "f1").layoutIncludeStroke == true)
end

-- HTML export ------------------------------------------------------------------------------
do
	local doc = { children = {
		{ id = "s", type = "frame", name = "S", x = 0, y = 0, width = 400, height = 300, children = {
			{ id = "p1", type = "polygon", name = "P", x = 0, y = 0, width = 80, height = 60, polygonCount = 5, cornerRadius = 6, fill = "#FF0000" },
			{ id = "p3", type = "polygon", name = "T", x = 100, y = 0, width = 100, height = 100, polygonCount = 3, fill = "#FF0000" },
			{ id = "f1", type = "frame", name = "F", x = 200, y = 0, width = "fit_content", height = "fit_content", layout = "vertical", gap = 4, padding = 5,
				layoutIncludeStroke = true, stroke = { align = "outside", thickness = 3, fill = "#000000" }, children = {
					{ id = "c1", type = "rectangle", width = 10, height = 10, stroke = { align = "outside", thickness = 2, fill = "#000000" } },
					{ id = "c2", type = "rectangle", width = "fill_container", height = 10 },
				} },
			{ id = "f2", type = "frame", name = "G", x = 0, y = 150, width = 100, height = 50, layout = "horizontal", gap = 4, children = {
				{ id = "d1", type = "rectangle", width = 10, height = 10 },
			} },
		} },
	} }
	local html = Export.html(doc, nil, { css = "css", scaffold = false })
	local function rule(cls: string): string
		return string.match(html, "%." .. cls .. " {(.-)}") or ""
	end
	local d1 = Geom.svg_d(80, 60, 5, 6)
	check("rounded polygon path as the reference editor draws it", string.find(html, 'd="' .. d1 .. '"', 1, true) ~= nil, d1)
	check("rounded corners are curves", string.find(d1, "C", 1, true) ~= nil)
	local d3 = Geom.svg_d(100, 100, 3, 0)
	check("triangle on the inscribed ellipse, not the box", string.find(html, 'd="' .. d3 .. '"', 1, true) ~= nil and string.sub(d3, 1, 5) == "M50 0", d3)
	local f1 = rule("n%-f1")
	check("include-stroke frame: no CSS flex", string.find(f1, "display: flex", 1, true) == nil, f1)
	check("include-stroke frame: hug size in px", string.find(f1, "width: 24px", 1, true) ~= nil and string.find(f1, "height: 38px", 1, true) ~= nil, f1)
	local c1 = rule("n%-c1")
	check("child past padding and its outside stroke", string.find(c1, "left: 7px", 1, true) ~= nil and string.find(c1, "top: 7px", 1, true) ~= nil, c1)
	local c2 = rule("n%-c2")
	check("next child after stroke and gap", string.find(c2, "top: 23px", 1, true) ~= nil, c2)
	check("fill child at its laid width", string.find(c2, "width: 14px", 1, true) ~= nil, c2)
	check("other flex frames keep CSS flex", string.find(rule("n%-f2"), "display: flex", 1, true) ~= nil)
end

-- Lane 22's vector SVG and PDF export, when the plugin has it --------------------------------
local okd, Delivery = pcall(function(): any
	return require("./engine/vx_delivery")
end)
if okd and type(Delivery) == "table" and type(Delivery.export) == "function" then
	local design = { did = "dv", doc = { children = {
		{ id = "s", type = "frame", name = "S", x = 0, y = 0, width = 400, height = 300, fill = "#FFFFFF", children = {
			{ id = "p1", type = "polygon", name = "P", x = 10, y = 10, width = 80, height = 60, polygonCount = 5, cornerRadius = 6, fill = "#FF0000" },
			{ id = "p3", type = "polygon", name = "T", x = 100, y = 100, width = 100, height = 100, polygonCount = 3, fill = "#FF0000" },
			{ id = "f1", type = "frame", name = "F", x = 200, y = 0, width = "fit_content", height = "fit_content", layout = "vertical", gap = 4, padding = 5,
				layoutIncludeStroke = true, stroke = { align = "outside", thickness = 3, fill = "#000000" }, children = {
					{ id = "c1", type = "rectangle", width = 10, height = 10, fill = "#0000FF", stroke = { align = "outside", thickness = 2, fill = "#000000" } },
					{ id = "c2", type = "rectangle", width = "fill_container", height = 10, fill = "#00FF00" },
				} },
		} },
	} } }
	local function encode(v: any): string
		return if type(v) == "table" then "{}" else tostring(v)
	end
	Delivery.bind({ held = function(_did: string): any
		return design
	end, zeron = { json = { encode = encode, decode = function()
		error("no json here")
	end } } })
	local rounded = Geom.polygon(80, 60, 5, 6, 0)
	local r = Delivery.export({ did = "dv", format = "svg", ids = { "s" }, outline = false })
	local svg = r and r.files and r.files[1] and r.files[1].text or ""
	check("SVG export (lane 22) works", svg ~= "", r and r.error)
	local p1 = string.match(svg, '<g data%-name="P">(.-)</g>') or ""
	local want = string.format("M %.3f %.3f C", rounded[1][2] + 10, rounded[1][3] + 10)
	want = (string.gsub(want, "%.?0+ ", " "))
	check("SVG export: rounded polygon as the reference editor draws it", string.find(p1, want, 1, true) ~= nil and select(2, string.gsub(p1, " C ", "")) == 5, p1)
	local p3 = string.match(svg, '<g data%-name="T">(.-)</g>') or ""
	check("SVG export: sharp triangle on the inscribed ellipse", string.find(p3, "M 150 100 L", 1, true) ~= nil and string.find(p3, " C ", 1, true) == nil, p3)
	check("SVG export: include-stroke child past padding and stroke", string.find(svg, "M 207 7 L 217 7", 1, true) ~= nil)
	check("SVG export: next child and fill width", string.find(svg, "M 205 23 L 219 23", 1, true) ~= nil)
	local pdf = Delivery.export({ did = "dv", format = "pdf", ids = { "s" } })
	local b64 = pdf and pdf.files and pdf.files[1] and pdf.files[1].base64
	check("PDF export (lane 22) works", type(b64) == "string" and #b64 > 0, pdf and pdf.error)
	if type(b64) == "string" then
		local alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
		local map = {}
		for i = 1, 64 do
			map[string.sub(alphabet, i, i)] = i - 1
		end
		local out, bits, n = {}, 0, 0
		for ch in string.gmatch(b64, "[%w%+/]") do
			bits = bits * 64 + map[ch]
			n += 6
			if n >= 8 then
				n -= 8
				table.insert(out, string.char(math.floor(bits / 2 ^ n) % 256))
				bits = bits % 2 ^ n
			end
		end
		local bytes = table.concat(out)
		local at = string.format("%.3f %.3f m", rounded[1][2] + 10, rounded[1][3] + 10)
		local _, e = string.find(bytes, at, 1, true)
		local after = if e then string.match(bytes, "^\n([^\n]*)", e + 1) else nil
		check("PDF export: rounded polygon as the reference editor draws it (a curve after its start)", after ~= nil and string.sub(after, -2) == " c", after or at)
	end
	print("(lane 22's SVG and PDF export checked)")
end

print(`p08 export: {passed} passed, {failures} failed`)
if failures > 0 then
	error("failures")
end
