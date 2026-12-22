--!nonstrict
-- Lane 05 (parity 023-032): the person's arrange edits that Vu's op set
-- lacks, installed into engine/ops.luau's RUN table so each stays one undo
-- step of the existing `edit` call.
--
--   scale          { ids, factor, anchor }  recursive, as the format's Scale tool:
--                  boxes, type, strokes, dashes, radii, padding, gap and
--                  effects. Instances get overrides, Tokens are detached
--                  with a warning, Components warn about their Instances.
--   replace        { ids, clip? }           paste to replace, each target in
--                  its own place (index, parent, position, page); a layer
--                  inside an Instance becomes a node override.
--   replace_inside { ids }                  the format's Replace inside instance:
--                  one outside layer takes an inner layer's place, or one
--                  inner layer goes back to its Component's.
--   ungroup        { ids }                  groups and frames, many at once.
--   order          { ids, to }              forward, backward, front, back for
--                  a multi-selection, siblings' relative order kept, roots
--                  only among their own page's roots.
--   flip           { ids, axis }            toggles, mirrored about the
--                  selection's bounds.
--   rotate90       { ids, by }              about the selection's centre.
--   layers_move    { ids, target, where }   the Layers tree's drop: every
--                  dragged layer before / after / into `target`, their
--                  relative order kept, each kept where it is on the board.
--
-- Positions go through each layer's world transform (its parents' turns
-- and flips included), so a layer inside a turned frame scales, flips,
-- turns and moves between parents about the right point.
--
-- Also: root-level wrap, unwrap, reparent, paste, insert and duplicate keep
-- `root.page` (reports/pages.md) so a page's layers stay on that page.

local U = require("./util")
local Resolve = require("./resolve")
local Text = require("./text")

local M = {}

M.MIN_FACTOR, M.MAX_FACTOR = 0.01, 100

local ANCHORS = {
	tl = { 0, 0 }, t = { 0.5, 0 }, tr = { 1, 0 },
	l = { 0, 0.5 }, c = { 0.5, 0.5 }, r = { 1, 0.5 },
	bl = { 0, 1 }, b = { 0.5, 1 }, br = { 1, 1 },
}
M.ANCHORS = ANCHORS

local function r2(v: number): number
	return math.floor(v * 100 + 0.5) / 100
end

local function is_inside(id: string): boolean
	return string.find(id, "/", 1, true) ~= nil
end

local function split(id: string): (string, string?)
	local top, rest = string.match(id, "^([^/]+)/(.+)$")
	if top then
		return top, rest
	end
	return id, nil
end

local function in_layout(node: any, parent: any): boolean
	if not parent then
		return false
	end
	local l = parent.layout
	return (l == "horizontal" or l == "vertical") and node.absolute ~= true
end

-- ── pages (reports/pages.md: `doc.pages` and `root.page`) ──────────────────

local function paged(draft: any): boolean
	return type(draft.d.doc.pages) == "table"
end

local function first_page(draft: any): string?
	local p = draft.d.doc.pages
	return if type(p) == "table" and type(p[1]) == "table" then p[1].id else nil
end

-- The page holding node `id` (raw or inside an Instance).
local function page_of(draft: any, id: string): string?
	if not paged(draft) then
		return nil
	end
	local f = draft:find((split(id)))
	while f and f.parent do
		f = draft:find(f.parent.id)
	end
	if not f then
		return nil
	end
	return f.node.page or first_page(draft)
end
M.page_of = page_of

-- After an edit that moved `ids`: roots get `page` (theirs before, else
-- `fallback`), nested nodes lose a stale one.
local function settle_pages(draft: any, ids: { string }, before: { [string]: string? }, fallback: string?)
	if not paged(draft) then
		return
	end
	for _, id in ids do
		local f = draft:find(id)
		if f then
			if f.parent == nil then
				local want = fallback or before[id] or f.node.page or first_page(draft)
				if f.node.page ~= want then
					f.node.page = want
					draft:changed_id(id)
				end
			elseif f.node.page ~= nil then
				f.node.page = nil
				draft:changed_id(id)
			end
		end
	end
end

-- ── geometry ─────────────────────────────────────────────────────────────

-- Laid-out nodes (resolved, Tokens substituted, with __box) and the same
-- with Tokens kept, by id, for the roots holding `ids`.
local function views(draft: any, ids: { string }): (any, any)
	local roots, seen = {}, {}
	for _, id in ids do
		local f = draft:find((split(id)))
		if not f then
			draft:missing(id)
		end
		while f.parent do
			f = draft:find(f.parent.id)
		end
		if not seen[f.node.id] then
			seen[f.node.id] = true
			table.insert(roots, f.node.id)
		end
	end
	local laid, kept = {}, {}
	local function index(into: any, n: any, parent: any)
		into[n.id] = { n = n, parent = parent }
		for _, c in U.list(n.children) do
			index(into, c, n)
		end
	end
	for _, rid in roots do
		for _, r in draft:laid_out(rid) do
			index(laid, r, nil)
		end
	end
	local r = Resolve.new(draft.d.doc, draft.d.view_theme)
	r.keep_tokens = true
	r.keep_disabled = true
	for _, root in r:roots(draft.d.doc, roots) do
		index(kept, root, nil)
	end
	return laid, kept
end
M.views = views

