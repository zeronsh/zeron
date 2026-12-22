--!nonstrict
local SavedNames = require("./saved_names")
-- the file format export check (audit 150, 151): wraps engine/design_project so every design file
-- or project export carries its dependency graph, a loss report against the
-- imported document and, in a ZIP, `zeron-dependencies.json` with companion
-- hashes. Repairs (relink, accept, undo) live in the Lab database only: the
-- original files are never written, and the plugin has no path access.
local Designs = require("./designs")
local Images = require("./images")
local DesignFile = require("./design_file")
local Deps = require("./design_file_deps")
local Fid = require("./design_file_fidelity")
local U = require("./util")
local sql = Designs.sql
local M = {}

M.CACHE_S = 30
M.UNDO_MAX = 64
M.VISUAL_MAX = 6 * 1048576
M.TEXT_MAX = 1048576
M.MANIFEST = "zeron-dependencies.json"

-- Modules other lanes may or may not ship. Each require stays a literal
-- inside this module's own closure: Zeron resolves relative requires from
-- the calling function, which `pcall(require, name)` would lose.
local OPTIONAL = {
	["./linked"] = function() return require("./linked") end,
	["./font_catalog"] = function() return require("./font_catalog") end,
	["./text"] = function() return require("./text") end,
	["./local_icons"] = function() return require("./local_icons") end,
	["./type_fonts"] = function() return require("./type_fonts") end,
	["../tab/timeline"] = function() return require("../tab/timeline") end,
}
local function optional(name: string): any
	local ok, mod = pcall(OPTIONAL[name])
	return if ok and type(mod) == "table" then mod else nil
end

local ready = false
local function schema()
	if not ready then
		sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.CHECKS_TABLE .. " (did TEXT PRIMARY KEY, baseline TEXT, accepted TEXT, undo TEXT)"))
		sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.PROJECTS_TABLE .. " (did TEXT PRIMARY KEY, original TEXT, sources TEXT)"))
		ready = true
	end
end

local cache: { [string]: any } = {}
local rev: { [string]: number } = {}

local function bump(did: string)
	rev[did] = (rev[did] or 0) + 1
	cache[did] = nil
end

local function decode(z: any, text: any, default: any): any
	if type(text) ~= "string" or text == "" then
		return default
	end
	local ok, v = pcall(z.json.decode, (text:gsub("^\239\187\191", "")))
	return if ok and v ~= nil then v else default
end

local function state(z: any, did: string): any
	schema()
	local row = sql.query(("SELECT baseline, accepted, undo FROM " .. SavedNames.CHECKS_TABLE .. " WHERE did = ?"), { did })[1]
	return {
		exists = row ~= nil,
		baseline = if row then row.baseline else nil,
		accepted = decode(z, row and row.accepted, {}),
		undo = decode(z, row and row.undo, {}),
	}
end

local function store(z: any, did: string, st: any)
	schema()
	local accepted = if next(st.accepted) == nil then "{}" else z.json.encode(st.accepted)
	local undo = if #st.undo == 0 then "[]" else z.json.encode(st.undo)
	sql.exec(("INSERT OR REPLACE INTO " .. SavedNames.CHECKS_TABLE .. " (did, baseline, accepted, undo) VALUES (?, ?, ?, ?)"),
		{ did, st.baseline or "", accepted, undo })
end

local function project(did: string): any
	schema()
	return sql.query(("SELECT original, sources FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did })[1]
end

-- ── motion (lane 23's timeline) ─────────────────────────────────────────

-- A Design's keyframe timeline lives beside it (table `design_timeline`), not
-- in the Design, so a copy carries it explicitly:
--   - a design file the Lab writes from the design: under the document's "zeron"
--     block as `motion`;
--   - a project ZIP: also as the companion file zeron-motion.json, which
--     leaves an unchanged design file exactly as imported and wins on reopen;
--   - an unchanged design file written back as imported can't take motion that
--     changed since: the check names that loss before the save.
-- A copy keys tracks by the file format ids, the Lab by its own; tracks of layers the
-- copy doesn't have are dropped. Everything read back is held to lane 23's
-- own bounds (engine/animation: v = 1, tracks, |value| <= 1e6, 64 KiB
-- encoded) and goes through the timeline codec's normalize.
--
-- `design_file_motion` records, per design, what its file last said: `status` is
-- "file" (with the hash of the timeline written from it), "none" (the file
-- had no motion, or said so), "unreadable", or "pending" (an import that
-- did not finish writing). A reload from disk moves motion only from the
-- exact temporary design lane 03 names (M.motion_reload), never by matching
-- text, and only with conditional writes, so an edit landing meanwhile stays.
-- `design_file_motion_steps` keeps, per reload undo step, the motion before and after
-- it and both layer maps, so undo and redo of that step bring motion back.
M.MOTION_FILE = "zeron-motion.json"
M.MOTION_MAX = 65536 -- lane 23's limit for a stored timeline
M.MOTION_INPUT_MAX = 4 * 65536 -- what a copy may bring before normalizing
M.MOTION_VALUE_MAX = 1000000
M.MOTION_KEY = "motion:timeline"
M.RELOAD_LABEL = "Reload from disk" -- lane 03's undo step label

local function motion_schema()
	sql.exec("CREATE TABLE IF NOT EXISTS design_timeline (did TEXT PRIMARY KEY, data TEXT NOT NULL, updated INTEGER NOT NULL)")
	sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.MOTION_TABLE .. " (did TEXT PRIMARY KEY, hash TEXT, status TEXT)"))
	sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.MOTION_STEPS_TABLE .. " (did TEXT, seq INTEGER, at INTEGER, before TEXT, after TEXT, maps TEXT, before_sync TEXT, after_sync TEXT, PRIMARY KEY (did, seq))"))
end

local function motion_raw(did: string): string?
	motion_schema()
	local row = sql.query("SELECT data FROM design_timeline WHERE did = ?", { did })[1]
	return if row and type(row.data) == "string" then row.data else nil
end

local function has_tracks(m: any): boolean
	return type(m) == "table" and type(m.tracks) == "table" and next(m.tracks) ~= nil
end

local function kb(n: number): string
	return `{math.ceil(n / 1024)} KB`
end

local function codec(): any
	local T = optional("../tab/timeline")
	return if T and type(T.normalize) == "function" and type(T.encode) == "function" and type(T.decode) == "function" then T else nil
end

