--!nonstrict
local SavedNames = require("./saved_names")
-- Lane 06 (audit 002): what kind of Design a gallery row is, from what the
-- service already stores, so the gallery can show drafts, files, shared
-- review copies and library copies apart.
--   file:    opened from a file (its path in `source`, a design file project, or a
--            file link kept by lane 03's file session)
--   shared:  a review copy someone sent (`source` "review")
--   library: an editable copy of a library kit or example (`source` "library")
--   draft:   made here (New, an agent, a paste)
local M = {}

M.KINDS = { draft = true, file = true, shared = true, library = true }

local function basename(p: string): string
	return string.match(p, "([^/\\]+)$") or p
end

-- (sql: Designs.sql; kv: Designs.kv_get) both optional, for tests.
function M.kind(row: any, sql: any?, kv: any?): (string, string?)
	local src = if type(row.source) == "string" then row.source else ""
	if src == "review" then
		return "shared", nil
	elseif src == "library" then
		return "library", nil
	elseif src ~= "" then
		return "file", basename(src)
	end
	if sql and type(row.did) == "string" then
		local ok, rows = pcall(sql.query, ("SELECT did FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { row.did })
		if ok and type(rows) == "table" and rows[1] ~= nil then
			return "file", nil
		end
	end
	if kv and type(row.did) == "string" then
		local ok, link = pcall(kv, "file:link:" .. row.did)
		if ok and type(link) == "table" then
			local name = if type(link.name) == "string" then link.name elseif type(link.path) == "string" then basename(link.path) else nil
			return "file", name
		end
	end
	return "draft", nil
end

-- The gallery row, with created, kind and the file's name added.
function M.decorate(out: any, row: any, Designs: any?)
	if type(out) ~= "table" or type(row) ~= "table" then
		return out
	end
	out.created = row.created
	local sql = if Designs then Designs.sql else nil
	local kv = if Designs and Designs.kv_get then Designs.kv_get else nil
	local kind, file = M.kind(row, sql, kv)
	out.kind = kind
	out.file = file
	return out
end

-- Marks a Design made from the library (an editable kit or example copy).
function M.mark(Designs: any, did: string, kind: string)
	if not M.KINDS[kind] or type(did) ~= "string" then
		return
	end
	local sql = Designs.sql
	if sql and sql.exec then
		pcall(sql.exec, "UPDATE designs SET source = ? WHERE did = ? AND (source IS NULL OR source = '')", { kind, did })
	end
end

return M
