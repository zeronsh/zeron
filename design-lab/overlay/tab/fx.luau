--!nonstrict
-- The compositor's canvas side (reports/render.md, lane 10): the format's effect
-- stack, blend modes, group isolation and sibling masks drawn with the zgx
-- canvas's own primitives (fill, shadow, clip, restore), so the editor, Play,
-- thumbnails, PNG/PDF export and agent screenshots, which all draw through
-- tab/draw.luau, show the same pixels.
--
-- The canvas has no layers, blend modes or blur filters. What stands in:
--   - a hole (a rectangle round the item, the shape inside it the other way
--     round) clips by the nonzero rule: drop shadows knocked out under a
--     translucent silhouette, isolation under later opaque siblings, the
--     outside of a blend region;
--   - an inner shadow is the shadow a hole casts, clipped to the shape;
--   - a Gaussian blur of a solid shape is that shape's shadow in its colour
--     (layer blur, background blur over solid shapes);
--   - a blend mode over a known colour is the colour Cs' = (1-ab)Cs + ab B(Cb,Cs)
--     drawn by plain source-over (engine/composite.luau): exact at every
--     coverage. Over overlapping solid shapes the item is split into regions,
--     one per set of shapes under it (at most 4 partial ones, 16 regions).
-- Boards without effects, blends, masks or translucent groups skip it all:
-- `begin` finds nothing to do and every hook returns at once, leaving the
-- direct GPU path's batches as they were.

local C = require("../engine/composite")

local M = {}
M.C = C

local Draw: any = nil
-- (draw.luau hands itself over: no require cycle)
function M.bind(d: any)
	Draw = d
end

-- Statistics for tests and the trace.
M.stats = { begins = 0, planned = 0, regions = 0, holes = 0 }

local MAX_PARTIAL = 4 -- shapes a blend region set is split over
local MAX_HOLES = 8 -- later siblings an isolated child is cut by
local MAX_UNION = 64 -- shapes in a frame's union silhouette
local MAX_BACKDROP = 16 -- shapes re-blurred under a background blur

-- Paths ------------------------------------------------------------------------

-- Commands as Draw's outline_cmds gives them, through `m`, as flat points.
local function mapped(cmds: { any }, m: any): { any }
	local out = {}
	for _, k in cmds do
		local op = k[1]
		if op == "Z" then
			table.insert(out, { "Z" })
		else
			local t = { op }
			for j = 2, #k, 2 do
				local x, y = Draw.apply(m, k[j], k[j + 1])
				t[j], t[j + 1] = x, y
			end
			table.insert(out, t)
		end
	end
	return out
end

-- Twice the signed area of the control polygon (y down: positive clockwise).
local function area(cmds: { any }): number
	local s = 0
	local sx, sy, px, py = nil, nil, nil, nil
	local function to(x: number, y: number)
		if px then
			s += px * y - x * py
		end
		px, py = x, y
	end
	for _, k in cmds do
		local op = k[1]
		if op == "M" then
			if px and sx then
				to(sx, sy)
			end
			sx, sy = k[2], k[3]
			px, py = k[2], k[3]
		elseif op == "Z" then
			if sx then
				to(sx, sy)
			end
		else
			for j = 2, #k, 2 do
				to(k[j], k[j + 1])
			end
		end
	end
	if px and sx then
		to(sx, sy)
	end
	return s
end
M.area = area

