--!nonstrict
local SavedNames = require("./saved_names")
-- A design's text assets: the shaders, scripts, SVG, JSON and text files a
-- document refers to by relative path ("scripts/contours.js"), as the format's
-- ReadAsset / WriteAsset / EditAsset see them. They live in the plugin's
-- database per design, never on disk: no path here is ever opened.
--
--   Assets.read(store, path)                          -> text, version   (or error)
--   Assets.write(store, path, text, expected?, by?, held_paths?) -> version, path
--   Assets.edit(store, path, edits, expected?, by?, held_paths?) -> version, replaced
--   Assets.list(store)                                -> { {path, version, size, at} }
--   Assets.sources(did, base)                         -> {path = text} for export
--
-- `store` is a design's did (the database) or a snapshot of it (below).
-- `expected`: the version the caller read. A mismatch fails with
-- { conflict = true, version = current } and writes nothing. Version 0 is
-- a project file this store didn't write (a design file import's companion, or a
-- file another tool keeps in the project record); a missing file has no
-- version (expected = -1 asks for "must not exist").
-- `bundled:scripts/x.js` and `bundled:shaders/x.glsl` read the bundled
-- goodies (read only).
--
-- The project record (`design_projects.sources`, which a design project export
-- carries and other lanes' file tools edit) mirrors every write, and a
-- change made there by another tool is taken in as a new version.
--
-- Agent calls run inside zeron.eval, where nothing may wait on the
-- database: `snapshot(did)` loads everything first and the same calls work
-- on it; `flush(snap)` saves it after the call succeeded, before its commit
-- draws, and a failed call drops it.
--
-- Approvals: a program runs only when the SHA-256 of its text is approved
-- for the design. The person approves (Run, saving in the editor, making a
-- node: code_ops); bundled goodies are approved; an agent's own new text is
-- approved unless it is, or edits, a program nobody approved, or goes into
-- a file a held node runs. Imports, pastes and files changed by other tools
-- approve nothing.
local Designs = require("./designs")
local sha256 = require("./code_sha")
local sql = Designs.sql
local M = {}

M.MAX_BYTES = 1048576
M.EXTENSIONS = { glsl = true, frag = true, js = true, mjs = true, json = true, svg = true, txt = true, luau = true }
M.sha256 = sha256

local ready = false
local function schema()
	if ready then return end
	sql.exec("CREATE TABLE IF NOT EXISTS code_assets (did TEXT NOT NULL, path TEXT NOT NULL, text TEXT NOT NULL, version INTEGER NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (did, path))")
	sql.exec("CREATE TABLE IF NOT EXISTS code_trust (did TEXT NOT NULL, digest TEXT NOT NULL, state TEXT NOT NULL, by TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (did, digest))")
	sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.PROJECTS_TABLE .. " (did TEXT PRIMARY KEY, original TEXT, sources TEXT)"))
	ready = true
end

local function fail(msg, extra)
	local e = { asset_error = msg }
	for k, v in (extra or {}) do e[k] = v end
	error(e, 0)
end
M.fail = fail

-- The canonical spelling of a document-relative path, or nil and why.
function M.check_path(path)
	if type(path) ~= "string" or path == "" then return nil, "Give a relative path such as scripts/grid.js" end
	local p = string.gsub(path, "^%./", "")
	if #p > 256 then return nil, "Path is longer than 256 characters" end
	if string.find(p, "^%a[%w+.-]*:") then return nil, "Use a relative path without a scheme" end
	if string.sub(p, 1, 1) == "/" then return nil, "Use a relative path without a leading /" end
	if string.find(p, "\\", 1, true) or string.find(p, "%c") then return nil, "Path has a backslash or control character" end
	if string.find(p, "//", 1, true) or string.sub(p, -1) == "/" then return nil, "Path has an empty folder name" end
	for part in string.gmatch(p, "[^/]+") do
		if part == ".." then return nil, "Path cannot contain .." end
		if string.sub(part, 1, 1) == "." then return nil, "Hidden files and folders are not assets" end
	end
	local ext = string.match(p, "%.([%w]+)$")
	if not ext or not M.EXTENSIONS[string.lower(ext)] then
		return nil, "Assets are .glsl, .frag, .js, .mjs, .json, .svg, .txt or .luau files"
	end
	return p
end

local function canonical(path)
	local p, why = M.check_path(path)
	if not p then fail(why) end
	return p
end

