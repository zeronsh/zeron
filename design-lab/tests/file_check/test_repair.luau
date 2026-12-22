--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Dependency graph, repairs and packaging (audit 150): a project with a
-- linked picture, a broken picture link, a missing shader, a bundled script,
-- a broken component reference and an unknown font; relink, accept and undo
-- without touching the imported bytes; a missing the file format library and its
-- lane 14 materialization; lane 09 font files in a ZIP; unit checks.
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Check = require("./engine/design_file_check")
local Deps = require("./engine/design_file_deps")
local Fid = require("./engine/design_file_fidelity")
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
local function dep(check_: any, key: string): any
	for _, e in check_.deps do
		if e.key == key then
			return e
		end
	end
	return nil
end
local function asset(result: any, name: string): any
	for _, a in result.assets or {} do
		if a.name == name then
			return a
		end
	end
	return nil
end
local function raises(f: () -> (), needle: string): boolean
	local ok, err = pcall(f)
	return not ok and string.find(tostring(err), needle, 1, true) ~= nil
end

-- ── units ───────────────────────────────────────────────────────────────
check(Deps.sha256("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "sha256 of nothing")
check(Deps.sha256("abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "sha256 of abc")
check(Deps.sha256(string.rep("a", 1000)) == "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3", "sha256 across blocks")
check(Deps.safe("images/a.png") == "images/a.png" and Deps.safe("./shaders/x.glsl") == "shaders/x.glsl", "relative paths are safe")
for _, bad in { "../x.png", "/etc/passwd", "a//b", "C:\\x", "images/.hidden", "https://x/y.png", "dir/" } do
	check(Deps.safe(bad) == nil, "unsafe path refused: " .. bad)
end
do
	local items = Deps.scan({
		version = "2.6",
		imports = { ui = ("./ui.lib" .. SavedNames.EXT) },
		variables = { ["font-primary"] = { type = "string", value = { { value = "Inter" }, { value = "Space Mono", theme = { mode = "dark" } } } } },
		children = { { type = "frame", id = "f", children = {
			{ type = "text", id = "t", fontFamily = "$font-primary" },
			{ type = "icon_font", id = "i", iconFontFamily = "lucide", iconFontName = "chevron-down" },
			{ type = "ref", id = "r", ref = "ui:button" },
			{ type = "rectangle", id = "s", fill = { type = "shader", url = "shaders/a.glsl", uniforms = { u_image = "https://cdn.example/t.png" } } },
		} } },
	})
	local keys = {}
	for _, e in items do
		keys[e.key] = e
	end
	check(keys["font:Inter"] and keys["font:Space Mono"], "variable font families are followed through themes")
	check(keys["library:ui"] and keys["library:ui"].uri == ("./ui.lib" .. SavedNames.EXT) and keys["library:ui"].uses[1] == "r", "a library alias carries its uri and users")
	check(keys["icon-library:lucide"] and keys["icon-library:lucide"].names[1] == "chevron-down", "icon sets list their icons")
	check(keys["shader:shaders/a.glsl"] and keys["texture:https://cdn.example/t.png"], "shaders and remote uniform textures")
	check(items[1].kind == "library", "libraries sort first")
end
do
	local sem = Fid.semantic(
		{ version = "2.6", custom = 1, children = { { type = "frame", id = "a", odd = true, children = { { type = "ref", id = "r", ref = "a" } } } } },
		{ version = "2.6", children = { { type = "frame", id = "a", children = { { type = "ref", id = "r", ref = "gone" } } } } })
	check(#sem.meta_lost == 2 and #sem.refs_broken == 1, "dropped fields and a newly broken reference are losses")
	local rep = Fid.report(sem, nil)
	check(rep.status == "lossy" and #rep.losses == 3 and rep.tones[1] == "edit", "the report lists them")
end

-- ── a project with every kind of gap ────────────────────────────────────
local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
local PNG2 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
local doc = {
	version = "2.6",
	children = { { type = "frame", id = "card", width = 200, height = 100, children = {
		{ type = "rectangle", id = "photo", width = 50, height = 50, fill = { type = "image", url = "images/photo.png", mode = "fill" } },
		{ type = "rectangle", id = "lost", width = 50, height = 50, fill = { type = "image", url = "images/missing.png", mode = "fill" } },
		{ type = "rectangle", id = "fx", width = 50, height = 50, fill = { type = "shader", url = "shaders/glow.glsl", uniforms = { u_speed = 1 } } },
		{ type = "script", id = "chart", scriptUri = "scripts/chart.js", width = 10, height = 10 },
		{ type = "ref", id = "use", ref = "ghost" },
		{ type = "text", id = "t", content = "Hi", fontFamily = "Nonexistent Grotesk" },
	} } },
}
local text0 = J.encode(doc)
local photo = Images.put(PNG)
local made = Project.import(z, { format = SavedNames.KEY, text = text0, name = "Gaps", assets = {
	{ url = "images/photo.png", key = photo.key },
	{ url = "scripts/chart.js", data = "export default 1" },
	{ url = "../escape.js", data = "nope" },
} }, J.decode(text0), shader, bind)
local d = Designs.get(made.did)
check(made.images and made.images[1] == "images/missing.png", "import names the missing picture")

local r = Project.export(z, d, true, nil)
local c = r.check
check(dep(c, "image:images/photo.png").status == "linked", "linked picture")
check(dep(c, "image:images/missing.png").status == "missing" and dep(c, "image:images/missing.png").severity == "error", "broken picture link is an error")
check(dep(c, "shader:shaders/glow.glsl").status == "missing", "missing shader")
check(dep(c, "script:scripts/chart.js").status == "bundled", "bundled script")
check(dep(c, "component:ghost").status == "broken", "broken component reference")
check(dep(c, "font:Nonexistent Grotesk").status == "substitute" and dep(c, "font:Nonexistent Grotesk").severity == "warn", "unknown font is a warning")
check(c.blocking == 3 and c.summary.error == 3, "three gaps hold the export back: " .. tostring(c.blocking))
check(r.warnings[1] == "3 dependencies need repair", "the first warning says so: " .. tostring(r.warnings[1]))
check(asset(r, "images/photo.png") and asset(r, "images/photo.png").key == photo.key, "ZIP carries the linked picture")
check(asset(r, "scripts/chart.js") and asset(r, "scripts/chart.js").text == "export default 1", "ZIP carries the script")
check(asset(r, "images/missing.png") == nil, "nothing invented for the missing picture")
local man = J.decode(asset(r, "zeron-dependencies.json").text)
check(man.format == SavedNames.DEPS_FORMAT and #man.dependencies == #c.deps, "ZIP manifest lists the dependency graph")
local plain = Project.export(z, d, false, nil)
check(plain.text == text0 and plain.check.report.status == "passthrough", "an untouched project still exports its original bytes")

-- relink the picture: only the Lab database changes
local other = Images.put(PNG2)
check(raises(function()
	Check.repair(z, d, { action = "relink", url = "images/missing.png", key = "p1-nothing" })
end, "image_put"), "relink refuses an unknown picture key")
check(raises(function()
	Check.repair(z, d, { action = "relink", url = "https://x.example/a.png", key = other.key })
end, "remote"), "relink leaves remote urls alone")
check(raises(function()
	Check.repair(z, d, { action = "relink", url = "../shaders/glow.glsl", kind = "shader", text = "x" })
end, "relative"), "relink refuses paths outside the project")
check(raises(function()
	Check.repair(z, d, { action = "relink", url = "shaders/glow.glsl", kind = "shader", text = string.rep("x", 1048577) })
end, "1 MiB"), "relink refuses oversize text")
local out = Check.repair(z, d, { action = "relink", url = "images/missing.png", key = other.key })
check(out.images and out.undo == 1, "relink records an undo step")
local GLSL = "void main(){ gl_FragColor = vec4(1.0); }\n"
Check.repair(z, d, { action = "relink", url = "shaders/glow.glsl", kind = "shader", text = GLSL })
Check.repair(z, d, { action = "accept", dep = "component:ghost" })
r = Project.export(z, d, true, nil)
c = r.check
check(dep(c, "image:images/missing.png").status == "linked" and dep(c, "shader:shaders/glow.glsl").status == "bundled", "relinked picture and shader")
check(dep(c, "component:ghost").accepted and c.blocking == 0, "accepted gap no longer holds the export back")
check(asset(r, "images/missing.png").key == other.key, "ZIP carries the relinked picture")
local glsl = asset(r, "shaders/glow.glsl")
man = J.decode(asset(r, "zeron-dependencies.json").text)
local listed = nil
for _, f in man.files do
	if f.path == "shaders/glow.glsl" then
		listed = f
	end
end
check(glsl and Deps.sha256(glsl.text) == Deps.sha256(GLSL) and listed and listed.sha256 == Deps.sha256(GLSL), "relinked shader hash in ZIP and manifest")
local orig = Designs.sql.query(("SELECT original FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { d.did })[1].original
check(orig == text0 and Project.export(z, d, false, nil).text == text0, "repairs leave the imported bytes and the document alone")
check(Deps.sha256(text0) == Deps.sha256(J.encode(doc)), "source text unchanged")

-- undo, step by step
Check.repair(z, d, { action = "undo" })
c = Project.export(z, d, true, nil).check
check(not dep(c, "component:ghost").accepted and c.blocking == 1, "undo restores the warning")
Check.repair(z, d, { action = "undo" })
c = Project.export(z, d, true, nil).check
check(dep(c, "shader:shaders/glow.glsl").status == "missing", "undo removes the relinked shader")
Check.repair(z, d, { action = "undo" })
c = Project.export(z, d, true, nil).check
check(dep(c, "image:images/missing.png").status == "missing" and Images.links(d.did)["images/missing.png"] == nil, "undo removes the picture link")
check(dep(c, "script:scripts/chart.js").status == "bundled", "undo leaves imported companions")
check(raises(function()
	Check.repair(z, d, { action = "undo" })
end, "nothing to undo"), "an empty undo stack says so")
check(raises(function()
	Check.repair(z, d, { action = "explode" })
end, "action is"), "unknown actions are refused")
-- a relink over an existing link restores the previous picture on undo
Check.repair(z, d, { action = "relink", url = "images/photo.png", key = other.key })
check(Images.links(d.did)["images/photo.png"] == "img:" .. other.key, "relink replaces a link")
Check.repair(z, d, { action = "undo" })
check(Images.links(d.did)["images/photo.png"] == "img:" .. photo.key, "undo brings the previous picture back")
-- persisted: a fresh read of the state sees the same stack
Check.repair(z, d, { action = "accept", dep = "font:Nonexistent Grotesk" })
check(Check.undo_depth(z, d.did) == 1, "repairs persist in the database")
-- edits after repair: the loss report still compares with the import
d.doc.children[1].x = 40
d.version = 3
local edited = Project.export(z, d, false, nil)
local why_edit = {}
for _, c in Fid.semantic(J.decode(text0), J.decode(edited.text)).changed do
	table.insert(why_edit, `{c.id}: {table.concat(c.keys, ",")}`)
end
check(edited.check.report.status == "edited" and edited.check.report.changed == 1, "loss report after repair counts the edit: " .. edited.check.report.status .. " " .. table.concat(edited.check.report.lines, "; ") .. " (" .. table.concat(why_edit, "; ") .. ")")
-- a reorder inside auto layout, as the editor's Shift+Down does
do
	local kids = d.doc.children[1].children
	kids[1], kids[2] = kids[2], kids[1]
	d.version = 4
	local moved = Project.export(z, d, false, nil)
	check(moved.check.report.status == "edited" and moved.check.report.moved >= 1 and #moved.check.report.losses == 0,
		"a reorder is an edit, not a loss: " .. table.concat(moved.check.report.lines, "; "))
	local zipped = Project.export(z, d, true, nil)
	check(zipped.check.report.status == "edited" and zipped.check.blocking == zipped.check.summary.error, "the ZIP check agrees")
end
-- fail closed: a check that breaks blocks the overwrite instead of passing
do
	local real = Fid.semantic
	Fid.semantic = function()
		error("semantic check exploded")
	end
	d.version = 90
	local broke = Project.export(z, d, false, nil)
	Fid.semantic = real
	check(broke.check.error ~= nil and broke.check.blocking == 1 and not Check.allows(broke.check),
		"a failed check blocks the overwrite")
	check(string.find(broke.warnings[1] or "", "Export check failed", 1, true) == 1, "a failed check says so first")
	d.version = 91
	local again = Project.export(z, d, false, nil)
	check(again.check.error == nil and again.check.report.status == "edited", "a failed check isn't cached")
	d.version = 92
	local fast = Check.quick(function()
		return Project.export(z, d, false, nil)
	end)
	check(fast.check.report.status == "edited" and fast.check.report.visual == nil and type(fast.check.blocking) == "number",
		"the quick check skips only the visual part")
	local full = Project.export(z, d, false, nil)
	check(full.check.report.visual ~= nil, "a quick result isn't served to a full check")
	local okR, Rules = pcall(function()
		return require("./engine/file_rules")
	end)
	if okR then
		local g = Rules.check_gate(broke.check)
		check(g ~= nil and g.blocking >= 1 and string.find(g.issues[1] or "", "Export check failed", 1, true) ~= nil,
			"lane 03's save gate blocks a failed check")
		check(Rules.check_gate(again.check) ~= nil == not Check.allows(again.check), "and agrees on the next one")
	end
	check(not Check.allows(nil) and not Check.allows({}) and not Check.allows({ blocking = 0, error = "x" })
		and not Check.allows({ blocking = "0" }) and Check.allows({ blocking = 0 }), "allows is strict about its input")
end
Project.forget(d.did)
check(#Designs.sql.query(("SELECT did FROM " .. SavedNames.CHECKS_TABLE .. " WHERE did = ?"), { d.did }) == 0, "forgetting a design clears its checks")

-- ── a missing library, then its lane 14 materialization ─────────────────
local libdoc = {
	version = "2.6",
	imports = { ui = ("./kit.lib" .. SavedNames.EXT) },
	children = { { type = "frame", id = "screen", width = 100, height = 100, children = {
		{ type = "ref", id = "btn", ref = "ui:button", x = 4 },
		{ type = "ref", id = "card", ref = "nolib:card", x = 30 },
	} } },
}
local libtext = J.encode(libdoc)
local lm = Project.import(z, { format = SavedNames.KEY, text = libtext, name = "Lib" }, J.decode(libtext), shader, bind)
local ld = Designs.get(lm.did)
local lc = Project.export(z, ld, false, nil).check
check(dep(lc, "library:ui").status == "unloaded" and dep(lc, "library:ui").fixes[1] == "locate", "a library that isn't loaded can be located")
check(dep(lc, "component:nolib:card").status == "broken", "an alias without an import is a broken reference")
ld.doc.children[1].x = 9
ld.version = 1
local lr = Project.export(z, ld, false, nil)
local lout = J.decode(lr.text)
check(lout.imports and lout.imports.ui == ("./kit.lib" .. SavedNames.EXT), "rebuild keeps imports")
local sem = Fid.semantic(libdoc, lout)
check(#sem.refs_broken == 0 and #sem.refs_unresolved == 1 and #sem.changed == 1, "library refs are not reported broken; the earlier gap stays apart")
-- lane 14 links the library: a hidden root that must not become a page
table.insert(ld.doc.children, { type = "frame", id = "lib~ui", name = "Library Kit", enabled = false, locked = true,
	linked = { lid = "L1", rev = 3 }, children = { { type = "frame", id = "ui:button", reusable = true, width = 10, height = 10 } } })
ld.doc.libraries = { L1 = { name = "Kit", prefix = "ui", rev = 3, src = SavedNames.KEY, uri = ("./kit.lib" .. SavedNames.EXT) },
	L2 = { name = "Icons", prefix = "icons", rev = 1, src = SavedNames.KEY, uri = ("./icons.lib" .. SavedNames.EXT) } }
ld.version = 2
lr = Project.export(z, ld, false, nil)
lout = J.decode(lr.text)
local leaked = false
for id in Fid.index(lout).by do
	if id == "lib~ui" or id == "ui:button" then
		leaked = true
	end
end
check(not leaked and #lout.children == 1, "materialized library roots are left out of the design file")
check(lout.imports.ui == ("./kit.lib" .. SavedNames.EXT) and lout.imports.icons == ("./icons.lib" .. SavedNames.EXT), "imports come back by alias, newly linked ones too")
check(dep(lr.check, "library:ui").status == "linked", "a linked library counts as available")
check(lout.children[1].children[1].ref == "ui:button", "instances keep their alias reference")
-- a project ZIP holds no library file: available here, missing from the copy, said before export
do
	local zr = Project.export(z, ld, true, nil)
	local ze = dep(zr.check, "library:ui")
	check(ze and ze.status == "local" and ze.severity == "error" and ze.available == true and ze.fixes[1] == "accept",
		`in a ZIP a linked library is local to the Lab, not in the copy: {ze and ze.status}`)
	check(ze and string.find(Deps.describe(ze), "not in the project ZIP", 1, true) ~= nil, "and the line shown says so")
	check(table.find(zr.check.summary.blocking, "library:ui") ~= nil, "and it waits for the person before the ZIP is written")
end
local reopened = Designs.get(Project.import(z, { format = SavedNames.KEY, text = lr.text }, J.decode(lr.text), shader, bind).did)
local rc = Project.export(z, reopened, false, nil).check
check(dep(rc, "library:ui") and dep(rc, "library:ui").status == "unloaded" and dep(rc, "library:icons"),
	"reopened, the libraries are named again and wait to be located (their components are not in the file)")
check(reopened.doc.libraries and reopened.doc.libraries.L1, "the Lab's library records travel in the file's zeron block")

-- ── font files from lane 09 ─────────────────────────────────────────────
local TypeFonts = require("./engine/type_fonts")
local real09 = type(TypeFonts.export_design_file) == "function"
local Fn = require("./file_check_fonts")
local FLAT = TypeFonts.FLAT_FONTS == true -- lane 09's writer mode (run.sh FILE_CHECK_FLAT_FONTS)
local SYNTH = require("./fixtures/font_synth")
-- lane 09's store holds the bytes under KEY: since 664333e0a its own import
-- (type_font_files, "doc-" keys, real faces only); before, a fonts row
local KEY, FONT = "k1", "AAEAAAAKAIAAAwAgT1MvMg=="
if real09 then
	local function done(v: any)
		return { await = function()
			return v
		end }
	end
	TypeFonts.init({ load_font = function() return true end, db = {
		exec = function(q: string, a: any)
			return done(Designs.sql.exec(q, a))
		end,
		query = function(q: string, a: any)
			return done(Designs.sql.query(q, a))
		end,
	} }, { hash = Deps.sha256 })
	TypeFonts.links("schema")
	if type(TypeFonts.get) == "function" and SYNTH then
		FONT = SYNTH.ttf
		KEY = TypeFonts.import({ { name = "Brand.ttf", base64 = FONT } }).entries[1].style.key
	else
		Designs.sql.exec("INSERT INTO fonts (key, family, weight, italic, data) VALUES (?, ?, ?, ?, ?)", { KEY, "Brand Sans", 400, 0, FONT })
	end
end
local fontdoc = {
	version = "2.6",
	fonts = { { name = "Brand Sans", styles = { { url = "font:" .. KEY, weight = 400 }, { url = "fonts/Missing-700.ttf", weight = 700 } } } },
	children = { { type = "text", id = "t", content = "Brand", fontFamily = "Brand Sans" } },
}
local ftext = J.encode(fontdoc)
local fd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = ftext, name = "Fonts" }, J.decode(ftext), shader, bind).did)
fd.doc.children[1].content = "Brand new"
fd.version = 1
local fz = Project.export(z, fd, true, nil)
local fout = J.decode(fz.text)
check(Fn.in_mode(fout.fonts, FLAT), `the copy's fonts are {if FLAT then "flat (version 2.0.2)" else "grouped"}: {Fn.form(fout.fonts)}`)
local fpath = Fn.url(fout.fonts, "Brand Sans", 1)
local fa = asset(fz, fpath)
check(type(fpath) == "string" and fpath:match("^fonts/") ~= nil and fa ~= nil and (fa.base64 ~= nil or fa.font == KEY),
	"a stored font goes into the ZIP under its relative path: " .. tostring(fpath))
local fcount = 0
for _, a in fz.assets do
	fcount += if a.name == fpath then 1 else 0
end
check(fcount == 1, "the font file is written once")
check(Fn.url(fout.fonts, "Brand Sans", 2) == "fonts/Missing-700.ttf", "a missing font file keeps its reference")
check(dep(fz.check, "font-file:fonts/Missing-700.ttf").status == "missing", "and is reported missing")
check(dep(fz.check, "font-file:" .. fpath).severity == "ok", "the bundled font file is not reported")
local mf = J.decode(asset(fz, "zeron-dependencies.json").text)
local hashed = false
for _, f in mf.files do
	hashed = hashed or (f.path == fpath and f.sha256_base64 == Deps.sha256(FONT))
end
check(hashed, "the manifest hashes the font file's bytes")
local stored = if real09 then fd.doc.fonts else (fd.doc[SavedNames.KEY] and fd.doc[SavedNames.KEY].extra and fd.doc[SavedNames.KEY].extra.fonts)
check(stored and stored[1].styles[1].url == "font:" .. KEY, "the design keeps its font store url (only the export copy is rewritten)")
local fp = Project.export(z, fd, false, nil)
local design_file_url = Fn.url(J.decode(fp.text).fonts, "Brand Sans", 1)
check(dep(fp.check, "font-file:" .. design_file_url).status == "zip" and (real09 or design_file_url == "font:" .. KEY),
	"a design file alone says the font travels in a ZIP: " .. tostring(design_file_url))
check(fz.check.report.losses and #fz.check.report.losses == 0, "rewritten font paths are not losses")

-- ── a design project's font files through lanes 09 and 03 ───────────────────
-- The project brings fonts/Brand.ttf; fonts/Missing.ttf it lacks. Import
-- links the file (TypeFonts.link_assets), the ZIP carries it under its own
-- path with the family named as the document names it, the missing style
-- keeps its reference and blocks the save until accepted, and a reopen from
-- the ZIP's own files gives the same fonts.
local FONT_FILE = require("./fixtures/font_ttf")
-- a stored face's bytes: lane 09's TypeFonts.get (type_font_files), else the older fonts table
local function stored_bytes(key: string): string?
	if type(TypeFonts.get) == "function" then
		local f = TypeFonts.get(key)
		if f then
			return f.base64
		end
	end
	local r = Designs.sql.query("SELECT data FROM fonts WHERE key = ?", { key })[1]
	return r and r.data
end
if real09 and FONT_FILE then
	local okR, Rules = pcall(function()
		return require("./engine/file_rules")
	end)
	TypeFonts.init({ load_font = function() return true end, db = {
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
	} }, { hash = Deps.sha256 })
	local projdoc = {
		version = "2.6",
		fonts = { { name = "Brand Sans", styles = {
			{ url = "fonts/Brand.ttf", weight = 700 },
			{ url = "fonts/Missing.ttf", weight = 400, italic = true },
		} } },
		children = { { type = "frame", id = "f", width = 300, height = 100, children = {
			{ type = "text", id = "t", content = "Brand", fontFamily = "Brand Sans", fontWeight = 700 },
		} } },
	}
	local ptext = J.encode(projdoc)
	local pm = Project.import(z, { format = SavedNames.KEY, text = ptext, name = "Font project",
		assets = { { url = "fonts/Brand.ttf", data = FONT_FILE } } }, J.decode(ptext), shader, bind)
	local pd = Designs.get(pm.did)
	local key = TypeFonts.links(pd.did)["fonts/Brand.ttf"]
	check(type(key) == "string", "the project's font file is linked on import")
	check(pd.doc.fonts and pd.doc.fonts[1].name == "Brand Sans" and pd.doc.fonts[1].styles[1].url == "fonts/Brand.ttf",
		"the design names the family and path as the file does")
	pd.doc.children[1].children[1].content = "Brand edited"
	pd.version = 1
	local pz = Project.export(z, pd, true, nil)
	local pout = J.decode(pz.text)
	check(Fn.in_mode(pout.fonts, FLAT), `the project ZIP's fonts are {if FLAT then "flat (version 2.0.2)" else "grouped"}: {Fn.form(pout.fonts)}`)
	local fam = Fn.family(pout.fonts, "Brand Sans")
	local s1, s2 = fam[1] or {}, fam[2] or {}
	check(#fam == 2 and s1.url == "fonts/Brand.ttf" and s1.weight == 700,
		"the ZIP keeps the family name, path and weight: " .. tostring(#fam) .. " " .. tostring(s1.url))
	check(s2.url == "fonts/Missing.ttf" and s2.italic == true and s2.weight == 400, "the missing style keeps its reference, slant and weight")
	local pa = asset(pz, "fonts/Brand.ttf")
	check(pa ~= nil and pa.font == key, "the font file goes into the ZIP from the store")
	local stored = stored_bytes(key)
	local pmf = J.decode(asset(pz, "zeron-dependencies.json").text)
	local hashed = false
	for _, f in pmf.files do
		hashed = hashed or (stored ~= nil and f.path == "fonts/Brand.ttf" and f.sha256_base64 == Deps.sha256(stored))
	end
	check(hashed and stored == FONT_FILE, "the manifest hashes the stored bytes, which are the project's own")
	local miss = dep(pz.check, "font-file:fonts/Missing.ttf")
	check(miss and miss.status == "missing" and miss.severity == "error" and pz.check.blocking >= 1 and not Check.allows(pz.check),
		"a missing font file blocks the save")
	check(dep(pz.check, "font-file:fonts/Brand.ttf").severity == "ok", "the linked font file does not")
	if okR then
		local g = Rules.check_gate(pz.check)
		local named = false
		for _, i in (g and g.issues or {}) do
			named = named or string.find(i, "fonts/Missing.ttf", 1, true) ~= nil
		end
		check(g ~= nil and g.blocking == pz.check.blocking and named, "lane 03's save gate blocks it and names the file")
	end
	-- reopen from the ZIP's own files, as the archive reader hands them over
	local back_assets = {}
	for _, a in pz.assets do
		if type(a.font) == "string" then
			table.insert(back_assets, { url = a.name, data = stored_bytes(a.font) })
		end
	end
	local rd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = pz.text, name = "Font project again", assets = back_assets },
		J.decode(pz.text), shader, bind).did)
	check(TypeFonts.links(rd.did)["fonts/Brand.ttf"] == key, "reopened, the same font file is linked")
	rd.doc.children[1].x = 1
	rd.version = 1
	local rz = Project.export(z, rd, true, nil)
	local rout = J.decode(rz.text)
	check(Fid.equal(rout.fonts, pout.fonts), "reopened and exported again, the fonts are the same")
	check(#rz.check.report.losses == 0 and dep(rz.check, "font-file:fonts/Missing.ttf").status == "missing",
		"no losses, and the missing style is still reported")
	-- accepting the missing style lets the save through
	Check.repair(z, rd, { action = "accept", dep = "font-file:fonts/Missing.ttf" })
	rd.version = 2
	local ra = Project.export(z, rd, true, nil)
	check(ra.check.summary.error == 0 and ra.check.blocking == 0 and Check.allows(ra.check), "accepted, the save may go ahead")
	if okR then
		check(Rules.check_gate(ra.check) == nil, "and lane 03's gate agrees")
	end
else
	print("  font project round trip: lane 09 not applied or no font file")
end

-- ── components after an edit (lane 13): read through the file format model ─────
-- Whatever form the converter writes (a ref to the variants node with its
-- variant, or a ref to the member), every instance must resolve to the
-- same member with the same overrides, after export and after a reopen.
local compdoc = {
	version = "2.6",
	children = {
		{ type = "frame", id = "screen", x = 0, y = 0, width = 400, height = 300, layout = "vertical", children = {
			{ type = "ref", id = "btn1", ref = "button", variant = { size = "large" } },
			{ type = "ref", id = "btn2", ref = "button", descendants = { label = { content = "Go" } } },
			{ type = "ref", id = "dot1", ref = "dot", width = 16 },
			{ type = "ref", id = "lbl1", ref = "lbl", descendants = {} },
		} },
		{ type = "variants", id = "button", name = "Button", x = 500, reusable = { size = { "small", "large" } }, children = {
			{ type = "frame", id = "btnS", reusable = { size = "small" }, padding = { 4, 8 }, children = { { type = "text", id = "label", content = "Small" } } },
			{ type = "frame", id = "btnL", reusable = { size = "large" }, padding = { 8, 16 }, children = { { type = "text", id = "label2", content = "Large" } } },
		} },
		{ type = "rectangle", id = "dot", x = 500, y = 200, reusable = true, width = 8, height = 8, fill = "#FF00FF" },
		{ type = "text", id = "lbl", x = 500, y = 260, reusable = true, content = "Label", width = 120 },
		{ type = "frame", id = "aside", x = 0, y = 400, width = 100, height = 50 },
	},
}
local function design_file_index(data: any): { [string]: any }
	local by = {}
	local function walk(list_: any)
		for _, n in (if type(list_) == "table" then list_ else {}) do
			if type(n) == "table" then
				if type(n.id) == "string" then
					by[n.id] = n
				end
				walk(n.children)
			end
		end
	end
	walk(data.children)
	return by
end
-- The member an instance shows, by the format's rules: a ref to a variants node
-- picks the child whose axis values match (a missing axis takes the first).
local function member(by: any, inst: any): string?
	local t = by[inst.ref]
	if t and t.type == "variants" and type(t.reusable) == "table" then
		local want = inst.variant or {}
		for _, c in t.children or {} do
			local ok = type(c.reusable) == "table"
			for axis, values in t.reusable do
				ok = ok and c.reusable[axis] == (want[axis] or values[1])
			end
			if ok then
				return c.id
			end
		end
		return nil
	end
	return if t then t.id else nil
end
local function resolved(data: any): any
	local by = design_file_index(data)
	local out = {}
	for _, id in { "btn1", "btn2", "dot1", "lbl1" } do
		local inst = by[id]
		local d = inst and inst.descendants or {}
		out[id] = {
			member = inst and member(by, inst),
			label = d.label and d.label.content,
			width = inst and (inst.width or (d["dot-in"] and d["dot-in"].width)),
			kind = inst and by[member(by, inst) or ""] and by[member(by, inst)].type,
		}
	end
	return out
end
local function same(a: any, b: any): (boolean, string)
	for id, x in a do
		local y = b[id]
		for k, v in x do
			if y[k] ~= v then
				return false, `{id}.{k}: {tostring(v)} vs {tostring(y[k])}`
			end
		end
	end
	return true, ""
end
local ctext = J.encode(compdoc)
local want = resolved(J.decode(ctext))
check(want.btn1.member == "btnL" and want.btn2.member == "btnS" and want.btn2.label == "Go" and want.dot1.width == 16
	and want.dot1.kind == "rectangle" and want.lbl1.kind == "text", "the file format model reads the source as the reference editor does")
local cd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = ctext, name = "Components" }, J.decode(ctext), shader, bind).did)
for _, n in cd.doc.children do
	if n.id == "aside" then
		n.x = 30 -- an unrelated edit forces the rebuild
	end
end
cd.version = 1
local cr = Project.export(z, cd, false, nil)
local cout = J.decode(cr.text)
local ok1, why1 = same(want, resolved(cout))
check(ok1, "after an edit every instance resolves as before " .. why1)
local crep = cr.check.report
check(crep.status == "edited" and #crep.losses == 0 and crep.changed == 1, "the edit is the only change: " .. table.concat(crep.lines, "; "))
local cby = design_file_index(cout)
check(cby.dot and cby.dot.type == "rectangle" and cby.lbl and cby.lbl.type == "text", "reusable rectangle and text stay primitives in the file")
local back = Designs.get(Project.import(z, { format = SavedNames.KEY, text = cr.text, name = "Components again" }, J.decode(cr.text), shader, bind).did)
back.doc.children[1].x = 2
back.version = 1
local cr2 = Project.export(z, back, false, nil)
local ok2, why2 = same(want, resolved(J.decode(cr2.text)))
check(ok2, "reopened and edited again, the same members and overrides " .. why2)
check(#cr2.check.report.losses == 0, "no losses after the reopen")

print(`repair: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
