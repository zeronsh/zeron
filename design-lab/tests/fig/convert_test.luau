--!nocheck
-- luau tests/fig/convert_test.luau -a OVERLAY_ENGINE PLUGIN_ENGINE FIXTURES
-- The generated Figma files through the real pipeline: archive → schema →
-- message → scene → version 2.26 → Design Lab's own the file format converter (fromDesignFile).
local engine, plugin, fx = ...
local Codec = require(engine .. "/fig_codec")
local Kiwi = require(engine .. "/fig_kiwi")
local Convert = require(engine .. "/fig_convert")
local Clip = require(engine .. "/fig_clip")
local DesignFile = require(plugin .. "/zdesign")

local passed, failed = 0, 0
local function check(name, ok, msg)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(msg))
	end
end

local function find(list, pred)
	for _, n in list or {} do
		if pred(n) then
			return n
		end
		local k = find(n.children, pred)
		if k then
			return k
		end
	end
	return nil
end
local function named(doc, name)
	for _, page in doc.children do
		local n = find(page.children, function(n)
			return n.name == name
		end)
		if n then
			return n, page
		end
	end
	return nil
end

local function load(which)
	local data = Codec.decode64(require(fx .. "/" .. which))
	local images = {}
	if Codec.is_zip(data) then
		local entries = Codec.zip_entries(data)
		for name, e in entries do
			local hex = name:match("^images/(%x+)$")
			if hex then
				images[hex:lower()] = "images/" .. hex:lower() .. ".png"
			end
		end
		data = Codec.zip_read(data, entries["canvas.fig"])
	end
	local r = Kiwi.read(data, Convert.WANT)
	return Convert.prepare(r.message), images
end

