--!nonstrict
-- Components (lane 13): which nodes can be Components, variant sets with
-- the format's wildcard rule, their diagnostics (duplicates, unreachable members,
-- combinations no member covers) and the edit ops the variant editor sends.
-- Pure: works on decoded doc tables and never changes them.
--
-- A member's `variant = { set, props }`. An axis a member leaves out matches
-- any value (the format's `reusable` axes inside a `variants` node). A set's axes
-- come from its container's `variantAxes` (ordered { {name, values} }, the
-- first value the default) when it has one, then from its members in
-- document order. Lookup is the format's: the first member matching every axis.

local U = require("./util")

local M = {}

-- Node types that can be a Component (any drawable layer, as in the file format).
M.TYPES = { frame = true, rectangle = true, ellipse = true, polygon = true, path = true, text = true, icon = true, line = true }

function M.is_component(n: any): boolean
	return type(n) == "table" and n.reusable == true and M.TYPES[n.type] == true
end

M.MAX_COMBOS = 4096

local function text(v: any): string?
	if type(v) == "string" and v ~= "" then
		return v
	elseif type(v) == "boolean" or type(v) == "number" then
		return tostring(v)
	end
	return nil
end
M.text = text

local function sorted_keys(t: any): { string }
	local out = {}
	for k in (if type(t) == "table" then t else {}) do
		if type(k) == "string" then
			table.insert(out, k)
		end
	end
	table.sort(out)
	return out
end

