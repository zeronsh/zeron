--!nonstrict
-- Lane 08's fixture for audit 043 and 059 on a plain assembled plugin (no
-- fake host): run at the plugin root by tests/p08_acceptance.py, or by hand:
--   cd <assembled>/design-lab && luau p08_acceptance_fixture.luau
-- 043: a hexagon with cornerRadius, inserted by the engine's ops, exports as
-- a rounded path (the agent's `code` HTML: Export.html with css, no
-- scaffold, layer names) and, when lane 22 is built in, in its SVG and PDF.
-- 059: the format's property is `layoutIncludeStroke`; lane 30's probe sets
-- `includeStroke`, which the engine reports as not a property. version 2.0.2
-- stores the flag but its layout passes measure width/height only, so the
-- arithmetic is lane 08's: a child's outside stroke takes room in the flow.
-- With a 4 pt outside stroke on a 20 pt child, the next child starts 24 pt
-- after the stroked child's box (4 + 20 + 4 taken, the box itself 4 in), and
-- the hug frame is 48 x 28.

local Edit = require("./engine/edit")
local Ops = require("./engine/ops")
local Export = require("./engine/export")
local Text = require("./engine/text")
local Geom = require("./tab/shape_geom_p08")
Text.use(function(s, o)
	return #s * o.size * 0.5, o.size * 1.25
end)

local results = {}
local function check(id: string, what: string, ok: any, got: any?)
	table.insert(results, { id = id, what = what, ok = ok and true or false, got = got })
end

local function insert(d: any, node: any): (string?, { any })
	local dr = Edit.draft(d)
	local okr, made = pcall(Ops.run, dr, { { op = "insert", node = node } })
	if not okr then
		return nil, { tostring(if type(made) == "table" then made.draft_error else made) }
	end
	return made[1], dr.warnings or {}
end

local function boxes(d: any): { [string]: any }
	local out = {}
	local function walk(n)
		out[n.name or n.id] = n.__box
		for _, c in n.children or {} do
			walk(c)
		end
	end
	for _, r in Edit.draft(d):laid_out(nil) do
		walk(r)
	end
	return out
end

-- 043 -----------------------------------------------------------------------------------------
do
	local d = { did = "d043", doc = { children = {} } }
	local id = insert(d, { type = "polygon", name = "Hex", width = 100, height = 100, polygonCount = 6, cornerRadius = 12, fill = "#F59E0B" })
	check("043", "inserted", id ~= nil)
	local code = Export.html(d.doc, { id }, { css = "css", scaffold = false, layerNames = true })
	local path = string.match(code, ' d="([^"]+)"') or ""
	local _, curves = string.gsub(path, "C", "")
	check("043", "HTML: six rounded corners (curves)", curves == 6, path)
	check("043", "HTML: the path the reference editor draws (inscribed, rounded)", path == Geom.svg_d(100, 100, 6, 12), path)
	local doc = Edit.draft(d).d.doc
	local n = doc.children[1]
	check("043", "side count and radius kept on the layer", n.polygonCount == 6 and n.cornerRadius == 12)
	local okd, Delivery = pcall(function(): any
		return require("./engine/vx_delivery")
	end)
	if okd and type(Delivery) == "table" and type(Delivery.export) == "function" then
		Delivery.bind({ held = function(): any
			return d
		end, zeron = { json = { encode = function()
			return "{}"
		end, decode = function()
			error("no json")
		end } } })
		local svg = Delivery.export({ did = "d043", format = "svg", ids = { id }, outline = false })
		local text = svg and svg.files and svg.files[1] and svg.files[1].text or ""
		local _, sc = string.gsub(string.match(text, '<g data%-name="Hex">(.-)</g>') or text, " C ", "")
		check("043", "SVG export (lane 22): six rounded corners", sc == 6, svg and svg.error or text)
		local pdf = Delivery.export({ did = "d043", format = "pdf", ids = { id } })
		check("043", "PDF export (lane 22): written", pdf and pdf.files and type(pdf.files[1].base64) == "string", pdf and pdf.error)
	end
end

-- 059 -----------------------------------------------------------------------------------------
local function row(prop: string): any
	local d = { did = "d059", doc = { children = {} } }
	local node = { type = "frame", name = "Row", layout = "horizontal", gap = 0, children = {
		{ type = "rectangle", name = "S1", width = 20, height = 20, stroke = { fill = "#000000", thickness = 4, align = "outside" } },
		{ type = "rectangle", name = "S2", width = 20, height = 20 },
	} }
	node[prop] = true
	local _, warnings = insert(d, node)
	return boxes(d), warnings
end
do
	local b = row("layoutIncludeStroke")
	check("059", "S1 starts after its outside stroke", b.S1.x - b.Row.x == 4, b.S1.x - b.Row.x)
	check("059", "S2 starts 24 after S1 (stroke counted in the flow)", b.S2.x - b.S1.x == 24, b.S2.x - b.S1.x)
	check("059", "hug frame counts the stroke: 48 x 28", b.Row.w == 48 and b.Row.h == 28, `{b.Row.w} x {b.Row.h}`)
	local off = row("layoutIncludeStrokeX")
	check("059", "without it, strokes take no room (S2 at +20)", off.S2.x - off.S1.x == 20, off.S2.x - off.S1.x)
	local probe, warnings = row("includeStroke")
	local said = ""
	for _, w in warnings do
		said ..= (if type(w) == "table" then tostring(w.message) else tostring(w)) .. " "
	end
	check("059", "lane 30's `includeStroke` is not the format's property (S2 at +20, the engine says so)",
		probe.S2.x - probe.S1.x == 20 and string.find(said, "includeStroke", 1, true) ~= nil, said)
end

local failed = 0
for _, r in results do
	if not r.ok then
		failed += 1
		print(`FAIL {r.id} {r.what}` .. (if r.got ~= nil then ": " .. tostring(r.got) else ""))
	end
end
local by = {}
for _, r in results do
	by[r.id] = by[r.id] or { 0, 0 }
	by[r.id][1] += 1
	if r.ok then
		by[r.id][2] += 1
	end
end
for _, id in { "043", "059" } do
	local t = by[id] or { 0, 0 }
	print(`lane 08 fixture {id}: {t[2]}/{t[1]} pass`)
end
if failed > 0 then
	error("failures")
end
