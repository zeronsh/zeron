--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 03 Files: engine/file_rules.luau and engine/file_link.luau against the
-- real Designs, Files and Images modules over review_support's in-memory db.
-- Run through tests/p03_files_test.py, which assembles a private copy and
-- places this file beside it: luau <copy>/tests/file_link_test.luau

local S = require("./review_support")
local ENGINE = "../design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Files = require(ENGINE .. "files")
local Rules = require(ENGINE .. "file_rules")
local Link = require(ENGINE .. "file_link")

local zeron = S.zeron
S.use("lab")
Designs.init(zeron)
Images.init(zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok

-- ── pure rules ──────────────────────────────────────────────────────────

test("diagnose names each failure and what to do", function()
	local cases = {
		{ ("/x/a" .. SavedNames.EXT .. ": No space left on device (os error 28)"), "diskfull" },
		{ ("/x/a" .. SavedNames.EXT .. ": Permission denied (os error 13)"), "permission" },
		{ ("/x/a" .. SavedNames.EXT .. ": Read-only file system (os error 30)"), "readonly" },
		{ ("/x/a" .. SavedNames.EXT .. ": read-only file"), "readonly" },
		{ ("/x/a" .. SavedNames.EXT .. ": No such file or directory (os error 2)"), "missing" },
		{ ("/x/a" .. SavedNames.EXT .. ": Text file busy (os error 26)"), "locked" },
		{ ("/x/a" .. SavedNames.EXT .. ": Resource busy (os error 16)"), "locked" },
		{ ("/x/a" .. SavedNames.EXT .. ": changed on disk"), "changed" },
		{ ("/x/a" .. SavedNames.EXT .. ": Disk quota exceeded (os error 122)"), "diskfull" },
		{ ("/x/a" .. SavedNames.EXT .. ": File name too long (os error 36)"), "name" },
		{ ("/x/a" .. SavedNames.EXT .. ": Is a directory (os error 21)"), "folder" },
		{ "ui.write_file: a script reads and writes only files the user picked", "grant" },
		{ "images/a.png: already exists", "exists" },
		{ ("/x/a" .. SavedNames.EXT .. ": is a symbolic link"), "link" },
		{ "something odd", "unknown" },
	}
	for _, c in cases do
		eq(Rules.diagnose(c[1]).code, c[2], c[1])
	end
	ok(#Rules.diagnose("x").actions > 0, "unknown errors still offer actions")
	eq(Rules.diagnose({ message = "Permission denied (os error 13)" }).code, "permission", "error tables")
end)

test("names, folders and companions are safe", function()
	eq(Rules.design_file_name("My/Design: v2"), ("My-Design- v2" .. SavedNames.EXT), "separators")
	eq(Rules.design_file_name("  "), ("Untitled design" .. SavedNames.EXT), "empty")
	eq(Rules.design_file_name(("a" .. SavedNames.EXT)), ("a" .. SavedNames.EXT), "no double extension")
	eq(Rules.design_file_name("dots..."), ("dots" .. SavedNames.EXT), "trailing dots")
	ok(#Rules.design_file_name(string.rep("é", 100)) <= 124, "long names cut on a character boundary")
	ok(utf8.len(Rules.design_file_name(string.rep("é", 100))) ~= nil, "valid UTF-8")
	eq(Rules.basename(("/home/u/a b" .. SavedNames.EXT)), ("a b" .. SavedNames.EXT), "basename")
	eq(Rules.dirname(("/home/u/a" .. SavedNames.EXT)), "/home/u", "dirname")
	eq(Rules.dirname(("/a" .. SavedNames.EXT)), "/", "root")
	for _, good in { "images/a.png", "./shaders/x.glsl", "fonts/Inter Var.ttf", "scripts/a.js" } do
		ok(Rules.companion_ok(good), good)
	end
	for _, bad in { "../a.png", "images/../a.png", "images/.hidden", "other/a.png", "images/sub/a.png", "/etc/passwd", "images/a:b", 7 } do
		ok(not Rules.companion_ok(bad), tostring(bad))
	end
	eq(Rules.kind_of("x.DESIGN_FILE"), "design", SavedNames.KEY)
	eq(Rules.kind_of(("x" .. SavedNames.EXT .. ".json")), "design", (SavedNames.EXT_WORD .. ".json"))
	eq(Rules.kind_of("x.woff2"), "font", "font")
	eq(Rules.kind_of("x.webp"), "image", "image")
	eq(Rules.kind_of("x.exe"), nil, "unknown")
	ok(Rules.is_design_file("A.the file format") and not Rules.is_design_file("a.zip"), "is_design_file")
end)

test("export check reduces to blocking problems", function()
	eq(Rules.check_issues(nil), nil, "no check")
	eq(Rules.check_issues({ deps = { { key = "image:a", severity = "ok" } }, report = { status = "clean" }, blocking = 0 }), nil, "clean")
	local c = Rules.check_issues({
		deps = { { key = "font:B", kind = "font", ref = "B", status = "missing", severity = "error" }, { key = "lib:x", kind = "library", ref = "x", status = "missing", severity = "error", accepted = true } },
		report = { status = "lossy", losses = { { kind = "visual", id = "n2", text = "Blur differs" } } },
		blocking = 2,
	})
	eq(c.blocking, 2, "count")
	eq(#c.issues, 1, "accepted dependency left out")
	eq(c.issues[1], "font B, missing", "issue text")
	eq(c.losses[1], "Blur differs", "loss text")
	eq(c.key, "font:B|visual:n2", "stable key")
	local many = {}
	for i = 1, 30 do
		table.insert(many, { key = `f{i}`, kind = "font", ref = `F{i}`, status = "missing", severity = "error" })
	end
	local m = Rules.check_issues({ deps = many })
	eq(#m.issues, 20, "capped")
	eq(m.issues[20], "11 more", "with a count")
	eq(m.blocking, 30, "count from the deps")
	local failed = Rules.check_issues({ error = "boom", blocking = 1, report = { status = "unknown" } })
	eq(failed.issues[1], "Export check failed: boom", "a failed check blocks")
	eq(failed.key, "error", "keyed")
	ok(Rules.check_gate(nil).unavailable, "no check is unavailable")
	eq(Rules.check_gate({ deps = {}, report = { status = "clean" }, blocking = 0 }), nil, "clean passes")
end)

test("recent files and folders", function()
	local list = {}
	for i = 1, 35 do
		list = Rules.recent_touch(list, { path = `/p{i % 3}/f{i}{SavedNames.EXT}`, name = `f{i}`, at = i })
	end
	eq(#list, Rules.RECENT_MAX, "capped")
	eq(list[1].path, ("/p2/f35" .. SavedNames.EXT), "newest first")
	list = Rules.recent_touch(list, { path = ("/p1/f34" .. SavedNames.EXT), name = "again", at = 99 })
	eq(list[1].name, "again", "touch moves to the top")
	local n = 0
	for _, r in list do
		if r.path == ("/p1/f34" .. SavedNames.EXT) then
			n += 1
		end
	end
	eq(n, 1, "no duplicates")
	list = Rules.recent_remove(list, ("/p1/f34" .. SavedNames.EXT))
	eq(list[1].path, ("/p2/f35" .. SavedNames.EXT), "removed")
	local folders = Rules.recent_folders(list, { "/ws" })
	eq(folders[1], "/p2", "folders by recency")
	eq(#folders, 4, "unique folders plus extra")
end)

test("link states and stats", function()
	eq(Rules.state(nil, 3), "local", "no link")
	eq(Rules.state({ synced = 3 }, 3), "saved", "saved")
	eq(Rules.state({ synced = 2 }, 3), "unsaved", "unsaved")
	eq(Rules.state({ synced = 3, conflict = true }, 3), "conflict", "conflict first")
	eq(Rules.state({ synced = 3, error = "x" }, 3), "error", "error")
	ok(not Rules.stat_changed({ size = 10, modified = 1000 }, { exists = true, size = 10, modified = 1000.4 }), "same stat")
	ok(Rules.stat_changed({ size = 10, modified = 1000 }, { exists = true, size = 11, modified = 1000 }), "size")
	ok(Rules.stat_changed({ size = 10, modified = 1000 }, { exists = true, size = 10, modified = 5000 }), "mtime")
	ok(Rules.stat_changed({ size = 10 }, { exists = false }), "gone")
	ok(not Rules.stat_changed({ size = 10 }, nil), "old host")
end)

test("dependency plans never overwrite or escape", function()
	local plan = Rules.deps_plan({
		{ name = "images/a.png", key = "k1", size = 100 },
		{ name = "shaders/s.glsl", text = "void main(){}" },
		{ name = "images/kept.png", key = "k2" },
		{ name = "../x.png", key = "k3" },
	}, { "images/gone.png" }, { ["images/kept.png"] = true })
	eq(#plan.write, 2, "write")
	eq(plan.keep[1], "images/kept.png", "keep existing")
	eq(plan.refused[1], "../x.png", "refuse escapes")
	eq(plan.missing[1], "images/gone.png", "missing listed")
	eq(plan.bytes, 100 + #"void main(){}", "bytes")
end)

test("compare finds layer and page differences by id", function()
	local a = { version = "2.0.2", pages = { { id = "p1", name = "Home" }, { id = "p2", name = "Icons" } }, children = {
		{ id = "f1", type = "frame", name = "Hero", width = 100, children = { { id = "t1", type = "text", content = "Hi" } } },
		{ id = "f2", type = "frame", name = "Old" },
	} }
	local b = { version = "2.0.2", pages = { { id = "p1", name = "Start" } }, children = {
		{ id = "f1", type = "frame", name = "Hero", width = 100, children = { { id = "t1", type = "text", content = "Hello" } } },
		{ id = "f3", type = "frame", name = "New" },
	} }
	local r = Rules.compare(a, b)
	ok(not r.same, "differs")
	eq(r.changed[1], "text", "text change, named by type when unnamed")
	eq(r.added[1], "Old", "only on disk")
	eq(r.removed[1], "New", "only here")
	eq(r.pages.added[1], "Icons", "page only on disk")
	eq(r.pages.renamed[1], "Home", "renamed page")
	ok(Rules.compare(a, a).same, "same")
	eq(Rules.compare(a, a).summary, "No differences", "summary")
end)

-- ── the service ─────────────────────────────────────────────────────────

local served = {}
local events = {}
local function call(name, args)
	local f = assert(served[name], name)
	return f(args or {})
end

local function design_file_of(d)
	return zeron.json.encode({ version = "2.0.2", pages = d.doc.pages, children = d.doc.children })
end

local export_check = nil -- a lane 26 check for the next exports; nil = none at all
local extra_assets = {} -- more project assets for the next exports
local export_text = nil -- a function giving the next exports' text instead of design_file_of
local Library = {
	export = function(d, format)
		return {
			check = export_check,
			text = if export_text then export_text(d) else design_file_of(d), name = d.name, warnings = { "1 linked assets unavailable. Original references retained." },
			assets = if format == (SavedNames.KEY .. "-project") then table.move(extra_assets, 1, #extra_assets, 3, { { name = "images/a.png", key = "k" }, { name = "../evil", text = "x" } }) else nil,
		}
	end,
	import = function(args)
		local doc = zeron.json.decode(args.text)
		local d = Designs.create(args.name, { version = "1.0", pages = doc.pages, children = doc.children })
		return { did = d.did, name = d.name, version = d.version, warnings = {} }
	end,
}
Link.deps = { Designs = Designs, Files = Files, Images = Images, Library = Library }
zeron.folders = function()
	return { await = function()
		return { "/home/u/project", 7 }
	end }
end
Link.install({
	zeron = zeron,
	serve = function(name, f)
		served[name] = f
	end,
	emit = function(name, data)
		table.insert(events, { name = name, data = data })
	end,
	held = function(did)
		return Designs.get(did)
	end,
	tell_changed = function() end,
})

local function paged_doc()
	return {
		version = "1.0",
		pages = { { id = "pa", name = "Home" }, { id = "pb", name = "Icons" } },
		children = {
			{ id = "home", type = "frame", name = "Home", page = "pa", x = 0, y = 0, width = 390, height = 844 },
			{ id = "icon", type = "frame", name = "Icon", page = "pb", x = 0, y = 0, width = 24, height = 24 },
		},
	}
end

local function edit(d, f, label)
	f(d.doc)
	return Designs.commit(d, label or "Edit", "person")
end

test("link, edit, save, fail and recover", function()
	local d = Designs.create("Linked", paged_doc())
	eq(call("file_status", { did = d.did }).state, "local", "starts local")
	local disk = design_file_of(d)
	local st = call("file_link", { did = d.did, path = ("/home/u/a" .. SavedNames.EXT), name = ("a" .. SavedNames.EXT), text = disk, size = #disk, modified = 1000 })
	eq(st.state, "saved", "linked and in sync")
	eq(st.link.folder, "/home/u", "folder shown")
	ok(type(st.link.hash) == "string", "fingerprint kept")
	eq(events[#events].name, "file_status", "status event")

	edit(d, function(doc)
		doc.children[1].name = "Home 2"
	end)
	st = call("file_status", { did = d.did })
	eq(st.state, "unsaved", "an edit leaves the file behind")
	ok(st.dirty, "dirty")

	-- a failed write keeps a recovery copy with the pages and ids
	local prep = call("file_prepare", { did = d.did, reason = "save", path = ("/home/u/a" .. SavedNames.EXT) })
	ok(type(prep.text) == "string" and prep.snapshot, "bytes and a snapshot")
	local fail = call("file_failed", { did = d.did, snapshot = prep.snapshot, error = ("/home/u/a" .. SavedNames.EXT .. ": No space left on device (os error 28)"), path = ("/home/u/a" .. SavedNames.EXT) })
	eq(fail.diagnostic.code, "diskfull", "diagnosed")
	eq(fail.status.state, "error", "error state")
	eq(fail.status.recovery, 1, "one open recovery copy")
	local list = call("file_recovery", { action = "list" }).items
	local found
	for _, it in list do
		if it.did == d.did then
			found = it
		end
	end
	ok(found and found.unsaved and found.snapshots[1].state == "failed", "listed as unsaved with a failed write")
	local got = call("file_recovery", { action = "get", did = d.did, id = prep.snapshot })
	local snapDoc = zeron.json.decode(got.text)
	eq(snapDoc.pages[2].id, "pb", "pages kept in the copy")
	eq(snapDoc.children[2].page, "pb", "root page kept")
	eq(snapDoc.children[1].name, "Home 2", "the unsaved edit is in the copy")

	-- then a good write
	st = call("file_saved", { did = d.did, version = prep.version, path = ("/home/u/a" .. SavedNames.EXT), name = ("a" .. SavedNames.EXT), snapshot = prep.snapshot, text = prep.text, size = #prep.text, modified = 2000 })
	eq(st.state, "saved", "saved")
	eq(st.recovery, 0, "nothing left to recover")
	eq(st.link.error, nil, "error cleared")

	-- the disk changes behind our back
	local same = call("file_check", { did = d.did, text = prep.text })
	ok(same.same, "unchanged disk")
	local other = call("file_check", { did = d.did, text = prep.text .. " " })
	ok(not other.same, "changed disk")
	eq(other.status.state, "conflict", "conflict")
	local cmp = call("file_compare", { did = d.did, text = prep.text })
	ok(cmp.same, "compare same content")
	local bad = call("file_compare", { did = d.did, text = "not json" })
	ok(bad.unreadable, "unreadable disk copy")

	-- autosave and unlink
	eq(call("file_autosave", { did = d.did, on = true }).link.autosave, true, "autosave on")
	local relinked = call("file_saved", { did = d.did, path = ("/home/u/a" .. SavedNames.EXT), text = prep.text })
	eq(relinked.link.autosave, true, "autosave survives a save to the same file")
	eq(call("file_unlink", { did = d.did }).state, "local", "unlinked")
end)

test("restore a recovery copy as one undo step", function()
	local d = Designs.create("Restore", paged_doc())
	local prep = call("file_prepare", { did = d.did, reason = "save" })
	edit(d, function(doc)
		table.remove(doc.children, 2)
	end, "Delete")
	eq(#d.doc.children, 1, "deleted")
	local res = call("file_recovery", { action = "restore", did = d.did, id = prep.snapshot })
	ok(res.restored, "restored")
	eq(#d.doc.children, 2, "both roots back")
	eq(d.doc.children[2].id, "icon", "ids kept")
	eq(d.doc.pages[2].name, "Icons", "pages kept")
	Designs.undo(d)
	eq(#d.doc.children, 1, "undo returns to the state before the restore")
	-- the copy taken before the restore is listed for this design only
	local mine = call("file_recovery", { action = "list", did = d.did }).items[1]
	local localCopy = false
	for _, s in mine.snapshots do
		if s.state == "local" then
			localCopy = true
		end
	end
	ok(localCopy, "the pre-restore copy is restorable")
	for _, it in call("file_recovery", { action = "list" }).items do
		for _, s in it.snapshots do
			ok(s.state ~= "local", "never listed as unsaved work")
		end
	end
	call("file_recovery", { action = "discard", did = d.did })
	local left = 0
	for _, s in (Designs.kv_get("file:recovery:" .. d.did) or {}) do
		if s.state ~= "saved" then
			left += 1
		end
	end
	eq(left, 0, "discarded")
end)

test("restore after the design was deleted makes a new one", function()
	local d = Designs.create("Gone", paged_doc())
	local prep = call("file_prepare", { did = d.did, reason = "save" })
	local did = d.did
	Designs.delete(did)
	local res = call("file_recovery", { action = "restore", did = did, id = prep.snapshot })
	ok(res.created and res.did ~= did, "new design")
	eq(#Designs.get(res.did).doc.children, 2, "content")
end)

test("reload from disk replaces in place, keeps the link and undoes", function()
	local d = Designs.create("Reload", paged_doc())
	local disk = design_file_of(d)
	call("file_link", { did = d.did, path = ("/home/u/r" .. SavedNames.EXT), text = disk })
	local changedDisk = zeron.json.decode(disk)
	changedDisk.children[1].name = "From disk"
	table.insert(changedDisk.pages, { id = "pc", name = "Extra" })
	local text = zeron.json.encode(changedDisk)
	ok(not call("file_check", { did = d.did, text = text }).same, "disk differs")
	local before = #Designs.list()
	local res = call("file_reload", { did = d.did, text = text, size = #text, modified = 3 })
	eq(res.status.state, "saved", "in sync after reload")
	eq(d.doc.children[1].name, "From disk", "content replaced")
	eq(d.doc.children[1].id, "home", "same ids")
	eq(#d.doc.pages, 3, "pages from disk")
	eq(#Designs.list(), before, "the temporary import is gone")
	ok(call("file_check", { did = d.did, text = text }).same, "fingerprint follows the disk")
	Designs.undo(d)
	eq(d.doc.children[1].name, "Home", "undo brings the local version back")
end)

test("save as with dependencies plans companions and refuses escapes", function()
	local d = Designs.create("Deps", paged_doc())
	local prep = call("file_prepare", { did = d.did, assets = true, reason = "save as" })
	eq(#prep.plan.write, 1, "one companion to write")
	eq(prep.plan.refused[1], "../evil", "escape refused")
	eq(#prep.plan.missing, 1, "missing reported")
end)

test("fonts by key with no document permission stay out, a lost one is missing, and the ZIP manifest stays out", function()
	local d = Designs.create("Fonts", paged_doc())
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS fonts (key TEXT PRIMARY KEY, family TEXT, weight INTEGER, italic INTEGER, data TEXT, lh REAL, at INTEGER)")
	Designs.sql.exec("INSERT INTO fonts (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { "fk1", "Kept", 400, 0, "AAEAAA==", 1.2, 0 })
	extra_assets = {
		{ name = "fonts/Kept.ttf", font = "fk1" },
		{ name = "fonts/Lost.ttf", font = "fk-gone" },
		{ name = "zeron-dependencies.json", text = "{}" },
	}
	local prep = call("file_prepare", { did = d.did, assets = true, reason = "save as" })
	extra_assets = {}
	local by = {}
	for _, a in prep.plan.write do
		by[a.name] = a
	end
	eq(by["fonts/Kept.ttf"], nil, "an old row no document style asks for is not copied")
	ok(table.find(prep.plan.missing, "font file fonts/Kept.ttf (left out: no current permission to copy it)") ~= nil, "it is listed as left out")
	eq(by["fonts/Lost.ttf"], nil, "a font with no bytes is never planned as a write")
	ok(table.find(prep.plan.missing, "font file fonts/Lost.ttf") ~= nil, "it is listed as missing")
	eq(by["zeron-dependencies.json"], nil, "lane 26's manifest is not a loose companion")
	eq(table.find(prep.plan.refused, "zeron-dependencies.json"), nil, "nor shown as refused")
end)

test("lane 09's store is used only once installed; an uninstalled one leaves reload and font bytes working", function()
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS fonts (key TEXT PRIMARY KEY, family TEXT, weight INTEGER, italic INTEGER, data TEXT, lh REAL, at INTEGER)")
	Designs.sql.exec("INSERT OR REPLACE INTO fonts (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { "fk1", "Kept", 400, 0, "AAEAAA==", 1.2, 0 })
	Designs.sql.exec("INSERT OR REPLACE INTO fonts (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { "fk-old", "Old", 400, 0, "T0xE", 1.2, 0 })
	local function reload_once(d)
		local disk = design_file_of(d)
		call("file_link", { did = d.did, path = "/home/u/store-" .. d.did .. SavedNames.EXT, text = disk })
		local changed = zeron.json.decode(disk)
		changed.children[1].name = "From disk"
		local text = zeron.json.encode(changed)
		return call("file_reload", { did = d.did, text = text, size = #text, modified = 3 })
	end
	local function font_writes(d, assets)
		extra_assets = assets
		local prep = call("file_prepare", { did = d.did, assets = true, reason = "save as" })
		extra_assets = {}
		local by = {}
		for _, a in prep.plan.write do
			by[a.name] = a.base64
		end
		return by, prep
	end
	-- carried in the plugin but never initialized by lane 09's extension: every call would fail
	local calls = {}
	local function boom(name)
		return function()
			table.insert(calls, name)
			error("type_fonts: not initialized")
		end
	end
	Link.deps.TypeFonts = { get = boom("get"), bundle = boom("bundle"), move_links = boom("move_links") }
	local a = Designs.create("Uninstalled store", paged_doc())
	local okr, res = pcall(reload_once, a)
	ok(okr and res.status.state == "saved", "reload works without lane 09 installed: " .. tostring(okr and res.status.state or res))
	eq(a.doc.children[1].name, "From disk", "and replaces the content")
	local by = font_writes(a, { { name = "fonts/Kept.ttf", font = "fk1" } })
	eq(by["fonts/Kept.ttf"], nil, "an old row with no proven permission is not copied")
	eq(#calls, 0, "the uninitialized store is never called")
	-- installed (lane 09's init sets `hash`): reload moves the links, bytes come from the store first
	local moved = {}
	Link.deps.TypeFonts = {
		hash = function() return "h" end,
		get = function(k) return if k == "fk1" then { base64 = "U1RPUkU=" } else nil end,
		bundle = function() return { { path = "fonts/Kept.ttf", key = "fk1", base64 = "U1RPUkU=" } }, {} end,
		move_links = function(from, to)
			table.insert(moved, { from, to })
			return 0
		end,
	}
	local b = Designs.create("Installed store", paged_doc())
	reload_once(b)
	eq(#moved, 1, "reload moves the font links once")
	eq(moved[1] and moved[1][2], b.did, "to the design")
	local by2 = font_writes(b, { { name = "fonts/Kept.ttf", font = "fk1" }, { name = "fonts/Old.ttf", font = "fk-old" } })
	eq(by2["fonts/Kept.ttf"], "U1RPUkU=", "the store's bytes win")
	eq(by2["fonts/Old.ttf"], nil, "a key the store does not bundle never falls back to the older table")
	Link.deps.TypeFonts = nil
end)

-- ── font permission on loose copies (lanes 09, 26): only current document permission lets bytes out ──
-- Synthetic records: tiny sfnt files with an OS/2 fsType (0 installable, 2 restricted), legacy
-- `fonts` rows left by a partial migration, scoped `-s` copies, and lane 26 assets cached earlier.
local okSfnt, Sfnt = pcall(function() return require(ENGINE .. "type_sfnt") end)
local function sfnt(family, fs)
	local name16 = (string.gsub(family, ".", function(c) return "\0" .. c end))
	local name = string.pack(">I2I2I2", 0, 1, 18) .. string.pack(">I2I2I2I2I2I2", 3, 1, 0x409, 1, #name16, 0) .. name16
	local os2 = string.pack(">I2i2I2I2I2", 4, 500, 400, 5, fs) .. string.rep("\0", 86)
	local tables = { { "OS/2", os2 }, { "name", name } }
	local dir, data = "", ""
	local base = 12 + 16 * #tables
	for _, t in tables do
		while #data % 4 ~= 0 do
			data ..= "\0"
		end
		dir ..= t[1] .. string.pack(">I4I4I4", 0, base + #data, #t[2])
		data ..= t[2]
	end
	return Sfnt.b64(string.pack(">I4I2I2I2I2", 0x00010000, #tables, 32, 1, 0) .. dir .. data)
end
local function font_doc(name, styles)
	local doc = paged_doc()
	doc.fonts = styles
	return Designs.create(name, doc)
end
local function legacy_row(key, b64)
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS fonts (key TEXT PRIMARY KEY, family TEXT, weight INTEGER, italic INTEGER, data TEXT, lh REAL, at INTEGER)")
	Designs.sql.exec("INSERT OR REPLACE INTO fonts (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)", { key, "x", 400, 0, b64, 1.2, 0 })
end
local function prepared(d, assets)
	extra_assets = assets
	local okp, prep = pcall(call, "file_prepare", { did = d.did, assets = true, reason = "save as" })
	extra_assets = {}
	assert(okp, tostring(prep))
	local by = {}
	for _, a in prep.plan.write do
		by[a.name] = a.base64 or a.key or a.text or true
	end
	return by, prep, table.concat(prep.plan.missing, " | ")
end

if okSfnt and type(Sfnt) == "table" and type(Sfnt.b64) == "function" then
	local FREE, LOCKED = sfnt("Free Sans", 0), sfnt("Locked Serif", 2)
	local STYLES = {
		{ name = "Free Sans", styles = { { url = "fonts/Free.ttf", weight = 400 } } },
		{ name = "Locked Serif", styles = { { url = "fonts/Locked.ttf", weight = 400, key = "doc-locked" } } },
		{ name = "Opted Sans", styles = { { url = "fonts/Opted.ttf", weight = 400, bundle = false } } },
	}

	test("fonts: the synthetic records read as installable and restricted", function()
		local f = Sfnt.faces(Sfnt.unb64(FREE))
		local l = Sfnt.faces(Sfnt.unb64(LOCKED))
		eq(f and f[1].bundle, true, "fsType 0 may travel in an editable copy")
		eq(l and l[1].bundle, false, "fsType 2 may not")
	end)

	test("fonts: an installed store's refusal is final; legacy restricted bytes never reach a copy", function()
		legacy_row("doc-locked", LOCKED)
		legacy_row("doc-locked-s", LOCKED)
		Link.deps.TypeFonts = {
			hash = function() return "h" end,
			get = function() return nil end, -- the store refuses (restricted)
			bundle = function() return {}, { { family = "Locked Serif", why = "Restricted licence: not bundled" } } end,
		}
		local d = font_doc("Refused", STYLES)
		local by, _, missing = prepared(d, {
			{ name = "fonts/Locked.ttf", font = "doc-locked" }, -- by the document's key
			{ name = "fonts/Locked-copy.ttf", font = "doc-locked-s" }, -- by the scoped copy's key
		})
		eq(by["fonts/Locked.ttf"], nil, "no bytes by the document's key")
		eq(by["fonts/Locked-copy.ttf"], nil, "none by the scoped key")
		ok(string.find(missing, "Locked", 1, true) ~= nil, "and the copy says what was left out: " .. missing)
		Link.deps.TypeFonts = nil
	end)

	test("fonts: an installed store that raises is final too, even for legacy bytes that look installable", function()
		legacy_row("doc-free", FREE)
		Link.deps.TypeFonts = {
			hash = function() return "h" end,
			get = function() error("type_fonts: database busy") end,
			bundle = function() error("type_fonts: database busy") end,
		}
		local d = font_doc("Store error", STYLES)
		local by, _, missing = prepared(d, { { name = "fonts/Free.ttf", font = "doc-free" } })
		eq(by["fonts/Free.ttf"], nil, "nothing unverified is written")
		ok(string.find(missing, "fonts/Free.ttf", 1, true) ~= nil, "it is listed as left out: " .. missing)
		Link.deps.TypeFonts = nil
	end)

	test("fonts: a stale cached asset for a style the document now opts out of stays out", function()
		Link.deps.TypeFonts = {
			hash = function() return "h" end,
			get = function() return nil end,
			bundle = function() return {}, { { family = "Opted Sans", why = "Not bundled: this document opts out", opt_out = true } } end,
		}
		local d = font_doc("Opted out", STYLES)
		local by = prepared(d, { { name = "fonts/Opted.ttf", base64 = FREE, font = true } }) -- cached before the opt-out
		eq(by["fonts/Opted.ttf"], nil, "the cached bytes are not written")
		Link.deps.TypeFonts = nil
	end)

	test("fonts: with an installed store, allowed fonts are written from the store (control)", function()
		Link.deps.TypeFonts = {
			hash = function() return "h" end,
			get = function() return nil end,
			bundle = function() return { { path = "fonts/Free.ttf", key = "doc-free", base64 = FREE, url = "fonts/Free.ttf" } }, {} end,
		}
		local d = font_doc("Allowed", STYLES)
		local by = prepared(d, { { name = "fonts/Free.ttf", base64 = "U1RBTEU=", font = true } })
		eq(by["fonts/Free.ttf"], FREE, "the store's current bytes, not the cached ones")
		Link.deps.TypeFonts = nil
	end)

	test("fonts: with no store, legacy bytes travel only when proven allowed by the document and the file", function()
		legacy_row("doc-free", FREE)
		legacy_row("doc-locked", LOCKED)
		legacy_row("doc-opted", FREE)
		legacy_row("doc-free-s", FREE)
		legacy_row("doc-stray", FREE)
		Link.deps.TypeFonts = false -- missing or unavailable
		local d = font_doc("No store", STYLES)
		local by, _, missing = prepared(d, {
			{ name = "fonts/Free.ttf", font = "doc-free" }, -- installable, the document asks for it
			{ name = "fonts/Locked.ttf", font = "doc-locked" }, -- restricted bytes
			{ name = "fonts/Opted.ttf", font = "doc-opted" }, -- the document opts out
			{ name = "fonts/Free-scoped.ttf", font = "doc-free-s" }, -- a scoped copy's key
			{ name = "fonts/Stray.ttf", font = "doc-stray" }, -- no style in the document asks for it
			{ name = "fonts/Cached.ttf", base64 = LOCKED, font = true }, -- restricted bytes cached in an asset
		})
		eq(by["fonts/Free.ttf"], FREE, "proven: written (control)")
		eq(by["fonts/Locked.ttf"], nil, "restricted bytes stay out")
		eq(by["fonts/Opted.ttf"], nil, "an opted-out style stays out")
		eq(by["fonts/Free-scoped.ttf"], nil, "a scoped copy never travels")
		eq(by["fonts/Stray.ttf"], nil, "unasked bytes stay out")
		eq(by["fonts/Cached.ttf"], nil, "cached restricted bytes stay out")
		for _, n in { "Locked.ttf", "Opted.ttf", "Free-scoped.ttf", "Stray.ttf", "Cached.ttf" } do
			ok(string.find(missing, n, 1, true) ~= nil, n .. " is listed as left out: " .. missing)
		end
		Link.deps.TypeFonts = nil
	end)

	-- (lane 01) design_file_check's M.env counts anything under fonts/ as a font file (a.font or ^fonts/):
	-- a stale record with no font key and an odd suffix must not pass as an ordinary companion
	test("fonts: a stale record under fonts/ with no font key and a nonstandard suffix is still a font", function()
		local stale = {
			{ name = "fonts/Locked.bin", base64 = LOCKED }, -- restricted bytes, no a.font, no font suffix
			{ name = "fonts/Free.dat", base64 = FREE }, -- installable bytes, but no style asks for this file
			{ name = "fonts/Locked", base64 = LOCKED }, -- no suffix at all
		}
		for _, store in { "installed", "none" } do
			Link.deps.TypeFonts = if store == "installed" then {
				hash = function() return "h" end,
				get = function() return nil end,
				bundle = function() return {}, {} end,
			} else false
			local d = font_doc("Stale " .. store, STYLES)
			local by, _, missing = prepared(d, stale)
			for _, a in stale do
				eq(by[a.name], nil, `{store} store: {a.name} is not written`)
				ok(string.find(missing, a.name .. " (left out", 1, true) ~= nil, `{store} store: {a.name} is listed as left out: {missing}`)
			end
		end
		Link.deps.TypeFonts = nil
	end)
	-- version 2.0.2 flat entries in a stored document (the Lab stores them grouped; read the same way)
	-- and faces sharing one file with conflicting permission: the opt-out wins, in either order.
	test("fonts: with no store, flat document entries are read like grouped ones and a shared file's opt-out wins", function()
		legacy_row("doc-flat", FREE)
		legacy_row("doc-dup", FREE)
		Link.deps.TypeFonts = false
		local orders = {
			{ { name = "Dup Sans", url = "fonts/Dup.ttf", weight = { 100, 900 } }, { name = "Dup Sans", styles = { { url = "fonts/Dup.ttf", weight = 700, bundle = false } } } },
			{ { name = "Dup Sans", styles = { { url = "fonts/Dup.ttf", weight = 700, bundle = false } } }, { name = "Dup Sans", url = "fonts/Dup.ttf", style = "italic" } },
		}
		for i, dup in orders do
			local fonts = { { name = "Flat Sans", url = "fonts/Flat.ttf", style = "italic", weight = { 100, 900 }, axes = { { tag = "wght", start = 100, ["end"] = 900 } } } }
			table.move(dup, 1, #dup, 2, fonts)
			local d = font_doc("Flat stored " .. i, fonts)
			local by, _, missing = prepared(d, {
				{ name = "fonts/Flat.ttf", font = "doc-flat" },
				{ name = "fonts/Dup.ttf", font = "doc-dup" },
			})
			eq(by["fonts/Flat.ttf"], FREE, `order {i}: a flat entry's installable file is proven (control)`)
			eq(by["fonts/Dup.ttf"], nil, `order {i}: a file one face opts out of stays out`)
			ok(string.find(missing, "fonts/Dup.ttf (left out", 1, true) ~= nil, `order {i}: and is listed: {missing}`)
		end
		Link.deps.TypeFonts = nil
	end)

	-- The font list is read up to 4096 entry slots and 4096 style slots. Past that bound the
	-- document's permission is incomplete: an allowed face early and its file's opt-out late must
	-- never pass as permission. Exactly at the bound everything is read.
	local DUP_OK = { name = "Dup Sans", url = "fonts/Dup.ttf" }
	local DUP_OUT = { name = "Dup Sans", styles = { { url = "fonts/Dup.ttf", weight = 700, bundle = false } } }
	local function fillers(n)
		local t = {}
		for i = 1, n do
			t[i] = { name = "Fill", url = "fonts/Fill.ttf" }
		end
		return t
	end
	local function filler_styles(n)
		local t = {}
		for i = 1, n do
			t[i] = { url = "fonts/Fill.ttf", weight = 400 }
		end
		return t
	end
	local INCOMPLETE = "font permissions (incomplete"
	local function dup_case(label, fonts, store)
		legacy_row("doc-dup", FREE)
		Link.deps.TypeFonts = store or false
		local d = font_doc(label, fonts)
		local by, _, missing = prepared(d, { { name = "fonts/Dup.ttf", font = "doc-dup" }, { name = "images/stray.bin", base64 = FREE } })
		Link.deps.TypeFonts = nil
		return by, missing
	end

	test("fonts: 4097 flat entries with an allowed face first and its file's opt-out last: left out, said", function()
		for _, late in { DUP_OUT, { name = "Dup Sans", url = "fonts/Dup.ttf", weight = 700, bundle = false } } do
			local fonts = fillers(4097)
			fonts[1], fonts[4097] = DUP_OK, late
			local by, missing = dup_case("Flat overflow", fonts)
			eq(by["fonts/Dup.ttf"], nil, "nothing proven from a list read only in part")
			ok(string.find(missing, INCOMPLETE, 1, true) ~= nil, "the copy says the permission data is incomplete: " .. string.sub(missing, 1, 300))
			ok(string.find(missing, "fonts/Dup.ttf (left out", 1, true) ~= nil, "and lists the file")
			eq(by["images/stray.bin"], nil, "an asset that is not plainly a picture, shader or script counts as a font then")
			ok(by["images/a.png"] ~= nil, "a picture still goes")
		end
	end)

	test("fonts: a grouped family past 4096 styles, and malformed slots, are incomplete too", function()
		local styles = filler_styles(4097)
		styles[1] = { url = "fonts/Dup.ttf", weight = 400 }
		styles[4097] = { url = "fonts/Dup.ttf", weight = 700, bundle = false }
		local by, missing = dup_case("Grouped overflow", { { name = "Dup Sans", styles = styles } })
		eq(by["fonts/Dup.ttf"], nil, "grouped overflow: left out")
		ok(string.find(missing, INCOMPLETE, 1, true) ~= nil, "grouped overflow: said")
		-- slots that are no style still count toward the bound, so a scan stays short
		local junk = {}
		for i = 1, 5000 do
			junk[i] = if i % 2 == 0 then i else "x"
		end
		local by2, missing2 = dup_case("Malformed overflow", { DUP_OK, { name = "Junk", styles = junk }, DUP_OUT })
		eq(by2["fonts/Dup.ttf"], nil, "malformed overflow: left out")
		ok(string.find(missing2, INCOMPLETE, 1, true) ~= nil, "malformed overflow: said")
		-- more entry slots than the bound, however malformed: incomplete
		local many = {}
		for i = 1, 4200 do
			many[i] = i
		end
		many[1] = DUP_OK
		local by3, missing3 = dup_case("Many slots", many)
		eq(by3["fonts/Dup.ttf"], nil, "4200 entry slots: left out")
		ok(string.find(missing3, INCOMPLETE, 1, true) ~= nil, "4200 entry slots: said")
	end)

	test("fonts: exactly at the bound the list is whole: the allowed face is copied and a last opt-out still counts", function()
		local flat = fillers(4096)
		flat[1] = DUP_OK
		local by, missing = dup_case("Flat 4096", flat)
		eq(by["fonts/Dup.ttf"], FREE, "4096 flat entries: proven (control)")
		ok(string.find(missing, INCOMPLETE, 1, true) == nil, "4096 flat entries: no warning")
		eq(by["images/stray.bin"], FREE, "4096 flat entries: an odd companion goes as before (control)")
		local styles = filler_styles(4096)
		styles[1] = { url = "fonts/Dup.ttf", weight = 400 }
		local by2, missing2 = dup_case("Grouped 4096", { { name = "Dup Sans", styles = styles } })
		eq(by2["fonts/Dup.ttf"], FREE, "4096 grouped styles: proven (control)")
		ok(string.find(missing2, INCOMPLETE, 1, true) == nil, "4096 grouped styles: no warning")
		local last = fillers(4096)
		last[1], last[4096] = DUP_OK, DUP_OUT -- 4096 entries, 1 style slot
		local by3, missing3 = dup_case("Opt-out at 4096", last)
		eq(by3["fonts/Dup.ttf"], nil, "an opt-out at entry 4096 is read")
		ok(string.find(missing3, INCOMPLETE, 1, true) == nil, "and the list is whole")
	end)

	test("fonts: with lane 09's store an incomplete list still copies only what the store allows, and says so", function()
		local fonts = fillers(4097)
		fonts[1], fonts[4097] = DUP_OK, DUP_OUT
		local by, missing = dup_case("Store overflow", fonts, {
			hash = function() return "h" end,
			get = function() return nil end,
			bundle = function() return { { path = "fonts/Free.ttf", key = "doc-free", base64 = FREE, url = "fonts/Free.ttf" } }, {} end,
		})
		eq(by["fonts/Free.ttf"], FREE, "the store's answer is final (control)")
		eq(by["fonts/Dup.ttf"], nil, "cached or legacy bytes stay out")
		eq(by["images/stray.bin"], nil, "an unplain asset counts as a font")
		ok(string.find(missing, INCOMPLETE, 1, true) ~= nil, "said")
	end)

	-- The note says which bound stopped the scan and what that means for the copy. Either bound can
	-- be hit with no face at all (empty families, malformed slots), so it never claims the design
	-- names more than 4096 faces; the rest was only not read.
	local OLD_FACES = "names more than"
	local ENTRIES_CUT = "font list goes on past 4096 entries and only the first 4096 were read"
	local STYLES_CUT = "more than 4096 style slots between them and only the first 4096 were read"
	local function perm_line(missing)
		return string.match(missing, "font permissions %(incomplete[^|]*") or ""
	end
	local function said(label, missing, want, store)
		local line = perm_line(missing)
		ok(line ~= "", `{label}: the copy says the permission data is incomplete: {string.sub(missing, 1, 300)}`)
		ok(string.find(line, want, 1, true) ~= nil, `{label}: names the bound that stopped the scan: {line}`)
		ok(string.find(line, OLD_FACES, 1, true) == nil, `{label}: does not claim the design names more faces: {line}`)
		ok(string.find(line, "may hold no font face", 1, true) ~= nil, `{label}: says the rest may hold no face: {line}`)
		ok(string.find(line, "opt-out after that point could not be seen", 1, true) ~= nil, `{label}: says why it matters: {line}`)
		local kept = if store then "only font files the font store allows are copied" else "no font file is copied"
		ok(string.find(line, kept, 1, true) ~= nil, `{label}: says what is copied ({kept}): {line}`)
		ok(string.find(line, "treated as a font", 1, true) ~= nil, `{label}: says unplain files count as fonts: {line}`)
	end

	test("fonts: an incomplete-permission note names the bound hit, also with no face past it, and never claims more faces", function()
		-- empty families over the entry bound: no face after the first entry at all
		local empty = {}
		for i = 1, 4200 do
			empty[i] = { name = "Empty", styles = {} }
		end
		empty[1] = DUP_OK
		local by, missing = dup_case("Empty families", empty)
		eq(by["fonts/Dup.ttf"], nil, "empty families over the bound: still left out")
		said("empty families over 4096 entries", missing, ENTRIES_CUT)
		-- malformed entry slots only, not even the allowed face: zero faces in the list
		local junk = {}
		for i = 1, 4200 do
			junk[i] = if i % 2 == 0 then i else "x"
		end
		local by2, missing2 = dup_case("Malformed only", junk)
		eq(by2["fonts/Dup.ttf"], nil, "a list of only malformed slots over the bound: the file stays out")
		eq(by2["images/stray.bin"], nil, "and an unplain asset counts as a font")
		said("malformed slots only, zero faces", missing2, ENTRIES_CUT)
		-- one grouped family whose styles are all malformed: the style bound, zero faces
		local styles = {}
		for i = 1, 5000 do
			styles[i] = if i % 2 == 0 then i else "x"
		end
		local by3, missing3 = dup_case("Malformed styles", { DUP_OK, { name = "Junk", styles = styles }, DUP_OUT })
		eq(by3["fonts/Dup.ttf"], nil, "malformed styles over the bound: left out")
		said("malformed styles, zero faces among them", missing3, STYLES_CUT)
		-- styles overflow across families: three families of 1500 styles each, only 4 entries
		local fams = { DUP_OK }
		for f = 1, 3 do
			fams[f + 1] = { name = `Fam{f}`, styles = filler_styles(1500) }
		end
		local by4, missing4 = dup_case("Cumulative styles", fams)
		eq(by4["fonts/Dup.ttf"], nil, "4500 style slots across 3 families: left out")
		said("grouped styles over the bound across families", missing4, STYLES_CUT)
		ok(string.find(perm_line(missing4), ENTRIES_CUT, 1, true) == nil, "4 entries: the entry bound is not blamed")
		-- one grouped family past 4096 real styles
		local big = filler_styles(4097)
		big[1] = { url = "fonts/Dup.ttf", weight = 400 }
		local by5, missing5 = dup_case("Grouped real overflow", { { name = "Dup Sans", styles = big } })
		eq(by5["fonts/Dup.ttf"], nil, "4097 real styles in one family: left out")
		said("4097 real grouped styles", missing5, STYLES_CUT)
		-- a real over-limit list: 4097 flat faces
		local real = fillers(4097)
		real[1] = DUP_OK
		local by6, missing6 = dup_case("Real overflow", real)
		eq(by6["fonts/Dup.ttf"], nil, "4097 real faces: left out")
		said("4097 real flat faces", missing6, ENTRIES_CUT)
		-- with lane 09's store the note says the store decides
		local by7, missing7 = dup_case("Store empty families", empty, {
			hash = function() return "h" end,
			get = function() return nil end,
			bundle = function() return { { path = "fonts/Free.ttf", key = "doc-free", base64 = FREE, url = "fonts/Free.ttf" } }, {} end,
		})
		eq(by7["fonts/Free.ttf"], FREE, "store: its answer is final (control)")
		eq(by7["fonts/Dup.ttf"], nil, "store: cached bytes stay out")
		said("store, empty families over 4096 entries", missing7, ENTRIES_CUT, true)
		-- exactly at the bound: no note (control)
		local exact = {}
		for i = 1, 4096 do
			exact[i] = { name = "Empty", styles = {} }
		end
		exact[1] = DUP_OK
		local by8, missing8 = dup_case("Exact empty", exact)
		eq(by8["fonts/Dup.ttf"], FREE, "4096 entries, mostly empty families: whole, proven (control)")
		eq(perm_line(missing8), "", "and no note")
	end)
else
	print("     note: engine/type_sfnt missing in this plugin: font permission cases skipped")
end

-- ── version 2.0.2 flat `fonts` in a loose copy (lanes 09, 26): urls pointed at the files beside it ──
local DESIGN_FILE_FONT_KEYS = { name = true, url = true, style = true, weight = true, axes = true }
local LAB_FONTS = {
	{ name = "Brand", styles = {
		{ url = "font:doc-vf", weight = 400, axes = { { tag = "wght", start = 100, ["end"] = 900 } } },
		{ url = "font:doc-it", weight = 400, italic = true },
		{ url = "font:doc-vf", weight = 700, bundle = false }, -- the same file, this face opted out
	} },
	{ name = "Gone", styles = { { url = "fonts/Gone.ttf", weight = 400 } } },
	{ name = "Opted", styles = { { url = "font:doc-op", weight = 400, bundle = false } } },
}
local VF, IT = "VkYtQllURVM=", "SVQtQllURVM="
local function flat_store()
	return {
		hash = function() return "h" end,
		get = function() return nil end,
		bundle = function()
			return {
				{ path = "fonts/Brand-VF.ttf", key = "doc-vf", base64 = VF, url = "font:doc-vf" },
				{ path = "fonts/Brand-Italic.ttf", key = "doc-it", base64 = IT, url = "font:doc-it" },
			}, {
				{ family = "Gone", weight = 400, why = "missing" },
				{ family = "Brand", weight = 700, why = "Not bundled: this document opts out", opt_out = true },
				{ family = "Opted", weight = 400, why = "Not bundled: this document opts out", opt_out = true },
			}
		end,
	}
end
local OPTOUT = { { url = "font:doc-vf", weight = 700, italic = false }, { url = "font:doc-op", weight = 400, italic = false } }
local SHAPES = {
	flat = { -- what lane 09 writes with FLAT_FONTS on (design_file_listed_fonts)
		{ name = "Brand", url = "font:doc-vf", weight = { 100, 900 }, axes = { { tag = "wght", start = 100, ["end"] = 900 } } },
		{ name = "Brand", url = "font:doc-it", style = "italic" },
		{ name = "Brand", url = "font:doc-vf", weight = 700 },
		{ name = "Gone", url = "fonts/Gone.ttf" },
		{ name = "Opted", url = "font:doc-op" },
	},
	grouped = { -- what it writes today (and earlier Lab builds wrote)
		{ name = "Brand", styles = {
			{ url = "font:doc-vf", weight = 400, axes = { { tag = "wght", start = 100, ["end"] = 900 } } },
			{ url = "font:doc-it", weight = 400, italic = true },
			{ url = "font:doc-vf", weight = 700 },
		} },
		{ name = "Gone", styles = { { url = "fonts/Gone.ttf", weight = 400 } } },
		{ name = "Opted", styles = { { url = "font:doc-op", weight = 400 } } },
	},
}
local function copy_of(fonts)
	return function(d)
		return zeron.json.encode({ version = "2.10", pages = d.doc.pages, children = d.doc.children, fonts = fonts, zeron = { typeFontOptOut = OPTOUT } })
	end
end
local function faces_of(fonts)
	local out = {}
	for _, e in fonts do
		if type(e) == "table" and type(e.url) == "string" then
			table.insert(out, e)
		elseif type(e) == "table" and type(e.styles) == "table" then
			for _, st in e.styles do
				table.insert(out, st)
			end
		end
	end
	return out
end

for _, shape in { "flat", "grouped" } do
	test(`fonts: {shape} entries in a loose copy point at the files beside it; weight pairs, italic, axes and opt-outs kept`, function()
		Link.deps.TypeFonts = flat_store()
		export_text = copy_of(SHAPES[shape])
		local d = font_doc("the file format fonts " .. shape, LAB_FONTS)
		local by, prep, missing = prepared(d, {})
		export_text = nil
		Link.deps.TypeFonts = nil
		eq(by["fonts/Brand-VF.ttf"], VF, "the variable file is written beside the copy")
		eq(by["fonts/Brand-Italic.ttf"], IT, "the italic one too")
		local wrote = 0
		for k in by do
			if string.match(k, "^fonts/") then
				wrote += 1
			end
		end
		eq(wrote, 2, "no file for the opted-out or missing faces")
		ok(string.find(missing, "font Gone", 1, true) ~= nil, "the missing face is listed: " .. missing)
		local data = zeron.json.decode(prep.text)
		local faces = faces_of(data.fonts)
		eq(#faces, 5, "every face is kept")
		eq(faces[1].url, "fonts/Brand-VF.ttf", "the variable face points at its file")
		eq(faces[2].url, "fonts/Brand-Italic.ttf", "the italic face at its file")
		eq(faces[3].url, "fonts/Brand-VF.ttf", "the opted-out face sharing the file moves with it")
		eq(faces[4].url, "fonts/Gone.ttf", "a missing face's reference is kept")
		eq(faces[5].url, "font:doc-op", "an opted-out face with no file is not pointed anywhere")
		if shape == "flat" then
			eq(#data.fonts, 5, "still one entry per face")
			eq(type(faces[1].weight) == "table" and faces[1].weight[1] == 100 and faces[1].weight[2] == 900, true, "the weight pair is kept")
			eq(faces[2].style, "italic", "italic stays the format's style")
			eq(faces[3].weight, 700, "a plain weight stays")
			for i, e in data.fonts do
				for k in e do
					ok(DESIGN_FILE_FONT_KEYS[k] == true, `entry {i} has only the format's keys, not {k}`)
				end
			end
		else
			eq(#data.fonts, 3, "still grouped by family")
			eq(faces[2].italic, true, "italic kept")
		end
		eq(faces[1].axes and faces[1].axes[1].tag, "wght", "axes kept")
		local oo = data.zeron.typeFontOptOut
		eq(oo[1].url, "fonts/Brand-VF.ttf", "the opted-out face's entry follows its file, so a reopen still matches it")
		eq(oo[1].weight, 700, "the exact face: weight")
		eq(oo[1].italic, false, "and italic")
		eq(oo[2].url, "font:doc-op", "an opt-out with no written file is unchanged")
		ok(prep.hash ~= nil, "the copy's own fingerprint")
	end)
end

test("fonts: mixed, malformed and conflicting font entries in a copy: only what lane 09 reads is rewritten", function()
	Link.deps.TypeFonts = flat_store()
	local fonts = {
		{ name = "A", url = "font:doc-vf" }, -- flat
		{ name = "A", styles = { { url = "font:doc-it" }, { url = "font:doc-vf", weight = 700 } } }, -- grouped, same family
		{ name = "C", url = "font:doc-it", styles = { { url = "font:doc-vf" } } }, -- both: a face, its styles ignored
		{ url = "font:doc-vf" }, -- no name: every reader skips it
		{ name = 7, url = "font:doc-vf" },
		{ name = "D", url = 12, styles = { { url = "font:doc-it" } } }, -- a non-string url: its styles
		{ name = "E", styles = "font:doc-vf" },
		{ name = "F", url = "font:doc-vf ", weight = "heavy", style = 3, axes = "x" }, -- not the same url
		"font:doc-vf",
		3,
	}
	export_text = copy_of(fonts)
	local d = font_doc("Mixed fonts", LAB_FONTS)
	local by, prep = prepared(d, {})
	local data = zeron.json.decode(prep.text)
	local f = data.fonts
	eq(by["fonts/Brand-VF.ttf"], VF, "the files are written")
	eq(f[1].url, "fonts/Brand-VF.ttf", "a flat face")
	eq(f[2].styles[1].url, "fonts/Brand-Italic.ttf", "grouped styles")
	eq(f[2].styles[2].url, "fonts/Brand-VF.ttf", "grouped, the same file twice")
	eq(f[3].url, "fonts/Brand-Italic.ttf", "an entry with a url is a face")
	eq(f[3].styles[1].url, "font:doc-vf", "the styles beside it are not read, so not rewritten")
	eq(f[4].url, "font:doc-vf", "no name: left as written")
	eq(f[5].url, "font:doc-vf", "a name that is not a string: left")
	eq(f[6].url, 12, "a non-string url stays")
	eq(f[6].styles[1].url, "fonts/Brand-Italic.ttf", "and its styles are the faces")
	eq(f[7].styles, "font:doc-vf", "styles that are not a list stay")
	eq(f[8].url, "font:doc-vf ", "only exact urls are rewritten")
	eq(f[9], "font:doc-vf", "a string entry stays")
	eq(f[10], 3, "a number entry stays")
	-- a `fonts` that is not a list: nothing rewritten, nothing breaks, the files still listed
	export_text = function(dd)
		return zeron.json.encode({ version = "2.10", children = dd.doc.children, fonts = { brand = { name = "A", url = "font:doc-vf" } } })
	end
	local by2, prep2 = prepared(d, {})
	eq(zeron.json.decode(prep2.text).fonts.brand.url, "font:doc-vf", "an object is not a fonts list")
	eq(by2["fonts/Brand-VF.ttf"], VF, "the file beside it is still written")
	export_text = nil
	Link.deps.TypeFonts = nil
end)

-- A copy whose font list or opt-out list is longer than the bound is not rewritten at all: a face
-- or opt-out past it would keep the old url and silently come apart from its match.
local function long_copy(fonts, optout)
	return function(d)
		return zeron.json.encode({ version = "2.10", children = d.doc.children, fonts = fonts, zeron = { typeFontOptOut = optout } })
	end
end
local function flat_fill(n)
	local t = {}
	for i = 1, n do
		t[i] = { name = "Fill", url = "fonts/Fill.ttf" }
	end
	return t
end
local function oo_fill(n)
	local t = {}
	for i = 1, n do
		t[i] = { url = "fonts/Fill.ttf", weight = 400, italic = false }
	end
	return t
end
local NOT_UPDATED = "font references (not updated"
local function rewrite_case(fonts, optout)
	Link.deps.TypeFonts = flat_store()
	export_text = long_copy(fonts, optout)
	local d = font_doc("Long copy", LAB_FONTS)
	local by, prep, missing = prepared(d, {})
	export_text = nil
	Link.deps.TypeFonts = nil
	return by, zeron.json.decode(prep.text), missing, prep
end

test("fonts: a copy with more than 4096 font entries is not rewritten, so its opt-outs stay matched, and says so", function()
	local fonts = flat_fill(4097)
	fonts[1] = { name = "Brand", url = "font:doc-vf" }
	fonts[4097] = { name = "Brand", url = "font:doc-vf", weight = 700 } -- the opted-out face, past the bound
	local by, data, missing, prep = rewrite_case(fonts, { { url = "font:doc-vf", weight = 700, italic = false } })
	eq(data.fonts[1].url, "font:doc-vf", "the first face is left as written")
	eq(data.fonts[4097].url, "font:doc-vf", "so is the face past the bound")
	eq(data.zeron.typeFontOptOut[1].url, "font:doc-vf", "and its opt-out still names the same url")
	ok(string.find(missing, NOT_UPDATED, 1, true) ~= nil, "the copy says its references were not updated: " .. string.sub(missing, 1, 300))
	eq(by["fonts/Brand-VF.ttf"], VF, "the allowed file is still written beside it")
	ok(prep.hash ~= nil, "fingerprinted")
end)

test("fonts: an opt-out list longer than 4096 entries stops the rewrite too", function()
	local optout = oo_fill(4097)
	optout[4097] = { url = "font:doc-vf", weight = 700, italic = false }
	local _, data, missing = rewrite_case(SHAPES.flat, optout)
	eq(data.fonts[1].url, "font:doc-vf", "faces left as written")
	eq(data.fonts[3].url, "font:doc-vf", "the opted-out face too")
	eq(data.zeron.typeFontOptOut[4097].url, "font:doc-vf", "matching its opt-out past the bound")
	ok(string.find(missing, NOT_UPDATED, 1, true) ~= nil, "said")
end)

test("fonts: exactly 4096 font entries and 4096 opt-outs are rewritten together (control)", function()
	local fonts = flat_fill(4096)
	fonts[1] = { name = "Brand", url = "font:doc-vf" }
	fonts[4096] = { name = "Brand", url = "font:doc-vf", weight = 700 }
	local optout = oo_fill(4096)
	optout[4096] = { url = "font:doc-vf", weight = 700, italic = false }
	local _, data, missing = rewrite_case(fonts, optout)
	eq(data.fonts[1].url, "fonts/Brand-VF.ttf", "the first face points at its file")
	eq(data.fonts[4096].url, "fonts/Brand-VF.ttf", "the last face too")
	eq(data.zeron.typeFontOptOut[4096].url, "fonts/Brand-VF.ttf", "and the last opt-out with it")
	eq(data.fonts[2].url, "fonts/Fill.ttf", "others untouched")
	ok(string.find(missing, NOT_UPDATED, 1, true) == nil, "no warning")
end)

-- The not-updated note names the list that was cut and why the rewrite stopped. The opt-out list
-- alone can stop it, so the note must not then blame the font list.
local OLD_LONGER = "font list is longer than"
local FONTS_CUT_RW = "font list goes on past 4096 entries and only the first 4096 were read"
local STYLES_CUT_RW = "more than 4096 style slots between them and only the first 4096 were read"
local OO_CUT_RW = "font opt-out list (typeFontOptOut) goes on past 4096 entries and only the first 4096 were read"
local function rw_line(missing)
	return string.match(missing, "font references %(not updated[^|]*") or ""
end
local function rw_said(label, missing, want, not_want)
	local line = rw_line(missing)
	ok(line ~= "", `{label}: the copy says its references were not updated: {string.sub(missing, 1, 300)}`)
	for _, w in want do
		ok(string.find(line, w, 1, true) ~= nil, `{label}: names {w}: {line}`)
	end
	for _, w in not_want do
		ok(string.find(line, w, 1, true) == nil, `{label}: does not say {w}: {line}`)
	end
	ok(string.find(line, OLD_LONGER, 1, true) == nil, `{label}: not the old "font list is longer" claim: {line}`)
	ok(string.find(line, "would keep its old url and lose its match", 1, true) ~= nil, `{label}: says why: {line}`)
	ok(string.find(line, "every font reference keeps its old url", 1, true) ~= nil, `{label}: says what was not rewritten: {line}`)
end

test("fonts: an opt-out list alone over 4096 stops the rewrite, and the note blames that list, not the font list", function()
	local optout = oo_fill(4097)
	optout[4097] = { url = "font:doc-vf", weight = 700, italic = false }
	local by, data, missing = rewrite_case(SHAPES.flat, optout)
	eq(#data.fonts, 5, "a five-face font list")
	eq(data.fonts[1].url, "font:doc-vf", "faces left as written")
	eq(data.zeron.typeFontOptOut[4097].url, "font:doc-vf", "the late opt-out still matches")
	eq(by["fonts/Brand-VF.ttf"], VF, "the allowed file is still written beside it")
	rw_said("opt-out list only", missing, { OO_CUT_RW }, { FONTS_CUT_RW, STYLES_CUT_RW })
	-- exactly 4096 opt-outs with the same five faces: rewritten, no note (control)
	local exact = oo_fill(4096)
	exact[4096] = { url = "font:doc-vf", weight = 700, italic = false }
	local _, data2, missing2 = rewrite_case(SHAPES.flat, exact)
	eq(data2.fonts[1].url, "fonts/Brand-VF.ttf", "4096 opt-outs: rewritten (control)")
	eq(data2.zeron.typeFontOptOut[4096].url, "fonts/Brand-VF.ttf", "the last opt-out moves with its file")
	eq(rw_line(missing2), "", "and no note")
end)

test("fonts: a not-updated note names the font list's bound: real faces, grouped styles, malformed slots, both lists", function()
	-- a real over-limit list
	local real = flat_fill(4097)
	real[1] = { name = "Brand", url = "font:doc-vf" }
	local _, d1, m1 = rewrite_case(real, OPTOUT)
	eq(d1.fonts[1].url, "font:doc-vf", "4097 real faces: not rewritten")
	rw_said("4097 real faces", m1, { FONTS_CUT_RW }, { OO_CUT_RW, STYLES_CUT_RW })
	-- grouped styles over the bound across families
	local fams = { { name = "Brand", styles = { { url = "font:doc-vf", weight = 400 } } } }
	for f = 1, 3 do
		local st = {}
		for i = 1, 1500 do
			st[i] = { url = "fonts/Fill.ttf", weight = 400 }
		end
		fams[f + 1] = { name = `Fam{f}`, styles = st }
	end
	local _, d2, m2 = rewrite_case(fams, OPTOUT)
	eq(d2.fonts[1].styles[1].url, "font:doc-vf", "4501 style slots: not rewritten")
	rw_said("grouped styles across families", m2, { STYLES_CUT_RW }, { FONTS_CUT_RW, OO_CUT_RW })
	-- malformed and empty slots past the bound behind one real face
	local junk = { { name = "Brand", url = "font:doc-vf" } }
	for i = 2, 4200 do
		junk[i] = if i % 3 == 0 then { name = "Empty", styles = {} } elseif i % 3 == 1 then i else "x"
	end
	local _, d3, m3 = rewrite_case(junk, OPTOUT)
	eq(d3.fonts[1].url, "font:doc-vf", "one face, then 4199 empty or malformed slots: not rewritten")
	rw_said("empty and malformed slots", m3, { FONTS_CUT_RW, "may hold no font face" }, { OO_CUT_RW })
	-- both lists cut: both named
	local oo = oo_fill(4097)
	local _, d4, m4 = rewrite_case(real, oo)
	eq(d4.fonts[1].url, "font:doc-vf", "both cut: not rewritten")
	rw_said("both lists", m4, { FONTS_CUT_RW, OO_CUT_RW }, {})
end)

test("snapshots are capped and keep one good copy", function()
	local d = Designs.create("Cap", paged_doc())
	for i = 1, 7 do
		local p = call("file_prepare", { did = d.did, reason = "save" })
		if i % 2 == 0 then
			call("file_saved", { did = d.did, path = ("/home/u/c" .. SavedNames.EXT), snapshot = p.snapshot })
		else
			call("file_failed", { did = d.did, snapshot = p.snapshot, error = "Permission denied (os error 13)" })
		end
	end
	local list = Designs.kv_get("file:recovery:" .. d.did)
	ok(#list <= Rules.SNAPSHOTS_MAX, "capped")
	local saved = 0
	for _, s in list do
		if s.state == "saved" then
			saved += 1
		end
	end
	eq(saved, 1, "one saved copy")
end)

test("a paused autosave gets no bytes and keeps one held copy beside the good one", function()
	local d = Designs.create("Paused", paged_doc())
	call("file_link", { did = d.did, path = ("/home/u/p" .. SavedNames.EXT), name = ("p" .. SavedNames.EXT), text = "{}" })
	local good = call("file_prepare", { did = d.did, reason = "save" })
	ok(good.check and good.check.unavailable, "no check is never clean")
	call("file_saved", { did = d.did, path = ("/home/u/p" .. SavedNames.EXT), snapshot = good.snapshot })
	export_check = { deps = { { key = "font:X", kind = "font", ref = "X", status = "missing", severity = "error" } }, report = { status = "edited" }, blocking = 1 }
	for i = 1, 5 do
		d.doc.children[1].name = `Edit {i}`
		Designs.commit(d, "Edit", "person")
		local p = call("file_prepare", { did = d.did, reason = "autosave" })
		eq(p.text, nil, "no bytes to write")
		ok(p.paused and p.paused.key == "font:X", "paused with the findings")
	end
	local st = call("file_status", { did = d.did })
	eq(st.state, "paused", "state")
	eq(st.link.paused.issues[1], "font X, missing", "why")
	local held, saved = 0, 0
	for _, s in Designs.kv_get("file:recovery:" .. d.did) do
		held += if s.state == "held" then 1 else 0
		saved += if s.state == "saved" then 1 else 0
	end
	eq(held, 1, "one held copy")
	eq(saved, 1, "the last good copy kept")
	-- clean again: autosave gets its bytes, a save clears the pause
	export_check = { deps = {}, report = { status = "clean" }, blocking = 0 }
	local p = call("file_prepare", { did = d.did, reason = "autosave" })
	ok(type(p.text) == "string" and p.check == nil, "clean check, bytes back")
	call("file_saved", { did = d.did, path = ("/home/u/p" .. SavedNames.EXT), snapshot = p.snapshot, version = p.version })
	eq(call("file_status", { did = d.did }).link.paused, nil, "pause cleared")
	export_check = nil
end)

test("recents, folders and workspace", function()
	local r = call("file_recents", {})
	ok(#r.files >= 3, "files from earlier links")
	eq(r.folders[1], "/home/u", "recent folder")
	local first = r.files[1].path
	r = call("file_recents", { action = "remove", path = first })
	for _, f in r.files do
		ok(f.path ~= first, "removed")
	end
	local ws = call("file_workspace", { action = "set", path = "/home/u/project" })
	eq(ws.workspace.name, "project", "workspace set")
	eq(ws.projects[1], "/home/u/project", "host folders, non-strings skipped")
	eq(#ws.projects, 1, "only strings")
	ws = call("file_workspace", { action = "clear" })
	ok(ws.workspace.none, "no-folder mode")
	r = call("file_recents", { action = "clear" })
	eq(#r.files, 0, "cleared")
end)

test("bad input raises bad_params", function()
	local okc, err = pcall(call, "file_link", { did = "x" })
	ok(not okc, "unknown did or path refused: " .. tostring(err))
	okc, err = pcall(call, "file_autosave", { did = "nope" })
	ok(not okc, "autosave for a design that does not exist is refused: " .. tostring(err))
	local local_only = Designs.create("Local only", paged_doc())
	okc, err = pcall(call, "file_autosave", { did = local_only.did, on = true })
	ok(not okc and string.find(tostring(err), "link this design"), "autosave needs a link")
end)

S.finish()