-- Affine maps as scene.luau's: { a, b, c, d, e, f }, x' = a x + c y + e.
local IDENT = { 1, 0, 0, 1, 0, 0 }
local function mul(m: { number }, n: { number }): { number }
	return {
		m[1] * n[1] + m[3] * n[2],
		m[2] * n[1] + m[4] * n[2],
		m[1] * n[3] + m[3] * n[4],
		m[2] * n[3] + m[4] * n[4],
		m[1] * n[5] + m[3] * n[6] + m[5],
		m[2] * n[5] + m[4] * n[6] + m[6],
	}
end
local function inv(m: { number }): { number }
	local det = m[1] * m[4] - m[2] * m[3]
	if math.abs(det) < 1e-12 then
		return table.clone(IDENT)
	end
	return {
		m[4] / det,
		-m[2] / det,
		-m[3] / det,
		m[1] / det,
		(m[3] * m[6] - m[4] * m[5]) / det,
		(m[2] * m[5] - m[1] * m[6]) / det,
	}
end
local function apply(m: { number }, x: number, y: number): (number, number)
	return m[1] * x + m[3] * y + m[5], m[2] * x + m[4] * y + m[6]
end
local function rot_m(deg: number): { number }
	local a = math.rad(-deg)
	return { math.cos(a), math.sin(a), -math.sin(a), math.cos(a), 0, 0 }
end
-- A node's own map (scene.luau's `own`): its turn about the top-left, then
-- its flips about its centre.
local function own(rot: number, fx: boolean, fy: boolean, w: number, h: number): { number }
	local m = rot_m(rot)
	if fx or fy then
		m = mul(m, { 1, 0, 0, 1, w / 2, h / 2 })
		m = mul(m, { if fx then -1 else 1, 0, 0, if fy then -1 else 1, 0, 0 })
		m = mul(m, { 1, 0, 0, 1, -w / 2, -h / 2 })
	end
	return m
end
M.mul, M.inv, M.apply = mul, inv, apply

-- World maps of laid nodes: parent's map, the laid offset, the node's own.
local function worlds(laid: any): ((id: string) -> { number }, (id: string) -> { number })
	local memo: { [string]: { number } } = {}
	local function world(id: string): { number }
		local got = memo[id]
		if got then
			return got
		end
		local ln = laid[id]
		if not ln then
			return IDENT
		end
		local n, par = ln.n, ln.parent
		local b = n.__box or { x = 0, y = 0, w = 0, h = 0 }
		local base
		if par and par.__box then
			base = mul(world(par.id), { 1, 0, 0, 1, b.x - par.__box.x, b.y - par.__box.y })
		else
			base = { 1, 0, 0, 1, b.x, b.y }
		end
		local m = mul(base, own(U.num(n.rotation, 0), n.flipX == true, n.flipY == true, b.w, b.h))
		memo[id] = m
		return m
	end
	local function parent_world(id: string): { number }
		local ln = laid[id]
		return if ln and ln.parent then world(ln.parent.id) else IDENT
	end
	return world, parent_world
end

-- A local map split into x, y and rotation for given flips (w, h: size).
local function split_map(m: { number }, w: number, h: number, fx: boolean, fy: boolean): (number, number, number)
	local sx, sy = if fx then -1 else 1, if fy then -1 else 1
	-- R = A S (S its own inverse)
	local ra, rb = m[1] * sx, m[2] * sx
	local deg = -math.deg(math.atan2(rb, ra))
	deg = r2(deg)
	if deg <= -180 then
		deg += 360
	elseif deg > 180 then
		deg -= 360
	end
	if math.abs(deg) < 0.005 then
		deg = 0
	end
	local r = rot_m(deg)
	local cx, cy = w / 2 - sx * w / 2, h / 2 - sy * h / 2
	local ox, oy = r[1] * cx + r[3] * cy, r[2] * cx + r[4] * cy
	return m[5] - ox, m[6] - oy, deg
end
M.split_map = split_map

-- World corners of laid node `id`.
local function world_corners(world: (string) -> { number }, laid: any, id: string): { { number } }
	local n = laid[id].n
	local b = n.__box or { x = 0, y = 0, w = 0, h = 0 }
	local m = world(id)
	local out = {}
	for _, p in { { 0, 0 }, { b.w, 0 }, { b.w, b.h }, { 0, b.h } } do
		local x, y = apply(m, p[1], p[2])
		table.insert(out, { x, y })
	end
	return out
end
local function world_bounds(world: (string) -> { number }, laid: any, ids: { string }): any
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, id in ids do
		if laid[id] then
			for _, p in world_corners(world, laid, id) do
				x0, y0 = math.min(x0, p[1]), math.min(y0, p[2])
				x1, y1 = math.max(x1, p[1]), math.max(y1, p[2])
			end
		end
	end
	if x0 == math.huge then
		return { x = 0, y = 0, w = 0, h = 0 }
	end
	return { x = x0, y = y0, w = x1 - x0, h = y1 - y0 }
end
M.world_bounds = function(draft: any, ids: { string }): any
	local laid = views(draft, ids)
	local world = worlds(laid)
	return world_bounds(world, laid, ids)
end