-- A timeline value held to lane 23's bounds and made safe to play, or nil and why.
local function motion_normal(v: any): (any, string?)
	local T = codec()
	if not T then
		return nil, "the timeline codec is not available"
	end
	if type(v) ~= "table" or v.v ~= 1 or type(v.tracks) ~= "table" then
		return nil, "not a version 1 timeline"
	end
	for _, track in v.tracks do
		for _, keys in (if type(track) == "table" then track else {}) do
			for _, k in (if type(keys) == "table" then keys else {}) do
				if type(k) == "table" and type(k.v) == "number" and math.abs(k.v) > M.MOTION_VALUE_MAX then
					return nil, "a key's value is out of range"
				end
			end
		end
	end
	local ok, m = pcall(T.normalize, v)
	if not ok or type(m) ~= "table" then
		return nil, "the timeline is unreadable"
	end
	local okt, text = pcall(T.encode, m)
	if not okt then
		return nil, "the timeline is unreadable"
	end
	if #text > M.MOTION_MAX then
		return nil, `the timeline is {kb(#text)}, more than {kb(M.MOTION_MAX)}`
	end
	return m, nil
end

-- The design's own timeline (Lab ids), nil when it has no tracks, or nil and why.
local function motion_decode(raw: string?): (any, string?)
	if raw == nil then
		return nil, nil
	end
	if #raw > M.MOTION_MAX then
		return nil, `the timeline is {kb(#raw)}, more than {kb(M.MOTION_MAX)}`
	end
	local T = codec()
	if not T then
		return nil, "the timeline codec is not available"
	end
	local ok, v = pcall(T.decode, raw)
	if not ok then
		return nil, "the stored timeline is unreadable"
	end
	local m, why = motion_normal(v)
	if not m then
		return nil, why
	end
	return if has_tracks(m) then m else nil, nil
end

local function motion_local(did: string): (any, string?)
	return motion_decode(motion_raw(did))
end

-- Lab id -> the file format id, as the file format writer names layers (engine/design_file Exp:scan).
local function lab_to_design_file(doc: any): { [string]: string }
	local map, used = {}, {}
	local function walk(l: any)
		for _, n in U.list(l) do
			if type(n) == "table" and n.linked == nil then
				local st = n[DesignFile.STASH]
				if type(n.id) == "string" then
					if type(st) == "table" and type(st.id) == "string" and not used[st.id] then
						map[n.id], used[st.id] = st.id, true
					elseif map[n.id] == nil and not used[n.id] then
						map[n.id], used[n.id] = n.id, true
					end
				end
				walk(n.children)
			end
		end
	end
	walk(if type(doc) == "table" then doc.children else nil)
	return map
end

-- the file format id -> Lab id in a design just made from a copy.
local function design_file_to_lab(doc: any): { [string]: string }
	local map = {}
	for lab, file_fields in lab_to_design_file(doc) do
		map[file_fields] = lab
	end
	return map
end

local function rekey(m: any, map: { [string]: string }): (any, number)
	local out = table.clone(m)
	out.tracks = {}
	local dropped = 0
	for id, tr in m.tracks do
		local to = map[id]
		if to and out.tracks[to] == nil then
			out.tracks[to] = tr
		else
			dropped += 1
		end
	end
	return out, dropped
end

-- The motion a copy of `d` should carry (the file format ids): (motion?, why?, dropped).
local function motion_copy(d: any): (any, string?, number)
	local m, why = motion_local(d.did)
	if not m then
		return nil, why, 0
	end
	local out, dropped = rekey(m, lab_to_design_file(d.doc))
	return if has_tracks(out) then out else nil, nil, dropped
end

local function motion_text(m: any): string?
	local T = codec()
	if not has_tracks(m) or not T then
		return nil
	end
	return T.encode(m)
end

local function motion_hash(m: any): string
	local t = motion_text(m)
	return if t then Deps.sha256(t) else ""
end

-- What the design's file last said: { hash, status } or nil.
local function synced(did: string): any
	motion_schema()
	return sql.query(("SELECT hash, status FROM " .. SavedNames.MOTION_TABLE .. " WHERE did = ?"), { did })[1]
end

local function set_synced(did: string, hash: string?, status: string?)
	motion_schema()
	if status then
		sql.exec(("INSERT OR REPLACE INTO " .. SavedNames.MOTION_TABLE .. " (did, hash, status) VALUES (?, ?, ?)"), { did, hash or "", status })
	else
		sql.exec(("DELETE FROM " .. SavedNames.MOTION_TABLE .. " WHERE did = ?"), { did })
	end
end

-- The design's timeline row only (nil text deletes it).
local function put_row(did: string, text: string?)
	motion_schema()
	if text then
		sql.exec("INSERT OR REPLACE INTO design_timeline (did, data, updated) VALUES (?, ?, ?)", { did, text, os.time() })
	else
		sql.exec("DELETE FROM design_timeline WHERE did = ?", { did })
	end
end

-- Writes the design's timeline row only if it still holds `expect` (nil: no
-- row), as lane 23's tool does; true when the row now holds `text`.
local function cas_row(did: string, expect: string?, text: string?): boolean
	motion_schema()
	if expect ~= text then
		if expect == nil then
			sql.exec("INSERT OR IGNORE INTO design_timeline (did, data, updated) VALUES (?, ?, ?)", { did, text, os.time() })
		elseif text == nil then
			sql.exec("DELETE FROM design_timeline WHERE did = ? AND data = ?", { did, expect })
		else
			sql.exec("UPDATE design_timeline SET data = ?, updated = ? WHERE did = ? AND data = ?", { text, os.time(), did, expect })
		end
	end
	return motion_raw(did) == text
end

-- Tells an open timeline editor its design's motion changed (set by M.install).
M.emit = nil :: ((string, any) -> ())?
local function told(did: string, text: string?)
	local T = codec()
	if M.emit and T then
		pcall(M.emit, "timeline", { did = did, data = text or T.encode(T.blank()) })
	end
end

-- Tracks keyed by one doc's Lab ids moved to another's through the file format ids
-- (`from`, `to`: Lab id -> the file format id). Returns (text, moved, orphaned), text nil
-- when `raw` holds no readable tracks. A track whose layer is not in `to`
-- keeps its id.
local function follow(raw: string?, from: { [string]: string }, to: { [string]: string }): (string?, number, number)
	local m = motion_decode(raw)
	local T = codec()
	if not m or not T then
		return nil, 0, 0
	end
	local back, present = {}, {}
	for lab, file_fields in to do
		back[file_fields], present[lab] = lab, true
	end
	local tracks, moved, orphaned = {}, 0, 0
	for id, tr in m.tracks do
		local file_fields = from[id]
		local dest = if file_fields then back[file_fields] else nil
		if dest and dest ~= id and tracks[dest] == nil and not present[id] then
			tracks[dest] = tr
			moved += 1
		else
			tracks[id] = tracks[id] or tr
			orphaned += if present[id] then 0 else 1
		end
	end
	if moved == 0 then
		return raw, 0, orphaned
	end
	local nm = table.clone(m)
	nm.tracks = tracks
	return T.encode(nm), moved, orphaned
