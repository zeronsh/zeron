--!nonstrict
-- Lane 13 service: what the component inspector shows for a selection
-- (`components_info`), and a change's effect on a variant set before it's
-- made (`preview`). Read-only: writes go through `edit` ops (comp_ops).

local U = require("../util")
local Edit = require("../edit")
local CompV = require("../comp_variants")
local CompOps = require("../comp_ops")

local M = {}

local MAX_CHOICES = 60

local function index(doc: any): (any, any)
	local by, root_of = {}, {}
	local function walk(list, root)
		for _, n in U.list(list) do
			if type(n) == "table" and type(n.id) == "string" then
				by[n.id] = n
				root_of[n.id] = root or n
				walk(n.children, root or n)
			end
		end
	end
	walk(doc.children, nil)
	return by, root_of
end

-- The library a Component comes from (lane 14: hidden roots with `linked`).
local function library_of(doc: any, root: any): string?
	if type(root) ~= "table" or type(root.linked) ~= "table" then
		return nil
	end
	local lid = root.linked.lid
	local libs = if type(doc.libraries) == "table" then doc.libraries else {}
	local e = libs[lid]
	if type(e) == "table" and type(e.name) == "string" then
		return e.name
	end
	return (string.gsub(tostring(root.name or "Library"), "^Library%s*", ""))
end

