--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 26 integration check on lane 30's offline host (acceptance30): the
-- assembled service.luau booted with the real engine/designs.luau (commit,
-- steps, undo, redo), the real file_reload (lane 03 + 26's delta v2), lane
-- 23's design_timeline tool and the extensions as the build indexes them
-- (09's Designs hooks and 26's install). Only SQLite is lane 30's fake.
-- Copy to acceptance30/cases/ in a private copy of the harness; see
-- tests/file_check/acc30_run.sh. Synthetic design file fixture, no customer content.
local L = require("../lib")
local T, H = L.T, L.H
T.suite = "p26_reload_motion"

local ROOT = "../plugin/" -- requires from cases/ (lib.luau uses ./plugin/ from the top)
local h = L.boot()
local Designs = require(ROOT .. "engine/designs")
local J = H.json
local db = h.db_state

-- The one emulation this case adds: lane 30's fake SQLite has no LIKE, and
-- lane 09's type_fonts migration (run on the reload's font-link move) asks
-- `SELECT ... FROM fonts WHERE key LIKE 'doc-%' AND key NOT LIKE '%-s'`.
-- A SELECT whose WHERE has `col [NOT] LIKE 'literal'` conditions runs
-- without them, then filters rows with the literal as a pattern (% only).
local LIKES = 0
do
	local run0 = db.run
	db.run = function(sql: string, params: any?): any
		local cols, t, where = string.match(sql, "^%s*SELECT%s+(.-)%s+FROM%s+([%w_]+)%s+WHERE%s+(.+)$")
		if not (where and string.find(where, " LIKE '", 1, true)) then
			return run0(sql, params)
		end
		LIKES += 1
		local rest, likes = {}, {}
		for c in (where .. " AND "):gmatch("(.-)%s+AND%s+") do
			local col, neg, lit = string.match(c, "^%s*([%w_]+)%s+(N?O?T?)%s*LIKE%s+'([^']*)'%s*$")
			if col then
				local pieces = {}
				for piece in (lit .. "%"):gmatch("(.-)%%") do
					table.insert(pieces, (piece:gsub("[%^%$%(%)%.%[%]%*%+%-%?]", "%%%0")))
				end
				table.insert(likes, { col, "^" .. table.concat(pieces, ".*") .. "$", neg ~= "" })
			else
				table.insert(rest, c)
			end
		end
		local base = `SELECT * FROM {t}` .. (if #rest > 0 then " WHERE " .. table.concat(rest, " AND ") else "")
		local out = {}
		for _, r in run0(base, params) do
			local keep = true
			for _, l in likes do
				local hit = type(r[l[1]]) == "string" and string.match(r[l[1]], l[2]) ~= nil
				if hit == l[3] then keep = false end
			end
			if keep then
				local row = {}
				for name in cols:gmatch("[^,%s]+") do
					row[name] = r[name]
				end
				table.insert(out, row)
			end
		end
		return out
	end
end

local function q(sql: string, params: any?): { any }
	return db.run(sql, params or {})
end

-- ── fixture ───────────────────────────────────────────────────────────────
local function file_fields(extra: any?): string
	local kids = {
		{ type = "rectangle", id = "mover", x = 10, y = 10, width = 20, height = 20, fill = "#ff0000" },
		{ type = "rectangle", id = "a/b", x = 40, y = 10, width = 20, height = 20, fill = "#00ff00" }, -- a Lab id that changes with the document
		{ type = "rectangle", id = "other", x = 70, y = 10, width = 20, height = 20, fill = "#0000ff" },
	}
	for _, l in extra or {} do
		table.insert(kids, l)
	end
	return J.encode({ version = "2.6", children = { { type = "frame", id = "page", width = 200, height = 100, children = kids } } })
end
local TEXT = file_fields()
local CHANGED = file_fields({ { type = "rectangle", id = "added", x = 120, y = 10, width = 5, height = 5, fill = "#333333" } })
local function motion(duration: number, xend: number): any
	return { v = 1, duration = duration, loop = true, ease = "out", tracks = {
		mover = { x = { { t = 0, v = 0 }, { t = duration, v = xend } } },
		["a/b"] = { opacity = { { t = 0, v = 0 }, { t = duration, v = 1 } } },
	} }
end
local M0, MA = motion(1000, 10), motion(2222, 22)
local function companion(m: any): any
	return { { url = "zeron-motion.json", data = J.encode({ v = 1, motion = m }) } }
end

local function lab_id(did: string, design_file_id: string): string?
	for _, n in L.doc(h, did).children[1].children do
		local st = n[SavedNames.KEY]
		if (type(st) == "table" and st.id == design_file_id) or (n.id == design_file_id and not (type(st) == "table" and st.id)) then
			return n.id
		end
	end
	return nil
end
local function timeline(did: string): any
	local r = H.tool(h, "design_timeline", { did = did })
	return J.decode(r.data), r.revision
end
-- plays `want` (file-keyed) on the design's current layers; returns ok, why
local function plays(did: string, want: any): (boolean, string)
	local got = timeline(did)
	if got.duration ~= want.duration then
		return false, `duration {tostring(got.duration)} want {want.duration}`
	end
	for pid, tr in want.tracks do
		local id = lab_id(did, pid)
		if not id or not got.tracks[id] then
			return false, `no track for {pid} on {tostring(id)}`
		end
		for prop, keys in tr do
			local g = got.tracks[id][prop]
			if not g or g[#g].v ~= keys[#keys].v then
				return false, `{pid}.{prop} differs`
			end
		end
	end
	return true, "ok"
end
local function step_rows(did: string): { any }
	local rows = q("SELECT seq, label, at, done FROM steps WHERE did = ?", { did })
	table.sort(rows, function(a, b) return a.seq < b.seq end)
	return rows
end
local function notes(did: string): { any }
	local ok, rows = pcall(q, ("SELECT seq, at FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ?"), { did })
	return if ok then rows else {}
end
local function events_for(did: string, name: string): number
	local n = 0
	for _, e in h.events do
		if e.name == name and type(e.data) == "table" and e.data.did == did then
			n += 1
		end
	end
	return n
end

-- 09's TypeFonts.bind is looked up on every hooked call: count it
local TypeFonts = require(ROOT .. "engine/type_fonts")
local binds = 0
if type(TypeFonts.bind) == "function" then
	local bind0 = TypeFonts.bind
	TypeFonts.bind = function(...)
		binds += 1
		return bind0(...)
	end
end

local S: any = {}

T.check({ "150" }, "import: motion from the companion, keyed by the import's Lab ids", function()
	local r = H.call(h, "import", { format = SavedNames.KEY, text = TEXT, name = "Reload motion", assets = companion(M0) })
	T.ok(type(r) == "table" and type(r.did) == "string", "import returned a did: " .. T.json(r))
	S.did = r.did
	S.old_ab = T.ok(lab_id(S.did, "a/b"), "a/b imported")
	T.ok(S.old_ab ~= "a/b", "a/b got a Lab id: " .. S.old_ab)
	local ok, why = plays(S.did, M0)
	T.ok(ok, "plays M0: " .. why)
	return `did {S.did}, a/b -> {S.old_ab}`
end)

T.check({ "150" }, "file_reload of a changed file: the file's motion on the new ids, a real undo step and its note", function()
	T.ok(S.did, "imported")
	local before = step_rows(S.did)
	local r = H.call(h, "file_reload", { did = S.did, text = CHANGED, assets = companion(MA) })
	T.eq(type(r.motion) == "table" and r.motion.status, "replaced", "motion status (" .. T.json(r.motion) .. ")")
	S.new_ab = T.ok(lab_id(S.did, "a/b"), "a/b after reload")
	T.ok(S.new_ab ~= S.old_ab, `a/b changed Lab id ({S.old_ab} -> {S.new_ab})`)
	T.ok(lab_id(S.did, "added") ~= nil, "the added layer is there")
	local ok, why = plays(S.did, MA)
	T.ok(ok, "plays MA: " .. why)
	local tl = timeline(S.did)
	T.ok(tl.tracks[S.old_ab] == nil, "no track left on the old a/b id")
	local rows = step_rows(S.did)
	local last = rows[#rows]
	T.ok(last and last.label == "Reload from disk" and last.done == 1 and #rows == #before + 1, "the reload made one step: " .. T.json(rows))
	local n = notes(S.did)
	T.ok(#n == 1 and n[1].seq == last.seq and n[1].at == last.at, `note at the step's seq and time: notes {T.json(n)}, step {T.json(last)}`)
	S.seq = last.seq
	return `step seq {last.seq} at {last.at}; steps {#rows}`
end)

T.check({ "150" }, "undo (service call): layers, ids and motion as before the reload; 09's and 26's hooks both run", function()
	T.ok(S.seq, "reloaded")
	local b0, e0 = binds, events_for(S.did, "timeline")
	local c = H.call(h, "undo", { did = S.did })
	T.eq(c.label, "Reload from disk", "undone step")
	T.ok(lab_id(S.did, "added") == nil, "added layer gone")
	T.eq(lab_id(S.did, "a/b"), S.old_ab, "a/b back on its old Lab id")
	local ok, why = plays(S.did, M0)
	T.ok(ok, "plays M0: " .. why)
	T.ok(timeline(S.did).tracks[S.new_ab] == nil, "no track left on the new a/b id")
	local row = nil
	for _, r in step_rows(S.did) do
		if r.seq == S.seq then row = r end
	end
	T.ok(row and row.done == 0, "the reload's step is undone in the steps table")
	T.ok(binds > b0, "09's TypeFonts.bind ran on undo")
	T.ok(events_for(S.did, "timeline") > e0, "a timeline event told open editors")
	return `binds +{binds - b0}`
end)

T.check({ "150" }, "redo: the file's motion on the new ids", function()
	local c = H.call(h, "redo", { did = S.did })
	T.eq(c.label, "Reload from disk", "redone step")
	T.eq(lab_id(S.did, "a/b"), S.new_ab, "a/b on the reloaded Lab id")
	local ok, why = plays(S.did, MA)
	T.ok(ok, "plays MA: " .. why)
end)

T.check({ "150" }, "a motion edit after the reload (design_timeline) survives undo and redo, on the right ids", function()
	local doc, rev = timeline(S.did)
	doc.duration = 7777
	H.tool(h, "design_timeline", { did = S.did, data = J.encode(doc), expected = rev })
	T.eq(timeline(S.did).duration, 7777, "edit stored")
	H.call(h, "undo", { did = S.did })
	local tl = timeline(S.did)
	T.eq(tl.duration, 7777, "edit kept through undo")
	T.ok(tl.tracks[S.old_ab] ~= nil and tl.tracks[S.new_ab] == nil, "a/b track followed back to " .. S.old_ab)
	H.call(h, "redo", { did = S.did })
	tl = timeline(S.did)
	T.eq(tl.duration, 7777, "edit kept through redo")
	T.ok(tl.tracks[S.new_ab] ~= nil and tl.tracks[S.old_ab] == nil, "a/b track followed forward to " .. S.new_ab)
end)

T.check({ "150" }, "after a restart (held designs dropped, read back from the database)", function()
	-- a fresh Design for a clean before/after
	local r = H.call(h, "import", { format = SavedNames.KEY, text = TEXT, name = "Restart", assets = companion(M0) })
	local did = r.did
	H.call(h, "file_reload", { did = did, text = CHANGED, assets = companion(MA) })
	L.forget_all()
	H.call(h, "undo", { did = did })
	local ok, why = plays(did, M0)
	T.ok(ok, "undo after restart plays M0: " .. why)
	L.forget_all()
	H.call(h, "redo", { did = did })
	ok, why = plays(did, MA)
	T.ok(ok, "redo after restart plays MA: " .. why)
	S.restart_did = did
end)

T.check({ "150" }, "a dropped redo branch: the step that takes the seq never gets the reload's motion", function()
	local did = S.restart_did
	T.ok(did, "restart check ran")
	local rows = step_rows(did)
	local seq = rows[#rows].seq
	H.call(h, "undo", { did = did })
	local ok = plays(did, M0)
	T.ok(ok, "undone")
	L.exec(h, did, [[Update(Get("mover"), { x = 33 })]], "Move")
	rows = step_rows(did)
	T.ok(rows[#rows].seq == seq and rows[#rows].label ~= "Reload from disk", "the new step took the seq: " .. T.json(rows[#rows]))
	H.call(h, "undo", { did = did })
	local ok2, why2 = plays(did, M0)
	T.ok(ok2, "motion untouched by undo of that step: " .. why2)
	for _, n in notes(did) do
		T.ok(n.seq ~= seq, "the stale note is gone")
	end
	H.call(h, "redo", { did = did })
	local ok3, why3 = plays(did, M0)
	T.ok(ok3, "and by its redo: " .. why3)
end)

T.check({ "150" }, "a commit that raises: the error reaches the caller, nothing left for the temporary design, motion not moved", function()
	local r = H.call(h, "import", { format = SavedNames.KEY, text = TEXT, name = "Commit raises", assets = companion(M0) })
	local did = r.did
	local commit0 = Designs.commit
	Designs.commit = function(d, label, ...)
		if label == "Reload from disk" then
			error("database is locked", 0)
		end
		return commit0(d, label, ...)
	end
	local ok, err = pcall(H.call, h, "file_reload", { did = did, text = CHANGED, assets = companion(MA) })
	Designs.commit = commit0
	T.ok(not ok and string.find(tostring(err), "database is locked", 1, true), "error reached the caller: " .. tostring(err))
	local live = {}
	for _, row in q("SELECT did FROM designs") do
		live[row.did] = true
	end
	for _, t in { "design_timeline", SavedNames.MOTION_TABLE, (SavedNames.MOTION_STEPS_TABLE) } do
		for _, row in q(`SELECT did FROM {t}`) do
			T.ok(live[row.did], `{t} row for {row.did} belongs to a design that exists`)
		end
	end
	local raw = q("SELECT data FROM design_timeline WHERE did = ?", { did })[1]
	T.ok(raw and J.decode(raw.data).duration == M0.duration, "the design's own motion is as it was")
end)

T.check({ "150" }, "hooks: Designs.undo and Designs.redo carry both 09's and 26's wrappers, installed once", function()
	local ext = require(ROOT .. "engine/parity_ext")
	T.ok(#ext.errors == 0, "no extension install errors: " .. T.json(ext.errors))
	local idx = require(ROOT .. "engine/parity_ext_index")
	local ids = {}
	for _, e in idx do
		if type(e) == "table" then table.insert(ids, tostring(e.id)) end
	end
	local s = table.concat(ids, ",")
	T.ok(string.find(s, "26-file-fidelity", 1, true) and string.find(s, "09", 1, true), "09 and 26 indexed: " .. s)
	return s .. `; LIKE shim served {LIKES} queries; TypeFonts.bind calls {binds}`
end)
