--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 03 with lanes 12, 20 and 26, on an assembled plugin that has all four
-- (tests/p03_integration_test.py). Real modules throughout:
--   window:  tab/file_session, tab/media_clipboard (12), tab/ext/p20_dom (20)
--   service: engine/file_link over Designs and Images, with lane 26's
--            engine/design_project and engine/design_file_check as the Library export
-- Mock host only: a fake `ui` (state, timers, a small file system with the
-- native write guard and companion rules, picked-file grants) and service
-- calls dispatched in process. No dialogs, no display, no engine.

local S = require("./review_support")
local SRC = require("./p03_sources")
local ENGINE = "../design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Files = require(ENGINE .. "files")
local Link = require(ENGINE .. "file_link")
local Rules = require(ENGINE .. "file_rules")
local Project = require(ENGINE .. "design_project")
local Check = require(ENGINE .. "design_file_check")

local zeron = S.zeron
S.use("window")
Designs.init(zeron)
Images.init(zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok
local z = zeron

-- ── promises that settle at once (or never) ─────────────────────────────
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
local NEVER = { after = function() end }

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

-- ── the service: file_link with lane 26's export, plus 12's and 20's calls
local served, listeners = {}, {}
local function emit(name, data)
	for _, l in listeners[name] or {} do
		l(data)
	end
end
local function bind(d)
	return Images.links(d.did)
end
local Library = {
	export = function(d, format)
		return Project.export(z, d, format == (SavedNames.KEY .. "-project"), nil)
	end,
	import = function(args)
		local doc = z.json.decode((string.gsub(args.text, "^\239\187\191", "")))
		return Project.import(z, args, doc, function(n) return "still:" .. n end, bind)
	end,
}
local function install_service()
	served = {}
	Link.deps = { Designs = Designs, Files = Files, Images = Images, Library = Library }
	Link.install({
		zeron = zeron,
		serve = function(name, f) served[name] = f end,
		emit = emit,
		held = function(did) return Designs.get(did) end,
		tell_changed = function() end,
	})
	served.image_get = function(args)
		local img = Images.get(args.key)
		return { base64 = img and img.base64 or "", key = args.key }
	end
	served.image_put = function(args)
		table.insert(LOG.image_put, args)
		return { key = "img" .. #LOG.image_put, w = 64, h = 32 }
	end
	served.p12_svg = function(args)
		table.insert(LOG.p12_svg, args)
		return { node = { type = "frame", name = args.name, children = {} }, w = 10, h = 10 }
	end
	served.dom_import = function(args)
		table.insert(LOG.dom_import, args)
		return { layers = 3, did = args.did or "new" }
	end
	-- lane 26's design_file_repair, as its engine/ext service does it
	served.design_file_repair = function(args)
		local d = Designs.get(args.did)
		local out = Check.repair(z, d, args)
		emit("design_file_check", { did = d.did })
		return { undo = out.undo }
	end
end
LOG = { image_put = {}, p12_svg = {}, dom_import = {}, reads = {}, writes = {}, companions = {}, fonts = {}, opened = {}, edits = {}, toasts = {}, revealed = {}, save_dirs = {} }
zeron.folders = function()
	return resolved({})
end
zeron.load_font = function()
	return { "Synthetic Sans" }
end
install_service()

local svc = {
	call = function(_, name, args)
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

-- ── the host: picked files, a small file system, state and timers ──────
local fs = {}
local clock = 1000
local now_ms = 0
local timers = {}
local picked = {} -- what this run may read and write (open, save or a drop)
local hang_writes = false
local fail_next_write = nil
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
local states = {}
local function reachable(file, what)
	if type(file) ~= "table" or not picked[file.path] then
		error(`{what}: a script reads and writes only files the user picked (ui.open_files, ui.save_file), not {tostring(file and file.path)}`)
	end
end
local next_save = nil
local fake_ui = {
	window = { size = state({ width = 1200, height = 800 }) },
	use_state = function(v) return state(v) end,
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
	-- the mock save dialog: a test sets `next_save`; it never opens anything
	save_file = function(opts)
		table.insert(LOG.save_dirs, opts and opts.directory or false)
		local f = next_save
		next_save = nil
		if f then
			picked[f.path] = true
		end
		return resolved(f)
	end,
	open_files = function()
		return resolved(nil)
	end,
	read_file = function(file, opts)
		reachable(file, "ui.read_file")
		table.insert(LOG.reads, file.path)
		local f = fs[file.path]
		if not f then
			return rejected(file.path .. ": No such file or directory (os error 2)")
		end
		return resolved(f.text)
	end,
	file_info = function(file)
		reachable(file, "ui.file_info")
		return resolved(stat(file.path))
	end,
	write_file = function(file, text, opts)
		reachable(file, "ui.write_file")
		table.insert(LOG.writes, { path = file.path, opts = opts })
		if hang_writes then
			-- the app stops between the write starting and it reporting back
			return NEVER
		end
		if fail_next_write then
			local e = fail_next_write
			fail_next_write = nil
			return rejected(file.path .. ": " .. e)
		end
		local cur = stat(file.path)
		local expect = opts and opts.expect
		if expect and ((expect.absent and cur.exists) or (expect.size and expect.size ~= cur.size) or (expect.modified and math.abs(expect.modified - cur.modified) >= 1)) then
			return rejected(file.path .. ": changed on disk")
		end
		disk_write(file.path, text)
		return resolved(nil)
	end,
	write_companion = function(file, rel, data)
		reachable(file, "ui.write_companion")
		if not Rules.companion_ok(rel) then
			return rejected(rel .. ": not a project asset path")
		end
		local path = Rules.dirname(file.path) .. "/" .. rel
		if fs[path] then
			return rejected(rel .. ": already exists")
		end
		table.insert(LOG.companions, rel)
		fs[path] = { text = if type(data) == "table" then data.base64 else data, modified = clock }
		return resolved(nil)
	end,
	load_font = function(file)
		reachable(file, "ui.load_font")
		table.insert(LOG.fonts, file.name)
		return resolved({ "Synthetic Sans" })
	end,
}
local fake_zeron = {
	service = function() return svc end,
	toast = function(t) table.insert(LOG.toasts, { title = t }) end,
	context = function() return "panel" end,
}

-- ── the window modules, with their requires answered from the plugin ────
local loaded = {}
local FAKES = {
	["tab/pointer"] = { ui = fake_ui },
	["zeron"] = function() return fake_zeron end,
	["tab/toast"] = { show = function(t) table.insert(LOG.toasts, t) end },
	["tab/dom_session"] = { start_relay = function() end },
}
local function normalize(dir, rel)
	local parts = {}
	for p in string.gmatch(dir, "[^/]+") do
		table.insert(parts, p)
	end
	for p in string.gmatch(rel, "[^/]+") do
		if p == ".." then
			table.remove(parts)
		elseif p ~= "." then
			table.insert(parts, p)
		end
	end
	return table.concat(parts, "/")
end
local load
local function resolve(dir, k)
	local name = normalize(dir, k)
	if FAKES[name] ~= nil then
		return FAKES[name]
	elseif name == "engine/file_rules" then
		return Rules
	elseif SRC[name] then
		return load(name)
	end
	error("module not found: " .. name)
end
function load(path)
	if loaded[path] ~= nil then
		return loaded[path]
	end
	local f = assert(loadstring(SRC[path], path))
	local dir = string.match(path, "^(.*)/") or ""
	setfenv(f, setmetatable({ require = function(k) return resolve(dir, k) end }, { __index = getfenv() }))
	loaded[path] = false -- a cycle sees "not loaded yet"
	local m = f()
	loaded[path] = m
	return m
end

local F, Media, Dom, Host
local function boot()
	loaded = {}
	states = {}
	listeners = {}
	timers = {}
	picked = {}
	F = load("tab/file_session")
	Media = load("tab/media_clipboard")
	-- the Shell's window services for the media clipboard (lane 12's tab/p12_host), as the Shell gives them
	Host = load("tab/p12_host")
	Host.provide()
	Dom = load("tab/ext/p20_dom")
	F.toaster = function(title, body, tone)
		table.insert(LOG.toasts, { title = title, body = body, tone = tone })
	end
	F.opener = function(_panel, _done, file)
		table.insert(LOG.opened, file.path)
	end
end
boot()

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
local function count(list, v)
	local n = 0
	for _, x in list do
		if x == v or (type(x) == "table" and (x.path == v or x.title == v)) then
			n += 1
		end
	end
	return n
end
local function toasted(title)
	for _, t in LOG.toasts do
		if t.title == title then
			return t
		end
	end
	return nil
end
local function reset_log()
	for k in LOG do
		LOG[k] = {}
	end
end

-- ── a design project with a missing picture: lane 26 blocks overwrites ─────
local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
local DIR = "/fixtures/work"
local PATH = DIR .. ("/card" .. SavedNames.EXT)
local TEXT0 = z.json.encode({ version = "2.6", children = { { type = "frame", id = "card", name = "Card", width = 200, height = 100, children = {
	{ type = "rectangle", id = "photo", width = 50, height = 50, fill = { type = "image", url = "images/missing.png", mode = "fill" } },
	{ type = "text", id = "t", content = "Hi", fontFamily = "Inter" },
} } } })
disk_write(PATH, TEXT0)
local FILE = { path = PATH, name = ("card" .. SavedNames.EXT) }
picked[PATH] = true
local made = Library.import({ format = SavedNames.KEY, text = TEXT0, name = "Card" })
local d = Designs.get(made.did)
local function other_app(tag)
	local doc = z.json.decode(TEXT0)
	doc.children[1].name = tag
	return z.json.encode(doc)
end
local function source_of(dd)
	return {
		did = dd.did, name = dd.name, save = state("saved"), selection = state({}),
		edit = function(ops, label, o)
			table.insert(LOG.edits, { label = label, ops = ops })
			if o and o.done then
				o.done(true, { ids = {} })
			end
		end,
		select = function() end,
	}
end
local src = source_of(d)
local function edit(name)
	d.doc.children[1].name = name
	local c = Designs.commit(d, "Edit", "person")
	emit("changed", { did = d.did, version = c.version })
end
local function view()
	return (states["design-lab.files.view"] and states["design-lab.files.view"]:peek() or {})[d.did]
end
local function recovery_of(did)
	local r = served.file_recovery({ action = "list", did = did })
	return r.items[1]
end
local stop_watch

test("03+26: an opened project links, and lane 26's check blocks its export", function()
	F.linked_open({ did = d.did, version = d.version }, FILE, TEXT0)
	eq(F.status(d.did).state, "saved", "saved after open")
	local r = Library.export(d, SavedNames.KEY)
	ok(r.check and r.check.blocking > 0 and not Check.allows(r.check), "the missing picture blocks")
	stop_watch = F.watch(src)
	F.set_autosave(src, true)
end)

test("03+26: autosave pauses instead of writing, and keeps one held copy", function()
	reset_log()
	edit("Edited once")
	for _ = 1, 6 do
		run_timers(2500)
	end
	eq(fs[PATH].text, TEXT0, "the file on disk is the original bytes")
	eq(#LOG.writes, 0, "no write was attempted")
	eq(F.status(d.did).state, "paused", "paused")
	eq(count(LOG.toasts, "Autosave paused"), 1, "one toast")
	local rec = recovery_of(d.did)
	ok(rec and #rec.snapshots == 1 and rec.snapshots[1].state == "held", "one held copy")
	-- more edits within the minute: no retry, still one held copy
	edit("Edited twice")
	run_timers(2500)
	run_timers(2500)
	eq(#LOG.writes, 0, "still nothing written")
	eq(#recovery_of(d.did).snapshots, 1, "still one held copy")
	local got = served.file_recovery({ action = "get", did = d.did, id = recovery_of(d.did).snapshots[1].id })
	ok(string.find(got.text, "Edited once", 1, true), "the held copy has the work")
end)

test("03+26: after a restart the file stays and the pause is remembered", function()
	stop_watch()
	boot()
	install_service()
	stop_watch = F.watch(src)
	for _ = 1, 4 do
		run_timers(2500)
	end
	eq(fs[PATH].text, TEXT0, "still the original bytes")
	eq(F.status(d.did).state, "paused", "still paused")
	ok(F.status(d.did).link.paused.blocking > 0, "the findings are kept")
end)

test("03+26: a manual save asks, scoped to this file, content and findings", function()
	reset_log()
	next_save = FILE -- re-grant after the restart (mock dialog)
	F.save(src)
	local v = view()
	eq(v and v.kind, "deps", "the review shows")
	eq(v.mode, "save", "for saving in place")
	eq(fs[PATH].text, TEXT0, "nothing written before the answer")
	F.confirm_deps(src, v, false)
	ok(fs[PATH].text ~= TEXT0, "written after the answer")
	ok(string.find(fs[PATH].text, "Edited twice", 1, true), "the file has the work: " .. string.sub(fs[PATH].text, 1, 300))
	eq(F.status(d.did).state, "saved", "saved")
	eq(F.status(d.did).link.paused, nil, "the pause is over")
	eq(recovery_of(d.did), nil, "no open recovery copies")
	-- the same content again: no new question
	F.save(src)
	eq(view(), nil, "the confirmed content saves without asking")
	-- new content: asks again
	edit("Edited three")
	F.save(src)
	eq(view() and view().kind, "deps", "changed content asks again")
	F.show(d.did, nil)
end)

test("03+26: a change on disk ends the confirmation", function()
	reset_log()
	F.save(src)
	local v = view()
	F.confirm_deps(src, v, false)
	local mine = fs[PATH].text
	ok(string.find(mine, "Edited three", 1, true), "confirmed and written")
	-- another app saves the file
	disk_write(PATH, TEXT0)
	F.save(src) -- same content and findings as confirmed: the guard notices the change
	eq(fs[PATH].text, TEXT0, "the other app's bytes stay")
	eq(F.status(d.did).state, "conflict", "conflict")
	eq(F.accepted[d.did], nil, "the confirmation is gone")
	F.save(src, { force = true }) -- "Keep mine"
	eq(view() and view().kind, "deps", "keeping mine asks about the findings again")
	eq(fs[PATH].text, TEXT0, "still the other app's bytes")
	F.confirm_deps(src, view(), false)
	ok(string.find(fs[PATH].text, "Edited three", 1, true), "written after the new answer")
end)

test("03+26: another target asks again", function()
	local copy = { path = DIR .. ("/card-copy" .. SavedNames.EXT), name = ("card-copy" .. SavedNames.EXT) }
	next_save = copy
	F.save_as(src, false)
	eq(view() and view().kind, "deps", "Save As to another file asks")
	eq(fs[copy.path], nil, "nothing written there yet")
	F.show(d.did, nil)
end)

test("03+26: lane 26's repair resumes autosave, which writes again", function()
	reset_log()
	local img = Images.put(PNG)
	served.design_file_repair({ did = d.did, action = "relink", url = "images/missing.png", key = img.key })
	ok(Check.allows(Library.export(d, SavedNames.KEY).check), "lane 26 allows the export now")
	edit("After repair")
	for _ = 1, 4 do
		run_timers(2500)
	end
	eq(#LOG.writes, 1, "autosave wrote once")
	ok(string.find(fs[PATH].text, "After repair", 1, true), "the file has the edit")
	eq(F.status(d.did).state, "saved", "saved")
end)

test("03: a write the app never finished is recovered after a restart", function()
	reset_log()
	local before = fs[PATH].text
	hang_writes = true
	edit("Lost in the crash")
	for _ = 1, 4 do
		run_timers(2500)
	end
	eq(#LOG.writes, 1, "the write started")
	-- the app stops here; on the next start the service has the pending copy
	hang_writes = false
	stop_watch()
	boot()
	install_service()
	eq(fs[PATH].text, before, "the file is the last good write")
	local rec = recovery_of(d.did)
	ok(rec and #rec.snapshots >= 1, "listed for recovery")
	local pending = rec.snapshots[1]
	eq(pending.state, "pending", "as an unfinished write")
	eq(pending.reason, "autosave", "taken before the autosave")
	-- the design moves on, then the copy comes back
	edit("Something else")
	local res = served.file_recovery({ action = "restore", did = d.did, id = pending.id })
	ok(res.restored, "restored")
	eq(Designs.get(d.did).doc.children[1].name, "Lost in the crash", "the work is back")
	stop_watch = F.watch(src)
	next_save = FILE
	F.save(src)
	ok(string.find(fs[PATH].text, "Lost in the crash", 1, true), "and saves")
end)

test("03: a failed write keeps the work and says why", function()
	reset_log()
	local before = fs[PATH].text
	fail_next_write = "No space left on device (os error 28)"
	edit("Disk full")
	F.save(src)
	eq(fs[PATH].text, before, "the file is unchanged")
	local rec = recovery_of(d.did)
	ok(rec and rec.snapshots[1].state == "failed", "kept as a failed write")
	ok(F.status(d.did).link.error ~= nil, "the link says why")
	F.save(src)
	ok(string.find(fs[PATH].text, "Disk full", 1, true), "the next save writes it")
	eq(recovery_of(d.did), nil, "and resolves the failed copy")
	F.show(d.did, nil)
end)

test("03+26: Save with assets packages lane 26's companions beside the copy", function()
	reset_log()
	local proj = { path = ("/fixtures/out/card" .. SavedNames.EXT), name = ("card" .. SavedNames.EXT) }
	next_save = proj
	F.save_as(src, true)
	local v = view()
	eq(v and v.kind, "deps", "the plan shows first")
	local names = {}
	for _, a in v.prep.plan.write do
		names[a.name] = true
	end
	ok(names["images/missing.png"], "the relinked picture is in the plan")
	eq(#v.prep.plan.refused, 0, "nothing in the plan is refused: " .. table.concat(v.prep.plan.refused, ", "))
	F.confirm_deps(src, v, true)
	ok(fs[proj.path] ~= nil, "the design file is written")
	ok(count(LOG.companions, "images/missing.png") == 1, "the picture beside it")
	eq(fs["/fixtures/out/images/missing.png"].text, Images.get(Images.links(d.did)["images/missing.png"]:sub(5)).base64, "with the stored bytes")
	eq(F.status(d.did).link.path, proj.path, "now linked to the copy")
end)

-- ── stale disk state ─────────────────────────────────────────────────────

test("stale disk: a restore never writes, and the next save meets the other app's change", function()
	reset_log()
	F.show(d.did, nil)
	F.save(src)
	local mine = fs[F.status(d.did).link.path].text
	local here = F.status(d.did).link.path
	edit("Before restore")
	F.save(src)
	-- a copy to come back to: the one taken before the last write
	local snaps = Link.deps.Designs.kv_get("file:recovery:" .. d.did)
	local older = nil
	for _, s in snaps do
		if s.state == "saved" then
			older = s
		end
	end
	ok(older ~= nil, "a saved copy is kept")
	disk_write(here, other_app("Other app"))
	local theirs = fs[here].text
	local w0 = #LOG.writes
	served.file_recovery({ action = "restore", did = d.did, id = older.id })
	eq(#LOG.writes, w0, "restoring writes nothing")
	eq(fs[here].text, theirs, "the other app's file stays")
	F.save(src)
	eq(fs[here].text, theirs, "the save after it does not overwrite either")
	eq(F.status(d.did).state, "conflict", "it shows the conflict")
	ok(mine ~= theirs, "(the bytes really differ)")
	F.show(d.did, nil)
end)

test("stale disk: a write interrupted by a crash, then changed by another app, is never overwritten", function()
	reset_log()
	local here = F.status(d.did).link.path
	served.file_reload({ did = d.did, text = fs[here].text, size = #fs[here].text, modified = fs[here].modified })
	eq(F.status(d.did) and served.file_status({ did = d.did }).state, "saved", "back in step with the disk")
	hang_writes = true
	edit("Crashed write")
	F.save(src)
	hang_writes = false
	stop_watch()
	boot()
	install_service()
	disk_write(here, other_app("Changed while away"))
	local theirs = fs[here].text
	stop_watch = F.watch(src)
	next_save = { path = here, name = Rules.basename(here) }
	F.save(src)
	eq(fs[here].text, theirs, "the other app's bytes stay")
	eq(F.status(d.did).state, "conflict", "conflict, not an overwrite")
	local rec = recovery_of(d.did)
	ok(rec and rec.snapshots[1].state == "pending", "the crashed write is still offered for recovery")
	-- the person reloads the disk version: the confirmation and the pending copy both stay honest
	F.show(d.did, nil)
	served.file_reload({ did = d.did, text = theirs, size = #theirs, modified = fs[here].modified })
	F.refresh(d.did)
	eq(F.status(d.did).state, "saved", "in step after reload")
	ok(recovery_of(d.did) ~= nil, "the crashed work is still recoverable after the reload")
end)

test("stale disk: a file deleted on disk is written again where it was, never elsewhere", function()
	reset_log()
	local here = F.status(d.did).link.path
	fs[here] = nil
	edit("Recreated")
	F.save(src)
	ok(fs[here] and string.find(fs[here].text, "Recreated", 1, true), "written again at the linked path")
	eq(#LOG.writes, 1, "one write")
	eq(LOG.writes[1].opts and LOG.writes[1].opts.expect and LOG.writes[1].opts.expect.absent, true, "guarded as absent, so a file that reappears is not overwritten")
end)

-- ── lane 09 fonts with 26 and 03: open, relink, package, Unicode paths ─────
if SRC.fonts then
	local TypeFonts = require(ENGINE .. "type_fonts")
	TypeFonts.init(zeron, { hash = Images.key })
	-- Lane 09's design file writer: version 2.0.2's flat `fonts` (one entry per face) or the grouped form older
	-- readers take (fonts[].styles[]), by TypeFonts.FLAT_FONTS. The save and packaging cases run under
	-- both, each on its own fresh design (so lane 26's export cache of one mode never serves the
	-- other), and put the built value back after; the rest runs under the built default.
	local BUILT_FLAT = TypeFonts.FLAT_FONTS
	local BUILT = if BUILT_FLAT then "flat" else "grouped"
	local MODES = { "grouped", "flat" }
	local function with_writer(mode: string, fn: () -> ()): () -> ()
		return function()
			TypeFonts.FLAT_FONTS = mode == "flat"
			local okr, err = pcall(fn)
			TypeFonts.FLAT_FONTS = BUILT_FLAT
			assert(okr, err)
		end
	end
	local DESIGN_FILE_FONT_KEYS = { name = true, url = true, style = true, weight = true, axes = true }
	-- The font references of a written design file read strictly as `mode` writes them: { url = family },
	-- and what does not fit that shape.
	local function design_file_refs(text: any, mode: string): ({ [string]: string }, { string })
		local data = if type(text) == "string" then z.json.decode(text) else text
		local refs, bad = {}, {}
		local fonts = type(data) == "table" and data.fonts
		if type(fonts) ~= "table" or #fonts == 0 then
			return refs, { "no fonts list" }
		end
		for i, e in fonts do
			if mode == "flat" then
				if type(e) ~= "table" or type(e.url) ~= "string" or e.styles ~= nil then
					table.insert(bad, `entry {i} is not one flat face`)
				else
					refs[e.url] = e.name
					for k in e do
						if not DESIGN_FILE_FONT_KEYS[k] then
							table.insert(bad, `entry {i} carries {k}`)
						end
					end
				end
			elseif type(e) ~= "table" or type(e.styles) ~= "table" or e.url ~= nil then
				table.insert(bad, `entry {i} is not a grouped family`)
			else
				for _, st in e.styles do
					refs[st.url] = e.name
				end
			end
		end
		return refs, bad
	end
	-- The references, after checking the text has the mode's shape and not the other mode's.
	local function shaped(text: string, mode: string, label: string): { [string]: string }
		local refs, bad = design_file_refs(text, mode)
		eq(#bad, 0, `{label}: the {mode} writer's shape ({table.concat(bad, "; ")})`)
		local _, other = design_file_refs(text, if mode == "flat" then "grouped" else "flat")
		ok(#other > 0, `{label}: not the other writer's shape (negative control)`)
		return refs
	end
	-- No file under `dir` holds these bytes.
	local function bytes_absent(dir: string, bytes: string, label: string)
		for path, f in fs do
			if string.sub(path, 1, #dir + 1) == dir .. "/" and f.text == bytes then
				ok(false, `{label}: {path} holds them`)
			end
		end
	end
	-- A second instance of lane 09's store on the same database: what a restarted service has
	-- before anything looked a font up (its link memory is empty until its schema loads).
	local function cold_type_fonts()
		local f = assert(loadstring(SRC.engine_src.type_fonts, "type_fonts (cold)"))
		setfenv(f, setmetatable({ require = function(k)
			return require(ENGINE .. (string.gsub(k, "^%./", "")))
		end }, { __index = getfenv() }))
		local m = f()
		m.init(zeron, { hash = Images.key })
		return m
	end
	local function db_links(did)
		local out = {}
		for _, r in zeron.db.query("SELECT url, key FROM font_links WHERE did = ?", { did }):await() do
			out[r.url] = r.key
		end
		return out
	end
	local UDIR = "/fixtures/Ünïcode проект/nested/глубже"
	local UPATH = UDIR .. ("/дизайн карта" .. SavedNames.EXT)
	local FONT = "fonts/Synthetic-Regular.ttf"
	local UTEXT = z.json.encode({ version = "2.6",
		fonts = {
			{ name = SRC.fonts.family, styles = { { url = FONT, weight = 400 } } },
			{ name = SRC.fonts.restricted_family, styles = { { url = "fonts/Locked.ttf", weight = 400 } } },
			{ name = "Gone Grotesk", styles = { { url = "fonts/Gone.ttf", weight = 400 } } },
		},
		children = { { type = "frame", id = "f", name = "Фрейм", width = 300, height = 200, children = {
			{ type = "text", id = "a", content = "Привет", fontFamily = SRC.fonts.family },
			{ type = "text", id = "b", content = "Locked", fontFamily = SRC.fonts.restricted_family },
			{ type = "text", id = "c", content = "Gone", fontFamily = "Gone Grotesk" },
			{ type = "rectangle", id = "p", width = 10, height = 10, fill = { type = "image", url = "images/фото.png", mode = "fill" } },
			{ type = "rectangle", id = "q", width = 10, height = 10, fill = { type = "image", url = "images/sub/deep.png", mode = "fill" } },
		} } } })
	local UFILE = { path = UPATH, name = ("дизайн карта" .. SavedNames.EXT) }
	local ud, usrc

	test("09+26+03: a design file in a Unicode, nested folder opens with its fonts linked", function()
		reset_log()
		disk_write(UPATH, UTEXT)
		picked[UPATH] = true
		-- what project_files hands the import after ui.design_companions and upload: pictures as keys, fonts as base64
		local photo = Images.put(PNG)
		local um = Library.import({ format = SavedNames.KEY, text = UTEXT, name = "Карта", assets = {
			{ url = FONT, data = SRC.fonts.ttf },
			{ url = "fonts/Locked.ttf", data = SRC.fonts.restricted_ttf },
			{ url = "images/фото.png", key = photo.key },
			{ url = "../escape.ttf", data = SRC.fonts.ttf },
		} })
		ud = Designs.get(um.did)
		usrc = source_of(ud)
		local links = TypeFonts.links(ud.did)
		ok(links[FONT] ~= nil, "lane 09 linked the bundled font")
		ok(links["fonts/Locked.ttf"] ~= nil, "and the restricted one (kept, never re-bundled)")
		eq(links["fonts/Gone.ttf"], nil, "the missing one is not invented")
		eq(links["../escape.ttf"], nil, "an asset outside doc.fonts is not linked")
		F.linked_open({ did = ud.did, version = ud.version }, UFILE, UTEXT)
		local st = F.status(ud.did)
		eq(st.link.path, UPATH, "linked at the Unicode path")
		eq(st.link.folder, UDIR, "its nested folder")
		local rec = served.file_recents({}).files[1]
		eq(rec.name, ("дизайн карта" .. SavedNames.EXT), "recents keep the Unicode name")
	end)

	test("09+26+03: a missing font blocks autosave; a manual save names it", function()
		reset_log()
		F.set_autosave(usrc, true)
		local w = F.watch(usrc)
		ud.doc.children[1].name = "Фрейм 2"
		local c = Designs.commit(ud, "Edit", "person")
		emit("changed", { did = ud.did, version = c.version })
		for _ = 1, 4 do
			run_timers(2500)
		end
		w()
		eq(fs[UPATH].text, UTEXT, "the original bytes stay")
		local paused = F.status(ud.did).link.paused
		ok(paused and paused.blocking > 0, "paused")
		local joined = table.concat(paused.issues, " | ")
		ok(string.find(joined, "Gone Grotesk", 1, true) or string.find(joined, "images/sub/deep.png", 1, true), "the review names what is missing: " .. joined)
		F.save(usrc)
		local v = (states["design-lab.files.view"]:peek() or {})[ud.did]
		eq(v and v.kind, "deps", "a manual save asks")
		F.show(ud.did, nil)
	end)

	-- (per writer: a fresh design opened from the same Unicode design file, its own copies' folders)
	local UM = {}
	local function unicode_design(mode: string): (any, any)
		if not UM[mode] then
			local photo = Images.put(PNG)
			local m = Library.import({ format = SavedNames.KEY, text = UTEXT, name = "Карта " .. mode, assets = {
				{ url = FONT, data = SRC.fonts.ttf },
				{ url = "fonts/Locked.ttf", data = SRC.fonts.restricted_ttf },
				{ url = "images/фото.png", key = photo.key },
			} })
			local d = Designs.get(m.did)
			UM[mode] = { d = d, src = source_of(d) }
		end
		return UM[mode].d, UM[mode].src
	end

	for _, mode in MODES do
		test(`09+26+03 [{mode} writer]: Save with assets writes the font beside a Unicode copy, refuses nested paths, lists the missing`, with_writer(mode, function()
			reset_log()
			local ud, usrc = unicode_design(mode)
			local dir = "/fixtures/выход/" .. mode .. "/ü"
			local out = { path = dir .. "/копия ✓design file", name = "копия ✓design file" }
			next_save = out
			F.save_as(usrc, true)
			local v = (states["design-lab.files.view"]:peek() or {})[ud.did]
			eq(v and v.kind, "deps", "the plan shows first")
			local plan = v.prep.plan
			local writes = {}
			for _, a in plan.write do
				writes[a.name] = a
			end
			ok(writes[FONT] ~= nil, "the font is written beside the copy: " .. table.concat((function()
				local n = {}
				for k in writes do
					table.insert(n, k)
				end
				return n
			end)(), ", "))
			ok(writes["images/фото.png"] ~= nil, "a Unicode picture name is fine")
			ok(not writes["images/sub/deep.png"], "a nested path is never written")
			eq(writes["fonts/Locked.ttf"], nil, "no restricted font planned")
			ok(table.find(plan.missing, "font Gone Grotesk") ~= nil or string.find(table.concat(plan.missing, ", "), "Gone", 1, true), "the missing font is listed: " .. table.concat(plan.missing, ", "))
			shaped(v.prep.text, mode, "the planned copy")
			F.confirm_deps(usrc, v, true)
			ok(fs[out.path] ~= nil, "the design file is written")
			eq(fs[out.path].text, v.prep.text, "exactly the planned text")
			local beside = dir .. "/" .. FONT
			eq(fs[beside] and fs[beside].text, SRC.fonts.ttf, "the font file beside it has the font's bytes")
			ok(fs[dir .. "/images/фото.png"] ~= nil, "the picture is written")
			eq(fs[dir .. "/images/sub/deep.png"], nil, "nothing nested is written")
			eq(fs[dir .. "/fonts/Locked.ttf"], nil, "no restricted file beside it")
			bytes_absent(dir, SRC.fonts.restricted_ttf, "no restricted bytes under the copy's folder")
			local t = toasted("Saved копия ✓design file")
			ok(t and t.body and string.find(t.body, "assets written", 1, true) and not string.find(t.body, "failed", 1, true), "the save says what it wrote: " .. tostring(t and t.body))
			local urls = shaped(fs[out.path].text, mode, "the written copy")
			eq(urls[FONT], SRC.fonts.family, "the copy points at the font file beside it")
			ok(urls["fonts/Gone.ttf"] ~= nil, "the missing font's reference is kept, not dropped")
			eq(urls["fonts/Locked.ttf"], SRC.fonts.restricted_family, "the restricted reference is kept")
			eq(fs[UPATH].text, UTEXT, "the original in the Unicode folder is untouched")
			-- a stale font already beside the next copy is kept, never overwritten, and the save says so
			reset_log()
			local beside2 = dir .. "/" .. FONT
			fs[beside2] = { text = "STALE", modified = clock }
			local out2 = { path = dir .. ("/копия 2" .. SavedNames.EXT), name = ("копия 2" .. SavedNames.EXT) }
			next_save = out2
			F.save_as(usrc, true)
			local v2 = (states["design-lab.files.view"]:peek() or {})[ud.did]
			eq(v2 and v2.kind, "deps", "the plan shows")
			F.confirm_deps(usrc, v2, true)
			eq(fs[beside2].text, "STALE", "the existing companion is kept as it was")
			local t2 = toasted(("Saved копия 2" .. SavedNames.EXT))
			ok(t2 and t2.body and string.find(t2.body, "existing kept", 1, true), "and the save says it kept it: " .. tostring(t2 and t2.body))
			shaped(fs[out2.path].text, mode, "the second copy")
			F.show(ud.did, nil)
		end))
	end

	-- The built default, with no writer override: version 2.0.2's flat form on a real Save with assets.
	test("09+26+03 built default: FLAT_FONTS is on, and Save with assets writes version 2.0.2's flat fonts as built", function()
		eq(BUILT_FLAT, true, "the built design file writer is version 2.0.2's flat form")
		eq(TypeFonts.FLAT_FONTS, BUILT_FLAT, "no override in force")
		reset_log()
		local ud, usrc = unicode_design("as built")
		local dir = "/fixtures/выход/as built"
		local out = { path = dir .. ("/built" .. SavedNames.EXT), name = ("built" .. SavedNames.EXT) }
		next_save = out
		F.save_as(usrc, true)
		local v = (states["design-lab.files.view"]:peek() or {})[ud.did]
		eq(v and v.kind, "deps", "the plan shows first")
		shaped(v.prep.text, "flat", "the planned copy")
		F.confirm_deps(usrc, v, true)
		ok(fs[out.path] ~= nil, "the design file is written")
		local urls = shaped(fs[out.path].text, "flat", "the written copy")
		eq(urls[FONT], SRC.fonts.family, "a flat face points at the font file beside it")
		eq(fs[dir .. "/" .. FONT] and fs[dir .. "/" .. FONT].text, SRC.fonts.ttf, "with the font's bytes")
		F.show(ud.did, nil)
	end)

	for _, mode in MODES do
		test(`09+26+03 [{mode} writer]: a restricted font is never bundled, not even with Save anyway`, with_writer(mode, function()
			local ud, usrc = unicode_design(mode)
			-- lane 09's stored-face check: a style whose font forbids embedding (OS/2 fsType 2) stays out
			local function plan_for(out)
				next_save = out
				F.save_as(usrc, true)
				local v = (states["design-lab.files.view"]:peek() or {})[ud.did]
				eq(v and v.kind, "deps", "the review shows before anything is written: " .. out.path)
				return v
			end
			local function check_plan(v)
				for _, a in v.prep.plan.write do
					ok(a.name ~= "fonts/Locked.ttf", "no restricted font in the plan's writes")
					ok(a.base64 ~= SRC.fonts.restricted_ttf, "no restricted bytes under any name: " .. tostring(a.name))
				end
				ok(table.find(v.prep.plan.missing, "font " .. SRC.fonts.restricted_family .. " (not embeddable)") ~= nil,
					"skipped with its reason: " .. table.concat(v.prep.plan.missing, ", "))
			end
			local function check_copy(out)
				local refs = shaped(fs[out.path].text, mode, "the copy")
				eq(refs["fonts/Locked.ttf"], SRC.fonts.restricted_family, "the copy keeps the restricted font's reference")
				eq(refs[FONT], SRC.fonts.family, "and the installable one's")
			end
			-- a fresh folder: the manual "Save anyway" (with assets) writes no restricted bytes
			reset_log()
			local root = "/fixtures/выход/" .. mode
			local a = { path = root .. ("/locked/копия" .. SavedNames.EXT), name = ("копия" .. SavedNames.EXT) }
			local va = plan_for(a)
			check_plan(va)
			F.confirm_deps(usrc, va, true)
			ok(fs[a.path] ~= nil, "the copy is written")
			eq(fs[root .. "/locked/fonts/Locked.ttf"], nil, "no restricted font bytes beside it")
			eq(fs[root .. "/locked/" .. FONT] and fs[root .. "/locked/" .. FONT].text, SRC.fonts.ttf, "the installable font is (control)")
			bytes_absent(root .. "/locked", SRC.fonts.restricted_ttf, "no restricted bytes anywhere under it")
			eq(count(LOG.companions, "fonts/Locked.ttf"), 0, "and none attempted")
			check_copy(a)
			-- a folder that already has that file: it is never overwritten
			reset_log()
			local theirs = root .. "/locked2/fonts/Locked.ttf"
			fs[theirs] = { text = "THEIRS", modified = clock }
			local b = { path = root .. ("/locked2/копия" .. SavedNames.EXT), name = ("копия" .. SavedNames.EXT) }
			local vb = plan_for(b)
			check_plan(vb)
			F.confirm_deps(usrc, vb, true)
			eq(fs[theirs].text, "THEIRS", "the existing companion is untouched")
			check_copy(b)
			F.show(ud.did, nil)
		end))
	end

	test("09+03: reloading from disk brings the file's fonts to the design, not to a temporary", function()
		reset_log()
		-- a design linked to the Unicode file but opened without its companions (no font links yet)
		local bare = Library.import({ format = SavedNames.KEY, text = UTEXT, name = "Без шрифтов" })
		eq(TypeFonts.links(bare.did)[FONT], nil, "no font link before the reload")
		served.file_link({ did = bare.did, path = UPATH, text = UTEXT, size = #UTEXT, modified = fs[UPATH].modified })
		local before = #Designs.list()
		served.file_reload({ did = bare.did, text = UTEXT, size = #UTEXT, modified = fs[UPATH].modified,
			assets = { { url = FONT, data = SRC.fonts.ttf } } })
		ok(TypeFonts.links(bare.did)[FONT] ~= nil, "the reloaded font is linked to the design")
		eq(#Designs.list(), before, "the temporary import is gone")
	end)

	test("09+26+03: a font with no bytes anywhere is listed missing, never written empty", function()
		reset_log()
		-- the same design file opened without its fonts folder: nothing holds the font's bytes
		local bare = Library.import({ format = SavedNames.KEY, text = UTEXT, name = "Без папки шрифтов" })
		local bd = Designs.get(bare.did)
		local bsrc = source_of(bd)
		local out = { path = ("/fixtures/выход/второй/копия" .. SavedNames.EXT), name = ("копия" .. SavedNames.EXT) }
		next_save = out
		F.save_as(bsrc, true)
		local v = (states["design-lab.files.view"]:peek() or {})[bd.did]
		eq(v and v.kind, "deps", "the plan shows")
		local names = {}
		for _, a in v.prep.plan.write do
			names[a.name] = true
		end
		eq(names[FONT], nil, "no write planned for a font without bytes")
		ok(table.find(v.prep.plan.missing, "font " .. SRC.fonts.family) ~= nil, "listed as missing: " .. table.concat(v.prep.plan.missing, ", "))
		F.confirm_deps(bsrc, v, true)
		ok(fs[out.path] ~= nil, "the copy is written")
		eq(fs["/fixtures/выход/второй/" .. FONT], nil, "and no empty font file beside it")
		local copy = z.json.decode(fs[out.path].text)
		local kept = false
		for _, fam in copy.fonts or {} do
			kept = kept or fam.name == SRC.fonts.family
		end
		ok(kept, "the copy keeps the font's reference")
		F.show(bd.did, nil)
	end)

	-- ── packaging with lane 09's stored-face checks (preview-only, restricted, changed bytes) ──
	if SRC.fonts.preview_ttf then
		local PDIR = "/fixtures/пакет"
		local PPATH = PDIR .. ("/kit" .. SavedNames.EXT)
		local LOCKED, PREVIEW = "fonts/Locked.ttf", "fonts/Preview.ttf"
		local PTEXT = z.json.encode({ version = "2.6",
			fonts = {
				{ name = SRC.fonts.family, styles = { { url = FONT, weight = 400 } } },
				{ name = SRC.fonts.restricted_family, styles = { { url = LOCKED, weight = 400 } } },
				{ name = SRC.fonts.preview_family, styles = { { url = PREVIEW, weight = 400 } } },
			},
			children = { { type = "frame", id = "k", name = "Kit", width = 100, height = 60, children = {
				{ type = "text", id = "a", content = "A", fontFamily = SRC.fonts.family },
				{ type = "text", id = "b", content = "A", fontFamily = SRC.fonts.restricted_family },
				{ type = "text", id = "c", content = "A", fontFamily = SRC.fonts.preview_family },
			} } } })
		local pd, psrc
		local function deps_view(dd)
			return (states["design-lab.files.view"]:peek() or {})[dd.did]
		end
		local function save_with_assets(out)
			next_save = out
			F.save_as(psrc, true)
			local v = deps_view(pd)
			eq(v and v.kind, "deps", "the plan shows before anything is written: " .. out.path)
			return v
		end
		-- (per writer: a fresh design opened from the same design file, linked to its own file, with its own
		-- copies' folder; the built writer's is the opened kit[KEY] the later packaging cases go on with)
		local KM = {}
		local function kit_design(mode: string): any
			if not KM[mode] then
				local path = if mode == BUILT then PPATH else PDIR .. "/" .. mode .. ("/kit" .. SavedNames.EXT)
				disk_write(path, PTEXT)
				picked[path] = true
				local m = Library.import({ format = SavedNames.KEY, text = PTEXT, name = "Kit " .. mode, assets = {
					{ url = FONT, data = SRC.fonts.ttf },
					{ url = LOCKED, data = SRC.fonts.restricted_ttf },
					{ url = PREVIEW, data = SRC.fonts.preview_ttf },
				} })
				local d = Designs.get(m.did)
				local src = source_of(d)
				F.linked_open({ did = d.did, version = d.version }, { path = path, name = ("kit" .. SavedNames.EXT) }, PTEXT)
				KM[mode] = { d = d, src = src, path = path, copies = if mode == BUILT then PDIR .. "/копия" else PDIR .. "/копия-" .. mode }
				if mode == BUILT then
					pd, psrc = d, src
				end
			end
			return KM[mode]
		end

		for _, mode in MODES do
			test(`09+26+03 packaging [{mode} writer]: preview-only and restricted fonts keep their references but stay out of the copy`, with_writer(mode, function()
				reset_log()
				local k = kit_design(mode)
				local links = TypeFonts.links(k.d.did)
				ok(links[FONT] and links[LOCKED] and links[PREVIEW], "lane 09 linked all three faces")
				local out = { path = k.copies .. ("/kit" .. SavedNames.EXT), name = ("kit" .. SavedNames.EXT) }
				next_save = out
				F.save_as(k.src, true)
				local v = deps_view(k.d)
				eq(v and v.kind, "deps", "the plan shows before anything is written: " .. out.path)
				local writes = {}
				for _, a in v.prep.plan.write do
					writes[a.name] = true
					ok(a.base64 ~= SRC.fonts.restricted_ttf and a.base64 ~= SRC.fonts.preview_ttf, "no restricted or preview-only bytes planned under any name: " .. tostring(a.name))
				end
				ok(writes[FONT], "the installable font is planned")
				eq(writes[LOCKED], nil, "no restricted font planned")
				eq(writes[PREVIEW], nil, "no preview-only font planned")
				local missing = table.concat(v.prep.plan.missing, ", ")
				ok(table.find(v.prep.plan.missing, "font " .. SRC.fonts.restricted_family .. " (not embeddable)"), "restricted skipped with its reason: " .. missing)
				ok(table.find(v.prep.plan.missing, "font " .. SRC.fonts.preview_family .. " (not embeddable)"), "preview-only skipped with its reason: " .. missing)
				shaped(v.prep.text, mode, "the planned copy")
				F.confirm_deps(k.src, v, true)
				eq(fs[out.path] and fs[out.path].text, v.prep.text, "the copy is the planned text")
				eq(fs[k.copies .. "/" .. FONT].text, SRC.fonts.ttf, "the installable font's own bytes beside the copy")
				eq(fs[k.copies .. "/" .. LOCKED], nil, "no restricted bytes beside it")
				eq(fs[k.copies .. "/" .. PREVIEW], nil, "no preview-only bytes beside it")
				bytes_absent(k.copies, SRC.fonts.restricted_ttf, "no restricted bytes anywhere under it")
				bytes_absent(k.copies, SRC.fonts.preview_ttf, "no preview-only bytes anywhere under it")
				eq(count(LOG.companions, LOCKED) + count(LOG.companions, PREVIEW), 0, "and none attempted")
				local r = shaped(fs[out.path].text, mode, "the written copy")
				eq(r[FONT], SRC.fonts.family, "the copy points at the font beside it")
				eq(r[LOCKED], SRC.fonts.restricted_family, "the restricted reference is kept")
				eq(r[PREVIEW], SRC.fonts.preview_family, "the preview-only reference is kept")
				eq(fs[k.path].text, PTEXT, "the opened file is untouched")
			end))
		end

		for _, mode in MODES do
			test(`09+26 packaging [{mode} writer]: the project ZIP carries the installable font only, records why the others stay out, and keeps both references`, with_writer(mode, function()
				local k = kit_design(mode)
				local zip = Library.export(k.d, (SavedNames.KEY .. "-project"))
				local names, manifest = {}, nil
				for _, a in zip.assets or {} do
					names[a.name] = a
					if a.name == Rules.ZIP_MANIFEST then
						manifest = z.json.decode(a.text)
					end
					ok(a.base64 == nil or (a.base64 ~= SRC.fonts.restricted_ttf and a.base64 ~= SRC.fonts.preview_ttf), "no restricted or preview-only bytes in the ZIP under any name: " .. tostring(a.name))
				end
				ok(names[FONT] and names[FONT].base64 == SRC.fonts.ttf, "the installable font's bytes are in the ZIP")
				eq(names[LOCKED], nil, "no restricted font in the ZIP")
				eq(names[PREVIEW], nil, "no preview-only font in the ZIP")
				ok(manifest ~= nil, "the dependency record is in the ZIP")
				local status = {}
				for _, dep in manifest.dependencies do
					status[dep.ref or dep.uri or ""] = dep.status
				end
				eq(status[LOCKED], "restricted", "the record says the restricted font was left out")
				ok(status[PREVIEW] ~= nil and status[PREVIEW] ~= "ok", "and the preview-only one too: " .. tostring(status[PREVIEW]))
				local kept = shaped(zip.text, mode, "the ZIP's design file")
				ok(kept[LOCKED] and kept[PREVIEW], "the ZIP's design file keeps both references")
				eq(kept[FONT], SRC.fonts.family, "and points at the font file the ZIP carries")
			end))
		end

		-- ── lane 09's late and shared-url opt-outs through 03's Save with assets (the plan, then the
		-- confirmed copy) and the project ZIP, after an edit, reopened from the copy and from the ZIP,
		-- and in HTML; under both writers and from both design file font forms. The withheld face's bytes
		-- must reach none of them; an authorized control face on another file must reach each. ──
		if SRC.fonts.changed_ttf then
			local WITHHELD, CONTROL = "fonts/Withheld.ttf", "fonts/Control.ttf"
			local FAM = SRC.fonts.family
			local function stale_list(n: number): { any }
				local t = {}
				for i = 1, n do
					table.insert(t, { name = "Gone", url = `fonts/stale-{i}.ttf`, weight = 400, italic = false, nth = 1 })
				end
				return t
			end
			-- a design file with the withheld face (opted out) and an authorized control face on another file
			local function opt_text(input: string, shared: boolean, optout: { any }): string
				local fonts
				if input == "flat" then
					fonts = { { name = FAM, url = WITHHELD } }
					if shared then
						table.insert(fonts, { name = FAM, url = WITHHELD, weight = 700 })
					end
					table.insert(fonts, { name = FAM, url = CONTROL, weight = 900 })
				else
					local st = { { url = WITHHELD, weight = 400, italic = false } }
					if shared then
						table.insert(st, { url = WITHHELD, weight = 700, italic = false })
					end
					table.insert(st, { url = CONTROL, weight = 900, italic = false })
					fonts = { { name = FAM, styles = st } }
				end
				return z.json.encode({ version = "2.6", fonts = fonts, zeron = { typeFontOptOut = optout },
					children = { { type = "frame", id = "o", name = "Opt", width = 100, height = 60, children = {
						{ type = "text", id = "a", content = "A", fontFamily = FAM, fontWeight = 400 },
						{ type = "text", id = "c", content = "C", fontFamily = FAM, fontWeight = 900 },
					} } } })
			end
			local ENTRY = { name = FAM, url = WITHHELD, weight = 400, italic = false, nth = 1 }
			local late = stale_list(4096)
			table.insert(late, ENTRY)
			local SCEN = {
				{ what = "late opt-out (slot 4097 after 4096 stale entries)", shared = false, optout = late },
				{ what = "shared url (400 opted out, 700 on the same file)", shared = true, optout = { ENTRY } },
				{ what = "control: opt-out alone, url not shared", shared = false, optout = { ENTRY } },
			}
			local ASSETS = function()
				return { { url = WITHHELD, data = SRC.fonts.ttf }, { url = CONTROL, data = SRC.fonts.changed_ttf } }
			end
			local nrun = 0
			for _, sc in SCEN do
				for _, input in { "grouped", "flat" } do
					for _, mode in MODES do
						test(`09+26+03 opt-outs [{mode} writer, {input} input]: {sc.what}: withheld bytes in no copy, ZIP, reopen or HTML; the control travels`, with_writer(mode, function()
							reset_log()
							nrun += 1
							local dir = `/fixtures/optout-{nrun}`
							local path = dir .. ("/opt" .. SavedNames.EXT)
							local text = opt_text(input, sc.shared, sc.optout)
							disk_write(path, text)
							picked[path] = true
							local m = Library.import({ format = SavedNames.KEY, text = text, name = `Opt {nrun}`, assets = ASSETS() })
							local d = Designs.get(m.did)
							local src = source_of(d)
							F.linked_open({ did = d.did, version = d.version }, { path = path, name = ("opt" .. SavedNames.EXT) }, text)
							local links = TypeFonts.links(d.did)
							ok(links[WITHHELD] and links[CONTROL], "both faces linked")
							local ws = 0
							for _, fam in d.doc.fonts or {} do
								for _, st in fam.styles or {} do
									if st.url == WITHHELD then
										-- (only the 400 style names the opt-out; a 700 on the same file stays unmarked and
										-- the file travels for neither, which the byte checks below verify)
										if st.weight == 400 then
											ok(st.bundle == false, "the 400 style on the withheld file reads as opted out")
										end
										ws += 1
									end
								end
							end
							eq(ws, if sc.shared then 2 else 1, "the withheld file's styles read")
							-- an edit
							d.doc.children[1].name = "Edited"
							local c = Designs.commit(d, "Edit", "person")
							emit("changed", { did = d.did, version = c.version })
							-- HTML
							local css = TypeFonts.font_face_css(d.did, d.doc, { use = "view" })
							ok(not string.find(css, SRC.fonts.ttf, 1, true), "HTML: no withheld bytes")
							ok(string.find(css, SRC.fonts.changed_ttf, 1, true) ~= nil, "HTML: the control face is embedded")
							-- 03's Save with assets
							local copies = dir .. "/copy"
							local out = { path = copies .. ("/opt" .. SavedNames.EXT), name = ("opt" .. SavedNames.EXT) }
							next_save = out
							F.save_as(src, true)
							local v = (states["design-lab.files.view"]:peek() or {})[d.did]
							eq(v and v.kind, "deps", "the plan shows before anything is written")
							local planned_control = false
							for _, a in (v and v.prep.plan.write) or {} do
								ok(a.base64 ~= SRC.fonts.ttf, "no withheld bytes planned under any name: " .. tostring(a.name))
								planned_control = planned_control or a.base64 == SRC.fonts.changed_ttf
							end
							ok(planned_control, "the control face is planned")
							shaped(v.prep.text, mode, "the planned copy")
							F.confirm_deps(src, v, true)
							local written = fs[out.path] and fs[out.path].text
							eq(written, v.prep.text, "the copy is the planned text")
							bytes_absent(copies, SRC.fonts.ttf, "no withheld bytes anywhere under the copy")
							local control_beside = false
							for p, f in fs do
								if string.sub(p, 1, #copies + 1) == copies .. "/" and f.text == SRC.fonts.changed_ttf then
									control_beside = true
								end
							end
							ok(control_beside, "the control face's bytes are beside the copy")
							local refs = shaped(written, mode, "the written copy")
							local wd = z.json.decode(written)
							local kept = false
							for _, e in (wd.zeron and wd.zeron.typeFontOptOut) or {} do
								kept = kept or (type(e) == "table" and refs[e.url] ~= nil and e.weight == 400)
							end
							ok(kept, "the written copy keeps the opt-out on a url it writes")
							-- the project ZIP
							local zip = Library.export(d, (SavedNames.KEY .. "-project"))
							local zcontrol = false
							for _, a in zip.assets or {} do
								ok(a.base64 ~= SRC.fonts.ttf, "no withheld bytes in the ZIP under any name: " .. tostring(a.name))
								zcontrol = zcontrol or a.base64 == SRC.fonts.changed_ttf
							end
							ok(zcontrol, "the ZIP carries the control face")
							shaped(zip.text, mode, "the ZIP's design file")
							-- reopened (the loose copy, and the ZIP's design file), with the withheld file on hand again
							for which, rtext in { copy = written, zip = zip.text } do
								local rm = Library.import({ format = SavedNames.KEY, text = rtext, name = `Opt {nrun} {which}`, assets = ASSETS() })
								local rd = Designs.get(rm.did)
								local rzip = Library.export(rd, (SavedNames.KEY .. "-project"))
								local rc = false
								for _, a in rzip.assets or {} do
									ok(a.base64 ~= SRC.fonts.ttf, `reopened {which}: no withheld bytes in its ZIP: {tostring(a.name)}`)
									rc = rc or a.base64 == SRC.fonts.changed_ttf
								end
								ok(rc, `reopened {which}: its ZIP carries the control face`)
								local rcss = TypeFonts.font_face_css(rd.did, rd.doc, { use = "view" })
								ok(not string.find(rcss, SRC.fonts.ttf, 1, true), `reopened {which}: HTML has no withheld bytes`)
								ok(string.find(rcss, SRC.fonts.changed_ttf, 1, true) ~= nil, `reopened {which}: HTML embeds the control face`)
							end
							eq(fs[path].text, text, "the opened file is untouched")
						end))
					end
				end
			end
		end

		test("09+03 packaging: changed font bytes reach the next copy; a stale companion is kept; the plan asks every time", function()
			reset_log()
			-- another app put a new version of the font in the project's fonts folder; Reload from disk
			-- brings the file and its companions in again (the product's path for changed font bytes)
			local key1 = TypeFonts.links(pd.did)[FONT]
			served.file_reload({ did = pd.did, text = PTEXT, size = #PTEXT, modified = fs[PPATH].modified, assets = {
				{ url = FONT, data = SRC.fonts.changed_ttf },
				{ url = LOCKED, data = SRC.fonts.restricted_ttf },
				{ url = PREVIEW, data = SRC.fonts.preview_ttf },
			} })
			pd = Designs.get(pd.did)
			psrc = source_of(pd)
			local key2 = TypeFonts.links(pd.did)[FONT]
			ok(key2 and key2 ~= key1, "the reloaded font is a different stored face, linked to the design")
			-- the folder of the first copy still has the old bytes: kept, never overwritten
			local stale = PDIR .. "/копия/" .. FONT
			local v1 = save_with_assets({ path = PDIR .. ("/копия/kit 2" .. SavedNames.EXT), name = ("kit 2" .. SavedNames.EXT) })
			F.confirm_deps(psrc, v1, true)
			eq(fs[stale].text, SRC.fonts.ttf, "the stale companion is kept as it was")
			local t = toasted(("Saved kit 2" .. SavedNames.EXT))
			ok(t and t.body and string.find(t.body, "existing kept", 1, true), "and the save says so: " .. tostring(t and t.body))
			-- a fresh folder gets the changed bytes; the plan was shown again first
			local v2 = save_with_assets({ path = PDIR .. ("/новая/kit" .. SavedNames.EXT), name = ("kit" .. SavedNames.EXT) })
			F.confirm_deps(psrc, v2, true)
			eq(fs[PDIR .. "/новая/" .. FONT].text, SRC.fonts.changed_ttf, "the copy gets the changed bytes")
			eq(fs[PDIR .. "/новая/" .. LOCKED], nil, "still no restricted bytes")
			eq(fs[PDIR .. "/новая/" .. PREVIEW], nil, "still no preview-only bytes")
			local zip = Library.export(pd, (SavedNames.KEY .. "-project"))
			for _, a in zip.assets or {} do
				if a.name == FONT then
					eq(a.base64, SRC.fonts.changed_ttf, "the ZIP has the changed bytes too")
				end
			end
			F.show(pd.did, nil)
		end)

		test("26+03: after Reload from disk, lane 26's loss report compares with the file as reloaded", function()
			reset_log()
			local doc = z.json.decode(PTEXT)
			doc.children[1].name = "Kit from the other app"
			local theirs = z.json.encode(doc)
			disk_write(PPATH, theirs)
			served.file_reload({ did = pd.did, text = theirs, size = #theirs, modified = fs[PPATH].modified, assets = {
				{ url = FONT, data = SRC.fonts.changed_ttf },
			} })
			pd = Designs.get(pd.did)
			psrc = source_of(pd)
			local base = Check.baseline(z, pd.did)
			eq(base and base.children[1].name, "Kit from the other app", "the baseline is the reloaded file, not the first one opened")
			local r = Library.export(pd, SavedNames.KEY)
			local report = r.check and r.check.report
			eq(report and #(report.losses or {}), 0, "so the other app's change is not reported as a loss")
		end)

		test("26+03: if lane 26's rebase fails on Reload from disk, the next copy still gets the new companion bytes", function()
			reset_log()
			local function zip_font()
				for _, a in Library.export(pd, (SavedNames.KEY .. "-project")).assets or {} do
					if a.name == FONT then
						return if a.base64 == SRC.fonts.ttf then "new" elseif a.base64 == SRC.fonts.changed_ttf then "old" else "other"
					end
				end
				return "none"
			end
			eq(zip_font(), "old", "lane 26's export is cached with the old bytes before the reload")
			local real = Check.remember
			Check.remember = function() error("remember failed (test)") end
			local text = fs[PPATH].text
			local okr, err = pcall(served.file_reload, { did = pd.did, text = text, size = #text, modified = fs[PPATH].modified, assets = {
				{ url = FONT, data = SRC.fonts.ttf },
			} })
			Check.remember = real
			ok(okr, "the reload still completes: " .. tostring(err))
			pd = Designs.get(pd.did)
			psrc = source_of(pd)
			local zipped = zip_font()
			local v = save_with_assets({ path = PDIR .. ("/после/kit" .. SavedNames.EXT), name = ("kit" .. SavedNames.EXT) })
			F.confirm_deps(psrc, v, true)
			eq(fs[PDIR .. "/после/" .. FONT].text, SRC.fonts.ttf, "the copy has the bytes the reload brought, not a cached export's")
			-- lane 26's ZIP right after the failed rebase, within its cache time (26 keys its cache on
			-- the link keys and companion texts since 1b8e5e517)
			eq(zipped, "new", "lane 26's ZIP has the new bytes too")
			F.show(pd.did, nil)
		end)

		test("[003] duplicate right after a cold restart copies the font links before any font lookup", function()
			reset_log()
			local want = db_links(pd.did)
			ok(want[FONT] and want[LOCKED] and want[PREVIEW], "the original's font links are stored")
			-- restart: a fresh service and a fresh lane 09 store; nothing has asked it for a font yet
			stop_watch()
			boot()
			install_service()
			local cold = cold_type_fonts()
			Link.deps.TypeFonts = cold
			local okd, r = pcall(served.duplicate, { did = pd.did })
			ok(okd, "duplicated: " .. tostring(r))
			local got = db_links(r.did)
			for url, key in want do
				eq(got[url], key, "the copy's stored link for " .. url)
			end
			eq(cold.links(r.did)[FONT], want[FONT], "and the cold store sees it")
			eq(z.json.encode(db_links(pd.did)), z.json.encode(want), "the original keeps its links")
			-- another restart reads the copy's links back from the database
			local colder = cold_type_fonts()
			Link.deps.TypeFonts = colder
			eq(colder.links(r.did)[FONT], want[FONT], "a later restart still finds them")
			eq(served.file_status({ did = r.did }).link, nil, "the copy is linked to no file")
			-- its Save with assets writes the font from the store, through the restarted service
			local cd = Designs.get(r.did)
			local cs = source_of(cd)
			next_save = { path = PDIR .. ("/холодный/kit" .. SavedNames.EXT), name = ("kit" .. SavedNames.EXT) }
			F.save_as(cs, true)
			local v = deps_view(cd)
			eq(v and v.kind, "deps", "the plan shows")
			F.confirm_deps(cs, v, true)
			eq(fs[PDIR .. "/холодный/" .. FONT].text, TypeFonts.get(want[FONT]).base64, "the copy's font bytes are written")
			eq(fs[PDIR .. "/холодный/" .. LOCKED], nil, "still no restricted bytes")
			Link.deps.TypeFonts = nil
			stop_watch = F.watch(src)
		end)
	end

	-- ── version 2.0.2's flat fonts (lane 09's FLAT_FONTS, pinned on here, then off, then the built value): loose save and reopen ──
	if SRC.fonts.changed_ttf then
		local FDIR = "/fixtures/плоский"
		local VFURL, ITURL, OPTURL, LOCKED = "fonts/Synthetic-VF.ttf", "fonts/Synthetic-Italic.ttf", "fonts/Synthetic-Bold.ttf", "fonts/Locked.ttf"
		local DESIGN_FILE_KEYS = { name = true, url = true, style = true, weight = true, axes = true }
		local FTEXT = z.json.encode({ version = "2.6",
			fonts = { -- the grouped form an earlier Lab build wrote, its opt-out as bundle = false
				{ name = SRC.fonts.family, styles = {
					{ url = FONT, weight = 400 },
					{ url = VFURL, weight = 400, axes = { { tag = "wght", start = 100, ["end"] = 900 } } },
					{ url = ITURL, weight = 400, italic = true },
					{ url = OPTURL, weight = 700, bundle = false },
				} },
				{ name = SRC.fonts.restricted_family, styles = { { url = LOCKED, weight = 400 } } },
			},
			children = { { type = "frame", id = "k", name = "Flat", width = 100, height = 60, children = {
				{ type = "text", id = "a", content = "A", fontFamily = SRC.fonts.family },
				{ type = "text", id = "b", content = "A", fontFamily = SRC.fonts.family, fontStyle = "italic" },
				{ type = "text", id = "c", content = "A", fontFamily = SRC.fonts.restricted_family },
			} } } })
		local BYTES = { [FONT] = SRC.fonts.ttf, [VFURL] = SRC.fonts.changed_ttf, [ITURL] = SRC.fonts.ttf, [OPTURL] = SRC.fonts.changed_ttf, [LOCKED] = SRC.fonts.restricted_ttf }
		-- what ui.design_companions (companions.rs) hands the import for a picked design file: the files its
		-- root fonts name under fonts/, flat entries or grouped, that exist beside it
		local function companions(dir, text)
			local out, seen = {}, {}
			for _, e in z.json.decode(text).fonts or {} do
				for _, st in (if type(e.url) == "string" then { e } else e.styles or {}) do
					local f = fs[dir .. "/" .. st.url]
					if f and not seen[st.url] then
						seen[st.url] = true
						table.insert(out, { url = st.url, data = f.text })
					end
				end
			end
			return out
		end
		local function flat_save(dd, path)
			local s = source_of(dd)
			next_save = { path = path, name = ("flat" .. SavedNames.EXT) }
			F.save_as(s, true)
			local v = (states["design-lab.files.view"]:peek() or {})[dd.did]
			eq(v and v.kind, "deps", "the plan shows")
			F.confirm_deps(s, v, true)
			F.show(dd.did, nil)
			return assert(fs[path], "the copy is written: " .. path).text
		end
		local function check_flat(text, dir, label)
			local data = z.json.decode(text)
			local by = {}
			for i, e in data.fonts or {} do
				ok(type(e.url) == "string" and e.styles == nil, `{label}: entry {i} is one flat face`)
				for k in e do
					ok(DESIGN_FILE_KEYS[k] == true, `{label}: entry {i} carries only the format's keys, not {k}`)
				end
				by[e.url] = e
			end
			eq(#(data.fonts or {}), 5, label .. ": one entry per face")
			local vf = by[VFURL]
			ok(vf and type(vf.weight) == "table" and vf.weight[1] == 100 and vf.weight[2] == 900, label .. ": the wght axis is the weight pair")
			eq(by[ITURL] and by[ITURL].style, "italic", label .. ": italic is the format's style")
			eq(by[OPTURL] and by[OPTURL].weight, 700, label .. ": the opted-out face keeps its reference")
			local oo = data.zeron and data.zeron.typeFontOptOut or {}
			eq(#oo == 1 and oo[1].url, OPTURL, label .. ": the opt-out names that face's url")
			eq(oo[1] and oo[1].weight, 700, label .. ": the exact face")
			for _, url in { FONT, VFURL, ITURL } do
				eq(fs[dir .. "/" .. url] and fs[dir .. "/" .. url].text, BYTES[url], `{label}: {url} is written beside the copy with its bytes`)
			end
			eq(fs[dir .. "/" .. OPTURL], nil, label .. ": no file for the opted-out face")
			eq(fs[dir .. "/" .. LOCKED], nil, label .. ": none for the restricted one")
			ok(by[LOCKED] ~= nil, label .. ": whose reference is kept")
		end
		local function check_grouped(dd, label)
			for _, fam in dd.doc.fonts or {} do
				ok(type(fam.styles) == "table" and fam.url == nil, `{label}: the Lab keeps {fam.name} grouped`)
			end
			local st = {}
			for _, fam in dd.doc.fonts or {} do
				for _, s in fam.styles or {} do
					st[s.url] = s
				end
			end
			eq(st[VFURL] and st[VFURL].weight, 100, label .. ": a weight pair reads as its first value")
			eq(st[VFURL] and st[VFURL].axes and st[VFURL].axes[1].tag, "wght", label .. ": with its axis")
			eq(st[ITURL] and st[ITURL].italic, true, label .. ": italic")
			eq(st[OPTURL] and st[OPTURL].bundle, false, label .. ": the opt-out is back on its face")
			eq(st[FONT] and st[FONT].bundle, nil, label .. ": and only there")
			local links = TypeFonts.links(dd.did)
			for _, url in { FONT, VFURL, ITURL } do
				ok(links[url] ~= nil, `{label}: {url} is linked`)
			end
			eq(links[OPTURL], nil, label .. ": no file came for the opted-out face")
		end

		test("09+26+03 version 2.0.2 flat fonts: a loose copy saves flat, its files beside it, and reopens with the same faces and opt-out", function()
			reset_log()
			local opened = {}
			for url, b in BYTES do
				table.insert(opened, { url = url, data = b })
			end
			local m = Library.import({ format = SavedNames.KEY, text = FTEXT, name = "Flat", assets = opened })
			local fd = Designs.get(m.did)
			local was = TypeFonts.FLAT_FONTS
			TypeFonts.FLAT_FONTS = true
			local okr, err = pcall(function()
				local first = flat_save(fd, FDIR .. ("/flat" .. SavedNames.EXT))
				check_flat(first, FDIR, "first copy")
				-- reopen the copy from what is beside it, then save it loose again
				local again = Library.import({ format = SavedNames.KEY, text = first, name = "Flat again", assets = companions(FDIR, first) })
				local ad = Designs.get(again.did)
				check_grouped(ad, "reopened")
				local second = flat_save(ad, FDIR .. ("/второй/flat" .. SavedNames.EXT))
				check_flat(second, FDIR .. "/второй", "second copy")
				-- with FLAT_FONTS off, the same design writes the grouped form (old readers' control)
				-- (after an edit: lane 26 caches an unchanged design's export, and FLAT_FONTS is a
				-- constant in the product, never part of that cache's key)
				TypeFonts.FLAT_FONTS = false
				ad.doc.children[1].name = "Grouped"
				local c = Designs.commit(ad, "Edit", "person")
				emit("changed", { did = ad.did, version = c.version })
				local grouped = z.json.decode(flat_save(ad, FDIR .. ("/grouped/flat" .. SavedNames.EXT)))
				local n = 0
				for _, fam in grouped.fonts or {} do
					ok(type(fam.styles) == "table", "FLAT_FONTS off: grouped " .. tostring(fam.name))
					n += #(fam.styles or {})
				end
				eq(n, 5, "FLAT_FONTS off: every face, grouped")
			end)
			TypeFonts.FLAT_FONTS = was
			assert(okr, err)
			eq(TypeFonts.FLAT_FONTS, BUILT_FLAT, "FLAT_FONTS is back to its built value outside this test")
		end)
	end
end

-- ── mixed drops: lanes 03, 12 and 20, every file to one owner ───────────
local DROP = "/fixtures/drop/"
local function dropped(name, text)
	local f = { path = DROP .. name, name = name }
	fs[f.path] = { text = text, modified = clock }
	picked[f.path] = true -- as the native drop hook does for dropped regular files
	return f
end
local function mixed()
	return {
		dropped("photo.png", PNG),
		dropped("logo.svg", "<svg xmlns='http://www.w3.org/2000/svg'><rect width='4' height='4'/></svg>"),
		dropped(("other" .. SavedNames.EXT), TEXT0),
		dropped("site.zcapture.json", "{\"format\":\"zcapture/1\"}"),
		dropped("Synthetic.ttf", "AAEAAA=="),
		dropped("tool.exe", "MZ"),
	}
end
local function index()
	return { order = {}, by = {} }
end
local VIEW = { peek = function() return { x = 0, y = 0, zoom = 1 } end }
local function none()
	return {}
end
local function deliveries()
	return { image_put = #LOG.image_put, svg = #LOG.p12_svg, capture = #LOG.dom_import, opened = #LOG.opened, fonts = #LOG.fonts, edits = #LOG.edits }
end

test("20: the capture claim is registered through file_session", function()
	local found = false
	for _, c in F.claims do
		found = found or c.id == "20-capture"
	end
	ok(found, "lane 20's claim is there")
end)

test("drops on the canvas: each file reaches one owner once", function()
	reset_log()
	local files = mixed()
	Media.drop(src, files, 10, 10, index, VIEW, none)
	local n = deliveries()
	eq(n.image_put, 1, "the picture stored once (lane 12)")
	eq(n.svg, 1, "the SVG converted once (lane 12)")
	eq(n.edits, 1, "placed in one edit")
	eq(n.capture, 1, "the capture imported once (lane 20)")
	eq(LOG.dom_import[1].did, d.did, "into the open design")
	eq(n.opened, 1, "the design file opened once (lane 03)")
	eq(LOG.opened[1], DROP .. ("other" .. SavedNames.EXT), "the dropped design file")
	eq(n.fonts, 1, "the font loaded once (lane 03)")
	ok(toasted("1 file not supported here"), "the .exe refused")
	eq(count(LOG.reads, DROP .. "photo.png"), 1, "the picture read once")
	eq(count(LOG.reads, DROP .. "site.zcapture.json"), 1, "the capture read once")
	eq(count(LOG.reads, DROP .. "tool.exe"), 0, "the refused file never read")
	ok(F.grants[DROP .. ("other" .. SavedNames.EXT)] ~= nil, "the design kept as a write grant")
	eq(F.grants[DROP .. "photo.png"], nil, "a picture is not")
	eq(F.grants[DROP .. "site.zcapture.json"], nil, "a capture is not")
	eq(F.grants[DROP .. "tool.exe"], nil, "a refused file is not")
end)

test("12: the assembled Shell attaches tab/p12_host, and its attach provides the media clipboard's services", function()
	local attach = 'require("./p12_host").attach(ext_ctx)'
	local active = 0
	for line in string.gmatch(SRC.shell_src, "[^\n]+") do
		local code = string.match(line, "^(.-)%-%-") or line -- (a commented-out hook doesn't count)
		if string.find(code, attach, 1, true) then
			active += 1
		end
	end
	eq(active, 1, "tab/shell.luau attaches p12_host once, in live code")
	local body = string.match(SRC["tab/p12_host"], "function M%.attach%(.-\nend\n")
	ok(body ~= nil and string.find(body, "M.provide()", 1, true) ~= nil, "p12_host's attach calls its provide")
end)

test("drops on the canvas without the Shell's services reach no lane 03 owner; the Shell's attach restores them", function()
	Media.provide({}) -- as before any Shell attached
	reset_log()
	Media.drop(src, mixed(), 10, 10, index, VIEW, none)
	local n = deliveries()
	eq(n.capture, 0, "no capture import without the file session")
	eq(n.opened, 0, "no design file opened without the file session")
	eq(n.fonts, 0, "no font loaded without the file session")
	local ctx = { source = src }
	local release = Host.attach(ctx) -- what the Shell runs for an editor
	reset_log()
	Media.drop(src, mixed(), 10, 10, index, VIEW, none)
	n = deliveries()
	eq(n.capture, 1, "the capture imported once (lane 20)")
	eq(n.opened, 1, "the design file opened once (lane 03)")
	eq(n.fonts, 1, "the font loaded once (lane 03)")
	eq(n.image_put, 1, "the picture stored once (lane 12)")
	release()
	eq(ctx.p12_closed, true, "the editor's release marks it closed")
end)

test("drops on a panel with the board open: the same single deliveries", function()
	reset_log()
	F.grants = {}
	Media.attach(src, index, VIEW, none)
	F.drop(mixed(), "editor", "panel", src, nil, nil)
	local n = deliveries()
	eq(n.image_put, 1, "picture once")
	eq(n.svg, 1, "SVG once")
	eq(n.capture, 1, "capture once")
	eq(n.opened, 1, "design file once")
	eq(n.fonts, 1, "font once")
end)

test("drops on a panel with no board: lane 03 keeps the pictures, still once", function()
	reset_log()
	Media.canvas = nil
	F.drop(mixed(), "editor", "panel", src, nil, nil)
	local n = deliveries()
	eq(n.image_put, 1, "picture stored once (lane 03's own fill path)")
	eq(n.capture, 1, "capture once")
	eq(n.svg + n.opened, 2, "SVG and design file each once (both open as designs)")
	eq(n.fonts, 1, "font once")
end)

test("drops on home: a capture makes a new design, a picture is refused", function()
	reset_log()
	F.drop({ dropped("home.zcapture.json", "{}"), dropped("pic.png", PNG) }, "home", "panel", nil, nil, nil)
	eq(#LOG.dom_import, 1, "captured once")
	eq(LOG.dom_import[1].did, nil, "as a new design")
	eq(#LOG.image_put, 0, "a picture has no board on home")
	ok(toasted("1 file not supported here"), "and says so")
end)

test("drops of files the host did not hand over are refused safely", function()
	reset_log()
	local ghost = { path = "/fixtures/elsewhere/secret.zcapture.json", name = "secret.zcapture.json" }
	local ghost_png = { path = "/fixtures/elsewhere/secret.png", name = "secret.png" }
	fs[ghost.path] = { text = "{}", modified = clock }
	fs[ghost_png.path] = { text = PNG, modified = clock }
	Media.attach(src, index, VIEW, none)
	F.drop({ ghost, ghost_png }, "editor", "panel", src, nil, nil)
	eq(#LOG.dom_import, 0, "an unpicked capture is never imported")
	eq(#LOG.image_put, 0, "an unpicked picture is never stored")
	eq(#LOG.reads, 0, "nothing was read")
	eq(F.grants[ghost.path], nil, "and nothing granted")
end)

-- ── lane 30 ledger rows 003, 006-011 and 150, each clause on its real operation ──
-- Lane 30's probes look for `save`, `recovery`, `workspace` and friends; lane 03 serves them as
-- file_prepare/file_saved, file_recovery, file_workspace and file_recents, and does Save, reveal
-- and every read or write in the window. Each test names the ledger row it is evidence for.
local LDIR = "/fixtures/ledger"
local LPATH = LDIR .. ("/kit" .. SavedNames.EXT)
local LTEXT = z.json.encode({ version = "2.6", children = { { type = "frame", id = "kit", name = "Kit", width = 120, height = 80, children = {
	{ type = "rectangle", id = "pic", width = 40, height = 40, fill = { type = "image", url = "images/pic.png", mode = "fill" } },
} } } })
local LFILE = { path = LPATH, name = ("kit" .. SavedNames.EXT) }
local ld, lsrc
local function ledit(name)
	ld = Designs.get(ld.did)
	ld.doc.children[1].name = name
	local c = Designs.commit(ld, "Edit", "person")
	emit("changed", { did = ld.did, version = c.version })
end
local function recent_for(path)
	for _, r in served.file_recents({}).files do
		if r.path == path then
			return r
		end
	end
	return nil
end

test("[006] a picked design file opens linked in place; the file is unchanged until a save", function()
	reset_log()
	disk_write(LPATH, LTEXT)
	picked[LPATH] = true
	-- what the opener does with a picked file: read it, import it with its companions, link it
	local text = fs[LPATH].text
	local pic = Images.put(PNG)
	local m = Library.import({ format = SavedNames.KEY, text = text, name = "Kit", assets = { { url = "images/pic.png", key = pic.key } } })
	ld = Designs.get(m.did)
	lsrc = source_of(ld)
	F.linked_open({ did = ld.did, version = ld.version }, LFILE, text)
	local st = served.file_status({ did = ld.did })
	eq(st.link and st.link.path, LPATH, "the status says which file it is linked to (the linked flag)")
	eq(F.status(ld.did).state, "saved", "and that it matches the file")
	eq(#LOG.writes, 0, "opening writes nothing")
	ledit("Edited")
	eq(F.status(ld.did).state, "unsaved", "an edit is unsaved, not written")
	eq(fs[LPATH].text, LTEXT, "the file is unchanged")
	-- a picked file that is not a design file is imported as a copy and never linked
	local svg = Library.import({ format = SavedNames.KEY, text = LTEXT, name = "Not a file" })
	F.linked_open({ did = svg.did, version = 0 }, { path = LDIR .. "/logo.svg", name = "logo.svg" }, "<svg/>")
	eq(served.file_status({ did = svg.did }).link, nil, "a non-design file file is never linked")
end)

test("[007] Save writes in place with the disk guard; Save As moves the link; autosave writes after idle", function()
	reset_log()
	F.save(lsrc)
	eq(#LOG.writes, 1, "one write")
	eq(LOG.writes[1].path, LPATH, "in place")
	local ex = LOG.writes[1].opts and LOG.writes[1].opts.expect
	ok(ex and ex.size == #LTEXT, "guarded by the size and time last seen, so another app's change is never overwritten")
	ok(string.find(fs[LPATH].text, "Edited", 1, true), "the edit is in the file")
	eq(F.status(ld.did).state, "saved", "saved")
	-- Save As: the link moves, the old file stays as it was
	reset_log()
	local before = fs[LPATH].text
	local moved = { path = LDIR .. ("/kit 2" .. SavedNames.EXT), name = ("kit 2" .. SavedNames.EXT) }
	next_save = moved
	ledit("Moved")
	F.save_as(lsrc, false)
	local v = (states["design-lab.files.view"]:peek() or {})[ld.did]
	if v and v.kind == "deps" then
		F.confirm_deps(lsrc, v, false)
	end
	ok(fs[moved.path] and string.find(fs[moved.path].text, "Moved", 1, true), "Save As writes the new file")
	eq(F.status(ld.did).link.path, moved.path, "and links there")
	eq(fs[LPATH].text, before, "the old file is untouched")
	-- autosave
	reset_log()
	F.set_autosave(lsrc, true)
	local w = F.watch(lsrc)
	ledit("Autosaved")
	for _ = 1, 4 do
		run_timers(2500)
	end
	w()
	ok(string.find(fs[moved.path].text, "Autosaved", 1, true), "autosave wrote after the idle time")
	eq(LOG.writes[1] and LOG.writes[1].path, moved.path, "to the linked file only")
	F.set_autosave(lsrc, false)
end)

test("[003] rename keeps the file link; duplicate copies the whole design, unlinked, leaving the original alone", function()
	reset_log()
	local here = F.status(ld.did).link.path
	local disk = fs[here].text
	Designs.rename(ld.did, "Renamed kit")
	eq(served.file_status({ did = ld.did }).link.path, here, "a rename keeps the link")
	eq(fs[here].text, disk, "and never touches the file")
	ld = Designs.get(ld.did)
	local r = served.duplicate({ did = ld.did })
	ok(r.did and r.did ~= ld.did, "a new design")
	eq(r.name, "Renamed kit copy", "named as a copy")
	local cd = Designs.get(r.did)
	eq(z.json.encode(cd.doc), z.json.encode(ld.doc), "with the whole document")
	eq(Images.links(cd.did)["images/pic.png"], Images.links(ld.did)["images/pic.png"], "and its linked picture")
	eq(served.file_status({ did = cd.did }).link, nil, "linked to no file")
	for _, f in served.file_recents({}).files do
		ok(f.did ~= cd.did, "and not in recent files")
	end
	-- the copy's export is lane 26's, with the same companions
	local zc, zo = Library.export(cd, (SavedNames.KEY .. "-project")), Library.export(ld, (SavedNames.KEY .. "-project"))
	eq(#(zc.assets or {}), #(zo.assets or {}), "the copy packages the same companions")
	-- editing the copy leaves the original and its file alone
	cd.doc.children[1].name = "Only the copy"
	Designs.commit(cd, "Edit", "person")
	eq(Designs.get(ld.did).doc.children[1].name, ld.doc.children[1].name, "the original is unchanged")
	eq(fs[here].text, disk, "and so is its file")
	eq(#LOG.writes, 0, "nothing was written")
	-- the window's menu row does the same and says so
	local n = #Designs.list()
	F.duplicate(lsrc)
	eq(#Designs.list(), n + 1, "the menu's Duplicate makes one copy")
	ok(toasted("Duplicated as Renamed kit copy"), "and says so")
	ok(not pcall(served.duplicate, { did = "no-such-design" }), "an unknown design is refused")
	ok(not pcall(served.duplicate, {}), "a call without a design is refused")
end)

test("[003] Show in folder reveals only the linked file the user picked", function()
	reset_log()
	fake_ui.reveal_file = function(file)
		reachable(file, "ui.reveal_file")
		table.insert(LOG.revealed, file.path)
		return resolved(nil)
	end
	F.reveal(lsrc)
	eq(#LOG.revealed, 1, "one reveal")
	eq(LOG.revealed[1], F.status(ld.did).link.path, "of the linked file")
	local copy = served.duplicate({ did = ld.did })
	F.reveal(source_of(Designs.get(copy.did)))
	eq(#LOG.revealed, 1, "a local design reveals nothing")
	local path = F.status(ld.did).link.path
	local grant = F.grants[path]
	F.grants[path] = nil
	F.reveal(lsrc)
	eq(#LOG.revealed, 1, "a file not picked in this run is not revealed")
	F.grants[path] = grant
	fake_ui.reveal_file = nil
end)

test("[011] workspace folder: choose, change, no folder; Save As starts there; recent folders come from recent files", function()
	reset_log()
	local copy = served.duplicate({ did = ld.did })
	local cs = source_of(Designs.get(copy.did))
	local function dialog_folder()
		F.refresh(copy.did)
		next_save = nil
		F.save_as(cs, false)
		return LOG.save_dirs[#LOG.save_dirs]
	end
	served.file_workspace({ action = "set", path = "/fixtures/ws-a" })
	eq(served.file_workspace({}).workspace.path, "/fixtures/ws-a", "chosen")
	eq(dialog_folder(), "/fixtures/ws-a", "Save As of a local design starts in the workspace")
	served.file_workspace({ action = "set", path = "/fixtures/ws-b" })
	eq(dialog_folder(), "/fixtures/ws-b", "a changed workspace moves it")
	served.file_workspace({ action = "clear" })
	eq(served.file_workspace({}).workspace.none, true, "no-folder mode")
	eq(dialog_folder(), F.last_folder, "with no folder, the last folder used")
	local folders = served.file_recents({}).folders
	ok(table.find(folders, LDIR) ~= nil, "recent folders come from recent files: " .. table.concat(folders, ", "))
	eq(#LOG.writes, 0, "choosing folders writes nothing")
end)

test("[009] each failure says what happened and what to do; the work is kept", function()
	for _, case in {
		{ "Permission denied (os error 13)", "permission" },
		{ "Read-only file system (os error 30)", "read" },
		{ "No space left on device (os error 28)", "space" },
	} do
		reset_log()
		local here = F.status(ld.did).link.path
		local before = fs[here].text
		fail_next_write = case[1]
		ledit("Fails " .. case[2])
		F.save(lsrc)
		eq(fs[here].text, before, case[2] .. ": the file is unchanged")
		local st = F.status(ld.did)
		ok(st.link.error ~= nil, case[2] .. ": the link says why")
		local d = Rules.diagnose(case[1])
		ok(d.title and d.detail and d.title ~= "" and d.detail ~= "", case[2] .. ": diagnosed as " .. tostring(d.title))
		ok(toasted(d.title), case[2] .. ": and shown")
		local rec = served.file_recovery({ action = "list", did = ld.did }).items[1]
		ok(rec and rec.snapshots[1].state == "failed", case[2] .. ": the work is kept as a recovery copy")
		F.show(ld.did, nil)
	end
	F.save(lsrc)
	ok(string.find(fs[F.status(ld.did).link.path].text, "Fails space", 1, true), "the next save writes it")
end)

test("[010] a failed write's copy survives a restart and restores as one step", function()
	reset_log()
	local here = F.status(ld.did).link.path
	fail_next_write = "Input/output error (os error 5)"
	ledit("Keep me")
	F.save(lsrc)
	boot()
	install_service()
	local rec = served.file_recovery({ action = "list", did = ld.did }).items[1]
	ok(rec and #rec.snapshots >= 1, "listed after the restart")
	local snap = rec.snapshots[1]
	local got = served.file_recovery({ action = "get", did = ld.did, id = snap.id })
	ok(string.find(got.text, "Keep me", 1, true), "the copy holds the edit")
	ledit("Moved on")
	local res = served.file_recovery({ action = "restore", did = ld.did, id = snap.id })
	ok(res.restored, "restored")
	eq(Designs.get(ld.did).doc.children[1].name, "Keep me", "the work is back")
	ok(not string.find(fs[here].text, "Keep me", 1, true), "and nothing was written by the restore")
	lsrc = source_of(Designs.get(ld.did))
end)

test("[003] clear recents empties recent files and folders, and keeps every design and link", function()
	local before = #Designs.list()
	local r = served.file_recents({ action = "clear" })
	eq(#r.files, 0, "no recent files")
	eq(#r.folders, 0, "no recent folders")
	eq(#Designs.list(), before, "every design is kept")
	ok(served.file_status({ did = ld.did }).link ~= nil, "and the link")
	eq(recent_for(LPATH), nil, "the opened file is gone from recents")
end)

-- [008] and [150] are the packaging tests above (Save with assets beside a copy, lane 26's ZIP with
-- its dependency record, fonts, missing and restricted files); [010] also has the crash test.

-- ── [003] delete with duplicates, both ways, and stale handles ───────────
-- The service's `delete` (service.luau): lane 26's design_project.forget, then Designs.delete, then the
-- `designs` event with `deleted`.
local function delete_design(did)
	Project.forget(did)
	Designs.delete(did)
	emit("designs", { deleted = did })
end
local function fresh_linked(name)
	local path = LDIR .. "/" .. name .. SavedNames.EXT
	disk_write(path, LTEXT)
	picked[path] = true
	local pic = Images.put(PNG)
	local m = Library.import({ format = SavedNames.KEY, text = LTEXT, name = name, assets = { { url = "images/pic.png", key = pic.key } } })
	local dd = Designs.get(m.did)
	local file = { path = path, name = name .. SavedNames.EXT }
	F.linked_open({ did = dd.did, version = dd.version }, file, LTEXT)
	return dd, source_of(dd), file
end
local function stale_handles_refused(did, label)
	for _, call in {
		{ "file_status", { did = did } }, { "file_prepare", { did = did, reason = "save" } },
		{ "file_autosave", { did = did, on = true } }, { "file_link", { did = did, path = LDIR .. ("/x" .. SavedNames.EXT) } },
		{ "file_unlink", { did = did } }, { "duplicate", { did = did } },
		{ "file_reload", { did = did, text = LTEXT } },
	} do
		ok(not pcall(served[call[1]], call[2]), `{label}: {call[1]} on the deleted design is refused`)
	end
end

test("[003] duplicate, delete the copy, reopen the original: the original and its file are whole", function()
	reset_log()
	local od, os_, ofile = fresh_linked("orig-a")
	local before_doc = z.json.encode(Designs.get(od.did).doc)
	local before_links = z.json.encode(Images.links(od.did))
	local before_zip = Library.export(od, (SavedNames.KEY .. "-project"))
	local copy = served.duplicate({ did = od.did })
	local csrc = source_of(Designs.get(copy.did))
	delete_design(copy.did)
	eq(Designs.exists(copy.did), false, "the copy is gone")
	stale_handles_refused(copy.did, "copy")
	reset_log()
	F.save(csrc)
	eq(#LOG.writes, 0, "a save from the copy's old tab writes nothing")
	eq(Designs.exists(od.did), true, "the original exists")
	eq(z.json.encode(Designs.get(od.did).doc), before_doc, "with its document")
	eq(z.json.encode(Images.links(od.did)), before_links, "and its picture links")
	ok(Images.get(string.sub(Images.links(od.did)["images/pic.png"], 5)) ~= nil, "whose bytes are still stored")
	local zip = Library.export(od, (SavedNames.KEY .. "-project"))
	eq(zip.text, before_zip.text, "its export is unchanged")
	eq(served.file_status({ did = od.did }).link.path, ofile.path, "still linked to its file")
	eq(fs[ofile.path].text, LTEXT, "which is untouched")
	-- reopen from recent files: the design it is linked to
	local entry = recent_for(ofile.path)
	eq(entry and entry.did, od.did, "recent files point at the original")
	local opened = nil
	F.open_recent(nil, entry, function(did) opened = did end)
	eq(opened, od.did, "reopening opens the original")
	for _, it in served.file_recovery({ action = "list" }).items do
		ok(it.did ~= copy.did, "no recovery entry for the deleted copy")
	end
	local _ = os_
end)

test("[003] inverse: duplicate, delete the original: the copy stays whole and the file reopens as a file", function()
	reset_log()
	local od, osrc, ofile = fresh_linked("orig-b")
	local copy = served.duplicate({ did = od.did })
	local cd = Designs.get(copy.did)
	local copy_doc = z.json.encode(cd.doc)
	local copy_pic = Images.links(cd.did)["images/pic.png"]
	local copy_zip = Library.export(cd, (SavedNames.KEY .. "-project"))
	delete_design(od.did)
	stale_handles_refused(od.did, "original")
	reset_log()
	F.save(osrc)
	F.set_autosave(osrc, true)
	eq(#LOG.writes, 0, "the original's old tab writes nothing")
	eq(fs[ofile.path].text, LTEXT, "and its file is untouched")
	eq(z.json.encode(Designs.get(cd.did).doc), copy_doc, "the copy's document is whole")
	eq(Images.links(cd.did)["images/pic.png"], copy_pic, "its picture link is kept")
	ok(Images.get(string.sub(copy_pic, 5)) ~= nil, "with its bytes")
	local zip = Library.export(cd, (SavedNames.KEY .. "-project"))
	eq(#(zip.assets or {}), #(copy_zip.assets or {}), "its export packages the same companions")
	eq(served.file_status({ did = cd.did }).link, nil, "the copy is still linked to no file")
	-- the file's recent entry no longer names a design: reopening reads the file again
	local entry = recent_for(ofile.path)
	ok(entry ~= nil, "the file stays in recent files")
	eq(entry.did, nil, "without the deleted design")
	reset_log()
	local via_design = nil
	F.open_recent(nil, entry, function(did) via_design = did end)
	eq(via_design, nil, "no design to open")
	eq(LOG.opened[1], ofile.path, "the file is opened again instead")
end)

test("26+03: a picture with new bytes under the same url reaches the next copy, even if lane 26's rebase fails", function()
	reset_log()
	local PNG2 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=="
	local od, osrc, ofile = fresh_linked("pic-change")
	local _ = Library.export(od, (SavedNames.KEY .. "-project")) -- lane 26's cache now holds the first picture
	local newpic = Images.put(PNG2)
	local real = Check.remember
	Check.remember = function() error("remember failed (test)") end
	local okr, err = pcall(served.file_reload, { did = od.did, text = LTEXT, size = #LTEXT, modified = fs[ofile.path].modified,
		assets = { { url = "images/pic.png", key = newpic.key } } })
	Check.remember = real
	ok(okr, "the reload completes: " .. tostring(err))
	eq(Images.links(od.did)["images/pic.png"], "img:" .. newpic.key, "the design now links the new picture")
	od = Designs.get(od.did)
	osrc = source_of(od)
	next_save = { path = LDIR .. ("/pic-out/kit" .. SavedNames.EXT), name = ("kit" .. SavedNames.EXT) }
	F.save_as(osrc, true)
	local v = (states["design-lab.files.view"]:peek() or {})[od.did]
	eq(v and v.kind, "deps", "the plan shows")
	F.confirm_deps(osrc, v, true)
	eq(fs[LDIR .. "/pic-out/images/pic.png"] and fs[LDIR .. "/pic-out/images/pic.png"].text, Images.get(newpic.key).base64, "the copy has the new picture's bytes")
	F.show(od.did, nil)
end)

stop_watch()
S.finish()
