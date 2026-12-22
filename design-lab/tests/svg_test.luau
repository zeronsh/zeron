--!nonstrict
-- engine/svg.luau: SVG text → editable Vu design. Run from anywhere:
--   luau design-lab/tests/svg_test.luau
-- Checks the module on its own, then lays its output out with the
-- generated plugin's Resolve, Layout and Scene, and puts it through Edit's
-- Insert checks (when design-lab/build/design-lab exists).

local Svg = require("../overlay/engine/svg")

local ENGINE = "../build/design-lab/engine/"
local engine_ok, Engine = pcall(function()
	return {
		Resolve = require(ENGINE .. "resolve"),
		Layout = require(ENGINE .. "layout"),
		Scene = require(ENGINE .. "scene"),
		Text = require(ENGINE .. "text"),
		Edit = require(ENGINE .. "edit"),
	}
end)

-- ── tiny harness ────────────────────────────────────────────────────────

local passed, failed = 0, 0
local _current = ""

local function show(v: any, depth: number?): string
	depth = depth or 0
	if type(v) == "string" then
		return string.format("%q", v)
	elseif type(v) ~= "table" then
		return tostring(v)
	elseif (depth :: number) > 3 then
		return "{…}"
	end
	local keys = {}
	for k in v do
		table.insert(keys, k)
	end
	table.sort(keys, function(a, b)
		return tostring(a) < tostring(b)
	end)
	local parts = {}
	for _, k in keys do
		table.insert(parts, tostring(k) .. "=" .. show(v[k], (depth :: number) + 1))
	end
	return "{" .. table.concat(parts, ", ") .. "}"
end

local function test(name: string, fn: () -> ())
	_current = name
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. "\n  " .. tostring(err))
	end
end

local function check(cond: any, msg: string?)
	if not cond then
		error(msg or "check failed", 2)
	end
end

local function eq(a: any, b: any, msg: string?)
	if a ~= b then
		error(`{msg or "eq"}: got {show(a)}, want {show(b)}`, 2)
	end
end

local function near(a: any, b: number, eps: number?, msg: string?)
	if type(a) ~= "number" or math.abs(a - b) > (eps or 1e-3) then
		error(`{msg or "near"}: got {show(a)}, want {b}`, 2)
	end
end

local function has(list: { string }, needle: string, msg: string?)
	for _, s in list do
		if string.find(s, needle, 1, true) then
			return
		end
	end
	error(`{msg or "has"}: no warning with "{needle}" in {show(list)}`, 2)
end

local function hasnt(list: { string }, needle: string, msg: string?)
	for _, s in list do
		if string.find(s, needle, 1, true) then
			error(`{msg or "hasnt"}: unexpected "{needle}" in {show(list)}`, 2)
		end
	end
end

local function import(text: string, opts: any?): (any, { string })
	local doc, w = Svg.fromSvg(text, opts)
	if not doc then
		error("import failed: " .. show(w), 2)
	end
	return doc, w
end

local function root(doc: any): any
	return doc.children[1]
end

local function kids(node: any): { any }
	return node.children or {}
end

-- first node (depth first) of a type, or with a name
local function find(node: any, pred: (any) -> boolean): any
	if pred(node) then
		return node
	end
	for _, c in kids(node) do
		local f = find(c, pred)
		if f then
			return f
		end
	end
	return nil
end

local function by_name(doc: any, name: string): any
	return find(root(doc), function(n)
		return n.name == name
	end)
end

local function count(node: any): number
	local n = 1
	for _, c in kids(node) do
		n += count(c)
	end
	return n
end

local function wrap(body: string, attrs: string?): string
	return `<svg xmlns="http://www.w3.org/2000/svg" {attrs or 'width="100" height="100"'}>{body}</svg>`
end

-- ── viewport ────────────────────────────────────────────────────────────