end

-- Whether the temporary design's file record and timeline row agree, so its
-- motion (or its having none) can be trusted; else why not.
local function tmp_consistent(rec: any, incoming: string?): (boolean, string?)
	if rec == nil then
		return false, "its motion record is missing"
	elseif rec.status == "unreadable" then
		return true, nil
	elseif rec.status == "file" then
		if incoming ~= nil and type(rec.hash) == "string" and Deps.sha256(incoming) == rec.hash then
			return true, nil
		end
		return false, "its timeline does not match its motion record"
	elseif rec.status == "none" then
		if incoming == nil then
			return true, nil
		end
		return false, "it holds a timeline its motion record does not name"
	end
	return false, if rec.status == "pending" then "its motion was not stored completely" else "its motion record is unreadable"
end

local function sync_text(z: any, rec: any): string?
	return if rec then z.json.encode({ hash = rec.hash, status = rec.status }) else nil
end

local function set_sync_text(z: any, did: string, text: string?)
	local rec = if type(text) == "string" then decode(z, text, nil) else nil
	if type(rec) == "table" and type(rec.status) == "string" then
		set_synced(did, rec.hash, rec.status)
	else
		set_synced(did, nil, nil)
	end
end

-- Notes reload step `seq` of `did` (motion and file record before and after,
-- both layer maps), dropping notes of steps no longer there.
local function record_step(z: any, did: string, seq: number, rec: any)
	motion_schema()
	local live = {}
	for _, r in sql.query("SELECT seq, label, at FROM steps WHERE did = ?", { did }) do
		live[r.seq] = r
	end
	for _, r in sql.query(("SELECT seq, at FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ?"), { did }) do
		local st = live[r.seq]
		if r.seq == seq or not st or st.label ~= M.RELOAD_LABEL or st.at ~= r.at then
			sql.exec(("DELETE FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ? AND seq = ?"), { did, r.seq })
		end
	end
	local st = live[seq]
	if not st or st.label ~= M.RELOAD_LABEL then
		return
	end
	sql.exec(("INSERT OR REPLACE INTO " .. SavedNames.MOTION_STEPS_TABLE .. " (did, seq, at, before, after, maps, before_sync, after_sync) VALUES (?, ?, ?, ?, ?, ?, ?, ?)"),
		{ did, seq, st.at, rec.before, rec.after, z.json.encode({ before = rec.before_map, after = rec.after_map }), sync_text(z, rec.before_sync), sync_text(z, rec.after_sync) })
end

