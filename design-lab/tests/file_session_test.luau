--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 03 Files: tab/file_session.luau end to end against the real service
-- handlers (engine/file_link.luau over Designs and review_support's db), with
-- a fake `ui` (dialogs, picked files, a small file system with the native
-- guard) instead of the window. Run through tests/p03_files_test.py.

local S = require("./review_support")
local ENGINE = "../design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Files = require(ENGINE .. "files")
local Link = require(ENGINE .. "file_link")
local Rules = require(ENGINE .. "file_rules")

local zeron = S.zeron
S.use("window")
Designs.init(zeron)
Images.init(zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok

-- ── promises that settle at once ────────────────────────────────────────
local function resolved(v)
	return { after = function(_, okf)
		if okf then
			okf(v)
		end
	end }
end
local function rejected(e)
	return { after = function(_, _okf, fail)
		if fail then
			fail(e)
		end
	end }
end

-- ── the service, dispatching to the real handlers ───────────────────────
local served, listeners = {}, {}
local function design_file_of(d)
	return zeron.json.encode({ version = "2.0.2", pages = d.doc.pages, children = d.doc.children })
end
local next_check, no_check = nil, false
local CLEAN = { deps = {}, report = { status = "clean", losses = {} }, blocking = 0 }
Link.deps = {
	Designs = Designs, Files = Files, Images = Images,
	Library = {
		export = function(d, format)
			return { text = design_file_of(d), name = d.name, warnings = {}, check = if no_check then nil else (next_check or CLEAN),
				assets = if format == (SavedNames.KEY .. "-project") then { { name = "images/a.png", key = "k1" } } else nil }
		end,
		import = function(args)
			local doc = zeron.json.decode(args.text)
			local d = Designs.create(args.name, { version = "1.0", pages = doc.pages, children = doc.children })
			return { did = d.did, name = d.name, version = d.version, warnings = {} }
		end,
	},
}
zeron.folders = function()
	return resolved({})
end
local function emit(name, data)
	for _, l in listeners[name] or {} do
		l(data)
	end
end
Link.install({
	zeron = zeron,
	serve = function(name, f) served[name] = f end,
	emit = emit,
	held = function(did) return Designs.get(did) end,
	tell_changed = function() end,
})
served.image_get = function(args)
	return { base64 = "UE5H", key = args.key }
end
served.image_put = function()
	return { key = "img1", w = 800, h = 600 }
end
-- As the host: what a service call answers, and what a state holds, is read-only.
local function frozen(v)
	if type(v) ~= "table" or table.isfrozen(v) then
		return v
	end
	local c = {}
	for k, x in v do
		c[k] = frozen(x)
	end
	return table.freeze(c)
end
local calls = {}
local svc = {
	call = function(_, name, args)
		table.insert(calls, name)
		local f = served[name]
		if not f then
			return rejected("no " .. name)
		end
		local okc, res = pcall(f, args or {})
		return if okc then resolved(frozen(res)) else rejected(res)
	end,
	on = function(_, name, fn)
		listeners[name] = listeners[name] or {}
		table.insert(listeners[name], fn)
	end,
}

-- ── a small file system and the window's ui ─────────────────────────────
local fs = {}
local clock = 1000
local function stat(path)
	local f = fs[path]
	if not f then
		return { exists = false, size = 0, modified = 0, readonly = false }
	end
	return { exists = true, size = #f.text, modified = f.modified, readonly = f.readonly == true }
end
local function disk_write(path, text)
	clock += 1000
	fs[path] = { text = text, modified = clock }
end
local dialogs = { save = {}, open = {} }
local next_save, next_open = nil, nil
local writes, companions, fonts = {}, {}, {}
local fail_next_write = nil
local timers = {}
local now_ms = 0
local states = {}
-- As the host: a state holds plain values, tables and elements, never userdata
-- (a component from ui.component, a panel, a promise).
local function plain(v, seen)
	if type(v) == "userdata" then
		error("state holds nil, booleans, numbers, strings, lists, tables and elements, not userdata")
	elseif type(v) == "table" then
		seen = seen or {}
		if not seen[v] then
			seen[v] = true
			for k, x in v do
				plain(k, seen)
				plain(x, seen)
			end
		end
	end
	return v
end
local function state(v)
	local s = { v = frozen(plain(v)) }
	function s:get() return self.v end
	function s:peek() return self.v end
	function s:set(x) self.v = frozen(plain(x)) end
	return s
end
local fake_ui = {
	use_state = function(v) return state(v) end,
	-- a component is userdata, as on the host; calling it gives an element
	component = function(fn)
		local c = newproxy(true)
		getmetatable(c).__call = function(_, props) return { element = "component", props = props } end
		return c
	end,
	state = function(key, default)
		states[key] = states[key] or state(default)
		return states[key]
	end,
	now = function() return now_ms end,
	after = function(ms, fn) table.insert(timers, { at = now_ms + ms, fn = fn }) end,
	save_file = function(opts)
		table.insert(dialogs.save, opts)
		local f = next_save
		next_save = nil
		return resolved(f)
	end,
	open_files = function(opts)
		table.insert(dialogs.open, opts)
		local f = next_open
		next_open = nil
		return resolved(if f then { f } else nil)
	end,
	read_file = function(file)
		if string.sub(file.path, 1, 8) == "/denied/" then
			-- as the host does for a path it never handed over
			error("ui.read_file: a script reads and writes only files the user picked (ui.open_files, ui.save_file), not " .. file.path)
		end
		local f = fs[file.path]
		if not f then
			return rejected(file.path .. ": No such file or directory (os error 2)")
		end
		return resolved(f.text)
	end,
	file_info = function(file)
		return resolved(stat(file.path))
	end,
	write_file = function(file, text, opts)
		table.insert(writes, { path = file.path, opts = opts })
		if fail_next_write then
			local e = fail_next_write
			fail_next_write = nil
			return rejected(file.path .. ": " .. e)
		end
		local cur = stat(file.path)
		local expect = opts and opts.expect
		if cur.readonly then
			return rejected(file.path .. ": read-only file")
		end
		if expect and ((expect.absent and cur.exists) or (expect.size and expect.size ~= cur.size) or (expect.modified and math.abs(expect.modified - cur.modified) >= 1)) then
			return rejected(file.path .. ": changed on disk")
		end
		disk_write(file.path, text)
		return resolved(nil)
	end,
	write_companion = function(file, rel, data)
		if not Rules.companion_ok(rel) then
			return rejected(rel .. ": not a project asset path")
		end
		local dir = Rules.dirname(file.path)
		local path = dir .. "/" .. rel
		if fs[path] then
			return rejected(rel .. ": already exists")
		end
		table.insert(companions, rel)
		fs[path] = { text = if type(data) == "table" then data.base64 else data, modified = clock }
		return resolved(nil)
	end,
	load_font = function(file)
		table.insert(fonts, file.name)
		return resolved({ "Inter" })
	end,
}
local toasts = {}
local fake_zeron = {
	service = function() return svc end,
	toast = function(t) table.insert(toasts, t) end,
	context = function() return nil end,
}

-- file_session.luau with its requires answered here
local source_text = ...
local F
local fake_media = nil -- lane 12's tab/media_clipboard, when a test puts one in
do
	local f = assert(loadstring(source_text, "file_session"))
	setfenv(f, setmetatable({
		require = function(k)
			if k == "./pointer" then
				return { ui = fake_ui }
			elseif k == "../engine/file_rules" then
				return Rules
			elseif k == "../zeron" then
				return function() return fake_zeron end
			elseif k == "./media_clipboard" then
				if fake_media then
					return fake_media
				end
				error("module not found")
			end
			error("unexpected require " .. k)
		end,
	}, { __index = getfenv() }))
	F = f()
end
local seen_toasts = {}
F.toaster = function(title, body, tone)
	table.insert(seen_toasts, { title = title, body = body, tone = tone })
end
local function toast_titled(title)
	for _, t in seen_toasts do
		if t.title == title then
			return t
		end
	end
	return nil
end
local function last_toast()
	return seen_toasts[#seen_toasts] or {}
end

local function run_timers(ms)
	now_ms += ms
	local due = timers
	timers = {}
	for _, t in due do
		if t.at <= now_ms then
			t.fn()
		else
			table.insert(timers, t)
		end
	end
end

local function paged()
	return { version = "1.0", pages = { { id = "pa", name = "Home" } }, children = {
		{ id = "home", type = "frame", name = "Home", page = "pa", x = 0, y = 0, width = 390, height = 844 },
	} }
end
local function edit(d, name)
	d.doc.children[1].name = name
	local c = Designs.commit(d, "Edit", "person")
	emit("changed", { did = d.did, version = c.version })
	return c
end
local function source_of(d)
	return { did = d.did, name = d.name, save = state("saved"), selection = state({}), edit = function(ops, label)
		local draft = require(ENGINE .. "edit").draft(d)
		require(ENGINE .. "ops").run(draft, ops)
		draft:finish()
		Designs.commit(d, label, "person")
	end }
end

-- ── scenarios ───────────────────────────────────────────────────────────

local d = Designs.create("Doc", paged())
local src = source_of(d)
local PATH = ("/home/u/work/doc" .. SavedNames.EXT)
local file = { path = PATH, name = ("doc" .. SavedNames.EXT), size = 0 }

test("opening a design file links the design to the file", function()
	disk_write(PATH, design_file_of(d))
	F.linked_open({ did = d.did, version = d.version }, file, fs[PATH].text)
	local st = F.status(d.did)
	eq(st.state, "saved", "saved after open")
	eq(st.link.path, PATH, "linked path")
	ok(F.grants[PATH] ~= nil, "granted for this run")
	-- not a design file: stays a local copy
	local other = Designs.create("Svg", paged())
	F.linked_open({ did = other.did }, { path = "/home/u/a.svg", name = "a.svg" }, "<svg/>")
	eq(F.status(other.did), nil, "svg import is not linked")
end)

test("save writes in place with the stat guard", function()
	edit(d, "Edited")
	eq(F.status(d.did).state, "unsaved", "the change event marks it unsaved")
	F.save(src)
	local w = writes[#writes]
	eq(w.path, PATH, "wrote the linked file")
	ok(w.opts and w.opts.expect and w.opts.expect.size, "guarded by size and mtime")
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Edited", "disk has the edit")
	eq(F.status(d.did).state, "saved", "saved")
	ok(string.find(last_toast().title or "", ("Saved doc" .. SavedNames.EXT), 1, true), "said so")
end)

test("an external change stops the save and shows the conflict", function()
	edit(d, "Mine")
	local theirs = zeron.json.decode(fs[PATH].text)
	theirs.children[1].name = "Theirs"
	disk_write(PATH, zeron.json.encode(theirs))
	local before = #writes
	F.save(src)
	eq(#writes, before, "nothing written")
	eq(F.status(d.did).state, "conflict", "conflict")
	eq(states["design-lab.files.view"]:peek()[d.did].kind, "conflict", "conflict view")
	-- compare names what differs
	F.compare(src)
	local v = states["design-lab.files.view"]:peek()[d.did]
	eq(v.kind, "compare", "compare view")
	eq(v.result.changed[1], "Theirs", "the changed layer")
	-- keep mine
	F.save(src, { force = true })
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Mine", "mine on disk")
	eq(F.status(d.did).state, "saved", "saved again")
end)

test("a touched but identical file still saves", function()
	edit(d, "Again")
	fs[PATH].modified += 5000 -- touched, same bytes
	F.save(src)
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Again", "saved after the byte check")
end)

test("a failed write keeps the work, diagnoses it and offers actions", function()
	edit(d, "Unsaved")
	fail_next_write = "No space left on device (os error 28)"
	F.save(src)
	local st = F.status(d.did)
	eq(st.state, "error", "error state")
	local v = states["design-lab.files.view"]:peek()[d.did]
	eq(v.kind, "diag", "diagnostic view")
	eq(v.diagnostic.code, "diskfull", "disk full")
	ok(table.find(v.diagnostic.actions, "retry") ~= nil, "retry offered")
	eq(st.recovery, 1, "a recovery copy")
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Again", "the file on disk is untouched")
	-- retry succeeds
	F.save(src)
	eq(F.status(d.did).state, "saved", "retry saved")
	eq(F.status(d.did).recovery, 0, "recovery copy resolved")
end)

test("read-only files are diagnosed", function()
	edit(d, "RO")
	fs[PATH].readonly = true
	F.save(src)
	eq(states["design-lab.files.view"]:peek()[d.did].diagnostic.code, "readonly", "read-only")
	fs[PATH].readonly = false
	F.save(src)
	eq(F.status(d.did).state, "saved", "saved once writable")
end)

test("after a restart the first save confirms the location", function()
	F.grants = {}
	edit(d, "Restarted")
	-- autosave never opens a dialog
	F.set_autosave(src, true)
	F.save(src, { auto = true })
	eq(#dialogs.save, 0, "no dialog for autosave")
	ok(F.status(d.did).needs_confirm, "waits for a confirmation")
	next_save = { path = PATH, name = ("doc" .. SavedNames.EXT) }
	F.save(src)
	local opts = dialogs.save[#dialogs.save]
	eq(opts.directory, "/home/u/work", "dialog at the file's folder")
	eq(opts.name, ("doc" .. SavedNames.EXT), "prefilled name")
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Restarted", "saved")
	eq(F.status(d.did).link.autosave, true, "autosave kept")
end)

test("autosave writes after an idle edit", function()
	edit(d, "Auto")
	local stop = F.watch(src)
	run_timers(500)
	run_timers(3000)
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Auto", "autosaved")
	stop()
end)

test("the watch notices an external change", function()
	local stop = F.watch(src)
	local theirs = zeron.json.decode(fs[PATH].text)
	theirs.children[1].name = "Outside"
	disk_write(PATH, zeron.json.encode(theirs))
	run_timers(3000)
	eq(F.status(d.did).state, "conflict", "conflict found by the watch")
	stop()
	-- reload takes the disk version as one undo step
	F.reload(src)
	eq(d.doc.children[1].name, "Outside", "reloaded")
	eq(F.status(d.did).state, "saved", "in sync")
	Designs.undo(d)
	eq(d.doc.children[1].name, "Auto", "undo restores the local version")
end)

local function prepares()
	local n = 0
	for _, c in calls do
		if c == "file_prepare" then
			n += 1
		end
	end
	return n
end
local BLOCKING = {
	deps = { { key = "font:Inter", kind = "font", ref = "Inter", status = "missing", severity = "error" }, { key = "image:a", kind = "image", ref = "a", status = "bundled", severity = "ok" } },
	report = { status = "lossy", losses = { { kind = "metadata", id = "n1", text = "Effect on Card dropped" } } },
	blocking = 2,
}

test("autosave never replaces the file while the export check blocks", function()
	F.save(src)
	eq(F.status(d.did).state, "saved", "starts saved")
	next_check = BLOCKING
	local p0 = prepares()
	F.set_autosave(src, true)
	eq(prepares(), p0, "turning autosave on with nothing unsaved prepares nothing")
	eq(F.status(d.did).state, "saved", "and pauses nothing")
	local original, w0 = fs[PATH].text, #writes
	edit(d, "Held 1")
	local stop = F.watch(src)
	run_timers(3000)
	eq(fs[PATH].text, original, "bytes unchanged after idle")
	eq(#writes, w0, "no write")
	eq(F.status(d.did).state, "paused", "paused")
	eq(F.status(d.did).link.paused.issues[1], "font Inter, missing", "why, for the review")
	eq(last_toast().title, "Autosave paused", "said once")
	local toasts, preps = #seen_toasts, prepares()
	for _ = 1, 4 do
		run_timers(2500)
	end
	eq(prepares(), preps, "no retries while nothing changed")
	eq(#seen_toasts, toasts, "no repeated prompts")
	edit(d, "Held 2")
	run_timers(3000)
	eq(prepares(), preps, "edits retry at most once a minute")
	run_timers(60000)
	eq(prepares(), preps + 1, "then one quiet retry")
	eq(fs[PATH].text, original, "bytes unchanged after edits")
	eq(#writes, w0, "still no write")
	eq(#seen_toasts, toasts, "and no new prompt")
	-- the work is held in one recovery copy, readable
	local held = {}
	for _, item in served.file_recovery({ action = "list", did = d.did }).items do
		for _, snap in item.snapshots do
			if snap.state == "held" then
				table.insert(held, snap)
			end
		end
	end
	eq(#held, 1, "one held copy")
	eq(held[1].version, d.version, "of the latest edit")
	local got = served.file_recovery({ action = "get", did = d.did, id = held[1].id })
	ok(string.find(got.text, "Held 2", 1, true), "holds the edit")
	stop()
end)

test("after a restart the file stays as it is until a confirmed save", function()
	local original, w0 = fs[PATH].text, #writes
	F.grants = {}
	edit(d, "After restart")
	local stop = F.watch(src)
	run_timers(3000)
	run_timers(61000)
	eq(fs[PATH].text, original, "bytes unchanged across the restart")
	eq(#writes, w0, "no write")
	-- a manual save confirms the location, then shows the findings for this write
	next_save = { path = PATH, name = ("doc" .. SavedNames.EXT) }
	F.save(src)
	local v = states["design-lab.files.view"]:peek()[d.did]
	eq(v and v.kind, "deps", "review shown")
	eq(v.mode, "save", "for the save in place")
	eq(v.prep.check.losses[1], "Effect on Card dropped", "with the loss")
	eq(fs[PATH].text, original, "nothing written before the confirmation")
	F.confirm_deps(src, v, false)
	eq(#writes, w0 + 1, "the confirmed write")
	ok(writes[#writes].opts and writes[#writes].opts.expect, "still guarded")
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "After restart", "this content")
	eq(F.status(d.did).state, "saved", "saved")
	eq(F.status(d.did).link.paused, nil, "pause cleared by the confirmed save")
	-- the confirmation covered that content only
	edit(d, "Changed again")
	F.save(src)
	eq((states["design-lab.files.view"]:peek()[d.did] or {}).kind, "deps", "new content asks again")
	eq(#writes, w0 + 1, "and writes nothing yet")
	F.show(d.did, nil)
	-- and that file only
	next_save = { path = ("/home/u/work/other" .. SavedNames.EXT), name = ("other" .. SavedNames.EXT) }
	F.save_as(src, false)
	eq((states["design-lab.files.view"]:peek()[d.did] or {}).kind, "deps", "another file asks too")
	F.show(d.did, nil)
	stop()
end)

test("no export check pauses autosave; a clean check resumes it", function()
	next_check, no_check = nil, true
	local original = fs[PATH].text
	F.save(src, { auto = true })
	eq(fs[PATH].text, original, "unchecked bytes are not written")
	ok(F.status(d.did).link.paused.unavailable, "paused as unchecked")
	no_check = false
	local stop = F.watch(src)
	emit("design_file_check", { did = d.did })
	run_timers(3000)
	eq(zeron.json.decode(fs[PATH].text).children[1].name, "Changed again", "clean autosave writes")
	eq(F.status(d.did).state, "saved", "saved")
	eq(F.status(d.did).link.paused, nil, "no longer paused")
	local open = served.file_recovery({ action = "list", did = d.did }).items
	eq(#open, 0, "nothing left to recover")
	stop()
end)

test("save as with assets previews and writes companions", function()
	local NEW = ("/home/u/elsewhere/copy" .. SavedNames.EXT)
	next_save = { path = NEW, name = ("copy" .. SavedNames.EXT) }
	F.save_as(src, true)
	local opts = dialogs.save[#dialogs.save]
	eq(opts.name, ("Doc" .. SavedNames.EXT), "suggested name")
	local v = states["design-lab.files.view"]:peek()[d.did]
	eq(v.kind, "deps", "dependency preview")
	eq(#v.prep.plan.write, 1, "one asset")
	F.confirm_deps(src, v, true)
	ok(fs[NEW] ~= nil, "written")
	eq(companions[#companions], "images/a.png", "companion written")
	eq(fs["/home/u/elsewhere/images/a.png"].text, "UE5H", "asset bytes")
	eq(F.status(d.did).link.path, NEW, "now linked to the new file")
	-- a second save as into the same folder keeps the existing asset
	next_save = { path = ("/home/u/elsewhere/copy2" .. SavedNames.EXT), name = ("copy2" .. SavedNames.EXT) }
	F.save_as(src, true)
	F.confirm_deps(src, states["design-lab.files.view"]:peek()[d.did], true)
	ok(string.find(last_toast().body or "", "1 existing kept", 1, true), "existing kept: " .. tostring(last_toast().body))
end)

test("a companion with no bytes is reported, never written empty or skipped silently", function()
	local done = nil
	F.companions({ path = ("/home/u/pkg/p" .. SavedNames.EXT), name = ("p" .. SavedNames.EXT) }, { { name = "fonts/Empty.ttf" }, { name = "scripts/ok.js", text = "1" } }, function(w, k, failed)
		done = { w = w, k = k, failed = failed }
	end)
	eq(done.w, 1, "the one with bytes is written")
	eq(done.failed[1], "fonts/Empty.ttf: no bytes", "the empty one is reported")
	eq(fs["/home/u/pkg/fonts/Empty.ttf"], nil, "and not written")
end)

test("save a copy leaves the link where it was", function()
	local before = F.status(d.did).link.path
	next_save = { path = ("/home/u/copies/doc copy" .. SavedNames.EXT), name = ("doc copy" .. SavedNames.EXT) }
	F.save_copy(src)
	ok(fs[("/home/u/copies/doc copy" .. SavedNames.EXT)] ~= nil, "copy written")
	eq(F.status(d.did).link.path, before, "still linked to the original")
	eq(dialogs.save[#dialogs.save].name, ("Doc copy" .. SavedNames.EXT), "copy name")
	local recent = served.file_recents({}).files[1]
	eq(recent.path, ("/home/u/copies/doc copy" .. SavedNames.EXT), "the copy is a recent file")
end)

test("a local design saves as a new design file", function()
	local loc = Designs.create("Local one", paged())
	local s2 = source_of(loc)
	next_save = { path = ("/home/u/work/local one" .. SavedNames.EXT), name = ("local one" .. SavedNames.EXT) }
	F.save(s2)
	eq(dialogs.save[#dialogs.save].name, ("Local one" .. SavedNames.EXT), "save as for a local copy")
	eq(F.status(loc.did).state, "saved", "linked after save")
	F.unlink(s2)
	eq(F.status(loc.did).state, "local", "kept as local copy")
end)

test("drops open designs, load fonts and refuse the rest", function()
	local opened = {}
	F.opener = function(_panel, _done, f) table.insert(opened, f.name) end
	F.drop({ { path = ("/d/a" .. SavedNames.EXT), name = ("a" .. SavedNames.EXT) }, { path = "/d/f.ttf", name = "f.ttf" }, { path = "/d/x.exe", name = "x.exe" } }, "home", nil, nil)
	eq(opened[1], ("a" .. SavedNames.EXT), "design opened")
	eq(fonts[1], "f.ttf", "font loaded")
	ok(string.find(last_toast().title or "", "not supported", 1, true), "refused")
	ok(F.grants[("/d/a" .. SavedNames.EXT)] ~= nil, "a dropped design is granted for saving")
	eq(F.grants["/d/f.ttf"], nil, "a font is not")
	eq(F.grants["/d/x.exe"], nil, "nor a refused file")
	-- a path the host refused to hand over (a folder, a pipe, no Files grant) stays unreadable
	local den = Designs.create("Denied", paged())
	local kids = #den.doc.children
	F.drop({ { path = "/denied/p.png", name = "p.png" } }, "editor", nil, source_of(den))
	eq(#den.doc.children, kids, "nothing placed from a refused read")
	ok(string.find(last_toast().title or "", "Could not read", 1, true), "said so: " .. tostring(last_toast().title))
	eq(F.grants["/denied/p.png"], nil, "and nothing granted")
	-- an image dropped in the editor joins the board
	fs["/d/p.png"] = { text = "PNGBASE64", modified = 1 }
	local loc = Designs.create("Board", paged())
	F.drop({ { path = "/d/p.png", name = "p.png" } }, "editor", nil, source_of(loc))
	eq(#loc.doc.children, 2, "image layer added")
	eq(loc.doc.children[2].fill.url, "media:img1", "image fill")
	-- with lane 12 in, pictures and SVG go to its placement only, once each
	local handed = {}
	fake_media = {
		kind = function(name) return if string.match(name, "%.png$") or string.match(name, "%.svg$") then "image" else nil end,
		files = function(c, list, at) table.insert(handed, { ctx = c, list = list, at = at }) end,
	}
	local ctx = { source = source_of(loc), selection = function() return {} end }
	F.drop({ { path = "/d/q.png", name = "q.png" }, { path = "/d/v.svg", name = "v.svg" }, { path = ("/d/b" .. SavedNames.EXT), name = ("b" .. SavedNames.EXT) } }, "editor", nil, source_of(loc), nil, ctx)
	eq(#handed, 1, "one hand-over")
	eq(#handed[1].list, 2, "both pictures")
	eq(handed[1].ctx, ctx, "with the editor context")
	eq(#loc.doc.children, 2, "not placed a second time here")
	eq(opened[#opened], ("b" .. SavedNames.EXT), "the design still opens")
	eq(F.grants["/d/q.png"], nil, "pictures are not write grants")
	-- lane 12's route and drop_media: it takes pictures and SVG while a board is open
	local routed, board_open = {}, true
	fake_media = {
		route = function(list)
			local m, rest = {}, {}
			for _, f in list do
				table.insert(if string.match(f.name, "%.png$") or string.match(f.name, "%.svg$") then m else rest, f)
			end
			return m, rest
		end,
		drop_media = function(m) table.insert(routed, #m); return board_open end,
	}
	F.drop({ { path = "/d/r.png", name = "r.png" }, { path = ("/d/c" .. SavedNames.EXT), name = ("c" .. SavedNames.EXT) } }, "editor", nil, source_of(loc))
	eq(routed[1], 1, "the picture went to lane 12")
	eq(#loc.doc.children, 2, "and was not placed here too")
	eq(opened[#opened], ("c" .. SavedNames.EXT), "the design opened here")
	-- no board: lane 12 declines and the picture is placed here, once
	board_open = false
	F.drop({ { path = "/d/p.png", name = "p.png" } }, "editor", nil, source_of(loc))
	eq(routed[2], 1, "offered to lane 12")
	eq(#loc.doc.children, 3, "then placed here")
	-- lane 12 fails part way: its pictures are never delivered a second time here
	fake_media.drop_media = function() error("attempt to modify a readonly table") end
	F.drop({ { path = "/d/p.png", name = "p.png" }, { path = ("/d/e" .. SavedNames.EXT), name = ("e" .. SavedNames.EXT) } }, "editor", nil, source_of(loc))
	eq(#loc.doc.children, 3, "not placed again after lane 12 failed")
	eq(opened[#opened], ("e" .. SavedNames.EXT), "the rest still goes to its owner")
	ok(toast_titled("Could not place the files"), "and the failure is said")
	fake_media = nil
end)

test("recent files reopen their design", function()
	local opened = {}
	F.open_recent(nil, { path = PATH, did = d.did, name = ("doc" .. SavedNames.EXT) }, function(did) table.insert(opened, did) end)
	eq(opened[1], d.did, "the linked design opens directly")
	local picked = {}
	F.opener = function(_p, _d, f) table.insert(picked, f.path) end
	next_open = { path = ("/home/u/old" .. SavedNames.EXT), name = ("old" .. SavedNames.EXT) }
	F.open_recent(nil, { path = ("/home/u/old" .. SavedNames.EXT), name = ("old" .. SavedNames.EXT) }, nil)
	eq(dialogs.open[#dialogs.open].directory, "/home/u", "dialog at its folder")
	eq(picked[1], ("/home/u/old" .. SavedNames.EXT), "opened")
end)

test("web captures go to their owner before any document import", function()
	local opened = {}
	F.opener = function(_p, _d, f) table.insert(opened, f.name) end
	local cap = { path = "/d/page.zcapture.json", name = "page.zcapture.json" }
	-- no owner yet: refused, never imported as a document
	F.drop({ cap }, "home", nil, nil)
	eq(#opened, 0, "not opened as a design")
	ok(string.find(last_toast().title or "", "web capture", 1, true), "said why")
	local taken = {}
	F.claim("20-capture", function(name) return string.match(string.lower(name), "%.zcapture%.json$") ~= nil end, function(file, info)
		table.insert(taken, { file = file, info = info })
	end)
	local loc = Designs.create("Capture target", paged())
	local ctx = { source = source_of(loc) }
	F.drop({ cap, { path = ("/d/x" .. SavedNames.EXT), name = ("x" .. SavedNames.EXT) } }, "editor", nil, source_of(loc), nil, ctx)
	eq(#taken, 1, "taken once")
	eq(taken[1].file.path, cap.path, "the capture")
	eq(taken[1].info.where, "editor", "with where")
	eq(taken[1].info.ctx, ctx, "and the editor context")
	eq(opened[#opened], ("x" .. SavedNames.EXT), "the design still opens")
	eq(F.grants[cap.path], nil, "no write grant")
	ok(F.take(cap, { where = "open" }), "the Open picker path asks the same registry")
	eq(#taken, 2, "and hands it over")
	ok(not F.take({ path = ("/d/y" .. SavedNames.EXT), name = ("y" .. SavedNames.EXT) }, {}), "other files are not taken")
	F.claims = {}
end)

test("what the gallery and editor place are elements a state can hold", function()
	local tree = state({})
	local Kit = { button = function(_, o) return o end, tip = function(_, t) return t end, icon = function() return {} end, menu_sep = function() return {} end, menu_item = function(_, o) return o end }
	local placed = {
		F.drop_zone("home", nil, nil, { id = "dp-gallery" }),
		F.home_button({}, nil, { Button = function(p) return p end, Icon = function(p) return p end, ContextMenu = function(p) return p end }),
		F.chip(src, Kit, { faint = 0, fg = 0, danger = 0 }, { UI = "ui" }),
		F.folder_chip(src, { cwd = "/home/u/work" }, { faint = 0, fg = 0 }, { UI = "ui" }, Kit),
		F.recovery_view({}, Kit, { UI = "ui" }, { did = d.did }),
	}
	tree:set({ children = placed })
	for i, el in placed do
		eq(type(el), "table", `placement {i} is an element`)
	end
end)

S.finish()