local function set_info(s: any, rep: any): any
	local members = {}
	for _, id in s.members do
		table.insert(members, { id = id, name = s.names[id], props = s.props[id] })
	end
	local axes = {}
	for _, a in s.axes do
		table.insert(axes, { name = a.name, values = a.values })
	end
	return { name = s.name, container = s.container, members = members, axes = axes, problems = CompV.lines(rep, s), ok = rep.ok, uncovered = #rep.uncovered }
end

local function comp_entry(by: any, root_of: any, doc: any, id: string, vs: any): any
	local n = by[id]
	if not n then
		return { id = id, name = id, missing = true }
	end
	-- (removed: a library revision dropped it; lane 14 keeps it while Instances use it)
	local removed = if type(n.removedIn) == "number" then n.removedIn else nil
	return { id = id, name = tostring(n.name or id), type = n.type, set = vs.of[id], library = library_of(doc, root_of[id]), removed = removed }
end

-- The slots a drawn Instance holds (also inside its nested Instances).
local function slots_in(drawn: any, by: any, out: { any }, depth: number)
	if depth > 12 then
		return
	end
	for _, c in U.list(drawn.children) do
		if type(c) == "table" then
			if c.type == "frame" and c.slot ~= nil and c.slot ~= false then
				local rec = {}
				for _, rid in (if type(c.slot) == "table" then c.slot else {}) do
					local r = by[rid]
					table.insert(rec, { id = rid, name = if r then tostring(r.name or rid) else rid, missing = r == nil })
				end
				table.insert(out, { id = c.id, name = tostring(c.name or "Slot"), count = #U.list(c.children), recommended = rec })
			end
			slots_in(c, by, out, depth + 1)
		end
	end
end

function M.info(d: any, args: any): any
	local doc = d.doc
	local reps, vs = CompV.diagnose(doc)
	local by, root_of = index(doc)
	local out = { version = d.version, sets = {} }
	for _, s in vs.list do
		table.insert(out.sets, set_info(s, reps[s.name]))
	end
	local ids = if type(args.ids) == "table" then args.ids else {}
	out.count = #ids
	-- every selected id's kind, for multi-selections (combine)
	local kinds = {}
	for _, id in ids do
		local n = by[id]
		table.insert(kinds, { id = id, component = n ~= nil and CompV.is_component(n), set = vs.of[id], top = n ~= nil and root_of[id] == n, type = n and n.type })
	end
	out.kinds = kinds
	if #ids ~= 1 or type(ids[1]) ~= "string" then
		return out
	end
	local id = ids[1]
	local draft = Edit.draft(d)
	local drawn = draft:resolved_find(id, { keep_disabled = true, keep_tokens = true })
	local stored = by[id]
	local sel: any = { id = id, name = drawn and drawn.name or (stored and stored.name), type = drawn and drawn.type or (stored and stored.type) }
	out.sel = sel
	if not drawn and not stored then
		sel.kind = "missing"
		return out
	end
	local inside = string.find(id, "/", 1, true) ~= nil
	if drawn and drawn.__inst then
		sel.kind = if inside then "nested" else "instance"
		sel.main = comp_entry(by, root_of, doc, drawn.__inst, vs)
		local s = vs.by[vs.of[drawn.__inst]]
		if s then
			sel.set = s.name
			sel.props = s.props[drawn.__inst]
			sel.axes = set_info(s, reps[s.name]).axes
			sel.bound = drawn.__vb
		end
		if stored and stored.type == "instance" then
			local n = 0
			for _ in (if type(stored.descendants) == "table" then stored.descendants else {}) do
				n += 1
			end
			sel.overrides = n
		end
		-- swap choices: not the Components that hold this one (cycles)
		local holders = {}
		local top = string.match(id, "^([^/]+)") or id
		local r = root_of[top]
		if r and CompV.is_component(r) then
			holders[r.id] = true
		end
		local choices = CompV.swap_choices(doc, drawn.__inst, holders)
		local list = {}
		for i, c in choices do
			if i > MAX_CHOICES then
				break
			end
			c.library = library_of(doc, root_of[c.id])
			table.insert(list, c)
		end
		sel.choices = list
		sel.more = math.max(#choices - MAX_CHOICES, 0)
		local slots = {}
		slots_in(drawn, by, slots, 0)
		sel.slots = slots
		sel.problems = {}
	elseif drawn and inside and drawn.type == "frame" and drawn.slot ~= nil and drawn.slot ~= false then
		sel.kind = "slot"
		local rec = {}
		for _, rid in (if type(drawn.slot) == "table" then drawn.slot else {}) do
			local rn = by[rid]
			table.insert(rec, { id = rid, name = if rn then tostring(rn.name or rid) else rid, missing = rn == nil })
		end
		sel.recommended = rec
		sel.count = #U.list(drawn.children)
		local top = string.match(id, "^([^/]+)")
		local inst = by[top]
		local key = string.sub(id, #top + 2)
		local o = inst and type(inst.descendants) == "table" and inst.descendants[key]
		sel.filled = type(o) == "table" and type(o.children) == "table"
		sel.instance = top
		local holders = {}
		if root_of[top] and CompV.is_component(root_of[top]) then
			holders[root_of[top].id] = true
		end
		if inst and type(inst.ref) == "string" then
			holders[inst.ref] = true
		end
		local all = {}
		for _, c in CompV.swap_choices(doc, "", holders) do
			if #all < MAX_CHOICES then
				c.library = library_of(doc, root_of[c.id])
				table.insert(all, c)
			end
		end
		sel.choices = all
	elseif inside and CompOps.slot_node(draft, id) then
		sel.kind = "slotchild"
		local n, list, i, inst, key = CompOps.slot_node(draft, id)
		local _ = n
		sel.index = i - 1
		sel.siblings = #list
		sel.slot = inst.id .. "/" .. key
	elseif stored and CompV.is_component(stored) then
		sel.kind = "component"
		sel.set = vs.of[id]
		local uses = 0
		for _, n in by do
			if n.type == "instance" and n.ref == id then
				uses += 1
			end
		end
		sel.instances = uses
		sel.library = library_of(doc, root_of[id])
		if sel.set then
			local s = vs.by[sel.set]
			sel.props = s.props[id]
			sel.setinfo = set_info(s, reps[s.name])
		end
	elseif stored and stored.type == "frame" and not inside then
		-- a frame inside a Component can be a slot
		local root = root_of[id]
		local in_comp = false
		local k = root
		if k and CompV.is_component(k) and k ~= stored then
			in_comp = true
		end
		-- (a nested Component also counts: walk down from the root)
		if not in_comp then
			local function holds(n)
				if n == stored then
					return false
				end
				for _, c in U.list(n.children) do
					if c == stored then
						return CompV.is_component(n)
					end
					local h = holds(c)
					if h ~= nil then
						return h or CompV.is_component(n)
					end
				end
				return nil
			end
			in_comp = root ~= nil and holds(root) == true
		end
		sel.kind = if in_comp then "comp_frame" else "layer"
		if in_comp then
			sel.slot = stored.slot
			local rec = {}
			for _, rid in (if type(stored.slot) == "table" then stored.slot else {}) do
				local rn = by[rid]
				table.insert(rec, { id = rid, name = if rn then tostring(rn.name or rid) else rid, missing = rn == nil })
			end
			sel.recommended = rec
			local all = {}
			for _, c in CompV.swap_choices(doc, "", { [root.id] = true }) do
				if #all < MAX_CHOICES then
					table.insert(all, c)
				end
			end
			sel.choices = all
		end
	elseif stored and stored.type == "instance" then
		-- an Instance whose main Component is gone (deleted, or a library
		-- that isn't linked): say so and offer a swap to a Component that is
		sel.kind = if inside then "nested" else "instance"
		local ref = if type(stored.ref) == "string" then stored.ref else "?"
		sel.main = comp_entry(by, root_of, doc, ref, vs)
		sel.main.missing = true
		sel.broken = true
		local holders = {}
		local top = string.match(id, "^([^/]+)") or id
		local r = root_of[top]
		if r and CompV.is_component(r) then
			holders[r.id] = true
		end
		local list = {}
		for _, c in CompV.swap_choices(doc, "", holders) do
			if #list >= MAX_CHOICES then
				break
			end
			c.library = library_of(doc, root_of[c.id])
			table.insert(list, c)
		end
		sel.choices = list
		sel.slots = {}
	else
		sel.kind = "layer"
		sel.can_component = stored ~= nil and CompV.TYPES[stored.type] == true
	end
	return out
end

-- A change's effect on a set before it's made.
function M.preview(d: any, args: any): any
	local vs = CompV.sets(d.doc)
	local s = vs.by[args.set]
	if not s then
		return { ok = false, error = `no variant set "{tostring(args.set)}"` }
	end
	local c = if type(args.change) == "table" then args.change else {}
	local ok, res = pcall(function()
		local a = c.action
		if a == "setValue" then
			return CompV.set_value(s, c.id, c.axis, if U.is_null(c.value) then nil else c.value)
		elseif a == "addProperty" then
			return CompV.add_property(s, c.name, c.value or "Default")
		elseif a == "removeProperty" then
			return CompV.remove_property(s, c.name)
		elseif a == "renameProperty" then
			return CompV.rename_property(s, c.from, c.to)
		elseif a == "renameValue" then
			return CompV.rename_value(s, c.axis, c.from, c.to)
		elseif a == "makeDefault" then
			return CompV.make_default(s, c.axis, c.value)
		elseif a == "renameSet" then
			if c.to ~= s.name and vs.by[c.to] then
				error(`bad_params: a set named {c.to} exists`, 0)
			end
			return CompV.rename_set(s, c.to)
		end
		error(`bad_params: no preview for {tostring(a)}`, 0)
	end)
	if not ok then
		return { ok = false, error = (string.gsub(tostring(res), "^bad_params: ", "")) }
	end
	local p = CompV.preview(d.doc, args.set, res.over)
	return { ok = p.ok, added = p.added, fixed = p.fixed, ops = #res.ops }
end

M.id = "13-components"

function M.install(env: any)
	env.serve("components_info", function(args: any)
		if type(args.did) ~= "string" then
			error("bad_params: components_info needs did", 0)
		end
		return M.info(env.held(args.did), args)
	end, true)
	env.serve("components_preview", function(args: any)
		if type(args.did) ~= "string" then
			error("bad_params: components_preview needs did", 0)
		end
		return M.preview(env.held(args.did), args)
	end, true)
end

return M
