--!nonstrict
-- the file format round trip of doc.fonts and text styles (engine/design_file.luau as lane 09
-- patches it) and the standalone HTML they export to (engine/export.luau):
-- decorations, italics, variation settings, links and @font-face rules.
local DesignFile = require("../engine/design_file")
local Export = require("../engine/export")
local TF = require("../engine/type_fonts")
local Shape = require("./type_file_shape")
local BUILT_FLAT = TF.FLAT_FONTS == true -- the built writer; design file checks run it as built, then the other one
local Edit = require("../engine/edit")
local Text = require("../engine/text")
Text.use(function(s, o)
	return utf8.len(s) * (o.size or 14) * 0.55, (o.size or 14) * 1.3
end)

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

local file_fields = {
	version = "2.8",
	fonts = {
		{ name = "Brand Sans", styles = {
			{ url = "fonts/BrandSans-VF.ttf", weight = 400, italic = false, axes = { { tag = "wght", start = 100, ["end"] = 900 }, { tag = "wdth", start = 75, ["end"] = 125 } } },
			{ url = "fonts/BrandSans-Italic.ttf", weight = 400, italic = true },
		} },
	},
	children = {
		{ id = "s1", type = "frame", name = "Screen", x = 0, y = 0, width = 400, height = 300, fill = "#ffffff", children = {
			{ id = "t1", type = "text", content = "Read the docs", fontFamily = "Brand Sans", fontSize = 18, fontWeight = 600, fontStyle = "italic", underline = true, strikethrough = true, href = "https://example.com/docs", textAlign = "justify", textAlignVertical = "middle", textGrowth = "fixed-width", width = 200 },
			{ id = "t2", type = "text", content = "Unsafe", href = "javascript:alert(1)" },
		} },
	},
}