-- The outermost of `ids` (raw ids only by ancestry; inner ids by prefix).
local function topmost(draft: any, ids: { string }): { string }
	local set = {}
	for _, id in ids do
		set[id] = true
	end
	local out, seen = {}, {}
	for _, id in ids do
		if seen[id] then
			continue
		end
		seen[id] = true
		local inner = false
		local top, rest = split(id)
		if rest then
			-- an ancestor inside the same Instance, or the Instance, or its raw ancestors
			local path = top
			if set[top] then
				inner = true
			end
			for part in string.gmatch(rest, "([^/]+)/") do
				path ..= "/" .. part
				if set[path] then
					inner = true
				end
			end
		end
		local f = draft:find(top)
		local p = f and f.parent
		while not inner and p do
			if set[p.id] then
				inner = true
			end
			local pf = draft:find(p.id)
			p = pf and pf.parent
		end
		if not inner then
			table.insert(out, id)
		end
	end
	return out
end
M.topmost = topmost

-- Selection groups as the format's: roots together, others by their root.
local function groups_of(draft: any, ids: { string }): { { string } }
	local by, order = {}, {}
	for _, id in ids do
		local f = draft:find((split(id)))
		local root = f
		while root and root.parent do
			root = draft:find(root.parent.id)
		end
		local key = if f and f.parent == nil and not is_inside(id) then "" else (root and root.node.id or id)
		if not by[key] then
			by[key] = {}
			table.insert(order, key)
		end
		table.insert(by[key], id)
	end
	local out = {}
	for _, k in order do
		table.insert(out, by[k])
	end
	return out
end

-- ── writes: raw nodes by Update, inner nodes as Instance overrides ───────

local function write(draft: any, id: string, props: any)
	if next(props) == nil then
		return
	end
	local top, rest = split(id)
	if not rest then
		draft:update(id, props)
		return
	end
	local f = draft:find(top)
	if not f or f.node.type ~= "instance" then
		draft:missing(id)
	end
	local inst = f.node
	inst.descendants = inst.descendants or {}
	Resolve.merge_override(inst.descendants, rest, U.deep_copy(props))
	draft:changed_id(id)
	draft:changed_id(top)
end

-- ── scale (026) ──────────────────────────────────────────────────────────

local function times(v: any, f: number): any
	if type(v) == "number" then
		return r2(v * f)
	elseif type(v) == "table" then
		local out = {}
		for k, x in v do
			out[k] = if type(x) == "number" then r2(x * f) else x
		end
		return out
	end
	return v
end

local function scale_effect(kept: any, laid: any, f: number): any
	if type(kept) ~= "table" then
		return nil
	end
	local single = kept.type ~= nil
	local klist = if single then { kept } else kept
	local llist = if type(laid) == "table" and laid.type ~= nil then { laid } else (laid or {})
	local out = {}
	for i, e in klist do
		local c = U.deep_copy(e)
		local le = llist[i] or e
		if type(c) == "table" then
			if c.type == "shadow" then
				local off = if type(le.offset) == "table" then le.offset else {}
				if type(c.offset) == "table" or off.x or off.y then
					c.offset = U.deep_copy(type(c.offset) == "table" and c.offset or {})
					c.offset.x = r2(U.num(off.x, 0) * f)
					c.offset.y = r2(U.num(off.y, 0) * f)
				end
				if le.blur ~= nil then
					c.blur = r2(U.num(le.blur, 0) * f)
				end
				if le.spread ~= nil then
					c.spread = r2(U.num(le.spread, 0) * f)
				end
			elseif c.type == "blur" or c.type == "background_blur" then
				if le.radius ~= nil then
					c.radius = r2(U.num(le.radius, 0) * f)
				end
			end
		end
		table.insert(out, c)
	end
	return if single then out[1] else out
end

-- The scaled properties of one node. `kept` (Tokens kept) shapes the
-- values written, `laid` (resolved) gives the numbers. Returns the props and
-- the Tokens it detached { {prop, token} }.
local function scaled(kept: any, laid: any, box: any, f: number, selected: boolean): (any, { any })
	local props, detached = {}, {}
	local function token(prop: string, v: any)
		if Resolve.refers(v) then
			local name = nil
			local function find(x)
				if name then
					return
				end
				if type(x) == "string" then
					name = Resolve.reference(x)
				elseif type(x) == "table" then
					for _, y in x do
						find(y)
					end
				end
			end
			find(v)
			table.insert(detached, { prop, name or "?" })
		end
	end
	local t = kept.type
	for _, axis in { { "width", "w" }, { "height", "h" } } do
		local k, b = axis[1], axis[2]
		local kv, lv = kept[k], laid[k]
		if kv == "fill_container" then
			if selected and box then
				props[k] = r2(box[b] * f)
			end
		elseif kv == "fit_content" then
			-- content decides
		elseif type(lv) == "number" then
			token(k, kv)
			props[k] = r2(lv * f)
		elseif kv == nil and box and t ~= "text" and t ~= "frame" and t ~= "instance" then
			props[k] = r2(box[b] * f)
		end
	end
	if t == "text" then
		token("fontSize", kept.fontSize)
		props.fontSize = r2(U.num(laid.fontSize, Text.DEFAULT_SIZE) * f)
		if type(laid.letterSpacing) == "number" and laid.letterSpacing ~= 0 then
			token("letterSpacing", kept.letterSpacing)
			props.letterSpacing = r2(laid.letterSpacing * f)
		end
	end
	for _, k in { "gap", "padding", "cornerRadius" } do
		local lv = laid[k]
		if type(lv) == "number" or type(lv) == "table" then
			token(k, kept[k])
			props[k] = times(lv, f)
		end
	end
	if type(kept.stroke) == "table" then
		local s = U.deep_copy(kept.stroke)
		local ls = if type(laid.stroke) == "table" then laid.stroke else {}
		token("stroke", { kept.stroke.thickness, kept.stroke.dashPattern })
		local th = ls.thickness
		if th == nil then
			th = 1
		end
		s.thickness = times(th, f)
		if type(ls.dashPattern) == "table" then
			s.dashPattern = times(ls.dashPattern, f)
		end
		props.stroke = s
	end
	if kept.effect ~= nil then
		token("effect", kept.effect)
		local e = scale_effect(kept.effect, laid.effect, f)
		if e ~= nil then
			props.effect = e
		end
	end
	return props, detached
