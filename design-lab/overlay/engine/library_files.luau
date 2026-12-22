--!nonstrict
-- Lane 14: library files on disk that the registry follows (parity 094,
-- "watch a library file"). Pure rules, shared by the service
-- (engine/ext/p14_libraries.luau) and the window (tab/library_files.luau):
--
--   link   = { lid, path, name, size, modified, hash, rev, state, note }
--            one row of lib_files: what the file held when last read
--   state  = "ok" | "missing" | "stale" | "other" | "error"
--
-- A changed file becomes a new revision of the same library. Designs that
-- watch it and aren't pinned take it at once unless it brings variable
-- conflicts (those wait for a decision); a file that went back to an older
-- revision, or now holds another library, is never applied by itself.
local M = {}

M.STATES = { ok = true, missing = true, stale = true, other = true, error = true }

-- Did the file change since `link` was read? Same rule as lane 03's
-- Rules.stat_changed: gone, another size, or another time (1 s slack).
function M.stat_changed(link: any, info: any): boolean
	if type(link) ~= "table" or type(info) ~= "table" then
		return false
	end
	if info.exists == false then
		return link.state ~= "missing"
	end
	if link.state == "missing" then
		return true
	end
	if link.size ~= nil and info.size ~= nil and link.size ~= info.size then
		return true
	end
	if link.modified ~= nil and info.modified ~= nil and math.abs(link.modified - info.modified) >= 1 then
		return true
	end
	return false
end

-- What a file's new content is to the registry.
--   "other"  the file now holds another library (by id)
--   "same"   the content read last time
--   "known"  the newest stored revision (stored by someone else)
--   "stale"  an older stored revision: `rev` names it
--   "new"    content not stored yet
-- `revs` = the library's revisions, newest first ({ rev, hash }).
function M.classify(link: any, snap: any, revs: { any }): (string, number?)
	if type(snap) ~= "table" or snap.lid ~= link.lid then
		return "other", nil
	end
	local newest = revs[1]
	if link.hash ~= nil and snap.hash == link.hash and (link.state == "ok" or link.state == nil or link.state == "missing") then
		return "same", link.rev
	end
	if newest and newest.hash == snap.hash then
		return "known", newest.rev
	end
	for i = 2, #revs do
		if revs[i].hash == snap.hash then
			return "stale", revs[i].rev
		end
	end
	return "new", nil
end

-- The revision number a new file content gets: past every stored one, and
-- never below the number the file itself names.
function M.next_rev(snap: any, revs: { any }): number
	local top = if revs[1] then revs[1].rev else 0
	local own = if type(snap.rev) == "number" then snap.rev else 0
	return math.max(top + 1, own, 1)
end

-- What a Design does with revision `rev` of a library it links.
--   "current"  already there (or newer)
--   "pinned"   pinned: the update waits in the panel
--   "off"      not watching: the update waits in the panel
--   "review"   variable conflicts: the update waits for a decision
--   "apply"    take it now (one undo step)
function M.plan(entry: any, rev: number, conflicts: number): string
	if type(entry) ~= "table" then
		return "off"
	end
	if (entry.rev or 0) >= rev then
		return "current"
	end
	if entry.pin == true then
		return "pinned"
	end
	if entry.watch == false then
		return "off"
	end
	if conflicts > 0 then
		return "review"
	end
	return "apply"
end

-- The name a library file shows: its file name without the library suffix.
function M.title_of(name: string?): string
	local s = tostring(name or "")
	s = string.match(s, "([^/\\]+)$") or s
	s = string.gsub(s, "%.zlib%.json$", "")
	s = string.gsub(s, "%.lib%design file$", "")
	s = string.gsub(s, "%design file$", "")
	s = string.gsub(s, "%.json$", "")
	return s
end

function M.is_library_file(name: string?): boolean
	local s = string.lower(tostring(name or ""))
	return string.find(s, "%.zlib%.json$") ~= nil or string.find(s, "%.lib%design file$") ~= nil
end

-- A row from the database as plain data.
function M.row(r: any): any
	if type(r) ~= "table" then
		return nil
	end
	return {
		lid = r.lid,
		path = r.path,
		name = r.name,
		size = r.size,
		modified = r.modified,
		hash = if r.hash ~= "" then r.hash else nil,
		rev = r.rev,
		state = if M.STATES[r.state] then r.state else "ok",
		note = if r.note ~= "" then r.note else nil,
		at = r.at,
	}
end

return M