-- ── pages ──
local ctx, images = load("zip_fig")
local pages = Convert.pages(ctx)
check("visible pages only", #pages == 2 and pages[1].name == "Cover" and pages[2].name == "Components", #pages)
check("page counts", pages[1].layers == 7 and pages[2].layers == 408, `{pages[1].layers} {pages[2].layers}`)

-- ── one page (selection) ──
local doc, report = Convert.convert(ctx, { 2 }, { images = images })
check("selected page only", #doc.children == 1 and doc.children[1].name == "Components")
check("pages form", doc.version == "2.26" and doc.children[1].type == "page")

-- ── everything ──
doc, report = Convert.convert(ctx, nil, { images = images })
check("both pages", #doc.children == 2)
local hero = named(doc, "Hero")
check("hero frame", hero and hero.type == "frame" and hero.width == 400 and hero.height == 300, hero and hero.type)
check("hero id keeps figma id", hero and hero.id == "f1_2")
check("auto layout", hero.layout == "vertical" and hero.gap == 12 and hero.alignItems == "center")
local pad = hero.padding
check("padding trbl", type(pad) == "table" and pad[1] == 20 and pad[2] == 24 and pad[3] == 28 and pad[4] == 24, pad)
check("corner", hero.cornerRadius == 16)
check("stroke", hero.stroke == "#e5e7ebff" and hero.strokeWidth == 1 and hero.strokeAlignment == "inner")
check("shadow", type(hero.effect) == "table" and hero.effect.type == "shadow" and hero.effect.shadowType == "outer"
	and hero.effect.blur == 14 and hero.effect.offset.y == 4 and hero.effect.color == "#0000003f", hero.effect and hero.effect.blur)
check("fill", hero.fill == "#ffffffff", hero.fill)
check("clip default", hero.clip == true)

local title = named(doc, "Title")
check("source id kept", title.metadata and title.metadata.figma and title.metadata.figma:match("^%d+:%d+$")
	and title.id == "f" .. title.metadata.figma:gsub(":", "_"), title.metadata and title.metadata.figma)
check("text", title.type == "text" and title.content == "Hello Figma" and title.fontFamily == "Inter")
check("text weight", title.fontWeight == "700")
check("text spacing", title.letterSpacing == -0.64 and title.lineHeight == 1.25, `{title.letterSpacing} {title.lineHeight}`)
check("text align", title.textAlign == "center" and title.textGrowth == nil and title.width == nil)
check("fill style becomes variable", title.fill == "$Brand/Primary" and doc.variables["Brand/Primary"].value == "#7c3aedff",
	title.fill)

local photo = named(doc, "Photo")
check("image fill", type(photo.fill) == "table" and photo.fill.type == "image" and photo.fill.mode == "cover"
	and photo.fill.url:match("^images/%x+%.png$"))
check("stretch child", photo.width == "fill_container(200)", photo.width)

local buy = named(doc, "Buy button")
check("instance expanded", buy and buy.type == "frame" and buy.children and #buy.children == 1, buy and buy.type)
check("instance keeps component link", buy.metadata and buy.metadata.component == "2:10")
check("instance layout from component", buy.layout == "horizontal" and buy.fill == "#2563ebff")
local label = buy.children[1]
check("override text", label.content == "Buy now", label.content)
check("override child id", label.id == "f1_5-f2_12", label.id)
check("instance source id", buy.metadata.figma == "1:5" and buy.metadata.type == "figma", buy.metadata.figma)
check("instance child source id (Figma form)", label.metadata and label.metadata.figma == "I1:5;2:12",
	label.metadata and label.metadata.figma)

local main = named(doc, "Button")
check("main component reusable", main.reusable == true and main.children[1].content == "Button")
check("main fit sizing", main.width == "fit_content(120)" and main.height == "fit_content(40)", main.width)

-- ── linked instances (a new design) ──
do
	local ldoc, lrep = Convert.convert(ctx, nil, { images = images, link = true })
	local ref = named(ldoc, "Buy button")
	local lmain = named(ldoc, "Button")
	check("instance linked to its component", ref and ref.type == "ref" and ref.ref == lmain.id and ref.children == nil,
		ref and ref.type)
	check("linked instance overrides", ref.descendants and ref.descendants[lmain.children[1].id]
		and ref.descendants[lmain.children[1].id].content == "Buy now" and ref.x == 130 and ref.y == 210,
		ref.descendants and next(ref.descendants))
	check("linked instance keeps its Figma ids", ref.metadata.figma == "1:5" and ref.metadata.component == "2:10")
	check("component missing stays a frame", named(ldoc, "Library card").type == "frame")
	check("linked count", lrep.linked == 1 and lrep.instances == 1, lrep.linked)
	local all = {}
	for _, pg in ldoc.children do
		for _, c in pg.children do
			table.insert(all, c)
		end
	end
	local vu = DesignFile.fromDesignFile({ version = ldoc.version, variables = ldoc.variables, children = all }, {})
	local vref
	local function find(n)
		if n.name == "Buy button" then
			vref = n
		end
		for _, c in n.children or {} do
			find(c)
		end
	end
	for _, c in vu.children do
		find(c)
	end
	check("Design Lab instance", vref and vref.type == "instance", vref and vref.type)
	-- without the component's page, the instance stays a copy
	local only = Convert.convert(ctx, { 1 }, { images = images, link = true })
	check("no component, no link", named(only, "Buy button").type == "frame")
end

local arc = named(doc, "Arc")
check("ellipse arc", arc.type == "ellipse" and arc.innerRadius == 0.5 and arc.sweepAngle == -180, arc.sweepAngle)
check("linear gradient", type(arc.fill) == "table" and arc.fill.gradientType == "linear" and arc.fill.opacity == 0.8
	and #arc.fill.colors == 2 and arc.fill.colors[2].color == "#ec4899ff")

local tri = named(doc, "Triangle")
-- the network (normalizedSize 100x80) scaled into the layer's 200x160, where Figma's corner radii live
check("vector", tri.type == "path" and tri.geometry:match("^M0 0L200 0C") and tri.geometry:find("Z", 1, true), tri.geometry)
check("vector viewBox", tri.viewBox and tri.viewBox[3] == 200 and tri.viewBox[4] == 160, tri.viewBox and tri.viewBox[3])

-- mixed text, one line growing with its text: a row of texts, one per style
local sale = named(doc, "Sale line")
check("mixed one line becomes a row", sale and sale.type == "frame" and sale.layout == "horizontal"
	and sale.children and #sale.children == 3, sale and sale.type)
if sale and sale.children and #sale.children == 3 then
	local a, b, c = sale.children[1], sale.children[2], sale.children[3]
	check("runs split on UTF-16 units", a.content == "Café sale " and b.content == "$19" and c.content == " today",
		`{a.content}|{b.content}|{c.content}`)
	check("run style", b.fontWeight == "700" and b.fill == "#dc2626ff" and a.fontWeight == nil and a.fill == "#111827ff"
		and c.fill == "#111827ff", `{tostring(b.fontWeight)} {tostring(b.fill)}`)
	check("row keeps the Figma id", sale.metadata and sale.metadata.figma == "2:20" and sale.x == 0 and sale.y == 200)
end
-- mixed text over lines, wrapping in 200 px: a column of lines, each its own style
local body = named(doc, "Body copy")
check("lines become a column", body.type == "frame" and body.layout == "vertical" and body.width == 200
	and body.height == "fit_content" and #body.children == 2, body.type)
if body.children and #body.children == 2 then
	local l1, l2 = body.children[1], body.children[2]
	check("first line its own style", l1.type == "text" and l1.content == "Intro" and l1.fontSize == 14
		and l1.fontWeight == nil and l1.textGrowth == "fixed-width" and l1.width == "fill_container", l1.content)
	check("second line its own style", l2.content == "Mostly semibold body" and l2.fontWeight == "600"
		and l2.fontSize == 18 and l2.fill == "#374151ff", `{tostring(l2.fontWeight)} {tostring(l2.fontSize)}`)
	check("column keeps the Figma id", body.metadata and body.metadata.figma == "2:21" and body.y == 240)
end
-- growing text over lines: centred column, a row for the mixed line, an empty line kept, paragraph gap
local card = named(doc, "Card copy")
check("growing lines become a column", card.type == "frame" and card.layout == "vertical" and card.width == "fit_content"
	and card.alignItems == "center" and card.gap == 4 and #card.children == 3, card.type)
if card.children and #card.children == 3 then
	local r, empty, bold = card.children[1], card.children[2], card.children[3]
	check("mixed line is a row", r.type == "frame" and r.layout == "horizontal" and #r.children == 3
		and r.children[2].content == "$5" and r.children[2].fontSize == 20 and r.children[2].fill == "#dc2626ff"
		and r.children[1].content == "Price " and r.children[3].content == " only", r.type)
	check("empty line keeps its height", empty.type == "text" and empty.content == " " and empty.fontSize == 14)
	check("single-style line", bold.type == "text" and bold.content == "Bold line" and bold.fontWeight == "700"
		and bold.fontSize == 20 and bold.textGrowth == nil)
end
-- wrapping text whose second line mixes styles: that line takes its most used style, runs kept
local wrapped = named(doc, "Wrapped mix")
check("wrapping mixed line flattened", wrapped.type == "frame" and #wrapped.children == 2
	and wrapped.children[2].content == "Some bold words inside" and wrapped.children[2].fontWeight == nil
	and wrapped.children[2].metadata and #wrapped.children[2].metadata.figmaRuns == 3, wrapped.type)
check("rich text notes", (function()
	local codes = {}
	for _, n in report.notes do
		codes[n.code] = n.count
	end
	return codes["rich-text-lines"] == 3 and codes["rich-text-row"] == 1 and codes["rich-text"] == 1
end)())
-- through Design Lab's the file format import: lines, rows and runs survive
do
	local comps
	for _, pg in doc.children do
		if pg.name == "Components" then
			comps = pg
		end
	end
	local vu = DesignFile.fromDesignFile({ version = doc.version, variables = doc.variables, children = comps.children }, {})
	local function vnamed(list, name)
		for _, n in list or {} do
			if n.name == name then
				return n
			end
			local f = vnamed(n.children, name)
			if f then
				return f
			end
		end
		return nil
	end
	local vcard = vnamed(vu.children, "Card copy")
	check("Design Lab keeps the column", vcard and vcard.layout == "vertical" and #vcard.children == 3
		and vcard.children[1].children[2].content == "$5", vcard and vcard.type)
end
check("rotation", tri.rotation == -30, tri.rotation)
check("dash", tri.strokeDash and tri.strokeDash[2] == 4 and tri.strokeLinejoin == "round" and tri.strokeLinecap == "round")

local ring = named(doc, "Ring")
check("boolean from geometry", ring.type == "path" and ring.fillRule == "evenodd" and ring.children == nil
	and ring.geometry:sub(1, 6) == "M0 0L6")

local line = named(doc, "Divider")
check("line", line.type == "line" and line.width == 300 and line.height == 0 and line.stroke == "#9ca3afff")

local hidden = named(doc, "Hidden note")
check("hidden kept disabled", hidden.enabled == false and type(hidden.fill) == "table" and hidden.fill.enabled == false)

local lib = named(doc, "Library card")
check("unresolved component", lib.metadata and lib.metadata.unresolved == true and lib.metadata.component == "9:99")
check("unresolved reported", #report.unresolved == 1 and report.unresolved[1].component == "9:99")

local grp = named(doc, "Group")
check("group", grp.type == "group" and grp.children[1].fontStyle == "italic" and grp.children[1].fontWeight == "600")
check("fixed text", grp.children[1].textGrowth == "fixed-width-height" and grp.children[1].lineHeight == 1.5
	and grp.children[1].textAlignVertical == "middle")

local hex = named(doc, "Hexagon")
check("polygon", hex.type == "polygon" and hex.polygonCount == 6 and hex.fill.gradientType == "radial"
	and hex.fill.blendMode == "multiply")
local star = named(doc, "Star")
check("star geometry", star.type == "path" and star.geometry:find("Q", 1, true) and star.geometry:find("C", 1, true))
local blurred = named(doc, "Blurred")
check("two fills", type(blurred.fill) == "table" and #blurred.fill == 2 and blurred.fill[2].gradientType == "angular")
check("angular wraps", blurred.fill[2].colors[1].position == 0 and #blurred.fill[2].colors == 4)
check("effects list", #blurred.effect == 2 and blurred.effect[1].type == "background_blur" and blurred.effect[2].enabled == false)
check("side strokes", blurred.strokeWidth.top == 1 and blurred.strokeWidth.bottom == 3)
check("no clip", blurred.clip == nil)
check("report counts", report.instances == 1 and report.components == 1 and report.booleans == 1, report.instances)
check("report images", #report.images == 1 and report.images[1].missing == false)
check("report fonts", report.fonts[1] == "Inter")

-- ── the document converts into Design Lab ──
local design, warnings = DesignFile.fromDesignFile(doc, {})
check("fromDesignFile", design and type(design.children) == "table" and #design.children >= 10, warnings and warnings[1])
local ids = {}
local function walk(n)
	if ids[n.id] then
		check("unique ids", false, n.id)
	end
	ids[n.id] = true
	for _, c in n.children or {} do
		walk(c)
	end
end
for _, n in design.children do
	walk(n)
end
check("vu keeps hero", ids["f1_2"] and ids["f2_10"])
local back = DesignFile.toDesignFile(design)
check("toDesignFile", back ~= nil)

-- ── older export: DEFLATE data chunk, no ZIP, image missing ──
local octx = load("old_fig")
local odoc, orep = Convert.convert(octx)
check("old file converts", #odoc.children == 2)
check("old file reports missing image", orep.images[1] and orep.images[1].missing == true)

-- ── clipboard ──
local html = require(fx .. "/clipboard_luau")
local buf = Clip.buffer(html)
check("clipboard buffer", buf and buf:sub(1, 8) == "fig-kiwi")
check("clipboard escaped", Clip.buffer(html:gsub("<!%-%-", "&lt;!--"):gsub("%-%->", "--&gt;")) == buf)
check("clipboard none", Clip.buffer("<p>plain</p>") == nil)
check("clipboard meta", Clip.meta(html) and Clip.meta(html).fileKey == "fixture")
local cctx = Convert.prepare(Kiwi.read(buf, Convert.WANT).message)
local cdoc = Convert.convert(cctx)
check("clipboard one page", #cdoc.children == 1 and #cdoc.children[1].children == 1)
local chero = cdoc.children[1].children[1]
check("clipboard hero editable", chero.name == "Hero" and chero.children and #chero.children == 3)
check("clipboard instance resolved from hidden canvas", chero.children[3].children[1].content == "Buy now")

-- ── robustness: corrupt and foreign data ──
local ok, err = pcall(Kiwi.read, "PK\3\4not a fig")
check("foreign data rejected", not ok and tostring(err):match("bad_file"), err)
ok, err = pcall(Kiwi.read, "fig-kiwi\48\0\0\0\5\0\0\0abcde")
check("one chunk rejected", not ok and tostring(err):match("bad_file"), err)
local raw = Codec.decode64(require(fx .. "/raw_fig"))
ok, err = pcall(Kiwi.read, raw:sub(1, #raw - 40))
check("truncated rejected", not ok and tostring(err):match("bad_file"), err)
ok, err = pcall(Convert.prepare, { nodeChanges = {} })
check("empty rejected", not ok and tostring(err):match("bad_file"), err)

print(`convert_test: {passed} passed, {failed} failed`)
if failed > 0 then
	error("convert_test failed")
end