test("root frame takes width/height and clips", function()
	local doc, w = import(wrap('<rect width="10" height="10"/>', 'width="200" height="120"'))
	eq(doc.version, "1.0")
	local r = root(doc)
	eq(r.type, "frame")
	eq(r.width, 200)
	eq(r.height, 120)
	eq(r.clip, true)
	eq(r.x, 0)
	eq(#w, 0, "no warnings")
end)

test("viewBox alone sizes the frame; units convert", function()
	local doc = import(wrap("", 'viewBox="0 0 24 24"'))
	eq(root(doc).width, 24)
	doc = import(wrap("", 'width="1in" height="72pt"'))
	eq(root(doc).width, 96)
	eq(root(doc).height, 96)
	doc = import(wrap("", 'width="48" viewBox="0 0 24 12"'))
	eq(root(doc).height, 24, "height from aspect")
	doc = import(wrap("", ""))
	eq(root(doc).width, 300, "default width")
	eq(root(doc).height, 150, "default height")
end)

test("viewBox scales and offsets content (meet, centred)", function()
	local doc = import(wrap('<rect x="10" y="10" width="10" height="10" fill="red"/>', 'width="200" height="100" viewBox="10 10 20 20"'))
	local r = find(root(doc), function(n)
		return n.type == "rectangle"
	end)
	-- scale 5 (meet), centred: tx = (200 - 100) / 2 = 50
	eq(r.x, 50)
	eq(r.y, 0)
	eq(r.width, 50)
	eq(r.height, 50)
	eq(r.fill, "#FF0000")
end)

test("preserveAspectRatio none and slice", function()
	local doc = import(wrap('<rect width="10" height="10"/>', 'width="200" height="100" viewBox="0 0 10 10" preserveAspectRatio="none"'))
	local r = root(doc).children[1]
	eq(r.width, 200)
	eq(r.height, 100)
	doc = import(wrap('<rect width="10" height="10"/>', 'width="200" height="100" viewBox="0 0 10 10" preserveAspectRatio="xMinYMin slice"'))
	r = root(doc).children[1]
	eq(r.width, 200)
	eq(r.height, 200)
	eq(r.y, 0)
end)

test("options: name, place, id prefix and taken ids", function()
	local doc = import(wrap('<title>Logo</title><rect width="1" height="1"/>'))
	eq(root(doc).name, "Logo")
	doc = import(wrap('<rect width="1" height="1"/>'), { name = "Mark", x = 40, y = -8, idPrefix = "imp", taken = { imp1 = true } })
	local r = root(doc)
	eq(r.name, "Mark")
	eq(r.x, 40)
	eq(r.y, -8)
	eq(r.children[1].id, "imp2")
	eq(r.id, "imp3")
end)

test("ids are unique and output is deterministic", function()
	local text = wrap('<g><rect width="1" height="1"/><circle r="2"/></g><path d="M0 0L5 5"  stroke="#000"/>')
	local a = import(text)
	local b = import(text)
	local seen = {}
	local function walk(n)
		check(not seen[n.id], "duplicate id " .. n.id)
		seen[n.id] = true
		for _, c in kids(n) do
			walk(c)
		end
	end
	walk(root(a))
	eq(show(a, -100), show(b, -100))
end)

-- ── shapes ──────────────────────────────────────────────────────────────

test("rect, circle, ellipse become native layers", function()
	local doc = import(wrap([[
		<rect id="card" x="5" y="6" width="30" height="20" rx="4" fill="#123"/>
		<circle cx="50" cy="50" r="10" fill="blue"/>
		<ellipse cx="20" cy="80" rx="15" ry="5" fill="lime"/>
	]]))
	local r = by_name(doc, "card")
	eq(r.type, "rectangle")
	eq(r.x, 5)
	eq(r.y, 6)
	eq(r.width, 30)
	eq(r.height, 20)
	eq(r.cornerRadius, 4)
	eq(r.fill, "#112233")
	local c = by_name(doc, "Circle")
	eq(c.type, "ellipse")
	eq(c.x, 40)
	eq(c.y, 40)
	eq(c.width, 20)
	local e = by_name(doc, "Ellipse")
	eq(e.x, 5)
	eq(e.y, 75)
	eq(e.width, 30)
	eq(e.height, 10)
end)

test("elliptical corners become a path", function()
	local doc = import(wrap('<rect width="40" height="20" rx="10" ry="4"/>'))
	local p = root(doc).children[1]
	eq(p.type, "path")
	near(p.width, 40)
	near(p.height, 20)
end)

test("line, polyline, polygon become paths with viewBoxes", function()
	local doc = import(wrap([[
		<line x1="10" y1="10" x2="90" y2="10" stroke="black" stroke-width="2"/>
		<polyline points="0,0 10,10 20,0" fill="none" stroke="red"/>
		<polygon points="50,0 100,50 50,100 0,50" fill="#0f0"/>
	]]))
	local l = by_name(doc, "Line")
	eq(l.type, "path")
	eq(l.geometry, "M 10 10 L 90 10")
	eq(l.width, 80)
	eq(l.height, 1, "a flat line gets a 1 px box")
	eq(l.y, 9.5)
	eq(l.viewBox[2], 9.5)
	eq(l.fill, nil, "lines are never filled")
	eq(l.stroke.thickness, 2)
	eq(l.stroke.align, "center")
	local pl = by_name(doc, "Polyline")
	eq(pl.geometry, "M 0 0 L 10 10 L 20 0")
	eq(pl.fill, nil)
	local pg = by_name(doc, "Polygon")
	eq(pg.geometry, "M 50 0 L 100 50 L 50 100 L 0 50 Z")
	eq(pg.fill, "#00FF00")
	eq(pg.width, 100)
end)

test("shapes with neither fill nor stroke are left out", function()
	local doc, w = import(wrap('<rect width="5" height="5" fill="none"/>'))
	eq(root(doc).children, nil)
	has(w, "neither fill nor stroke")
end)

test("zero-size and hidden shapes are skipped", function()
	local doc = import(wrap([[
		<rect width="0" height="5"/>
		<circle r="0"/>
		<rect width="5" height="5" display="none"/>
		<rect width="5" height="5" style="visibility:hidden"/>
		<g display="none"><rect width="5" height="5"/></g>
	]]))
	eq(root(doc).children, nil)
end)

-- ── path data ───────────────────────────────────────────────────────────

test("path data: relative, implicit and shorthand commands", function()
	local segs, w = Svg._parse_path("m10 10 20 0 0 20h-20v-20zM0 0c1 1 2 2 3 3s4 4 5 5q1 0 2 2t2 2")
	eq(#w, 0)
	eq(show(segs[1]), show({ "M", 10, 10 }))
	eq(show(segs[2]), show({ "L", 30, 10 }), "implicit lineto after m")
	eq(show(segs[3]), show({ "L", 30, 30 }))
	eq(show(segs[4]), show({ "L", 10, 30 }))
	eq(show(segs[5]), show({ "L", 10, 10 }))
	eq(segs[6][1], "Z")
	-- s: the previous control point (2,2) reflected about (3,3) → (4,4)
	eq(show(segs[9]), show({ "C", 4, 4, 7, 7, 8, 8 }))
	eq(show(segs[10]), show({ "Q", 9, 8, 10, 10 }))
	-- t: the previous control (9,8) reflected about (10,10) → (11,12)
	eq(show(segs[11]), show({ "Q", 11, 12, 12, 12 }))
end)

test("path data: compact numbers and arc flags", function()
	local segs = Svg._parse_path("M0-1.5.5-2L1e1,2E-1a5 5 0 0110 0")
	eq(show(segs[1]), show({ "M", 0, -1.5 }))
	eq(show(segs[2]), show({ "L", 0.5, -2 }), "implicit lineto from the third number")
	eq(show(segs[3]), show({ "L", 10, 0.2 }))
	eq(segs[4][1], "C", "arc as cubics")
	local last = segs[#segs]
	near(last[6], 20)
	near(last[7], 0.2)
end)

test("path data: arcs approximate a circle", function()
	local segs = Svg._parse_path("M0 50 A50 50 0 1 1 100 50 A50 50 0 1 1 0 50")
	-- every curve end lies on the circle
	for _, s in segs do
		if s[1] == "C" then
			near(math.sqrt((s[6] - 50) ^ 2 + (s[7] - 50) ^ 2), 50, 1e-6)
		end
	end
	check(#segs >= 5)
end)

test("path data: errors draw up to the error", function()
	local segs, w = Svg._parse_path("M0 0 L10 10 L20 x L30 30")
	eq(#segs, 2)
	has(w, "up to the error")
	segs = Svg._parse_path("L10 10")
	eq(#segs, 0, "must start with a move-to")
end)

test("curve bounds are exact, not control-point bounds", function()
	local doc = import(wrap('<path d="M0 50 C0 -50 100 -50 100 50" stroke="#000" fill="none"/>'))
	local p = root(doc).children[1]
	-- the curve's top is at y = 50 - 75 = -25 (t = 0.5), not -50
	near(p.y, -25)
	near(p.height, 75)
	near(p.width, 100)
end)

test("evenodd fill rule", function()
	local doc = import(wrap('<path d="M0 0H10V10H0Z M2 2H8V8H2Z" fill-rule="evenodd"/>'))
	eq(root(doc).children[1].fillRule, "evenodd")
end)

-- ── transforms ──────────────────────────────────────────────────────────

test("transform parsing", function()
	local m = Svg._parse_transform("translate(10,20) scale(2) rotate(90)")
	near(m[1], 0)
	near(m[2], 2)
	near(m[3], -2)
	near(m[4], 0)
	near(m[5], 10)
	near(m[6], 20)
	m = Svg._parse_transform("rotate(180 5 5)")
	near(m[5], 10)
	near(m[6], 10)
end)

test("group transforms fold into children; strokes scale", function()
	local doc = import(wrap('<g transform="translate(10 20) scale(2)"><rect x="1" y="1" width="5" height="5" stroke="#000" stroke-width="1.5"/></g>'))
	local g = root(doc).children[1]
	eq(g.type, "frame")
	eq(g.name, "Group")
	eq(g.width, nil, "groups fit their content")
	eq(g.x, 12)
	eq(g.y, 22)
	local r = g.children[1]
	eq(r.x, 0)
	eq(r.y, 0)
	eq(r.width, 10)
	eq(r.stroke.thickness, 3)
end)

test("non-scaling-stroke keeps its width", function()
	local doc = import(wrap('<g transform="scale(4)"><path d="M0 0L10 10" stroke="#000" vector-effect="non-scaling-stroke"/></g>'))
	local p = find(root(doc), function(n)
		return n.type == "path"
	end)
	eq(p.stroke.thickness, 1)
end)

test("a turned rect stays a rectangle with rotation", function()
	local doc = import(wrap('<rect x="0" y="0" width="20" height="10" transform="translate(50 50) rotate(30)"/>'))
	local r = root(doc).children[1]
	eq(r.type, "rectangle")
	eq(r.rotation, -30, "Vu turns counter-clockwise")
	eq(r.x, 50)
	eq(r.y, 50)
	eq(r.width, 20)
	eq(r.height, 10)
end)

test("a mirrored rect is the same rectangle", function()
	local doc = import(wrap('<rect x="10" y="10" width="20" height="10" transform="scale(-1 1)"/>', 'width="100" height="100" viewBox="-50 0 100 100"'))
	local r = root(doc).children[1]
	eq(r.type, "rectangle")
	eq(r.rotation, nil)
	eq(r.x, 50 - 30)
	eq(r.width, 20)
end)

test("a skewed rect or ellipse becomes a path", function()
	local doc = import(wrap('<rect width="10" height="10" transform="skewX(30)"/><ellipse rx="5" ry="3" transform="skewY(20)"/>'))
	eq(root(doc).children[1].type, "path")
	eq(root(doc).children[2].type, "path")
end)

test("nested svg and groups nest frames with relative positions", function()
	local doc = import(wrap([[
		<g id="outer" transform="translate(10 10)">
			<rect width="5" height="5"/>
			<g id="inner" transform="translate(20 0)"><circle cx="5" cy="5" r="5"/></g>
		</g>
		<svg x="50" y="50" width="20" height="20" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>
	]]))
	local outer = by_name(doc, "outer")
	eq(outer.x, 10)
	eq(outer.y, 10)
	local inner = by_name(doc, "inner")
	eq(inner.x, 20)
	eq(inner.y, 0)
	eq(inner.children[1].x, 0)
	local nested = root(doc).children[2]
	eq(nested.x, 50)
	eq(nested.children[1].width, 20)
end)

test("deep nesting is flattened past the frame limit", function()
	local open, close = {}, {}
	for _ = 1, 60 do
		table.insert(open, "<g>")
		table.insert(close, "</g>")
	end
	local doc, w = import(wrap(table.concat(open) .. '<rect width="1" height="1"/>' .. table.concat(close)))
	local depth = 0
	local n = root(doc)
	while n.children do
		depth += 1
		n = n.children[1]
	end
	eq(n.type, "rectangle")
	check(depth <= Svg.LIMITS.groups + 1, "depth " .. depth)
	has(w, "flattened")
end)

-- ── paint ───────────────────────────────────────────────────────────────

test("colour syntaxes", function()
	local c = Svg._parse_color
	eq(show(c("#f00")), show({ 1, 0, 0, 1 }))
	eq(show(c("rgb(255, 0, 0)")), show({ 1, 0, 0, 1 }))
	eq(show(c("rgba(100%,0%,0%,0.5)")), show({ 1, 0, 0, 0.5 }))
	eq(show(c("rgb(255 0 0 / 50%)")), show({ 1, 0, 0, 0.5 }))
	near(c("hsl(120, 100%, 50%)")[2], 1)
	eq(show(c("RebeccaPurple")), show(c("#663399")))
	eq(c("none"), "none")
	eq(c("currentColor"), "current")
	eq(c("bogus"), nil)
end)

test("fill-opacity, stroke-opacity become alpha; opacity the layer's", function()
	local doc = import(wrap('<rect width="5" height="5" fill="#ff0000" fill-opacity="0.5" stroke="blue" stroke-opacity="25%" opacity=".75"/>'))
	local r = root(doc).children[1]
	eq(r.fill, "#FF000080")
	eq(r.stroke.fill, "#0000FF40")
	eq(r.opacity, 0.75)
	doc = import(wrap('<rect width="5" height="5" fill="rgba(0,0,255,0.5)" fill-opacity="0.5"/>'))
	eq(root(doc).children[1].fill, "#0000FF40")
end)

test("group opacity goes on the group frame", function()
	local doc = import(wrap('<g opacity="0.5"><rect width="5" height="5"/></g>'))
	local g = root(doc).children[1]
	eq(g.opacity, 0.5)
	eq(g.children[1].opacity, nil)
end)

test("default fill is black; inherited styles and currentColor", function()
	local doc = import(wrap('<g fill="red" color="#00f" stroke-width="3"><rect width="5" height="5"/><rect width="5" height="5" fill="currentColor" stroke="currentColor"/></g><rect width="5" height="5"/>'))
	local g = root(doc).children[1]
	eq(g.children[1].fill, "#FF0000")
	eq(g.children[2].fill, "#0000FF")
	eq(g.children[2].stroke.thickness, 3)
	eq(root(doc).children[2].fill, "#000000")
end)

test("stroke caps, joins and dashes", function()
	local doc = import(wrap('<path d="M0 0L10 0" stroke="#000" stroke-linecap="round" stroke-linejoin="bevel" stroke-dasharray="4 2 1"/>'))
	local s = root(doc).children[1].stroke
	eq(s.cap, "round")
	eq(s.join, "bevel")
	eq(show(s.dashPattern), show({ 4, 2, 1, 4, 2, 1 }), "odd dash lists repeat")
end)

test("<style> rules, specificity and style attribute", function()
	local doc, w = import(wrap([==[
		<style><![CDATA[
			rect { fill: #111 }
			.a { fill: #222; stroke: #333 }
			#x { fill: #444 }
			g .nested { fill: #999 }
			@import url(http://example.com/x.css);
		]]></style>
		<rect class="a" width="5" height="5"/>
		<rect id="x" class="a" width="5" height="5"/>
		<rect class="a" style="fill:#555 !important" width="5" height="5"/>
		<rect fill="#666" width="5" height="5"/>
	]==]))
	local k = root(doc).children
	eq(k[1].fill, "#222222")
	eq(k[1].stroke.fill, "#333333")
	eq(k[2].fill, "#444444")
	eq(k[3].fill, "#555555")
	eq(k[4].fill, "#111111", "CSS beats presentation attributes")
	has(w, "@import")
	has(w, "selectors")
end)

test("linear gradient in the box's space", function()
	local doc = import(wrap([[
		<defs><linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="100%" stop-color="blue" stop-opacity="0.5"/></linearGradient></defs>
		<rect width="40" height="20" fill="url(#g)"/>
	]]))
	local f = root(doc).children[1].fill
	eq(f.type, "gradient")
	eq(f.gradientType, "linear")
	eq(f.colors[1].color, "#FF0000")
	eq(f.colors[1].position, 0)
	eq(f.colors[2].color, "#0000FF80")
	eq(f.colors[2].position, 1)
	-- x1..x2 default to 0%..100% along y = 0
	near(f.center.x, 0.5)
	near(f.center.y, 0)
	near(f.size.height, 1)
	-- left → right: direction (1, 0) = (−sin r, −cos r) → r = −90
	near(f.rotation, -90)
end)

test("vertical userSpaceOnUse gradient, href stops and transform", function()
	local doc = import(wrap([[
		<linearGradient id="base"><stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#fff"/></linearGradient>
		<linearGradient id="g" href="#base" gradientUnits="userSpaceOnUse" x1="0" y1="10" x2="0" y2="30"/>
		<rect x="0" y="10" width="10" height="40" fill="url(#g)"/>
	]]))
	local f = root(doc).children[1].fill
	eq(#f.colors, 2, "stops through href")
	-- top → bottom: direction (0, 1) → r = 180 (or −180)
	near(math.abs(f.rotation), 180)
	near(f.center.y, 0.25)
	near(f.size.height, 0.5)
end)

test("radial gradient, single stop and missing ref fallbacks", function()
	local doc, w = import(wrap([[
		<radialGradient id="r" cx="0.5" cy="0.5" r="0.5" fx="0.3"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></radialGradient>
		<linearGradient id="one"><stop stop-color="#abc"/></linearGradient>
		<circle r="10" cx="10" cy="10" fill="url(#r)"/>
		<rect width="5" height="5" fill="url(#one)"/>
		<rect width="5" height="5" fill="url(#nope) green"/>
		<rect width="5" height="5" fill="url(http://example.com/p.svg#x) #123"/>
	]]))
	local k = root(doc).children
	eq(k[1].fill.gradientType, "radial")
	near(k[1].fill.size.width, 1)
	near(k[1].fill.size.height, 1)
	eq(k[2].fill.type, "color")
	eq(k[2].fill.color, "#AABBCC")
	eq(k[3].fill, "#008000")
	eq(k[4].fill, "#112233")
	has(w, "focal")
	has(w, "outside the document")
end)

test("gradient on a turned rect follows the rect", function()
	local doc = import(wrap([[
		<linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
		<rect width="20" height="10" fill="url(#g)" transform="rotate(45)"/>
	]]))
	local r = root(doc).children[1]
	eq(r.rotation, -45)
	near(r.fill.rotation, -90, 1e-3, "along the rect's own width")
end)

-- ── text ────────────────────────────────────────────────────────────────

test("text by its baseline, font properties", function()
	local doc = import(wrap('<text id="Hello" x="10" y="40" font-family="\'Inter\', sans-serif" font-size="20" font-weight="bold" letter-spacing="1" text-decoration="underline" fill="#333">  Hello   <tspan fill="red">world</tspan> </text>'))
	local t = root(doc).children[1]
	eq(t.type, "text")
	eq(t.content, "Hello world")
	eq(t.fontFamily, "Inter")
	eq(t.fontSize, 20)
	eq(t.fontWeight, 700)
	eq(t.letterSpacing, 1)
	eq(t.underline, true)
	eq(t.fill, "#333333")
	eq(t.x, 10)
	near(t.y, 40 - 20 * 0.95)
	eq(t.textGrowth, nil)
end)

test("text-anchor middle and end get an aligned box", function()
	local doc = import(wrap('<text x="50" y="20" text-anchor="middle" font-family="monospace">Mid</text><text x="90" y="40" text-anchor="end">End</text>'))
	local m = root(doc).children[1]
	eq(m.textAlign, "center")
	eq(m.textGrowth, "fixed_width")
	near(m.x + m.width / 2, 50, 1e-2, "centred on its anchor")
	eq(m.fontFamily, "Geist Mono")
	local e = root(doc).children[2]
	eq(e.textAlign, "right")
	near(e.x + e.width, 90, 1e-2)
end)

test("tspans with positions make separate lines in a group", function()
	local doc = import(wrap('<text id="para" x="0" y="10">One<tspan x="0" dy="1.2em">Two</tspan></text>'))
	local g = by_name(doc, "para")
	eq(g.type, "frame")
	eq(#g.children, 2)
	eq(g.children[1].content, "One")
	eq(g.children[2].content, "Two")
	check(g.children[2].y > g.children[1].y)
end)

test("scaled and turned text", function()
	local doc = import(wrap('<text x="0" y="0" font-size="10" transform="translate(20 20) rotate(-90) scale(2)">Up</text>'))
	local t = root(doc).children[1]
	eq(t.fontSize, 20)
	eq(t.rotation, 90)
end)

-- ── references ──────────────────────────────────────────────────────────

test("use copies elements and symbols", function()
	local doc = import(wrap([[
		<defs><rect id="dot" width="4" height="4" fill="red"/>
		<symbol id="sym" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5"/></symbol></defs>
		<use href="#dot" x="10" y="10"/>
		<use xlink:href="#sym" x="50" y="50" width="20" height="20"/>
	]], 'xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"'))
	local k = root(doc).children
	eq(k[1].type, "rectangle")
	eq(k[1].x, 10)
	eq(k[1].fill, "#FF0000")
	eq(k[2].type, "ellipse")
	eq(k[2].x, 50)
	eq(k[2].width, 20)
end)

test("use cycles and fan-out are capped", function()
	local doc, w = import(wrap('<g id="a"><rect width="1" height="1"/><use href="#a"/></g>'))
	check(count(root(doc)) < 10)
	has(w, "refers to itself")
	-- exponential fan-out: each level uses the previous twice
	local parts = { '<rect id="l0" width="1" height="1"/>' }
	for i = 1, 20 do
		table.insert(parts, `<g id="l{i}"><use href="#l{i - 1}"/><use href="#l{i - 1}"/></g>`)
	end
	local doc2, w2 = Svg.fromSvg(wrap("<defs>" .. table.concat(parts) .. '</defs><use href="#l20"/>'))
	if doc2 then
		check(count(root(doc2)) <= Svg.LIMITS.nodes + 1)
		has(w2, "nested past")
	else
		check(string.find(w2[1], "more than", 1, true), show(w2))
	end
end)

-- ── safety ──────────────────────────────────────────────────────────────

test("entities in a DTD are never expanded (billion laughs, XXE)", function()
	local text = [[<?xml version="1.0"?>
<!DOCTYPE svg [
 <!ENTITY lol "lol">
 <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
 <!ENTITY xxe SYSTEM "file:///etc/passwd">
]>
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text x="0" y="5">&lol2;&xxe;&amp;&#65;&#x42;</text></svg>]]
	local doc, w = import(text)
	local t = root(doc).children[1]
	eq(t.content, "&lol2;&xxe;&AB")
	has(w, "DOCTYPE")
	has(w, "not expanded")
end)

test("external DOCTYPE is skipped", function()
	local doc = import([[<?xml version="1.0" encoding="utf-8"?>
<!-- Generator: Illustrator -->
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<svg version="1.1" xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>]])
	eq(root(doc).children[1].type, "rectangle")
end)

test("scripts, images, foreignObject, handlers and URLs are dropped", function()
	local doc, w = import(wrap([[
		<script>alert(1)</script>
		<image href="https://example.com/a.png" width="10" height="10"/>
		<image href="data:image/png;base64,AAAA" width="10" height="10"/>
		<foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml">hi</div></foreignObject>
		<a href="javascript:alert(1)"><rect width="5" height="5" onclick="alert(1)"/></a>
		<use href="https://example.com/sprite.svg#icon"/>
		<animate attributeName="x" to="10"/>
	]]))
	local out = show(doc, -100)
	hasnt({ out }, "alert")
	hasnt({ out }, "example.com")
	hasnt({ out }, "data:")
	has(w, "scripts")
	has(w, "raster images")
	has(w, "foreignObject")
	has(w, "event handler")
	has(w, "outside the document")
	has(w, "animations")
	eq(#root(doc).children, 1, "only the link's rect")
end)

test("unsupported features warn", function()
	local _, w = import(wrap([[
		<clipPath id="c"><rect width="5" height="5"/></clipPath>
		<filter id="f"/>
		<rect width="5" height="5" clip-path="url(#c)" filter="url(#f)" mask="url(#m)" marker-end="url(#a)"/>
		<pattern id="p" width="2" height="2"/>
		<rect width="5" height="5" fill="url(#p)"/>
		<blink/>
	]]))
	has(w, "clip paths")
	has(w, "filters")
	has(w, "masks")
	has(w, "markers")
	has(w, "pattern")
	has(w, "<blink>")
end)

test("warnings repeat once with a count", function()
	local _, w = import(wrap('<rect width="1" height="1" filter="url(#a)"/><rect width="1" height="1" filter="url(#a)"/>'))
	has(w, "(2×)")
end)

test("errors: nil and the reason first", function()
	local cases = {
		{ "", "not an SVG" },
		{ "<html></html>", "not an SVG" },
		{ "<svg><rect></svg>", "closes nothing" },
		{ "<svg>", "ends before" },
		{ "<svg width=10></svg>", "unquoted" },
		{ "<svg a='<'></svg>", '"<"' },
		{ "<svg/><svg/>", nil },
		{ "\0<svg/>", "NUL" },
		{ "<svg>\255</svg>", "UTF-8" },
	}
	for _, c in cases do
		local doc, w = Svg.fromSvg(c[1])
		if c[2] == nil then
			-- trailing content after the root is ignored with a warning
			check(doc ~= nil, "accepted: " .. c[1])
		else
			eq(doc, nil, c[1])
			check(type(w[1]) == "string" and string.find(string.lower(w[1]), string.lower(c[2]), 1, true), `{c[1]}: {show(w)}`)
		end
	end
	local doc, w = Svg.fromSvg(nil :: any)
	eq(doc, nil)
	has(w, "as text")
end)

test("size and count limits", function()
	local saved = table.clone(Svg.LIMITS)
	Svg.LIMITS.bytes = 100
	local doc, w = Svg.fromSvg(wrap(string.rep(" ", 200)))
	eq(doc, nil)
	has(w, "larger than")
	Svg.LIMITS.bytes = saved.bytes
	Svg.LIMITS.elements = 5
	doc, w = Svg.fromSvg(wrap(string.rep('<rect width="1" height="1"/>', 10)))
	eq(doc, nil)
	has(w, "elements")
	Svg.LIMITS.elements = saved.elements
	Svg.LIMITS.nodes = 3
	doc, w = Svg.fromSvg(wrap(string.rep('<rect width="1" height="1"/>', 10)))
	eq(doc, nil)
	has(w, "layers")
	Svg.LIMITS.nodes = saved.nodes
	Svg.LIMITS.pathNumbers = 10
	doc, w = Svg.fromSvg(wrap('<path stroke="#000" d="M0 0' .. string.rep(" L1 1", 20) .. '"/>'))
	check(doc ~= nil)
	has(w, "size limit")
	Svg.LIMITS.pathNumbers = saved.pathNumbers
	Svg.LIMITS.depth = 10
	doc, w = Svg.fromSvg(wrap(string.rep("<g>", 20) .. string.rep("</g>", 20)))
	eq(doc, nil)
	has(w, "nest")
	for k, v in saved do
		Svg.LIMITS[k] = v
	end
	-- non-finite coordinates are dropped
	doc = import(wrap('<path d="M0 0 L1e308 1e308" stroke="#000" transform="scale(1e10)"/>'))
	eq(root(doc).children, nil)
end)

test("a realistic icon (lucide-style) imports cleanly", function()
	local doc, w = import([[<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></svg>]])
	eq(#w, 0, show(w))
	local k = root(doc).children
	eq(#k, 2)
	eq(k[1].type, "ellipse")
	eq(k[1].fill, nil)
	eq(k[1].stroke.fill, "#000000")
	eq(k[1].stroke.cap, "round")
	eq(k[2].geometry, "M 21 21 L 16.7 16.7")
end)

-- ── against the generated engine ────────────────────────────────────────

local SAMPLE = [[<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160" viewBox="0 0 120 80">
	<defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#4af"/><stop offset="1" stop-color="#fff"/></linearGradient></defs>
	<rect id="bg" width="120" height="80" fill="url(#sky)"/>
	<g id="sun" transform="translate(90 20)" opacity="0.9"><circle r="10" fill="#fc0"/><path d="M-14 0H-18M14 0H18" stroke="#fc0" stroke-width="2"/></g>
	<rect id="tilted" x="20" y="40" width="30" height="10" rx="2" fill="#333" transform="rotate(20 35 45)"/>
	<text id="label" x="60" y="72" text-anchor="middle" font-size="8" fill="#111">Hello</text>
</svg>]]

if not engine_ok then
	print("skip engine checks: " .. tostring(Engine))
else
	local Resolve, Layout, Scene, Text, Edit = Engine.Resolve, Engine.Layout, Engine.Scene, Engine.Text, Engine.Edit
	-- a stand-in shaper: CHAR_W per character, lines from "\n"
	Text.use(function(s: string, o: any)
		local lines, widest = 0, 0
		for line in string.gmatch(s .. "\n", "([^\n]*)\n") do
			lines += 1
			widest = math.max(widest, #line * o.size * 0.56)
		end
		return widest, lines * o.line_height
	end)

	local function laid(doc: any): ({ any }, any)
		local r = Resolve.new(doc)
		local roots = r:roots(doc)
		Layout.run(roots)
		return Scene.items(roots[1]), r
	end

	local function item(items: { any }, name: string): any
		for _, it in items do
			if it.name == name then
				return it
			end
		end
		error("no item " .. name, 2)
	end

	test("engine: resolves, lays out and draws without problems", function()
		local doc = import(SAMPLE)
		local items, r = laid(doc)
		eq(#r.problems, 0, show(r.problems))
		eq(#items, count(root(doc)))
		local rootit = items[1]
		eq(rootit.box.w, 240)
		eq(rootit.box.h, 160)
		eq(rootit.clip, true)
		local bg = item(items, "bg")
		eq(bg.box.w, 240)
		eq(bg.fill[1].k, "linear")
		eq(#bg.fill[1].stops, 2)
		for _, it in items do
			for _, p in (it.prob or {}) do
				check(p ~= "fully_clipped" and p ~= "fit_around_fill", `{it.name}: {p}`)
			end
		end
	end)

	test("engine: group box wraps its children; opacity kept", function()
		local items = laid(import(SAMPLE))
		local sun = item(items, "sun")
		eq(sun.op, 0.9)
		-- circle r=10 at (90,20) scaled ×2 and rays out to ±18: x from 144 to 216
		near(sun.box.x, (90 - 18) * 2, 0.01)
		near(sun.box.w, 36 * 2, 0.01)
		near(sun.box.h, 40, 0.01)
	end)

	test("engine: rotated rect's drawn corners match the SVG", function()
		local items = laid(import(SAMPLE))
		local t = item(items, "tilted")
		eq(t.shape.k, "rect")
		near(t.shape.r[1], 4)
		check(t.xf, "turned rect has a transform")
		-- the SVG's (20,40) corner, turned 20° about (35,45), ×2
		local a = math.rad(20)
		local function svgpt(x, y)
			local dx, dy = x - 35, y - 45
			return (35 + dx * math.cos(a) - dy * math.sin(a)) * 2, (45 + dx * math.sin(a) + dy * math.cos(a)) * 2
		end
		local function drawn(lx, ly)
			local m = t.xf
			return m.a * lx + m.c * ly + m.e, m.b * lx + m.d * ly + m.f
		end
		for _, c in { { 0, 0, 20, 40 }, { 60, 0, 50, 40 }, { 60, 20, 50, 50 }, { 0, 20, 20, 50 } } do
			local ex, ey = svgpt(c[3], c[4])
			local gx, gy = drawn(c[1], c[2])
			near(gx, ex, 0.01, "corner x")
			near(gy, ey, 0.01, "corner y")
		end
	end)

	test("engine: path items carry geometry and viewBox at 1:1", function()
		local items = laid(import(SAMPLE))
		for _, it in items do
			if it.shape and it.shape.k == "path" then
				check(it.shape.vb, "viewBox")
				near(it.shape.vb.w, it.box.w, 0.01)
				near(it.shape.vb.h, it.box.h, 0.01)
				check(#it.shape.d > 0)
				check(it.stroke and it.stroke.align == "center")
			end
		end
	end)

	test("engine: anchored text centres on its anchor", function()
		local items = laid(import(SAMPLE))
		local t = item(items, "label")
		eq(t.text.align, "center")
		near(t.box.x + t.box.w / 2, 120, 0.01)
		eq(t.text.size, 16)
	end)

	test("engine: Insert accepts every node without unknown-property warnings", function()
		local doc = import(SAMPLE)
		local text = [[<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
			<rect width="5" height="5" rx="1" stroke="#000" stroke-dasharray="1 1" opacity="0.5"/>
			<ellipse cx="20" cy="20" rx="5" ry="3" transform="rotate(10)"/>
			<path d="M0 0H10V10Z" fill-rule="evenodd"/>
			<text x="1" y="40" text-decoration="line-through" letter-spacing="2" font-weight="600">t</text>
			<text x="40" y="40" text-anchor="end">e</text>
		</svg>]]
		local extra = import(text)
		for _, d in { doc, extra } do
			local design = { doc = { version = "1.0", children = {} } }
			local draft = Edit.draft(design)
			local ok, err = pcall(function()
				draft:insert(nil, root(d))
				draft:finish()
			end)
			check(ok, show(err))
			for _, w in draft.warnings do
				check(not string.find(w.message, "doesn't know", 1, true), w.message)
				check(not string.find(w.message, "had no effect", 1, true), w.message)
				check(not string.find(w.message, "do nothing", 1, true), w.message)
				check(not string.find(w.message, "no fill", 1, true), w.message)
			end
		end
	end)
end

print(`{passed} passed, {failed} failed`)
if failed > 0 then
	error(`{failed} test(s) failed`)
end
