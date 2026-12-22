--!nonstrict
local SavedNames = require("../engine/saved_names")
-- Files (lane 03, reports/03-contract.md): a design as a design file on disk.
-- Save writes the linked file in place, Save As links a new one (optionally
-- with its assets beside it), autosave follows edits, and a watch notices when
-- another app changed the file. Every write is preceded by a recovery copy in
-- the service and guarded against an external change, so nothing on disk is
-- replaced unseen and nothing typed here is lost when a write fails.
--
-- The host only lets a window read and write files the person picked in this
-- run (open, save or drop). After a restart the first Save asks to confirm the
-- location with the save dialog, prefilled.
local ui = require("./pointer").ui
local Rules = require("../engine/file_rules")
local M = {}

local zeron = nil
local function z()
	if not zeron then
		zeron = require("../zeron")("design-lab")
	end
	return zeron
end
local function service()
	return z().service()
end

-- Picked files this run, by path: what ui.read_file and ui.write_file accept.
M.grants = {} :: { [string]: any }
-- init.luau's open_file(panel, done, file), set by the build.
M.opener = nil :: any
-- The toast of the editor in focus (ext ctx), else the window's.
M.toaster = nil :: any

local AUTOSAVE_IDLE_MS = 1500
local WATCH_MS = 2500
-- While autosave is paused, a new try (one held copy, never a write) at most this often after edits.
local PAUSED_RETRY_MS = 60000
local WATCH_READ_MS = 8000
local READ_LIMIT = 24 * 1024 * 1024
local WATCH_READ_LIMIT = 4 * 1024 * 1024

local function toast(title: string, body: string?, tone: string?)
	if M.toaster then
		local ok = pcall(M.toaster, title, body, tone)
		if ok then
			return
		end
	end
	z().toast(if body then `{title}. {body}` else title)
end

-- A component placed as an element: the gallery and editor keep their trees in state, which holds
-- elements but not the component userdata `ui.component` returns, so each one is built here.
local function component(fn: () -> Node): Node
	return (ui.component(fn) :: any)({})
end

local function native(name: string): any
	local ok, f = pcall(function()
		return (ui :: any)[name]
	end)
	return if ok and type(f) == "function" then f else nil
end
M.native = native

function M.grant(file: any)
	if type(file) == "table" and type(file.path) == "string" then
		M.grants[file.path] = file
	end
end

-- ── status store, one record per design ─────────────────────────────────

local store = nil
local function states(): any
	if not store then
		store = ui.state("design-lab.files", {} :: { [string]: any })
	end
	return store
end
local busy: { [string]: string } = {}
local listening = false
local tried: { [string]: number } = {} -- last paused autosave try
local rechecked: { [string]: boolean } = {} -- lane 26 repaired something since

local function put(did: string, st: any)
	local all = table.clone(states():peek() or {})
	local old = all[did]
	if type(st) == "table" then
		-- service replies and state values are read-only on the host: write into a copy
		st = table.clone(st)
		st.busy = busy[did]
		if old and old.view_conflict and st.state == "conflict" then
			st.view_conflict = true
		end
	end
	-- a confirmed "Save anyway" ends when the file changes on disk, the design is unlinked or linked elsewhere
	local a = M.accepted[did]
	if a then
		local l = type(st) == "table" and st.link or nil
		if not l or l.conflict or (l.path ~= a.path and not a.new) then
			M.accepted[did] = nil
		end
	end
	all[did] = st
	states():set(all)
end

local function patch(did: string, fields: any)
	local all = table.clone(states():peek() or {})
	local st = table.clone(all[did] or { did = did, state = "local" })
	for k, v in fields do
		st[k] = v
	end
	if st.link then
		st.state = Rules.state(st.link, st.version)
	end
	all[did] = st
	states():set(all)
end

function M.status(did: string): any
	return (states():peek() or {})[did]
end

function M.refresh(did: string, done: ((any) -> ())?)
	service():call("file_status", { did = did }):after(function(st)
		put(did, st)
		if done then
			done(st)
		end
	end, function() end)
end

local function listen()
	if listening then
		return
	end
	listening = true
	local s = service()
	pcall(function()
		s:on("file_status", function(e)
			if type(e) == "table" and type(e.did) == "string" and M.status(e.did) then
				M.refresh(e.did)
			end
		end)
		s:on("design_file_check", function(e)
			if type(e) == "table" and type(e.did) == "string" then
				rechecked[e.did] = true
			end
		end)
		s:on("changed", function(e)
			if type(e) == "table" and type(e.did) == "string" and type(e.version) == "number" then
				local st = M.status(e.did)
				if st and st.link then
					patch(e.did, { version = e.version, edited_at = ui.now() })
				end
			end
		end)
	end)
end

local function set_busy(did: string, what: string?)
	busy[did] = what
	patch(did, { busy = what })
end

-- ── promises ────────────────────────────────────────────────────────────

local function call(name: string, args: any, ok: (any) -> (), fail: ((any) -> ())?, timeout: number?)
	service():call(name, args, { timeout = timeout or 120 }):after(ok, function(e)
		if fail then
			fail(e)
		else
			toast("Design Lab", tostring(e), "danger")
		end
	end)
end

local function info_of(file: any, done: (any?) -> ())
	local f = native("file_info")
	if not f then
		done(nil)
		return
	end
	local ok, p = pcall(f, file)
	if not ok then
		done(nil)
		return
	end
	p:after(function(i)
		done(if type(i) == "table" then i else nil)
	end, function()
		done(nil)
	end)
end

-- ── views shown in the file popover ─────────────────────────────────────
-- views[did] = { kind = "menu"|"conflict"|"compare"|"diag"|"deps"|"reload", ... }
local views = nil
local function view_state(): any
	if not views then
		views = ui.state("design-lab.files.view", {} :: { [string]: any })
	end
	return views
end
function M.show(did: string, v: any?)
	local all = table.clone(view_state():peek() or {})
	all[did] = v
	view_state():set(all)
end
local function view_of(did: string): any
	return (view_state():get() or {})[did]
end

local function fail_write(source: any, snapshot: string?, path: string?, err: any, quiet: boolean?)
	call("file_failed", { did = source.did, snapshot = snapshot, error = tostring(err), path = path }, function(res)
		put(source.did, res.status)
		local d = res.diagnostic
		if quiet and d.code ~= "changed" then
			return
		end
		if d.code == "changed" then
			M.show(source.did, { kind = "conflict" })
		else
			M.show(source.did, { kind = "diag", diagnostic = d, path = path })
		end
		toast(d.title, d.detail, "danger")
	end)
end

-- ── the write ───────────────────────────────────────────────────────────

