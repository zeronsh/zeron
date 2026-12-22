--!nonstrict
-- Components (lane 13): the edit ops behind the component inspector and the
-- agent calls. Each runs on a Draft (engine/edit.luau), so a change is one
-- undo step and saves with the Design.
--
--   { op = "swap", id, ref }                     an Instance shows another Component
--   { op = "slot", id = "inst/slot", action = "insert"|"remove"|"reset"|"move",
--     nodes?, ids?, index? }                      a slot's content in one Instance
--   { op = "combineVariants", ids, name? }       Components into a variant set
--   { op = "variantEdit", set, action, ... }     the set's properties and values
--
-- Slot content is the format's override form: `descendants[slot] = { children }`.

local U = require("./util")
local Resolve = require("./resolve")
local CompV = require("./comp_variants")

local M = {}

local function split_top(id: string): (string, string?)
	local top, rest = string.match(id, "^([^/]+)/(.+)$")
	if top then
		return top, rest
	end
	return id, nil
end

local function last(id: string): string
	return string.match(id, "([^/]+)$") or id
end

local function find_stored(list: any, id: string): (any, any, number)
	for i, n in U.list(list) do
		if type(n) == "table" then
			if n.id == id then
				return n, list, i
			end
			local a, b, c = find_stored(n.children, id)
			if a then
				return a, b, c
			end
		end
	end
	return nil, nil, 0
end