end
M.scaled = scaled

local function instances_of(draft: any, comp: string): number
	local n = 0
	Resolve.walk(draft.d.doc.children, function(x)
		if x.type == "instance" and x.ref == comp then
			n += 1
		end
		return true
	end)
	return n
end

local function name_of(n: any): string
	return tostring(n.name or n.type or "Layer")
end

function M.scale(draft: any, op: any)
	local f = op.factor
	if type(f) ~= "number" or f ~= f or f <= 0 or f == math.huge then
		draft:fail("scale: factor is a positive number")
	end
	f = math.clamp(f, M.MIN_FACTOR, M.MAX_FACTOR)
	local ids = topmost(draft, if type(op.ids) == "table" then op.ids elseif op.id then { op.id } else {})
	if #ids == 0 then
		draft:fail("scale needs ids")
	end
	if math.abs(f - 1) < 1e-9 then
		return
	end
	local laid, kept = views(draft, ids)
	local world, parent_world = worlds(laid)
	-- `at`: the fixed point itself, in board units (the Canvas's handle drag)
	local at: any = nil
	if type(op.at) == "table" then
		local ax, ay = op.at[1] or op.at.x, op.at[2] or op.at.y
		if type(ax) ~= "number" or type(ay) ~= "number" or ax ~= ax or ay ~= ay then
			draft:fail("scale: at is { x, y }")
		end
		at = { x = ax, y = ay }
	end
	local anchor = op.anchor
	local fx, fy
	if at then
		fx, fy = 0.5, 0.5
	elseif type(anchor) == "table" then
		fx, fy = U.num(anchor[1] or anchor.x, 0.5), U.num(anchor[2] or anchor.y, 0.5)
	else
		local a = ANCHORS[anchor or "c"]
		if not a then
			draft:fail('scale: anchor is one of "tl", "t", "tr", "l", "c", "r", "bl", "b", "br"')
		end
		fx, fy = a[1], a[2]
	end
	local tokens, insts, comps = {}, {}, {}
	local function note_component(id: string)
		local rf = draft:find(id)
		while rf do
			if rf.node.type == "frame" and rf.node.reusable == true and not comps[rf.node.id] then
				comps[rf.node.id] = name_of(rf.node)
			end
			rf = rf.parent and draft:find(rf.parent.id)
		end
	end
	-- One node and everything under it, as drawn.
	local function visit(id: string, selected: boolean, anchor_pt: any)
		local kn, ln = kept[id], laid[id]
		if not kn then
			draft:missing(id)
		end
		local k, l = kn.n, (ln and ln.n) or kn.n
		local box = l.__box
		local props, detached = scaled(k, l, box, f, selected)
		local parent_kept = kn.parent
		if not in_layout(k, parent_kept) then
			if selected then
				if box and anchor_pt then
					-- the fixed point in the parent's space (turned parents too)
					local px, py = apply(inv(parent_world(id)), anchor_pt.x, anchor_pt.y)
					local pb = ln and ln.parent and ln.parent.__box or { x = 0, y = 0 }
					local ox, oy = box.x - pb.x, box.y - pb.y
					props.x, props.y = r2(px + (ox - px) * f), r2(py + (oy - py) * f)
				end
			else
				if type(l.x) == "number" and l.x ~= 0 then
					props.x = r2(l.x * f)
				end
				if type(l.y) == "number" and l.y ~= 0 then
					props.y = r2(l.y * f)
				end
			end
		end
		for _, d in detached do
			table.insert(tokens, { id = id, name = name_of(k), prop = d[1], token = d[2] })
		end
		if not is_inside(id) then
			note_component(id)
		end
		if k.type == "instance" or k.__inst then
			insts[split(id)] = true
		end
		write(draft, id, props)
		for _, c in U.list(k.children) do
			visit(c.id, false, nil)
		end
	end
	-- (with `at`, one fixed point for the whole selection, as the drag showed it)
	for _, group in (if at then { ids } else groups_of(draft, ids)) do
		local pt = at
		if not pt then
			local b = world_bounds(world, laid, group)
			pt = { x = b.x + b.w * fx, y = b.y + b.h * fy }
		end
		for _, id in group do
			visit(id, true, pt)
		end
	end
	draft:stale()
	-- warnings (026: "token and instance warnings")
	if #tokens > 0 then
		local t = tokens[1]
		local more = if #tokens > 1 then ` and {#tokens - 1} more` else ""
		draft:warn(t.id, t.prop, `Scale replaced ${t.token} on “{t.name}” ({t.prop}){more} with numbers`)
	end
	for top in insts do
		local fi = draft:find(top)
		if fi then
			draft:warn(top, nil, `Scaled the layers inside Instance “{name_of(fi.node)}” as overrides`)
		end
	end
	for id, name in comps do
		local n = instances_of(draft, id)
		if n > 0 then
			draft:warn(id, nil, `“{name}” is a Component: its {n} Instance{if n == 1 then "" else "s"} scale too`)
		end
	end
end

-- ── replace (028) ────────────────────────────────────────────────────────

local function clean_tree(n: any)
	for k in table.clone(n) do
		if type(k) == "string" and string.sub(k, 1, 2) == "__" then
			n[k] = nil
		end
	end
	n.reusable = nil
	n.page = nil
	for _, c in U.list(n.children) do
		clean_tree(c)
	end
end

local function refs_component(n: any, comp: string): boolean
	if n.type == "instance" and n.ref == comp then
		return true
	end
	for _, c in U.list(n.children) do
		if refs_component(c, comp) then
			return true
		end
	end
	return false
end

-- The nodes a clip pastes into this Design (and its Tokens brought along).
local function clip_nodes(draft: any, clip: any): ({ any }, { any })
	if type(clip) ~= "table" or clip.zeronDesignClip ~= 1 or type(clip.nodes) ~= "table" or #clip.nodes == 0 then
		draft:fail("Copy a layer first: the clipboard holds no layers")
	end
	local same = clip.source == draft.d.did
	draft.lenient_links = not same
	if not same then
		local now = draft.d.doc.tokens or {}
		local add = {}
		for name, tok in (clip.tokens or {}) do
			if now[name] == nil then
				add[name] = tok
			end
		end
		if next(add) then
			draft:set_tokens(add, false)
		end
	end
	return U.deep_copy(if same then clip.nodes else (clip.detached or clip.nodes)), clip.boxes or {}
end

-- `node` in the place of inner layer `id` (slash id): a node override.
local function override_with(draft: any, id: string, node: any, h: any): string
	local top, rest = split(id)
	local fi = draft:find(top)
	if not fi or fi.node.type ~= "instance" then
		draft:missing(id)
	end
	local laid = views(draft, { id })
	local drawn = laid[id]
	if not drawn then
		draft:missing(id)
	end
	local inst = fi.node
	if refs_component(node, inst.ref) then
		draft:fail(`An Instance of “{name_of(draft:find(inst.ref) and draft:find(inst.ref).node or inst)}” can't go inside itself`)
	end
	local copy = U.deep_copy(node)
	clean_tree(copy)
	local sub = {}
	h.renew(draft, copy, sub)
	copy.id = string.match(rest, "([^/]+)$")
	-- exactly where the replaced layer was drawn (its parent is the same)
	copy.x, copy.y = drawn.n.x, drawn.n.y
	if drawn.n.absolute == true then
		copy.absolute = true
	end
	inst.descendants = inst.descendants or {}
	for key in table.clone(inst.descendants) do
		if string.sub(key, 1, #rest + 1) == rest .. "/" then
			inst.descendants[key] = nil
		end
	end
	inst.descendants[rest] = copy
	draft:stale()
	draft:changed_id(id)
	draft:changed_id(top)
	return id
end

function M.replace(draft: any, op: any, made: { string }, h: any)
	local ids = topmost(draft, if type(op.ids) == "table" then op.ids elseif op.id then { op.id } else {})
	if #ids == 0 then
		draft:fail("Select the layers to replace")
	end
	local nodes, boxes = clip_nodes(draft, op.clip or h.M.clipboard)
	local b1 = boxes[1] or { 0, 0, 0, 0 }
	for _, id in ids do
		if is_inside(id) then
			if #nodes > 1 then
				draft:warn(id, nil, "Only the first copied layer replaces a layer inside an Instance")
			end
			table.insert(made, override_with(draft, id, nodes[1], h))
			continue
		end
		local f = draft:find(id)
		if not f then
			draft:missing(id)
		end
		local target = f.node
		if target.type == "frame" and target.reusable == true then
			local n = instances_of(draft, target.id)
			if n > 0 then
				draft:warn(id, nil, `Replaced Component “{name_of(target)}”: its {n} Instance{if n == 1 then "" else "s"} lost it`)
			end
		end
		local list, at = f.list, f.index
		local tx, ty = U.num(target.x, 0), U.num(target.y, 0)
		local page = target.page
		local absolute = target.absolute
		draft:delete({ id })
		for k, node in nodes do
			local copy = U.deep_copy(node)
			local b = boxes[k] or b1
			copy.x = r2(tx + (b[1] - b1[1]))
			copy.y = r2(ty + (b[2] - b1[2]))
			if absolute == true then
				copy.absolute = true
			end
			copy.page = if f.parent == nil then page else nil
			local sub = {}
			h.renew(draft, copy, sub)
			draft:attach(list, at - 1 + k - 1, copy, sub)
			table.insert(made, copy.id)
		end
		if f.parent then
			draft:changed_id(f.parent.id)
		end
	end
end

function M.replace_inside(draft: any, op: any, made: { string }, h: any)
	local ids = if type(op.ids) == "table" then op.ids else {}
	local inner, outer = {}, {}
	for _, id in ids do
		table.insert(if is_inside(id) then inner else outer, id)
	end
	if #inner == 1 and #outer == 1 then
		local f = draft:find(outer[1])
		if not f then
			draft:missing(outer[1])
		end
		local node = U.deep_copy(f.node)
		table.insert(made, override_with(draft, inner[1], node, h))
		draft:delete({ outer[1] })
		return
	end
	if #inner == 1 and #outer == 0 then
		local top, rest = split(inner[1])
		local fi = draft:find(top)
		local desc = fi and fi.node.descendants
		local had = false
		if type(desc) == "table" then
			for key in table.clone(desc) do
				if key == rest or string.sub(key, 1, #rest + 1) == rest .. "/" then
					desc[key] = nil
					had = true
				end
			end
			if next(desc) == nil then
				fi.node.descendants = nil
			end
		end
		if not had then
			draft:fail("This layer has no overrides to reset")
		end
		draft:stale()
		draft:changed_id(inner[1])
		draft:changed_id(top)
		table.insert(made, inner[1])
		return
	end
	draft:fail("Select one layer inside an Instance, and one layer outside to put in its place")
end

-- ── ungroup (030) ────────────────────────────────────────────────────────

function M.ungroup(draft: any, op: any, made: { string }, h: any)
	local ids = topmost(draft, if type(op.ids) == "table" then op.ids elseif op.id then { op.id } else {})
	local done = 0
	for _, id in ids do
		if is_inside(id) then
			draft:fail(`“{id}” is inside an Instance: detach the Instance first`)
		end
		local f = draft:find(id)
		if not f then
			draft:missing(id)
		end
		local n = f.node
		if n.type ~= "frame" then
			continue
		end
		if n.reusable == true then
			draft:warn(id, nil, `“{name_of(n)}” is a Component: left as it is`)
			continue
		end
		if U.num(n.rotation, 0) ~= 0 or n.flipX == true or n.flipY == true then
			draft:warn(id, nil, `“{name_of(n)}” was turned or flipped: its layers keep their own angles`)
		end
		local page = n.page
		local at_root = f.parent == nil
		local before = #made
		h.unwrap(draft, { id = id }, made)
		if at_root then
			local moved = {}
			for i = before + 1, #made do
				table.insert(moved, made[i])
			end
			settle_pages(draft, moved, {}, page)
		end
		done += 1
	end
	if done == 0 then
		draft:fail("Select a group or frame to ungroup")
	end
end

-- ── order (030) ──────────────────────────────────────────────────────────

-- New order of `list` (ids) with `sel` moved `to`.
function M.reordered(list: { string }, sel: { [string]: boolean }, to: string): { string }
	local out = table.clone(list)
	local n = #out
	if to == "front" or to == "back" then
		local a, b = {}, {}
		for _, id in out do
			table.insert(if sel[id] then b else a, id)
		end
		if to == "front" then
			table.move(b, 1, #b, #a + 1, a)
			return a
		end
		table.move(a, 1, #a, #b + 1, b)
		return b
	elseif to == "forward" then
		for i = n - 1, 1, -1 do
			if sel[out[i]] and not sel[out[i + 1]] then
				out[i], out[i + 1] = out[i + 1], out[i]
			end
		end
	elseif to == "backward" then
		for i = 2, n do
			if sel[out[i]] and not sel[out[i - 1]] then
				out[i], out[i - 1] = out[i - 1], out[i]
			end
		end
	end
	return out
end

function M.order(draft: any, op: any)
	local to = op.to
	if to ~= "forward" and to ~= "backward" and to ~= "front" and to ~= "back" then
		draft:fail('order: to is "forward", "backward", "front" or "back"')
	end
	local ids = if type(op.ids) == "table" then op.ids elseif op.id then { op.id } else {}
	local by_parent, keys = {}, {}
	for _, id in ids do
		if is_inside(id) then
			draft:fail(`“{id}” is inside an Instance: change its Component's order`)
		end
		local f = draft:find(id)
		if not f then
			draft:missing(id)
		end
		local key = if f.parent then f.parent.id else ""
		if not by_parent[key] then
			by_parent[key] = { list = f.list, sel = {} }
			table.insert(keys, key)
		end
		by_parent[key].sel[id] = true
	end
	for _, key in keys do
		local g = by_parent[key]
		local list = g.list
		-- the slots that take part: a root moves among its own page's roots
		local slots = {}
		local page = nil
		if key == "" and paged(draft) then
			local fp = first_page(draft)
			for id in g.sel do
				page = draft:find(id).node.page or fp
				break
			end
			for i, n in list do
				if (n.page or fp) == page then
					table.insert(slots, i)
				end
			end
			for id in g.sel do
				if (draft:find(id).node.page or fp) ~= page then
					draft:fail("order: the layers must be on one page")
				end
			end
		else
			for i in list do
				table.insert(slots, i)
			end
		end
		local ord, node_of = {}, {}
		for _, i in slots do
			local n = list[i]
			table.insert(ord, n.id)
			node_of[n.id] = n
		end
		local new = M.reordered(ord, g.sel, to)
		local moved = false
		for k, i in slots do
			if list[i].id ~= new[k] then
				moved = true
				list[i] = node_of[new[k]]
			end
		end
		if moved then
			draft:stale()
			for id in g.sel do
				draft:changed_id(id)
			end
			if key ~= "" then
				draft:changed_id(key)
			end
		end
	end
end

-- ── flip and rotate (025) ────────────────────────────────────────────────

-- Each group's nodes moved by a board map: `fn(bounds)` → { m = map on the
-- board, flip = "x" | "y" | nil }. Each node's new local map is its
-- parent's inverse times the map times its world map, split into x, y and
-- rotation (flips toggled as asked), so turned parents are honoured.
local function transform(draft: any, ids: { string }, fn: (any) -> any)
	ids = topmost(draft, ids)
	if #ids == 0 then
		draft:fail("Select layers first")
	end
	local laid = views(draft, ids)
	local world, parent_world = worlds(laid)
	for _, group in groups_of(draft, ids) do
		for _, id in group do
			if not laid[id] then
				draft:missing(id)
			end
		end
		local g = fn(world_bounds(world, laid, group))
		for _, id in group do
			local ln = laid[id]
			local n = ln.n
			local box = n.__box or { x = 0, y = 0, w = 0, h = 0 }
			local ofx, ofy = n.flipX == true, n.flipY == true
			local nfx, nfy = ofx, ofy
			if g.flip == "x" then
				nfx = not ofx
			elseif g.flip == "y" then
				nfy = not ofy
			end
			local l2 = mul(inv(parent_world(id)), mul(g.m, world(id)))
			local x, y, rot = split_map(l2, box.w, box.h, nfx, nfy)
			local props: any = {}
			local rot0 = U.num(n.rotation, 0)
			if math.abs(rot - rot0) > 0.005 then
				props.rotation = if rot == 0 then U.NULL else rot
			end
			if nfx ~= ofx then
				props.flipX = if nfx then true else U.NULL
			end
			if nfy ~= ofy then
				props.flipY = if nfy then true else U.NULL
			end
			if not in_layout(n, ln.parent) then
				local nx, ny = r2(x), r2(y)
				local pb = if ln.parent and ln.parent.__box then ln.parent.__box else { x = 0, y = 0 }
				if math.abs(nx - (box.x - pb.x)) > 0.005 or math.abs(ny - (box.y - pb.y)) > 0.005 then
					props.x, props.y = nx, ny
				end
			end
			if not is_inside(id) then
				draft:update(id, props)
			else
				local clean = {}
				for k, v in props do
					clean[k] = if U.is_null(v) then U.NULL_TEXT else v
				end
				write(draft, id, clean)
			end
		end
	end
	draft:stale()
end

function M.flip(draft: any, op: any)
	local axis = if op.axis == "y" then "y" else "x"
	transform(draft, if type(op.ids) == "table" then op.ids else {}, function(b)
		if axis == "x" then
			return { m = { -1, 0, 0, 1, 2 * (b.x + b.w / 2), 0 }, flip = "x" }
		end
		return { m = { 1, 0, 0, -1, 0, 2 * (b.y + b.h / 2) }, flip = "y" }
	end)
end

function M.rotate90(draft: any, op: any)
	local by = U.num(op.by, 90)
	transform(draft, if type(op.ids) == "table" then op.ids else {}, function(b)
		local gx, gy = b.x + b.w / 2, b.y + b.h / 2
		return { m = mul({ 1, 0, 0, 1, gx, gy }, mul(rot_m(by), { 1, 0, 0, 1, -gx, -gy })) }
	end)
end

-- ── the Layers tree's drop (031) ─────────────────────────────────────────

-- Every node id in document order (depth first, a parent before its
-- children, siblings bottom to top).
local function doc_order(draft: any): { [string]: number }
	local out, k = {}, 0
	local function walk(list: any)
		for _, n in U.list(list) do
			if type(n) == "table" and type(n.id) == "string" then
				k += 1
				out[n.id] = k
				walk(n.children)
			end
		end
	end
	walk(draft.d.doc.children)
	return out
end

local function flex(node: any): boolean
	return node ~= nil and (node.layout == "horizontal" or node.layout == "vertical")
end

-- { ids, target, where = "before" | "after" | "in" }: "before" and "after"
-- are as the tree lists rows (a free parent's children topmost first, a
-- flex parent's as written); "in" puts them on top inside frame `target`.
function M.layers_move(draft: any, op: any)
	local where = op.where
	if where ~= "before" and where ~= "after" and where ~= "in" then
		draft:fail('layers_move: where is "before", "after" or "in"')
	end
	local target = op.target
	if type(target) ~= "string" then
		draft:fail("layers_move needs a target")
	end
	if is_inside(target) then
		draft:fail("Layers inside an Instance come from its Component: drop next to the Instance")
	end
	local tf = draft:find(target)
	if not tf then
		draft:missing(target)
	end
	local raw = if type(op.ids) == "table" then op.ids else {}
	if #raw == 0 then
		draft:fail("Drag layers first")
	end
	for _, id in raw do
		if type(id) ~= "string" then
			draft:fail("layers_move takes ids (strings)")
		end
		if is_inside(id) then
			draft:fail("Layers inside an Instance keep their places: change its Component")
		end
		if not draft:find(id) then
			draft:missing(id)
		end
	end
	local ids = topmost(draft, raw)
	local moving: { [string]: boolean } = {}
	for _, id in ids do
		moving[id] = true
	end
	-- not into or next to itself
	local p = tf
	while p do
		if moving[p.node.id] then
			draft:fail(if p.node.id == target then "Drop next to another layer" else "A layer can't go inside itself")
		end
		p = if p.parent then draft:find(p.parent.id) else nil
	end
	local parent_node
	if where == "in" then
		if tf.node.type ~= "frame" then
			draft:fail(if tf.node.type == "instance"
				then "An Instance's layers come from its Component"
				else `Layers go inside a frame, not a {tostring(tf.node.type)}`)
		end
		parent_node = tf.node
	else
		parent_node = tf.parent
	end
	local parent_id = parent_node and parent_node.id
	-- where each is on the board now, and its page
	local order = doc_order(draft)
	table.sort(ids, function(a, b)
		return (order[a] or 0) < (order[b] or 0)
	end)
	local look = table.clone(ids)
	table.insert(look, target)
	local laid = views(draft, look)
	local world = worlds(laid)
	local was: { [string]: any } = {}
	local before_page: { [string]: string? } = {}
	for _, id in ids do
		local f = draft:find(id)
		before_page[id] = page_of(draft, id)
		was[id] = { parent = f.parent and f.parent.id, w = laid[id] and world(id) }
	end
	local pw = if parent_id and laid[parent_id] then world(parent_id) else IDENT
	local page = page_of(draft, target)
	-- every moved layer to the end of the new parent, in order; the rest keep theirs
	for _, id in ids do
		draft:move(id, parent_id, nil)
	end
	local list = draft:children_of(parent_id)
	local others = #list - #ids
	local slot = others
	if where ~= "in" then
		local at = 0
		for i = 1, others do
			if list[i].id == target then
				at = i
				break
			end
		end
		local free = not flex(parent_node)
		if (where == "before") == free then
			slot = at -- above in paint order / after it in a flex list
		else
			slot = at - 1
		end
	end
	for k, id in ids do
		draft:move(id, parent_id, slot + k - 1)
	end
	draft:stale()
	-- kept on the board: the new local map is the new parent's inverse times the world map
	for _, id in ids do
		local w0 = was[id]
		if w0.parent ~= parent_id and w0.w then
			local f = draft:find(id)
			local n = f.node
			local b = laid[id].n.__box
			local x, y, rot = split_map(mul(inv(pw), w0.w), b.w, b.h, n.flipX == true, n.flipY == true)
			local props: any = { x = r2(x), y = r2(y) }
			if math.abs(rot - U.num(n.rotation, 0)) > 0.005 then
				props.rotation = if rot == 0 then U.NULL else rot
			end
			draft:update(id, props)
		end
	end
	settle_pages(draft, ids, before_page, page)
	draft:stale()
end

-- ── install ──────────────────────────────────────────────────────────────

function M.install(RUN: any, h: any)
	assert(type(h.renew) == "function" and type(h.M) == "table", "p05_arrange needs ops' renew and module")
	h.unwrap = RUN.unwrap
	RUN.scale = function(draft, op)
		M.scale(draft, op)
	end
	RUN.replace = function(draft, op, made)
		M.replace(draft, op, made, h)
	end
	RUN.replace_inside = function(draft, op, made)
		M.replace_inside(draft, op, made, h)
	end
	RUN.ungroup = function(draft, op, made)
		M.ungroup(draft, op, made, h)
	end
	RUN.order = function(draft, op)
		M.order(draft, op)
	end
	RUN.flip = function(draft, op)
		M.flip(draft, op)
	end
	RUN.rotate90 = function(draft, op)
		M.rotate90(draft, op)
	end
	RUN.layers_move = function(draft, op)
		M.layers_move(draft, op)
	end
	-- root.page kept across the structural edits (reports/pages.md §5)
	local function paged_op(name: string, ids_of: (any, any) -> { string })
		local inner = RUN[name]
		if type(inner) ~= "function" then
			return
		end
		RUN[name] = function(draft, op, made)
			if not paged(draft) then
				return inner(draft, op, made)
			end
			local before = {}
			for _, id in ids_of(draft, op) do
				before[id] = page_of(draft, id)
			end
			local n0 = #made
			local result = inner(draft, op, made)
			local touched = {}
			for id in before do
				table.insert(touched, id)
			end
			for i = n0 + 1, #made do
				if type(made[i]) == "string" then
					table.insert(touched, made[i])
				end
			end
			local fallback = if type(op.page) == "string" then op.page else nil
			if not fallback and type(op.into) == "string" then
				fallback = page_of(draft, op.into)
			end
			if not fallback then
				for _, id in ids_of(draft, op) do
					fallback = before[id]
					if fallback then
						break
					end
				end
			end
			settle_pages(draft, touched, before, fallback)
			return result
		end
	end
	local function ids_field(_, op)
		local out = {}
		for _, id in (if type(op.ids) == "table" then op.ids elseif op.id then { op.id } else {}) do
			if type(id) == "string" and not is_inside(id) then
				table.insert(out, id)
			end
		end
		return out
	end
	paged_op("wrap", ids_field)
	paged_op("unwrap", ids_field)
	paged_op("reparent", ids_field)
	paged_op("duplicate", ids_field)
	paged_op("paste", function()
		return {}
	end)
	paged_op("insert", function()
		return {}
	end)
end

return M