-- the file format -> Design
local design, warns = DesignFile.fromDesignFile(file_fields)
check(design ~= nil, "a design file with fonts opens: " .. table.concat(warns or {}, "; "))
check(design.fonts and #design.fonts == 1 and design.fonts[1].name == "Brand Sans" and #design.fonts[1].styles == 2, "doc.fonts become the Design's fonts")
check(design.fonts[1].styles[1].axes[2].tag == "wdth", "axis ranges kept")
local t1 = design.children[1].children[1]
check(t1.fontStyle == "italic" and t1.underline == true and t1.strikethrough == true and t1.href == "https://example.com/docs", "text styles and the link kept")
check(t1.textAlign == "justify" and t1.textAlignVertical == "middle", "alignment kept")

-- the shape reader: each form, and a wrong or mixed shape taken for neither
check(Shape.shape({ { name = "A", styles = { { url = "a" } } } }) == "grouped" and Shape.shape({ { name = "A", url = "a" } }) == "flat", "shape reader: grouped and flat")
check(Shape.shape({ { name = "A", url = "a", styles = {} } }) == "bad" and Shape.shape({ { name = "A", weight = 400, styles = {} } }) == "bad"
	and Shape.shape({ { url = "a" } }) == "bad" and Shape.shape({ { name = "A", styles = {} }, { name = "B", url = "b" } }) == "mixed"
	and Shape.shape({}) == "none" and Shape.shape(nil) == "none", "shape reader: a wrong or mixed shape is taken for neither form")
check(Shape.face({ { name = "A", url = "a", weight = { 100, 900 } } }, "A").weight == 100 and Shape.face({ { name = "A", styles = { { url = "a" } } } }, "A", 2) == nil
	and Shape.face({ { name = "A", url = "a" } }, "B") == nil, "face reader: a weight pair reads as its first value; a missing face is none")

-- Design -> the file format
design.fonts[1].styles[1].key = "doc-abc"
design.fonts[1].styles[1].license = "OFL"
table.insert(design.fonts, { name = "Stored", styles = { { url = "font:doc-123", key = "doc-123", weight = 700, italic = false } } })
t1.fontVariations = { wdth = 80 }
-- with the built writer as built, then the other one
for _, flat in Shape.modes(TF) do
	local m = Shape.label(BUILT_FLAT, flat) .. ": "
	Shape.run(TF, flat, function()
		local back = DesignFile.toDesignFile(design)
		check(back and Shape.shape(back.fonts) == Shape.want(flat) and #Shape.faces(back.fonts) == 3, m .. "fonts written back as " .. Shape.want(flat) .. ": " .. Shape.shape(back and back.fonts))
		local st = Shape.face(back.fonts, "Brand Sans", 1)
		check(st and st.url == "fonts/BrandSans-VF.ttf" and st.raw.key == nil and st.raw.license == nil, m .. "only the format's style fields")
		check(st and st.axes and #st.axes == 2 and st.axes[1].start == 100 and st.axes[1]["end"] == 900, m .. "axes as { tag, start, end }")
		local sd = Shape.face(back.fonts, "Stored", 1)
		check(sd and sd.url == "fonts/doc-123.ttf", m .. "a stored font points at its bundled file")
		local bt = back.children[1].children[1]
		check(bt.underline == true and bt.strikethrough == true and bt.href == "https://example.com/docs" and bt.fontStyle == "italic", m .. "text styles written back")
		local again = DesignFile.fromDesignFile(back)
		check(again and #again.fonts == 2 and again.fonts[1].styles[2].italic == true, m .. "the round trip is stable")

		-- The document's own opt-out (bundle = false) survives a design file round trip, as Lab data
		check(back.zeron == nil or back.zeron.typeFontOptOut == nil, m .. "a document without an opt-out gets none written")
		local nobundle = #Shape.faces(back.fonts) > 0
		for _, f in Shape.faces(back.fonts) do
			nobundle = nobundle and f.raw.bundle == nil
		end
		check(nobundle, m .. "the format's styles carry no bundle field")
		local opted = DesignFile.fromDesignFile(back)
		opted.fonts[2].styles[1].bundle = false
		local ob = DesignFile.toDesignFile(opted)
		check(ob.zeron and ob.zeron.typeFontOptOut and #ob.zeron.typeFontOptOut == 1 and ob.zeron.typeFontOptOut[1].url == "fonts/doc-123.ttf", m .. "an opt-out is kept under the document's zeron block, by the url as written")
		local obs = Shape.face(ob.fonts, "Stored", 1)
		check(Shape.shape(ob.fonts) == Shape.want(flat) and obs and obs.raw.bundle == nil, m .. "while the format's own style stays as the reference editor writes it")
		local oa = DesignFile.fromDesignFile(ob)
		check(oa.fonts[2].styles[1].bundle == false and oa.fonts[1].styles[1].bundle == nil and oa.typeFontOptOut == nil, m .. "reopened: the same style opts out, the others don't, no stray key")
		local o2 = DesignFile.toDesignFile(oa)
		check(o2.zeron.typeFontOptOut[1].url == "fonts/doc-123.ttf" and DesignFile.fromDesignFile(o2).fonts[2].styles[1].bundle == false, m .. "and again")
		local plain = DesignFile.toDesignFile(oa, { vuMeta = false })
		check(plain.zeron == nil, m .. "a file-only copy (vuMeta = false) carries no Lab data")
		-- a hostile or stale list: only exact matches, only ever `false`
		local bad = DesignFile.toDesignFile(oa)
		bad.zeron.typeFontOptOut = { { url = "fonts/none.ttf" }, "junk", { url = 5 }, { url = "fonts/BrandSans-VF.ttf", weight = 700 } }
		local br = DesignFile.fromDesignFile(bad)
		check(br.fonts[1].styles[1].bundle == nil and br.fonts[2].styles[1].bundle == nil and br.typeFontOptOut == nil, m .. "entries that match no style (or a style's url at another weight) change nothing")
		-- (the format's flat form reads a wght range back at its start: an exact entry names that weight)
		local vf = Shape.face(bad.fonts, "Brand Sans", 1)
		bad.zeron.typeFontOptOut = { { url = "fonts/BrandSans-VF.ttf", weight = vf and vf.weight, italic = false } }
		check(vf and vf.weight == (if flat then 100 else 400) and DesignFile.fromDesignFile(bad).fonts[1].styles[1].bundle == false, m .. "an exact match (url, weight as read back, italic) opts that style out")
	end)
end

-- The built default, with no override: version 2.0.2's flat form is what design file files get.
check(BUILT_FLAT == true and TF.FLAT_FONTS == true, "built default: FLAT_FONTS is on (version 2.0.2's flat fonts)")
do
	local back = DesignFile.toDesignFile(design)
	check(back and Shape.shape(back.fonts) == Shape.want(true) and #Shape.faces(back.fonts) == 3, "built default: a design file written with no override has one flat entry per face: " .. Shape.shape(back and back.fonts))
end

-- ── opt-outs through the format's flat form, where a wght range [lo, hi] reads back
-- as weight lo and the nominal weight is gone; and through the grouped form ──
local function warned(ws: any, part: string): boolean
	for _, w in ws or {} do
		if type(w) == "string" and has(w, part) then
			return true
		end
	end
	return false
end
local function trip(design: any, flat: boolean, times: number): (any, any)
	local d, ws = design, nil
	for _ = 1, times do
		TF.FLAT_FONTS = flat
		local data = DesignFile.toDesignFile(d)
		TF.FLAT_FONTS = BUILT_FLAT
		d, ws = DesignFile.fromDesignFile(data)
	end
	return d, ws
end
local function vst(w: number, extra: any?): any
	local st = { url = "fonts/V.ttf", weight = w, italic = false, axes = { { tag = "wght", start = 100, ["end"] = 900 } } }
	for k, v in extra or {} do
		st[k] = v
	end
	return st
end
-- Sib: 1 variable 400, 2 same url and range at 700, 3 its italic, 4 same url
-- static at the range's start (100), 5 static S 400, 6 static S 700; Alias:
-- another family on the same variable url
local function sibs(out: { [number]: boolean }): any
	local st = {
		vst(400), vst(700), vst(400, { italic = true }),
		{ url = "fonts/V.ttf", weight = 100, italic = false },
		{ url = "fonts/S.ttf", weight = 400, italic = false }, { url = "fonts/S.ttf", weight = 700, italic = false },
	}
	for i in out do
		st[i].bundle = false
	end
	return { children = {}, fonts = { { name = "Sib", styles = st }, { name = "Alias", styles = { vst(400) } } } }
end
local function opted(d: any): string
	local marks = {}
	for _, name in { "Sib", "Alias" } do
		for _, f in d.fonts or {} do
			if f.name == name then
				for i, st in f.styles do
					if st.bundle == false then
						table.insert(marks, `{name}{i}`)
					end
				end
			end
		end
	end
	return table.concat(marks, ",")
end
for _, case in {
	{ out = { [1] = true, [5] = true }, want = "Sib1,Sib5", what = "the variable 400 and the static 400" },
	{ out = { [2] = true }, want = "Sib2", what = "only the second face on the same url and range" },
	{ out = { [3] = true }, want = "Sib3", what = "only the italic sibling" },
	{ out = { [4] = true }, want = "Sib4", what = "only the static face at the range's start, not the range that reads back as the same weight" },
	{ out = { [1] = true, [2] = true, [3] = true, [4] = true, [5] = true, [6] = true }, want = "Sib1,Sib2,Sib3,Sib4,Sib5,Sib6", what = "every Sib face, never the Alias family on the same url" },
} do
	for _, flat in { true, false } do
		for times = 1, 2 do
			local got = opted((trip(sibs(case.out), flat, times)))
			check(got == case.want, `{if flat then "flat" else "grouped"}, reopened {times}x: {case.what} ({got})`)
		end
	end
end
do
	local f1 = trip(sibs({ [1] = true }), true, 1)
	check(f1.fonts[2].name == "Sib" and f1.fonts[2].styles[1].weight == 100 and f1.fonts[2].styles[1].bundle == false, "(the flat form reads the variable face back at 100, the format's own reading, and the opt-out still finds it)")
	local w = DesignFile.toDesignFile(sibs({ [2] = true })).zeron.typeFontOptOut[1]
	check(w.name == "Sib" and w.url == "fonts/V.ttf" and w.weight == 700 and w.italic == false and w.range[1] == 100 and w.range[2] == 900 and w.nth == 2, "an entry names its family, url, nominal weight, italic, range and place among the same faces")
end
-- an older Lab build's entries ({ url, weight, italic }) keep their meaning
do
	local legacy = DesignFile.toDesignFile(sibs({}))
	legacy.zeron = { typeFontOptOut = { { url = "fonts/S.ttf", weight = 700, italic = false } } }
	check(opted((DesignFile.fromDesignFile(legacy))) == "Sib6", "an older entry matches its url, weight and italic exactly")
end
-- hostile, malformed or stale entries: nothing beyond what an entry names
do
	local function with(list: any): (string, any)
		local data = DesignFile.toDesignFile(sibs({}))
		data.zeron = { typeFontOptOut = list }
		local d, ws = DesignFile.fromDesignFile(data)
		return opted(d), ws
	end
	local V = { name = "Sib", url = "fonts/V.ttf", weight = 400, italic = false, range = { 100, 900 } }
	local function e(extra: any): any
		local o = table.clone(V)
		for k, v in extra do
			o[k] = v
		end
		return o
	end
	local got, ws = with({ e({ nth = 3 }), e({ nth = 0 }), e({ nth = 1.5 }), e({ nth = "1" }), e({ nth = 1, name = 5 }), e({ nth = 1, range = { 100 } }), e({ nth = 1, range = { a = 1 } }), e({ nth = 1, name = "Nope" }) })
	check(got == "" and warned(ws, "8 matched no font"), `a place beyond the faces, a bad place, family or range: no face, and said (${got})`)
	got = with({ { url = "fonts/V.ttf", italic = false }, { url = "fonts/V.ttf", weight = 400 }, { url = "fonts/V.ttf", weight = "400", italic = false } })
	check(got == "", "an older entry without a numeric weight or a boolean italic matches nothing (it would reach every weight or both styles)")
	got = with({ e({ nth = 1, weight = 999 }) })
	check(got == "Sib1", "a range entry finds its face by range and place, whatever nominal weight it states")
	-- a keyed table, and a list with other keys, holding an older entry for a static face (S 400
	-- upright): applied under either writer (fail closed), said, no throw
	for _, flat in Shape.modes(TF) do
		local m = Shape.label(BUILT_FLAT, flat) .. ": "
		Shape.run(TF, flat, function()
			got, ws = with({ a = { url = "fonts/S.ttf", weight = 400, italic = false } })
			check(got == "Sib5" and warned(ws, "not a plain list"), m .. `a keyed table still applies its well-formed entry (fail closed), said, no throw ({got})`)
			got, ws = with({ { url = "fonts/S.ttf", weight = 400, italic = false }, x = 1 })
			check(got == "Sib5" and warned(ws, "not a plain list"), m .. `so does a list with other keys ({got})`)
		end)
	end
	-- an older entry { url = V, weight = 400, italic = false }, from grouped and from flat input,
	-- in a keyed table (said) and in a plain list (not said), both writers run explicitly whatever
	-- the built default. Grouped keeps each face's nominal weight: the exact match is the variable
	-- 400 face and its alias. version 2.0.2's flat form gives both variable upright faces on V (nominal
	-- 400 and 700, wght 100..900) back at 100, so the entry's 400 is genuinely ambiguous between
	-- them: with no exact match it lands on every variable upright face on V whose range holds 400
	-- (Sib1, Sib2 and the alias), never the static 100 face on the same file (Sib4), the italic
	-- (Sib3) or another file's faces.
	for _, flat in { false, true } do
		local m = if flat then "flat input" else "grouped input"
		local want = if flat then "Sib1,Sib2,Alias1" else "Sib1,Alias1"
		Shape.run(TF, flat, function()
			got, ws = with({ a = { url = "fonts/V.ttf", weight = 400, italic = false } })
			check(got == want and warned(ws, "not a plain list") and not warned(ws, "matched no font"), m .. `, keyed table: an older 400 entry on V applies to {want}, said as not a plain list ({got})`)
			got, ws = with({ { url = "fonts/V.ttf", weight = 400, italic = false } })
			check(got == want and not warned(ws, "not a plain list") and not warned(ws, "matched no font"), m .. `, plain list: an older 400 entry on V applies to {want}, nothing said ({got})`)
		end)
	end
	got, ws = with("junk")
	check(got == "" and warned(ws, "not a list"), "nor a string")
end
-- limits: 4096 faces read from a design file, and as many opt-outs (not 2048)
do
	local many = { children = {}, fonts = { { name = "Many", styles = {} } } }
	for i = 1, 3000 do
		table.insert(many.fonts[1].styles, { url = `fonts/m{i}.ttf`, weight = 400, italic = false, bundle = false })
	end
	for _, flat in { true, false } do
		local back = trip(many, flat, 1)
		local n = 0
		for _, st in back.fonts[1].styles do
			if st.bundle == false then
				n += 1
			end
		end
		check(n == 3000, `{if flat then "flat" else "grouped"}: 3000 opt-outs on 3000 faces all kept ({n})`)
	end
	local over -- a grouped design file as the fixture: the faces past the cap go under styles
	Shape.run(TF, false, function()
		over = DesignFile.toDesignFile(many)
	end)
	for i = 3001, 4100 do
		table.insert(over.fonts[1].styles, { url = `fonts/m{i}.ttf`, weight = 400, italic = false })
		table.insert(over.zeron.typeFontOptOut, { url = `fonts/m{i}.ttf`, weight = 400, italic = false })
	end
	local od, ows = DesignFile.fromDesignFile(over)
	check(#od.fonts[1].styles == 4096 and warned(ows, "only the first 4096 faces read"), "over 4096 faces: the rest skipped and said")
	local kept = 0
	for _, st in od.fonts[1].styles do
		kept += if st.bundle == false then 1 else 0
	end
	check(kept == 4096 and not warned(ows, "of 4100 applied") and warned(ows, "4 matched no font"), `over 4096 opt-outs: none cut, each face read keeps its own, the 4 for faces not read are said ({kept})`)
	over.fonts[1].styles = { table.unpack(over.fonts[1].styles, 1, 10) }
	check(warned(select(2, DesignFile.fromDesignFile(over)), "4090 matched no font"), "opt-outs whose faces are gone are counted and said")
end
-- malformed `fonts`: no throw, nothing unchecked kept
do
	local ALLOWED = { url = true, weight = true, italic = true, axes = true, bundle = true }
	local function clean(d: any): boolean
		for _, f in d.fonts or {} do
			if type(f.name) ~= "string" or not TF.is_array(f.styles) then
				return false
			end
			for _, st in f.styles do
				for k in st do
					if not ALLOWED[k] then
						return false
					end
				end
				if type(st.url) ~= "string" or type(st.weight) ~= "number" then
					return false
				end
			end
		end
		return true
	end
	local function open(fonts: any): (boolean, any, any)
		local ok, d, ws = pcall(DesignFile.fromDesignFile, { version = "2.26", fonts = fonts, children = {} })
		return ok, d, ws
	end
	local ok, d, ws = open({ a = { name = "X", url = "fonts/x.ttf" } })
	check(ok and d.fonts == nil and warned(ws, "must be an array"), "fonts as an object: read as none, said, no throw")
	ok, d, ws = open({ { name = "X", url = "fonts/x.ttf" }, extra = { name = "Y", url = "fonts/y.ttf" } })
	check(ok and d.fonts == nil and warned(ws, "must be an array"), "an array with other keys: none, not the raw list")
	local back = ok and DesignFile.toDesignFile(d)
	check(back and back.fonts == nil, "and it isn't written back either")
	ok, d, ws = open({
		{ name = "Ok", url = "fonts/ok.ttf" },
		"junk",
		{ name = 5, url = "fonts/n.ttf" },
		{ name = "Ax", url = "fonts/ax.ttf", axes = { wght = { tag = "wght", start = 1, ["end"] = 2 } } },
		{ name = "Ax2", url = "fonts/ax2.ttf", axes = { { tag = "wght", start = 1, ["end"] = 2 }, k = 1 } },
		{ name = "Wt", url = "fonts/wt.ttf", weight = { 300, 600, x = 1 } },
		{ name = "Gr", styles = { k = { url = "fonts/gr.ttf" } } },
		{ name = "Gr2", styles = { { url = "fonts/gr2.ttf", axes = { x = { tag = "wght" } }, extra = true }, 7 } },
		{ name = "Url", url = { "fonts/u.ttf" } },
	})
	local names = {}
	for _, f in (ok and d.fonts) or {} do
		table.insert(names, f.name)
	end
	check(ok and table.concat(names, ",") == "Ok,Ax,Ax2,Wt,Gr2" and clean(d), `mixed entries: the valid ones read, the rest skipped, only checked keys kept ({table.concat(names, ",")})`)
	check(ok and d.fonts[2].styles[1].axes == nil and d.fonts[3].styles[1].axes == nil and d.fonts[4].styles[1].weight == 400, "axes that aren't a list and a weight pair with other keys are dropped, as the format's reader does")
	check(ok and warned(ws, "Some custom fonts were skipped"), "and the skips are said")
end

-- which written urls a standalone copy keeps: exactly those 03's native
-- reader opens beside a design file (design_companions companion), nothing more
do
	local keep, refuse = {}, {}
	for _, u in { "fonts/My Synth (v2).ttf", "./fonts/Ünï Sans ✓.otf", "fonts/a b.WOFF", "fonts/x.ttc", "fonts/x.otc", "fonts/" .. string.rep("a", 251) .. ".ttf" } do
		if not TF.companion_url(u) then
			table.insert(keep, u)
		end
	end
	for _, u in { "fonts/../x.ttf", "fonts/sub/x.ttf", "fonts/.hidden.ttf", "fonts/a:b.ttf", "fonts/a\\b.ttf", "fonts/x\n.ttf", "fonts/x\194\133.ttf", "fonts/x\127.ttf", "fonts/x.woff2", "fonts/x.txt", "fonts/x.", "fonts/ttf", "fonts/x.ttf ", "/fonts/x.ttf", ".//fonts/x.ttf", "../fonts/x.ttf", "https://e.com/fonts/x.ttf", "Fonts/x.ttf", "images/x.ttf", "fonts/", "fonts/" .. string.rep("a", 252) .. ".ttf", "fonts/\255.ttf", "font:abc", 5 } do
		if TF.companion_url(u) then
			table.insert(refuse, tostring(u))
		end
	end
	check(#keep == 0, "kept as written: spaces, Unicode, parentheses, ./, any font suffix case, 255 bytes " .. table.concat(keep, " | "))
	check(#refuse == 0, "never kept: another folder or level, hidden, : \\ or control characters (C0, DEL, C1), woff2 or no font suffix, over 255 bytes, invalid UTF-8, absolute or remote " .. table.concat(refuse, " | "))
end

-- ── version 2.0.2's own file form: `fonts` flat, one entry per face, keys name,
-- url, style, weight (n or [lo, hi]), axes; text styles only on the whole
-- text layer (content is a string; no runs) ──
local DESIGN_FILE_FONT_KEYS = { name = true, url = true, style = true, weight = true, axes = true }
local DESIGN_FILE_TEXT_KEYS = { type = true, id = true, name = true, context = true, theme = true, enabled = true, opacity = true, flipX = true, flipY = true,
	layoutPosition = true, metadata = true, rotation = true, x = true, y = true, width = true, height = true, fill = true, stroke = true, effect = true,
	reusable = true, content = true, textGrowth = true, fontFamily = true, fontSize = true, fontWeight = true, letterSpacing = true, fontStyle = true,
	underline = true, lineHeight = true, textAlign = true, textAlignVertical = true, strikethrough = true, href = true }
local native = { version = "2.26", fonts = {
	{ name = "Mono", url = "fonts/Mono-Bold.ttf", weight = 700 },
	{ name = "Brand", url = "fonts/Brand-VF.ttf", weight = { 100, 900 }, axes = { { tag = "wght", start = 100, ["end"] = 900 } } },
	{ name = "Brand", url = "fonts/Brand-Italic.ttf", style = "italic" },
	{ name = 5, url = "x" }, { name = "NoUrl" }, { name = "BadWeight", url = "fonts/b.ttf", weight = "heavy" }, { name = "BadAxis", url = "fonts/c.ttf", axes = { { tag = "toolong" } } },
}, children = { { type = "page", id = "p1", children = {
	{ type = "text", id = "a", content = "Whole layer", fontFamily = "Brand", fontWeight = "bold", fontStyle = "italic", underline = true, strikethrough = true,
		href = "https://example.com", letterSpacing = -0.5, lineHeight = 1.4, textAlign = "justify", textAlignVertical = "middle" },
	{ type = "text", id = "b", content = "Plain", fontWeight = "normal" },
	{ type = "text", id = "c", content = "Six", fontWeight = "600" },
} } } }
local nd, nw = DesignFile.fromDesignFile(native)
check(nd.fonts and #nd.fonts == 4 and nd.fonts[1].name == "Mono" and nd.fonts[2].name == "Brand", "the format's flat fonts read, grouped by family in first-seen order: " .. (nd.fonts and #nd.fonts or 0))
local brand = nd.fonts[2]
check(#brand.styles == 2 and brand.styles[1].weight == 100 and brand.styles[1].axes[1].tag == "wght" and brand.styles[2].italic == true and brand.styles[2].weight == 400, "a weight pair gives its first value (as the format's reader), style italic, weight 400 by default")
check(nd.fonts[1].styles[1].weight == 700, "a plain weight")
local skipped_warned = false
for _, w in nw or {} do
	skipped_warned = skipped_warned or (type(w) == "table" and w.kind == "fonts") or (type(w) == "string" and has(w, "skipped"))
end
check(nd.fonts[3].name == "BadWeight" and nd.fonts[3].styles[1].weight == 400 and nd.fonts[4].styles[1].axes == nil, "a bad weight falls back to 400 and a bad axis is dropped, as the format's reader does")
check(skipped_warned, "entries the file format would skip (no string name or url) are skipped with a warning")
local ta = nd.children[1]
check(ta.fontWeight == "bold" and Text.weight(ta.fontWeight) == 700 and Text.weight(nd.children[2].fontWeight) == 400 and Text.weight(nd.children[3].fontWeight) == 600, "string weights as the reference editor writes them: bold 700, normal 400, \"600\"")
check(ta.fontStyle == "italic" and ta.underline and ta.strikethrough and ta.href == "https://example.com" and ta.letterSpacing == -0.5 and ta.lineHeight == 1.4 and ta.textAlign == "justify" and ta.textAlignVertical == "middle", "every the file format text style applies to the whole layer")
-- an earlier Lab build's grouped design file fonts still open
local legacy = DesignFile.fromDesignFile({ version = "2.26", fonts = { { name = "Old", styles = { { url = "fonts/Old.ttf", weight = 700, italic = true }, { url = "fonts/Old-400.ttf", weight = 400, bundle = false } } } }, children = {} })
check(legacy.fonts and legacy.fonts[1].styles[1].url == "fonts/Old.ttf" and legacy.fonts[1].styles[1].weight == 700, "the grouped form an earlier Lab build wrote still reads")
check(legacy.fonts[1].styles[1].bundle == nil and legacy.fonts[1].styles[2].bundle == false, "the grouped form's opt-out (bundle = false) is kept, nothing else is set")
local flat_bundle = DesignFile.fromDesignFile({ version = "2.26", fonts = { { name = "Flat", url = "fonts/F.ttf", bundle = false } }, children = {} })
check(flat_bundle.fonts[1].styles[1].bundle == nil, "a stray bundle key on the format's flat form is not read (the format's reader has none)")
-- the file writer, as the format's own
local file = TF.design_file_listed_fonts(nd.fonts)
local keys_ok, sorted = true, true
for i, e in file do
	for k in e do
		keys_ok = keys_ok and DESIGN_FILE_FONT_KEYS[k] == true
	end
	if i > 1 then
		sorted = sorted and file[i - 1].name <= e.name
	end
end
check(keys_ok and sorted and #file == 5, "design_file_listed_fonts writes only the format's keys, one entry per face, families sorted")
local vf
for _, e in file do
	if e.url == "fonts/Brand-VF.ttf" then
		vf = e
	end
end
check(vf and type(vf.weight) == "table" and vf.weight[1] == 100 and vf.weight[2] == 900 and vf.style == nil, "a wght axis becomes the weight pair; upright leaves style out")
local plain_entry
for _, e in file do
	if e.url == "fonts/Brand-Italic.ttf" then
		plain_entry = e
	end
end
check(plain_entry and plain_entry.weight == nil and plain_entry.style == "italic" and plain_entry.axes == nil, "weight 400 and empty axes left out")
local again2 = TF.from_design_file_fonts(file)
check(again2 and #again2 == 4 and TF.design_file_listed_fonts(again2)[1].url == file[1].url, "file form to grouped and back is stable")
-- what the Lab writes as built, then each writer: grouped (what earlier Lab
-- builds and older readers use) and the format's own flat form
local today = DesignFile.toDesignFile(nd)
check(Shape.shape(today.fonts) == Shape.want(BUILT_FLAT), "as built (FLAT_FONTS " .. tostring(BUILT_FLAT) .. "): the .the format's fonts are " .. Shape.want(BUILT_FLAT) .. ": " .. Shape.shape(today.fonts))
TF.FLAT_FONTS = false
local grouped = DesignFile.toDesignFile(nd)
TF.FLAT_FONTS = true
local flat = DesignFile.toDesignFile(nd)
TF.FLAT_FONTS = BUILT_FLAT
check(Shape.shape(grouped.fonts) == "grouped" and #grouped.fonts == 4, "grouped writer: one entry per family, faces under styles")
check(Shape.shape(flat.fonts) == "flat", "flat writer: one entry per face, no styles")
local flat_ok = flat.fonts ~= nil and #flat.fonts == 5
for _, e in flat.fonts or {} do
	for k in e do
		flat_ok = flat_ok and DESIGN_FILE_FONT_KEYS[k] == true
	end
end
check(flat_ok, "FLAT_FONTS on: the design file carries the format's own flat fonts")
local reread = DesignFile.fromDesignFile(flat)
local rb = nil
for _, f in reread.fonts or {} do
	if f.name == "Brand" then
		rb = f
	end
end
check(reread.fonts and #reread.fonts == 4 and rb and #rb.styles == 2 and rb.styles[1].axes ~= nil, "and the Lab reads its own flat output back (families sorted, as the reference editor writes them)")
-- no invented text fields: the Lab's axis values go to metadata.vu, never a top-level key
local lab = { children = { { id = "v", type = "text", content = "x", fontFamily = "Brand", fontWeight = 650, fontVariations = { wght = 650, opsz = 14 }, underline = true } } }
local lp = DesignFile.toDesignFile(lab)
local lt = lp.children[1]
if lt.type == "page" then
	lt = lt.children[1]
end
local extra = {}
for k in lt do
	if not DESIGN_FILE_TEXT_KEYS[k] then
		table.insert(extra, k)
	end
end
check(#extra == 0, "a written text node carries only the format's text keys: " .. table.concat(extra, ", "))
check(lt.fontVariations == nil and lt.metadata and lt.metadata.vu and lt.metadata.vu.fontVariations and lt.metadata.vu.fontVariations.wght == 650, "fontVariations travels in metadata.vu (the reference editor keeps metadata)")
check(DesignFile.fromDesignFile(lp).children[1].fontVariations.opsz == 14, "and comes back")
-- negative control: per-run styling isn't version 2.0.2's; nothing invents it
local runs_doc = DesignFile.fromDesignFile({ version = "2.26", children = { { type = "page", id = "p", children = {
	{ type = "text", id = "r", content = "plain bold", runs = { { start = 6, ["end"] = 10, fontWeight = 700 } } } } } } })
local rh = Export.html(runs_doc, nil, {})
check(not string.find(rh, "font%-weight:%s*700"), "a foreign `runs` key styles nothing (version 2.0.2 has no runs)")

-- The inspector may set these on text
check(Edit.KNOWN == nil or (Edit.KNOWN.text and Edit.KNOWN.text.fontVariations and Edit.KNOWN.text.href and Edit.KNOWN.text.fontStyle), "edit accepts fontStyle, href and fontVariations on text")

-- HTML
local F = require("./type_fixtures")
local store = require("./type_fakedb").new()
local ins = "INSERT INTO %s (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)"
store.db.exec(string.format(ins, "type_font_files"), { "doc-123", "Stored", 700, 0, F.ttf, 1.2, 0 })
store.db.exec(string.format(ins, "fonts"), { "doc-123-s", TF.scoped_name("doc-123"), 700, 0, F.ttf, 1.2, 0 })
TF.init({ db = store.db, load_font = function(_src)
	return {}
end })
TF.install(Text, require("../engine/resolve"))
-- (faces go to the page only when its text draws them)
table.insert(design.children[1].children, { id = "t3", type = "text", content = "Stored", fontFamily = "Stored", fontWeight = 700 })
store.db.exec(string.format(ins, "type_font_files"), { "doc-124", "Unused", 400, 0, F.ttf_open, 1.2, 0 })
table.insert(design.fonts, { name = "Unused", styles = { { url = "font:doc-124", key = "doc-124", weight = 400 } } })
TF.ensure({ did = "d1", doc = design }) -- (as opening the Design does)
local html = Export.html(design, nil, { did = "d1" })
check(has(html, "underline line-through"), "both decorations")
check(has(html, "font-style: italic") or has(html, "font-style:italic"), "italic")
check(has(html, "\"wdth\" 80"), "variation settings: " .. tostring(string.match(html, "font%-variation%-settings[^;]*")))
check(has(html, 'href="https://example.com/docs"'), "the text's link is a link")
check(not has(html, "javascript:"), "unsafe links dropped")
check(has(html, "text-align: justify") or has(html, "text-align:justify"), "justified")
check(has(html, '@font-face { font-family: "Stored"') and has(html, F.ttf), "a stored custom font embedded with its own bytes")
check(not has(html, '"Brand Sans"; src'), "a font the Lab doesn't hold isn't")
check(not has(html, '"Unused"') and not has(html, F.ttf_open), "a face no exported text draws isn't")
check(not has(Export.html(design, { "t1" }, { did = "d1" }), F.ttf), "nor one only text outside the exported ids draws")
-- a hostile design file: a weight or name that tries to close the style element
local evil = { children = design.children, fonts = { { name = "X</style><script>alert(1)</script>", styles = {
	{ url = "font:doc-123", key = "doc-123", weight = "400; } </style><script>alert(2)</script>", italic = "yes", axes = { { tag = "wght", start = "1</style>", ["end"] = 900 } } },
} } } }
local evil_text = { id = "t9", type = "text", content = "x", fontFamily = evil.fonts[1].name }
evil.children = { { id = "s9", type = "frame", width = 100, height = 100, children = { evil_text } } }
TF.ensure({ did = "d1", doc = evil })
local eh = Export.html(evil, nil, { did = "d1" })
check(not has(eh, "<script>alert"), "font names, weights and axes can't inject markup")
check(has(eh, "font-weight: 400; font-style: normal"), "a non-number weight falls back to 400")

-- vertical alignment (audit 063/064, acceptance30 shapes_layout): the code export's own call
local va = { children = { { id = "v", type = "text", name = "T", content = "Type", fontFamily = "Inter", fontSize = 18, fontWeight = 600,
	lineHeight = 1.5, letterSpacing = -0.5, textAlign = "justify", textAlignVertical = "middle", width = 200, height = 80, fill = "#000000" } } }
local vc = Export.html(va, { "v" }, { css = "css", scaffold = false, layerNames = true })
local compact = string.gsub(vc, "%s", "")
check(has(compact, "display:flex") and has(compact, "flex-direction:column") and has(compact, "justify-content:center"), "middle: centred in its 80 px box: " .. string.sub(vc, 1, 400))
check(has(compact, "text-align:justify") and has(compact, "height:80px") and has(compact, "line-height:27px"), "keeps justify, its height and line height")
check(select(2, string.gsub(vc, "<p", "")) == 1 and has(vc, ">Type<"), "one text element, its words a single flex item")
local vt = Export.html(va, { "v" }, { css = "tailwind", scaffold = false, layerNames = true })
check(has(vt, "flex-col") and has(vt, "justify-center"), "tailwind: flex flex-col justify-center")
va.children[1].textAlignVertical = "bottom"
check(has(string.gsub(Export.html(va, { "v" }, { css = "css", scaffold = false }), "%s", ""), "justify-content:flex-end"), "bottom: flex-end")
va.children[1].textAlignVertical = "top"
check(not has(Export.html(va, { "v" }, { css = "css", scaffold = false }), "justify-content"), "top: nothing added")

print(if failures == 0 then "type_file: all passed" else `type_file: {failures} failed`)
if failures > 0 then
	error("failures")
end