-- Writes prepared bytes to `file`, guarded by the stat last seen, and tells
-- the service. `opts`: { expect, version, link (true when this is now the
-- design's file), assets (plan rows to put beside it), quiet }.
local function write(source: any, file: any, prep: any, opts: any, done: (() -> ())?)
	local did = source.did
	local wopts = nil
	if opts.expect and native("file_info") then
		wopts = { expect = opts.expect }
	end
	local ok, p = pcall(ui.write_file, file, prep.text, wopts)
	if not ok then
		set_busy(did, nil)
		fail_write(source, prep.snapshot, file.path, p, opts.quiet)
		return
	end
	p:after(function()
		info_of(file, function(i)
			local function finish(extra: string?)
				call("file_saved", {
					did = did, version = prep.version, path = file.path, name = file.name or Rules.basename(file.path),
					snapshot = prep.snapshot, hash = prep.hash,
					size = if i then i.size else #prep.text, modified = if i then i.modified else nil,
				}, function(st)
					set_busy(did, nil)
					put(did, st)
					if not opts.quiet then
						toast(`Saved {file.name or Rules.basename(file.path)}`, extra, nil)
					end
					if done then
						done()
					end
				end, function(e)
					set_busy(did, nil)
					toast("Saved, but the link was not updated", tostring(e), "danger")
				end)
			end
			if opts.assets and #opts.assets > 0 then
				M.companions(file, opts.assets, function(written, kept, failed)
					local parts = {}
					if written > 0 then
						table.insert(parts, `{written} assets written`)
					end
					if kept > 0 then
						table.insert(parts, `{kept} existing kept`)
					end
					if #failed > 0 then
						table.insert(parts, `{#failed} failed: {failed[1]}`)
					end
					finish(if #parts > 0 then table.concat(parts, ", ") else nil)
				end)
			else
				finish(nil)
			end
		end)
	end, function(e)
		set_busy(did, nil)
		fail_write(source, prep.snapshot, file.path, e, opts.quiet)
	end)
end

-- Companions beside a picked design file, one at a time (never overwriting).
function M.companions(file: any, rows: { any }, done: (number, number, { string }) -> ())
	local put_companion = native("write_companion")
	local written, kept, failed = 0, 0, {}
	if not put_companion then
		done(0, 0, { "this Zeron build cannot write assets beside a file; use Export design project (.zip)" })
		return
	end
	local function step(i: number)
		local row = rows[i]
		if not row then
			done(written, kept, failed)
			return
		end
		local function wrote(data: any)
			local ok, p = pcall(put_companion, file, row.name, data)
			if not ok then
				table.insert(failed, `{row.name}: {p}`)
				step(i + 1)
				return
			end
			p:after(function()
				written += 1
				step(i + 1)
			end, function(e)
				if Rules.diagnose(e).code == "exists" then
					kept += 1
				else
					table.insert(failed, `{row.name}: {Rules.diagnose(e).title}`)
				end
				step(i + 1)
			end)
		end
		if type(row.key) == "string" then
			service():call("image_get", { key = row.key }, { timeout = 60 }):after(function(img)
				wrote({ base64 = img.base64 })
			end, function(e)
				table.insert(failed, `{row.name}: {tostring(e)}`)
				step(i + 1)
			end)
		elseif type(row.base64) == "string" then
			wrote({ base64 = row.base64 })
		elseif type(row.text) == "string" then
			wrote(row.text)
		else
			-- nothing to write: said, never skipped silently or written empty
			table.insert(failed, `{tostring(row.name)}: no bytes`)
			step(i + 1)
		end
	end
	step(1)
end

-- Reads the linked file and asks the service whether it is still the bytes
-- last synced. `done(same, text?, info?)`; `same` is nil when unreadable.
local function check_disk(source: any, file: any, done: (boolean?, string?, any?) -> ())
	info_of(file, function(i)
		if i and i.exists == false then
			done(nil, nil, i)
			return
		end
		if i and i.size and i.size > READ_LIMIT then
			done(nil, nil, i)
			return
		end
		local ok, p = pcall(ui.read_file, file)
		if not ok then
			done(nil, nil, i)
			return
		end
		p:after(function(text)
			call("file_check", { did = source.did, text = text, size = if i then i.size else #text, modified = if i then i.modified else nil }, function(res)
				put(source.did, res.status)
				done(res.same, text, i)
			end, function()
				done(nil, text, i)
			end)
		end, function()
			done(nil, nil, i)
		end)
	end)
end

-- Save: in place when linked, else Save As. opts = { auto, force }.
-- A confirmed "Save anyway": good for one target, one content and one set of findings only.
M.accepted = {} :: { [string]: { path: string, hash: string?, key: string, new: boolean? } }

local function needs_review(did: string, prep: any, path: string): boolean
	local c = prep and prep.check
	if type(c) ~= "table" or (c.blocking or 0) <= 0 then
		return false
	end
	local a = M.accepted[did]
	return not (a and a.path == path and a.key == c.key and a.hash ~= nil and a.hash == prep.hash)
end

function M.save(source: any, opts: any?)
	opts = opts or {}
	local did = source.did
	listen()
	if busy[did] then
		if not opts.auto then
			toast("A save is already running")
		end
		return
	end
	if source.save and source.save:peek() ~= "saved" and source.save:peek() ~= nil then
		-- the last edit is still on its way to the service
		if opts.auto then
			return
		end
		ui.after(300, function()
			M.save(source, opts)
		end)
		return
	end
	local st = M.status(did)
	local link = st and st.link
	if not link then
		if opts.auto then
			return
		end
		M.save_as(source, false)
		return
	end
	local file = M.grants[link.path]
	if not file then
		if opts.auto then
			patch(did, { needs_confirm = true })
			return
		end
		-- Re-grant after a restart: the save dialog, prefilled with the linked file.
		ui.save_file({ title = `Confirm saving {link.name or Rules.basename(link.path)}`, directory = link.folder, name = link.name or Rules.basename(link.path), filters = { { "design file", { SavedNames.KEY } } } }):after(function(f)
			if not f then
				return
			end
			M.grant(f)
			if f.path ~= link.path then
				M.save_to(source, f, false)
				return
			end
			patch(did, { needs_confirm = false })
			M.save(source, opts)
		end, function(e)
			toast("Could not open the save dialog", tostring(e), "danger")
		end)
		return
	end
	set_busy(did, if opts.auto then "autosave" else "save")
	local function go(expect: any)
		call("file_prepare", { did = did, reason = if opts.auto then "autosave" else "save", path = link.path }, function(prep)
			if prep.paused then
				-- the service kept a held copy and handed back no bytes: the file stays as it is
				set_busy(did, nil)
				tried[did] = ui.now()
				local was = st and st.link and st.link.paused
				M.refresh(did)
				if not was then
					local first = type(prep.check) == "table" and prep.check.issues and (prep.check.issues[1] or (prep.check.losses or {})[1])
					toast("Autosave paused", first, nil)
				end
				return
			end
			if type(prep.text) ~= "string" then
				set_busy(did, nil)
				return
			end
			if needs_review(did, prep, link.path) then
				-- autosave never gets here with findings (the service pauses it); a manual save asks
				if opts.auto then
					set_busy(did, nil)
					return
				end
				set_busy(did, nil)
				M.show(did, { kind = "deps", file = file, prep = prep, expect = expect, mode = "save" })
				return
			end
			write(source, file, prep, { expect = expect, quiet = opts.auto }, nil)
		end, function(e)
			set_busy(did, nil)
			toast("Could not prepare the design file", tostring(e), "danger")
		end)
	end
	if opts.force then
		go(nil)
		return
	end
	info_of(file, function(i)
		local changed = i ~= nil and Rules.stat_changed(link, i)
		if i and i.exists == false then
			-- gone from disk: write it again where it was
			go({ absent = true })
			return
		end
		if i and not changed then
			go({ size = i.size, modified = i.modified })
			return
		end
		-- the stat moved (or this host has no stat): compare the bytes
		check_disk(source, file, function(same, _, i2)
			if same == false then
				set_busy(did, nil)
				if not opts.auto then
					M.show(did, { kind = "conflict" })
				end
				return
			end
			go(if i2 and i2.exists ~= false then { size = i2.size, modified = i2.modified } else nil)
		end)
	end)
end

-- Writes this design to a newly chosen file and links it.
function M.save_to(source: any, file: any, with_assets: boolean)
	local did = source.did
	if not Rules.is_design_file(file.name or file.path) then
		toast("Saved as a design file", "the reference editor opens files ending in design file", nil)
	end
	set_busy(did, "save as")
	call("file_prepare", { did = did, reason = "save as", assets = with_assets, path = file.path }, function(prep)
		local plan = prep.plan
		if (with_assets and plan and (#plan.write > 0 or #plan.missing > 0 or #plan.refused > 0)) or needs_review(did, prep, file.path) then
			set_busy(did, nil)
			M.show(did, { kind = "deps", file = file, prep = prep })
			return
		end
		write(source, file, prep, {}, nil)
	end, function(e)
		set_busy(did, nil)
		toast("Could not prepare the design file", tostring(e), "danger")
	end)
end

local function default_folder(st: any): string?
	if st and st.link and st.link.folder then
		return st.link.folder
	end
	local ws = st and st.workspace
	if type(ws) == "table" and type(ws.path) == "string" then
		return ws.path
	end
	if ws and ws.none then
		return M.last_folder
	end
	return M.cwd or M.last_folder
end

function M.save_as(source: any, with_assets: boolean?)
	listen()
	local st = M.status(source.did)
	ui.save_file({
		title = if with_assets then "Save design file with its assets" else "Save as design file",
		name = Rules.design_file_name(source.name or (st and st.name)),
		directory = default_folder(st),
		filters = { { "design file", { SavedNames.KEY } } },
	}):after(function(f)
		if not f then
			return
		end
		M.grant(f)
		M.last_folder = Rules.dirname(f.path)
		M.save_to(source, f, with_assets == true)
	end, function(e)
		toast("Could not open the save dialog", tostring(e), "danger")
	end)
end

-- A design file copy elsewhere; this design stays linked where it was.
function M.save_copy(source: any)
	listen()
	local st = M.status(source.did)
	ui.save_file({ title = "Save a copy", name = Rules.design_file_name(`{source.name or "Design"} copy`), directory = default_folder(st), filters = { { "design file", { SavedNames.KEY } } } }):after(function(f)
		if not f then
			return
		end
		M.grant(f)
		if st and st.link and f.path == st.link.path then
			M.save(source)
			return
		end
		call("file_prepare", { did = source.did, reason = "copy", path = f.path }, function(prep)
			local ok, p = pcall(ui.write_file, f, prep.text)
			if not ok then
				fail_write(source, prep.snapshot, f.path, p)
				return
			end
			p:after(function()
				call("file_copied", { did = source.did, snapshot = prep.snapshot, path = f.path, name = f.name }, function(s2)
					put(source.did, s2)
					toast(`Saved a copy as {f.name or Rules.basename(f.path)}`)
				end)
			end, function(e)
				fail_write(source, prep.snapshot, f.path, e)
			end)
		end)
	end, function(e)
		toast("Could not open the save dialog", tostring(e), "danger")
	end)
end

-- (003) A copy of the whole design in Design Lab, linked to no file.
function M.duplicate(source: any, done: ((any) -> ())?)
	call("duplicate", { did = source.did }, function(r)
		toast(`Duplicated as {r.name}`)
		if done then
			done(r)
		end
	end)
end

-- After a deps preview: write with the companions or without.
function M.confirm_deps(source: any, v: any, with_assets: boolean)
	M.show(source.did, nil)
	if v.prep.check then
		local st = M.status(source.did)
		local here = st and st.link and st.link.path
		-- `new`: a Save As target, not yet the link; kept until that write reports back
		M.accepted[source.did] = { path = v.file.path, hash = v.prep.hash, key = v.prep.check.key, new = here ~= v.file.path or nil }
	end
	set_busy(source.did, if v.mode == "save" then "save" else "save as")
	local plan = v.prep.plan
	write(source, v.file, v.prep, { assets = if with_assets and plan then plan.write else nil, expect = v.expect }, nil)
end

-- ── reading back ────────────────────────────────────────────────────────

local function linked_file(source: any, need: string, done: (any) -> ())
	local st = M.status(source.did)
	local link = st and st.link
	if not link then
		toast("This design is a local copy", "Save it as a design file first")
		return
	end
	local file = M.grants[link.path]
	if file then
		done(file)
		return
	end
	ui.open_files({ title = `{need} {link.name or Rules.basename(link.path)}`, directory = link.folder, filters = { { "design file", { SavedNames.KEY } } } }):after(function(files)
		local f = files and files[1]
		if not f then
			return
		end
		M.grant(f)
		if f.path ~= link.path then
			toast("That is a different file", `Choose {link.path}`, "danger")
			return
		end
		done(f)
	end, function(e)
		toast("Could not open the file dialog", tostring(e), "danger")
	end)
end

function M.compare(source: any)
	linked_file(source, "Compare with", function(file)
		local ok, p = pcall(ui.read_file, file)
		if not ok then
			toast("Could not read the file", tostring(p), "danger")
			return
		end
		p:after(function(text)
			call("file_compare", { did = source.did, text = text }, function(res)
				M.show(source.did, { kind = "compare", result = res })
			end)
		end, function(e)
			local d = Rules.diagnose(e)
			toast(d.title, d.detail, "danger")
		end)
	end)
end

-- Upload the pictures a design file links, then hand the rest to `done(assets)`.
local function upload(parts: { any }, done: ({ any }) -> ())
	local assets = {}
	local function step(i: number)
		local item = parts[i]
		while item and not string.match(item.url or "", "^%.?/?images/") do
			table.insert(assets, item)
			i += 1
			item = parts[i]
		end
		if not item then
			done(assets)
			return
		end
		service():call("image_put", { base64 = item.data }, { timeout = 60 }):after(function(img)
			table.insert(assets, { url = item.url, key = img.key })
			step(i + 1)
		end, function()
			step(i + 1)
		end)
	end
	step(1)
end
M.upload = upload

function M.companions_of(file: any, done: ({ any }) -> ())
	local f = native(SavedNames.HOST_COMPANIONS)
	if type(file[SavedNames.HOST_COMPANIONS_FIELD]) == "table" then
		done(file[SavedNames.HOST_COMPANIONS_FIELD])
		return
	end
	if not f then
		done({})
		return
	end
	local ok, p = pcall(f, file)
	if not ok then
		done({})
		return
	end
	p:after(function(list)
		done(if type(list) == "table" then list else {})
	end, function()
		done({})
	end)
end

function M.reload(source: any)
	linked_file(source, "Reload", function(file)
		set_busy(source.did, "reload")
		local ok, p = pcall(ui.read_file, file)
		if not ok then
			set_busy(source.did, nil)
			toast("Could not read the file", tostring(p), "danger")
			return
		end
		p:after(function(text)
			M.companions_of(file, function(parts)
				upload(parts, function(assets)
					info_of(file, function(i)
						call("file_reload", { did = source.did, text = text, assets = assets, size = if i then i.size else #text, modified = if i then i.modified else nil }, function(res)
							set_busy(source.did, nil)
							put(source.did, res.status)
							M.show(source.did, nil)
							toast("Loaded the version on disk", "Undo brings your version back")
						end, function(e)
							set_busy(source.did, nil)
							toast("Could not load the file", tostring(e), "danger")
						end)
					end)
				end)
			end)
		end, function(e)
			set_busy(source.did, nil)
			local d = Rules.diagnose(e)
			toast(d.title, d.detail, "danger")
		end)
	end)
end

function M.reveal(source: any)
	local st = M.status(source.did)
	local link = st and st.link
	if not link then
		return
	end
	local f = native("reveal_file")
	local file = M.grants[link.path]
	if f and file then
		local ok, p = pcall(f, file)
		if ok then
			p:after(function() end, function(e)
				toast("Could not show the file", tostring(e), "danger")
			end)
			return
		end
	end
	toast(link.path, if f then "Save or open it in this session to show it in its folder" else nil)
end

function M.set_autosave(source: any, on: boolean)
	call("file_autosave", { did = source.did, on = on }, function(st)
		put(source.did, st)
		if on and type(st) == "table" and st.state == "unsaved" then
			M.save(source, { auto = true })
		end
	end)
end

function M.unlink(source: any)
	call("file_unlink", { did = source.did }, function(st)
		put(source.did, st)
		toast("Kept as a local copy", "The file on disk is unchanged")
	end)
end

-- ── autosave and the watch, one loop per open editor ───────────────────

function M.watch(source: any): () -> ()
	listen()
	local did = source.did
	local alive = true
	local last_read = 0
	local function tick()
		if not alive then
			return
		end
		local st = M.status(did)
		local link = st and st.link
		local file = link and M.grants[link.path]
		if link and file and not busy[did] then
			-- autosave: linked, edited, idle, no conflict
			local idle = ui.now() - (st.edited_at or 0) >= AUTOSAVE_IDLE_MS
			local paused = type(link.paused) == "table" and link.paused or nil
			-- paused: try again only after a lane 26 repair, or after new edits and a minute
			local retry = st.state == "paused" and paused ~= nil
				and (rechecked[did] or (st.version ~= paused.version and ui.now() - (tried[did] or 0) >= PAUSED_RETRY_MS))
			if link.autosave and (st.state == "unsaved" or retry) and idle and not st.needs_confirm then
				if st.state == "paused" then
					tried[did] = ui.now()
					rechecked[did] = nil
				end
				M.save(source, { auto = true })
			elseif st.state ~= "conflict" then
				info_of(file, function(i)
					if i then
						if Rules.stat_changed(link, i) then
							check_disk(source, file, function() end)
						end
					elseif ui.now() - last_read >= WATCH_READ_MS and (link.size or 0) <= WATCH_READ_LIMIT then
						last_read = ui.now()
						check_disk(source, file, function() end)
					end
				end)
			end
		end
		ui.after(WATCH_MS, tick)
	end
	M.refresh(did)
	ui.after(WATCH_MS, tick)
	return function()
		alive = false
	end
end

-- ── opening ─────────────────────────────────────────────────────────────

-- After an import from a picked file: a design file becomes this design's file.
function M.linked_open(made: any, file: any, text: string?)
	if type(made) ~= "table" or not made.did or type(file) ~= "table" or type(file.path) ~= "string" then
		return
	end
	listen()
	M.grant(file)
	M.last_folder = Rules.dirname(file.path)
	if not Rules.is_design_file(file.name or file.path) then
		return
	end
	info_of(file, function(i)
		call("file_link", {
			did = made.did, path = file.path, name = file.name, text = text, version = made.version,
			size = if i then i.size else file.size, modified = if i then i.modified else nil,
		}, function(st)
			put(made.did, st)
		end, function() end)
	end)
end

function M.open_file(panel: any, file: any?)
	if not M.opener then
		toast("Open is not available here")
		return
	end
	M.opener(panel, nil, file)
end

-- A recent file: its design when it is still linked there, else the file
-- again (the dialog opens at it, since the grant ended with the last run).
function M.open_recent(panel: any, entry: any, open_design: ((string, string?) -> ())?)
	if entry.did and open_design then
		open_design(entry.did, entry.name)
		return
	end
	local file = M.grants[entry.path]
	if file then
		M.open_file(panel, file)
		return
	end
	ui.open_files({ title = `Open {entry.name or Rules.basename(entry.path)}`, directory = Rules.dirname(entry.path), [SavedNames.HOST_COMPANIONS] = true }):after(function(files)
		local f = files and files[1]
		if f then
			M.open_file(panel, f)
		end
	end, function(e)
		toast("Could not open the file dialog", tostring(e), "danger")
	end)
end

-- ── file types other lanes take ─────────────────────────────────────────
-- A lane registers the files it imports itself, checked before the generic document import on
-- every path: drops (home, editor, lane 12's canvas hand-off), recents and the Open picker.
-- Lane 20: `.zcapture.json` web captures. `take(file, info)`, info = { where, panel, source, edit, ctx }.
M.claims = {} :: { { id: string, test: (name: string) -> boolean, take: (file: any, info: any) -> () } }

function M.claim(id: string, test: (name: string) -> boolean, take: (file: any, info: any) -> ())
	for i, c in M.claims do
		if c.id == id then
			table.remove(M.claims, i)
			break
		end
	end
	table.insert(M.claims, { id = id, test = test, take = take })
end

-- True when the file went to its owner (or was refused because its owner is missing).
function M.take(file: any, info: any?): boolean
	if type(file) ~= "table" or type(file.path) ~= "string" then
		return false
	end
	local name = file.name or Rules.basename(file.path)
	for _, c in M.claims do
		local ok, yes = pcall(c.test, name)
		if ok and yes == true then
			local okt, err = pcall(c.take, file, info or {})
			if not okt then
				toast(`Could not open {name}`, tostring(err), "danger")
			end
			return true
		end
	end
	if Rules.kind_of(name) == "capture" then
		toast("Web captures need the web capture import", nil, "danger")
		return true
	end
	return false
end

-- Typed drops. `where` is "home" or "editor"; `source` the editor's.
-- Lane 12 owns placing pictures and SVG on the board (`tab/media_clipboard`); nil without it.
local function media(): any
	local ok, m = pcall(function()
		return require("./media_clipboard")
	end)
	if ok and type(m) == "table" and ((type(m.route) == "function" and type(m.drop_media) == "function") or (type(m.files) == "function" and type(m.kind) == "function")) then
		return m
	end
	return nil
end

-- Every dropped file goes to exactly one owner: in the editor, pictures and SVG to lane 12's
-- placement; designs open, fonts load (here); the rest is refused. Only designs are kept as
-- write grants, since only they get linked.
function M.drop(files: { any }, where: string, panel: any?, source: any?, edit: any?, ctx: any?)
	local designs, images, fonts, refused, placed = {}, {}, {}, {}, {}
	local m = if where == "editor" and source then media() else nil
	if m and type(m.route) == "function" and type(m.drop_media) == "function" then
		-- lane 12 places pictures and SVG on the open board; false (no board) leaves them to the path below
		local okr, list, rest = pcall(m.route, files)
		if okr and type(list) == "table" and #list > 0 then
			local okd, took = pcall(m.drop_media, list)
			if not okd then
				-- lane 12 had them and failed part way: never deliver them a second time here
				toast("Could not place the files", tostring(took), "danger")
			end
			if not okd or took then
				files = if type(rest) == "table" then rest else {}
			end
		end
		m = nil
	end
	local info = { where = where, panel = panel, source = source, edit = edit, ctx = ctx }
	for _, f in files or {} do
		if type(f) == "table" and type(f.path) == "string" then
			local name = f.name or Rules.basename(f.path)
			local kind = Rules.kind_of(name)
			if M.take(f, info) then
				continue
			elseif m and m.kind(name) then
				table.insert(placed, f)
			elseif kind == "design" then
				M.grant(f)
				table.insert(designs, f)
			elseif kind == "image" and source then
				table.insert(images, f)
			elseif kind == "font" then
				table.insert(fonts, f)
			else
				table.insert(refused, name)
			end
		end
	end
	if m and #placed > 0 then
		local c = ctx or {
			source = source,
			selection = function(): { string }
				return (source.selection and source.selection:peek()) or {}
			end,
			toast = toast,
		}
		local ok, err = pcall(m.files, c, placed, nil)
		if not ok then
			toast("Could not place the files", tostring(err), "danger")
		end
	end
	for _, f in designs do
		M.open_file(panel, f)
	end
	for _, f in fonts do
		local load = native("load_font")
		if load then
			local ok, p = pcall(load, f)
			if ok then
				p:after(function(families)
					local names = if type(families) == "table" then table.concat(families, ", ") else tostring(families)
					toast(`Font ready: {names}`, nil, nil)
				end, function(e)
					toast(`Could not load {f.name}`, tostring(e), "danger")
				end)
			end
		end
	end
	for _, f in images do
		M.drop_image(f, source, edit)
	end
	if #refused > 0 then
		toast(`{#refused} file{if #refused == 1 then "" else "s"} not supported here`, "Drop design file, .zdesign, SVG, HTML or ZIP designs, images or fonts", "danger")
	end
end

function M.drop_image(f: any, source: any, edit: any?)
	local ok, p = pcall(ui.read_file, f, { base64 = true })
	if not ok then
		toast("Could not read the image", tostring(p), "danger")
		return
	end
	p:after(function(bytes)
		service():call("image_put", { did = source.did, base64 = bytes, localMedia = true }, { timeout = 60 }):after(function(img)
			local fill = { type = "image", url = "media:" .. img.key, mode = "fit" }
			local ids = if source.selection then (source.selection:peek() or {}) else {}
			local apply = edit or source.edit
			if not apply then
				return
			end
			if #ids > 0 then
				local ops = {}
				for _, id in ids do
					table.insert(ops, { op = "update", id = id, props = { fill = fill } })
				end
				apply(ops, "Image fill")
			else
				local w, h = tonumber(img.w) or 400, tonumber(img.h) or 300
				local scale = math.min(1, 1200 / math.max(w, h, 1))
				apply({ { op = "insert", node = { type = "rectangle", name = string.gsub(f.name or "Image", "%.[%w]+$", ""), width = math.floor(w * scale), height = math.floor(h * scale), fill = fill } } }, "Drop image")
			end
		end, function(e)
			toast("Could not add the image", tostring(e), "danger")
		end)
	end, function(e)
		local d = Rules.diagnose(e)
		toast(d.title, d.detail, "danger")
	end)
end

-- ── the title bar chip and its popover ──────────────────────────────────

local LABEL = {
	["local"] = "Local copy", saved = "Saved", unsaved = "Unsaved", conflict = "Changed on disk", error = "Not saved",
	paused = "Autosave paused",
}

local function time_ago(at: number?): string
	if type(at) ~= "number" then
		return ""
	end
	local s = os.time() - at
	if s < 60 then
		return "just now"
	elseif s < 3600 then
		return `{s // 60} min ago`
	elseif s < 86400 then
		return `{s // 3600} h ago`
	end
	return `{s // 86400} d ago`
end

-- Keyboard shortcuts as the menu writes them.
M.KEYS = { save = "Ctrl+S", save_as = "Ctrl+Shift+S", open = "Ctrl+O" }

function M.chip(source: any, Kit: any, L: any, Look: any): Node
	return component(function(): Node
		listen()
		local did = source.did
		local open = ui.use_state(false)
		ui.on_cleanup(M.watch(source))
		local st = ui.computed(function(): any
			return (states():get() or {})[did] or { state = "local" }
		end)
		ui.effect(function()
			local v = view_of(did)
			if v and not open:peek() then
				open:set(true)
			end
		end)
		ui.effect(function()
			if not open:get() and view_of(did) then
				ui.after(0, function()
					if not open:peek() then
						M.show(did, nil)
					end
				end)
			end
		end)
		local function close()
			open:set(false)
			M.show(did, nil)
		end
		local function row(label: string, shortcut: string?, fn: () -> (), o: any?): Node
			return Kit.menu_item(L, {
				label = label, shortcut = shortcut, disabled = o and o.disabled, checked = o and o.checked, danger = o and o.danger,
				on_click = function()
					close()
					fn()
				end,
			})
		end
		local function text(s: string, o: any?): Node
			return ui.text { s, text_size = (o and o.size) or 12, weight = o and o.weight, color = (o and o.color) or L.fg, font = Look.UI, truncate = o and o.truncate, w_full = o and o.truncate, min_w = 0 }
		end
		local function actions(list: { any }): Node
			local items = {}
			for _, a in list do
				table.insert(items, Kit.button(L, { label = a[1], kind = a[3] or "secondary", id = a[4], on_click = function()
					a[2]()
				end }))
			end
			return ui.row { gap = 6, wrap = true, pt = 4, table.unpack(items) }
		end
		local function names(list: { string }?, title: string): Node
			if not list or #list == 0 then
				return ui.div {}
			end
			local shown = {}
			for i = 1, math.min(6, #list) do
				table.insert(shown, list[i])
			end
			local more = if #list > 6 then `, +{#list - 6} more` else ""
			return ui.column { gap = 2, text(title, { color = L.faint }), text(table.concat(shown, ", ") .. more, { truncate = true }) }
		end

		local function menu(s: any): Node
			local link = s.link
			local items: { Node } = {}
			if link then
				table.insert(items, ui.column {
					id = "lab-file-where", px = 8, py = 6, gap = 2,
					text(link.name or Rules.basename(link.path), { weight = 600, truncate = true }),
					text(link.folder or "", { color = L.faint, truncate = true }),
					text(if s.state == "saved" then `Saved {time_ago(link.saved_at)}` else LABEL[s.state] or "", { color = if s.state == "error" or s.state == "conflict" then L.danger else L.faint }),
				})
			else
				table.insert(items, ui.column {
					id = "lab-file-where", px = 8, py = 6, gap = 2,
					text("Local copy", { weight = 600 }),
					text("Kept in Design Lab. Save as design file to work in a file.", { color = L.faint }),
				})
			end
			if s.state == "paused" and link and type(link.paused) == "table" then
				local p = link.paused
				table.insert(items, ui.column {
					id = "lab-file-paused", px = 8, py = 2, gap = 2,
					names(p.issues, if p.unavailable then "Not checked" else "Needs repair"),
					names(p.losses, "Lost since this file was opened"),
				})
				table.insert(items, row("Review and save…", nil, function()
					M.save(source)
				end, { disabled = s.busy ~= nil }))
			end
			table.insert(items, Kit.menu_sep(L))
			table.insert(items, row(if link then "Save" else "Save as design file…", M.KEYS.save, function()
				M.save(source)
			end, { disabled = s.busy ~= nil }))
			table.insert(items, row("Save as…", M.KEYS.save_as, function()
				M.save_as(source, false)
			end))
			table.insert(items, row("Save as with assets…", nil, function()
				M.save_as(source, true)
			end))
			table.insert(items, row("Save a copy…", nil, function()
				M.save_copy(source)
			end))
			table.insert(items, row("Duplicate design", nil, function()
				M.duplicate(source)
			end))
			if link then
				table.insert(items, row("Autosave", nil, function()
					M.set_autosave(source, not link.autosave)
				end, { checked = link.autosave == true }))
				table.insert(items, Kit.menu_sep(L))
				table.insert(items, row("Compare with file on disk", nil, function()
					M.compare(source)
				end))
				table.insert(items, row("Reload from disk", nil, function()
					if s.dirty then
						M.show(did, { kind = "reload" })
					else
						M.reload(source)
					end
				end))
				table.insert(items, row("Show in folder", nil, function()
					M.reveal(source)
				end))
				table.insert(items, row("Keep as local copy", nil, function()
					M.unlink(source)
				end))
			end
			if (s.recovery or 0) > 0 then
				table.insert(items, Kit.menu_sep(L))
				table.insert(items, row(`Recovery copies ({s.recovery})`, nil, function()
					M.show(did, { kind = "recover" })
				end))
			end
			table.insert(items, Kit.menu_sep(L))
			table.insert(items, row("Export design project (.zip)…", nil, function()
				require("./lab").save(source, (SavedNames.KEY .. "-project"))
			end))
			return ui.column { id = "lab-file-menu", w_full = true, table.unpack(items) }
		end

		local function card(id: string, title: string, children: { Node }): Node
			return ui.column { id = id, w_full = true, p = 8, gap = 8, text(title, { size = 13, weight = 600 }), table.unpack(children) }
		end

		local function body(): Node
			local s = st:get()
			local v = view_of(did)
			if not v then
				return menu(s)
			end
			if v.kind == "conflict" then
				return card("lab-file-conflict", "The file changed on disk", {
					text("Another app saved it after you opened it here. Your version is kept.", { color = L.faint }),
					actions({
						{ "Compare", function() M.compare(source) end, "secondary", "lab-file-compare" },
						{ "Keep mine", function() close(); M.save(source, { force = true }) end, "primary", "lab-file-overwrite" },
						{ "Load disk version", function() close(); M.reload(source) end, "secondary", "lab-file-reload" },
						{ "Save mine as…", function() close(); M.save_as(source, false) end, "ghost", "lab-file-saveas" },
					}),
				})
			elseif v.kind == "compare" then
				local r = v.result or {}
				return card("lab-file-diff", if r.same then "No differences" else "Differences from the file on disk", {
					if r.same then text("The file on disk matches this design.", { color = L.faint }) else text(r.summary or "", {}),
					names(r.changed, "Changed"),
					names(r.added, "Only on disk"),
					names(r.removed, "Only here"),
					names(r.pages and r.pages.added, "Pages only on disk"),
					names(r.pages and r.pages.removed, "Pages only here"),
					actions(if r.same then { { "Close", close, "secondary" } } else {
						{ "Keep mine", function() close(); M.save(source, { force = true }) end, "primary", "lab-file-overwrite" },
						{ "Load disk version", function() close(); M.reload(source) end, "secondary", "lab-file-reload" },
						{ "Close", close, "ghost" },
					}),
				})
			elseif v.kind == "reload" then
				return card("lab-file-reload-confirm", "Load the version on disk?", {
					text("Unsaved changes here are replaced. Undo brings them back.", { color = L.faint }),
					actions({
						{ "Load disk version", function() close(); M.reload(source) end, "primary", "lab-file-reload" },
						{ "Compare first", function() M.compare(source) end, "secondary" },
						{ "Cancel", close, "ghost" },
					}),
				})
			elseif v.kind == "diag" then
				local d = v.diagnostic or {}
				local list = {}
				for _, a in d.actions or {} do
					if a == "retry" then
						table.insert(list, { "Retry", function() close(); M.save(source) end, "primary", "lab-file-retry" })
					elseif a == "save_as" then
						table.insert(list, { "Save as…", function() close(); M.save_as(source, false) end, if #list == 0 then "primary" else "secondary", "lab-file-saveas" })
					elseif a == "unlink" then
						table.insert(list, { "Keep as local copy", function() close(); M.unlink(source) end, "secondary" })
					elseif a == "confirm" then
						table.insert(list, { "Choose location", function() close(); M.save(source) end, "primary" })
					end
				end
				table.insert(list, { "Close", close, "ghost" })
				return card("lab-file-diag", d.title or "Could not save", {
					text(d.detail or "", { color = L.faint }),
					if v.path then text(v.path, { color = L.faint, truncate = true }) else ui.div {},
					text("Your changes are kept in Design Lab and in a recovery copy.", { color = L.faint }),
					actions(list),
				})
			elseif v.kind == "deps" then
				local plan = v.prep.plan
				local check = v.prep.check or {}
				local can = plan ~= nil and native("write_companion") ~= nil
				local rows = {}
				if plan then
					table.insert(rows, names((function()
						local n = {}
						for _, r in plan.write do
							table.insert(n, r.name)
						end
						return n
					end)(), "Written beside the file"))
					table.insert(rows, names(plan.keep, "Already there, kept"))
					table.insert(rows, names(plan.missing, "Missing, references kept"))
					table.insert(rows, names(plan.refused, "Skipped, outside the project folders"))
					if not can then
						table.insert(rows, text("This Zeron build cannot write assets beside a file. Use Export design project (.zip).", { color = L.danger }))
					end
				end
				table.insert(rows, names(check.issues, "Needs repair, references kept"))
				table.insert(rows, names(check.losses, "Lost since this file was opened"))
				local buttons = {}
				if plan then
					table.insert(buttons, { if can then `Save with {#plan.write} assets` else "Save design file only", function() M.confirm_deps(source, v, can) end, "primary", "lab-file-deps-save" })
					table.insert(buttons, { "Save design file only", function() M.confirm_deps(source, v, false) end, "secondary" })
				else
					table.insert(buttons, { "Save anyway", function() M.confirm_deps(source, v, false) end, "primary", "lab-file-deps-save" })
				end
				table.insert(buttons, { "Cancel", close, "ghost" })
				table.insert(rows, 1, text(v.file.path, { color = L.faint, truncate = true }))
				table.insert(rows, actions(buttons))
				return card("lab-file-deps", if plan then "Save with assets" elseif v.mode == "save" then "Save with problems?" else "Save as design file with problems?", rows)
			elseif v.kind == "recover" then
				return M.recovery_view(L, Kit, Look, { did = did, close = close })
			end
			return menu(s)
		end

		local anchor = ui.button {
			id = "lab-file",
			label = "File",
			tooltip = Kit.tip(L, `File  {M.KEYS.save}`),
			tooltip_placement = { side = "bottom", align = "start", offset = 8 },
			h = 28, px = 6, gap = 6, rounded = 7, border = 0, items = "center",
			focus = { outline = 0 }, bg = "#00000000", hover = { bg = L.hover }, min_w = 0, shrink = 1,
			on_click = function()
				M.show(did, nil)
				open:set(not open:peek())
			end,
			ui.presence(function(): string
				local s = st:get()
				return `{s.state}|{s.busy or ""}`
			end, function(key: string): Node
				local state, b = string.match(key, "^([^|]*)|(.*)$")
				local icon = if b ~= "" then "loader" elseif state == "local" then "cloud" elseif state == "saved" then "link" elseif state == "unsaved" then SavedNames.SCRIPT_GLOBAL else "alert"
				local color = if state == "conflict" or state == "error" or state == "paused" then L.danger else L.faint
				return ui.div { color = color, Kit.icon(icon, 14) }
			end, { shrink = 0 }),
			ui.presence(function(): string
				local s = st:get()
				local name = if s.link then (s.link.name or Rules.basename(s.link.path)) else "Local copy"
				return `{name}|{s.state}`
			end, function(key: string): Node
				local name, state = string.match(key, "^(.*)|([^|]*)$")
				return ui.text { name or "", text_size = 12, weight = 500, color = if state == "conflict" or state == "error" then L.danger else L.fg, font = Look.UI, truncate = true, max_w = 160, min_w = 0 }
			end, { min_w = 0, shrink = 1 }),
		}
		return ui.popover {
			open = open,
			autofocus = false,
			focus_home = true,
			label = "File",
			placement = { side = "bottom", align = "start", offset = 8 },
			anchor = anchor,
			w = 300,
			p = 4,
			rounded = 10,
			bg = L.pop,
			border = 1,
			border_color = L.rim or L.border,
			shadow = L.pop_shadow,
			build = function(): Node
				return ui.presence(function(): string
					local v = view_of(did)
					local s = st:get()
					return `{if v then v.kind else "menu"}|{s.state}|{s.busy or ""}|{s.recovery or 0}|{s.link and s.link.autosave and "a" or ""}`
				end, function(): Node
					return body()
				end, { w_full = true })
			end,
		}
	end)
end

-- The composer's working folder: the chat's folder (where its agent works and
-- where Save As starts), else the workspace folder, else none.
function M.folder_chip(source: any, session: any, L: any, Look: any, Kit: any): Node
	return component(function(): Node
		local cwd = if type(session) == "table" and type(session.cwd) == "string" and session.cwd ~= "" then session.cwd else nil
		if cwd then
			M.cwd = cwd
		end
		local st = ui.computed(function(): any
			return (states():get() or {})[source.did]
		end)
		local function where(): (string?, string)
			if cwd then
				return cwd, "Chat folder"
			end
			local s = st:get()
			local ws = s and s.workspace
			if type(ws) == "table" and type(ws.path) == "string" then
				return ws.path, "Workspace folder"
			end
			return nil, "No folder"
		end
		return ui.presence(function(): string
			local path, kind = where()
			return `{kind}|{path or ""}`
		end, function(key: string): Node
			local kind, path = string.match(key, "^([^|]*)|(.*)$")
			local name = if path ~= "" then Rules.basename(path) else "No folder"
			return ui.button {
				id = "lab-composer-folder",
				border = 0, focus = { outline = 0 }, hover = { bg = L.field_active or L.hover },
				on_click = function()
					toast(if path ~= "" then path else "No working folder", if path ~= "" then kind else "Open a chat in a project folder", nil)
				end,
				label = if path ~= "" then `{kind} {path}` else "No working folder",
				tooltip = Kit.tip(L, if path ~= "" then path else "Open a chat in a project folder"),
				tooltip_placement = { side = "top", align = "center", offset = 8 },
				h = 30, px = 8, gap = 5, rounded = 8, items = "center", shrink = 1, min_w = 0, max_w = 180,
				bg = L.field,
				ui.div { color = L.faint, shrink = 0, Kit.icon("folder", 14) },
				ui.text { name, text_size = 12, color = if path ~= "" then L.fg else L.faint, font = Look.UI, truncate = true, min_w = 0 },
			}
		end, { shrink = 1, min_w = 0 })
	end)
end

-- ── recovery: one design's copies, or every design with unsaved work ────

function M.recovery_view(L: any, Kit: any, Look: any, o: { did: string?, close: (() -> ())?, open_design: ((string, string?) -> ())? }): Node
	return component(function(): Node
		local items = ui.use_state(nil :: any)
		local function load()
			call("file_recovery", { action = "list", did = o.did }, function(res)
				local out = {}
				for _, it in res.items or {} do
					if not o.did or it.did == o.did then
						table.insert(out, it)
					end
				end
				items:set(out)
			end, function()
				items:set({})
			end)
		end
		load()
		local function text(s: string, c: any?, w: number?): Node
			return ui.text { s, text_size = 12, weight = w, color = c or L.fg, font = Look.UI, truncate = true, min_w = 0, w_full = true }
		end
		return ui.presence(function(): string
			local list = items:get()
			if list == nil then
				return "loading"
			end
			local parts = {}
			for _, it in list do
				table.insert(parts, `{it.did}:{#it.snapshots}:{tostring(it.unsaved)}`)
			end
			return table.concat(parts, ",")
		end, function(key: string): Node
			local list = items:peek()
			if key == "loading" or list == nil then
				return ui.div { h = 40 }
			end
			if #list == 0 then
				return ui.column { id = "lab-file-recover", p = 8, gap = 6, text("Nothing to recover", L.faint), if o.close then Kit.button(L, { label = "Close", kind = "ghost", on_click = o.close }) else ui.div {} }
			end
			local rows: { Node } = {}
			for _, it in list do
				local head = ui.row {
					gap = 6, items = "center", w_full = true,
					ui.column { grow = 1, min_w = 0, gap = 1,
						text(it.name or it.did, nil, 600),
						text(if it.file then (if it.unsaved then `Unsaved changes to {it.file.name}` else it.file.name) else "Not saved to a file", L.faint),
					},
					if o.open_design then Kit.button(L, { label = "Open", kind = "ghost", on_click = function() o.open_design(it.did, it.name) end }) else ui.div {},
				}
				table.insert(rows, head)
				for _, snap in it.snapshots do
					table.insert(rows, ui.row {
						gap = 6, items = "center", w_full = true, pl = 8,
						ui.column { grow = 1, min_w = 0, gap = 1,
							text(`{if snap.state == "failed" then "Failed write" elseif snap.state == "pending" then "Unfinished write" elseif snap.state == "held" then "Not written, autosave paused" else "Before " .. tostring(snap.reason)} {time_ago(snap.at)}`, if snap.state == "failed" then L.danger else L.fg),
							if snap.error then text(snap.error, L.faint) else ui.div {},
						},
						Kit.button(L, { label = "Restore", kind = "secondary", on_click = function()
							call("file_recovery", { action = "restore", did = it.did, id = snap.id }, function(res)
								toast(if res.created then `Recovered as {res.name}` else "Restored the recovery copy", if res.created then nil else "Undo returns to the version before it", nil)
								if res.created and o.open_design then
									o.open_design(res.did, res.name)
								end
								load()
							end)
						end }),
						Kit.icon_btn(L, { icon = "trash", label = "Discard recovery copy", on_click = function()
							call("file_recovery", { action = "discard", did = it.did, id = snap.id }, function()
								load()
							end)
						end }),
					})
				end
			end
			if o.close then
				table.insert(rows, Kit.button(L, { label = "Close", kind = "ghost", on_click = o.close }))
			end
			return ui.column { id = "lab-file-recover", p = 8, gap = 8, w_full = true, table.unpack(rows) }
		end, { w_full = true })
	end)
end

-- ── Home: recent files, recovery and the workspace folder ───────────────

-- A drop target around `child`: designs open, images fill or join the board,
-- fonts load; anything else is refused with a note. The scrim names what a
-- drop does here.
function M.drop_zone(where: string, panel: any, source: any?, child: Node, edit: any?): Node
	return component(function(): Node
		local over = ui.use_state(false)
		local label = if where == "home" then "Drop design file, design files or fonts to open" else "Drop to open designs, add images or load fonts"
		local scrim = nil
		local okd, DropOverlay = pcall(function() return require("@ds/drop_overlay") end)
		if okd and type(DropOverlay) == "function" then
			scrim = DropOverlay { shown = function(): boolean
				return over:get()
			end, id = `lab-drop-{where}`, label = label }
		end
		return ui.div {
			id = `lab-drop-zone-{where}`,
			w_full = true, h_full = true, relative = true,
			on_file_hover = function(on: boolean)
				over:set(on == true)
			end,
			on_file_drop = function(files: any)
				over:set(false)
				M.drop(files, where, panel, source, edit)
			end,
			child,
			scrim or ui.div {},
		}
	end)
end

-- One "Recent" button beside Open on Home: recent files, unsaved work to
-- recover and the workspace folder, as Zeron's own menu. `ds` carries the
-- gallery's design-system modules (Button, Icon, ContextMenu).
function M.home_button(ctx: any, panel: any, ds: any): Node
	return component(function(): Node
		local open = ui.use_state(false)
		local data: any = { files = {}, folders = {}, recovery = {}, projects = {} }
		local function load(after: (() -> ())?)
			call("file_recents", { action = "list" }, function(r)
				data.files, data.folders = r.files or {}, r.folders or {}
				call("file_workspace", { action = "get" }, function(w)
					data.workspace, data.projects = w.workspace, w.projects or {}
					call("file_recovery", { action = "list" }, function(rec)
						data.recovery = rec.items or {}
						if after then
							after()
						end
					end, function()
						if after then
							after()
						end
					end)
				end, function()
					if after then
						after()
					end
				end)
			end, function()
				if after then
					after()
				end
			end)
		end
		load()
		local function open_design(did: string, name: string?)
			if ctx.open then
				ctx.open(did, name, panel)
			elseif panel and panel.open_tab then
				panel.open_tab { kind = "design-lab.design", title = name or "Design", icon = "palette", data = { key = did, did = did } }
			end
		end
		M.home_open_design = open_design
		local function entries(): { any }
			local out: { any } = {}
			if #data.recovery > 0 then
				table.insert(out, { heading = "Recover unsaved work" })
				for _, it in data.recovery do
					table.insert(out, {
						label = it.name or it.did, icon = "history",
						shortcut = if it.unsaved then "Unsaved" else `{#it.snapshots} copies`,
						on_select = function()
							open_design(it.did, it.name)
						end,
					})
				end
				table.insert(out, { separator = true })
			end
			table.insert(out, { heading = "Recent files" })
			if #data.files == 0 then
				table.insert(out, { label = "No recent files", disabled = true })
			end
			for i = 1, math.min(10, #data.files) do
				local f = data.files[i]
				local folder = Rules.dirname(f.path) or ""
				table.insert(out, {
					label = `{f.name or Rules.basename(f.path)}  {Rules.basename(folder)}`, icon = if f.did then "link" else "folder",
					on_select = function()
						M.open_recent(panel, f, open_design)
					end,
				})
			end
			if #data.files > 0 then
				local remove = {}
				for i = 1, math.min(10, #data.files) do
					local f = data.files[i]
					table.insert(remove, { label = f.name or Rules.basename(f.path), on_select = function()
						call("file_recents", { action = "remove", path = f.path }, function() load() end)
					end })
				end
				table.insert(out, { label = "Remove from recent", icon = "x", submenu = remove })
				table.insert(out, { label = "Clear recent files", icon = "trash", confirm = "Clear recent files?", on_select = function()
					call("file_recents", { action = "clear" }, function() load() end)
				end })
			end
			table.insert(out, { separator = true })
			local ws = data.workspace
			local current = if ws and ws.path then ws.path else nil
			table.insert(out, { heading = if current then `Workspace folder  {Rules.basename(current)}` elseif ws and ws.none then "Workspace folder  None" else "Workspace folder" })
			local seen, choices = {}, {}
			for _, list in { data.projects, data.folders } do
				for _, p in list do
					if not seen[p] then
						seen[p] = true
						table.insert(choices, p)
					end
				end
			end
			local pick = {}
			for i = 1, math.min(8, #choices) do
				local p = choices[i]
				table.insert(pick, {
					label = p, checked = function(): boolean
						return p == current
					end,
					on_select = function()
						call("file_workspace", { action = "set", path = p }, function()
							M.last_folder = p
							load()
						end)
					end,
				})
			end
			table.insert(pick, { separator = true })
			table.insert(pick, { label = "No folder", checked = function(): boolean
				return ws ~= nil and ws.none == true
			end, on_select = function()
				call("file_workspace", { action = "clear" }, function() load() end)
			end })
			table.insert(out, { label = "Choose workspace folder", icon = "folder", submenu = pick })
			return out
		end
		return ds.ContextMenu {
			open = open,
			label = "Recent files",
			items = function(): { any }?
				return entries()
			end,
			ds.Button {
				id = "dp-gallery-files",
				tone = "ghost",
				size = "sm",
				label = "Recent files, recovery and workspace folder",
				on_click = function()
					load(function()
						open:set(true)
					end)
				end,
				ds.Icon { name = "history", size = 14 },
				ui.text { "Recent" },
			},
		}
	end)
end

return M