-- The sets of a doc, in document order: { list = { set }, by = { [name] = set },
-- of = { [member id] = name } }. A set: { name, members = { id }, props =
-- { [id] = { [axis] = value } }, names = { [id] = name }, axes = { { name,
-- values } }, container = id? }. `over` = { [id] = variant | false } replaces
-- members' variants (previews).
function M.sets(doc: any, over: any?): any
	local list, by, of = {}, {}, {}
	local declared = {}
	-- (a container's entry in `over` is { __axes = { {name, values} } })
	local function member_over(n)
		local o = over and over[n.id]
		if o == nil or (type(o) == "table" and o.__axes ~= nil) then
			return nil
		end
		return o
	end
	local function variant_of(n)
		local o = member_over(n)
		if o ~= nil then
			return o or nil
		end
		return n.variant
	end
	local function walk(nodes, parent)
		for _, n in U.list(nodes) do
			if type(n) == "table" then
				local axes_over = over and type(over[n.id]) == "table" and over[n.id].__axes
				if type(n.variantSet) == "string" and type(axes_over or n.variantAxes) == "table" then
					declared[n.variantSet] = declared[n.variantSet] or { axes = axes_over or n.variantAxes, container = n.id }
				end
				local v = variant_of(n)
				if (n.reusable == true or member_over(n)) and M.TYPES[n.type] and type(v) == "table" and type(v.set) == "string" and type(n.id) == "string" then
					local s = by[v.set]
					if not s then
						s = { name = v.set, members = {}, props = {}, names = {}, axes = {}, order = {} }
						by[v.set] = s
						table.insert(list, s)
					end
					table.insert(s.members, n.id)
					local p = {}
					for _, k in sorted_keys(v.props) do
						local x = text(v.props[k])
						if x then
							p[k] = x
						end
					end
					s.props[n.id] = p
					s.names[n.id] = n.name
					if parent and type(parent.variantSet) == "string" and parent.variantSet == v.set then
						s.container = s.container or parent.id
					end
					of[n.id] = v.set
				end
				walk(n.children, n)
			end
		end
	end
	walk(doc.children, nil)
	for _, s in list do
		local axes, at = {}, {}
		local d = declared[s.name]
		if d then
			s.container = s.container or d.container
			for _, a in U.list(d.axes) do
				if type(a) == "table" and type(a.name) == "string" and not at[a.name] then
					local e = { name = a.name, values = {}, has = {} }
					for _, v in U.list(a.values) do
						local x = text(v)
						if x and not e.has[x] then
							e.has[x] = true
							table.insert(e.values, x)
						end
					end
					at[a.name] = e
					table.insert(axes, e)
				end
			end
		end
		for _, id in s.members do
			for _, k in sorted_keys(s.props[id]) do
				local e = at[k]
				if not e then
					e = { name = k, values = {}, has = {} }
					at[k] = e
					table.insert(axes, e)
				end
				local x = s.props[id][k]
				if not e.has[x] then
					e.has[x] = true
					table.insert(e.values, x)
				end
			end
		end
		s.axes = axes
		s.axis = at
	end
	return { list = list, by = by, of = of }
end

local function matches(p: any, combo: any): boolean
	for k, v in combo do
		if p[k] ~= nil and p[k] ~= v then
			return false
		end
	end
	return true
end
M.matches = matches

-- the format's lookup: the first member matching `combo` on every axis it names
-- (wildcards match), or nil.
function M.first(s: any, combo: any): string?
	for _, id in s.members do
		if matches(s.props[id], combo) then
			return id
		end
	end
	return nil
end

-- A full combination from `want` (some axes), `base` (the member shown
-- now) and the axes' defaults.
function M.full(s: any, want: any, base: any?): any
	local c = {}
	for _, a in s.axes do
		local w = want and text(want[a.name])
		local b = base and base[a.name]
		c[a.name] = w or b or a.values[1]
	end
	return c
end

-- proto.luau's set shape ({ members, props }) with axes, in member order
-- (each axis' first value its default). Cached on `s`.
function M.as_set(s: any): any
	if type(s.axes) == "table" then
		return s
	end
	local axes, at = {}, {}
	for _, id in s.members do
		for _, k in sorted_keys(s.props[id]) do
			local e = at[k]
			if not e then
				e = { name = k, values = {} }
				at[k] = e
				table.insert(axes, e)
			end
			local x = s.props[id][k]
			if x ~= nil and not table.find(e.values, x) then
				table.insert(e.values, x)
			end
		end
	end
	s.axes = axes
	s.axis = at
	return s
end

-- The member an Instance shows for `want` (partial), starting from `base`:
-- the first exact match of the full combination; otherwise the member that
-- has every value of `want` (wildcards count) and the most of `base`'s
-- others, exact values before wildcards. nil when none has `want`.
function M.find(s: any, want: any, base: any?): string?
	if not s then
		return nil
	end
	local w = {}
	for k, v in (want or {}) do
		w[k] = text(v)
	end
	local hit = M.first(s, M.full(s, w, base))
	if hit then
		-- (an axis `want` names that a member has as a wildcard still counts)
		return hit
	end
	local best, score = nil, -1
	for _, id in s.members do
		local p = s.props[id]
		local ok, n = true, 0
		for k, v in w do
			if p[k] == v then
				n += 2
			elseif p[k] ~= nil then
				ok = false
				break
			end
		end
		if ok then
			for k, v in (base or {}) do
				if w[k] == nil and p[k] == v then
					n += 1
				end
			end
			if n > score then
				best, score = id, n
			end
		end
	end
	return best
end

local function combo_text(c: any, axes: any): string
	local parts = {}
	for _, a in axes do
		if c[a.name] ~= nil then
			table.insert(parts, `{a.name}={c[a.name]}`)
		end
	end
	return table.concat(parts, ", ")
end
M.combo_text = combo_text

-- Every combination of the set's axes (nil when more than MAX_COMBOS).
function M.combos(s: any): { any }?
	local total = 1
	for _, a in s.axes do
		total *= math.max(#a.values, 1)
		if total > M.MAX_COMBOS then
			return nil
		end
	end
	local out = { {} }
	for _, a in s.axes do
		local nxt = {}
		for _, c in out do
			for _, v in a.values do
				local c2 = table.clone(c)
				c2[a.name] = v
				table.insert(nxt, c2)
			end
		end
		if #a.values > 0 then
			out = nxt
		end
	end
	return out
end

-- One set's problems: { duplicates = { {id, of} }, unreachable = { {id,
-- by} }, uncovered = { combo text }, wildcards = { {id, axes} }, empty =
-- { axis }, too_many = bool, ok = bool }.
function M.diagnose_set(s: any): any
	local r = { set = s.name, members = #s.members, duplicates = {}, unreachable = {}, uncovered = {}, wildcards = {}, empty = {}, too_many = false }
	local seen = {}
	for _, id in s.members do
		local p = s.props[id]
		local key = {}
		local wild = {}
		for _, a in s.axes do
			if p[a.name] == nil then
				table.insert(wild, a.name)
				table.insert(key, a.name .. "=*")
			else
				table.insert(key, a.name .. "=" .. p[a.name])
			end
		end
		local k = table.concat(key, "\0")
		if seen[k] then
			table.insert(r.duplicates, { id = id, of = seen[k] })
		else
			seen[k] = id
		end
		if #wild > 0 then
			table.insert(r.wildcards, { id = id, axes = wild })
		end
	end
	for _, a in s.axes do
		if #a.values == 0 then
			table.insert(r.empty, a.name)
		end
	end
	local combos = M.combos(s)
	if not combos then
		r.too_many = true
	else
		local won = {}
		for _, c in combos do
			local id = M.first(s, c)
			if id then
				won[id] = won[id] or c
			else
				table.insert(r.uncovered, combo_text(c, s.axes))
			end
		end
		for _, id in s.members do
			if not won[id] then
				-- (who takes its combinations: the first earlier member that
				-- matches its own values)
				local by = nil
				for _, other in s.members do
					if other == id then
						break
					end
					local hits = true
					for k, v in s.props[id] do
						if s.props[other][k] ~= nil and s.props[other][k] ~= v then
							hits = false
							break
						end
					end
					if hits then
						by = other
						break
					end
				end
				table.insert(r.unreachable, { id = id, by = by })
			end
		end
	end
	r.ok = #r.duplicates == 0 and #r.unreachable == 0 and #r.empty == 0
	return r
end

-- Every set's problems, by name: { [set] = report }.
function M.diagnose(doc: any, over: any?): any
	local vs = M.sets(doc, over)
	local out = {}
	for _, s in vs.list do
		out[s.name] = M.diagnose_set(s)
	end
	return out, vs
end

-- Problems a report has, as short lines for people (names from `s`).
function M.lines(rep: any, s: any): { string }
	local function nm(id)
		return tostring(s and s.names[id] or id)
	end
	local out = {}
	for _, d in rep.duplicates do
		table.insert(out, `{nm(d.id)} repeats {nm(d.of)}`)
	end
	for _, u in rep.unreachable do
		local dup = false
		for _, d in rep.duplicates do
			if d.id == u.id then
				dup = true
			end
		end
		if not dup then
			table.insert(out, if u.by then `{nm(u.id)} is never shown: {nm(u.by)} comes first` else `{nm(u.id)} is never shown`)
		end
	end
	for _, a in rep.empty do
		table.insert(out, `{a} has no values`)
	end
	if #rep.uncovered > 0 then
		local shown = {}
		for i = 1, math.min(#rep.uncovered, 3) do
			table.insert(shown, rep.uncovered[i])
		end
		local more = if #rep.uncovered > 3 then ` and {#rep.uncovered - 3} more` else ""
		table.insert(out, `No variant for {table.concat(shown, "; ")}{more}`)
	end
	if rep.too_many then
		table.insert(out, `More than {M.MAX_COMBOS} combinations: coverage not checked`)
	end
	return out
end

-- A report's problems keyed so a rename doesn't count as new: { [key] = line }.
local function keyed(rep: any, s: any): { [string]: string }
	local function nm(id)
		return tostring(s and s.names[id] or id)
	end
	local out = {}
	local dup = {}
	for _, d in rep.duplicates do
		dup[d.id] = true
		out["dup:" .. d.id] = `{nm(d.id)} repeats {nm(d.of)}`
	end
	for _, u in rep.unreachable do
		if not dup[u.id] then
			out["unr:" .. u.id] = if u.by then `{nm(u.id)} is never shown: {nm(u.by)} comes first` else `{nm(u.id)} is never shown`
		end
	end
	for _, a in rep.empty do
		out["empty:" .. a] = `{a} has no values`
	end
	return out
end

-- What a change does before it's made: the problems it adds and removes.
-- `over` = { [member id] = new variant | false, [container] = { __axes } }.
-- Returns { added = { line }, fixed = { line }, after = report, ok = bool }.
function M.preview(doc: any, set: string, over: any): any
	local before, vs0 = M.diagnose(doc)
	local after, vs1 = M.diagnose(doc, over)
	-- (the change may rename the set)
	local new_name = set
	for _, v in over do
		if type(v) == "table" and type(v.set) == "string" then
			new_name = v.set
		end
	end
	local b = if before[set] then keyed(before[set], vs0.by[set]) else {}
	local rep = after[new_name]
	local a = if rep then keyed(rep, vs1.by[new_name]) else {}
	local added, fixed = {}, {}
	for k, l in a do
		if b[k] == nil then
			table.insert(added, l)
		end
	end
	for k, l in b do
		if a[k] == nil then
			table.insert(fixed, l)
		end
	end
	local nb = if before[set] then #before[set].uncovered else 0
	local na = if rep then #rep.uncovered else 0
	if na > nb then
		local shown = {}
		for i2 = 1, math.min(na, 3) do
			table.insert(shown, rep.uncovered[i2])
		end
		table.insert(added, `{na - nb} more combinations without a variant: {table.concat(shown, "; ")}`)
	elseif na < nb then
		table.insert(fixed, `{nb - na} fewer combinations without a variant`)
	end
	table.sort(added)
	table.sort(fixed)
	return { added = added, fixed = fixed, after = rep, ok = #added == 0 }
end

-- ── authoring: the ops a change sends, and its `over` for preview ───────

local function variant(set: string, props: any): any
	return { set = set, props = props }
end

local function axes_list(s: any, rename: any?, drop: string?, add: any?): { any }
	local out = {}
	for _, a in s.axes do
		if a.name ~= drop then
			local vals = {}
			for _, v in a.values do
				local x = if rename and rename.axis == a.name and rename.from == v then rename.to else v
				if not table.find(vals, x) then
					table.insert(vals, x)
				end
			end
			local name = if rename and rename.prop == a.name then rename.to_prop else a.name
			table.insert(out, { name = name, values = vals })
		end
	end
	if add then
		table.insert(out, { name = add.name, values = { add.value } })
	end
	return out
end

-- Ops + over from new props per member and the container's new axes.
local function result(s: any, props_of: { [string]: any }, axes: { any }?, new_name: string?): any
	local ops, over = {}, {}
	local name = new_name or s.name
	for _, id in s.members do
		local p = props_of[id] or s.props[id]
		local v = variant(name, p)
		over[id] = v
		if not U.equal(p, s.props[id]) or name ~= s.name then
			table.insert(ops, { op = "update", id = id, props = { variant = v } })
		end
	end
	if s.container and axes then
		over[s.container] = { __axes = axes }
		local cprops: any = { variantAxes = axes }
		if name ~= s.name then
			cprops.variantSet = name
		end
		table.insert(ops, { op = "update", id = s.container, props = cprops })
	end
	return { ops = ops, over = over, set = name }
end

local function check_name(x: any, what: string): string
	if type(x) ~= "string" or string.match(x, "^%s*$") then
		error(`bad_params: {what} needs a name`, 0)
	end
	local t = string.gsub(x, "^%s*(.-)%s*$", "%1")
	if string.find(t, "[=,]") then
		error(`bad_params: {what} can't hold "=" or ","`, 0)
	end
	return t
end

-- Set one member's value on an axis (nil value: any value, a wildcard).
function M.set_value(s: any, id: string, axis: string, value: string?): any
	if not s.props[id] then
		error(`bad_params: "{id}" isn't a variant of {s.name}`, 0)
	end
	local p = table.clone(s.props[id])
	p[axis] = if value == nil then nil else check_name(value, "A value")
	if next(p) == nil then
		error("bad_params: a variant keeps at least one value", 0)
	end
	local axes = axes_list(s)
	if value ~= nil then
		for _, a in axes do
			if a.name == axis and not table.find(a.values, p[axis]) then
				table.insert(a.values, p[axis])
			end
		end
	end
	return result(s, { [id] = p }, axes)
end

-- A new axis, every member at `value`.
function M.add_property(s: any, name: string, value: string): any
	name = check_name(name, "A property")
	value = check_name(value, "A value")
	if s.axis[name] then
		error(`bad_params: {s.name} already has {name}`, 0)
	end
	local props = {}
	for _, id in s.members do
		local p = table.clone(s.props[id])
		p[name] = value
		props[id] = p
	end
	return result(s, props, axes_list(s, nil, nil, { name = name, value = value }))
end

-- Drops an axis from every member (preview shows the duplicates it makes).
function M.remove_property(s: any, name: string): any
	if not s.axis[name] then
		error(`bad_params: {s.name} has no {name}`, 0)
	end
	if #s.axes <= 1 then
		error("bad_params: a set keeps at least one property", 0)
	end
	local props = {}
	for _, id in s.members do
		local p = table.clone(s.props[id])
		p[name] = nil
		if next(p) == nil then
			-- (all its values were wildcards: keep the first remaining axis' default)
			for _, a in s.axes do
				if a.name ~= name then
					p[a.name] = a.values[1]
					break
				end
			end
		end
		props[id] = p
	end
	return result(s, props, axes_list(s, nil, name))
end

function M.rename_property(s: any, from: string, to: string): any
	to = check_name(to, "A property")
	if not s.axis[from] then
		error(`bad_params: {s.name} has no {from}`, 0)
	end
	if to ~= from and s.axis[to] then
		error(`bad_params: {s.name} already has {to}`, 0)
	end
	local props = {}
	for _, id in s.members do
		local p = {}
		for k, v in s.props[id] do
			p[if k == from then to else k] = v
		end
		props[id] = p
	end
	return result(s, props, axes_list(s, { prop = from, to_prop = to }))
end

-- Renames a value on an axis in every member (merging into an existing
-- value shows its duplicates in the preview).
function M.rename_value(s: any, axis: string, from: string, to: string): any
	to = check_name(to, "A value")
	if not s.axis[axis] then
		error(`bad_params: {s.name} has no {axis}`, 0)
	end
	local props = {}
	for _, id in s.members do
		if s.props[id][axis] == from then
			local p = table.clone(s.props[id])
			p[axis] = to
			props[id] = p
		end
	end
	return result(s, props, axes_list(s, { axis = axis, from = from, to = to }))
end

-- Makes `axis`'s `value` its default (first in order).
function M.make_default(s: any, axis: string, value: string): any
	local axes = axes_list(s)
	for _, a in axes do
		if a.name == axis then
			local i = table.find(a.values, value)
			if i then
				table.remove(a.values, i)
				table.insert(a.values, 1, value)
			end
		end
	end
	return result(s, {}, axes)
end

function M.rename_set(s: any, to: string): any
	to = check_name(to, "A set")
	return result(s, {}, axes_list(s), to)
end

-- "Size=Large, State=Hover" (Figma's member names) as props, or nil.
function M.parse_name(name: any): any?
	if type(name) ~= "string" or not string.find(name, "=", 1, true) then
		return nil
	end
	local p = {}
	for part in string.gmatch(name, "[^,]+") do
		local k, v = string.match(part, "^%s*([^=]-)%s*=%s*(.-)%s*$")
		if not k or k == "" or v == "" then
			return nil
		end
		p[k] = v
	end
	return if next(p) then p else nil
end

-- A set name not used yet: `want`, or "want 2", "want 3" …
function M.free_name(vs: any, want: string): string
	if not vs.by[want] then
		return want
	end
	local i = 2
	while vs.by[`{want} {i}`] do
		i += 1
	end
	return `{want} {i}`
end

-- Combine top-level nodes into a new set inside a container frame (the format's
-- variants node): `nodes` = { node } as found (top-level, any Component
-- type). Returns { ops, set, container = template } where the first op
-- inserts the container; the caller then reparents with `reparent`.
-- Members take Figma-style names "Prop=Value" when they have them, else
-- "Property 1" = "Default", "Variant 2", ….
function M.combine(doc: any, nodes: { any }, want: string?): any
	if #nodes < 1 then
		error("bad_params: select the Components to combine", 0)
	end
	local vs = M.sets(doc)
	for _, n in nodes do
		if not M.TYPES[n.type] then
			error(`bad_params: a {tostring(n.type)} can't be a variant`, 0)
		end
		if type(n.variant) == "table" and vs.by[n.variant.set] then
			error(`bad_params: "{tostring(n.name)}" is already in {n.variant.set}`, 0)
		end
	end
	local base = want or (if type(nodes[1].name) == "string" then string.match(nodes[1].name, "^([^/=,]+)") else nil) or "Component"
	base = string.gsub(base, "^%s*(.-)%s*$", "%1")
	if base == "" then
		base = "Component"
	end
	local set = M.free_name(vs, base)
	local props, all = {}, true
	for i, n in nodes do
		local p = M.parse_name(n.name)
		if not p then
			all = false
		end
		props[i] = p
	end
	local axes, seen = {}, {}
	if all then
		for i in nodes do
			for _, k in sorted_keys(props[i]) do
				if not seen[k] then
					seen[k] = { name = k, values = {} }
					table.insert(axes, seen[k])
				end
				if not table.find(seen[k].values, props[i][k]) then
					table.insert(seen[k].values, props[i][k])
				end
			end
		end
	else
		local vals = {}
		for i in nodes do
			local v = if i == 1 then "Default" else `Variant {i}`
			props[i] = { ["Property 1"] = v }
			table.insert(vals, v)
		end
		axes = { { name = "Property 1", values = vals } }
	end
	local ops = {}
	for i, n in nodes do
		table.insert(ops, { op = "update", id = n.id, props = { reusable = true, variant = variant(set, props[i]) } })
	end
	-- the container: around the members' boxes, laid out in a row
	local x0, y0 = math.huge, math.huge
	for _, n in nodes do
		x0 = math.min(x0, U.num(n.x, 0))
		y0 = math.min(y0, U.num(n.y, 0))
	end
	local container = {
		type = "frame",
		name = set,
		x = x0 - 20,
		y = y0 - 20,
		layout = "horizontal",
		gap = 20,
		padding = 20,
		cornerRadius = 8,
		stroke = { fill = "#9747FF", thickness = 1, dashPattern = { 4, 4 } },
		variantSet = set,
		variantAxes = axes,
	}
	return { ops = ops, set = set, container = container, axes = axes, props = props }
end

-- ── swap ─────────────────────────────────────────────────────────────────

-- The Components an Instance of `ref` can swap to: { {id, name, set?} },
-- its own set's members first, then the rest by name. Leaves out `ref`
-- and Components that hold an Instance of `inside` (cycles).
function M.swap_choices(doc: any, ref: string, inside: { [string]: boolean }?): { any }
	local vs = M.sets(doc)
	local own = vs.of[ref]
	local mine, rest = {}, {}
	local function holds(n, depth)
		if depth > 32 then
			return false
		end
		if n.type == "instance" and inside and inside[n.ref] then
			return true
		end
		for _, c in U.list(n.children) do
			if holds(c, depth + 1) then
				return true
			end
		end
		return false
	end
	local function walk(nodes)
		for _, n in U.list(nodes) do
			if type(n) == "table" then
				if M.is_component(n) and n.id ~= ref and not (inside and inside[n.id]) and not holds(n, 0) then
					local e = { id = n.id, name = tostring(n.name or n.id), set = vs.of[n.id], type = n.type }
					table.insert(if own and e.set == own then mine else rest, e)
				end
				walk(n.children)
			end
		end
	end
	walk(doc.children)
	table.sort(rest, function(a, b)
		return string.lower(a.name) < string.lower(b.name)
	end)
	for _, e in rest do
		table.insert(mine, e)
	end
	return mine
end

return M
