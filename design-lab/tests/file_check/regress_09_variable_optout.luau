--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 09 regression, required by run.sh in a combined run (lane 09
-- present): its exact check count must run and pass, else the run fails.
-- A variable face the document opts out of bundling (an installable file,
-- `bundle = false`, axes wght 100..900, weight 400). With the format's flat writer
-- (TypeFonts.FLAT_FONTS) the design file writes its weight as the pair { 100, 900 }.
-- On 09 dfd2462ac the opt-out is { url, weight = 400 } and is restored only
-- on a style of weight 400, while from_design_file_fonts reads the pair back as 100:
-- the opt-out is lost and the next project ZIP carries the bytes the person
-- chose to keep out. 09 38761dd17 names the face by family, range and place
-- and the opt-out holds. Checked in both writer modes.
local okT, TF = pcall(function() return require("./engine/type_fonts") end)
local FX = require("./fixtures/font_synth")
if not okT or type(TF) ~= "table" or type(TF.from_design_file_fonts) ~= "function" or FX == nil then
	print("regress 09 variable opt-out: skipped (needs lane 09's flat reader and the font fixture)")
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
local URL = "fonts/OptVar.ttf"
local doc = {
	version = "2.6",
	fonts = { { name = FX.optout_family, styles = { { url = URL, weight = 400, bundle = false,
		axes = { { tag = "wght", start = 100, ["end"] = 900 } } } } } },
	children = { { type = "frame", id = "f", width = 200, height = 80, children = {
		{ type = "text", id = "t", content = "AAA", fontFamily = FX.optout_family } } } },
}
local files = { { url = URL, data = FX.optout_ttf } }
local function open(text: string, name: string): any
	return Designs.get(Project.import(z, { format = SavedNames.KEY, text = text, name = name, assets = files }, J.decode(text), shader, bind).did)
end
local function carries(r: any): boolean
	for _, a in r.assets or {} do
		local b = a.base64 or (type(a.font) == "string" and (TF.get(a.font) or {}).base64) or nil
		if b == FX.optout_ttf then
			return true
		end
	end
	return false
end
local mode = if TF.FLAT_FONTS then "flat writer" else "grouped writer"
local t0 = J.encode(doc)
local d = open(t0, "Opt-out variable")
d.doc.children[1].x = 1
d.version = 1
local z1 = Project.export(z, d, true, nil)
check(not carries(z1), `{mode}: the first ZIP leaves the opted-out face out`)
local p1 = Project.export(z, d, false, nil)
local data = J.decode(p1.text)
local face = Fn.family(data.fonts, FX.optout_family)[1]
print(`{mode}: written weight {J.encode(face and (face.raw.weight or face.weight))}, opt-out {J.encode(data.zeron and data.zeron.typeFontOptOut)}`)
local d2 = open(p1.text, "Opt-out variable, reopened")
local st = d2.doc.fonts and d2.doc.fonts[1] and d2.doc.fonts[1].styles[1]
check(st and st.bundle == false, `{mode}: reopened beside its file, the style still opts out (weight {st and st.weight}, bundle {st and tostring(st.bundle)})`)
d2.doc.children[1].x = 2
d2.version = 1
local z2 = Project.export(z, d2, true, nil)
check(not carries(z2), `{mode}: the reopened design's ZIP still leaves the opted-out face out`)
print(`regress 09 variable opt-out: {passed} passed, {failed} failed`)
