--!nonstrict
-- engine/type_fonts.luau against a fake service host (an in-memory store for
-- the SQL it runs): importing, the document's fonts and their states,
-- renaming families (renamed bytes), missing fonts and per-layer usage,
-- replacing a font, bundling for design projects and HTML, the format's doc.fonts.
-- p09_typography_test.py runs it beside an assembled copy.
local Sfnt = require("../engine/type_sfnt")
local Text = require("../engine/text")
local TF = require("../engine/type_fonts")
local Shape = require("./type_file_shape")
local BUILT_FLAT = TF.FLAT_FONTS == true -- the built writer; design file checks run it as built, then the other one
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

-- ── the fake host ──
local FakeDB = require("./type_fakedb")
local store = FakeDB.new()
local db = store.db
local loads = {}
local zeron = {
	db = db,
	load_font = function(src)
		local bytes = Sfnt.unb64(src.base64)
		local faces = Sfnt.faces(bytes)
		assert(faces, "not a font")
		table.insert(loads, faces[1].family)
		return { faces[1].family }
	end,
	measure_text = function(s, o)
		return #s * (o.size or 12) * 0.5, o.line_height or 16
	end,
}
Text.use(zeron.measure_text)
local function fnv(s: string): string
	local h = 2166136261
	for i = 1, #s, 7 do
		h = bit32.bxor(h, string.byte(s, i))
		h = (h * 16777619) % 4294967296
	end
	return string.format("p1-%08x%x", h, #s)
end
local webfonts = { loaded_keys = {} }
local catalog = { families = {
	inter = { family = "Inter", lh = 1.21, native = {}, native_italic = {}, faces = { { key = "inter:400", w = 400, italic = false, file = "fonts/lab/inter-400.ttf" } } },
	geist = { family = "Geist", lh = 1.3, native = { 400, 500, 600, 700 }, native_italic = { 400 }, faces = {} },
	["liberation serif"] = { family = "Liberation Serif", lh = 1.15, native = { 400, 700 }, native_italic = { 400 }, faces = {} },
} }
local meta = { families = { inter = { license = "SIL Open Font License 1.1", axes = { { tag = "wght", start = 100, ["end"] = 900, default = 400 } } } } }
TF.init(zeron, { hash = fnv, webfonts = webfonts, catalog = catalog, meta = meta })
for _, e in catalog.families do
	Text.known(e.family, e.lh)
end

-- ── import ──
local r = TF.import({
	{ name = "Inter-Regular.ttf", base64 = F.ttf },
	{ name = "broken.ttf", base64 = Sfnt.b64("not a font at all, sorry") },
	{ name = "web.woff2", base64 = Sfnt.b64("wOF2" .. string.rep("\0", 60)) },
	{ name = "garbled.ttf", base64 = "!!!" },
	{ name = "Inter.woff", base64 = F.woff },
})
check(#r.entries == 2, "two fonts imported: " .. #r.entries)
check(#r.errors == 3, "three errors: " .. #r.errors)
local e1 = r.entries[1]
check(e1 and e1.family == F.ttf_family and e1.style.weight == F.ttf_weight and string.match(e1.style.url, "^font:doc%-"), "an entry: family, weight, font: url")
check(e1 and e1.style.key and store.get("type_font_files", e1.style.key) ~= nil, "its own bytes in the lane's table")
check(store.get("fonts", e1.style.key) == nil and store.get("fonts", TF.scoped_key(e1.style.key)) ~= nil, "only the scoped copy in the shared table")
local sc = Sfnt.faces(Sfnt.unb64(store.get("fonts", TF.scoped_key(e1.style.key)).data))
check(sc and sc[1].family == TF.scoped_name(e1.style.key) and sc[1].postscript == TF.scoped_name(e1.style.key), "the copy is named for its bytes: " .. tostring(sc and sc[1].family))
check(r.entries[2].family == F.ttf_family and r.entries[2].style.key ~= nil, "a WOFF imports as plain sfnt bytes")
local msgs = {}
for _, er in r.errors do
	msgs[er.name] = er.message
end
check(msgs["broken.ttf"] == "This file is not a valid font", "invalid font named: " .. tostring(msgs["broken.ttf"]))
check(string.find(msgs["web.woff2"] or "", "WOFF2", 1, true), "WOFF2 refused by name")
check(msgs["garbled.ttf"] == "Could not read the file", "unreadable data named")
check(#loads >= 1 and loads[1] == TF.scoped_name(e1.style.key), "the scoped copy loaded into the engine")
local fam, fell = Text.family(TF.scoped_name(e1.style.key))
check(not fell, "the scoped family measures in its face")
local _, gfell = Text.family(F.ttf_family)
check(gfell, "the file's own family name isn't loaded for every Design")
local seen = false
for _, k in webfonts.loaded_keys do
	seen = seen or k.key == TF.scoped_key(e1.style.key)
end
check(seen, "windows hear of the face (webfonts.loaded_keys)")
check(#TF.import({}).entries == 0 and #TF.import(nil).errors == 1, "no files, an error")

-- ── normalise: save, rename, dedupe ──
local d = { did = "d1", version = 0, doc = { children = {}, tokens = {} } }
local fontsl, w = TF.normalise("d1", {
	{ name = "  Brand  ", styles = { e1.style, e1.style, { url = "" } } },
	{ name = "", styles = { e1.style } },
	{ name = "the file format Brand", styles = { { url = "fonts/LabBrand-Bold.ttf", weight = 700, italic = false, axes = { { tag = "wght", start = 100, ["end"] = 900 }, { tag = "bad" } } } } },
	{ name = "Empty", styles = {} },
})
check(fontsl and #fontsl == 2, "two families kept: " .. tostring(fontsl and #fontsl))
check(fontsl[1].name == "Brand" and #fontsl[1].styles == 1, "names trimmed, styles once")
check(#w == 1 and string.find(w[1], "name", 1, true), "a nameless family warns")
local brand = fontsl[1].styles[1]
check(brand.face == "Brand" and brand.key ~= e1.style.key and string.match(brand.url, "^font:"), "renamed family: new bytes filed under Brand")
local rb = Sfnt.faces(Sfnt.unb64(store.get("type_font_files", brand.key).data))
check(rb and rb[1].family == "Brand", "the stored renamed font names Brand")
local _, fell2 = Text.family(TF.scoped_name(brand.key))
check(not fell2, "Brand's copy measures in its face")
check(fontsl[2].styles[1].axes and #fontsl[2].styles[1].axes == 1, "invalid axes dropped")
local none = TF.normalise("d1", {})
check(none == nil, "no fonts: nil (doc.fonts removed)")

-- ── the document's fonts ──
d.doc.fonts = fontsl
local docf = TF.document(d)
check(docf[1].styles[1].status == "ready", "a stored style is ready")
check(docf[2].styles[1].status == "missing", "a design file not here is missing")
TF.link("d1", "fonts/LabBrand-Bold.ttf", e1.style.key)
check(TF.document(d)[2].styles[1].status == "ready", "linked: ready")
check(TF.key_for("d1", { url = "font:nothere" }) == nil, "an unknown key is missing")
local fresh = TF.ensure(d)
check(type(fresh) == "table", "ensure loads the document's faces")

-- ── usage and missing ──
d.doc.children = {
	{ id = "f", type = "frame", children = {
		{ id = "t1", type = "text", content = "a", fontFamily = "Brand", fontWeight = 400 },
		{ id = "t2", type = "text", content = "b", fontFamily = "Ghost Grotesk", fontWeight = 700 },
		{ id = "t3", type = "text", content = "c", fontFamily = "Ghost Grotesk", fontWeight = 400, fontStyle = "italic" },
		{ id = "t4", type = "text", content = "d", fontFamily = "Inter" },
		{ id = "t5", type = "text", content = "e" },
		{ id = "t6", type = "text", content = "f", fontFamily = "Georgia" },
	} },
}
local usage = TF.usage(d.doc, d.doc.children)
local by = {}
for _, u in usage do
	by[u.id] = u
end
check(#usage == 6, "six text layers")
check(by.t1.source == "document" and not by.t1.fell, "custom font: document")
check(by.t2.fell and by.t2.source == "missing" and by.t2.drawn == "Geist", "missing font draws in Geist")
check(by.t3.italic and by.t3.weight == 400, "italic and weight tracked")
check(by.t4.source == "bundled", "Inter: bundled")
check(by.t5.family == "Geist" and by.t5.source == "app", "no family: Geist, built in")
check(by.t6.source == "system" and not by.t6.fell, "Georgia: system")
check(by.t2.root == "f", "the layer's root")
local miss = TF.missing(d.doc, d.doc.children)
check(#miss == 1 and miss[1].family == "Ghost Grotesk" and #miss[1].layers == 2, "one missing family, two layers")
check(miss[1].weights[1] == 400 and miss[1].weights[2] == 700, "missing weights sorted")

-- ── families for the picker ──
local fams = TF.families(d.doc)
local fby = {}
for i, f in fams do
	fby[f.family] = f
	f.i = i
end
check(fby.Brand and fby.Brand.source == "document" and fby.Brand.i <= 2, "document fonts first")
check(fby.Inter and fby.Inter.label == "Bundled with Design Lab" and fby.Inter.license == "SIL Open Font License 1.1", "source and licence shown")
check(fby.Inter.variable and fby.Inter.axes[1].tag == "wght", "axes from build-time meta")
check(fby["Liberation Serif"] and fby["Liberation Serif"].label == "Installed on this computer", "installed family")
check(fby.Geist and fby.Geist.source == "app", "Geist built in")
check(fby["Ghost Grotesk"] == nil, "missing families aren't offered")

-- ── replace ──
d.doc.tokens = { ["font-body"] = { type = "string", value = "Ghost Grotesk" }, ["font-alt"] = { type = "string", value = { { value = "ghost grotesk", theme = { mode = "dark" } } } } }
d.doc.children[1].children[2].descendants = { x = { fontFamily = "Ghost Grotesk" } }
local n = TF.replace(d.doc, "Ghost Grotesk", "Inter")
check(n == 5, "replaced in two layers, one override and two token values: " .. n)
check(d.doc.children[1].children[2].fontFamily == "Inter" and d.doc.tokens["font-body"].value == "Inter", "values replaced")
check(#TF.missing(d.doc, d.doc.children) == 0, "nothing missing after replace")

-- ── bundling ──
d.doc.fonts[1].styles[1].bundle = true
local locked = TF.import({ { name = "Locked.ttf", base64 = F.ttf_locked } }).entries[1].style
-- a style opting out of the very file another style uses: that file travels for neither
table.insert(d.doc.fonts, { name = "Shared", styles = { { url = brand.url, key = brand.key, weight = 400, bundle = false } } })
local sf, ss = TF.bundle("d1", d.doc)
local shared_out = true
for _, f in sf do
	shared_out = shared_out and f.key ~= brand.key
end
check(shared_out and #ss == 2 and ss[1].opt_out and ss[2].opt_out and #sf == 1, "a file one style opts out of is not bundled for another style using it (the other file still is)")
table.remove(d.doc.fonts)
table.insert(d.doc.fonts, { name = "Locked", styles = { { url = "font:" .. locked.key, key = locked.key, weight = 400, embedding = "Installable embedding" } } })
table.insert(d.doc.fonts, { name = "Gone", styles = { { url = "fonts/Gone.ttf", weight = 400 } } })
local files, skipped = TF.bundle("d1", d.doc)
check(#files == 2, "two files bundled: " .. #files)
check(files[1].path == "fonts/brand-400.ttf", "a stored font gets a file name: " .. files[1].path)
check(files[2].path == "fonts/LabBrand-Bold.ttf", "a design file keeps its path")
check(#skipped == 2, "restricted and missing styles skipped")
-- the project file with the built writer as built, then the other one
for _, flat in Shape.modes(TF) do
	local m = Shape.label(BUILT_FLAT, flat) .. ": "
	Shape.run(TF, flat, function()
		local data = { children = {} }
		local out, seenp, warns = {}, {}, {}
		local changed = TF.export_design_file(d, data, true, out, seenp, warns)
		check(changed and #out == 2 and out[1].font == files[1].key, m .. "project archive carries the font files")
		check(files[1].base64 == store.get("type_font_files", files[1].key).data and out[1].base64 == files[1].base64, m .. "bundled files carry their own bytes (base64)")
		check(Shape.shape(data.fonts) == Shape.want(flat), m .. "the .the format's fonts are " .. Shape.want(flat) .. ": " .. Shape.shape(data.fonts))
		local pst = Shape.face(data.fonts, d.doc.fonts[1].name, 1)
		check(pst and pst.url == "fonts/brand-400.ttf", m .. "the design file points at fonts/")
		check(pst and pst.raw.key == nil and pst.raw.license == nil and pst.raw.face == nil, m .. "only the format's fields in the design file")
		check(#warns == 2, m .. "warnings for restricted and missing styles")
	end)
end
local data2 = { children = {} }
TF.export_design_file(d, data2, false, {}, {}, {})
check(data2.fonts ~= nil, "a lone design file still lists its fonts")

-- ── HTML ──
local css = TF.font_face_css("d1", d.doc)
check(string.find(css, '@font-face { font-family: "Brand"', 1, true) ~= nil, "@font-face for Brand")
check(string.find(css, "data:font/ttf;base64,", 1, true) ~= nil, "embedded as data: (the export CSP allows it)")
check(string.find(css, '"Locked"', 1, true) == nil, "a restricted font isn't embedded")
check(TF.font_face_css(nil, { children = {} }) == "", "no fonts, no rules")

-- ── project assets ──
local d2 = { did = "d2", doc = { fonts = { { name = "Proj", styles = { { url = "fonts/Proj.ttf", weight = 400 } } } } } }
local nlinked = TF.link_assets(d2, { { url = "fonts/Proj.ttf", data = F.ttf }, { url = "fonts/Other.ttf", data = F.ttf }, { url = "images/x.png", data = "abc" } })
check(nlinked == 1 and TF.document(d2)[1].styles[1].status == "ready", "a project's font file links its style")

print(if failures == 0 then "type_fonts: all passed" else `type_fonts: {failures} failed`)
if failures > 0 then
	error("failures")
end
