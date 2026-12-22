--!nonstrict
local SavedNames = require("./saved_names")
-- Linked design libraries and token management (parity 092-099).
--
-- A Design published as a library gives revisions: snapshots of its
-- Components (top-most reusable frames, with their variant sets) and its own
-- Tokens and Themes. A Design that links one holds the linked revision as a
-- hidden, locked root
--   { type = "frame", id = "lib~<prefix>", enabled = false, locked = true,
--     linked = { lid, rev }, children = <components> }
-- whose ids are "<prefix>:<original id>" (the format's `docId:name`), so Instances
-- keep their refs and overrides across revisions, and a missing library still
-- draws from the last snapshot. Its Tokens join doc.tokens tagged `lib = lid`.
-- `doc.libraries[lid]` = { name, prefix, rev, pin, watch, hash, src, uri?,
-- missing?, tokmap? }. Everything here is pure (doc tables in, doc tables
-- changed in place); engine/ext/p14_libraries.luau stores the revisions and
-- runs these inside one Designs.commit, so each action is one undo step.

local U = require("./util")
local Resolve = require("./resolve")
local Expr = require("./expr")

local M = {}

M.SEP = ":"
M.ROOT = "lib~"
M.MAX_ALIAS = 16

-- ── small helpers ────────────────────────────────────────────────────────

local function list(v: any): { any }
	return U.list(v)
end

local function sorted_keys(t: any): { any }
	local out = {}
	for k in t do
		table.insert(out, k)
	end
	table.sort(out, function(a, b)
		return tostring(a) < tostring(b)
	end)
	return out
end
M.sorted_keys = sorted_keys

-- A canonical text of any value: sorted keys, so equal data hashes equally.
local function canon(v: any, out: { string })
	local t = type(v)
	if t == "table" then
		if v == U.NULL then
			table.insert(out, "null")
			return
		end
		local n = #v
		local is_list = n > 0 or next(v) == nil
		if is_list then
			for k in v do
				if type(k) ~= "number" or k < 1 or k > n or k % 1 ~= 0 then
					is_list = false
					break
				end
			end
		end
		if is_list then
			table.insert(out, "[")
			for i = 1, n do
				if i > 1 then
					table.insert(out, ",")
				end
				canon(v[i], out)
			end
			table.insert(out, "]")
		else
			table.insert(out, "{")
			local first = true
			for _, k in sorted_keys(v) do
				local x = v[k]
				if type(k) == "string" and string.sub(k, 1, 2) == "__" then
					continue
				end
				if not first then
					table.insert(out, ",")
				end
				first = false
				table.insert(out, string.format("%q:", tostring(k)))
				canon(x, out)
			end
			table.insert(out, "}")
		end
	elseif t == "string" then
		table.insert(out, string.format("%q", v))
	elseif t == "number" then
		if v == math.floor(v) and math.abs(v) < 1e15 then
			table.insert(out, string.format("%d", v))
		else
			table.insert(out, string.format("%.6g", v))
		end
	else
		table.insert(out, tostring(v))
	end
end

function M.canon(v: any): string
	local out = {}
	canon(v, out)
	return table.concat(out)
end

-- FNV-1a, 32 bits, as 8 hex digits.
function M.hash(v: any): string
	local s = if type(v) == "string" then v else M.canon(v)
	local h = 2166136261
	for i = 1, #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = (h * 16777619) % 4294967296
	end
	return string.format("%08x", h)
end

function M.equal(a: any, b: any): boolean
	return M.canon(a) == M.canon(b)
end

local function slug(name: string): string
	local s = string.lower(name)
	s = string.gsub(s, "[^%w]+", "-")
	s = string.gsub(s, "^%-+", "")
	s = string.gsub(s, "%-+$", "")
	if s == "" then
		s = "lib"
	end
	return string.sub(s, 1, 12)
end

function M.valid_prefix(p: any): boolean
	return type(p) == "string" and p ~= "" and #p <= 40 and string.match(p, "^[%w%-_%.]+$") ~= nil
end

-- A prefix for `name` not taken in `doc` (the library's short name).
function M.free_prefix(doc: any, name: string, lid: string): string
	local taken = {}
	for _, e in (doc.libraries or {}) do
		if type(e) == "table" and e.prefix then
			taken[e.prefix] = true
		end
	end
	local base = slug(name)
	if not taken[base] then
		return base
	end
	local tail = string.lower((string.gsub(lid, "[^%w]", "")))
	local p = base .. "-" .. string.sub(tail, -4)
	local n = 2
	while taken[p] do
		p = base .. "-" .. n
		n += 1
	end
	return p
end

function M.is_root(n: any): boolean
	return type(n) == "table" and type(n.linked) == "table" and type(n.id) == "string" and string.sub(n.id, 1, #M.ROOT) == M.ROOT
end

function M.root_index(doc: any, lid: string): (number?, any)
	for i, n in list(doc.children) do
		if M.is_root(n) and n.linked.lid == lid then
			return i, n
		end
	end
	return nil, nil
end

-- The Design's own roots (no library roots).
function M.local_roots(doc: any): { any }
	local out = {}
	for _, n in list(doc.children) do
		if not M.is_root(n) then
			table.insert(out, n)
		end
	end
	return out
end

-- The lid a full id ("prefix:id") belongs to in `doc`, and the original id.
function M.owner(doc: any, id: any): (string?, string?)
	if type(id) ~= "string" then
		return nil, nil
	end
	local p, rest = string.match(id, "^([^:/]+):(.+)$")
	if not p then
		return nil, nil
	end
	for lid, e in (doc.libraries or {}) do
		if type(e) == "table" and e.prefix == p then
			return lid, rest
		end
	end
	return nil, rest
end

-- ── token references ─────────────────────────────────────────────────────

-- Names a value refers to ("$name", also inside expressions and actions).
local function refs_in(v: any, out: { [string]: number })
	if type(v) == "string" then
		local name = Resolve.reference(v)
		if name then
			out[name] = (out[name] or 0) + 1
		elseif Expr.inner(v) then
			for nm in string.gmatch(v, "%$([%w%-_%./]+)") do
				out[nm] = (out[nm] or 0) + 1
			end
		end
	elseif type(v) == "table" then
		if (v.action == "set" or v.action == "toggle") and type(v.var) == "string" then
			out[v.var] = (out[v.var] or 0) + 1
		end
		if v.action == "if" and type(v.cond) == "string" then
			for nm in string.gmatch(v.cond, "%$?([%a_][%w%-_%./]*)") do
				out[nm] = out[nm] or 0
			end
		end
		for k, x in v do
			if k ~= "id" and k ~= "name" then
				refs_in(x, out)
			end
		end
	end
end
M.refs_in = function(v: any): { [string]: number }
	local out = {}
	refs_in(v, out)
	return out
end

-- Rewrites "$from" to "$to" for every pair of `map` inside `v` (in place).
local function rename_in(v: any, map: { [string]: string })
	if type(v) ~= "table" then
		return
	end
	if (v.action == "set" or v.action == "toggle") and type(v.var) == "string" and map[v.var] then
		v.var = map[v.var]
	end
	for from, to in map do
		if v.action == "set" and Expr.inner(v.to) then
			v.to = Expr.rename(v.to, from, to)
		elseif v.action == "if" and type(v.cond) == "string" then
			v.cond = Expr.rename(v.cond, from, to)
		end
	end
	for k, x in v do
		if type(x) == "string" then
			local name = Resolve.reference(x)
			if name and map[name] then
				v[k] = "$" .. map[name]
			elseif Expr.inner(x) then
				local s = x
				for from, to in map do
					s = Expr.rename(s, from, to)
				end
				v[k] = s
			end
		elseif type(x) == "table" then
			rename_in(x, map)
		end
	end
end
M.rename_in = rename_in

-- A token's values as a list { { value, theme, sig } } sorted by sig.
function M.values_of(tok: any): { any }
	local t = Resolve.read_token("t", tok)
	if not t then
		return {}
	end
	local out = {}
	for _, c in t.values do
		table.insert(out, { value = c.value, theme = c.theme, sig = Resolve.sig(c.theme) })
	end
	table.sort(out, function(a, b)
		return a.sig < b.sig
	end)
	return out
end

-- The tokens a token's values alias ("$other").
local function alias_targets(tok: any): { string }
	local out, seen = {}, {}
	for _, c in M.values_of(tok) do
		local r = Resolve.reference(c.value)
		if r and not seen[r] then
			seen[r] = true
			table.insert(out, r)
		end
	end
	table.sort(out)
	return out
end
M.alias_targets = alias_targets

-- Token alias cycles: { [name] = { "a", "b", "a" } } for every token on one.
function M.cycles(tokens: any): { [string]: { string } }
	local out = {}
	local state = {} -- 1 visiting, 2 done
	local stack = {}
	local function visit(name: string)
		if state[name] == 2 then
			return
		end
		if state[name] == 1 then
			local path, on = {}, false
			for _, s in stack do
				if s == name then
					on = true
				end
				if on then
					table.insert(path, s)
				end
			end
			table.insert(path, name)
			for i = 1, #path - 1 do
				out[path[i]] = out[path[i]] or path
			end
			return
		end
		state[name] = 1
		table.insert(stack, name)
		local tok = tokens[name]
		if tok then
			for _, t in alias_targets(tok) do
				if tokens[t] then
					visit(t)
				end
			end
		end
		table.remove(stack)
		state[name] = 2
	end
	for _, name in sorted_keys(tokens or {}) do
		visit(name)
	end
	return out
end

-- Tokens `names` need, transitively through aliases (themselves included).
function M.closure(tokens: any, names: { string }): { string }
	local seen, out = {}, {}
	local function add(n: string)
		if seen[n] or not tokens[n] then
			return
		end
		seen[n] = true
		table.insert(out, n)
		for _, t in alias_targets(tokens[n]) do
			add(t)
		end
	end
	for _, n in names do
		add(n)
	end
	table.sort(out)
	return out
end

-- Usage per token: { [name] = { layers = n, tokens = n, actions = n } }.
-- Layers count once per node that refers to the token (Instances included,
-- library roots left out); tokens count aliases to it.
function M.usage(doc: any): { [string]: any }
	local out = {}
	for name in (doc.tokens or {}) do
		out[name] = { layers = 0, tokens = 0, ids = {} }
	end
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		local own = {}
		for k, v in n do
			if k ~= "children" and k ~= "id" and k ~= "name" then
				refs_in(v, own)
			end
		end
		for name in own do
			local u = out[name]
			if u then
				u.layers += 1
				if #u.ids < 64 then
					table.insert(u.ids, n.id)
				end
			end
		end
		for _, c in list(n.children) do
			walk(c)
		end
	end
	for _, r in M.local_roots(doc) do
		walk(r)
	end
	for name, tok in (doc.tokens or {}) do
		for _, t in alias_targets(tok) do
			if out[t] and t ~= name then
				out[t].tokens += 1
			end
		end
	end
	return out
end

-- ── snapshots (publish) ──────────────────────────────────────────────────

-- Which layers can be Components: lane 13's rule (any drawable type, as in
-- the file format) when it is in the plugin, else the same list.
local COMPONENT_TYPES = { frame = true, rectangle = true, ellipse = true, polygon = true, path = true, text = true, icon = true, line = true }
local comp_rule: ((any) -> boolean)? = nil
local function is_component(n: any): boolean
	if comp_rule == nil then
		local ok, CompV = pcall(function()
			return require("./comp_variants")
		end)
		if ok and type(CompV) == "table" and type(CompV.is_component) == "function" then
			comp_rule = CompV.is_component
		else
			comp_rule = function(x: any): boolean
				return type(x) == "table" and x.reusable == true and COMPONENT_TYPES[x.type] == true
			end
		end
	end
	return (comp_rule :: any)(n)
end
M.is_component = is_component

-- The Component trees a Design publishes: top-most Components outside
-- library roots. Variant members stay with their set (by `variant.set`).
local function components_of(doc: any): { any }
	local out = {}
	local function walk(nodes: any)
		for _, n in list(nodes) do
			if type(n) == "table" then
				if is_component(n) then
					table.insert(out, n)
				else
					walk(n.children)
				end
			end
		end
	end
	walk(M.local_roots(doc))
	return out
end
M.components_of = components_of

local function strip(n: any): any
	local c = U.deep_copy(n)
	local function clean(x)
		if type(x) ~= "table" then
			return
		end
		x.locked = nil
		x.inProgressBy = nil
		x.inProgress = nil
		for k in table.clone(x) do
			if type(k) == "string" and string.sub(k, 1, 2) == "__" then
				x[k] = nil
			end
		end
		for _, ch in list(x.children) do
			clean(ch)
		end
	end
	clean(c)
	-- a published Component sits at its own origin
	c.x, c.y = nil, nil
	return c
end

local function ids_in(n: any, out: { [string]: boolean })
	if type(n) ~= "table" then
		return
	end
	if type(n.id) == "string" then
		out[n.id] = true
	end
	for _, c in list(n.children) do
		ids_in(c, out)
	end
end

-- Libraries the trees refer to through prefixed refs: { [lid] = { name, prefix } }.
local function deps_of(doc: any, trees: { any }): any
	local out = {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if n.type == "instance" then
			local lid = M.owner(doc, n.ref)
			if lid and doc.libraries[lid] then
				out[lid] = { name = doc.libraries[lid].name, prefix = doc.libraries[lid].prefix }
			end
		end
		for _, c in list(n.children) do
			walk(c)
		end
	end
	for _, t in trees do
		walk(t)
	end
	return out
end

-- A revision of `doc` as library `meta` = { lid, name, rev, description? }.
-- Tokens: the Design's own (no `lib` tag) plus library tokens its
-- Components use, so a consumer gets every value it draws with.
function M.snapshot(doc: any, meta: any): any
	local comps = {}
	local hashes = { comps = {}, tokens = {} }
	local names = {}
	for _, n in components_of(doc) do
		local c = strip(n)
		table.insert(comps, c)
		hashes.comps[c.id] = M.hash(c)
		names[c.id] = c.name
	end
	local tokens = {}
	for name, tok in (doc.tokens or {}) do
		if tok.lib == nil and Resolve.read_token(name, tok) then
			local t = U.deep_copy(tok)
			t.lib = nil
			tokens[name] = t
		end
	end
	-- library tokens the Components use come along (as the library's own)
	local used = {}
	for _, c in comps do
		refs_in(c, used)
	end
	for _, name in M.closure(doc.tokens or {}, sorted_keys(used)) do
		if tokens[name] == nil and doc.tokens[name] then
			local t = U.deep_copy(doc.tokens[name])
			t.lib = nil
			tokens[name] = t
		end
	end
	for _, name in M.closure(tokens, sorted_keys(tokens)) do
		hashes.tokens[name] = M.hash(tokens[name])
	end
	local themes = {}
	for axis, values in (doc.themes or {}) do
		if type(values) == "table" then
			themes[axis] = table.clone(values)
		end
	end
	table.sort(comps, function(a, b)
		return tostring(a.id) < tostring(b.id)
	end)
	local snap = {
		lid = meta.lid,
		name = meta.name,
		rev = meta.rev,
		description = meta.description,
		components = comps,
		tokens = tokens,
		themes = themes,
		deps = deps_of(doc, comps),
		hashes = hashes,
	}
	snap.hash = M.hash({ hashes.comps, hashes.tokens, themes })
	return snap
end

-- A snapshot read from a file: its hashes from its content, not from what
-- the file says (a followed file may be edited by another app).
function M.rehash(snap: any): any
	local hashes = { comps = {}, tokens = {} }
	for _, c in list(snap.components) do
		hashes.comps[c.id] = M.hash(c)
	end
	for _, name in M.closure(snap.tokens or {}, sorted_keys(snap.tokens or {})) do
		hashes.tokens[name] = M.hash(snap.tokens[name])
	end
	snap.hashes = hashes
	snap.hash = M.hash({ hashes.comps, hashes.tokens, snap.themes or {} })
	return snap
end

-- Checks a snapshot from storage or a file; nil and why when unusable.
function M.check(snap: any): (boolean, string?)
	if type(snap) ~= "table" then
		return false, "not a library"
	end
	if type(snap.lid) ~= "string" or snap.lid == "" then
		return false, "the library has no id"
	end
	if type(snap.name) ~= "string" then
		return false, "the library has no name"
	end
	if type(snap.rev) ~= "number" then
		return false, "the library has no revision"
	end
	if type(snap.components) ~= "table" or type(snap.tokens) ~= "table" then
		return false, "the library has no components or variables"
	end
	for _, c in list(snap.components) do
		if type(c) ~= "table" or type(c.id) ~= "string" or not is_component(c) then
			return false, "a library component is malformed"
		end
	end
	for name, tok in snap.tokens do
		local _, why = Resolve.read_token(name, tok)
		if why then
			return false, why
		end
	end
	return true, nil
end

-- ── materialising a revision ─────────────────────────────────────────────

-- `id` as it appears in the consumer: prefixed when the library owns it.
local function prefixed(own: { [string]: boolean }, prefix: string, id: any): any
	if type(id) == "string" and own[id] then
		return prefix .. M.SEP .. id
	end
	return id
end

-- A descendant key ("a" or "a/b") with each owned segment prefixed.
local function prefixed_key(own: { [string]: boolean }, prefix: string, key: string): string
	local parts = {}
	for seg in string.gmatch(key, "[^/]+") do
		table.insert(parts, prefixed(own, prefix, seg))
	end
	return table.concat(parts, "/")
end

-- The library's trees as the consumer holds them.
-- `deps` = { [source prefix] = consumer prefix } for library-on-library refs.
local function localise(snap: any, prefix: string, tokmap: { [string]: string }, deps: { [string]: string }): { any }
	local own = {}
	for _, c in list(snap.components) do
		ids_in(c, own)
	end
	local function rekey_ref(r: any): any
		if type(r) ~= "string" then
			return r
		end
		if own[r] then
			return prefix .. M.SEP .. r
		end
		local p, rest = string.match(r, "^([^:/]+):(.+)$")
		if p and deps[p] then
			return deps[p] .. M.SEP .. rest
		end
		return r
	end
	local function walk(n: any)
		n.id = prefixed(own, prefix, n.id)
		if n.type == "instance" then
			n.ref = rekey_ref(n.ref)
			if type(n.descendants) == "table" then
				local d = {}
				for k, v in n.descendants do
					local nk = if type(k) == "string" then prefixed_key(own, prefix, k) else k
					if type(v) == "table" and v.type ~= nil then
						local repl = U.deep_copy(v)
						walk(repl)
						d[nk] = repl
					else
						d[nk] = v
					end
				end
				n.descendants = d
			end
		end
		if type(n.variant) == "table" and type(n.variant.set) == "string" and not string.find(n.variant.set, M.SEP, 1, true) then
			n.variant.set = prefix .. M.SEP .. n.variant.set
		end
		for _, c in list(n.children) do
			walk(c)
		end
	end
	local out = {}
	for _, c in list(snap.components) do
		local t = U.deep_copy(c)
		walk(t)
		if next(tokmap) then
			rename_in(t, tokmap)
		end
		table.insert(out, t)
	end
	return out
end

-- Lays the components out in a row inside the hidden root (so their boxes
-- and thumbnails make sense).
local function arrange(trees: { any })
	local x = 0
	for _, t in trees do
		t.x, t.y = x, 0
		local w = if type(t.width) == "number" then t.width else 320
		x += w + 80
	end
end

-- Merges a library's Themes into the Design's: missing axes join, missing
-- values join after the Design's own (whose order, the default first, stays).
-- Returns the changes { { axis, values = added } }.
function M.merge_themes(doc: any, themes: any): { any }
	local changes = {}
	doc.themes = doc.themes or {}
	for _, axis in sorted_keys(themes or {}) do
		local values = themes[axis]
		if type(values) == "table" then
			local have = doc.themes[axis]
			if type(have) ~= "table" then
				doc.themes[axis] = table.clone(values)
				table.insert(changes, { axis = axis, values = table.clone(values), new = true })
			else
				local added = {}
				for _, v in values do
					if not table.find(have, v) then
						table.insert(have, v)
						table.insert(added, v)
					end
				end
				if #added > 0 then
					table.insert(changes, { axis = axis, values = added })
				end
			end
		end
	end
	return changes
end

-- The conflicts linking `snap` into `doc` would meet: tokens the Design
-- already has (locally or from another library) with different values.
-- { { name, kind, existing = values, incoming = values, deps, suggestion, from } }
function M.token_conflicts(doc: any, tokens: any, lid: string?): { any }
	local out = {}
	local have = doc.tokens or {}
	local mapped = {}
	local entry = lid and doc.libraries and doc.libraries[lid]
	if entry and type(entry.tokmap) == "table" then
		mapped = entry.tokmap
	end
	local taken = {}
	for n in have do
		taken[n] = true
	end
	for _, name in sorted_keys(tokens or {}) do
		local tok = tokens[name]
		local there = have[name]
		if mapped[name] ~= nil then
			continue -- decided at an earlier link
		end
		if there and not (lid and there.lib == lid) then
			local a, b = U.deep_copy(there), U.deep_copy(tok)
			a.lib, b.lib = nil, nil
			if not M.equal(a, b) then
				local suggestion = M.free_name(taken, name)
				taken[suggestion] = true
				local deps = {}
				for _, d in M.closure(tokens, { name }) do
					if d ~= name then
						table.insert(deps, { name = d, incoming = M.values_of(tokens[d]), existing = if have[d] then M.values_of(have[d]) else nil })
					end
				end
				table.insert(out, {
					name = name,
					kind = tok.type,
					existing = M.values_of(there),
					incoming = M.values_of(tok),
					existing_kind = there.type,
					deps = deps,
					suggestion = suggestion,
					from = there.lib,
				})
			end
		end
	end
	return out
end

-- A name like `name` that `taken` lacks ("name-2", "name-3", ...).
function M.free_name(taken: any, name: string): string
	local base = string.gsub(name, "%-%d+$", "")
	local n = 2
	local cand = base .. "-" .. n
	while taken[cand] do
		n += 1
		cand = base .. "-" .. n
	end
	return cand
end

-- Applies a revision's tokens. `decisions` = { [name] = "existing" | "rename"
-- | { rename = "new-name" } } for conflicts (default: rename, as the format's
-- dialog). Returns tokmap (incoming name -> name used) and a report.
local function apply_tokens(doc: any, lid: string, snap: any, decisions: any, keep_map: any): (any, any)
	doc.tokens = doc.tokens or {}
	local tokmap = if type(keep_map) == "table" then table.clone(keep_map) else {}
	local report = { added = {}, updated = {}, kept = {}, renamed = {}, removed = {}, localised = {} }
	local conflicts = {}
	for _, c in M.token_conflicts(doc, snap.tokens, lid) do
		conflicts[c.name] = c
	end
	local taken = {}
	for n in doc.tokens do
		taken[n] = true
	end
	for _, name in sorted_keys(snap.tokens) do
		if tokmap[name] == nil and conflicts[name] then
			local d = decisions and decisions[name]
			if d == "existing" then
				tokmap[name] = name
				table.insert(report.kept, name)
			else
				local new = if type(d) == "table" and type(d.rename) == "string" then d.rename else conflicts[name].suggestion
				if not string.match(new, "^[%w%-_%./]+$") or (taken[new] and not (doc.tokens[new] and doc.tokens[new].lib == lid)) then
					new = M.free_name(taken, name)
				end
				taken[new] = true
				tokmap[name] = new
				table.insert(report.renamed, { from = name, to = new })
			end
		end
	end
	-- aliases inside the library follow its renames
	local renames = {}
	for from, to in tokmap do
		if from ~= to then
			renames[from] = to
		end
	end
	local incoming = {}
	for name, tok in snap.tokens do
		local target = tokmap[name] or name
		local t = U.deep_copy(tok)
		if next(renames) then
			local holder = { t }
			rename_in(holder, renames)
			t = holder[1]
		end
		t.lib = lid
		incoming[target] = { from = name, tok = t }
	end
	-- library tokens gone from this revision: dropped, or kept local when used
	local usage = M.usage(doc)
	for name, tok in table.clone(doc.tokens) do
		if tok.lib == lid and incoming[name] == nil then
			local u = usage[name]
			if u and (u.layers > 0 or u.tokens > 0) then
				local t = U.deep_copy(tok)
				t.lib = nil
				doc.tokens[name] = t
				table.insert(report.localised, name)
			else
				doc.tokens[name] = nil
				table.insert(report.removed, name)
			end
		end
	end
	for _, target in sorted_keys(incoming) do
		local inc = incoming[target]
		local there = doc.tokens[target]
		if tokmap[inc.from] == inc.from and there ~= nil and there.lib ~= lid then
			continue -- "Use existing": the Design's own value stays
		end
		if there == nil then
			table.insert(report.added, target)
			doc.tokens[target] = inc.tok
		elseif not M.equal(there, inc.tok) then
			table.insert(report.updated, target)
			doc.tokens[target] = inc.tok
		end
	end
	table.sort(report.added)
	table.sort(report.updated)
	table.sort(report.removed)
	table.sort(report.localised)
	return tokmap, report
end

-- Links (or moves to) revision `snap` of a library in `doc`.
-- opts = { prefix?, pin?, watch?, src?, uri?, decisions?, deps? ({ [src prefix] = consumer prefix }) }.
-- Returns a report { lid, rev, prefix, tokens = report, themes = changes,
-- components = n, kept_removed = { ids } }.
function M.link(doc: any, snap: any, opts: any?): any
	local ok, why = M.check(snap)
	if not ok then
		error({ draft_error = `can't link the library: {why}` }, 0)
	end
	local o = opts or {}
	doc.libraries = doc.libraries or {}
	local lid = snap.lid
	local entry = doc.libraries[lid]
	local prefix = (entry and entry.prefix) or o.prefix
	if prefix == nil or not M.valid_prefix(prefix) then
		prefix = M.free_prefix(doc, snap.name, lid)
	end
	for other, e in doc.libraries do
		if other ~= lid and type(e) == "table" and e.prefix == prefix then
			error({ draft_error = `the prefix "{prefix}" is already used by {tostring(e.name)}` }, 0)
		end
	end
	-- dependencies: their consumer prefixes
	local deps = {}
	for dlid, d in (snap.deps or {}) do
		local here = doc.libraries[dlid]
		if here and here.prefix and d.prefix then
			deps[d.prefix] = here.prefix
		end
	end
	if type(o.deps) == "table" then
		for k, v in o.deps do
			deps[k] = v
		end
	end
	local tokmap, treport = apply_tokens(doc, lid, snap, o.decisions, entry and entry.tokmap)
	local renames = {}
	for from, to in tokmap do
		if from ~= to then
			renames[from] = to
		end
	end
	local trees = localise(snap, prefix, renames, deps)
	arrange(trees)
	-- Components dropped from this revision that Instances still use stay
	-- (marked), so nothing in the Design breaks; the diff lists them.
	local idx, root = M.root_index(doc, lid)
	local kept_removed = {}
	if root then
		local now = {}
		for _, t in trees do
			now[t.id] = true
		end
		local used = M.instance_counts(doc)
		for _, old in list(root.children) do
			if not now[old.id] and (used[old.id] or 0) > 0 then
				old.removedIn = snap.rev
				table.insert(trees, old)
				table.insert(kept_removed, old.id)
			end
		end
	end
	local node = {
		type = "frame",
		id = M.ROOT .. prefix,
		name = `Library {snap.name}`,
		enabled = false,
		locked = true,
		layout = "none",
		x = -100000,
		y = -100000,
		linked = { lid = lid, rev = snap.rev },
		children = trees,
	}
	if idx then
		doc.children[idx] = node
	else
		doc.children = list(doc.children)
		table.insert(doc.children, node)
	end
	local themes = M.merge_themes(doc, snap.themes)
	local stored_map = {}
	for k, v in tokmap do
		stored_map[k] = v
	end
	doc.libraries[lid] = {
		name = snap.name,
		prefix = prefix,
		rev = snap.rev,
		hash = snap.hash,
		pin = if o.pin ~= nil then o.pin == true elseif entry then entry.pin == true else false,
		watch = if o.watch ~= nil then o.watch == true elseif entry then entry.watch ~= false else true,
		src = o.src or (entry and entry.src) or "lab",
		uri = o.uri or (entry and entry.uri),
		tokmap = if next(stored_map) then stored_map else nil,
		missing = nil,
	}
	return {
		lid = lid,
		rev = snap.rev,
		prefix = prefix,
		tokens = treport,
		themes = themes,
		components = #trees - #kept_removed,
		kept_removed = kept_removed,
	}
end

-- Instances per component id over the Design's own roots (nested Instances
-- inside local Components count too).
function M.instance_counts(doc: any): { [string]: number }
	local out = {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if n.type == "instance" and type(n.ref) == "string" then
			out[n.ref] = (out[n.ref] or 0) + 1
		end
		for _, c in list(n.children) do
			walk(c)
		end
		if type(n.descendants) == "table" then
			for _, v in n.descendants do
				if type(v) == "table" and v.type ~= nil then
					walk(v)
				end
			end
		end
	end
	for _, r in M.local_roots(doc) do
		walk(r)
	end
	return out
end

-- The ids of the Design's own Instances of components of `lid`.
function M.instances_of(doc: any, lid: string): { string }
	local e = doc.libraries and doc.libraries[lid]
	if not e then
		return {}
	end
	local pre = e.prefix .. M.SEP
	local out = {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if n.type == "instance" and type(n.ref) == "string" and string.sub(n.ref, 1, #pre) == pre and type(n.id) == "string" then
			table.insert(out, n.id)
		end
		for _, c in list(n.children) do
			walk(c)
		end
	end
	for _, r in M.local_roots(doc) do
		walk(r)
	end
	return out
end

-- ── diff between revisions ───────────────────────────────────────────────

-- What moving library `lid` of `doc` from snapshot `a` (the linked one, or
-- nil when it was never stored) to `b` changes, and what it touches here.
function M.diff(doc: any, a: any, b: any): any
	local e = doc.libraries and doc.libraries[b.lid] or {}
	local prefix = e.prefix or "?"
	local counts = M.instance_counts(doc)
	local usage = M.usage(doc)
	local tokmap = e.tokmap or {}
	local function comp_map(s)
		local out = {}
		if s then
			for _, c in list(s.components) do
				out[c.id] = c
			end
		end
		return out
	end
	local ca, cb = comp_map(a), comp_map(b)
	local comps = {}
	local impacted = 0
	local ids = {}
	for id in ca do
		ids[id] = true
	end
	for id in cb do
		ids[id] = true
	end
	for _, id in sorted_keys(ids) do
		local x, y = ca[id], cb[id]
		local status
		if x and not y then
			status = "removed"
		elseif y and not x then
			status = "added"
		elseif M.hash(strip(x)) ~= M.hash(strip(y)) then
			status = "changed"
		else
			status = "same"
		end
		local n = counts[prefix .. M.SEP .. id] or 0
		if status ~= "same" and status ~= "added" then
			impacted += n
		end
		table.insert(comps, { id = id, full = prefix .. M.SEP .. id, name = (y or x).name, status = status, instances = n })
	end
	local toks = {}
	local names = {}
	for n in (a and a.tokens or {}) do
		names[n] = true
	end
	for n in b.tokens do
		names[n] = true
	end
	local layers = 0
	for _, name in sorted_keys(names) do
		local x, y = a and a.tokens[name], b.tokens[name]
		local status
		if x and not y then
			status = "removed"
		elseif y and not x then
			status = "added"
		elseif not M.equal(x, y) then
			status = "changed"
		else
			status = "same"
		end
		local here = tokmap[name] or name
		local u = usage[here]
		local kept = tokmap[name] == name and doc.tokens and doc.tokens[name] and doc.tokens[name].lib ~= b.lid
		if status ~= "same" and u then
			layers += u.layers
		end
		table.insert(toks, {
			name = name,
			local_name = here,
			status = status,
			kind = (y or x).type,
			before = if x then M.values_of(x) else nil,
			after = if y then M.values_of(y) else nil,
			layers = if u then u.layers else 0,
			kept_local = kept or nil,
		})
	end
	local themes = {}
	for _, axis in sorted_keys(b.themes or {}) do
		local have = doc.themes and doc.themes[axis]
		local added = {}
		for _, v in list(b.themes[axis]) do
			if type(have) ~= "table" or not table.find(have, v) then
				table.insert(added, v)
			end
		end
		if #added > 0 then
			table.insert(themes, { axis = axis, values = added, new = type(have) ~= "table" })
		end
	end
	local changed = 0
	for _, c in comps do
		if c.status ~= "same" then
			changed += 1
		end
	end
	for _, t in toks do
		if t.status ~= "same" then
			changed += 1
		end
	end
	return {
		lid = b.lid,
		name = b.name,
		from = a and a.rev,
		to = b.rev,
		components = comps,
		tokens = toks,
		themes = themes,
		impacted = impacted,
		layers = layers,
		changes = changed + #themes,
	}
end

-- ── remove, detach, local substitute, relink ─────────────────────────────

-- Removes library `lid` (the format's Remove): its root, its tokens not used here,
-- its entry. Instances of it stop resolving (the dialog says how many).
function M.unlink(doc: any, lid: string): any
	local e = doc.libraries and doc.libraries[lid]
	if not e then
		error({ draft_error = "that library isn't linked" }, 0)
	end
	local broken = M.instances_of(doc, lid)
	local idx = M.root_index(doc, lid)
	if idx then
		table.remove(doc.children, idx)
	end
	local usage = M.usage(doc)
	local kept = {}
	for name, tok in table.clone(doc.tokens or {}) do
		if tok.lib == lid then
			local u = usage[name]
			if u and (u.layers > 0 or u.tokens > 0) then
				local t = U.deep_copy(tok)
				t.lib = nil
				doc.tokens[name] = t
				table.insert(kept, name)
			else
				doc.tokens[name] = nil
			end
		end
	end
	doc.libraries[lid] = nil
	if next(doc.libraries) == nil then
		doc.libraries = nil
	end
	table.sort(kept)
	return { broken = broken, kept_tokens = kept }
end

-- Library tokens become the Design's own.
local function localise_tokens(doc: any, lid: string): { string }
	local out = {}
	for name, tok in (doc.tokens or {}) do
		if tok.lib == lid then
			tok.lib = nil
			table.insert(out, name)
		end
	end
	table.sort(out)
	return out
end

-- Detach: every Instance of the library becomes a plain frame tree with
-- its overrides baked in (`expand(node)` from the caller, the resolver's
-- expansion, Tokens kept as references); its tokens become local; the
-- library goes.
function M.detach(doc: any, lid: string, expand: (any) -> any?): any
	local e = doc.libraries and doc.libraries[lid]
	if not e then
		error({ draft_error = "that library isn't linked" }, 0)
	end
	local pre = e.prefix .. M.SEP
	local detached = 0
	local function walk(nodes: { any })
		for i, n in nodes do
			if type(n) == "table" then
				if n.type == "instance" and type(n.ref) == "string" and string.sub(n.ref, 1, #pre) == pre then
					local x = expand(n)
					if x then
						nodes[i] = x
						detached += 1
					end
				end
				if type(nodes[i].children) == "table" then
					walk(nodes[i].children)
				end
			end
		end
	end
	local roots = M.local_roots(doc)
	walk(roots)
	-- write back the possibly replaced roots
	local j = 1
	for i, n in doc.children do
		if not M.is_root(n) then
			doc.children[i] = roots[j]
			j += 1
		end
	end
	local toks = localise_tokens(doc, lid)
	local idx = M.root_index(doc, lid)
	if idx then
		table.remove(doc.children, idx)
	end
	doc.libraries[lid] = nil
	if next(doc.libraries) == nil then
		doc.libraries = nil
	end
	return { detached = detached, tokens = toks }
end

-- Local substitute: the library's components become the Design's own (a
-- visible "<name> components" root, ids kept so every Instance and override
-- still matches), its tokens local, the link gone. `at` = { x, y } for the root.
function M.substitute(doc: any, lid: string, at: any?): any
	local e = doc.libraries and doc.libraries[lid]
	if not e then
		error({ draft_error = "that library isn't linked" }, 0)
	end
	local idx, root = M.root_index(doc, lid)
	local kids = if root then list(root.children) else {}
	local frame = {
		type = "frame",
		id = "sub~" .. e.prefix,
		name = `{e.name} components`,
		x = if at then at.x else 0,
		y = if at then at.y else 0,
		layout = "horizontal",
		gap = 80,
		padding = 40,
		children = kids,
	}
	for _, k in kids do
		k.x, k.y = nil, nil
		k.removedIn = nil
	end
	if idx then
		doc.children[idx] = frame
	else
		table.insert(doc.children, frame)
	end
	local toks = localise_tokens(doc, lid)
	doc.libraries[lid] = nil
	if next(doc.libraries) == nil then
		doc.libraries = nil
	end
	return { components = #kids, tokens = toks, root = frame.id }
end

-- Relink: Instances of library `old` move to library snapshot `snap` (a
-- different library, or the same one found again). Components match by
-- original id, then by name; descendant keys follow by prefix. Returns the
-- link report plus { matched, unmatched = { ids } } (unmatched Instances
-- keep drawing: their old components stay as a local substitute).
function M.relink(doc: any, old: string, snap: any, opts: any?): any
	local e = doc.libraries and doc.libraries[old]
	if not e then
		error({ draft_error = "that library isn't linked" }, 0)
	end
	if snap.lid == old then
		local r = M.link(doc, snap, opts)
		r.matched, r.unmatched = #M.instances_of(doc, old), {}
		return r
	end
	local ok, why = M.check(snap)
	if not ok then
		error({ draft_error = `can't relink: {why}` }, 0)
	end
	local _, root = M.root_index(doc, old)
	local old_by_id, old_names = {}, {}
	for _, c in list(root and root.children) do
		local orig = string.sub(c.id, #e.prefix + 2)
		old_by_id[orig] = c
		old_names[orig] = c.name
	end
	local new_by_id, new_by_name = {}, {}
	for _, c in list(snap.components) do
		new_by_id[c.id] = c
		if type(c.name) == "string" and new_by_name[c.name] == nil then
			new_by_name[c.name] = c
		end
	end
	local map, unmatched = {}, {}
	for orig in old_by_id do
		local hit = new_by_id[orig] or (old_names[orig] and new_by_name[old_names[orig]])
		if hit then
			map[orig] = hit.id
		end
	end
	local o = table.clone(opts or {})
	local report = M.link(doc, snap, o)
	local np = report.prefix
	local op = e.prefix
	local pre = op .. M.SEP
	local matched = 0
	local unmatched_comps = {}
	local function rekey(k: string, same_ids: boolean): string?
		local parts = {}
		for seg in string.gmatch(k, "[^/]+") do
			if string.sub(seg, 1, #pre) == pre then
				if not same_ids then
					return nil
				end
				seg = np .. M.SEP .. string.sub(seg, #pre + 1)
			end
			table.insert(parts, seg)
		end
		return table.concat(parts, "/")
	end
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if n.type == "instance" and type(n.ref) == "string" and string.sub(n.ref, 1, #pre) == pre then
			local orig = string.sub(n.ref, #pre + 1)
			local to = map[orig]
			if to then
				local same_ids = to == orig
				n.ref = np .. M.SEP .. to
				if type(n.descendants) == "table" then
					local d = {}
					for k, v in n.descendants do
						local nk = if type(k) == "string" then rekey(k, same_ids) else k
						if nk then
							d[nk] = v
						end
					end
					n.descendants = if next(d) then d else nil
				end
				matched += 1
			else
				table.insert(unmatched, n.id)
				unmatched_comps[orig] = true
			end
		end
		for _, c in list(n.children) do
			walk(c)
		end
	end
	for _, r in M.local_roots(doc) do
		walk(r)
	end
	-- the old library: kept as a local substitute when something still uses
	-- it, else removed
	if #unmatched > 0 then
		M.substitute(doc, old)
	else
		M.unlink(doc, old)
	end
	report.matched = matched
	report.unmatched = unmatched
	return report
end

-- Marks libraries the registry lacks as missing: `known(lid) -> boolean`.
function M.mark_missing(doc: any, known: (string) -> boolean): { string }
	local out = {}
	for lid, e in (doc.libraries or {}) do
		if type(e) == "table" then
			local miss = not known(lid)
			if miss ~= (e.missing == true) then
				e.missing = if miss then true else nil
			end
			if miss then
				table.insert(out, lid)
			end
		end
	end
	table.sort(out)
	return out
end

-- ── the file format interop ──────────────────────────────────────────────────────────

-- the format's `imports` for an export: { [prefix] = uri } of libraries with a uri.
function M.design_file_imports(doc: any): { [string]: string }
	local out = {}
	for _, e in (doc.libraries or {}) do
		if type(e) == "table" and type(e.uri) == "string" and e.prefix then
			out[e.prefix] = e.uri
		end
	end
	return out
end

-- A design file's `imports` as missing libraries (located later), so
-- `alias:id` refs resolve once they are found. Returns the lids added.
function M.from_design_file_imports(doc: any, imports: any): { string }
	local out = {}
	if type(imports) ~= "table" then
		return out
	end
	doc.libraries = doc.libraries or {}
	for _, alias in sorted_keys(imports) do
		local uri = imports[alias]
		if type(alias) == "string" and M.valid_prefix(alias) and type(uri) == "string" then
			local exists = false
			for _, e in doc.libraries do
				if e.prefix == alias then
					exists = true
				end
			end
			if not exists then
				local lid = (SavedNames.KEY .. "-") .. alias
				local name = string.match(uri, "([^/\\]+)$") or alias
				name = string.gsub(string.gsub(name, "%.lib%design file$", ""), "%design file$", "")
				doc.libraries[lid] = { name = name, prefix = alias, rev = 0, pin = false, watch = true, src = SavedNames.KEY, uri = uri, missing = true }
				table.insert(out, lid)
			end
		end
	end
	return out
end

-- A file library document (decoded .lib file / design file JSON converted to a Lab
-- doc by the caller) as a snapshot.
function M.snapshot_of_doc(doc: any, lid: string, name: string, rev: number?): any
	return M.snapshot(doc, { lid = lid, name = name, rev = rev or 1 })
end

-- ── paste with dependencies and token conflicts ──────────────────────────

-- What pasting `clip` into `doc` needs decided: token conflicts (with the
-- values side by side and the aliases they bring), and libraries its
-- Instances come from. `available(lid) -> rev?` asks the registry.
function M.paste_plan(doc: any, clip: any, available: ((string) -> number?)?): any
	local plan = { conflicts = {}, libraries = {} }
	if type(clip) ~= "table" then
		return plan
	end
	-- tokens: the clip's own plus their alias closure
	local toks = clip.tokens or {}
	local others = {}
	for name, tok in toks do
		others[name] = tok
	end
	plan.conflicts = M.token_conflicts(doc, others, nil)
	for lid, info in (clip.libraries or {}) do
		local here = doc.libraries and doc.libraries[lid]
		local rev = available and available(lid)
		table.insert(plan.libraries, {
			lid = lid,
			name = info.name,
			prefix = info.prefix,
			rev = info.rev,
			linked = here ~= nil,
			linked_rev = here and here.rev,
			available = rev ~= nil,
			latest = rev,
		})
	end
	table.sort(plan.libraries, function(a, b)
		return tostring(a.name) < tostring(b.name)
	end)
	return plan
end

-- Extends Ops.clip's clip (engine/ops.luau) for pasting into another
-- Design: `lnodes` (Instances of linked libraries kept, local ones expanded
-- as in `detached`), `libraries` they come from, every token the nodes and
-- their expansions read with the aliases those need (library tokens keep
-- their `lib`), and the Themes axes those tokens use. `r` = the resolver.
function M.clip_extend(doc: any, clip: any, r: any): any
	local libs = {}
	local function expand(n: any): any
		if n.type == "instance" then
			local lid = M.owner(doc, n.ref)
			local e = lid and doc.libraries and doc.libraries[lid]
			if e then
				libs[lid] = { name = e.name, prefix = e.prefix, rev = e.rev }
				return n
			end
			local c, ok = r:expand(U.deep_copy(n), {})
			if ok then
				c.__inst, c.__vb, c.__ref0 = nil, nil, nil
				n = c
			end
		end
		if type(n.children) == "table" then
			for i, c in n.children do
				n.children[i] = expand(c)
			end
		end
		return n
	end
	local lnodes = {}
	for _, n in list(clip.nodes) do
		table.insert(lnodes, expand(U.deep_copy(n)))
	end
	clip.lnodes = lnodes
	clip.libraries = libs
	-- tokens: everything read by the nodes, the expansions and aliases
	local used = {}
	refs_in(clip.nodes, used)
	refs_in(clip.detached, used)
	refs_in(lnodes, used)
	local toks = doc.tokens or {}
	clip.tokens = clip.tokens or {}
	for _, name in M.closure(toks, sorted_keys(used)) do
		if clip.tokens[name] == nil then
			clip.tokens[name] = U.deep_copy(toks[name])
		end
	end
	local axes = {}
	for _, tok in clip.tokens do
		for _, c in M.values_of(tok) do
			for axis in (c.theme or {}) do
				axes[axis] = true
			end
		end
	end
	local themes = {}
	for axis in axes do
		if doc.themes and type(doc.themes[axis]) == "table" then
			themes[axis] = table.clone(doc.themes[axis])
		end
	end
	clip.themes = if next(themes) then themes else nil
	return clip
end

-- The clip prepared for Ops' paste: token decisions applied (renamed copies
-- with their references rewritten, existing ones reused), and Instances of
-- libraries the Design links kept (with this Design's prefixes) or else
-- their verbatim copies. decisions = { tokens = { [name] = "existing" |
-- "rename" | { rename = s } }, libraries = { [lid] = "import" | "verbatim" } }.
function M.paste_prepare(doc: any, clip: any, decisions: any?): (any, any)
	local d = decisions or {}
	local out = U.deep_copy(clip)
	local report = { renamed = {}, reused = {}, linked = {}, verbatim = {} }
	local conflicts = {}
	for _, c in M.token_conflicts(doc, clip.tokens or {}, nil) do
		conflicts[c.name] = c
	end
	local taken = {}
	for n in (doc.tokens or {}) do
		taken[n] = true
	end
	for n in (clip.tokens or {}) do
		taken[n] = true
	end
	local renames = {}
	for _, name in sorted_keys(conflicts) do
		local choice = d.tokens and d.tokens[name]
		if choice == "existing" then
			out.tokens[name] = nil
			table.insert(report.reused, name)
		else
			local new = if type(choice) == "table" and type(choice.rename) == "string" then choice.rename else conflicts[name].suggestion
			if taken[new] and new ~= conflicts[name].suggestion then
				new = M.free_name(taken, name)
			end
			if not string.match(new, "^[%w%-_%./]+$") then
				new = M.free_name(taken, name)
			end
			taken[new] = true
			renames[name] = new
			table.insert(report.renamed, { from = name, to = new })
		end
	end
	if next(renames) then
		local moved = {}
		for name, tok in out.tokens do
			moved[renames[name] or name] = tok
		end
		out.tokens = moved
		rename_in(out.tokens, renames)
		rename_in(out.nodes, renames)
		rename_in(out.detached, renames)
		if out.lnodes then
			rename_in(out.lnodes, renames)
		end
	end
	-- library tokens arrive as this Design's own unless the library is linked
	for name, tok in out.tokens do
		if type(tok) == "table" and tok.lib ~= nil then
			local here = doc.libraries and doc.libraries[tok.lib]
			if not here then
				tok.lib = nil
			end
		end
	end
	-- libraries: keep Instances when every one the clip uses is linked here
	local all_linked = out.lnodes ~= nil
	local pmap = {}
	for lid, info in (clip.libraries or {}) do
		local here = doc.libraries and doc.libraries[lid]
		if here and (d.libraries == nil or d.libraries[lid] ~= "verbatim") then
			pmap[info.prefix] = here.prefix
			table.insert(report.linked, lid)
		else
			all_linked = false
			table.insert(report.verbatim, lid)
		end
	end
	if all_linked and out.lnodes then
		local function walk(n: any)
			if type(n) ~= "table" then
				return
			end
			if n.type == "instance" and type(n.ref) == "string" then
				local p, rest = string.match(n.ref, "^([^:/]+):(.+)$")
				if p and pmap[p] and pmap[p] ~= p then
					n.ref = pmap[p] .. M.SEP .. rest
					if type(n.descendants) == "table" then
						local dd = {}
						for k, v in n.descendants do
							local nk = if type(k) == "string" then (string.gsub(k, "^" .. string.gsub(p, "%p", "%%%0") .. ":", pmap[p] .. ":")) else k
							dd[nk] = v
						end
						n.descendants = dd
					end
				end
			end
			for _, c in list(n.children) do
				walk(c)
			end
		end
		for _, n in out.lnodes do
			walk(n)
		end
		out.detached = out.lnodes
	end
	table.sort(report.linked)
	table.sort(report.verbatim)
	out.lnodes = nil
	return out, report
end

-- ── token management (move between groups, duplicate, delete) ────────────

-- Renames tokens (`map` = { [from] = to }) with every reference repaired:
-- layers, actions, expressions, aliases in other tokens, a library's tokmap.
function M.rename_tokens(doc: any, map: { [string]: string })
	local toks = doc.tokens or {}
	for from, to in map do
		if toks[from] == nil then
			error({ draft_error = `no variable "{from}"` }, 0)
		end
		if type(to) ~= "string" or not string.match(to, "^[%w%-_%./]+$") then
			error({ draft_error = `"{tostring(to)}" can't name a variable` }, 0)
		end
		if toks[to] ~= nil and map[to] == nil then
			error({ draft_error = `"{to}" is taken` }, 0)
		end
	end
	local moved = {}
	for name, tok in toks do
		moved[map[name] or name] = tok
	end
	doc.tokens = moved
	rename_in(doc.tokens, map)
	for _, root in M.local_roots(doc) do
		rename_in(root, map)
	end
	for _, e in (doc.libraries or {}) do
		if type(e) == "table" and type(e.tokmap) == "table" then
			for k, v in e.tokmap do
				if map[v] then
					e.tokmap[k] = map[v]
				end
			end
		end
	end
	if doc.flows then
		rename_in(doc.flows, map)
	end
end

-- The group of a token name ("color/brand/primary" -> "color/brand").
function M.group_of(name: string): string
	return string.match(name, "^(.*)/[^/]+$") or ""
end

function M.leaf_of(name: string): string
	return string.match(name, "([^/]+)$") or name
end

-- Moves tokens into group `group` ("" = top level). Returns { [from] = to }.
function M.move_tokens(doc: any, names: { string }, group: string): { [string]: string }
	if group ~= "" and not string.match(group, "^[%w%-_%./]+$") then
		error({ draft_error = `"{group}" can't name a group` }, 0)
	end
	group = string.gsub(string.gsub(group, "^/+", ""), "/+$", "")
	local map = {}
	local taken = {}
	for n in (doc.tokens or {}) do
		taken[n] = true
	end
	for _, n in names do
		taken[n] = nil
	end
	for _, n in names do
		local to = if group == "" then M.leaf_of(n) else group .. "/" .. M.leaf_of(n)
		if to ~= n then
			if taken[to] then
				to = M.free_name(taken, to)
			end
			taken[to] = true
			map[n] = to
		end
	end
	if next(map) then
		M.rename_tokens(doc, map)
	end
	return map
end

-- A copy of token `name` as a local token under a free name.
function M.duplicate_token(doc: any, name: string, to: string?): string
	local tok = doc.tokens and doc.tokens[name]
	if not tok then
		error({ draft_error = `no variable "{name}"` }, 0)
	end
	local taken = {}
	for n in doc.tokens do
		taken[n] = true
	end
	local new = to
	if new == nil or taken[new] or not string.match(new, "^[%w%-_%./]+$") then
		new = M.free_name(taken, name)
	end
	local c = U.deep_copy(tok)
	c.lib = nil
	doc.tokens[new] = c
	return new
end

-- Deletes tokens, repairing references. how = "bake" (references take the
-- token's current default value), or { replace = name } (references move to
-- another token). Unrepaired references would show as missing tokens.
function M.delete_tokens(doc: any, names: { string }, how: any): any
	local toks = doc.tokens or {}
	local gone = {}
	for _, n in names do
		if toks[n] == nil then
			error({ draft_error = `no variable "{n}"` }, 0)
		end
		gone[n] = true
	end
	local replace = type(how) == "table" and how.replace
	if replace then
		if toks[replace] == nil or gone[replace] then
			error({ draft_error = `can't replace with "{tostring(replace)}"` }, 0)
		end
		local map = {}
		for n in gone do
			map[n] = replace
		end
		for n in gone do
			toks[n] = nil
		end
		rename_in(toks, map)
		for _, root in M.local_roots(doc) do
			rename_in(root, map)
		end
		return { replaced = replace }
	end
	-- bake: the value in the default theme, aliases followed
	local r = Resolve.new({ children = {}, tokens = toks, themes = doc.themes })
	local baked = {}
	for n in gone do
		baked[n] = r:value("$" .. n, r.theme, "", true)
	end
	local function bake(v: any)
		if type(v) ~= "table" then
			return
		end
		for k, x in v do
			if type(x) == "string" then
				local name = Resolve.reference(x)
				if name and gone[name] then
					v[k] = U.deep_copy(baked[name])
				end
			elseif type(x) == "table" then
				bake(x)
			end
		end
	end
	for n in gone do
		toks[n] = nil
	end
	bake(toks)
	for _, root in M.local_roots(doc) do
		bake(root)
	end
	return { baked = baked }
end

return M