-- What a copy being opened brings: (motion with the file format ids?, why?). The ZIP's
-- companion file wins over the document's "zeron" block; in it `motion =
-- false` says the copy had none, while a missing or malformed `motion` is
-- unreadable.
local function motion_incoming(z: any, args: any, doc: any): (any, string?)
	local v = nil
	local from_file = false
	for _, item in (if type(args) == "table" and type(args.assets) == "table" then args.assets else {}) do
		if type(item) == "table" and item.url == M.MOTION_FILE then
			from_file = true
			if type(item.data) ~= "string" or item.data == "" then
				return nil, "the motion file is empty"
			end
			if #item.data > M.MOTION_INPUT_MAX then
				return nil, `the motion file is {kb(#item.data)}, more than {kb(M.MOTION_INPUT_MAX)}`
			end
			local w = decode(z, item.data, nil)
			if type(w) ~= "table" or w.v ~= 1 then
				return nil, "the motion file is unreadable"
			end
			if w.motion == false then
				return nil, nil
			end
			if type(w.motion) ~= "table" then
				return nil, "the motion file holds no timeline"
			end
			v = w.motion
			break
		end
	end
	if not from_file then
		v = if type(doc) == "table" and type(doc.zeron) == "table" then doc.zeron.motion else nil
		if v == nil or v == false then
			return nil, nil
		end
		local ok, text = pcall(z.json.encode, v)
		if not ok then
			return nil, "the document's motion is unreadable"
		end
		if #text > M.MOTION_INPUT_MAX then
			return nil, `the document's motion is {kb(#text)}, more than {kb(M.MOTION_INPUT_MAX)}`
		end
	end
	local m, why = motion_normal(v)
	if not m then
		return nil, why
	end
	return if has_tracks(m) then m else nil, nil
end

-- Removes what an import left for a temporary design (its timeline row and
-- its file record), and nothing else.
function M.motion_discard(tmp: string)
	if type(tmp) ~= "string" then
		return
	end
	local ok1, e1 = pcall(put_row, tmp, nil)
	local ok2, e2 = pcall(set_synced, tmp, nil, nil) -- each, even when the other fails
	if not (ok1 and ok2) then
		error(if ok1 then e2 else e1, 0)
	end
end

-- A reload from disk (lane 03's file_reload) into design `d`, whose layers
-- are still the ones before the reload, from the temporary design `tmp` the
-- file was just imported into. Returns a plan; `plan.finish(ok, step?)` is
-- called once, after the reload held (true, with Designs.commit's result) or
-- failed (false, also when the commit raised), and returns
-- { status, warning?, moved?, orphaned? } with status
--   replaced   the design took the file's motion (it had not changed here)
--   cleared    the file has no motion and the design's had not changed here
--   unchanged  both already agree
--   kept       the design's motion changed here since its file was read or
--              while the file reloaded, or the file's motion is unreadable
--              or was not stored completely: the design's is kept (tracks
--              follow layers whose Lab ids changed but whose the file format ids did not)
--   cancelled  the reload failed: nothing changed
--   failed     the move itself failed: the design's motion is as it was
-- Writes are conditional on what was read. With the commit's step, undo and
-- redo of that step bring the motion back (M.install). Only `tmp`'s and
-- `d`'s rows are written. Never raises.
function M.motion_reload(z: any, tmp: string, d: any): any
	local done = false
	local before, plan_error = nil, nil
	local ok0, err0 = pcall(function()
		assert(type(tmp) == "string" and type(d) == "table" and type(d.did) == "string" and d.did ~= tmp,
			"a reload needs its temporary design and the design it replaces")
		before = { map = lab_to_design_file(d.doc) }
	end)
	if not ok0 then
		plan_error = tostring(err0)
	end
	local plan = {}
	function plan.finish(ok: boolean, step: any?): any
		if done then
			return { status = "failed", warning = "Motion reload finished twice" }
		end
		done = true
		if not ok then
			pcall(M.motion_discard, tmp)
			return { status = "cancelled" }
		end
		if plan_error then
			pcall(M.motion_discard, tmp)
			return { status = "failed", warning = "Motion was not reloaded: " .. plan_error }
		end
		local raw, mine = nil, nil
		local okf, res = pcall(function(): any
			local did = d.did
			raw = motion_raw(did)
			mine = synced(did)
			local incoming = motion_raw(tmp)
			local theirs = synced(tmp)
			local trusted, why = tmp_consistent(theirs, incoming)
			local changed_here = if raw ~= nil then (mine == nil or Deps.sha256(raw) ~= mine.hash)
				else (mine ~= nil and mine.status == "file") -- its tracks were deleted here
			local out
			local raced = false
			if not trusted then
				out = { status = "kept", warning = `The file's motion could not be read back ({why}); this design's motion was kept` }
			elseif theirs.status == "unreadable" then
				out = { status = "kept", warning = "The file's motion is unreadable; this design's motion was kept" }
			elseif not changed_here or raw == incoming then
				if cas_row(did, raw, incoming) then
					set_synced(did, if incoming then Deps.sha256(incoming) else "", if incoming then "file" else "none")
					out = { status = if incoming then (if incoming == raw then "unchanged" else "replaced") elseif raw then "cleared" else "unchanged" }
					if incoming ~= raw then
						told(did, incoming)
					end
				else
					raced = true
					out = { status = "kept", warning = "This design's motion changed while the file reloaded, so the file's motion was not applied" }
				end
			else
				out = { status = "kept", warning = "This design's motion changed here since its file was read, so the file's motion was not applied" }
			end
			if out.status == "kept" and not raced then
				-- follow layers renamed in the Lab but not in the file
				local now = motion_raw(did)
				local text, moved, orphaned = follow(now, before.map, lab_to_design_file(Designs.get(did).doc))
				if text ~= nil then
					if moved > 0 then
						if cas_row(did, now, text) then -- still this design's own edits: its file record stays
							told(did, text)
						else
							moved = 0
							out.warning ..= "; it changed again meanwhile, so its tracks were left as they are"
						end
					end
					out.moved, out.orphaned = moved, orphaned
					if orphaned > 0 then
						out.warning ..= `; {orphaned} {if orphaned == 1 then "track's layer is" else "tracks' layers are"} not in the reloaded file`
					end
				end
			end
			return out
		end)
		pcall(M.motion_discard, tmp)
		if not okf then
			return { status = "failed", warning = "Motion was not reloaded: " .. tostring(res) }
		end
		if type(step) == "table" and type(step.seq) == "number" then
			local okr, err = pcall(function()
				local did = d.did
				record_step(z, did, step.seq, { before = raw, after = motion_raw(did), before_map = before.map,
					after_map = lab_to_design_file(Designs.get(did).doc), before_sync = mine, after_sync = synced(did) })
			end)
			if not okr then
				res.warning = (if res.warning then res.warning .. "; " else "") .. "undoing this reload will not bring its motion back: " .. tostring(err)
			end
		end
		return res
	end
	return plan
end

-- After undo or redo of `d`'s step: when it was a reload, motion goes back
-- to what it was before (undo) or after (redo) that reload. Motion edited
-- since is kept, its tracks following their layers through their the file format ids.
-- Returns { status = "restored" | "followed" | "kept", warning? }, or nil
-- when the step was not a reload.
function M.motion_step(z: any, d: any, undoing: boolean): any
	motion_schema()
	local did = d.did
	local seq, st = nil, nil
	for _, r in sql.query("SELECT seq, label, at FROM steps WHERE did = ? AND done = ?", { did, if undoing then 0 else 1 }) do
		if seq == nil or (if undoing then r.seq < seq else r.seq > seq) then
			seq, st = r.seq, r
		end
	end
	if seq == nil then
		return nil
	end
	local rec = sql.query(("SELECT at, before, after, maps, before_sync, after_sync FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ? AND seq = ?"), { did, seq })[1]
	if rec == nil then
		return nil
	end
	if st.label ~= M.RELOAD_LABEL or st.at ~= rec.at then
		-- a step of a dropped redo branch took this seq again
		sql.exec(("DELETE FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ? AND seq = ?"), { did, seq })
		return nil
	end
	local maps = decode(z, rec.maps, nil)
	maps = if type(maps) == "table" then maps else {}
	local from_text, to_text = if undoing then rec.after else rec.before, if undoing then rec.before else rec.after
	local from_map = (if undoing then maps.after else maps.before) or {}
	local now = motion_raw(did)
	if now == from_text then
		if cas_row(did, now, to_text) then
			set_sync_text(z, did, if undoing then rec.before_sync else rec.after_sync)
			if now ~= to_text then
				told(did, to_text)
			end
			return { status = "restored" }
		end
		return { status = "kept", warning = "Motion changed meanwhile, so it was left as it is" }
	end
	-- edited since: keep the edits, on the layers they belong to now
	local text, moved = follow(now, from_map, lab_to_design_file(d.doc))
	if text ~= nil and moved > 0 then
		if cas_row(did, now, text) then
			told(did, text)
			return { status = "followed", warning = "Motion changed after the reload, so it was kept, its tracks following their layers" }
		end
		return { status = "kept", warning = "Motion changed meanwhile, so it was left as it is" }
	end
	return { status = "kept", warning = "Motion changed after the reload, so it was kept" }
end

local installed = false
-- Hooks Designs.undo and Designs.redo once: a reload's step brings its
-- motion back. `emit` tells open timeline editors (lane 23's "timeline").
function M.install(z: any, emit: any?)
	if emit then
		M.emit = emit
	end
	if installed then
		return
	end
	installed = true
	for _, name in { "undo", "redo" } do
		local f = Designs[name]
		if type(f) == "function" then
			Designs[name] = function(d: any, ...)
				local c = f(d, ...)
				if c ~= nil and type(d) == "table" and type(d.did) == "string" then
					local ok, res = pcall(M.motion_step, z, d, name == "undo")
					if type(c) == "table" then
						if not ok then
							c.motion = { status = "failed", warning = "Motion was not brought back: " .. tostring(res) }
						elseif res then
							c.motion = res
						end
					end
				end
				return c
			end
		end
	end
end

-- ── import and delete ───────────────────────────────────────────────────

-- The imported text is the baseline for later loss reports. When the
-- project keeps the original bytes already, only a marker is stored.
function M.remember(z: any, did: string, text: any)
	if type(text) ~= "string" or #text > 24 * 1048576 then
		return
	end
	local row = project(did)
	local baseline = if row and row.original ~= "" and row.original == text then "=" else text
	store(z, did, { baseline = baseline, accepted = {}, undo = {} })
	bump(did)
end

function M.wrap_import(raw: any): any
	return function(z, args, doc, shader, bind)
		local okm, incoming, why = pcall(motion_incoming, z, args, doc)
		if not okm then
			incoming, why = nil, tostring(incoming)
		end
		-- the Design never holds the motion (it lives beside it)
		if type(doc) == "table" and type(doc.zeron) == "table" and doc.zeron.motion ~= nil then
			doc = table.clone(doc)
			local zb = table.clone(doc.zeron)
			zb.motion = nil
			doc.zeron = if next(zb) ~= nil then zb else nil
		end
		local result = raw(z, args, doc, shader, bind)
		if type(result) == "table" and type(result.did) == "string" then
			local okw, err = pcall(function()
				local m, dropped = nil, 0
				if incoming then
					m, dropped = rekey(incoming, design_file_to_lab(Designs.get(result.did).doc))
				end
				local text = motion_text(m)
				set_synced(result.did, "", "pending") -- until both writes land
				put_row(result.did, text)
				set_synced(result.did, if text then Deps.sha256(text) else "", if why then "unreadable" elseif text then "file" else "none")
				result.warnings = result.warnings or {}
				if why then
					table.insert(result.warnings, "Motion in this file was not loaded: " .. why)
				end
				if dropped > 0 then
					table.insert(result.warnings, `{dropped} motion {if dropped == 1 then "track refers" else "tracks refer"} to layers this file doesn't have`)
				end
			end)
			if not okw then
				result.warnings = result.warnings or {}
				table.insert(result.warnings, "Motion in this file was not loaded: " .. tostring(err))
				pcall(set_synced, result.did, "", "unreadable")
			end
			local ok, err = pcall(M.remember, z, result.did, args.text)
			if not ok then
				result.warnings = result.warnings or {}
				table.insert(result.warnings, "Loss reports unavailable for this import: " .. tostring(err))
			end
		end
		return result
	end
end

function M.wrap_forget(raw: any): any
	return function(did)
		raw(did)
		schema()
		sql.exec(("DELETE FROM " .. SavedNames.CHECKS_TABLE .. " WHERE did = ?"), { did })
		pcall(sql.exec, ("DELETE FROM " .. SavedNames.MOTION_TABLE .. " WHERE did = ?"), { did })
		pcall(sql.exec, ("DELETE FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ?"), { did })
		cache[did] = nil
	end
end

function M.baseline(z: any, did: string): any
	local st = state(z, did)
	local text = st.baseline
	if text == "=" then
		local row = project(did)
		text = row and row.original
	end
	return decode(z, text, nil)
end

-- ── what an export writes ───────────────────────────────────────────────

-- Library roots materialized by lane 14 (`linked ~= nil`) are not pages:
-- the file format gets them back as `imports` aliases instead.
function M.publishable(d: any): any
	local doc = d.doc or {}
	local kids, dropped = {}, 0
	for _, n in U.list(doc.children) do
		if type(n) == "table" and n.linked ~= nil then
			dropped += 1
		else
			table.insert(kids, n)
		end
	end
	local imports = nil
	local Linked = optional("./linked")
	if Linked and type(Linked.design_file_imports) == "function" then
		local ok, got = pcall(Linked.design_file_imports, doc)
		if ok and type(got) == "table" and next(got) ~= nil then
			imports = got
		end
	end
	if dropped == 0 and imports == nil then
		return d
	end
	local nd = table.clone(doc)
	nd.children = kids
	if imports then
		local st = table.clone(if type(nd[DesignFile.STASH]) == "table" then nd[DesignFile.STASH] else {})
		local merged = table.clone(if type(st.imports) == "table" then st.imports else {})
		for alias, uri in imports do
			merged[alias] = uri
		end
		st.imports = merged
		nd[DesignFile.STASH] = st
	end
	return { did = d.did, name = d.name, version = d.version, doc = nd }
end

local function fonts_env(): any
	local catalog = optional("./font_catalog")
	local Text = optional("./text")
	return function(family: string): boolean?
		local key = string.lower(family)
		if catalog and type(catalog.families) == "table" and catalog.families[key] then
			return true
		end
		if Text and type(Text.families) == "table" and Text.families[key] then
			return true
		end
		return if catalog or Text then false else nil
	end
end

local function icons_env(): any
	local icons = optional("./local_icons")
	return function(_lib: string, names: { string }): boolean?
		if not icons then
			return nil
		end
		for _, name in names do
			if icons[name] == nil then
				return false
			end
		end
		return true
	end
end

-- Lane 09's font store, when present: bundled font files by url.
local function font_bundle(d: any): { any }?
	local TypeFonts = optional("./type_fonts")
	if not TypeFonts or type(TypeFonts.bundle) ~= "function" then
		return nil
	end
	local ok, bundle = pcall(TypeFonts.bundle, d.did, d.doc)
	return if ok and type(bundle) == "table" then bundle else nil
end

-- Lane 09's per-style decisions on font bytes that stay in the Lab, kept
-- apart: a licence that restricts embedding (the stored file's own
-- permission, TypeFonts.embeddable, never the document's metadata) and a
-- style the person explicitly left out (`bundle = false` on an installable
-- face). ({ [url in the file format copy] = why }, { [store key] = true }) for each,
-- licence first. A style without a stored file is left to the missing check.
local function font_withheld(d: any): (any, any)
	local held = { urls = {}, keys = {} }
	local excluded = { urls = {}, keys = {} }
	local TypeFonts = optional("./type_fonts")
	if not TypeFonts or type(TypeFonts.embeddable) ~= "function" or type(TypeFonts.key_for) ~= "function"
		or type(d.doc) ~= "table" or type(d.doc.fonts) ~= "table" then
		return held, excluded
	end
	for _, fam in d.doc.fonts do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			local okk, k = pcall(TypeFonts.key_for, d.did, st, nil)
			if type(st) == "table" and okk and type(k) == "string" then
				local oke, why, allowed = pcall(TypeFonts.embeddable, k)
				if oke and why ~= "missing" and (allowed ~= true or st.bundle == false) then
					local into = if allowed == true then excluded else held
					into.keys[k] = true
					local url = st.url
					if type(TypeFonts.design_file_fonts) == "function" then
						local okp, pf = pcall(TypeFonts.design_file_fonts, { { name = fam.name, styles = { st } } })
						if okp and type(pf) == "table" and pf[1] then
							url = pf[1].styles[1].url
						end
					end
					if type(url) == "string" then
						into.urls[url] = if allowed == true then "Left out of copies by choice"
							else (if type(why) == "string" then why else "Restricted licence: not bundled")
					end
				end
			end
		end
	end
	-- a face both restricted and opted out counts as restricted
	for k in held.keys do
		excluded.keys[k] = nil
	end
	for url in held.urls do
		excluded.urls[url] = nil
	end
	return held, excluded
end
M.font_withheld = font_withheld

-- The stored file of lane 09's bundle for a face of the copy's `fonts`
-- (Deps.font_faces, either form): the file at the face's url, else the one
-- of the same family, slant and weight, else, for a face written with a
-- weight pair (a variable face), the only one whose weight lies inside it.
-- `usable(b)` filters the candidates.
local function face_file(face: any, bundle: { any }, usable: ((any) -> boolean)?): any
	for _, b in bundle do
		if b.path == face.url and (usable == nil or usable(b)) then
			return b
		end
	end
	local inside, n = nil, 0
	for _, b in bundle do
		if (usable == nil or usable(b)) and b.family == face.name and (b.italic == true) == (face.italic == true) then
			local w = tonumber(b.weight) or 400
			if w == face.weight then
				return b
			end
			if face.range ~= nil and w >= face.range[1] and w <= face.range[2] then
				inside, n = b, n + 1
			end
		end
	end
	return if n == 1 then inside else nil
end

function M.env(z: any, d: any, data: any, archive: boolean, packed: any, assets: { any }?): any
	local row = project(d.did)
	local st = state(z, d.did)
	local font_files, files = {}, {}
	for _, a in assets or {} do
		if type(a) == "table" and type(a.name) == "string" then
			files[a.name] = true
		end
		if type(a) == "table" and type(a.name) == "string" and (a.font ~= nil or a.name:match("^fonts/")) then
			font_files[a.name] = true
		end
	end
	local bundle = font_bundle(d)
	for _, face in Deps.font_faces(if type(data) == "table" then data.fonts else nil) do
		if bundle and face_file(face, bundle) then
			font_files[face.url] = true
		end
	end
	local materialized = {}
	for _, n in (if type(d.doc) == "table" then U.list(d.doc.children) else {}) do
		if type(n) == "table" and type(n.linked) == "table" and n.linked.lid ~= nil then
			materialized[n.linked.lid] = true
		end
	end
	return {
		materialized = materialized,
		sources = decode(z, row and row.sources, {}),
		links = Images.links(d.did),
		packed = function(url: string): boolean
			if type(packed) ~= "function" then
				return false
			end
			local ok, text = pcall(packed, url)
			return ok and type(text) == "string"
		end,
		fonts = fonts_env(),
		icons = icons_env(),
		font_files = font_files,
		libraries = if type(d.doc) == "table" and type(d.doc.libraries) == "table" then d.doc.libraries else {},
		accepted = st.accepted,
		archive = archive,
		files = files,
	}
end

local function trimmed(items: { any }): { any }
	local out = {}
	for _, e in items do
		table.insert(out, {
			key = e.key, kind = e.kind, ref = e.ref, uri = e.uri, status = e.status, severity = e.severity,
			fixes = e.fixes, accepted = e.accepted, uses = e.uses, count = e.count, lid = e.lid, reason = e.reason,
			available = e.available,
		})
	end
	return out
end

-- Font files from lane 09 go into the ZIP; only this export copy names
-- their relative paths. The stored design keeps its font store urls.
local function bundle_fonts(d: any, data: any, result: any): boolean
	local TypeFonts = optional("./type_fonts")
	if TypeFonts and type(TypeFonts.export_design_file) == "function" then
		return false -- lane 09 packages its fonts in the export itself
	end
	local bundle = font_bundle(d)
	if not bundle or type(data.fonts) ~= "table" then
		return false
	end
	local rewritten, added = false, {}
	local function usable(b: any): boolean
		return type(b.path) == "string" and Deps.safe(b.path) and type(b.base64) == "string"
	end
	local faces, complete = Deps.font_faces(data.fonts)
	if not complete then
		-- more faces than a scan reads: no path in the copy is rewritten and
		-- no file added for part of the list (the check reports the rest as
		-- not checked)
		return false
	end
	for _, face in faces do
		local b = face_file(face, bundle, usable)
		if b then
			if face.url ~= b.path and not Deps.safe(face.url) then
				face.entry.url = b.path -- the entry in the copy's data, flat or grouped
				face.url = b.path
				rewritten = true
			end
			if not added[b.path] and face.url == b.path then
				added[b.path] = true
				table.insert(result.assets, { name = b.path, base64 = b.base64, font = true })
			end
		end
	end
	return rewritten
end

-- Depth of `M.quick` calls: inside one the visual comparison is skipped.
local quick = 0

local function without_motion(doc: any): any
	if type(doc) ~= "table" or type(doc.zeron) ~= "table" or doc.zeron.motion == nil then
		return doc
	end
	local out = table.clone(doc)
	local zb = table.clone(doc.zeron)
	zb.motion = nil
	out.zeron = if next(zb) ~= nil then zb else nil
	return out
end

local function attach(z: any, d: any, result: any, archive: boolean, packed: any, plain: (() -> string)?)
	local data = decode(z, result.text, nil)
	if type(data) ~= "table" then
		error("the export is not a design file")
	end
	local row = project(d.did)
	local passthrough = row ~= nil and row.original ~= "" and result.text == row.original
	if archive then
		result.assets = result.assets or {}
		if bundle_fonts(d, data, result) then
			result.text = require("./files").write(data)
			passthrough = false
		end
	end
	-- Restricted font bytes never travel, nor faces the person left out,
	-- whatever put them in the copy (a forged `bundle`, missing metadata,
	-- another lane's writer).
	local held, excluded = font_withheld(d)
	if type(result.assets) == "table" and (next(held.keys) ~= nil or next(excluded.keys) ~= nil) then
		local kept, dropped = {}, { held = 0, excluded = 0 }
		for _, a in result.assets do
			local name = type(a) == "table" and a.name
			local key = type(a) == "table" and type(a.font) == "string" and a.font
			local which = nil
			if type(a) == "table" then
				if (type(name) == "string" and held.urls[name]) or (key and held.keys[key]) then
					which = "held"
				elseif (type(name) == "string" and excluded.urls[name]) or (key and excluded.keys[key]) then
					which = "excluded"
				end
			end
			if which then
				dropped[which] += 1
			else
				table.insert(kept, a)
			end
		end
		if dropped.held + dropped.excluded > 0 then
			result.assets = kept
			result.warnings = result.warnings or {}
			if dropped.held > 0 then
				table.insert(result.warnings, `{dropped.held} restricted font files left out of the copy`)
			end
			if dropped.excluded > 0 then
				table.insert(result.warnings, `{dropped.excluded} font files left out of the copy as chosen`)
			end
		end
	end
	-- motion: what the copy carries, and the companion file of a ZIP
	local cur, motion_why, motion_dropped = motion_copy(d)
	local in_text = if type(data.zeron) == "table" then data.zeron.motion else nil
	local motion_dep = nil
	if motion_why then
		motion_dep = { kind = "motion", ref = "timeline", key = M.MOTION_KEY, status = "unreadable", severity = "error",
			fixes = { "accept" }, reason = motion_why }
	else
		if archive and (cur ~= nil or in_text ~= nil) then
			result.assets = result.assets or {}
			table.insert(result.assets, { name = M.MOTION_FILE, text = z.json.encode({ v = 1, motion = cur or false }) })
		end
		local carried = cur == nil or archive or not passthrough
		if passthrough and not archive then
			local was = if in_text ~= nil then (motion_normal(in_text)) else nil
			carried = motion_hash(if has_tracks(was) then was else nil) == motion_hash(cur)
		end
		if not carried then
			motion_dep = { kind = "motion", ref = "timeline", key = M.MOTION_KEY, status = "omitted", severity = "error",
				fixes = { "accept" },
				reason = "this design file goes back unchanged from its file; save a project ZIP, or edit the design, to include it" }
		elseif cur ~= nil then
			local n = 0
			for _ in cur.tracks do
				n += 1
			end
			motion_dep = { kind = "motion", ref = "timeline", key = M.MOTION_KEY, status = "bundled", severity = "ok", fixes = {}, count = n }
		end
	end
	if motion_dropped > 0 then
		result.warnings = result.warnings or {}
		table.insert(result.warnings, `{motion_dropped} motion {if motion_dropped == 1 then "track" else "tracks"} for layers no longer in the design left out`)
	end
	local env = M.env(z, d, data, archive, packed, result.assets)
	env.font_restricted = held.urls
	env.font_excluded = excluded.urls
	local deps = Deps.classify(Deps.scan(data), env)
	if motion_dep then
		if motion_dep.severity ~= "ok" and env.accepted[motion_dep.key] then
			motion_dep.accepted, motion_dep.severity = true, "ok"
		end
		table.insert(deps, motion_dep)
		if motion_dep.status ~= "bundled" then
			result.warnings = result.warnings or {}
			table.insert(result.warnings, "Motion not saved in this copy: " .. motion_dep.reason)
		end
	end
	local summary = Deps.summary(deps)
	local report
	if passthrough then
		report = Fid.report(nil, nil, { passthrough = true })
	else
		local base = M.baseline(z, d.did)
		if base then
			-- A ZIP renames library shaders and pictures to its own folders:
			-- compare the document as a plain design file would write it.
			local compare = data
			if archive and plain then
				local ok, text = pcall(plain)
				compare = if ok then decode(z, text, data) else data
			end
			base, compare = without_motion(base), without_motion(compare)
			local sem = Fid.semantic(base, compare)
			local vis = nil
			if quick == 0 and #result.text <= M.VISUAL_MAX then
				vis = Fid.visual(base, compare, sem, {
					DesignFile = DesignFile, Resolve = require("./resolve"), Layout = require("./layout"), copy = U.deep_copy,
				})
			end
			report = Fid.report(sem, vis)
		else
			report = { status = "new", edits = 0, losses = {}, lines = {} }
		end
	end
	if not passthrough and motion_why == nil and (cur ~= nil or in_text ~= nil) then
		local out = table.clone(data)
		local zb = if type(out.zeron) == "table" then table.clone(out.zeron) else {}
		zb.motion = cur
		out.zeron = if next(zb) ~= nil then zb else nil
		result.text = require("./files").write(out)
	end
	local files = {}
	for _, f in result.assets or {} do
		local entry = { name = f.name, key = f.key }
		if type(f.text) == "string" then
			entry.sha256, entry.size = Deps.sha256(f.text), #f.text
		elseif type(f.base64) == "string" then
			entry.sha256_base64 = Deps.sha256(f.base64)
			entry.font = if type(f.font) == "string" then f.font else nil
		elseif type(f.font) == "string" then
			-- lane 09: the archive writer reads the bytes from the font store
			entry.font = f.font
			-- lane 09's API first (its faces live in type_font_files), then
			-- the older store
			local TypeFonts = optional("./type_fonts")
			local data = nil
			if TypeFonts and type(TypeFonts.get) == "function" then
				local ok, face = pcall(TypeFonts.get, f.font)
				data = if ok and type(face) == "table" and type(face.base64) == "string" then face.base64 else nil
			end
			if not data then
				local ok, rows = pcall(sql.query, "SELECT data FROM fonts WHERE key = ?", { f.font })
				data = if ok and rows[1] and type(rows[1].data) == "string" then rows[1].data else nil
			end
			if data then
				entry.sha256_base64 = Deps.sha256(data)
			end
		end
		table.insert(files, entry)
	end
	if archive then
		local manifest = Deps.manifest(deps, files, {
			design = d.name, document = { sha256 = Deps.sha256(result.text), size = #result.text },
			report = { status = report.status, edits = report.edits, losses = #report.losses },
		})
		table.insert(result.assets, { name = M.MANIFEST, text = z.json.encode(manifest) })
	end
	result.warnings = result.warnings or {}
	local notes = {}
	if summary.error > 0 then
		table.insert(notes, `{summary.error} {if summary.error == 1 then "dependency needs" else "dependencies need"} repair`)
	end
	if #report.losses > 0 then
		table.insert(notes, `{#report.losses} {if #report.losses == 1 then "loss" else "losses"} since import`)
	end
	for i = #notes, 1, -1 do
		table.insert(result.warnings, 1, notes[i])
	end
	result.check = {
		did = d.did, version = d.version, archive = archive, passthrough = passthrough,
		deps = trimmed(deps), summary = summary, report = report, files = files,
		blocking = summary.error + #report.losses,
	}
end

-- The one overwrite rule for every caller (export gate, autosave, agents):
-- true only for a check that ran and found nothing to repair or lose.
-- Anything else, a missing check included, refuses.
-- Runs `fn` (an export) with the cheap check: dependencies and the
-- semantic loss report, no visual comparison. For autosave.
function M.quick<T>(fn: () -> T): T
	quick += 1
	local ok, res = pcall(fn)
	quick -= 1
	if not ok then
		error(res, 0)
	end
	return res
end

function M.allows(check: any): boolean
	return type(check) == "table" and check.error == nil and type(check.blocking) == "number" and check.blocking == 0
end

-- What the design's companions are: every picture and lane 09 font link
-- (url and store key) and the imported companion texts, so a change that
-- keeps the count and the version (a re-link, a reload with new bytes, a
-- companion rewritten in place) is never served from the cache. Large
-- texts are fingerprinted by length and their two ends.
local function companions_key(did: string): string
	local pairs_ = {}
	local row = project(did)
	for _, k in { "sources", "original" } do
		local t = row and row[k]
		if type(t) == "string" then
			table.insert(pairs_, `p\0{k}\0{#t}\0{if #t <= 262144 then Deps.sha256(t)
				else Deps.sha256(string.sub(t, 1, 65536) .. string.sub(t, -65536))}`)
		end
	end
	for url, key in Images.links(did) do
		table.insert(pairs_, `i\0{url}\0{tostring(key)}`)
	end
	local TypeFonts = optional("./type_fonts")
	if TypeFonts and type(TypeFonts.links) == "function" then
		local ok, fl = pcall(TypeFonts.links, did)
		for url, key in (if ok and type(fl) == "table" then fl else {}) do
			table.insert(pairs_, `f\0{url}\0{tostring(key)}`)
		end
	end
	table.sort(pairs_)
	return Deps.sha256(table.concat(pairs_, "\n"))
end

function M.wrap(raw: any): any
	return function(z, d, archive, packed)
		local okr, mraw = pcall(motion_raw, d.did)
		local mkey = if okr and type(mraw) == "string" then Deps.sha256(mraw) else ""
		local key = `{d.version}:{archive and 1 or 0}:{rev[d.did] or 0}:{companions_key(d.did)}:{mkey}:{if quick > 0 then 1 else 0}`
		local hit = cache[d.did]
		if hit and hit.key == key and os.time() - hit.at <= M.CACHE_S then
			return U.deep_copy(hit.result)
		end
		local fd = M.publishable(d)
		local result = raw(z, fd, archive, packed)
		local ok, err = pcall(attach, z, d, result, archive == true, packed, function(): string
			return raw(z, fd, false, packed).text
		end)
		if not ok or type(result.check) ~= "table" or type(result.check.blocking) ~= "number" then
			-- Fail closed: an export nobody could check must not pass as clean.
			local why = if ok then "no check result" else tostring(err)
			result.warnings = result.warnings or {}
			table.insert(result.warnings, 1, "Export check failed: " .. why)
			result.check = { did = d.did, version = d.version, archive = archive == true, error = why, blocking = 1, deps = {},
				summary = Deps.summary({}), files = {},
				report = { status = "unknown", edits = 0, losses = {}, lines = { "The export could not be checked" }, tones = { "loss" } } }
			return result
		end
		cache[d.did] = { key = key, at = os.time(), result = U.deep_copy(result) }
		return result
	end
end

-- ── repairs ─────────────────────────────────────────────────────────────

local function kind_of(url: string, given: any): string
	if given == "shader" or given == "script" or given == "image" then
		return given
	end
	if url:lower():match("%.glsl$") then
		return "shader"
	elseif url:lower():match("%.js$") then
		return "script"
	end
	return "image"
end

local function set_source(z: any, did: string, url: string, text: string?)
	local row = project(did)
	local sources = decode(z, row and row.sources, {})
	sources[url] = text
	local encoded = if next(sources) == nil then "{}" else z.json.encode(sources)
	if row then
		sql.exec(("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET sources = ? WHERE did = ?"), { encoded, did })
	else
		sql.exec(("INSERT INTO " .. SavedNames.PROJECTS_TABLE .. " (did, original, sources) VALUES (?, ?, ?)"), { did, "", encoded })
	end
end

local function set_link(did: string, url: string, key: string?)
	if key then
		Images.link(did, url, key)
	else
		Images.links(did) -- makes the table
		sql.exec("DELETE FROM image_links WHERE did = ? AND url = ?", { did, url })
	end
end

local function revert(z: any, did: string, step: any)
	if step.op == "link" then
		set_link(did, step.url, if step.prev then step.prev else nil)
	elseif step.op == "source" then
		set_source(z, did, step.url, if step.prev then step.prev else nil)
	elseif step.op == "accept" then
		return step.prev
	end
	return nil
end

-- `args`: { action = relink|accept|unaccept|undo, url?, kind?, key?, text?, dep? }.
-- Returns { done = what happened, images = true when pictures changed }.
function M.repair(z: any, d: any, args: any): any
	local action = args.action
	local st = state(z, d.did)
	if not st.exists then
		st.baseline = ""
	end
	local did = d.did
	local out = { action = action }
	if action == "relink" then
		local url = args.url
		assert(type(url) == "string" and url ~= "" and #url <= 512, "bad_params: relink needs the url as the document names it")
		assert(not url:lower():match("^https?://"), "bad_params: remote urls stay remote")
		local kind = kind_of(url, args.kind)
		if kind == "image" then
			local key = args.key
			assert(type(key) == "string" and Images.get((key:gsub("^img:", ""))), "bad_params: store the picture with image_put, then pass its key")
			key = key:gsub("^img:", "")
			local prev = (Images.links(did)[url] or ""):match("^img:(.+)$")
			set_link(did, url, key)
			table.insert(st.undo, { op = "link", url = url, prev = prev or false })
			out.images = true
		else
			local text = args.text
			assert(type(text) == "string" and #text <= M.TEXT_MAX, "bad_params: relink a shader or script with its text, up to 1 MiB")
			assert(Deps.safe(url), "bad_params: only relative companion paths can be relinked")
			local row = project(did)
			local prev = decode(z, row and row.sources, {})[url]
			set_source(z, did, url, text)
			table.insert(st.undo, { op = "source", url = url, prev = prev or false })
		end
		out.done = `Relinked {url}`
	elseif action == "accept" or action == "unaccept" then
		local key = args.dep
		assert(type(key) == "string" and #key <= 600 and key:find(":", 1, true), "bad_params: accept needs dep, the dependency key kind:ref")
		local prev = st.accepted[key] == true
		st.accepted[key] = if action == "accept" then true else nil
		table.insert(st.undo, { op = "accept", key = key, prev = prev })
		out.done = if action == "accept" then "Accepted" else "Restored"
	elseif action == "undo" then
		local step = table.remove(st.undo)
		assert(step, "bad_params: nothing to undo")
		if step.op == "accept" then
			st.accepted[step.key] = if step.prev then true else nil
		else
			revert(z, did, step)
			out.images = step.op == "link"
		end
		out.done = "Undone"
		out.undone = step
	else
		error("bad_params: action is relink, accept, unaccept or undo", 0)
	end
	while #st.undo > M.UNDO_MAX do
		table.remove(st.undo, 1)
	end
	store(z, did, st)
	bump(did)
	out.undo = #st.undo
	return out
end

function M.undo_depth(z: any, did: string): number
	return #state(z, did).undo
end

return M