-- JSON for the project record (zeron.json in the service, set by bind;
-- tests pass their own).
M.decode = function(_s) error("Assets.decode is not bound") end
M.encode = function(_v) error("Assets.encode is not bound") end
function M.bind(z)
	if z and z.json then
		M.decode = z.json.decode
		M.encode = z.json.encode
	end
end

-- ── the project record ────────────────────────────────────────────────

local function project_map(did)
	schema()
	local ok, rows = pcall(function() return sql.query(("SELECT sources FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did }) end)
	if not ok or not rows[1] then return {}, false end
	if type(rows[1].sources) ~= "string" or rows[1].sources == "" then return {}, true end
	local okj, map = pcall(M.decode, rows[1].sources)
	return if okj and type(map) == "table" then map else {}, true
end

-- The project's files by canonical path.
local function imported(did)
	local out = {}
	for url, text in (project_map(did)) do
		local p = type(url) == "string" and M.check_path(url)
		if p and type(text) == "string" then out[p] = text end
	end
	return out
end

-- Every write lands in the project record too, under the spelling it has.
local function mirror(did, p, text)
	local map, exists = project_map(did)
	local key = if map["./" .. p] ~= nil then "./" .. p else p
	if map[key] == text then return end
	map[key] = text
	local json = M.encode(map)
	if exists then
		sql.exec(("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET sources = ? WHERE did = ?"), { json, did })
	else
		sql.exec(("INSERT INTO " .. SavedNames.PROJECTS_TABLE .. " (did, original, sources) VALUES (?, ?, ?)"), { did, "", json })
	end
end

-- Bundled goodies by bundled links url.
local function goodie(url)
	local kind, name = string.match(url, ("^" .. SavedNames.ASSET_SCHEME .. "(%a+)/([%w%-_]+)%.%a+$"))
	if not kind then fail("Unknown bundled asset " .. url) end
	local id = if kind == "scripts" then "script/" .. name elseif kind == "shaders" then "shader/" .. name else nil
	local ok, catalog = pcall(function() return require("../catalog") end)
	if ok and id then
		for _, r in catalog do
			if r.id == id and r.body then
				return require("./pack/" .. r.body)
			end
		end
	end
	fail("No bundled asset " .. url)
end
M.goodie = goodie

-- ── stores: the database, or a snapshot of it for an agent call ───────

local function is_snap(x)
	return type(x) == "table" and x.snapshot == true
end
M.is_snapshot = is_snap

-- (text, version) of a path in the database, taking in a change another
-- tool made to the project record as the next version.
local function db_get(did, p)
	schema()
	local r = sql.query("SELECT text, version, at FROM code_assets WHERE did = ? AND path = ?", { did, p })[1]
	local imp = imported(did)[p]
	if r then
		if imp ~= nil and imp ~= r.text then
			local v = r.version + 1
			sql.exec("UPDATE code_assets SET text = ?, version = ?, at = ? WHERE did = ? AND path = ?", { imp, v, os.time(), did, p })
			return imp, v
		end
		return r.text, r.version
	end
	if imp ~= nil then return imp, 0 end
	return nil, nil
end

local function db_put(did, p, text, version)
	schema()
	sql.exec(
		"INSERT INTO code_assets (did, path, text, version, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(did, path) DO UPDATE SET text = excluded.text, version = excluded.version, at = excluded.at",
		{ did, p, text, version, os.time() }
	)
	mirror(did, p, text)
end

local function get(store, p)
	if is_snap(store) then
		local r = store.rows[p]
		if r then return r.text, r.version end
		return nil, nil
	end
	return db_get(store, p)
end

-- ── approvals ─────────────────────────────────────────────────────────

local trust_cache = {}
local function trust_map(did)
	local t = trust_cache[did]
	if t then return t end
	schema()
	t = {}
	for _, r in sql.query("SELECT digest, state FROM code_trust WHERE did = ?", { did }) do
		t[r.digest] = r.state
	end
	trust_cache[did] = t
	return t
end

-- "approved", "held" (met and not approved) or nil, for a digest.
function M.trust(store, digest)
	if is_snap(store) then
		return store.trust_new[digest] or store.trust[digest]
	end
	return trust_map(store)[digest]
end

local function set_trust(did, digest, state, by)
	local t = trust_map(did)
	if t[digest] == state then return end
	if state == "held" and t[digest] == "approved" then return end
	t[digest] = state
	sql.exec(
		"INSERT INTO code_trust (did, digest, state, by, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(did, digest) DO UPDATE SET state = excluded.state, by = excluded.by, at = excluded.at",
		{ did, digest, state, by or "person", os.time() }
	)
end

-- Approves a program's text (the person, the bundled library, a copy).
function M.approve(store, digest, by)
	if is_snap(store) then
		store.trust_new[digest] = "approved"
		store.trust_by[digest] = by
		return
	end
	set_trust(store, digest, "approved", by)
end
function M.approved(store, text)
	return type(text) == "string" and M.trust(store, sha256(text)) == "approved"
end

-- A program was met and not run (drawn held).
function M.note_held(did, digest)
	if did == nil then return end
	set_trust(did, digest, "held", "seen")
end

local function load_rows(did)
	local rows = {}
	for p, text in imported(did) do
		rows[p] = { text = text, version = 0 }
	end
	schema()
	for _, r in sql.query("SELECT path FROM code_assets WHERE did = ?", { did }) do
		local text, v = db_get(did, r.path)
		if text ~= nil then rows[r.path] = { text = text, version = v } end
	end
	return rows
end

-- Everything an agent call may read, loaded before it runs. `held_paths`:
-- files that held nodes run (an agent's write there approves nothing).
function M.snapshot(did, held_paths)
	return { snapshot = true, did = did, rows = load_rows(did), trust = table.clone(trust_map(did)), trust_new = {}, trust_by = {}, held_paths = held_paths or {} }
end

-- Digests of every project text nobody approved (an agent can't approve
-- an exact copy of one).
local function unapproved(snap)
	if snap.unapproved then return snap.unapproved end
	local out = {}
	for _, r in snap.rows do
		local d = sha256(r.text)
		if M.trust(snap, d) ~= "approved" then out[d] = true end
	end
	snap.unapproved = out
	return out
end

-- An agent's write approves its text when it authored it: not a copy of an
-- unapproved program, not an edit of one, and not into a file a held node
-- runs (that stays for the person to review).
local function agent_approval(snap, p, old_text, text)
	local d = sha256(text)
	local state = M.trust(snap, d)
	if state == "approved" or state == "held" then return end
	if old_text ~= nil and M.trust(snap, sha256(old_text)) ~= "approved" then return end
	if snap.held_paths and snap.held_paths[p] then return end
	if unapproved(snap)[d] then return end
	M.approve(snap, d, "agent")
end

-- ── the operations ────────────────────────────────────────────────────

function M.read(store, path)
	if type(path) == "string" and string.sub(path, 1, 9) == SavedNames.ASSET_SCHEME then
		return goodie(path), 0
	end
	local p = canonical(path)
	local text, v = get(store, p)
	if text ~= nil then return text, v end
	fail("No asset " .. p .. " in this design", { missing = true })
end

-- nil when missing.
function M.version(store, path)
	local p = M.check_path(path)
	if not p then return nil end
	local _, v = get(store, p)
	return v
end

-- The text for a path or nil (no error).
function M.try_read(store, path)
	local ok, text, v = pcall(M.read, store, path)
	if ok then return text, v end
	return nil
end

local listeners = {}
-- f(did, path, version) after every write that reaches the database
function M.on_write(f)
	table.insert(listeners, f)
end

local function check_expected(current, expected, p)
	if expected == nil then return end
	if type(expected) ~= "number" then fail("expectedVersion is a number") end
	if expected == -1 then
		if current ~= nil then fail(p .. " already exists", { conflict = true, version = current }) end
		return
	end
	if current ~= expected then
		fail(p .. " changed since version " .. tostring(expected) .. ". Read it again and retry.", { conflict = true, version = current })
	end
end

-- `by` = "agent" applies the agent rule; anything else approves nothing
-- (the person's approvals are made by the edit that asks to run them).
function M.write(store, path, text, expected, by, held_paths)
	if type(path) == "string" and string.sub(path, 1, 9) == SavedNames.ASSET_SCHEME then fail("Bundled assets are read only") end
	local p = canonical(path)
	if type(text) ~= "string" then fail("Asset text is a string") end
	if #text > M.MAX_BYTES then fail("Assets are at most 1 MiB") end
	if not utf8.len(text) then fail("Assets are UTF-8 text") end
	local old_text, current = get(store, p)
	check_expected(current, expected, p)
	local version = (current or 0) + 1
	if is_snap(store) then
		if by == "agent" then agent_approval(store, p, old_text, text) end
		store.rows[p] = { text = text, version = version, dirty = true }
		store.unapproved = nil
	else
		if by == "agent" then
			local snap = M.snapshot(store, held_paths)
			agent_approval(snap, p, old_text, text)
			for d in snap.trust_new do set_trust(store, d, "approved", "agent") end
		end
		db_put(store, p, text, version)
		for _, f in listeners do pcall(f, store, p, version) end
	end
	return version, p
end

-- Edits as the format's: { {find, replace, all?} } in order; each find matches
-- exactly once unless all; nothing is written when one doesn't.
function M.apply_edits(text, edits)
	if type(edits) ~= "table" or edits[1] == nil then fail("Give edits as a list of {find, replace}") end
	local replaced = 0
	for i, e in edits do
		if type(e) ~= "table" or type(e.find) ~= "string" or e.find == "" or type(e.replace) ~= "string" then
			fail("Edit " .. i .. " needs find and replace strings")
		end
		local count = 0
		local at = 1
		while true do
			local s, f = string.find(text, e.find, at, true)
			if not s then break end
			count += 1
			at = f + 1
		end
		if count == 0 then fail("Edit " .. i .. ": find text not found", { edit = i }) end
		if count > 1 and not e.all then fail("Edit " .. i .. ": find text matches " .. count .. " times; add context or set all", { edit = i }) end
		local out, pos = {}, 1
		while true do
			local s, f = string.find(text, e.find, pos, true)
			if not s then break end
			table.insert(out, string.sub(text, pos, s - 1))
			table.insert(out, e.replace)
			pos = f + 1
			if not e.all then break end
		end
		table.insert(out, string.sub(text, pos))
		text = table.concat(out)
		replaced += if e.all then count else 1
	end
	return text, replaced
end

function M.edit(store, path, edits, expected, by, held_paths)
	local p = canonical(path)
	local text, current = M.read(store, p)
	check_expected(current, expected, p)
	local new, replaced = M.apply_edits(text, edits)
	local v = M.write(store, p, new, current, by, held_paths)
	return v, replaced
end

function M.list(store)
	local rows = if is_snap(store) then store.rows else load_rows(store)
	local out = {}
	for p, r in rows do
		table.insert(out, { path = p, version = r.version, size = #r.text })
	end
	table.sort(out, function(a, b) return a.path < b.path end)
	return out
end

-- Saves what an agent call wrote and approved (after it succeeded, before
-- its commit draws the nodes). Returns the paths written.
function M.flush(snap)
	local did = snap.did
	local written = {}
	for p, r in snap.rows do
		if r.dirty then
			db_put(did, p, r.text, r.version)
			table.insert(written, p)
			for _, f in listeners do pcall(f, did, p, r.version) end
			r.dirty = nil
		end
	end
	for d in snap.trust_new do
		set_trust(did, d, "approved", snap.trust_by[d] or "agent")
	end
	table.clear(snap.trust_new)
	table.sort(written)
	return written
end

-- Export: the project's files with every written asset over them (both
-- spellings of a path: the document may say ./scripts/x.js).
function M.sources(did, base)
	local out = {}
	for k, v in (base or {}) do
		out[k] = v
		local p = type(k) == "string" and M.check_path(k)
		if p and out[p] == nil then out[p] = v end
	end
	schema()
	for _, r in sql.query("SELECT path, text FROM code_assets WHERE did = ?", { did }) do
		out[r.path] = r.text
		if out["./" .. r.path] ~= nil then out["./" .. r.path] = r.text end
	end
	return out
end

-- A design deleted, or copied (assets and approvals go with the copy).
function M.forget(did)
	schema()
	sql.exec("DELETE FROM code_assets WHERE did = ?", { did })
	sql.exec("DELETE FROM code_trust WHERE did = ?", { did })
	-- the mirror too, or the files would be taken in again from it
	sql.exec(("DELETE FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did })
	trust_cache[did] = nil
end
function M.copy(from, to)
	schema()
	for _, r in sql.query("SELECT path, text, version FROM code_assets WHERE did = ?", { from }) do
		db_put(to, r.path, r.text, r.version)
	end
	for _, r in sql.query("SELECT digest, state FROM code_trust WHERE did = ?", { from }) do
		set_trust(to, r.digest, r.state, "copy")
	end
end

-- A message for an asset error (or any error).
function M.message(err)
	if type(err) == "table" then
		return err.asset_error or err.draft_error or tostring(err)
	end
	return (string.gsub(tostring(err), "^[^:]*:%d+: ", ""))
end

-- (tests: a fresh database)
function M._reset()
	table.clear(trust_cache)
	ready = false
end

return M
