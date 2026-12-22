--!nonstrict
local SavedNames = require("./saved_names")
-- Files (lane 03, reports/03-contract.md): a design linked to a design file on disk.
-- The window owns every path and every read or write (the service never opens a
-- file). The service keeps what the window needs to decide: the link and the
-- fingerprint of the bytes last synced, recent files, recovery snapshots taken
-- before each write, and the workspace folder. Everything lives in `kv`, so it
-- survives a crash the same way the design itself does.
local Rules = require("./file_rules")

local M = {}

-- Replaced by tests.
M.deps = nil

local function deps()
	if M.deps then
		return M.deps
	end
	local d = {
		Designs = require("./designs"),
		Files = require("./files"),
		Images = require("./images"),
		Library = require("./library"),
	}
	M.deps = d
	return d
end

-- (lane 09) the font store: `deps().TypeFonts` when a test sets it (false = none), else the
-- module, but only once lane 09's extension has initialized it (`init` sets its `hash`). A plugin
-- that carries engine/type_fonts without lane 09 installed has no font store, so files work as
-- they did without lane 09 instead of failing inside it.
local function type_fonts(): (boolean, any)
	local D = deps()
	local ok, TF
	if D.TypeFonts ~= nil then
		ok, TF = D.TypeFonts ~= false, D.TypeFonts
	else
		ok, TF = pcall(function() return require("./type_fonts") end)
	end
	if not ok or type(TF) ~= "table" or type(TF.hash) ~= "function" then
		return false, nil
	end
	return true, TF
end

-- The font styles a `fonts` list names, in either shape. version 2.0.2 writes one flat entry per face
-- ({ name, url, style?, weight = n | { lo, hi }?, axes? }); the Lab keeps, and earlier Lab builds
-- wrote, entries grouped by family ({ name, styles = { { url, weight, italic, axes, bundle? } } }).
-- As lane 09's from_design_file_fonts reads them: an entry needs a name, a string `url` makes it a flat
-- face (any `styles` beside it is ignored), else its `styles` are the faces. Each result is the
-- table holding the face's url (the entry itself when flat), so a rewrite changes it in place.
-- Every slot is visited as lane 09 visits it (holes left by a JSON null do not end the list; only
-- integer keys are entries or styles), and the scan is bounded: at most 4096 entry slots and 4096
-- style slots in all, malformed ones included. Second: false when the bound cut the list short,
-- so what was read is not the whole document's font permission and must not be used as such.
-- Third, when cut: which bound stopped it, "entries" or "styles" (FONT_CUT says it in words).
-- Either can be hit with no face at all (empty families, malformed slots), so the words say
-- only that the rest was not read, never that the list names more faces.
local MAX_FONT_FACES = 4096
local function slots(t: any, budget: number, f: (any) -> ()): (number, boolean)
	local n = 0
	for k, v in t do
		if type(k) == "number" and k >= 1 and k % 1 == 0 then
			n += 1
			if n > budget then
				return n - 1, false
			end
			f(v)
		end
	end
	return n, true
end
local FONT_CUT = {
	entries = `its font list goes on past {MAX_FONT_FACES} entries and only the first {MAX_FONT_FACES} were read (the rest may hold no font face at all)`,
	styles = `its font families have more than {MAX_FONT_FACES} style slots between them and only the first {MAX_FONT_FACES} were read (the rest may hold no font face at all)`,
}
local function font_styles(list: any): ({ any }, boolean, string?)
	local out = {}
	if type(list) ~= "table" then
		return out, true, nil
	end
	local style_budget = MAX_FONT_FACES
	local whole = true
	local _, entries_whole = slots(list, MAX_FONT_FACES, function(fam)
		if not whole or type(fam) ~= "table" or type(fam.name) ~= "string" then
			return
		end
		if type(fam.url) == "string" then
			table.insert(out, fam)
		elseif type(fam.styles) == "table" then
			local used, styles_whole = slots(fam.styles, style_budget, function(st)
				if type(st) == "table" and type(st.url) == "string" then
					table.insert(out, st)
				end
			end)
			style_budget -= used
			whole = whole and styles_whole
		end
	end)
	local why = if not whole then "styles" elseif not entries_whole then "entries" else nil
	return out, whole and entries_whole, why
