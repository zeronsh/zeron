"""What a Design's edits cost on a big board: they wait in turn instead of looking again every 10 ms, the doc is saved from the
parts the commit encoded instead of encoding it whole again, and script nodes are looked for only where there are some."""

MARK = "-- (lab-perf/edit B)"

EXCLUSIVE_OLD = """local writing: { [string]: boolean } = {}
local function exclusive(did: string, fn: (...any) -> ...any, ...: any): ...any
	while writing[did] do
		zeron.sleep(0.01):await()
	end
	writing[did] = true
	local r = table.pack(pcall(fn, ...))
	writing[did] = nil
	if not r[1] then
		error(r[2], 0)
	end
	return table.unpack(r, 2, r.n)
end
M.exclusive = exclusive
"""
EXCLUSIVE_NEW = MARK + """ first come, first served (engine/design_lock.luau): a
-- call that finds the Design held queues, and is handed it in turn; no
-- polling, no late arrival ahead of an earlier one. Errors still let go.
local DesignLock = require("./engine/design_lock").new(zeron)
M.design_lock = DesignLock
local function exclusive(did: string, fn: (...any) -> ...any, ...: any): ...any
	return DesignLock:run(did, fn, ...)
end
M.exclusive = exclusive
-- (follow-up work after a change: engine/after_commit.luau)
require("./engine/after_commit").bind(zeron, function(did: any): boolean
	return if did ~= nil then DesignLock:busy(did) else next(DesignLock.held) ~= nil
end)
M.after_commit = require("./engine/after_commit")
"""

CHANGED_OLD = """		-- (N2) the Variations sets: { [id] = { current, count, names, original } }
		variations = Variations.summary(d.doc) or {},
	})
end
"""
CHANGED_NEW = """		-- (N2) the Variations sets: { [id] = { current, count, names, original } }
		variations = Variations.summary(d.doc) or {},
		""" + MARK + """ (lane 19) whether it has browser layers: windows
		-- ask for them only then (per-root cache, engine/ext/p19_browser.luau)
		browsers = (function(): boolean?
			local ok, has = pcall(function()
				return require("./engine/ext/p19_browser").any(d)
			end)
			return if ok and has then true else nil
		end)(),
	})
end
"""

SELECT_OLD = """	AgentKit.focus(d.did, args.chat, args.page)
	emit("selection", { did = d.did, ids = ids, by = "person", chat = args.chat })
	return {}
end)
"""
SELECT_NEW = """	AgentKit.focus(d.did, args.chat, args.page)
	emit("selection", { did = d.did, ids = ids, by = "person", chat = args.chat })
	return {}
end, true) """ + MARK + """ the selection's row, not the Design: shared
"""

REFRESH_OLD = """	-- (lane 16) script nodes whose program, size or inputs changed draw
	-- again inside this same undo step
	do
		local ok, err = pcall(function() require("./code_node").refresh(d) end)
		if not ok then print("script nodes: " .. tostring(err)) end
	end
"""
REFRESH_NEW = """	""" + MARK + """ (lane 16) script nodes draw again after the parts
	-- below, only in roots that hold one, still in this same undo step
"""

PARTS_OLD = """	d.dirty_all = true
	local after = parts(d)
	d.dirty_all = nil
"""
PARTS_NEW = """	d.dirty_all = true
	local after = parts(d)
	d.dirty_all = nil
	""" + MARK + """ (lane 16) script nodes whose program, size or inputs
	-- changed draw again inside this same undo step: only roots whose JSON
	-- holds a script node are walked (none: nothing), and a root that drew
	-- again is encoded once more (engine/code_node.luau refresh_roots)
	do
		local ok, err = pcall(function()
			require("./code_node").refresh_roots(d, after, function(n: any): string
				tidy(n)
				return json.encode(n)
			end)
		end)
		if not ok then print("script nodes: " .. tostring(err)) end
	end
"""

