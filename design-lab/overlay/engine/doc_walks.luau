--!nonstrict
-- (lab-perf/edit) What `scene` and `tree` look for in every layer of a Design:
-- its Components (engine/resolve.luau) and their variant sets (engine/proto.luau
-- `variant_sets`). Each answer used to walk the whole Design twice for them, two
-- or three times as long as drawing the Screen it was asked for. Here each root
-- is walked once and what was found is kept, so after an edit only the roots it
-- changed are walked.
--
-- A root's finds are kept while it is the same table and its text in the last
-- commit (`d.before.roots`) is the same: a commit, an undo, a redo and a rollback
-- each change one or the other for every root they change. (Texts are compared as
-- Luau compares strings, by identity.) Between a draft's changes and its commit
-- neither has changed yet: then (`d.drafting`, set by Edit.draft, with the Design
-- in use) everything is walked, as before, and nothing is kept.

local Resolve = require("./resolve")
local Proto = require("./proto")
local CompV = require("./comp_variants")
local U = require("./util")

local M = {}

M.stats = { roots = 0, whole = 0 } -- roots walked; answers that walked everything

-- { [Design held]: { roots = { [root] = { text, comps, vs } }, before, doc, out } }
local kept: { [any]: any } = setmetatable({}, { __mode = "k" }) :: any

-- For engine/layer_rows.luau, what rows can depend on outside their root:
-- `comp_sets` = { [Component] = its variant set or false }, `refs` = the Components its
-- Instances show (overrides can name more), `img` = it has a picture fill.
local function look(root: any): any
	M.stats.roots += 1
	local comps, comp_sets, refs = {}, {}, {}
	local img, in_sets = false, false
	local function pictures(fill: any)
		if type(fill) ~= "table" then
			return
		elseif fill[1] == nil then -- (one paint)
			img = fill.type == "image"
			return
		end
		for _, p in fill do
			if type(p) == "table" and p.type == "image" then
				img = true
			end
		end
	end
	local function overrides(v: any)
		if type(v) == "table" then
			if type(v.ref) == "string" then
				refs[v.ref] = true
			end
			if v.type == "image" then
				img = true
			end
			for _, x in v do
				overrides(x)
			end
		end
	end
	Resolve.walk({ root }, function(n)
		if CompV.is_component(n) then
			table.insert(comps, n)
			local v = n.variant
			local set = if type(v) == "table" and type(v.set) == "string" then v.set else false
			comp_sets[n.id] = set
			in_sets = in_sets or set ~= false
		end
		if type(n.ref) == "string" then
			refs[n.ref] = true
		end
		if n.descendants ~= nil then
			overrides(n.descendants)
		end
		if not img and n.fill ~= nil then
			pictures(n.fill)
		end
		return true
	end)
	-- (a variant set's members are Components: with none of them there is nothing to walk for)
	local vs = if in_sets then Proto.variant_sets({ children = { root } }) else { sets = {}, of = {} }
	return { comps = comps, vs = vs, comp_sets = comp_sets, refs = refs, img = img }
end

-- The roots' finds as one walk of them all gives them: { comps = { by, order }, vs }.
local function join(finds: { any }): any
	local by, order, sets, of = {}, {}, {}, {}
	for _, f in finds do
		for _, n in f.comps do
			if by[n.id] == nil then
				table.insert(order, n.id)
			end
			by[n.id] = n
		end
		for name, s in f.vs.sets do
			local all = sets[name]
			if not all then
				all = { members = {}, props = {} }
				sets[name] = all
			end
			for _, id in s.members do
				table.insert(all.members, id)
			end
			for id, p in s.props do
				all.props[id] = p
			end
		end
		for id, name in f.vs.of do
			of[id] = name
		end
	end
	return { comps = { by = by, order = order }, vs = { sets = sets, of = of } }
end

-- Everything walked now, nothing kept.
function M.fresh(doc: any): any
	local finds = {}
	for _, n in U.list(doc.children) do
		if type(n) == "table" then
			table.insert(finds, look(n))
		end
	end
	return join(finds)
end

-- For Design `d` as it is now. `busy`: some call is changing it.
function M.of(d: any, busy: boolean?): any
	if (busy and d.drafting) or type(d.before) ~= "table" or type(d.before.roots) ~= "table" then
		M.stats.whole += 1
		return M.fresh(d.doc)
	end
	local k = kept[d]
	if k and k.before == d.before and k.doc == d.doc and k.version == d.version then
		return k.out
	end
	local had = if k then k.roots else {}
	local roots, finds, of = {}, {}, {}
	for _, n in U.list(d.doc.children) do
		if type(n) == "table" then
			local text = d.before.roots[n.id]
			local f = had[n]
			if not f or f.text ~= text or text == nil then
				f = look(n)
				f.text = text
			end
			roots[n] = f
			of[n.id] = f
			table.insert(finds, f)
		end
	end
	local out = join(finds)
	out.finds = of -- { [root id] = what look() found }
	kept[d] = { roots = roots, before = d.before, doc = d.doc, version = d.version, out = out }
	return out
end

return M
