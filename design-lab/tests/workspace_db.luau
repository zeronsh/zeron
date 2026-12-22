--!nonstrict
-- Undo steps for tests that commit (lane 29). review_support's small
-- zeron.db reads only `col = ?` conditions; engine/designs.luau's steps and
-- hist statements need ordering and ranges. This wraps that db and answers
-- exactly those statements from tables kept here; everything else passes on.

local M = {}

local steps: { [string]: { any } } = {}

local function list(did: string): { any }
	steps[did] = steps[did] or {}
	return steps[did]
end

local function done(v: any): any
	return { await = function(_self)
		return v
	end }
end

local function flat(sql: string): string
	return (string.gsub(string.gsub(sql, "%s+", " "), "^ ", ""))
end

local function pick(did: string, flag: number, newest: boolean): any
	local best = nil
	for _, s in list(did) do
		if s.done == flag and (best == nil or (newest and s.seq > best.seq) or (not newest and s.seq < best.seq)) then
			best = s
		end
	end
	return best
end

local function answer(sql: string, p: { any }): (boolean, any)
	local q = flat(sql)
	if string.find(q, "^CREATE") then
		return false, nil
	end
	if string.find(q, "hist", 1, true) and not string.find(q, "steps", 1, true) then
		return true, {}
	end
	if not string.find(q, "steps", 1, true) then
		return false, nil
	end
	if q == "DELETE FROM steps WHERE did = ?" then
		steps[p[1]] = {}
	elseif q == "DELETE FROM steps WHERE did = ? AND done = 0" then
		local keep = {}
		for _, s in list(p[1]) do
			if s.done ~= 0 then
				table.insert(keep, s)
			end
		end
		steps[p[1]] = keep
	elseif string.find(q, "^SELECT seq, label, undo,? ?r?e?d?o? FROM steps WHERE did = %? AND done = 1 ORDER BY seq DESC LIMIT 1") then
		local s = pick(p[1], 1, true)
		return true, if s then { s } else {}
	elseif string.find(q, "^SELECT seq, label, undo, redo FROM steps WHERE did = %? AND done = 0 ORDER BY seq ASC LIMIT 1") then
		local s = pick(p[1], 0, false)
		return true, if s then { s } else {}
	elseif string.find(q, "^UPDATE steps SET undo = %?, redo = %?, at = %? WHERE did = %? AND seq = %?") then
		for _, s in list(p[4]) do
			if s.seq == p[5] then
				s.undo, s.redo, s.at = p[1], p[2], p[3]
			end
		end
	elseif string.find(q, "^INSERT INTO steps") then
		table.insert(list(p[1]), { did = p[1], seq = p[2], label = p[3], by = p[4], chat = p[5], at = p[6], undo = p[7], redo = p[8], done = 1 })
	elseif q == "DELETE FROM steps WHERE did = ? AND seq <= ?" then
		local keep = {}
		for _, s in list(p[1]) do
			if s.seq > p[2] then
				table.insert(keep, s)
			end
		end
		steps[p[1]] = keep
	elseif string.find(q, "^DELETE FROM steps WHERE did = %? AND seq < %? AND seq IN") then
		-- (the byte cap: test designs are small)
	elseif q == "UPDATE steps SET done = ? WHERE did = ? AND seq = ?" then
		for _, s in list(p[2]) do
			if s.seq == p[3] then
				s.done = p[1]
			end
		end
	elseif string.find(q, "^SELECT 1 AS x FROM steps WHERE did = %? AND done = %d LIMIT 1") then
		local flag = tonumber(string.match(q, "done = (%d)"))
		return true, if pick(p[1], flag :: number, true) then { { x = 1 } } else {}
	else
		error("workspace_db: unhandled " .. q)
	end
	return true, {}
end

-- Wraps `zeron.db` in place; `reset()` forgets every step.
function M.wrap(zeron: any)
	local db = zeron.db
	local exec, query = db.exec, db.query
	db.exec = function(sql: string, params: any?)
		local handled, v = answer(sql, params or {})
		if handled then
			return done(v)
		end
		return exec(sql, params)
	end
	db.query = function(sql: string, params: any?)
		local handled, v = answer(sql, params or {})
		if handled then
			return done(v)
		end
		return query(sql, params)
	end
end

function M.reset()
	table.clear(steps)
end

return M
