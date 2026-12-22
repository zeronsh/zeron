--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 09 regression, required by run.sh in a combined run (lane 09
-- present): its exact check count must run and pass, else the run fails.
-- A design file whose font url has a space or brackets, as version 2.0.2 writes any
-- file name the person gave ("fonts/My Synth (v2).ttf"), opened beside that
-- file. TypeFonts.bundle() (09 dfd2462ac, 38761dd17) keeps a url only when
-- it matches ^fonts/[%w%._%-]+$, else names the face
-- fonts/<family>-<weight>.ttf, and export_design_file writes that name for every
-- bundled face, in a plain design file as well as a ZIP. The edited design file, which
-- carries no font files, then points at a file that is not beside it:
-- reopened there, the face is not found. (The ZIP is consistent: it carries
-- the bytes under the new name.) Fails on 09 until its url fix lands.
-- Checked in both writer modes.
local okT, TF = pcall(function() return require("./engine/type_fonts") end)
local FX = require("./fixtures/font_synth")
if not okT or type(TF) ~= "table" or type(TF.from_design_file_fonts) ~= "function" or FX == nil then
	print("regress 09 url rename: skipped (needs lane 09's flat reader and the font fixture)")
	return
end
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Deps = require("./engine/design_file_deps")
local Text = require("./engine/text")
local J = require("./engine/json")
local Fn = require("./file_check_fonts")
local z = { json = { encode = J.encode, decode = J.decode } }
Text.use(function(s: string, o: any)
	return #s * o.size * 0.55, o.line_height
end)
TF.init({ load_font = function() return true end, db = {
	exec = function(q: string, a: any)
		return { await = function() return Designs.sql.exec(q, a) end }
	end,
	query = function(q: string, a: any)
		return { await = function() return Designs.sql.query(q, a) end }
	end,
} }, { hash = Deps.sha256 })
local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end
local function shader(name: string) return "still:" .. name end
local function bind(d: any) return Images.links(d.did) end
local URL = "fonts/My Synth (v2).ttf"
local doc = {
	version = "2.6",
	fonts = { { name = FX.family, url = URL } },
	children = { { type = "frame", id = "f", width = 200, height = 80, children = {
		{ type = "text", id = "t", content = "AAA", fontFamily = FX.family } } } },
}
local files = { { url = URL, data = FX.ttf } }
local function open(text: string, name: string): any
	return Designs.get(Project.import(z, { format = SavedNames.KEY, text = text, name = name, assets = files }, J.decode(text), shader, bind).did)
end
local mode = if TF.FLAT_FONTS then "flat writer" else "grouped writer"
local d = open(J.encode(doc), "Odd url")
check(TF.links(d.did)[URL] ~= nil, `{mode}: opened beside its file, the face links by its url`)
d.doc.children[1].x = 1
d.version = 1
local p1 = Project.export(z, d, false, nil)
local written = Fn.url(J.decode(p1.text).fonts, FX.family)
check(written == URL, `{mode}: the edited {SavedNames.EXT} keeps the url it was opened with (writes {tostring(written)})`)
local d2 = open(p1.text, "Odd url, reopened")
local st = d2.doc.fonts and d2.doc.fonts[1] and d2.doc.fonts[1].styles[1]
check(st and TF.links(d2.did)[st.url] ~= nil, `{mode}: reopened beside the same file, the face is found ({st and st.url})`)
print(`regress 09 url rename: {passed} passed, {failed} failed`)
