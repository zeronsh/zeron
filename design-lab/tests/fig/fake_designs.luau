--!nocheck
-- In-memory stand-in for engine/designs.luau (zeron.db) used by service_test:
-- create/get/delete, commit as an undo step, rollback to the last commit,
-- undo, and the kv table. Copied over designs.luau in a private harness only.
local M = {}

local store, kv, serial = {}, {}, 0

local function copy(v)
	if type(v) ~= "table" then
		return v
	end
	local t = {}
	for k, x in v do
		t[k] = copy(x)
	end
	return t
end
M.copy = copy

function M.create(name, doc, source)
	serial += 1
	local d = { did = "d" .. serial, name = name or "Untitled", doc = doc or { version = "1.0", children = {} },
		version = 1, rootv = {}, steps = {}, source = source }
	d.saved = copy(d.doc)
	store[d.did] = d
	return d
end

function M.get(did)
	local d = store[did]
	if not d then
		error("no Design " .. tostring(did), 0)
	end
	return d
end

function M.exists(did)
	return store[did] ~= nil
end

function M.delete(did)
	store[did] = nil
end

function M.commit(d, label, by)
	d.version += 1
	table.insert(d.steps, { label = label, by = by, before = d.saved })
	d.saved = copy(d.doc)
	return { version = d.version, seq = #d.steps, roots = {}, removed = {}, order = {} }
end

function M.rollback(d)
	d.doc = copy(d.saved)
end

function M.undo(d)
	local s = table.remove(d.steps)
	if not s then
		return nil
	end
	d.doc = copy(s.before)
	d.saved = copy(d.doc)
	d.version += 1
	return s
end

function M.kv_get(k)
	return copy(kv[k])
end

function M.kv_set(k, v)
	kv[k] = copy(v)
end

M._store = store
return M