end
-- Entries of a list of tables with a url (the document's typeFontOptOut), bounded the same way.
local function url_entries(list: any): ({ any }, boolean)
	local out = {}
	if type(list) ~= "table" then
		return out, true
	end
	local _, whole = slots(list, MAX_FONT_FACES, function(e)
		if type(e) == "table" and type(e.url) == "string" then
			table.insert(out, e)
		end
	end)
	return out, whole
end

local function now(): number
	return os.time()
end

local LINK = "file:link:"
local RECOVERY = "file:recovery:"
local RECENTS = "file:recents"
local WORKSPACE = "file:workspace"

local function kv_get(k)
	local v = deps().Designs.kv_get(k)
	return v
end
local function kv_set(k, v)
	deps().Designs.kv_set(k, v)
end

function M.link(did: string): any?
	local l = kv_get(LINK .. did)
	return if type(l) == "table" and type(l.path) == "string" then l else nil
end

local function set_link(did: string, l: any?)
	kv_set(LINK .. did, l or false)
end

local function fingerprint(z, text: string): string
	local yield = if z and z.sleep then function() z.sleep(0):await() end else nil
	return deps().Images.key(text, yield)
end

-- ── recovery snapshots ──────────────────────────────────────────────────
-- { id, at, version, reason, state = "pending"|"saved"|"failed"|"local", text (.zdesign), path?, error? }
-- Newest first. A pending snapshot is one whose write never reported back:
-- after a crash it is the copy to recover.

local function snapshots(did: string): { any }
	local s = kv_get(RECOVERY .. did)
	return if type(s) == "table" then s else {}
end

local function prune(list: { any }): { any }
	-- Newest first: every failed, pending, held or local one up to the cap, always leaving room
	-- for the newest saved one (the last good file); only the newest held one (later edits supersede it).
	local good = nil
	for _, s in list do
		if s.state == "saved" then
			good = s
			break
		end
	end
	local out, held_one = {}, false
	local room = Rules.SNAPSHOTS_MAX - (if good then 1 else 0)
	for _, s in list do
		if s.state ~= "saved" and #out < room then
			if s.state ~= "held" or not held_one then
				held_one = held_one or s.state == "held"
				table.insert(out, s)
			end
		elseif s == good then
			table.insert(out, s)
		end
	end
	return out
end

function M.snapshot(did: string, reason: string, state: string?, path: string?): any
	local D = deps()
	local d = D.Designs.get(did)
	local text = D.Files.write(d.doc)
	if #text > Rules.SNAPSHOT_BYTES then
		return { id = nil, skipped = true }
	end
	local list = snapshots(did)
	local taken = {}
	for _, s in list do
		taken[s.id or ""] = true
	end
	local id
	repeat
		id = string.format("r%d-%d-%06x", now(), d.version, math.random(0, 0xffffff))
	until not taken[id]
	table.insert(list, 1, { id = id, at = now(), version = d.version, reason = reason, state = state or "pending", text = text, path = path, name = d.name })
	kv_set(RECOVERY .. did, prune(list))
	return { id = id }
end

local function mark(did: string, id: string?, state: string, err: string?)
	if not id then
		return
	end
	local list = snapshots(did)
	local version = nil
	for _, s in list do
		if s.id == id then
			s.state = state
			s.error = err
			version = s.version
		end
	end
	if state == "saved" and version then
		-- older unfinished or failed writes hold nothing the file now lacks
		for _, s in list do
			if s.state ~= "saved" and s.state ~= "local" and (s.version or 0) <= version then
				s.state = "saved"
				s.error = nil
			end
		end
	end
	kv_set(RECOVERY .. did, prune(list))
end

-- Snapshots that hold work the file on disk may not have.
-- `with_local`: also the copies taken before a reload or restore (undo
-- covers those; they are listed for one design, never as unsaved work).
local function open_snapshots(did: string, with_local: boolean?): { any }
	local out = {}
	for _, s in snapshots(did) do
		if s.state ~= "saved" and (with_local or s.state ~= "local") then
			table.insert(out, s)
		end
	end
	return out
end

-- ── recents ─────────────────────────────────────────────────────────────

local function recents(): { any }
	local r = kv_get(RECENTS)
	return if type(r) == "table" then r else {}
end

local function touch_recent(path: string, name: string?, did: string?)
	kv_set(RECENTS, Rules.recent_touch(recents(), { path = path, name = name or Rules.basename(path), did = did, at = now(), kind = Rules.kind_of(path) }))
end

-- ── status ──────────────────────────────────────────────────────────────

local function public(link: any?): any?
	if not link then
		return nil
	end
	return {
		path = link.path, name = link.name, folder = Rules.dirname(link.path), autosave = link.autosave == true,
		synced = link.synced, size = link.size, modified = link.modified, saved_at = link.saved_at,
		conflict = link.conflict, error = link.error, diagnostic = link.diagnostic, hash = link.hash,
		paused = link.paused,
	}
end

function M.status(did: string): any
	local D = deps()
	local d = D.Designs.get(did)
	local link = M.link(did)
	local ws = kv_get(WORKSPACE)
	return {
		did = did, name = d.name, version = d.version, link = public(link),
		state = Rules.state(link, d.version), dirty = link ~= nil and link.synced ~= d.version,
		recovery = #open_snapshots(did), workspace = if type(ws) == "table" then ws else nil,
	}
end

-- ── the service calls ───────────────────────────────────────────────────

local function str(v: any, what: string, max: number?): string
	if type(v) ~= "string" or v == "" or #v > (max or 4096) then
		error("bad_params: " .. what, 0)
	end
	return v
end

local function num(v: any): number?
	return if type(v) == "number" and v == v then v else nil
end

function M.install(env)
	local z, serve, emit, held, tell_changed = env.zeron, env.serve, env.emit, env.held, env.tell_changed
	local D = deps()
	local function changed(did)
		pcall(emit, "file_status", { did = did })
	end

	serve("file_status", function(args)
		held(str(args.did, "needs a did", 64))
		return M.status(args.did)
	end, true)

	-- After an open or a Save As: this design is now that file.
	serve("file_link", function(args)
		local did = str(args.did, "needs a did", 64)
		local d = held(did)
		local path = str(args.path, "needs the file's path")
		local old = M.link(did)
		local l = {
			path = path, name = if type(args.name) == "string" then args.name else Rules.basename(path),
			synced = if num(args.version) then args.version else d.version,
			size = num(args.size), modified = num(args.modified), linked_at = now(), saved_at = now(),
			autosave = if args.autosave ~= nil then args.autosave == true else (old ~= nil and old.path == path and old.autosave == true),
			hash = if type(args.text) == "string" then fingerprint(z, args.text) elseif old and old.path == path then old.hash else nil,
		}
		set_link(did, l)
		touch_recent(path, l.name, did)
		changed(did)
		return M.status(did)
	end)

	serve("file_unlink", function(args)
		local did = str(args.did, "needs a did", 64)
		held(did)
		set_link(did, nil)
		changed(did)
		return M.status(did)
	end)

	serve("file_autosave", function(args)
		local did = str(args.did, "needs a did", 64)
		held(did) -- a deleted design's link is a stale handle
		local l = M.link(did)
		if not l then
			error("nothing: link this design to a design file file first", 0)
		end
		l.autosave = args.on == true
		set_link(did, l)
		changed(did)
		return M.status(did)
	end)

	-- The bytes to write, after a recovery snapshot of what is being saved.
	serve("file_prepare", function(args)
		local did = str(args.did, "needs a did", 64)
		local d = held(did)
		local format = if args.assets == true then (SavedNames.KEY .. "-project") else SavedNames.KEY
		-- (lane 26) engine/design_file_check: quick() skips only the visual comparison (autosave cadence);
		-- allows(check) is its own overwrite rule, applied on top of ours
		local okc, DesignFileCheck = pcall(function() return require("./design_file_check") end)
		if not (okc and type(DesignFileCheck) == "table") then
			DesignFileCheck = nil
		end
		local result
		if args.reason == "autosave" and DesignFileCheck and type(DesignFileCheck.quick) == "function" then
			result = DesignFileCheck.quick(function() return D.Library.export(d, format) end)
		else
			result = D.Library.export(d, format)
		end
		if type(result) ~= "table" or type(result.text) ~= "string" then
			error("bad_params: this design cannot be written as a design file", 0)
		end
		-- (lane 26) dependency and loss check carried by the export; none at all counts as blocking
		local check = Rules.check_gate(result.check)
		if not check and DesignFileCheck and type(DesignFileCheck.allows) == "function" then
			local oka, allowed = pcall(DesignFileCheck.allows, result.check)
			if not (oka and allowed == true) then
				check = { blocking = 1, issues = { "Export check refused this write" }, losses = {}, key = "refused" }
			end
		end
		if args.reason == "autosave" and check then
			-- Autosave never replaces the file while anything blocks: one held copy of this work,
			-- no bytes handed back, the link marked paused until a confirmed save or a clean check.
			local snap = M.snapshot(did, "autosave paused", "held", if type(args.path) == "string" then args.path else nil)
			local l = M.link(did)
			if l then
				local issues = table.move(check.issues, 1, math.min(#check.issues, 6), 1, {})
				local losses = table.move(check.losses, 1, math.min(#check.losses, 6), 1, {})
				l.paused = { version = d.version, key = check.key, at = now(), unavailable = check.unavailable == true, blocking = check.blocking, issues = issues, losses = losses }
				set_link(did, l)
				changed(did)
			end
			return { paused = l and l.paused or true, version = d.version, snapshot = snap.id, check = check }
		end
		local snap = M.snapshot(did, if type(args.reason) == "string" then args.reason else "save", "pending", if type(args.path) == "string" then args.path else nil)
		local out = { text = result.text, name = result.name or d.name, version = d.version, warnings = result.warnings or {}, snapshot = snap.id, snapshot_skipped = snap.skipped }
		out.hash = fingerprint(z, result.text)
		out.check = check
		if args.assets == true then
			local missing = {}
			for _, w in result.warnings or {} do
				if string.find(tostring(w), "unavailable") then
					table.insert(missing, tostring(w))
				end
			end
			-- (lane 09) document fonts beside the copy, urls rewritten in the copy only
			local fonts_ok, TypeFonts = type_fonts()
			-- What the design links now: lane 09's bundle and the picture links. These win over
			-- lane 26's export for the same file name, which can be cached from before a reload
			-- brought new companion bytes under the same urls.
			local okb, bundle, skipped = false, nil, nil
			if fonts_ok and type(TypeFonts) == "table" and type(TypeFonts.bundle) == "function" then
				okb, bundle, skipped = pcall(TypeFonts.bundle, did, d.doc)
			end
			local live_font = {}
			for _, f in (okb and type(bundle) == "table") and bundle or {} do
				if type(f) == "table" and type(f.path) == "string" and type(f.base64) == "string" and f.base64 ~= "" then
					live_font[f.path] = f.base64
				end
			end
			local okl, live_img = pcall(D.Images.links, did)
			live_img = if okl and type(live_img) == "table" then live_img else {}
			-- (lanes 09, 26) a font file leaves the Lab only with the document's current permission.
			-- With lane 09's store installed, its bundle is the only answer (a refusal or an error is
			-- final). Without it, bytes travel only when a document style still asks for that file,
			-- does not opt out, and the file's own OS/2 fsType allows an editable copy. Anything
			-- unproven stays out and is listed.
			-- (the Lab stores doc.fonts grouped; a flat entry is read the same way. Several faces
			-- may share one file: if any of them opts out, the file has no permission here.)
			-- A font list too long to read in full (over the bound above) is incomplete permission
			-- data: an opt-out past the bound would go unseen, so nothing is proven from it, every
			-- asset not plainly a picture, shader or script counts as a font, and the copy says so.
			local doc_styles = {}
			local doc_list, doc_whole, doc_cut = font_styles(d.doc.fonts)
			for _, st in doc_list do
				if doc_styles[st.url] == nil or st.bundle == false then
					doc_styles[st.url] = st
				end
			end
			if not doc_whole then
				local kept = if fonts_ok
					then "only font files the font store allows are copied"
					else "no font file is copied on the document's say-so"
				table.insert(missing, `font permissions (incomplete: {FONT_CUT[doc_cut] or FONT_CUT.entries}, so a font opt-out after that point could not be seen; {kept}, and any file not plainly a picture, shader or script is treated as a font)`)
			end
			local FONT_EXT = { ttf = true, otf = true, ttc = true, otc = true, woff = true, woff2 = true }
			local PLAIN = { images = { png = true, jpg = true, jpeg = true, webp = true, gif = true }, shaders = { glsl = true }, scripts = { js = true } }
			local function is_font(a: any): boolean
				if a.font ~= nil then
					return true
				end
				if type(a.name) ~= "string" then
					return false -- (no file name: the plan refuses it)
				end
				-- (lane 26) as design_file_check's M.env: anything under fonts/ is a font file, whatever its
				-- suffix, also a stale record without a font key
				if string.match(a.name, "^fonts/") then
					return true
				end
				local ext = string.match(string.lower(a.name), "%.(%w+)$")
				if not doc_whole then
					local folder = string.match(a.name, "^(%w+)/[^/]+$")
					local plain = folder ~= nil and PLAIN[folder] ~= nil and ext ~= nil and PLAIN[folder][ext] == true
					return not plain
				end
				return doc_styles[a.name] ~= nil or live_font[a.name] ~= nil or (ext ~= nil and FONT_EXT[ext] == true)
			end
			local function proven(name: string, b64: string): boolean
				local st = doc_styles[name]
				if not doc_whole or not st or st.bundle == false then
					return false
				end
				local okS, Sfnt = pcall(function() return require("./type_sfnt") end)
				if not okS or type(Sfnt) ~= "table" or type(Sfnt.unb64) ~= "function" or type(Sfnt.faces) ~= "function" then
					return false
				end
				local oku, raw = pcall(Sfnt.unb64, b64)
				if not oku or type(raw) ~= "string" then
					return false
				end
				local okf, faces = pcall(Sfnt.faces, raw)
				if not okf or type(faces) ~= "table" or #faces == 0 then
					return false
				end
				for _, f in faces do
					if type(f) ~= "table" or f.bundle ~= true then
						return false
					end
				end
				return true
			end
			local left_out = {}
			local function leave_out(name: any)
				local line = `font file {tostring(name)} (left out: no current permission to copy it)`
				if not left_out[line] then
					left_out[line] = true
					table.insert(missing, line)
				end
			end
			local assets = {}
			for _, a in result.assets or {} do
				-- (lane 26) its dependency manifest belongs to the ZIP; loose companions go in asset folders only
				if type(a) ~= "table" or a.name == Rules.ZIP_MANIFEST then
					continue
				end
				if is_font(a) then
					if fonts_ok then
						if type(a.name) == "string" and live_font[a.name] then
							table.insert(assets, { name = a.name, base64 = live_font[a.name], size = #live_font[a.name] * 3 // 4 })
						else
							leave_out(a.name)
						end
					else
						local data = if type(a.base64) == "string" then a.base64 else nil
						local scoped = type(a.font) == "string" and string.sub(a.font, -2) == "-s"
						if data == nil and type(a.font) == "string" and not scoped then
							-- builds before lane 09's type_font_files kept faces in `fonts`
							local okq, rows = pcall(D.Designs.sql.query, "SELECT data FROM fonts WHERE key = ?", { a.font })
							data = okq and type(rows) == "table" and rows[1] and rows[1].data or nil
						end
						if scoped then
							leave_out(a.name)
						elseif type(data) ~= "string" or data == "" then
							table.insert(missing, `font file {tostring(a.name)}`)
						elseif type(a.name) == "string" and proven(a.name, data) then
							table.insert(assets, { name = a.name, base64 = data, size = #data * 3 // 4 })
						else
							leave_out(a.name)
						end
					end
					continue
				end
				local now_key = type(a.name) == "string" and type(a.key) == "string" and live_img[a.name]
				if type(now_key) == "string" and string.sub(now_key, 1, 4) == "img:" and string.sub(now_key, 5) ~= a.key then
					local c = table.clone(a)
					c.key = string.sub(now_key, 5)
					table.insert(assets, c)
					continue
				end
				table.insert(assets, a)
			end
			local have = {}
			for _, a in assets do
				if type(a) == "table" and type(a.name) == "string" then
					have[a.name] = true
				end
			end
			local text = result.text
			if fonts_ok and type(TypeFonts) == "table" and type(TypeFonts.bundle) == "function" then
				if okb and type(bundle) == "table" and #bundle > 0 then
					local okj, data = pcall(z.json.decode, text)
					local rewrite = {}
					for _, f in bundle do
						if type(f) == "table" and Rules.companion_ok(f.path) and not have[f.path] and not (type(f.base64) == "string" and f.base64 ~= "") then
							-- a style lane 09 holds no bytes for: missing, never an empty file
							have[f.path] = true
							table.insert(missing, `font file {f.path}`)
						elseif type(f) == "table" and Rules.companion_ok(f.path) and not have[f.path] then
							have[f.path] = true
							table.insert(assets,{ name = f.path, base64 = f.base64, size = #f.base64 * 3 // 4 })
							if type(f.url) == "string" then
								rewrite[f.url] = f.path
							end
						end
					end
					if okj and type(data) == "table" and type(data.fonts) == "table" then
						-- (version 2.0.2's flat entries or the grouped ones, whichever lane 09 wrote; the
						-- document's opt-out list moves with its faces, so an opted-out face sharing a
						-- rewritten file still matches it when the copy is opened again). Either list
						-- too long to read in full: nothing is rewritten, since faces or opt-outs past
						-- the bound would keep the old url and come apart from their match. The note
						-- names the list that was cut: the opt-out list alone can stop it.
						local faces, faces_whole, faces_cut = font_styles(data.fonts)
						local oo, oo_whole = url_entries(type(data.zeron) == "table" and data.zeron.typeFontOptOut or nil)
						local any = false
						for _, st in faces do
							any = any or rewrite[st.url] ~= nil
						end
						if any and not (faces_whole and oo_whole) then
							any = false
							local why = {}
							if not faces_whole then
								table.insert(why, FONT_CUT[faces_cut] or FONT_CUT.entries)
							end
							if not oo_whole then
								table.insert(why, `its font opt-out list (typeFontOptOut) goes on past {MAX_FONT_FACES} entries and only the first {MAX_FONT_FACES} were read`)
							end
							table.insert(missing, `font references (not updated in this copy: {table.concat(why, "; ")}. A face or opt-out after that point would keep its old url and lose its match, so every font reference keeps its old url and its fonts may not find the files beside it)`)
						elseif any then
							for _, st in faces do
								st.url = rewrite[st.url] or st.url
							end
							for _, e in oo do
								e.url = rewrite[e.url] or e.url
							end
						end
						if any then
							text = z.json.encode(data)
						end
					end
				end
				-- styles lane 09 left out: no bytes here, or a licence that restricts embedding (references kept)
				local said = {}
				for _, sk in (okb and type(skipped) == "table") and skipped or {} do
					if type(sk) == "table" then
						local line = if sk.why == "missing" then `font {tostring(sk.family)}` else `font {tostring(sk.family)} (not embeddable)`
						if not said[line] then
							said[line] = true
							table.insert(missing, line)
						end
					end
				end
			end
			if text ~= result.text then
				out.hash = fingerprint(z, text)
			end
			out.text = text
			out.assets = assets
			out.plan = Rules.deps_plan(assets, missing, nil)
		end
		return out
	end)

	serve("file_saved", function(args)
		local did = str(args.did, "needs a did", 64)
		local d = held(did)
		local path = str(args.path, "needs the file's path")
		local old = M.link(did)
		local l = {
			path = path, name = if type(args.name) == "string" then args.name else Rules.basename(path),
			synced = if num(args.version) then args.version else d.version,
			size = num(args.size), modified = num(args.modified), saved_at = now(),
			linked_at = if old and old.path == path then old.linked_at else now(),
			autosave = if args.autosave ~= nil then args.autosave == true else (old ~= nil and old.path == path and old.autosave == true),
			hash = if type(args.hash) == "string" then args.hash elseif type(args.text) == "string" then fingerprint(z, args.text) else (if old and old.path == path then old.hash else nil),
		}
		set_link(did, l)
		mark(did, args.snapshot, "saved")
		touch_recent(path, l.name, did)
		changed(did)
		return M.status(did)
	end)

	-- A copy written elsewhere: recent, its snapshot resolved, the link unchanged.
	serve("file_copied", function(args)
		local did = str(args.did, "needs a did", 64)
		held(did)
		local path = str(args.path, "needs the file's path")
		mark(did, args.snapshot, "saved")
		touch_recent(path, if type(args.name) == "string" then args.name else nil, nil)
		return M.status(did)
	end)

	serve("file_failed", function(args)
		local did = str(args.did, "needs a did", 64)
		held(did)
		local diag = Rules.diagnose(args.error)
		mark(did, args.snapshot, "failed", diag.title)
		local l = M.link(did)
		if l and (args.path == nil or args.path == l.path) then
			l.error = diag.title
			l.diagnostic = diag
			if diag.code == "changed" then
				l.conflict = true
			end
			set_link(did, l)
		end
		changed(did)
		return { diagnostic = diag, status = M.status(did) }
	end)

	-- The bytes on disk against the bytes last synced.
	serve("file_check", function(args)
		local did = str(args.did, "needs a did", 64)
		held(did)
		if type(args.text) ~= "string" then
			error("bad_params: needs the file's text", 0)
		end
		local l = M.link(did)
		local hash = fingerprint(z, args.text)
		local same = l == nil or l.hash == nil or l.hash == hash
		if l then
			local was = l.conflict
			l.conflict = if same then nil else true
			if same and (num(args.size) or num(args.modified)) then
				-- a touch without a change: remember the new stat
				l.size = num(args.size) or l.size
				l.modified = num(args.modified) or l.modified
			end
			set_link(did, l)
			if was ~= l.conflict then
				changed(did)
			end
		end
		return { same = same, hash = hash, status = M.status(did) }
	end)

	serve("file_compare", function(args)
		local did = str(args.did, "needs a did", 64)
		local d = held(did)
		if type(args.text) ~= "string" then
			error("bad_params: needs the file's text", 0)
		end
		local okd, disk = pcall(z.json.decode, (string.gsub(args.text, "^\239\187\191", "")))
		if not okd or type(disk) ~= "table" then
			return { same = false, unreadable = true, summary = "The file on disk is not a readable design file" }
		end
		local here = D.Library.export(d, SavedNames.KEY)
		local okh, mine = pcall(z.json.decode, here.text)
		local res = Rules.compare(disk, if okh then mine else {})
		res.disk_bytes = #args.text
		res.here_bytes = #here.text
		return res
	end, true)

	-- Replace the design with the file on disk, as one undo step.
	serve("file_reload", function(args)
		local did = str(args.did, "needs a did", 64)
		local d = held(did)
		if type(args.text) ~= "string" then
			error("bad_params: needs the file's text", 0)
		end
		M.snapshot(did, "before reload", "local")
		local made = D.Library.import({ format = SavedNames.KEY, text = args.text, name = d.name, assets = args.assets, designFileOnly = true })
		if type(made) ~= "table" or not made.did then
			error("bad_params: the file on disk is not a readable design file", 0)
		end
		local tmp = made.did
		-- (lane 26) motion beside the design moves from exactly this temporary design
		local mo_ok, Motion = pcall(function() return require("./design_file_check") end)
		local motion_plan = nil
		local ok, err = pcall(function()
			local t = D.Designs.get(tmp)
			for url, key in D.Images.links(tmp) do
				if type(key) == "string" and string.sub(key, 1, 4) == "img:" then
					D.Images.link(did, url, string.sub(key, 5))
				end
			end
			-- the converted the file format metadata (original bytes and companion sources) moves too
			local sql = D.Designs.sql
			sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.PROJECTS_TABLE .. " (did TEXT PRIMARY KEY, original TEXT, sources TEXT)"))
			sql.exec(("DELETE FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did })
			sql.exec(("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET did = ? WHERE did = ?"), { did, tmp })
			if mo_ok and type(Motion) == "table" and type(Motion.motion_reload) == "function" then
				motion_plan = Motion.motion_reload(z, tmp, d) -- planned while d still has its own layers
			end
			d.doc = z.json.decode(z.json.encode(t.doc))
			-- (lane 09) the font links the import made follow the design
			local tf_ok, TF = type_fonts()
			if tf_ok and type(TF) == "table" and type(TF.move_links) == "function" then
				TF.move_links(tmp, did)
			end
			-- (lane 26) the file as reloaded is what later loss reports compare with, and its
			-- check is made again: same urls with new companion bytes must not reuse a cached export
			local ck_ok, Check = pcall(function() return require("./design_file_check") end)
			if ck_ok and type(Check) == "table" and type(Check.remember) == "function" then
				pcall(Check.remember, z, did, args.text)
				pcall(sql.exec, ("DELETE FROM " .. SavedNames.CHECKS_TABLE .. " WHERE did = ?"), { tmp })
			end
		end)
		pcall(D.Designs.delete, tmp)
		pcall(emit, "designs", {})
		if not ok then
			if motion_plan then
				pcall(motion_plan.finish, false)
			elseif mo_ok and type(Motion) == "table" and type(Motion.motion_discard) == "function" then
				pcall(Motion.motion_discard, tmp)
			end
			D.Designs.rollback(d)
			error(err, 0)
		end
		local okc, c = pcall(D.Designs.commit, d, "Reload from disk", "person")
		if not okc then
			-- (lane 26) the temporary design's motion goes; the design's stays
			if motion_plan then
				pcall(motion_plan.finish, false)
			end
			error(c, 0)
		end
		if c then
			tell_changed(d, c, "person", "Reload from disk")
		end
		local motion = nil
		if motion_plan then
			local okm, res = pcall(motion_plan.finish, true, c) -- c: the step whose undo brings motion back
			motion = if okm and type(res) == "table" then res else { status = "failed", warning = "Motion was not reloaded: " .. tostring(res) }
			if type(motion.warning) == "string" then
				made.warnings = made.warnings or {}
				table.insert(made.warnings, motion.warning)
			end
		end
		local l = M.link(did)
		if l then
			l.synced = d.version
			l.conflict = nil
			l.error = nil
			l.diagnostic = nil
			l.hash = fingerprint(z, args.text)
			l.size = num(args.size) or l.size
			l.modified = num(args.modified) or l.modified
			set_link(did, l)
		end
		changed(did)
		return { version = d.version, warnings = made.warnings, images = made.images, status = M.status(did), motion = motion }
	end)

	-- (003) A copy of a whole design: its document, its linked pictures and
	-- fonts and its the file format metadata, as a new local design. The copy is linked to
	-- no file and never joins recent files; the original is untouched.
	serve("duplicate", function(args)
		local did = str(args.did, "needs a did", 64)
		local d = held(did)
		local name = if type(args.name) == "string" and string.match(args.name, "%S") then string.sub(args.name, 1, 200) else (d.name or "Untitled design") .. " copy"
		local nd = D.Designs.create(name, z.json.decode(z.json.encode(d.doc)))
		local ok, err = pcall(function()
			for url, key in D.Images.links(did) do
				if type(key) == "string" and string.sub(key, 1, 4) == "img:" then
					D.Images.link(nd.did, url, string.sub(key, 5))
				end
			end
			local sql = D.Designs.sql
			sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.PROJECTS_TABLE .. " (did TEXT PRIMARY KEY, original TEXT, sources TEXT)"))
			local row = sql.query(("SELECT original, sources FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did })[1]
			if row then
				sql.exec(("INSERT OR REPLACE INTO " .. SavedNames.PROJECTS_TABLE .. " (did, original, sources) VALUES (?, ?, ?)"), { nd.did, row.original, row.sources })
			end
			local tf_ok, TF = type_fonts()
			if tf_ok and type(TF) == "table" and type(TF.move_links) == "function" then
				TF.move_links(did, nd.did) -- adds the copy's links; the original keeps its own
			end
		end)
		if not ok then
			pcall(D.Designs.delete, nd.did)
			error(err, 0)
		end
		pcall(emit, "designs", {})
		return { did = nd.did, name = nd.name, version = nd.version }
	end)

	serve("file_recents", function(args)
		local action = args.action or "list"
		if action == "remove" then
			kv_set(RECENTS, Rules.recent_remove(recents(), str(args.path, "needs a path")))
		elseif action == "clear" then
			kv_set(RECENTS, {})
		end
		local list = recents()
		-- the design each recent file is open as, when it still exists and still links there
		for _, r in list do
			if r.did and not D.Designs.exists(r.did) then
				r.did = nil
			elseif r.did then
				local l = M.link(r.did)
				if not l or l.path ~= r.path then
					r.did = nil
				end
			end
		end
		return { files = list, folders = Rules.recent_folders(list) }
	end, true)

	serve("file_recovery", function(args)
		local action = args.action or "list"
		if action == "list" then
			local out = {}
			local only = if type(args.did) == "string" then args.did else nil
			for _, row in D.Designs.list() do
				local did = row.did
				if only and did ~= only then
					continue
				end
				local l = M.link(did)
				local open = open_snapshots(did, only ~= nil)
				local unsaved = l ~= nil and l.synced ~= nil and row.version ~= l.synced
				if #open > 0 or unsaved then
					local items = {}
					for _, s in open do
						table.insert(items, { id = s.id, at = s.at, version = s.version, reason = s.reason, state = s.state, error = s.error, bytes = #(s.text or "") })
					end
					table.insert(out, { did = did, name = row.name, version = row.version, file = public(l), unsaved = unsaved, snapshots = items })
				end
			end
			return { items = out }
		end
		local did = str(args.did, "needs a did", 64)
		if action == "discard" then
			local list = {}
			for _, s in snapshots(did) do
				if args.id ~= nil and s.id ~= args.id then
					table.insert(list, s)
				elseif args.id == nil and s.state == "saved" then
					table.insert(list, s)
				end
			end
			kv_set(RECOVERY .. did, list)
			changed(did)
			return { ok = true }
		end
		local id = str(args.id, "needs a snapshot id", 64)
		local snap
		for _, s in snapshots(did) do
			if s.id == id then
				snap = s
			end
		end
		if not snap then
			error("not_found: no recovery copy " .. id, 0)
		end
		if action == "get" then
			return { id = snap.id, at = snap.at, version = snap.version, text = snap.text, reason = snap.reason, state = snap.state }
		end
		if action ~= "restore" then
			error("bad_params: action is list, get, discard or restore", 0)
		end
		local doc, warnings = D.Files.read(z, snap.text)
		if not doc then
			error("bad_params: the recovery copy is damaged: " .. tostring(warnings[1]), 0)
		end
		if not D.Designs.exists(did) then
			local nd = D.Designs.create((snap.name or "Recovered design") .. " (recovered)", doc)
			pcall(emit, "designs", {})
			return { did = nd.did, name = nd.name, version = nd.version, created = true }
		end
		local d = held(did)
		M.snapshot(did, "before restore", "local")
		d.doc = doc
		local c = D.Designs.commit(d, "Restore recovery copy", "person")
		if c then
			tell_changed(d, c, "person", "Restore recovery copy")
		end
		changed(did)
		return { did = did, version = d.version, restored = true }
	end)

	serve("file_workspace", function(args)
		local action = args.action or "get"
		if action == "set" then
			local path = str(args.path, "needs a folder path")
			kv_set(WORKSPACE, { path = path, name = Rules.basename(path), at = now() })
		elseif action == "clear" then
			kv_set(WORKSPACE, { none = true, at = now() })
		end
		local hostFolders = {}
		local okf, list = pcall(function()
			local p = z.folders()
			if type(p) == "table" and type(p.await) == "function" then
				return p:await()
			end
			return p
		end)
		if okf and type(list) == "table" then
			for _, f in list do
				if type(f) == "string" then
					table.insert(hostFolders, f)
				end
			end
		end
		local ws = kv_get(WORKSPACE)
		return { workspace = if type(ws) == "table" then ws else nil, projects = hostFolders, recent = Rules.recent_folders(recents()) }
	end)
end

return M
