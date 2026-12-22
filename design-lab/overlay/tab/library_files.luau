--!nonstrict
-- Lane 14: the window's side of followed library files (Pen parity 094).
-- While a Design is open, each library it links that follows a file is
-- checked every WATCH_MS: when the file's size or time moved, its text goes
-- to the service (library_file_changed), which stores a new revision and
-- applies it here unless the library is pinned, not watched, or brings
-- variable conflicts. A file that is gone, went back to an older revision,
-- or now holds another library is shown on the library's row instead.
--
-- The host lets a window read only files the person picked in this run
-- (lane 03's grants, tab/file_session.luau, else the ones picked here).
-- After a restart a followed file needs one Reconnect: the picker opens at
-- its folder. Nothing here writes to disk.
--
--   LibFiles.watch(source) -> stop     LibFiles.reconnect(source, lib)
--   LibFiles.grant(file)               LibFiles.local_state(did, lid)
local Files = require("../engine/library_files")

local M = {}

-- (the window's `ui`; headless tests hand in their own with M.use)
local ui_ref: any = nil
local function U(): any
	if not ui_ref then
		ui_ref = require("./pointer").ui
	end
	return ui_ref
end
function M.use(u: any, toaster: any?)
	ui_ref = u
	M.toaster = toaster
end

M.WATCH_MS = 2500
-- Without ui.file_info: read the file itself at most this often.
M.READ_MS = 8000

M.title_of = Files.title_of

-- Files picked here this run (lane 03's grants are used too when present).
M.grants = {} :: { [string]: any }

-- Lane 03's tab/file_session (grants, claims) when the build has it;
-- tests set M.fs (false = none).
M.fs = nil :: any
local function session(): any
	if M.fs ~= nil then
		return M.fs or nil
	end
	local ok, fs = pcall(function()
		return require("./file_session")
	end)
	return if ok and type(fs) == "table" then fs else nil
end

local function native(name: string): any
	local ok, f = pcall(function()
		return U()[name]
	end)
	return if ok and type(f) == "function" then f else nil
end

function M.grant(file: any)
	if type(file) ~= "table" or type(file.path) ~= "string" then
		return
	end
	M.grants[file.path] = file
	local fs = session()
	if fs and fs.grant then
		pcall(fs.grant, file)
	end
end

function M.file_of(path: string?): any
	if type(path) ~= "string" then
		return nil
	end
	local fs = session()
	local g = fs and type(fs.grants) == "table" and fs.grants[path]
	return g or M.grants[path]
end

-- { exists, size, modified } of a picked file, or nil when the host can't say.
function M.info_of(file: any, done: (any?) -> ())
	local f = native("file_info")
	if not f then
		done(nil)
		return
	end
	local ok, p = pcall(f, file)
	if not ok or p == nil then
		done(nil)
		return
	end
	p:after(function(i)
		done(if type(i) == "table" then i else nil)
	end, function()
		done(nil)
	end)
end

local function read(file: any, ok: (string) -> (), failed: (any) -> ())
	local f = native("read_file")
	if not f then
		failed("reading files isn't available here")
		return
	end
	local good, p = pcall(f, file)
	if not good or p == nil then
		failed(p)
		return
	end
	p:after(function(text)
		if type(text) == "string" then
			ok(text)
		else
			failed("the file couldn't be read")
		end
	end, failed)
end

local function toast(title: string, body: string?, tone: string?)
	if M.toaster then
		pcall(M.toaster, title, body, tone)
		return
	end
	local ok, Toast = pcall(function()
		return require("./toast")
	end)
	if ok and Toast and Toast.show then
		pcall(Toast.show, { title = title, body = body, tone = tone :: any })
	end
end
M.toast = toast

-- ── what the window knows per library: plain data, by did then lid ──────
-- { access = true } a followed file not picked in this run

local store = nil
local function states(): any
	if not store then
		store = U().state("p14.library_files", {} :: { [string]: any })
	end
	return store
end

local function set_local(did: string, lid: string, v: any?)
	local all = table.clone(states():peek() or {})
	local mine = table.clone(all[did] or {})
	local old = mine[lid]
	if (old == nil and v == nil) or (old ~= nil and v ~= nil and old.access == v.access) then
		return
	end
	mine[lid] = v
	all[did] = mine
	states():set(all)
end

function M.local_state(did: string, lid: string): any
	local mine = (states():get() or {})[did]
	return mine and mine[lid]
end

-- What a reply means to the person (one toast per change on disk).
function M.say(r: any, name: string?)
	if type(r) ~= "table" then
		return
	end
	local lib = r.name or name or "Library"
	if r.result == "error" then
		toast(`Couldn't read the {lib} file`, r.message, "danger")
	elseif r.result == "other" then
		toast(`The {lib} file now holds {r.name or "another library"}`, "Updates from it are paused", "danger")
	elseif r.result == "stale" then
		toast(`The {lib} file went back to revision {r.rev}`, "Your design keeps its revision", nil)
	elseif r.plan == "apply" then
		toast(`Updated {lib} from its file`, if r.rev then `Revision {r.rev}` else nil, "success")
	elseif r.plan == "review" then
		toast(`{lib} changed on disk`, "Review the update to choose how variables merge", nil)
	elseif r.plan == "pinned" and (r.result == "new" or r.result == "known") then
		toast(`{lib} changed on disk`, `Pinned designs stay on their revision`, nil)
	end
end

-- ── the watch ───────────────────────────────────────────────────────────

-- One check of one followed file. `call(name, args, ok, failed)` is the
-- service; `row` the file as last read.
-- `done(asked)`: asked = the service was told something (rows to reload).
-- `alive()`: false once the window closed; a read still under way then
-- tells the service nothing.
function M.check(did: string, row: any, call: any, done: ((boolean?) -> ())?, now: number?, alive: (() -> boolean)?)
	local function finish(asked: boolean?)
		if done then
			done(asked)
		end
	end
	local function closed(): boolean
		return alive ~= nil and not alive()
	end
	local file = M.file_of(row.path)
	if not file then
		set_local(did, row.lid, { access = true })
		finish()
		return
	end
	set_local(did, row.lid, nil)
	local function send(text: string, info: any?)
		if closed() then
			finish()
			return
		end
		call("library_file_changed", {
			lid = row.lid, text = text,
			size = if info and info.size then info.size else #text,
			modified = if info then info.modified else nil,
		}, function(r)
			M.say(r, row.name)
			finish(true)
		end, function()
			finish(true)
		end)
	end
	-- (the host's reason is not kept: it may name the path)
	local function gone(_why: any)
		if row.state == "missing" or closed() then
			finish()
			return
		end
		call("library_file_missing", { lid = row.lid }, function(r)
			if type(r) == "table" and r.changed then
				toast(`The {Files.title_of(row.name)} file is missing`, "Designs keep the revision they have", "danger")
			end
			finish(true)
		end, function()
			finish(true)
		end)
	end
	M.info_of(file, function(info)
		if closed() then
			finish()
			return
		end
		if info then
			if info.exists == false then
				gone(nil)
			elseif Files.stat_changed(row, info) then
				read(file, function(text)
					send(text, info)
				end, gone)
			else
				finish()
			end
			return
		end
		-- no stat from the host: the text itself, now and then
		local t = now or U().now()
		if row.read_at and t - row.read_at < M.READ_MS then
			finish()
			return
		end
		row.read_at = t
		read(file, function(text)
			send(text, nil)
		end, gone)
	end)
end

-- Follows the files of the libraries `source`'s Design links until the
-- returned function runs (source.dispose). The source is then marked
-- closed, so its tab gets no more navigation (library_nav.luau).
function M.watch(source: any): () -> ()
	local did = source.lib_did or source.did
	if type(did) ~= "string" or not source.lib_call then
		return function()
			source.lib_closed = true
		end
	end
	M.claim()
	local alive = true
	local rows: { any } = {}
	local busy: { [string]: boolean } = {}
	local read_at: { [string]: number } = {}
	local function call(name: string, args: any, ok: (any) -> (), failed: (any) -> ())
		source.lib_call(name, args, ok, failed)
	end
	local loading = false
	local function load()
		if loading or not alive then
			return
		end
		loading = true
		call("library_files", {}, function(r)
			loading = false
			rows = if type(r) == "table" and type(r.files) == "table" then r.files else {}
			local keep = {}
			for _, row in rows do
				keep[row.lid] = true
			end
			local mine = (states():peek() or {})[did] or {}
			for lid in mine do
				if not keep[lid] then
					set_local(did, lid, nil)
				end
			end
		end, function()
			loading = false
		end)
	end
	local function tick()
		if not alive then
			return
		end
		for _, row in rows do
			if not busy[row.lid] then
				busy[row.lid] = true
				local r = table.clone(row)
				r.read_at = read_at[row.lid]
				M.check(did, r, call, function(asked)
					busy[row.lid] = nil
					read_at[row.lid] = r.read_at
					if asked then
						load()
					end
				end, nil, function(): boolean
					return alive
				end)
			end
		end
		U().after(M.WATCH_MS, tick)
	end
	load()
	-- (service_source calls this on library events and on this Design's
	-- changes, which may link or remove a library)
	local soon = false
	source.lib_files_load = function()
		if soon or not alive then
			return
		end
		soon = true
		U().after(200, function()
			soon = false
			load()
		end)
	end
	U().after(M.WATCH_MS, tick)
	return function()
		alive = false
		source.lib_files_load = nil
		source.lib_closed = true
	end
end

-- ── reconnect / locate: the person picks the file again ─────────────────

local function dirname(path: string?): string?
	if type(path) ~= "string" then
		return nil
	end
	return string.match(path, "^(.*)[/\\][^/\\]*$")
end

-- After a restart (no grant) or when the file moved or disappeared.
function M.reconnect(source: any, lib: any)
	local open = native("open_files")
	if not open then
		toast("Picking files isn't available here", nil, "danger")
		return
	end
	local path = lib.file and lib.file.path
	open({ title = `Reconnect {lib.name}`, directory = dirname(path) }):after(function(files)
		local f = files and files[1]
		if not f then
			return
		end
		M.grant(f)
		M.info_of(f, function(info)
			read(f, function(text)
				source.lib_call("library_file_changed", {
					lid = lib.lid, text = text, path = f.path, name = f.name,
					size = if info and info.size then info.size else #text,
					modified = if info then info.modified else nil,
				}, function(r)
					if type(r) == "table" and r.result == "other" then
						toast(`That file holds {r.name or "another library"}`, `Pick the {lib.name} file`, "danger")
						return
					end
					if type(r) == "table" and r.result == "error" then
						toast("Not a library file", r.message, "danger")
						return
					end
					set_local(source.lib_did or source.did, lib.lid, nil)
					if type(r) == "table" and (r.plan == "apply" or r.plan == "review" or r.result == "stale") then
						M.say(r, lib.name)
					else
						toast(`Reconnected {lib.name}`, nil, "success")
					end
				end, function(e)
					toast("Couldn't reconnect the file", tostring(e), "danger")
				end)
			end, function(e)
				toast("Couldn't read the file", tostring(e), "danger")
			end)
		end)
	end, function(e)
		toast("Couldn't open the file picker", tostring(e), "danger")
	end)
end

-- Stop following: the library keeps its stored revisions.
function M.unfollow(source: any, lib: any)
	source.lib_call("library_file_unlink", { lid = lib.lid }, function()
		set_local(source.lib_did or source.did, lib.lid, nil)
		toast(`{lib.name} no longer follows its file`)
	end, function(e)
		toast("Couldn't stop following the file", tostring(e), "danger")
	end)
end

-- Exported library files (.zlib.json) dropped or opened anywhere go to the
-- Libraries tab, followed (lane 03's claims, e222d2e97).
local claimed = false
function M.claim()
	if claimed then
		return
	end
	local fs = session()
	if not fs or type(fs.claim) ~= "function" then
		return
	end
	claimed = true
	pcall(fs.claim, "14-libraries", function(name: string): boolean
		return string.find(string.lower(tostring(name)), "%.zlib%.json$") ~= nil
	end, function(file: any, info: any)
		local Libraries = require("./libraries")
		Libraries.import_picked(if type(info) == "table" then info.source else nil, file, nil)
	end)
end

return M
