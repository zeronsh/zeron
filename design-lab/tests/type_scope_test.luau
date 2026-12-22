--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Font scope (lane 09): two Designs whose "Brand" are different files each
-- draw, measure and export their own; a Design without "Brand" draws neither.
-- Also: the store's move out of the shared table, collections split per
-- face, CSS-like style matching, and lane 03's companion contract for a
-- reopened design file (doc.fonts[].styles[].url under fonts/, base64; ttf otf ttc
-- otc woff; 64 families x 32 styles, 512 names, 10 MB a file, 32 MB in all).
-- p09_typography_test.py runs it beside an assembled copy; no engine.
local Sfnt = require("../engine/type_sfnt")
local Text = require("../engine/text")
local Resolve = require("../engine/resolve")
local Layout = require("../engine/layout")
local Scene = require("../engine/scene")
local Export = require("../engine/export")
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
local function has(s: string, part: string): boolean
	return string.find(s, part, 1, true) ~= nil
end

-- ── the fake host ──
local store = require("./type_fakedb").new()
local loads = {}
local zeron = {
	db = store.db,
	load_font = function(src)
		local faces = Sfnt.faces(Sfnt.unb64(src.base64))
		assert(faces, "not a font")
		table.insert(loads, faces[1].family)
		return { faces[1].family }
	end,
}
Text.use(function(s, o)
	-- (each family measures differently, so a wrong face shows in widths)
	local k = if string.sub(o.font or "", 1, 3) == "zlf" then 0.6 else 0.5
	return utf8.len(s) * (o.size or 14) * k, o.line_height or 16
end)
local function fnv(s: string): string
	local h = 2166136261
	-- (every byte of the first 256 KB, then a sample: tables and fsType sit early)
	local i = 1
	while i <= #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = (h * 16777619) % 4294967296
		i += if i < 262144 then 1 else 61
	end
	return string.format("p1-%08x%x", h, #s)
end
local webfonts = { loaded_keys = {} }
TF.init(zeron, { hash = fnv, webfonts = webfonts })

-- ── an earlier build's row: its own name, in the shared table ──
local ttf = Sfnt.unb64(F.ttf)
local legacy_key = "doc-legacy01"
store.db.exec("INSERT INTO fonts (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { legacy_key, F.ttf_family, 400, 0, F.ttf, 1.3, 0 })
TF.schema()
check(store.get("fonts", legacy_key) == nil, "an old face leaves the shared table (webfonts loads every row there)")
check(store.get("type_font_files", legacy_key) ~= nil and store.get("fonts", TF.scoped_key(legacy_key)) ~= nil, "it keeps its bytes and gets a scoped copy")

-- ── two files that both call themselves "Brand" ──
local brand_tt = assert(Sfnt.renamed(ttf, "Brand", "Regular"))
local ra = TF.import({ { name = "Brand.ttf", base64 = Sfnt.b64(brand_tt) } })
local rb = TF.import({ { name = "Brand.otf", base64 = F.otf_brand } })
local ka, kb = ra.entries[1].style.key, rb.entries[1].style.key
check(ra.entries[1].family == "Brand" and rb.entries[1].family == "Brand", "both files name their family Brand")
check(ka ~= kb and TF.scoped_name(ka) ~= TF.scoped_name(kb), "different bytes, different keys and scoped families")
check(table.find(loads, TF.scoped_name(ka)) and table.find(loads, TF.scoped_name(kb)) and not table.find(loads, "Brand"), "the engine loads the two copies, never a global Brand")
local _, gfell = Text.family("Brand")
check(gfell, "Brand by itself is unknown (no Design leaks its face)")
local cff = Sfnt.faces(Sfnt.unb64(store.get("fonts", TF.scoped_key(kb)).data))
check(cff and cff[1].cff and cff[1].family == TF.scoped_name(kb), "a CFF face is renamed as well")

local function doc_with(key: string?, extra: any?): any
	local doc = { children = { { id = "f", type = "frame", x = 0, y = 0, width = 400, height = 200, children = {
		{ id = "t", type = "text", content = "Brand words", fontFamily = "Brand", fontSize = 20 },
	} } } }
	if key then
		doc.fonts = { { name = "Brand", styles = { { url = "font:" .. key, key = key, weight = 400, italic = false } } } }
	end
	for k, v in extra or {} do
		doc[k] = v
	end
	return doc
end
local docA, docB, docC = doc_with(ka), doc_with(kb), doc_with(nil)

TF.install(Text, Resolve)
local function text_node(doc: any): any
	local roots = Resolve.new(doc):roots(doc)
	Layout.run(roots)
	return roots[1].children[1], roots[1]
end
local function scene_text(doc: any): any
	local _, root = text_node(doc)
	for _, it in Scene.items(root, { images = {}, screens = {} }) do
		if it.text then
			return it.text
		end
	end
	return nil
end
local nA, nB, nC = text_node(docA), text_node(docB), text_node(docC)
check(Text.style(nA).font == TF.scoped_name(ka), "Design A measures Brand in A's face")
check(Text.style(nB).font == TF.scoped_name(kb), "Design B measures Brand in B's face")
local sc = Text.style(nC)
check(sc.font == "Geist" and sc.fell, "a Design without Brand in its fonts falls back, as before")
local tA, tB = scene_text(docA), scene_text(docB)
check(tA and tA.font == TF.scoped_name(ka) and tB and tB.font == TF.scoped_name(kb), "canvas and Play items (Scene.items) carry each Design's own face")
check(nA.__fontscope ~= nil and type(nA.__fontscope) == "string" and nC.__fontscope == nil, "resolved text names its scope by a short id")
-- B changing its fonts leaves A alone
docB.fonts = { { name = "Brand", styles = { { url = "font:" .. ka, key = ka, weight = 400 } } } }
check(Text.style(text_node(docB)).font == TF.scoped_name(ka) and Text.style(text_node(docA)).font == TF.scoped_name(ka), "a Design's fonts change only its own text")
docB = doc_with(kb)

-- ── the same relative url, located per Design ──
local p1 = { did = "p1", doc = { children = docA.children, fonts = { { name = "Brand", styles = { { url = "fonts/brand.ttf", weight = 400 } } } } } }
local p2 = { did = "p2", doc = { children = docB.children, fonts = { { name = "Brand", styles = { { url = "fonts/brand.ttf", weight = 400 } } } } } }
TF.bind(p1)
TF.bind(p2)
TF.link("p1", "fonts/brand.ttf", ka)
TF.link("p2", "fonts/brand.ttf", kb)
check(Text.style(text_node(p1.doc)).font == TF.scoped_name(ka) and Text.style(text_node(p2.doc)).font == TF.scoped_name(kb), "fonts/brand.ttf resolves per Design")
check(TF.move_links("p2", "p3") == 1 and TF.links("p3")["fonts/brand.ttf"] == kb, "a reload's links move to the Design reloaded")
TF.forget("p3")
check(next(TF.links("p3")) == nil, "a deleted Design's links are forgotten")

-- ── which style draws: CSS-like ──
local duo = { { font = "w400", weight = 400, italic = false }, { font = "w700", weight = 700, italic = false }, { font = "i400", weight = 400, italic = true } }
local map = { duo = duo }
check(TF.pick(map, "Duo", 400, false).font == "w400" and TF.pick(map, "Duo", 700, false).font == "w700", "exact weights")
check(TF.pick(map, "Duo", 600, false).font == "w700" and TF.pick(map, "Duo", 300, false).font == "w400", "past 500 heavier first, under 400 lighter first")
check(TF.pick(map, "Duo", 450, false).font == "w400", "450: nothing between 450 and 500, then lighter")
check(TF.pick(map, "Duo", 700, true).font == "i400" and TF.pick({ x = { duo[2] } }, "X", 400, true).font == "w700", "italic preferred, upright when none")
check(TF.pick({ v = { { font = "vf", weight = 400, lo = 100, hi = 900 }, { font = "w700", weight = 700 } } }, "V", 650, false).font == "vf", "a variable range holding the weight wins")

-- ── HTML: the Design's family name and its own bytes ──
local hA = Export.html(docA, nil, {})
local hB = Export.html(docB, nil, {})
local hP = Export.html(docA, nil, { prototype = true })
local rowA, rowB = store.get("type_font_files", ka), store.get("type_font_files", kb)
check(has(hA, '"Brand"') and not has(hA, "zlf"), "export names Brand, never the scoped family")
check(has(hA, rowA.data) and not has(hA, rowB.data), "A's page embeds A's bytes only")
check(has(hB, rowB.data) and not has(hB, rowA.data), "B's page embeds B's bytes only")
check(has(hP, rowA.data) and not has(hP, "zlf"), "the prototype page too")
local hC = Export.html(docC, nil, {})
check(not has(hC, "@font-face") and not has(hC, "zlf"), "a Design without custom fonts embeds none")

-- ── inspector: usage, missing, the picker ──
local dA = { did = "dA", doc = docA }
local function by_id(u: { any }): any
	local out = {}
	for _, x in u do
		out[x.id] = x
	end
	return out
end
local roots = Resolve.new(docA):roots(docA)
local uA = by_id(TF.usage(docA, roots))
check(uA.t.source == "document" and not uA.t.fell and uA.t.drawn == "Brand", "inspector: Brand is this Design's font, drawn")
local uC = by_id(TF.usage(docC, Resolve.new(docC):roots(docC)))
check(uC.t.fell and #TF.missing(docC, Resolve.new(docC):roots(docC)) == 1, "inspector: Brand is missing where the Design lacks it")
local scoped_listed = false
for _, f in TF.families(docA) do
	scoped_listed = scoped_listed or string.sub(f.family, 1, 3) == "zlf"
end
check(not scoped_listed, "the picker never offers a scoped family")
check(TF.document(dA)[1].styles[1].status == "ready", "the Custom fonts dialog shows A's style ready")
local g = TF.get(ka)
check(g and g.base64 == rowA.data and TF.get(TF.scoped_key(ka)) == nil, "font_get serves a face's own bytes (project archives)")

-- ── collections: one face each ──
local rc = TF.import({ { name = "Brand.otc", base64 = F.otc_brand } })
check(#rc.entries == 2 and rc.entries[1].style.key ~= rc.entries[2].style.key, "an .otc imports as two faces with keys of their own")
local c1 = Sfnt.unb64(store.get("type_font_files", rc.entries[2].style.key).data)
check(Sfnt.kind(c1) == "sfnt" and Sfnt.faces(c1)[1].weight == 700, "each stored face is a plain font: " .. tostring(Sfnt.kind(c1)))
local rt = TF.import({ { name = "Mono.ttc", base64 = F.ttc } })
check(#rt.entries == 2 and Sfnt.kind(Sfnt.unb64(store.get("type_font_files", rt.entries[1].style.key).data)) == "sfnt", "a .ttc too")

-- ── lane 03's companions of a reopened design file ──
local doc3 = { children = {}, fonts = {
	{ name = "Tee", styles = { { url = "fonts/tee.ttf", weight = 400 } } },
	{ name = "Oh", styles = { { url = "./fonts/oh.otf", weight = 400 } } },
	{ name = "Col", styles = { { url = "fonts/col.ttc", weight = 400 }, { url = "fonts/col.otc", weight = 700 } } },
	{ name = "Web", styles = { { url = "fonts/web.woff", weight = 400 } } },
	{ name = "Two", styles = { { url = "fonts/two.woff2", weight = 400 } } },
	{ name = "Junk", styles = { { url = "fonts/junk.ttf", weight = 400 } } },
	{ name = "Gone", styles = { { url = "fonts/gone.ttf", weight = 400 } } },
} }
local d3 = { did = "d3", doc = doc3 }
local n3 = TF.link_assets(d3, {
	{ url = "fonts/tee.ttf", data = F.ttf },
	{ url = "./fonts/oh.otf", data = F.otf_brand },
	{ url = "fonts/col.ttc", data = F.ttc },
	{ url = "fonts/col.otc", data = F.otc_brand },
	{ url = "fonts/web.woff", data = F.woff },
	{ url = "fonts/two.woff2", data = Sfnt.b64("wOF2" .. string.rep("\0", 60)) },
	{ url = "fonts/junk.ttf", data = Sfnt.b64("not a font") },
	{ url = "images/x.png", data = "iVBORw0KGgo=" },
	{ url = "fonts/stranger.ttf", data = F.ttf },
})
check(n3 == 5, "ttf, otf (url as written, ./ kept), ttc, otc and woff link: " .. n3)
local st3 = {}
for _, fam in TF.document(d3) do
	st3[fam.name] = fam.styles
end
check(st3.Tee[1].status == "ready" and st3.Oh[1].status == "ready" and st3.Col[1].status == "ready" and st3.Col[2].status == "ready" and st3.Web[1].status == "ready", "linked styles are ready")
check(st3.Two[1].status == "missing" and st3.Junk[1].status == "missing" and st3.Gone[1].status == "missing", "WOFF2, an unreadable file and an absent one stay missing (Locate in the dialog)")
check(TF.links("d3")["fonts/stranger.ttf"] == nil, "a file the doc doesn't list isn't linked")
doc3.children = { { id = "f", type = "frame", width = 300, height = 100, children = {
	{ id = "a", type = "text", content = "x", fontFamily = "Oh" },
	{ id = "b", type = "text", content = "x", fontFamily = "Gone" },
} } }
TF.bind(d3)
local m3 = TF.missing(doc3, Resolve.new(doc3):roots(doc3))
check(#m3 == 1 and m3[1].family == "Gone", "the missing list names Gone, not the located Oh")
check(Text.style(text_node(doc3)).font == TF.scoped_name(TF.links("d3")["./fonts/oh.otf"]), "a located .otf draws in its own face")

-- ── embedding: the stored file decides, never the doc ──
local function reopen(did: string, url: string, data: string, extra: any?): (any, string?)
	local st = { url = url, weight = 400 }
	for k, v in extra or {} do
		st[k] = v
	end
	local d = { did = did, doc = { children = { { id = "f", type = "frame", width = 300, height = 100, children = {
		{ id = "t", type = "text", content = "Locked", fontFamily = "Locked", fontSize = 20 },
	} } }, fonts = { { name = "Locked", styles = { st } } } } }
	TF.link_assets(d, { { url = url, data = data } })
	TF.bind(d)
	return d, TF.links(did)[url]
end
local function bundled(d: any): ({ any }, { any })
	return TF.bundle(d.did, d.doc)
end
local function saved(d: any): (any, { any }, { string })
	local data, files, warnings = {}, {}, {}
	TF.export_design_file(d, data, true, files, {}, warnings)
	return data, files, warnings
end
local lk_doc, lk = reopen("lock1", "fonts/Locked.ttf", F.ttf_locked)
local lfiles, lskip = bundled(lk_doc)
check(lk ~= nil and TF.document(lk_doc)[1].styles[1].status == "ready", "reopened: a restricted file is located and ready")
check(Text.style(text_node(lk_doc.doc)).font == TF.scoped_name(lk), "it still draws on the canvas (local display kept)")
check(#lfiles == 0 and #lskip == 1 and lskip[1].why ~= "missing" and lskip[1].family == "Locked", "bundle leaves it out as not embeddable: " .. tostring(lskip[1] and lskip[1].why))
for _, flat in Shape.modes(TF) do
	local m = Shape.label(BUILT_FLAT, flat) .. ": "
	Shape.run(TF, flat, function()
		local ldata, lwritten, lwarn = saved(lk_doc)
		local lf = Shape.face(ldata.fonts, "Locked", 1)
		check(#lwritten == 0 and Shape.shape(ldata.fonts) == Shape.want(flat) and lf and lf.url == "fonts/Locked.ttf", m .. "the saved copy keeps fonts/Locked.ttf and writes no bytes")
		check(#lwarn == 1 and has(lwarn[1], "restricts embedding"), m .. "and says why: " .. tostring(lwarn[1]))
	end)
end
local lrow = store.get("type_font_files", lk).data
check(not has(Export.html(lk_doc.doc, nil, { did = "lock1" }), lrow) and TF.font_face_css("lock1", lk_doc.doc) == "", "HTML embeds no restricted bytes")
local ldlg = TF.document(lk_doc)[1].styles[1]
check(ldlg.project == false and ldlg.view == false and ldlg.bundle == nil and type(ldlg.embedding) == "string", "the dialog shows the file's restriction, apart from the doc's own bundle: " .. tostring(ldlg.embedding))

-- a design file that claims otherwise changes nothing
local forged = reopen("lock2", "fonts/Locked.ttf", F.ttf_locked, { bundle = true, embedding = "Installable embedding", key = lk })
local ff, fs = bundled(forged)
check(#ff == 0 and #fs == 1 and fs[1].why ~= "Installable embedding", "bundle = true and a made-up embedding don't override it")
check(TF.font_face_css("lock2", forged.doc) == "" and #select(2, saved(forged)) == 0, "nor reach HTML or the saved copy")
local fd = TF.document(forged)[1].styles[1]
check(fd.project == false and fd.embedding ~= "Installable embedding", "nor the dialog")
local cff_lock = reopen("lock3", "fonts/Locked.otf", F.otf_locked)
check(#bundled(cff_lock) == 0, "a restricted CFF face too")

-- permissive controls: fsType 0 (installable, no metadata in the doc), editable
local open_doc, ok_key = reopen("open1", "fonts/Open.ttf", F.ttf_open)
local of = bundled(open_doc)
check(#of == 1 and of[1].base64 == store.get("type_font_files", ok_key).data and of[1].path == "fonts/Open.ttf", "an installable file is bundled whole")
check(#select(2, saved(open_doc)) == 1 and has(TF.font_face_css("open1", open_doc.doc), store.get("type_font_files", ok_key).data), "written to the copy and embedded in HTML")
check(#bundled((reopen("edit1", "fonts/Edit.ttf", F.ttf_editable))) == 1, "editable embedding is bundled")
-- preview and print (fsType 4): read-only HTML yes, an editable copy no
local pv_doc, pv = reopen("prev1", "fonts/Preview.ttf", F.ttf_preview)
local pf, ps = bundled(pv_doc)
check(#pf == 0 and #ps == 1 and has(ps[1].why, "Preview"), "preview-only: not bundled with the editable copy: " .. tostring(ps[1] and ps[1].why))
check(#select(2, saved(pv_doc)) == 0, "nor written to a project archive")
local pvdata = store.get("type_font_files", pv).data
check(not has(TF.font_face_css("prev1", pv_doc.doc), pvdata), "nor in HTML whose destination isn't known to be read-only (Code, handoff, a saved page)")
check(has(TF.font_face_css("prev1", pv_doc.doc, { use = "view" }), pvdata), "only where the caller says the page is opened read-only")
check(not has(Export.html(pv_doc.doc, nil, { did = "prev1" }), pvdata) and not has(Export.html(pv_doc.doc, nil, { did = "prev1", prototype = true }), pvdata), "Export.html: neither a page nor a prototype embeds it by default")
check(has(Export.html(pv_doc.doc, nil, { did = "prev1", font_use = "view" }), pvdata), "Export.html with font_use = view does")
local pick = TF.import({ { name = "Preview.ttf", base64 = F.ttf_preview } }).entries[1].style
check(pick.bundle == nil and pick.project == false and pick.view == true, "an import reports the file's permission apart from the doc's opt-out")
local saved_fonts = TF.normalise("prev2", { { name = "Preview", styles = { pick } } })
check(saved_fonts and (saved_fonts[1].styles[1].bundle == nil and saved_fonts[1].styles[1].project == nil and saved_fonts[1].styles[1].embedding == nil), "saving keeps no file flags in doc.fonts")
local pdoc = { children = {}, fonts = { { name = "Preview", styles = { { url = pick.url, key = pick.key, weight = 400 } } } } }
check(#TF.bundle("prev2", pdoc) == 0, "and the copy still leaves it out")
local mine = reopen("open2", "fonts/Open.ttf", F.ttf_open, { bundle = false })
local mf, ms = bundled(mine)
check(#mf == 0 and ms[1].opt_out and has(ms[1].why, "opts out"), "a doc may restrict a permissive file further")
check(TF.font_face_css("open2", mine.doc, { use = "view" }) == "", "and its opt-out vetoes HTML too, even for viewing")
for _, flat in Shape.modes(TF) do
	local m = Shape.label(BUILT_FLAT, flat) .. ": "
	Shape.run(TF, flat, function()
		local mdata, _, mwarn = saved(mine)
		check(#mwarn == 1 and has(mwarn[1], "opts out"), m .. "with its own warning, not a licence one: " .. tostring(mwarn[1]))
		check(mdata.zeron and mdata.zeron.typeFontOptOut and mdata.zeron.typeFontOptOut[1].url == "fonts/Open.ttf", m .. "the saved design file keeps the opt-out under zeron, by its written url")
		local mf = Shape.face(mdata.fonts, "Locked", 1)
		check(Shape.shape(mdata.fonts) == Shape.want(flat) and mf and mf.raw.bundle == nil, m .. "with the format's style untouched")
	end)
end
local odata = saved(open_doc)
check(odata.zeron == nil, "a document without one gets no zeron block")

-- OS/2 edge cases, parsed from real files
local function face_of(b64: string): any
	return Sfnt.faces(Sfnt.unb64(b64) :: string)[1]
end
local v4, v1, rv = face_of(F.os2_v4_mixed), face_of(F.os2_v1_mixed), face_of(F.os2_v4_reserved)
check(v4.os2_version == 4 and v4.bundle == false and v4.view == true, "v4 with editable|preview: preview-only (malformed, strictest): " .. v4.embedding)
check(v1.os2_version == 1 and v1.bundle == false and v1.view == true, "v1 with preview|restricted: preview (least restrictive)")
check(rv.bundle == false and rv.view == false, "v4 with reserved bit 0: refused")
local na, sh = face_of(F.os2_absent), face_of(F.os2_short)
check(na and na.bundle == false and na.view == false and na.fs_type == nil, "no OS/2 table: parsed, drawn, never exported")
check(sh and sh.bundle == false and sh.view == false, "an OS/2 table too short for fsType: the same")
local na_doc, na_key = reopen("os2a", "fonts/NoTable.ttf", F.os2_absent)
check(na_key and TF.document(na_doc)[1].styles[1].status == "ready" and #bundled(na_doc) == 0 and TF.font_face_css("os2a", na_doc.doc, { use = "view" }) == "", "a reopened file without OS/2 is located and drawn but neither bundled nor embedded")
local trunc = Sfnt.unb64(F.ttf_locked) :: string
trunc = string.sub(trunc, 1, #trunc // 2)
check(Sfnt.faces(trunc) == nil and #TF.import({ { name = "Cut.ttf", base64 = Sfnt.b64(trunc) } }).entries == 0, "a truncated file is refused at import")

-- the scoped copy of a restricted original keeps its fsType and stays local
local scopy = Sfnt.unb64(store.get("fonts", TF.scoped_key(lk)).data) :: string
local sface = Sfnt.faces(scopy)[1]
check(sface.family == TF.scoped_name(lk) and sface.fs_type == 2 and sface.bundle == false, "the renamed copy still says restricted (fsType 2)")
check(TF.get(lk) == nil and TF.get(TF.scoped_key(lk)) == nil, "font_get serves neither the restricted original nor its copy")
local everything = Export.html(lk_doc.doc, nil, { did = "lock1", font_use = "view" }) .. Export.html(lk_doc.doc, nil, { did = "lock1", prototype = true })
local copy_b64 = store.get("fonts", TF.scoped_key(lk)).data
check(not has(everything, copy_b64) and not has(everything, lrow) and not has(everything, TF.scoped_name(lk)), "no HTML carries the copy, the original or the copy's name")
local _, files_all = saved(lk_doc)
for _, f in files_all do
	check(f.base64 ~= copy_b64 and f.base64 ~= lrow, "no saved file carries them")
end
check(#files_all == 0, "the saved copy lists no font file for it")

-- relinking the same url to other bytes: the decision follows the file
TF.link("open1", "fonts/Open.ttf", lk)
check(#bundled(open_doc) == 0, "relinked to restricted bytes: left out")
TF.link("open1", "fonts/Open.ttf", ok_key)
check(#bundled(open_doc) == 1, "relinked back: bundled again")
TF.link_assets(open_doc, { { url = "fonts/Open.ttf", data = F.ttf_locked } })
check(TF.links("open1")["fonts/Open.ttf"] == lk and #bundled(open_doc) == 0, "a reopen whose fonts/Open.ttf changed to a restricted file: left out")

-- mixed collection: each face decides for itself
local mx = TF.import({ { name = "Mixed.otc", base64 = F.otc_mixed } })
local m1, m2 = mx.entries[1].style.key, mx.entries[2].style.key
check(#mx.entries == 2 and select(2, TF.embeddable(m1)) and not select(2, TF.embeddable(m2)), "mixed .otc: the installable face passes, the restricted one doesn't")
local mdoc = { did = "mix1", doc = { children = {}, fonts = { { name = "Mixed", styles = {
	{ url = "fonts/Mixed.otc", weight = 400 }, { url = "fonts/Mixed-Bold.otc", weight = 700 },
} } } } }
TF.link("mix1", "fonts/Mixed.otc", m1)
TF.link("mix1", "fonts/Mixed-Bold.otc", m2)
local mxf, mxs = TF.bundle("mix1", mdoc.doc)
check(#mxf == 1 and mxf[1].key == m1 and #mxs == 1 and mxs[1].weight == 700, "bundle writes face 0 and leaves face 1 out")
store.db.exec("INSERT INTO type_font_files (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { "doc-rawmixed", "Mixed", 400, 0, F.otc_mixed, 1.2, 0 })
store.db.exec("INSERT INTO type_font_files (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { "doc-junk", "Junk", 400, 0, Sfnt.b64("not a font at all"), 1.2, 0 })
check(not select(2, TF.embeddable("doc-rawmixed")), "a stored file still a collection passes only if every face does")
check(not select(2, TF.embeddable("doc-junk")) and not select(2, TF.embeddable("doc-nothing")), "unreadable or absent bytes never pass")

-- (068/069) a variable face declared as the reference editor writes it: weight pair and wght axis
if F.var then
	local DesignFile = require("../engine/design_file")
	local vdoc = DesignFile.fromDesignFile({ version = "2.26", fonts = {
		{ name = "Vary", url = "fonts/Vary-VF.ttf", weight = { 100, 900 }, axes = { { tag = "wght", start = 100, ["end"] = 900 } } },
		{ name = "Vary", url = "fonts/Vary-Bold.ttf", weight = 700 },
	}, children = { { type = "page", id = "p", children = {
		{ type = "text", id = "v", content = "Vary", fontFamily = "Vary", fontWeight = "650" },
	} } } })
	local vd = { did = "vary1", doc = vdoc }
	TF.link_assets(vd, { { url = "fonts/Vary-VF.ttf", data = F.var }, { url = "fonts/Vary-Bold.ttf", data = F.ttf_editable } })
	TF.bind(vd)
	local vk = TF.links("vary1")["fonts/Vary-VF.ttf"]
	local function first_text(doc: any): any
		local roots = Resolve.new(doc):roots(doc)
		Layout.run(roots)
		local found = nil
		local function walk(n: any)
			if found or type(n) ~= "table" then
				return
			end
			if n.type == "text" then
				found = n
				return
			end
			for _, c in n.children or {} do
				walk(c)
			end
		end
		for _, r in roots do
			walk(r)
		end
		return found
	end
	local t650 = first_text(vdoc)
	check(vk and t650 and Text.style(t650).font == TF.scoped_name(vk), "weight \"650\" draws in the variable face whose range holds it, not the 700 file")
	vdoc.children[1].fontWeight = "bold"
	local tb = first_text(vdoc)
	check(tb and Text.style(tb).font == TF.scoped_name(vk), "bold (700) is inside the range too: the variable face wins (score 0)")
end
-- HTML embeds the face that "bold" draws (the reference editor writes weights as strings)
do
	local duo_doc = { children = { { id = "f", type = "frame", width = 300, height = 100, children = {
		{ id = "b", type = "text", content = "Bold", fontFamily = "Duo", fontWeight = "bold" },
	} } }, fonts = { { name = "Duo", styles = { { url = "fonts/Duo-Regular.ttf", weight = 400 }, { url = "fonts/Duo-Bold.ttf", weight = 700 } } } } }
	local dd = { did = "duo1", doc = duo_doc }
	TF.link_assets(dd, { { url = "fonts/Duo-Regular.ttf", data = F.ttf_open }, { url = "fonts/Duo-Bold.ttf", data = F.ttf_editable } })
	TF.bind(dd)
	local css = TF.font_face_css("duo1", duo_doc)
	local regular, bold = store.get("type_font_files", TF.links("duo1")["fonts/Duo-Regular.ttf"]).data, store.get("type_font_files", TF.links("duo1")["fonts/Duo-Bold.ttf"]).data
	check(has(css, bold) and not has(css, regular), "fontWeight \"bold\": the 700 face is embedded, the unused 400 one isn't")
end

-- (069) a variable face the document opts out of, saved in the format's flat form
-- (weight [100, 900], read back as 100) and reopened twice, through both
-- writers: engine/design_file's converter and export_design_file (the project file)
do
	local DesignFile = require("../engine/design_file")
	local function deep(v: any): any
		if type(v) ~= "table" then
			return v
		end
		local o = {}
		for k, x in v do
			o[k] = deep(x)
		end
		return o
	end
	local function vdoc(opt: boolean): any
		return { children = { { id = "f", type = "frame", width = 300, height = 100, children = {
			{ id = "v", type = "text", content = "Var", fontFamily = "Vopt", fontWeight = 400 },
		} } }, fonts = { { name = "Vopt", styles = {
			{ url = "fonts/Vopt-VF.ttf", weight = 400, axes = { { tag = "wght", start = 100, ["end"] = 900 } }, bundle = if opt then false else nil },
		} } } }
	end
	local function write(d: any, via: string): any
		TF.FLAT_FONTS = true
		local data
		if via == SavedNames.KEY then
			data = DesignFile.toDesignFile(d.doc)
		else
			data = DesignFile.toDesignFile(d.doc, { vuMeta = false })
			TF.export_design_file(d, data, true, {}, {}, {})
		end
		TF.FLAT_FONTS = BUILT_FLAT
		return deep(data)
	end
	for _, via in { SavedNames.KEY, "file" } do
		for _, opt in { true, false } do
			local d = { did = `vopt-{via}-{opt}-0`, doc = vdoc(opt) }
			TF.link_assets(d, { { url = "fonts/Vopt-VF.ttf", data = F.ttf_open } })
			TF.bind(d)
			for round = 1, 2 do
				local data = write(d, via)
				local flat_ok = type(data.fonts) == "table" and data.fonts[1].styles == nil and type(data.fonts[1].weight) == "table"
				local design = DesignFile.fromDesignFile(data)
				d = { did = `vopt-{via}-{opt}-{round}`, doc = design }
				TF.link_assets(d, { { url = "fonts/Vopt-VF.ttf", data = F.ttf_open } })
				TF.bind(d)
				local key = TF.links(d.did)["fonts/Vopt-VF.ttf"]
				local bytes = key and store.get("type_font_files", key).data
				local files, skipped = TF.bundle(d.did, d.doc)
				local written = {}
				TF.export_design_file(d, DesignFile.toDesignFile(d.doc, { vuMeta = false }), true, written, {}, {})
				local css = TF.font_face_css(d.did, d.doc, { use = "view" })
				local label = `{via} writer, flat, reopened {round}x`
				if opt then
					check(flat_ok and bytes and #files == 0 and skipped[1] and skipped[1].opt_out and #written == 0 and not has(css, bytes), `{label}: the opted-out variable face carries no bytes (files {#files}, written {#written}, weight read {d.doc.fonts[1].styles[1].weight})`)
				else
					check(flat_ok and bytes and #files == 1 and files[1].base64 == bytes and #written == 1 and has(css, bytes), `{label}: control, the same face without an opt-out is bundled`)
				end
			end
		end
	end
end

-- (069) font file names in saved copies: a standalone design file keeps the urls its
-- styles were written with (spaces, Unicode, parentheses, ./) when the native
-- reader would open them; a ZIP or loose copy with its files points every url
-- at the file holding that face, never at another face's bytes
do
	local DesignFile = require("../engine/design_file")
	local function deep(v: any): any
		if type(v) ~= "table" then
			return v
		end
		local o = {}
		for k, x in v do
			o[k] = deep(x)
		end
		return o
	end
	local function styles_of(data: any): { any }
		local out = {}
		for _, f in data.fonts or {} do
			if f.styles then
				for _, st in f.styles do
					table.insert(out, { name = f.name, url = st.url, weight = st.weight, italic = st.italic })
				end
			else
				local w = f.weight -- the format's flat form: a wght pair reads as its first value, italic as style
				table.insert(out, { name = f.name, url = f.url, weight = if type(w) == "table" then w[1] else w, italic = f.style == "italic" })
			end
		end
		return out
	end
	local function url_of(data: any, fam: string, i: number): string? -- either written form
		local f = Shape.face(data.fonts, fam, i)
		return f and f.url
	end
	-- 03's loose copy with its files (file_prepare, assets = true): bundle paths
	-- beside the copy, the copy's urls and opt-outs moved to them
	local function loose(d: any, data: any): ({ [string]: string }, any)
		local files, rewrite = {}, {}
		for _, f in TF.bundle(d.did, d.doc) do
			if files[f.path] == nil then
				files[f.path] = f.base64
				rewrite[f.url] = f.path
			end
		end
		for _, f in data.fonts or {} do
			for _, st in f.styles or { f } do
				st.url = rewrite[st.url] or st.url
			end
		end
		for _, e in (data.zeron and data.zeron.typeFontOptOut) or {} do
			e.url = rewrite[e.url] or e.url
		end
		return files, data
	end
	local function zip(d: any, flat: boolean?): ({ [string]: string }, any, { string })
		local data, list, warns = DesignFile.toDesignFile(d.doc), {}, {}
		TF.FLAT_FONTS = flat == true
		TF.export_design_file(d, data, true, list, {}, warns)
		TF.FLAT_FONTS = BUILT_FLAT
		local files = {}
		for _, f in list do
			files[f.name] = f.base64
		end
		return files, deep(data), warns
	end
	local function standalone(d: any): (any, number)
		local data, list = DesignFile.toDesignFile(d.doc), {}
		TF.export_design_file(d, data, false, list, {}, {})
		return deep(data), #list
	end
	-- every url a copy writes for a face it carries names the file holding that face
	local function consistent(files: { [string]: string }, data: any, want: { [string]: string? }): (boolean, string)
		local lower = {}
		for p in files do
			if lower[string.lower(p)] then
				return false, "two files differ only in case: " .. p
			end
			lower[string.lower(p)] = true
		end
		for _, st in styles_of(data) do
			local id = `{st.name}/{st.weight or 400}{if st.italic then "i" else ""}`
			local expect = want[id]
			if expect == nil and files[st.url] ~= nil then
				return false, `{id} (not carried) points at a written file {st.url}`
			end
			if expect ~= nil and files[st.url] ~= expect then
				return false, `{id} points at {st.url}, which holds {if files[st.url] then "another face" else "nothing"}`
			end
		end
		return true, ""
	end

	-- A: names the old writer turned into generated ones
	local A = { did = "names1", doc = { children = { { id = "f", type = "frame", width = 300, height = 100, children = {
		{ id = "a", type = "text", content = "A", fontFamily = "My Synth", fontWeight = 400 },
	} } }, fonts = { { name = "My Synth", styles = {
		{ url = "fonts/My Synth (v2).ttf", weight = 400 }, -- spaces, parentheses
		{ url = "fonts/Ünï Sans ✓.otf", weight = 700 }, -- Unicode
		{ url = "fonts/My Synth (v2).ttf", weight = 500, italic = true }, -- the same file, another style
		{ url = "./fonts/dot slash.ttf", weight = 300 }, -- ./ as written
		{ url = "fonts/my-synth-400.ttf", weight = 800 }, -- a plain name the generated one for 400 would take
		{ url = "fonts/Gone (old).ttf", weight = 900 }, -- missing
		{ url = "fonts/Twin (copy).ttf", weight = 600 }, -- the same bytes as 400 under another url
	} } } } }
	TF.link_assets(A, {
		{ url = "fonts/My Synth (v2).ttf", data = F.ttf_open }, { url = "fonts/Ünï Sans ✓.otf", data = F.otf_brand },
		{ url = "./fonts/dot slash.ttf", data = F.ttf_editable }, { url = "fonts/my-synth-400.ttf", data = F.otf_brand_bold },
		{ url = "fonts/Twin (copy).ttf", data = F.ttf_open },
	})
	TF.bind(A)
	local la = TF.links("names1")
	local function bytes(url: string): string
		return store.get("type_font_files", la[url]).data
	end
	local k5 = la["fonts/my-synth-400.ttf"]
	table.insert(A.doc.fonts[1].styles, { url = "font:" .. k5, key = k5, weight = 850 }) -- the Lab's store url for that same file
	local wantA = {
		["My Synth/400"] = bytes("fonts/My Synth (v2).ttf"), ["My Synth/700"] = bytes("fonts/Ünï Sans ✓.otf"),
		["My Synth/500i"] = bytes("fonts/My Synth (v2).ttf"), ["My Synth/300"] = bytes("./fonts/dot slash.ttf"),
		["My Synth/800"] = bytes("fonts/my-synth-400.ttf"), ["My Synth/850"] = bytes("fonts/my-synth-400.ttf"),
		["My Synth/600"] = bytes("fonts/Twin (copy).ttf"),
	}
	check(#TF.bundle("names1", A.doc) == 7, "(the four faces are embeddable: the seven styles holding them are carried)")
	for _, flat in Shape.modes(TF) do
		local m = Shape.label(BUILT_FLAT, flat) .. ": "
		Shape.run(TF, flat, function()
			local sa, nfiles = standalone(A)
			local kept = Shape.shape(sa.fonts) == Shape.want(flat)
			for i, want in { "fonts/My Synth (v2).ttf", "fonts/Ünï Sans ✓.otf", "fonts/My Synth (v2).ttf", "./fonts/dot slash.ttf", "fonts/my-synth-400.ttf", "fonts/Gone (old).ttf", "fonts/Twin (copy).ttf" } do
				kept = kept and url_of(sa, "My Synth", i) == want
			end
			check(kept and nfiles == 0, m .. `a standalone {SavedNames.EXT} keeps the urls as written: spaces, Unicode, parentheses, ./ ({url_of(sa, "My Synth", 1)}, {url_of(sa, "My Synth", 2)}, {url_of(sa, "My Synth", 4)})`)
			check(url_of(sa, "My Synth", 8) == "fonts/my-synth-400.ttf", m .. `a store url (font:) points at the file beside it that holds the same face ({url_of(sa, "My Synth", 8)})`)
		end)
	end
	for _, flat in { false, true } do
		local files, zdata = zip(A, flat)
		local n = 0
		for _ in files do
			n += 1
		end
		local ok, why = consistent(files, DesignFile.fromDesignFile(deep(zdata)), wantA)
		check(ok and n == 5, `{if flat then "flat" else "grouped"} ZIP: one file per written url (a store url shares its face's), every url names its own face's file ({n} files) {why}`)
		-- reopened from the ZIP: each style links its own face again
		local back = { did = `names-zip-{flat}`, doc = DesignFile.fromDesignFile(deep(zdata)) }
		local assets = {}
		for p, b in files do
			table.insert(assets, { url = p, data = b })
		end
		TF.link_assets(back, assets)
		local lb, same = TF.links(back.did), true
		for _, st in styles_of(back.doc) do
			local id = `{st.name}/{st.weight or 400}{if st.italic then "i" else ""}`
			local k = lb[st.url]
			if wantA[id] and not (k and store.get("type_font_files", k).data == wantA[id]) then
				same = false
			end
		end
		check(same, `{if flat then "flat" else "grouped"} ZIP reopened: every style links its own face (the flat form's 500 italic and 850 included)`)
	end
	for _, flat in Shape.modes(TF) do
		local m = Shape.label(BUILT_FLAT, flat) .. ": "
		Shape.run(TF, flat, function()
			local lfiles, ldata = loose(A, (standalone(A)))
			local lok, lwhy = consistent(lfiles, ldata, wantA)
			check(lok and Shape.shape(ldata.fonts) == Shape.want(flat), m .. "a loose copy with its files (03's rewrite: one url per file): every url names its own face's file, the twin url included " .. lwhy)
		end)
	end

	-- B: an opted-out face whose file another style also uses, and a generated
	-- name that would land on the opted-out face's url
	local B = { did = "names2", doc = { children = {}, fonts = {
		{ name = "Opted", styles = {
			{ url = "fonts/other-400.ttf", weight = 400, bundle = false },
			{ url = "fonts/other-400.ttf", weight = 700 },
		} },
		{ name = "Other", styles = { { url = "fonts/Other (1).ttf", weight = 400 } } },
	} } }
	TF.link_assets(B, { { url = "fonts/other-400.ttf", data = F.ttf_open }, { url = "fonts/Other (1).ttf", data = F.ttf_editable } })
	TF.bind(B)
	local optb = store.get("type_font_files", TF.links("names2")["fonts/other-400.ttf"]).data
	local otherb = store.get("type_font_files", TF.links("names2")["fonts/Other (1).ttf"]).data
	local wantB = { ["Other/400"] = otherb }
	for _, flat in { false, true } do
		local files, zdata = zip(B, flat)
		local carried = false
		for _, b in files do
			carried = carried or b == optb
		end
		check(not carried, `{if flat then "flat" else "grouped"} ZIP: a file an opted-out face uses doesn't travel for another style using it`)
		local ok, why = consistent(files, DesignFile.fromDesignFile(deep(zdata)), wantB)
		check(ok, `{if flat then "flat" else "grouped"} ZIP: no generated name lands on the opted-out face's url ` .. why)
		local entry = zdata.zeron and zdata.zeron.typeFontOptOut and zdata.zeron.typeFontOptOut[1]
		local back = DesignFile.fromDesignFile(deep(zdata))
		check(entry and entry.url == "fonts/other-400.ttf" and url_of(back, "Opted", 1) == entry.url and back.fonts[1].styles[1].bundle == false and back.fonts[1].styles[2].bundle == nil, `{if flat then "flat" else "grouped"} ZIP reopened: the opt-out matches its face's url, and only that face`)
	end
	for _, flat in Shape.modes(TF) do
		local m = Shape.label(BUILT_FLAT, flat) .. ": "
		Shape.run(TF, flat, function()
			local bs = standalone(B)
			check(Shape.shape(bs.fonts) == Shape.want(flat) and url_of(bs, "Other", 1) == "fonts/Other (1).ttf" and url_of(bs, "Opted", 1) == "fonts/other-400.ttf", m .. "standalone: every url as written")
			local bfiles, bdata = loose(B, (standalone(B)))
			local bok, bwhy = consistent(bfiles, bdata, wantB)
			local bcarried = false
			for _, b in bfiles do
				bcarried = bcarried or b == optb
			end
			check(bok and not bcarried and bdata.zeron.typeFontOptOut[1].url == url_of(bdata, "Opted", 1), m .. "a loose copy: urls and the opt-out match the files beside it, the opted-out file not among them " .. bwhy)
		end)
	end
end

-- 64 families x 32 styles in the doc; 03 sends at most 512 names
local big = { children = {}, fonts = {} }
for f = 1, 64 do
	local styles = {}
	for s = 1, 32 do
		table.insert(styles, { url = `fonts/f{f}-{s}.ttf`, weight = 100 + (s % 9) * 100, italic = s > 16 })
	end
	table.insert(big.fonts, { name = `Fam {f}`, styles = styles })
end
local assets, sent = {}, 0
for f = 1, 64 do
	for s = 1, 32 do
		if sent < 512 then
			table.insert(assets, { url = `fonts/f{f}-{s}.ttf`, data = F.ttf })
			sent += 1
		end
	end
end
local t0 = os.clock()
local nb = TF.link_assets({ did = "dbig", doc = big }, assets)
local ready, missing = 0, 0
for _, fam in TF.document({ did = "dbig", doc = big }) do
	for _, s in fam.styles do
		if s.status == "ready" then
			ready += 1
		else
			missing += 1
		end
	end
end
check(nb == 512 and ready == 512 and missing == 1536, `512 files link, the other 1536 styles show missing ({ready}/{missing}, {string.format("%.2f", os.clock() - t0)} s)`)

-- 10 MB files, 32 MB together
local MB = 1024 * 1024
local pad = function(n: number): string
	return ttf .. string.rep("\0", n - #ttf)
end
local heavy = { did = "dheavy", doc = { children = {}, fonts = {} } }
local heavy_assets = {}
for i = 1, 3 do
	local bytes = Sfnt.renamed(ttf, `Heavy {i}`, "Regular") .. string.rep("\0", 0)
	bytes = bytes .. string.rep("\0", 10 * MB - 4096 - #bytes) -- (just under 10 MB each, 3 of them ~30 MB)
	table.insert(heavy.doc.fonts, { name = `Heavy {i}`, styles = { { url = `fonts/heavy{i}.ttf`, weight = 400 } } })
	table.insert(heavy_assets, { url = `fonts/heavy{i}.ttf`, data = Sfnt.b64(bytes) })
end
local _ = pad
-- the longest run of work with no await (the engine gives a service call
-- 2 s at a time): every DB call and zeron.sleep is one, the real Images.key
-- hashing (it yields every MB)
local marks = {}
local function mark()
	table.insert(marks, os.clock())
end
local dbexec, dbquery = store.db.exec, store.db.query
store.db.exec = function(...)
	local r = dbexec(...)
	return { await = function()
		mark()
		return r:await()
	end }
end
store.db.query = function(...)
	local r = dbquery(...)
	return { await = function()
		mark()
		return r:await()
	end }
end
zeron.sleep = function(_s)
	return { await = mark }
end
TF.hash = require("../engine/images").key
-- (the engine's load_font is native; this fake's own Luau base64 decode
-- isn't the plugin's work)
local fake_load = zeron.load_font
local function native_load(_src)
	return {}
end
zeron.load_font = native_load
t0 = os.clock()
mark()
local nh = TF.link_assets(heavy, heavy_assets)
mark()
local dt = os.clock() - t0
local gap, awaits = 0, #marks
for i = 2, #marks do
	gap = math.max(gap, marks[i] - marks[i - 1])
end
store.db.exec, store.db.query, zeron.sleep, zeron.load_font = dbexec, dbquery, nil, fake_load
check(gap < 1.0, `longest work between awaits importing 30 MB: {string.format("%.3f", gap)} s over {awaits} awaits (limit 2 s) ({string.format("%.3f", gap)} s)`)
local hready = 0
for _, fam in TF.document(heavy) do
	hready += if fam.styles[1].status == "ready" then 1 else 0
end
check(nh == 3 and hready == 3, `three ~10 MB files link and are ready (30 MB, {string.format("%.1f", dt)} s)`)
-- an ~8 MB table inflated from WOFF: the decompressor awaits per block
marks = {}
store.db.exec = function(...)
	local r = dbexec(...)
	return { await = function()
		mark()
		return r:await()
	end }
end
store.db.query = function(...)
	local r = dbquery(...)
	return { await = function()
		mark()
		return r:await()
	end }
end
zeron.sleep = function(_s)
	return { await = mark }
end
zeron.load_font = native_load
mark()
local wr = TF.import({ { name = "Heavy.woff", base64 = F.woff_heavy } })
mark()
local wgap = 0
for i = 2, #marks do
	wgap = math.max(wgap, marks[i] - marks[i - 1])
end
store.db.exec, store.db.query, zeron.sleep, zeron.load_font = dbexec, dbquery, nil, fake_load
check(#wr.entries == 1 and wgap < 1.0, `an 8 MB WOFF table: longest work between awaits ({#marks} awaits, {string.format("%.3f", wgap)} s)`)
local hk = TF.links("dheavy")["fonts/heavy1.ttf"]
check(hk and #Sfnt.unb64(store.get("type_font_files", hk).data) > 10 * MB - 8192, "a large file is kept whole")

print(if failures == 0 then "type_scope: all passed" else `type_scope: {failures} failed`)
if failures > 0 then
	error("failures")
end
