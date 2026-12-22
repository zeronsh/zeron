--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- The export check's cache (design_file_check.wrap) after companion-only changes:
-- with the design's version unchanged, a picture re-linked without a reload
-- or repair, companion texts rewritten in place (as a reload from disk does),
-- and a lane 09 font re-link are never served from the cache, while an
-- export with nothing changed is.
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Text = require("./engine/text")
local J = require("./engine/json")
local z = { json = { encode = J.encode, decode = J.decode } }
Text.use(function(s: string, o: any)
	return #s * o.size * 0.55, o.line_height
end)

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end
local function bind(d: any)
	return Images.links(d.did)
end
local function shader(name: string)
	return "still:" .. name
end
local function asset(r: any, name: string): any
	for _, a in r.assets or {} do
		if a.name == name then
			return a
		end
	end
	return nil
end

local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
local PNG2 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
local doc = {
	version = "2.6",
	children = { { type = "frame", id = "card", width = 200, height = 100, children = {
		{ type = "rectangle", id = "photo", width = 50, height = 50, fill = { type = "image", url = "images/photo.png", mode = "fill" } },
		{ type = "rectangle", id = "fx", width = 50, height = 50, fill = { type = "shader", url = "shaders/glow.glsl" } },
		{ type = "script", id = "chart", scriptUri = "scripts/chart.js", width = 10, height = 10 },
	} } },
}
local text0 = J.encode(doc)
local photo, other = Images.put(PNG), Images.put(PNG2)
local d = Designs.get(Project.import(z, { format = SavedNames.KEY, text = text0, name = "Cache", assets = {
	{ url = "images/photo.png", key = photo.key },
	{ url = "scripts/chart.js", data = "export default 1" },
	{ url = "shaders/glow.glsl", data = "void main(){}" },
} }, J.decode(text0), shader, bind).did)
d.version = 1

local r1 = Project.export(z, d, true, nil)
check(asset(r1, "images/photo.png") and asset(r1, "images/photo.png").key == photo.key, "the ZIP carries the linked picture")
check(asset(r1, "scripts/chart.js") and asset(r1, "scripts/chart.js").text == "export default 1", "and the imported script")

-- nothing changed: served from the cache (an unversioned doc edit is not seen,
-- the version being the document's own change marker)
d.doc.children[1].width = 999
local r2 = Project.export(z, d, true, nil)
check(r2.text == r1.text, "with nothing but an unversioned edit, the cached export is served")
d.doc.children[1].width = 200

-- a picture re-linked without a reload or repair, same count, same version
Images.link(d.did, "images/photo.png", other.key)
local r3 = Project.export(z, d, true, nil)
check(asset(r3, "images/photo.png") and asset(r3, "images/photo.png").key == other.key,
	"a re-linked picture at the same version and link count is seen, not cached")
Images.link(d.did, "images/photo.png", photo.key)
check(asset(Project.export(z, d, true, nil), "images/photo.png").key == photo.key, "and linking it back is seen too")

-- companion texts rewritten in place (a reload from disk with new bytes)
local row = Designs.sql.query(("SELECT sources FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { d.did })[1]
local sources = J.decode(row.sources)
sources["scripts/chart.js"] = "export default 2"
sources["shaders/glow.glsl"] = "void main(){ /* v2 */ }"
Designs.sql.exec(("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET sources = ? WHERE did = ?"), { J.encode(sources), d.did })
local r4 = Project.export(z, d, true, nil)
check(asset(r4, "scripts/chart.js") and asset(r4, "scripts/chart.js").text == "export default 2",
	"a script rewritten in place is seen, not cached")
local glow = asset(r4, "shaders/glow.glsl")
check(glow and glow.text == "void main(){ /* v2 */ }", "a shader rewritten in place is seen, not cached")
local m = asset(r4, "zeron-dependencies.json")
local hashed = false
for _, f in (m and J.decode(m.text).files or {}) do
	hashed = hashed or (f.path == "scripts/chart.js" and f.size == #"export default 2")
end
check(hashed, "the manifest describes the new companion")
local p4 = Project.export(z, d, false, nil)
check(p4.check.version == d.version, "a design file export at the same version is checked afresh as well")

-- a lane 09 font re-link without a reload
local okT, TF = pcall(function() return require("./engine/type_fonts") end)
local FX = require("./fixtures/font_synth")
if okT and type(TF) == "table" and type(TF.get) == "function" and type(TF.export_design_file) == "function" and FX then
	TF.init({ load_font = function() return true end, db = {
		exec = function(q: string, a: any)
			return { await = function()
				return Designs.sql.exec(q, a)
			end }
		end,
		query = function(q: string, a: any)
			return { await = function()
				return Designs.sql.query(q, a)
			end }
		end,
	} }, { hash = require("./engine/design_file_deps").sha256 })
	local fdoc = { version = "2.6", fonts = { { name = FX.family, styles = { { url = "fonts/A.ttf", weight = 400 } } } },
		children = { { type = "text", id = "t", content = "A", fontFamily = FX.family } } }
	local ft = J.encode(fdoc)
	local fd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = ft, name = "Cache fonts",
		assets = { { url = "fonts/A.ttf", data = FX.ttf } } }, J.decode(ft), shader, bind).did)
	fd.version = 1
	local k1 = TF.links(fd.did)["fonts/A.ttf"]
	local k2 = TF.import({ { name = "fonts/B.ttf", base64 = FX.mixed_ttf } }).entries[1].style.key
	local function bytes(r: any): string?
		local a = asset(r, "fonts/A.ttf")
		return a and (a.base64 or (TF.get(a.font or "") or {}).base64)
	end
	check(bytes(Project.export(z, fd, true, nil)) == FX.ttf, "the ZIP carries the font")
	TF.link(fd.did, "fonts/A.ttf", k2)
	check(bytes(Project.export(z, fd, true, nil)) == FX.mixed_ttf, "a font re-linked at the same version is seen, not cached")
	TF.link(fd.did, "fonts/A.ttf", k1)
	check(bytes(Project.export(z, fd, true, nil)) == FX.ttf, "and linking it back is seen too")
else
	print("  cache: font re-link skipped (no lane 09 stored faces)")
end

print(`cache: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