SAVE_OLD = """local function save(d: any)
	exec("UPDATE designs SET doc = ?, meta = ?, version = ?, updated = ? WHERE did = ?", { json.encode(d.doc), json.encode({ rootv = d.rootv }), d.version, M.now(), d.did })
end
"""
SAVE_NEW = """""" + MARK + """ The doc's JSON from a commit's parts (each root's
-- JSON, the rest, Variations), the very text those were just encoded to:
-- the same data as json.encode(d.doc) without encoding every node again.
-- nil when the parts don't cover the doc as it is (then save encodes it).
local function doc_text(d: any, p: any?): string?
	if type(p) ~= "table" or type(p.rest) ~= "string" or type(p.roots) ~= "table" then
		return nil
	end
	local kids = U.list(d.doc.children)
	if #kids ~= #p.order then
		return nil
	end
	local texts = table.create(#kids)
	for i, n in kids do
		local s = p.roots[n.id]
		if type(n) ~= "table" or p.order[i] ~= n.id or type(s) ~= "string" then
			return nil
		end
		texts[i] = s
	end
	local rest = string.match(p.rest, "^%s*{(.*)}%s*$")
	if rest == nil then
		return nil
	end
	local parts = { "{" }
	if string.find(rest, "%S") then
		table.insert(parts, rest)
		table.insert(parts, ",")
	end
	table.insert(parts, "\\"children\\":[")
	table.insert(parts, table.concat(texts, ","))
	table.insert(parts, "]")
	if (p.vars or "") ~= "" then
		table.insert(parts, ",\\"variations\\":")
		table.insert(parts, p.vars)
	elseif d.doc.variations ~= nil then
		-- (an empty set is kept as one, as json.encode(d.doc) wrote it)
		if type(d.doc.variations) ~= "table" or next(d.doc.variations) ~= nil then
			return nil
		end
		table.insert(parts, ",\\"variations\\":{}")
	end
	table.insert(parts, "}")
	return table.concat(parts)
end
M.doc_text = doc_text

local function save(d: any, p: any?)
	local text = doc_text(d, p) or json.encode(d.doc)
	exec("UPDATE designs SET doc = ?, meta = ?, version = ?, updated = ? WHERE did = ?", { text, json.encode({ rootv = d.rootv }), d.version, M.now(), d.did })
end
"""

# commit's two saves (quiet and normal) take the parts just made
SAVE_QUIET_OLD = """	if quiet then
		save(d)
		return
	end
"""
SAVE_QUIET_NEW = """	if quiet then
		save(d, after)
		return
	end
"""
SAVE_COMMIT_OLD = """	save(d)
	end)
	local order_changed = #after.order ~= #undo.order
"""
SAVE_COMMIT_NEW = """	save(d, after)
	end)
	local order_changed = #after.order ~= #undo.order
"""
SAVE_STEP_OLD = """	save(d)
	return { version = d.version, label = row.label, roots = roots,"""
SAVE_STEP_NEW = """	save(d, after)
	return { version = d.version, label = row.label, roots = roots,"""


def apply(root, patch):
    if not (root / "service.luau").exists():
        return  # not an assembled plugin (the loader test's stand-in tree): nothing to patch
    service = (root / "service.luau").read_text()
    if MARK in service:
        return  # applied already
    patch(root, "service", [
        (EXCLUSIVE_OLD, EXCLUSIVE_NEW),
        (CHANGED_OLD, CHANGED_NEW),
        (SELECT_OLD, SELECT_NEW),
    ])
    patch(root, "engine/designs", [
        (REFRESH_OLD, REFRESH_NEW),
        (PARTS_OLD, PARTS_NEW),
        (SAVE_OLD, SAVE_NEW),
        (SAVE_QUIET_OLD, SAVE_QUIET_NEW),
        (SAVE_COMMIT_OLD, SAVE_COMMIT_NEW),
        (SAVE_STEP_OLD, SAVE_STEP_NEW),
    ])