-- The stored node behind a drawn id inside a slot ("inst/c1" or deeper):
-- (node, list, index, instance node, slot key) or nil.
function M.slot_node(draft: any, id: string): any
	local top, rest = split_top(id)
	if not rest then
		return nil
	end
	local f = draft:find(top)
	if not f or f.node.type ~= "instance" or type(f.node.descendants) ~= "table" then
		return nil
	end
	local want = last(rest)
	for key, v in f.node.descendants do
		if type(v) == "table" and v.type == nil and type(v.children) == "table" then
			local n, list, i = find_stored(v.children, want)
			-- (a slot's content is drawn under the slot: "inst/slot/child",
			-- the format's descendant path; deeper layers keep the same prefix)
			if n and string.match(rest, "^(.*)/[^/]+$") == key then
				return n, list, i, f.node, key
			end
		end
	end
	return nil
end

-- The drawn slot `id` ("inst/…/slot"): (instance stored node, descendants key, drawn slot).
local function slot_target(draft: any, id: any): (any, string, any)
	if type(id) ~= "string" then
		draft:fail("a slot is named by its id inside an Instance (instance/slot)")
	end
	local top, rest = split_top(id)
	if not rest then
		draft:fail(`"{id}" isn't inside an Instance: slots fill in an Instance of their Component`)
	end
	local f = draft:find(top)
	if not f or f.node.type ~= "instance" then
		draft:fail(`"{top}" isn't an Instance`)
	end
	local drawn = draft:resolved_find(id, { keep_disabled = true, keep_tokens = true })
	if not drawn then
		draft:missing(id)
	end
	if drawn.type ~= "frame" or drawn.slot == nil or drawn.slot == false then
		draft:fail(`"{tostring(drawn.name or id)}" isn't a slot (a frame in the Component with slot = \{ … \})`)
	end
	return f.node, rest, drawn
end

-- The slot's stored content list in this Instance, made from the
-- Component's default content the first time.
local function content(draft: any, inst: any, key: string, drawn: any): { any }
	inst.descendants = if type(inst.descendants) == "table" then inst.descendants else {}
	local o = inst.descendants[key]
	if type(o) == "table" and o.type == nil and type(o.children) == "table" then
		return o.children
	end
	local defaults = {}
	local orig = last(drawn.id)
	local src = find_stored(draft.d.doc.children, orig)
	for _, c in U.list(src and src.children) do
		table.insert(defaults, U.deep_copy(c))
	end
	if type(o) == "table" and o.type == nil then
		o.children = defaults
	else
		inst.descendants[key] = { children = defaults }
	end
	return inst.descendants[key].children
end

local function allowed(drawn: any): { [string]: boolean }?
	if type(drawn.slot) ~= "table" or #drawn.slot == 0 then
		return nil
	end
	local ok = {}
	for _, id in drawn.slot do
		if type(id) == "string" then
			ok[id] = true
		end
	end
	return ok
end
M.allowed = allowed

local function rest_ids(list: any, out: { [string]: boolean })
	for _, n in U.list(list) do
		if type(n) == "table" and type(n.id) == "string" then
			out[n.id] = true
			rest_ids(n.children, out)
		end
	end
end

function M.slot(draft: any, op: any, made: { any })
	local action = op.action or "insert"
	local inst, key, drawn = slot_target(draft, op.id)
	if action == "reset" then
		local o = inst.descendants and inst.descendants[key]
		if type(o) == "table" and o.type == nil then
			o.children = nil
			if next(o) == nil then
				inst.descendants[key] = nil
			end
			if next(inst.descendants) == nil then
				inst.descendants = nil
			end
		end
	elseif action == "insert" then
		local nodes = if type(op.nodes) == "table" then op.nodes elseif type(op.node) == "table" then { op.node } else nil
		if not nodes or #nodes == 0 then
			draft:fail("slot insert takes nodes")
		end
		local list = content(draft, inst, key, drawn)
		local ok = allowed(drawn)
		local at = if type(op.index) == "number" then math.clamp(math.floor(op.index) + 1, 1, #list + 1) else #list + 1
		for i, node in nodes do
			local sub = {}
			local built = draft:prepare(U.deep_copy(node), "slot", sub)
			if built.type == "instance" and built.ref == inst.ref then
				draft:fail("an Instance can't hold an Instance of its own Component")
			end
			table.insert(list, at + i - 1, built)
			for _, m in sub do
				table.insert(draft.created, m)
			end
			table.insert(made, drawn.id .. "/" .. built.id)
			if ok and not (built.type == "instance" and ok[built.ref]) then
				draft:warn(inst.id, "slot", `"{tostring(drawn.name)}" recommends other Components; "{tostring(built.name)}" was added anyway`)
			end
		end
	elseif action == "remove" or action == "move" then
		local list = content(draft, inst, key, drawn)
		local ids = if type(op.ids) == "table" then op.ids elseif type(op.child) == "string" then { op.child } else {}
		for _, id in ids do
			local want = last(id)
			local found = false
			for i, n in list do
				if n.id == want then
					found = true
					local node = table.remove(list, i)
					if action == "move" then
						local to = math.clamp(math.floor(U.num(op.index, #list)) + 1, 1, #list + 1)
						table.insert(list, to, node)
					end
					break
				end
			end
			if not found then
				draft:fail(`"{id}" isn't in the slot "{tostring(drawn.name)}"`)
			end
		end
	else
		draft:fail(`slot: action is insert, remove, move or reset, not {tostring(action)}`)
	end
	draft:changed_id(inst.id)
	draft:stale()
end

-- Drops slot children `ids` (drawn ids) from their Instances; the rest back.
function M.delete_in_slots(draft: any, ids: { string }): { string }
	local rest = {}
	for _, id in ids do
		local n, list, i, inst = M.slot_node(draft, id)
		if n and list[i] == n then
			table.remove(list, i)
			draft:changed_id(inst.id)
			draft:stale()
		else
			table.insert(rest, id)
		end
	end
	return rest
end

-- ── swap ─────────────────────────────────────────────────────────────────

local function comp_of(draft: any, id: string): any
	local f = draft:find(id)
	if f and CompV.is_component(f.node) then
		return f.node
	end
	return nil
end

-- Overrides that still reach a layer of `new` (by id or name).
local function keep_reaching(desc: any, new: any): any
	if type(desc) ~= "table" then
		return nil
	end
	local ids, names = {}, {}
	Resolve.walk(new.children, function(n)
		if type(n.id) == "string" then
			ids[n.id] = true
		end
		if type(n.name) == "string" then
			names[n.name] = true
		end
		return true
	end)
	local out = {}
	for k, v in desc do
		local head = string.match(k, "^([^/]+)") or k
		if ids[head] or names[head] then
			out[k] = v
		end
	end
	return if next(out) then out else nil
end

function M.swap(draft: any, op: any)
	local id, ref = op.id, op.ref
	if type(id) ~= "string" or type(ref) ~= "string" then
		draft:fail("swap takes the Instance's id and the new Component's ref")
	end
	local new = comp_of(draft, ref)
	if not new then
		local f = draft:find(ref)
		draft:fail(if f then `"{tostring(f.node.name)}" isn't a Component` else `no Component has the id "{ref}"`)
	end
	local top, rest = split_top(id)
	if rest then
		-- an Instance inside an Instance: the outer one's override
		local f = draft:find(top)
		if not f or f.node.type ~= "instance" then
			draft:missing(id)
		end
		local drawn = draft:resolved_find(id, { keep_disabled = true, keep_tokens = true })
		if not drawn or not drawn.__inst then
			draft:fail(`"{id}" isn't an Instance`)
		end
		if drawn.__inst == ref then
			return
		end
		local stored = M.slot_node(draft, id)
		if stored and stored.type == "instance" then
			local old = comp_of(draft, stored.ref)
			stored.descendants = keep_reaching(if old then Resolve.rekey(stored.descendants, old, new) else stored.descendants, new)
			stored.ref = ref
			stored.props = nil
		else
			f.node.descendants = if type(f.node.descendants) == "table" then f.node.descendants else {}
			local o = f.node.descendants[rest]
			if type(o) == "table" and o.type == nil then
				o.ref = ref
				o.props = nil
			else
				f.node.descendants[rest] = { ref = ref }
			end
		end
		draft:changed_id(top)
	else
		local f = draft:find(id)
		if not f or f.node.type ~= "instance" then
			draft:fail(`swap: "{id}" isn't an Instance`)
		end
		local node = f.node
		if node.ref == ref then
			return
		end
		local old = comp_of(draft, node.ref)
		node.descendants = keep_reaching(if old then Resolve.rekey(node.descendants, old, new) else node.descendants, new)
		node.ref = ref
		node.props = nil
		draft:changed_id(id)
	end
	draft:stale()
	-- (no cycle: the Instance's Component mustn't hold it, at any depth)
	local drawn = draft:resolved_find(id, { keep_disabled = true })
	local r = Resolve.new(draft.d.doc)
	r:roots(draft.d.doc)
	for _, p in r.problems do
		if string.find(p.message, "holds an Instance of itself", 1, true) or string.find(p.message, "nest at most", 1, true) then
			draft:fail(`swap: "{tostring(new.name)}" would hold an Instance of itself`)
		end
	end
	local _ = drawn
end

-- ── variant sets ─────────────────────────────────────────────────────────

local function top_level(draft: any, id: string): any
	local f = draft:find(id)
	if not f then
		draft:missing(id)
	end
	return f
end

function M.combine(draft: any, op: any, made: { any })
	local ids = if type(op.ids) == "table" then op.ids else {}
	if #ids < 1 then
		draft:fail("combineVariants takes the ids of the Components to combine")
	end
	local nodes, parent = {}, false
	for _, id in ids do
		if string.find(id, "/", 1, true) then
			draft:fail(`"{id}" is inside an Instance`)
		end
		local f = top_level(draft, id)
		if parent == false then
			parent = f.parent
		elseif f.parent ~= parent then
			draft:fail("combine Components that share a parent")
		end
		if not CompV.TYPES[f.node.type] then
			draft:fail(`a {tostring(f.node.type)} can't be a variant`)
		end
		table.insert(nodes, f.node)
	end
	local plan = CompV.combine(draft.d.doc, nodes, if type(op.name) == "string" and op.name ~= "" then op.name else nil)
	-- the container where the first member was
	local first = draft:find(ids[1])
	local list, index = first.list, first.index
	local sub = {}
	local built = draft:prepare(plan.container, "combineVariants", sub)
	built.children = {}
	draft:attach(list, index - 1, built, sub)
	for i, n in nodes do
		local f = draft:find(n.id)
		table.remove(f.list, f.index)
		draft:stale()
		n.x, n.y = nil, nil
		n.reusable = true
		n.variant = { set = plan.set, props = plan.props[i] }
		table.insert(built.children, n)
		draft:changed_id(n.id)
	end
	draft:stale()
	draft.proto_touched = true
	table.insert(made, built.id)
	-- (one Component: the format's "Add variant" makes the set with a second member)
	if op.addVariant == true then
		M.variant_edit(draft, { op = "variantEdit", set = plan.set, action = "addVariant", from = nodes[#nodes].id }, made)
	end
end

-- The set's member to copy and the props of a new variant.
local function new_variant(s: any, from: string): any
	local p = table.clone(s.props[from])
	local axis = s.axes[1]
	if axis then
		local i = #axis.values + 1
		local v = `Variant {i}`
		while table.find(axis.values, v) do
			i += 1
			v = `Variant {i}`
		end
		p[axis.name] = v
	end
	return p
end

function M.variant_edit(draft: any, op: any, made: { any })
	local vs = CompV.sets(draft.d.doc)
	local s = vs.by[op.set]
	if not s then
		draft:fail(`no variant set "{tostring(op.set)}"`)
	end
	local a = op.action
	local ok, res = pcall(function()
		if a == "setValue" then
			return CompV.set_value(s, op.id, op.axis, if U.is_null(op.value) then nil else op.value)
		elseif a == "addProperty" then
			return CompV.add_property(s, op.name, op.value or "Default")
		elseif a == "removeProperty" then
			return CompV.remove_property(s, op.name)
		elseif a == "renameProperty" then
			return CompV.rename_property(s, op.from, op.to)
		elseif a == "renameValue" then
			return CompV.rename_value(s, op.axis, op.from, op.to)
		elseif a == "makeDefault" then
			return CompV.make_default(s, op.axis, op.value)
		elseif a == "renameSet" then
			return CompV.rename_set(s, op.to)
		elseif a == "addVariant" then
			return "add"
		end
		error(`bad_params: variantEdit action is setValue, addProperty, removeProperty, renameProperty, renameValue, makeDefault, renameSet or addVariant, not {tostring(a)}`, 0)
	end)
	if not ok then
		draft:fail((string.gsub(tostring(res), "^bad_params: ", "")))
	end
	if res == "add" then
		local from = if type(op.from) == "string" then op.from else s.members[#s.members]
		if not s.props[from] then
			draft:fail(`"{tostring(from)}" isn't a variant of {s.name}`)
		end
		local f = draft:find(from)
		local copy = U.deep_copy(f.node)
		local sub = {}
		local function renew(n)
			n.id = draft:new_id()
			table.insert(sub, { name = n.name or "Variant", id = n.id })
			for _, c in U.list(n.children) do
				renew(c)
			end
		end
		renew(copy)
		copy.variant = { set = s.name, props = new_variant(s, from) }
		if f.parent == nil then
			copy.x = U.num(copy.x, 0) + 40
			copy.y = U.num(copy.y, 0) + 40
		end
		draft:attach(f.list, f.index, copy, sub)
		if s.container then
			local c = draft:find(s.container)
			if c and type(c.node.variantAxes) == "table" and s.axes[1] then
				for _, ax in c.node.variantAxes do
					if ax.name == s.axes[1].name and type(ax.values) == "table" then
						table.insert(ax.values, copy.variant.props[ax.name])
					end
				end
				draft:changed_id(s.container)
			end
		end
		table.insert(made, copy.id)
	else
		for _, u in res.ops do
			draft:update(u.id, u.props)
		end
	end
	draft.proto_touched = true
end

-- ── registration ─────────────────────────────────────────────────────────

function M.register(RUN: any)
	RUN.swap = M.swap
	RUN.slot = M.slot
	RUN.combineVariants = M.combine
	RUN.variantEdit = M.variant_edit
	local delete = RUN.delete
	RUN.delete = function(draft, op, made)
		local ids = if type(op.ids) == "table" then op.ids elseif op.id ~= nil then { op.id } else {}
		local rest = M.delete_in_slots(draft, ids)
		if #rest > 0 or #ids == 0 then
			delete(draft, { op = "delete", ids = rest }, made)
		end
	end
end

-- Agent calls (design_execute snippets).
function M.agent(env: any, api: any, draft: any, id_of: any, made: any)
	local RUN = {}
	M.register(RUN)
	-- (the ops directly: requiring ops.luau here would make a cycle)
	local function run(ops)
		local out = {}
		for _, op in ops do
			RUN[op.op](draft, op, out)
		end
		return out
	end
	-- SwapComponent(instance, component): the Instance shows another
	-- Component; overrides that still reach a layer (by id or name) stay.
	env.SwapComponent = api("SwapComponent", function(inst: any, comp: any)
		run({ { op = "swap", id = id_of(inst), ref = id_of(comp) } })
		return id_of(inst)
	end)
	-- FillSlot(instance .. "/" .. slot, node or { nodes }, { index?, replace? })
	env.FillSlot = api("FillSlot", function(slot: any, nodes: any, opts: any)
		local list = if type(nodes) == "table" and nodes.type == nil then nodes else { nodes }
		local o = if type(opts) == "table" then opts else {}
		local ops = {}
		if o.replace == true then
			-- (empty first: the Component's default content goes)
			local inst, key, drawn = slot_target(draft, slot)
			local _ = drawn
			inst.descendants = inst.descendants or {}
			local d = inst.descendants[key]
			if type(d) == "table" and d.type == nil then
				d.children = {}
			else
				inst.descendants[key] = { children = {} }
			end
		end
		table.insert(ops, { op = "slot", id = slot, action = "insert", nodes = list, index = o.index })
		local ids = run(ops)
		for _, id in ids do
			made(id)
		end
		return ids
	end)
	-- ClearSlot(instance .. "/" .. slot): back to the Component's content.
	env.ClearSlot = api("ClearSlot", function(slot: any)
		run({ { op = "slot", id = slot, action = "reset" } })
	end)
	-- CombineVariants({ ids }, name?): Components into a set (the format's variants node).
	env.CombineVariants = api("CombineVariants", function(ids: any, name: any)
		local list = {}
		for _, x in (if type(ids) == "table" then ids else {}) do
			table.insert(list, id_of(x))
		end
		local out = run({ { op = "combineVariants", ids = list, name = name } })
		return made(out[1])
	end)
	-- EditVariants(set, { action = "renameValue", axis, from, to } …)
	env.EditVariants = api("EditVariants", function(set: any, change: any)
		if type(change) ~= "table" then
			draft:fail("EditVariants(set, { action = …, … })")
		end
		local op = table.clone(change)
		op.op, op.set = "variantEdit", set
		local out = run({ op })
		return out[1]
	end)
	-- VariantReport(set?): problems per set (duplicates, unreachable, uncovered).
	env.VariantReport = api("VariantReport", function(set: any)
		local reps, vs = CompV.diagnose(draft.d.doc)
		local out = {}
		for name, rep in reps do
			if set == nil or set == name then
				out[name] = { ok = rep.ok, problems = CompV.lines(rep, vs.by[name]), uncovered = #rep.uncovered }
			end
		end
		return out
	end)
end

return M