-- The same outline traced the other way round.
local function reversed(cmds: { any }): { any }
	local out = {}
	local sub: { any } = {}
	local function flush()
		if #sub == 0 then
			return
		end
		local start = sub[1]
		local closed = sub[#sub][1] == "Z"
		local segs = {}
		local cx, cy = start[2], start[3]
		for k = 2, #sub do
			local s = sub[k]
			if s[1] ~= "Z" then
				table.insert(segs, { s = s, fx = cx, fy = cy })
				cx, cy = s[#s - 1], s[#s]
			end
		end
		table.insert(out, { "M", cx, cy })
		for k = #segs, 1, -1 do
			local g = segs[k]
			local s = g.s
			if s[1] == "L" then
				table.insert(out, { "L", g.fx, g.fy })
			elseif s[1] == "C" then
				table.insert(out, { "C", s[4], s[5], s[2], s[3], g.fx, g.fy })
			elseif s[1] == "Q" then
				table.insert(out, { "Q", s[2], s[3], g.fx, g.fy })
			end
		end
		if closed then
			table.insert(out, { "Z" })
		end
		sub = {}
	end
	for _, k in cmds do
		if k[1] == "M" then
			flush()
		end
		table.insert(sub, k)
	end
	flush()
	return out
end
M.reversed = reversed

local function append(p: any, cmds: { any }): any
	for _, k in cmds do
		local op = k[1]
		if op == "M" then
			p = p:move(k[2], k[3])
		elseif op == "L" then
			p = p:line(k[2], k[3])
		elseif op == "C" then
			p = p:cubic(k[2], k[3], k[4], k[5], k[6], k[7])
		elseif op == "Q" then
			p = p:quad(k[2], k[3], k[4], k[5])
		elseif op == "Z" then
			p = p:close()
		end
	end
	return p
end

-- The item's outline on the Canvas, clockwise (positive area), or nil.
local function outline(it: any, m: any, grow: number?): { any }?
	if not it.shape or not Draw.outline_cmds then
		return nil
	end
	local cmds = Draw.outline_cmds(it, grow or 0)
	if not cmds or #cmds == 0 then
		return nil
	end
	local out = mapped(cmds, m)
	if area(out) < 0 then
		out = reversed(out)
	end
	return out
end
M.outline = outline

-- A rectangle round `b` grown by `pad`, clockwise.
local function rect_cmds(b: { number }, pad: number): { any }
	local x0, y0, x1, y1 = b[1] - pad, b[2] - pad, b[1] + b[3] + pad, b[2] + b[4] + pad
	return { { "M", x0, y0 }, { "L", x1, y0 }, { "L", x1, y1 }, { "L", x0, y1 }, { "Z" } }
end

-- Everything in `b` (grown by `pad`) but the outline: a hole.
local function hole(cw: { any }, b: { number }, pad: number): any
	local p = append(ui.path(), rect_cmds(b, pad))
	M.stats.holes += 1
	return append(p, reversed(cw))
end

local function bounds_of(cmds: { any }): { number }
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, k in cmds do
		for j = 2, #k, 2 do
			local x, y = k[j], k[j + 1]
			if x < x0 then x0 = x end
			if x > x1 then x1 = x end
			if y < y0 then y0 = y end
			if y > y1 then y1 = y end
		end
	end
	if x0 > x1 then
		return { 0, 0, 0, 0 }
	end
	return { x0, y0, x1 - x0, y1 - y0 }
end

-- Plan ---------------------------------------------------------------------------

-- (a plan never keeps its list, the weak key here: Luau would free neither. It has it only
-- while `cur`.)
local plans = setmetatable({}, { __mode = "k" })
local cur: any = nil -- the plan of the root being drawn

local function let_go()
	if cur then
		cur.nodes = nil
	end
	cur = nil
end

-- Native layers (reports/render-native.md) ----------------------------------------
-- A host whose renderers draw isolated groups says so in `c:features()`: each
-- operation whose flag is true goes to `c:layer{}` ... `c:end_layer()`, real
-- pixels (text, images and meshes included); every other one keeps the
-- emulation below. A flag reads false until every renderer draws it.

local nat_canvas: any = nil
local nat: any = nil

-- The layer operations `c` draws, or nil.
function M.features(c: any): any
	local okf, f = pcall(function()
		return c:features()
	end)
	if okf and type(f) == "table" and (tonumber(f.version) or 0) >= 1 and f.layer == true then
		return f
	end
	return nil
end

local function native(c: any): any
	if nat_canvas ~= c then
		nat_canvas = c
		nat = M.features(c)
	end
	return nat
end
M.native = native

local function has_work(it: any): boolean
	if it.fx or it.mask or it.mk then
		return true
	end
	for _, p in it.fill or {} do
		if p.blend and C.mode(p.blend) then
			return true
		end
	end
	if (it.op or 1) < 1 and ((it.n or 0) > 1 or ((it.n or 0) > 0 and it.fill and #it.fill > 0)) then
		return true
	end
	return false
end

-- (Speed.map hands every leaf one shared table: copied before keeping it)
local function own(m: any): any
	return { a = m.a, b = m.b, c = m.c, d = m.d, e = m.e, f = m.f }
end

-- (never Speed.map here: it would overwrite the leaf table draw_root holds)
local function map_of(it: any): any
	return own(Draw.local_map(it))
end

local function plan(nodes: { any }): any
	local P = { nodes = nil :: any, parent = {}, op = {}, blur = {}, hidden = {}, any = false, by_id = {}, holes = {}, own_holes = {}, m = {}, b = {} }
	local stack = {}
	for i, it in nodes do
		while #stack > 0 and stack[#stack].last < i do
			table.remove(stack)
		end
		local top = stack[#stack]
		local pi = if top then top.i else nil
		P.parent[i] = pi
		P.by_id[it.id] = i
		P.op[i] = (if pi then P.op[pi] else 1) * (it.op or 1)
		P.hidden[i] = it.hidden == true or (pi ~= nil and P.hidden[pi] == true)
		local own = C.stack(it.fx).blur
		local inherited = if pi then P.blur[pi] else nil
		if own or inherited then
			P.blur[i] = math.sqrt((own or 0) ^ 2 + (inherited or 0) ^ 2)
		end
		if has_work(it) then
			P.any = true
		end
		if (it.n or 0) > 0 then
			table.insert(stack, { i = i, last = i + it.n })
		end
	end
	if not P.any then
		return P
	end
	M.stats.planned += 1
	-- Isolation: a translucent item's direct children are cut by the later
	-- opaque ones they meet; its own fill by all of them.
	for i, it in nodes do
		if (it.op or 1) < 1 and (it.n or 0) > 0 and not P.hidden[i] then
			local kids = {}
			local j = i + 1
			while j <= i + it.n do
				table.insert(kids, j)
				j += (nodes[j].n or 0) + 1
			end
			if #kids > 1 or it.fill then
				for a = 1, #kids do
					local ka = kids[a]
					local list = {}
					for b = a + 1, #kids do
						local kb = kids[b]
						local o = nodes[kb]
						if o.shape and not o.hidden and not o.mask and C.opaque(o, 1) then
							table.insert(list, kb)
							if #list >= MAX_HOLES then
								break
							end
						end
					end
					if #list > 0 then
						P.holes[ka] = list
					end
				end
				local own_list = {}
				for _, k in kids do
					local o = nodes[k]
					if o.shape and not o.hidden and not o.mask and C.opaque(o, 1) then
						table.insert(own_list, k)
						if #own_list >= MAX_HOLES then
							break
						end
					end
				end
				if #own_list > 0 then
					P.own_holes[i] = own_list
				end
			end
		end
	end
	return P
end

function M.begin(root: any)
	M.stats.begins += 1
	local nodes = root and root.nodes
	let_go() -- (a draw that failed never got to `finish`)
	if not nodes or not Draw then
		return
	end
	local p = plans[nodes]
	if not p then
		p = plan(nodes)
		plans[nodes] = p
	end
	cur = if p.any then p else nil
	if cur then
		cur.nodes = nodes
		cur.open = {}
		cur.layered = {}
	end
end

-- (tests) forget cached plans
function M.reset()
	plans = setmetatable({}, { __mode = "k" })
	let_go()
	nat_canvas, nat = nil, nil
	M.stats = { begins = 0, planned = 0, regions = 0, holes = 0 }
end

local function m_at(P: any, i: number): any
	local m = P.m[i]
	if not m then
		m = map_of(P.nodes[i])
		P.m[i] = m
	end
	return m
end

local function box_at(P: any, i: number): { number }
	local b = P.b[i]
	if not b then
		local x, y, w, h = Draw.canvas_bounds(P.nodes[i], m_at(P, i))
		b = { x, y, w, h }
		P.b[i] = b
	end
	return b
end

local function meets(a: { number }, b: { number }): boolean
	return a[1] < b[1] + b[3] and b[1] < a[1] + a[3] and a[2] < b[2] + b[4] and b[2] < a[2] + a[4]
end

local function inside(outer: { number }, inner: { number }, inset: number): boolean
	return outer[1] + inset <= inner[1] and outer[2] + inset <= inner[2]
		and outer[1] + outer[3] - inset >= inner[1] + inner[3] and outer[2] + outer[4] - inset >= inner[2] + inner[4]
end

-- Whether item j's shape covers all of `b` (a rectangle grown past it, an
-- untransformed rounded one with its corners clear of it).
local function covers(P: any, j: number, b: { number }): boolean
	local o = P.nodes[j]
	local sh = o.shape
	if not sh or sh.k ~= "rect" or not Draw.upright(m_at(P, j)) then
		return false
	end
	local r = 0
	for _, v in sh.r or {} do
		r = math.max(r, v)
	end
	return inside(box_at(P, j), b, r * 0.3)
end

-- Backdrop -----------------------------------------------------------------------

-- What is painted under item i before it, as the solid colour everything
-- covering it leaves (`base`, transparent at the root) and the shapes that
-- cover only part of it (`partial`, paint order, with their colours).
-- `known` false when an image, gradient or text lies under it.
local function backdrop(P: any, i: number, b: { number }?): any
	local me = b or box_at(P, i)
	local base: C.RGBA = { r = 0, g = 0, b = 0, a = 0 }
	local partial = {}
	local known = true
	local chain = {}
	local q = P.parent[i]
	while q do
		chain[q] = true
		q = P.parent[q]
	end
	for j = 1, i - 1 do
		local o = P.nodes[j]
		if P.hidden[j] or o.mask then
			continue
		end
		-- (inside an item that ended before i: still painted under it)
		local bj = box_at(P, j)
		if not meets(bj, me) then
			continue
		end
		if o.t == "text" or o.icon then
			known = false
			continue
		end
		if not o.shape or not o.fill or #o.fill == 0 then
			continue
		end
		local op = P.op[j]
		if chain[j] or covers(P, j, me) then
			local f = C.flat(o.fill, op, base)
			if f then
				base = f
				-- (a later full cover hides earlier partial shapes)
				if f.a >= 0.999 then
					partial = {}
				else
					for _, pp in partial do
						pp.under = true
					end
				end
			else
				known = false
			end
		else
			table.insert(partial, { j = j, it = o, op = op })
		end
	end
	return { base = base, partial = partial, known = known }
end
M.backdrop = function(root: any, i: number)
	M.begin(root)
	return if cur then backdrop(cur, i) else nil
end

-- Clip helpers ---------------------------------------------------------------------

local function push(c: any, path: any, entry: any)
	c:clip(path)
	entry.count += 1
end

-- Regions of item i under its partial backdrop shapes: each a set of clips
-- and the colour under it there. One region (no clips) without partials.
local function regions(P: any, i: number, bd: any): ({ any }, { any })
	local parts = {}
	for _, pp in bd.partial do
		if not pp.under and #parts < MAX_PARTIAL then
			table.insert(parts, pp)
		end
	end
	local out = {}
	local n = #parts
	for mask = 0, (2 ^ n) - 1 do
		local members, color, ok = {}, bd.base, true
		for k = 1, n do
			if bit32.band(mask, bit32.lshift(1, k - 1)) ~= 0 then
				table.insert(members, k)
			end
		end
		-- (members must all meet: a set that can't overlap has no region)
		for a = 1, #members do
			for b = a + 1, #members do
				if not meets(box_at(P, parts[members[a]].j), box_at(P, parts[members[b]].j)) then
					ok = false
				end
			end
		end
		if not ok then
			continue
		end
		local unknown = false
		for _, k in members do
			local pp = parts[k]
			local f = C.flat(pp.it.fill, pp.op, color)
			if f then
				color = f
			else
				unknown = true
				local mean = C.mean(pp.it.fill[#pp.it.fill], pp.op)
				if mean then
					color = C.over(color, mean, nil)
				end
			end
		end
		table.insert(out, { members = members, color = color, approx = unknown })
	end
	M.stats.regions += #out
	return out, parts
end

-- Clip to one region: inside its members, outside the other partials.
local function enter_region(c: any, P: any, i: number, region: any, parts: { any }, solid: boolean?): number
	local count = 0
	local me = box_at(P, i)
	local member = {}
	for _, k in region.members do
		member[k] = true
	end
	for k, pp in parts do
		local cw = outline(pp.it, m_at(P, pp.j), 0)
		if cw then
			if member[k] then
				c:clip(append(ui.path(), cw))
				count += 1
			elseif not solid or #region.members > 0 then
				c:clip(hole(cw, me, 2))
				count += 1
			end
		end
	end
	return count
end

-- Drawing ---------------------------------------------------------------------------

local function hexa(c: C.RGBA): string
	return C.hex(c)
end

-- A paint blended with `dst`: a colour or brush for Draw's fill.
local function blended(p: any, it: any, m: any, op: number, dst: C.RGBA, mode: string?): any
	if p.k == "solid" then
		local s = C.solid(p, op)
		if not s then
			return nil
		end
		return hexa(C.mix_rgba(dst, s, mode))
	end
	if type(p.stops) == "table" and #p.stops > 0 then
		local q = table.clone(p)
		local even = C.resample(p.stops, 9)
		for _, st in even do
			local s = C.rgba(st.color) :: C.RGBA
			s.a *= (p.op or 1) * op
			st.color = hexa(C.mix_rgba(dst, s, mode))
		end
		q.stops = even
		q.op = 1
		return Draw.brush(q, it, m, 1)
	end
	return nil
end

local function fill_path(c: any, it: any, m: any, paint: any)
	local path = Draw.shape_path(it, m, 0)
	if path and paint then
		c:fill(path, paint, if it.shape and it.shape.rule == "evenodd" then "evenodd" else nil)
	end
end

-- Own-fill isolation: cut by the opaque children over it.
local function own_holes(c: any, P: any, i: number): number
	local list = P.own_holes[i]
	if not list then
		return 0
	end
	local me = box_at(P, i)
	local n = 0
	for _, k in list do
		local cw = outline(P.nodes[k], m_at(P, k), 0)
		if cw and meets(box_at(P, k), me) then
			c:clip(hole(cw, me, 2))
			n += 1
		end
	end
	return n
end

local function restore(c: any, n: number)
	for _ = 1, n do
		c:restore()
	end
end

-- The blur the emulation draws for item i: none where native layers blur.
local function blur_of(c: any, P: any, i: number): number?
	local N = native(c)
	if N and N.blur == true then
		return nil
	end
	return P.blur[i]
end

-- Open hook, before an item draws anything: a native layer for its group
-- opacity and its layer blur (the format's saveLayer), ended after its stroke.
-- Returns the opacity its own paints and its children draw at.
function M.open(c: any, it: any, m: any, i: number?, op: number): number
	local mine = op * (it.op or 1)
	local P = cur
	if not P or not i or P.nodes[i] == nil or P.nodes[i].id ~= it.id or it.mask or P.hidden[i] then
		return mine
	end
	local N = native(c)
	if not N then
		return mine
	end
	local o = it.op or 1
	local st = C.stack(it.fx)
	local blur = if N.blur == true then st.blur else nil
	local n = it.n or 0
	local nf = if it.fill then #it.fill else 0
	local iso = o < 1
		and (n > 0 or nf > 1 or (nf > 0 and (it.stroke ~= nil or #st.drops > 0 or #st.inners > 0 or st.bgblur ~= nil)))
	if not iso and not blur then
		return mine
	end
	c:layer({ opacity = if iso then o else 1, blur = blur or 0 })
	P.layered[i] = if iso then "op" else "blur"
	table.insert(P.open, { key = it.id, count = 0, layer = true })
	M.stats.layers = (M.stats.layers or 0) + 1
	return if iso then op else mine
end

-- The opacity a container's stroke draws at, after its children.
function M.stroke_op(it: any, op: number): number
	local P = cur
	local i = P and P.by_id[it.id]
	if i and P.layered[i] == "op" then
		return op
	end
	return op * (it.op or 1)
end

-- Fill hook: true when the item's fill was drawn here (blends, layer blur,
-- isolation), false to let draw.luau draw it as ever.
function M.fill(c: any, it: any, m: any, op: number, i: number?, skip_gif: boolean?): boolean
	m = own(m)
	local P = cur
	if not P or not i or P.nodes[i] == nil or P.nodes[i].id ~= it.id then
		return false
	end
	local blur = blur_of(c, P, i)
	local N = native(c)
	local nblend = N ~= nil and N.blend == true
	local any_blend = false
	for _, p in it.fill or {} do
		-- (natively images blend too; lane 11's meshes blend themselves,
		-- tab/mesh_draw.luau: in its own layer, or over the holding fill)
		if C.mode(p.blend) and p.k ~= "mesh" and (p.k ~= "image" or nblend) then
			any_blend = true
		end
	end
	local cut = P.own_holes[i] ~= nil and P.layered[i] ~= "op"
	if not blur and not any_blend and not cut then
		return false
	end
	local n_cut = if cut then own_holes(c, P, i) else 0
	if blur then
		-- A Gaussian of a shape in one colour is that shape's shadow.
		local path = Draw.shape_path(it, m, 0)
		for _, p in it.fill or {} do
			if p.gif and skip_gif then
				continue
			end
			if p.k == "image" then
				Draw.draw_fill(c, setmetatable({ fill = { p } }, { __index = it }), m, op, skip_gif)
			else
				local col = C.mean(p, op)
				if col and path and col.a > 0 then
					c:shadow(path, { x = 0, y = 0, blur = blur, spread = 0, color = hexa(col) })
				end
			end
		end
		restore(c, n_cut)
		return true
	end
	if not any_blend then
		Draw.draw_fill(c, it, m, op, skip_gif)
		restore(c, n_cut)
		return true
	end
	if nblend then
		-- Each paint as draw.luau draws it (its map, a mesh's own transform),
		-- in a layer blending onto what is under it.
		for _, p in it.fill or {} do
			if p.gif and skip_gif then
				continue
			end
			local one = setmetatable({ fill = { p } }, { __index = it })
			local mode = C.mode(p.blend)
			if mode and p.k ~= "mesh" then
				c:layer({ blend = mode })
				Draw.draw_fill(c, one, m, op, skip_gif)
				c:end_layer()
			else
				Draw.draw_fill(c, one, m, op, skip_gif)
			end
		end
		restore(c, n_cut)
		return true
	end
	local bd = backdrop(P, i)
	local regs, parts = regions(P, i, bd)
	-- (an opaque fill: each region painted over the ones it is inside, later
	-- sets being subsets, so no holes and no seams along their edges)
	local opaque = C.opaque(it, op) or (function()
		for _, p in it.fill or {} do
			local s = C.solid(p, op)
			if s and s.a >= 0.999 then
				return true
			end
		end
		return false
	end)()
	for _, region in regs do
		local nclip = if #parts > 0 then enter_region(c, P, i, region, parts, opaque) else 0
		local dst = region.color
		for _, p in it.fill or {} do
			if p.gif and skip_gif then
				continue
			end
			local mode = C.mode(p.blend)
			if mode and p.k ~= "image" and p.k ~= "mesh" then
				fill_path(c, it, m, blended(p, it, m, op, dst, mode))
			else
				Draw.draw_fill(c, setmetatable({ fill = { p } }, { __index = it }), m, op, skip_gif)
			end
			-- (what this paint leaves is the next one's backdrop)
			local s = C.solid(p, op)
			if s then
				dst = C.over(dst, s, mode)
			else
				local mean = C.mean(p, op)
				if mean then
					dst = C.over(dst, mean, mode)
				end
			end
		end
		restore(c, nclip)
	end
	restore(c, n_cut)
	return true
end

-- The silhouette shadows are cast by: the shape, or for a frame with no
-- paint of its own the union of the shapes inside it (one path, every
-- outline clockwise, so the nonzero rule joins them).
local function silhouette(P: any, it: any, m: any, i: number): (any, { number }?)
	local painted = (it.fill and #it.fill > 0) or it.stroke ~= nil
	if it.shape and (painted or (it.n or 0) == 0) then
		local cw = outline(it, m, 0)
		return Draw.shape_path(it, m, 0), (if cw then bounds_of(cw) else nil)
	end
	if (it.n or 0) == 0 then
		return nil, nil
	end
	local p = ui.path()
	local any = false
	local b: { number }? = nil
	local count = 0
	for j = i + 1, i + it.n do
		local o = P.nodes[j]
		if not P.hidden[j] and o.shape and not o.mask and ((o.fill and #o.fill > 0) or o.stroke) then
			local cw = outline(o, m_at(P, j), 0)
			if cw then
				p = append(p, cw)
				any = true
				local bb = bounds_of(cw)
				if b then
					local x0, y0 = math.min(b[1], bb[1]), math.min(b[2], bb[2])
					local x1, y1 = math.max(b[1] + b[3], bb[1] + bb[3]), math.max(b[2] + b[4], bb[2] + bb[4])
					b = { x0, y0, x1 - x0, y1 - y0 }
				else
					b = bb
				end
				count += 1
				if count >= MAX_UNION then
					break
				end
			end
		end
	end
	if not any then
		return nil, nil
	end
	return p, b
end

-- The cut-out of a silhouette (for knock-outs): everything but it.
local function silhouette_hole(P: any, it: any, m: any, i: number, b: { number }, pad: number): { any }
	local holes = {}
	if it.shape and ((it.fill and #it.fill > 0) or it.stroke ~= nil or (it.n or 0) == 0) then
		local cw = outline(it, m, 0)
		if cw then
			table.insert(holes, hole(cw, b, pad))
		end
		return holes
	end
	for j = i + 1, i + (it.n or 0) do
		local o = P.nodes[j]
		if not P.hidden[j] and o.shape and not o.mask and ((o.fill and #o.fill > 0) or o.stroke) then
			local cw = outline(o, m_at(P, j), 0)
			if cw then
				table.insert(holes, hole(cw, b, pad))
				if #holes >= MAX_HOLES then
					break
				end
			end
		end
	end
	return holes
end

local function grown(b: { number }, pad: number): { number }
	return { b[1] - pad, b[2] - pad, b[3] + 2 * pad, b[4] + 2 * pad }
end

-- Under hook (replaces draw.luau's draw_shadows): background blur, then the
-- drop shadows in order.
function M.under(c: any, it: any, m: any, op: number, i: number?)
	m = own(m)
	local P = cur
	local st = C.stack(it.fx)
	if not P or not i or P.nodes[i] == nil or P.nodes[i].id ~= it.id then
		-- (no plan: the outer shadows as draw.luau always drew them)
		for _, e in st.drops do
			local path = Draw.shape_path(it, m, 0)
			if path then
				c:shadow(path, { x = e.x or 0, y = e.y or 0, blur = e.blur or 0, spread = e.spread or 0, color = Draw.fade(e.color or "#00000040", op) })
			end
		end
		return
	end
	local N = native(c)
	if st.bgblur and it.shape and N and N.backdrop == true then
		local path = Draw.shape_path(it, m, 0)
		if path then
			c:layer({ backdrop_blur = st.bgblur, clip = path })
			c:end_layer()
		end
	elseif st.bgblur and it.shape then
		local path = Draw.shape_path(it, m, 0)
		if path then
			local bd = backdrop(P, i)
			c:clip(path)
			if bd.base.a > 0 then
				c:fill(path, hexa(bd.base))
			end
			local drawn = 0
			for _, pp in bd.partial do
				if pp.under or drawn >= MAX_BACKDROP then
					continue
				end
				local o = pp.it
				local mo = m_at(P, pp.j)
				local op_o = pp.op
				local po = Draw.shape_path(o, mo, 0)
				if po then
					for _, p in o.fill or {} do
						local s = C.solid(p, op_o)
						if s then
							c:shadow(po, { x = 0, y = 0, blur = st.bgblur, spread = 0, color = hexa(s) })
						elseif p.k ~= "image" then
							local mean = C.mean(p, op_o)
							if mean then
								c:shadow(po, { x = 0, y = 0, blur = st.bgblur, spread = 0, color = hexa(mean) })
							end
						else
							Draw.draw_fill(c, setmetatable({ fill = { p } }, { __index = o }), mo, op_o)
						end
					end
					drawn += 1
				end
			end
			c:restore()
		end
	end
	if #st.drops == 0 then
		return
	end
	local path, sb = silhouette(P, it, m, i)
	if not path or not sb then
		return
	end
	local knock = not C.opaque(it, op) or ((it.n or 0) > 0 and not (it.fill and #it.fill > 0))
	local base = nil
	for _, e in st.drops do
		local col = C.rgba(e.color or "#00000040")
		if not col then
			continue
		end
		col.a *= op
		local mode = C.mode(e.blend)
		local layered = mode ~= nil and N ~= nil and N.blend == true
		if mode and not layered then
			base = base or backdrop(P, i).base
			col = C.mix_rgba(base, col, mode)
		end
		local reach = (e.blur or 0) * 1.5 + math.max(math.abs(e.x or 0), math.abs(e.y or 0)) + math.max(0, e.spread or 0) + 4
		local holes = if knock then silhouette_hole(P, it, m, i, sb, reach) else {}
		if layered then
			c:layer({ blend = mode })
		end
		for _, h in holes do
			c:clip(h)
		end
		c:shadow(path, { x = e.x or 0, y = e.y or 0, blur = e.blur or 0, spread = e.spread or 0, color = hexa(col) })
		restore(c, #holes)
		if layered then
			c:end_layer()
		end
	end
end

-- Over hook: inner shadows after the fill, in order. Each is the shadow a
-- hole round the shape casts, clipped to the shape.
function M.over(c: any, it: any, m: any, op: number, i: number?)
	m = own(m)
	if not it.fx or not it.shape then
		return
	end
	local st = C.stack(it.fx)
	if #st.inners == 0 then
		return
	end
	local cw = outline(it, m, 0)
	if not cw then
		return
	end
	local path = Draw.shape_path(it, m, 0)
	if not path then
		return
	end
	local b = bounds_of(cw)
	local P = cur
	local N = if P then native(c) else nil
	local under: C.RGBA? = nil
	for _, e in st.inners do
		local col = C.rgba(e.color or "#00000040")
		if not col then
			continue
		end
		col.a *= op
		local mode = C.mode(e.blend)
		local layered = mode ~= nil and N ~= nil and N.blend == true
		if mode and not layered then
			if not under then
				local base = if P and i and P.nodes[i] and P.nodes[i].id == it.id then backdrop(P, i).base else nil
				under = C.flat(it.fill, op, base) or C.mean((it.fill or {})[1], op) or base
			end
			col = C.mix_rgba(under, col, mode)
		end
		local reach = (e.blur or 0) * 1.5 + math.max(math.abs(e.x or 0), math.abs(e.y or 0)) + math.abs(e.spread or 0) + 4
		local ring = append(append(ui.path(), rect_cmds(b, reach)), reversed(cw))
		if layered then
			c:layer({ blend = mode })
		end
		c:clip(path)
		c:shadow(ring, { x = e.x or 0, y = e.y or 0, blur = e.blur or 0, spread = e.spread or 0, color = hexa(col) })
		c:restore()
		if layered then
			c:end_layer()
		end
	end
end

-- Stroke hook: true when a blurred stroke was drawn here.
function M.stroke(c: any, it: any, m: any, op: number): boolean
	m = own(m)
	local P = cur
	if not P then
		return false
	end
	local i = P.by_id[it.id]
	local blur = i and blur_of(c, P, i)
	if not blur or not it.shape then
		return false
	end
	local s = it.stroke
	local w = s.w or { 1, 1, 1, 1 }
	if not (w[1] == w[2] and w[2] == w[3] and w[3] == w[4]) or (w[1] or 0) <= 0 then
		return false
	end
	local t = w[1]
	local col: C.RGBA? = nil
	for _, p in s.fill or {} do
		col = C.mean(p, op)
		if col then
			break
		end
	end
	if not col then
		return false
	end
	local mid = if s.align == "inside" then -t / 2 elseif s.align == "outside" then t / 2 else 0
	local outer = outline(it, m, mid + t / 2)
	local inner = outline(it, m, mid - t / 2)
	if not outer then
		return false
	end
	local p = append(ui.path(), outer)
	if inner then
		p = append(p, reversed(inner))
	end
	c:shadow(p, { x = 0, y = 0, blur = blur, spread = 0, color = hexa(col) })
	return true
end

-- Enter hook, once an item is about to be drawn: its isolation cuts, and a
-- mask's clip for the siblings after it. True: draw nothing of it (a mask).
function M.enter(c: any, it: any, m: any, i: number?): boolean
	m = own(m)
	local P = cur
	if not P or not i or P.nodes[i] == nil or P.nodes[i].id ~= it.id then
		return false
	end
	local open = P.open
	if it.mask and (it.n or 0) == 0 and it.shape then
		local pi = P.parent[i]
		local entry = { key = "mask:" .. (if pi then P.nodes[pi].id else ""), count = 0 }
		local path = Draw.shape_path(it, m, 0)
		local N = native(c)
		if path and N and N.mask == true then
			-- The siblings after it draw into a layer it masks when their
			-- parent closes (text and images cut exactly, not by a box).
			c:layer({})
			entry.mask = path
			table.insert(open, entry)
			return true
		end
		if path then
			push(c, path, entry)
		end
		table.insert(open, entry)
		return true
	end
	local list = P.holes[i]
	local parent = P.parent[i]
	if list and not (parent and P.layered[parent] == "op") then
		local me = box_at(P, i)
		local entry = { key = it.id, count = 0 }
		for _, k in list do
			if meets(box_at(P, k), me) then
				local cw = outline(P.nodes[k], m_at(P, k), 0)
				if cw then
					push(c, hole(cw, grown(me, C.reach(it.fx)), 2), entry)
				end
			end
		end
		if entry.count > 0 then
			table.insert(open, entry)
		end
	end
	return false
end

-- Close what an entry opened: its clips, then its layer or mask.
local function close_entry(c: any, e: any)
	restore(c, e.count)
	if e.mask then
		c:mask()
		c:fill(e.mask, "#000000")
		c:end_layer()
	elseif e.layer then
		c:end_layer()
	end
end

local function pop(c: any, key: string)
	local P = cur
	if not P then
		return
	end
	local open = P.open
	while #open > 0 and open[#open].key == key do
		local e = table.remove(open)
		close_entry(c, e)
	end
end

-- After an item and everything inside it (its stroke included).
function M.leave(c: any, it: any)
	if cur then
		pop(c, it.id)
	end
end

-- Before a container's own clip is restored: the masks inside it end.
function M.close_in(c: any, it: any)
	if cur then
		pop(c, "mask:" .. it.id)
	end
end

-- At the end of a root: anything still open (a root-level mask).
function M.finish(c: any)
	local P = cur
	if P then
		while #P.open > 0 do
			local e = table.remove(P.open)
			close_entry(c, e)
		end
	end
	let_go()
	nat_canvas, nat = nil, nil
end

-- Whether a root needs a captured raster to keep some effect (exporters).
function M.raster_needed(root: any): (boolean, string?)
	for _, it in (root and root.nodes) or {} do
		local s = C.support(it)
		if s.level == "raster" then
			return true, s.why[1]
		end
	end
	return false, nil
end

-- What the canvas does with each item of a root (inspector, acceptance).
function M.report(root: any): { any }
	local out = {}
	M.begin(root)
	local P = cur
	for i, it in (root and root.nodes) or {} do
		if has_work(it) then
			local bd = if P then backdrop(P, i) else nil
			local ctx = { backdrop = if bd and bd.known and #bd.partial == 0 then "solid" elseif bd then "mixed" else nil }
			table.insert(out, { id = it.id, support = C.support(it, ctx) })
		end
	end
	let_go()
	return out
end

return M
