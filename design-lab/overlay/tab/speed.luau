--!strict
-- Less script work per frame for the board (speed_patch.py wires it in):
-- what a draw makes again with the same result, made once and kept with
-- what it was made from; what the overlay scanned the whole Design for at
-- every pan, kept per index; bursts of fonts and pictures arriving, one
-- redraw. Nothing here changes what is drawn: a kept path is the one the
-- same numbers build. Entries are keyed by the scene's own tables (a shape,
-- an item's icon), which the tab never changes in place (a live drag or a
-- state clones them first), and used only while the size, map and data
-- they were built from are equal.

local M = {}

-- The upright box of an item's corners on the Canvas (draw.luau's
-- `canvas_bounds`), without the four corner tables and the iterator: the
-- same products and sums, in the same order, so the same numbers.
function M.bounds(it: any, m: any): (number, number, number, number)
	local w, h = it.box.w, it.box.h
	local a, b, c, d, e, f = m.a, m.b, m.c, m.d, m.e, m.f
	local x0, y0 = math.huge, math.huge
	local x1, y1 = -math.huge, -math.huge
	local x, y = a * 0 + c * 0 + e, b * 0 + d * 0 + f
	x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	x, y = a * w + c * 0 + e, b * w + d * 0 + f
	x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	x, y = a * w + c * h + e, b * w + d * h + f
	x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	x, y = a * 0 + c * h + e, b * 0 + d * h + f
	x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	return x0, y0, x1 - x0, y1 - y0
end

-- A leaf's local map (draw.luau's `M.local_map`) in one table used again:
-- what a leaf's drawing does with its map it does at once, by value (its
-- paths, brushes and boxes are made from the numbers; the caches below copy
-- them), and the next item's map is asked for after. An item with children
-- keeps its map open until its children are drawn: a table of its own.
local leaf = { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
function M.map(it: any, local_map: (any) -> any): any
	if (it.n or 0) > 0 then
		return local_map(it)
	end
	local xf = it.xf
	if xf then
		leaf.a, leaf.b, leaf.c, leaf.d, leaf.e, leaf.f = xf.a, xf.b, xf.c, xf.d, xf.e, xf.f
	else
		local box = it.box
		leaf.a, leaf.b, leaf.c, leaf.d, leaf.e, leaf.f = 1, 0, 0, 1, box.x, box.y
	end
	return leaf
end

-- A canvas text's options (draw.luau's `draw_text`) in one table used
-- again: zgx reads them during the call and keeps none of them.
local topts: any = {}
function M.text_opts(t: any, color: string, za: string, transform: { number }?): any
	local o = topts
	o.transform = transform
	o.font = t.font
	o.size = t.size or 14
	o.weight = t.weight
	o.italic = t.italic
	o.color = color
	o.line_height = t.lh
	o.letter_spacing = if t.ls and t.ls ~= 0 then t.ls else nil
	o.width = t.wrap
	o.align = za
	o.baseline = "top"
	return o
end

-- Paths kept by what they were built from. A zgx path, once drawn, is
-- drawn again as it is (it can't be extended), so one built for the same
-- outline under the same map is the same drawing. Keyed (weakly) by the
-- scene's own tables: an item's shape, an icon's part. A new scene brings
-- new tables, and the old entries go with the old ones.
local function same_map(e: any, m: any): boolean
	return e.a == m.a and e.b == m.b and e.c == m.c and e.d == m.d and e.e == m.e and e.f == m.f
end

local outlines = setmetatable({}, { __mode = "k" }) :: any
-- The path of `it`'s outline grown by `out` under `m`: draw.luau's
-- `path_of(outline_cmds(it, out), m)`, nil where it has none.
function M.outline(it: any, m: any, out: number, outline_cmds: (any, number) -> any, path_of: (any, any) -> any): any
	local function build(): any
		local cmds = outline_cmds(it, out)
		if not cmds then
			return nil
		end
		return path_of(cmds, m)
	end
	local sh = it.shape
	if type(sh) ~= "table" or out ~= out then
		return build()
	end
	local w, h = it.box.w, it.box.h
	local per = outlines[sh]
	local e = per and per[out]
	if e and e.w == w and e.h == h and e.sk == sh.k and e.sd == sh.d and e.sr == sh.r and same_map(e, m) then
		return e.path
	end
	local path = build()
	if path == nil then
		return nil
	end
	if not per then
		per = {}
		outlines[sh] = per
	end
	per[out] = { w = w, h = h, sk = sh.k, sd = sh.d, sr = sh.r, a = m.a, b = m.b, c = m.c, d = m.d, e = m.e, f = m.f, path = path }
	return path
end

local icons = setmetatable({}, { __mode = "k" }) :: any
-- Part `k` of an item's icon (`ic`, the item's own table: the parts are
-- shared by every use of the same icon) under `f`: draw.luau's
-- `path_of(parse_svg(d), f)`.
function M.icon(ic: any, k: number, part: any, f: any, path_of: (any, any) -> any, parse: (string) -> any): any
	local d = part.d or ""
	local per = icons[ic]
	local e = per and per[k]
	if e and e.part == part and e.src == d and same_map(e, f) then
		return e.path
	end
	local path = path_of(parse(d), f)
	if not per then
		per = {}
		icons[ic] = per
	end
	per[k] = { part = part, src = d, a = f.a, b = f.b, c = f.c, d = f.d, e = f.e, f = f.f, path = path }
	return path
end

-- The overlay's nodes an agent has marked in progress, in the index's
-- order: found once per index (canvas.luau makes a new one when the roots
-- change), not by scanning every node at every pan and zoom.
local wips = setmetatable({}, { __mode = "k" }) :: any
function M.wip_ids(i: any): { string }
	local hit = wips[i]
	if hit then
		return hit
	end
	local out = {}
	for _, id in i.order do
		local n = i.by[id]
		if n and n.it.wip then
			table.insert(out, id)
		end
	end
	wips[i] = out
	return out
end

-- The `img:` keys a root's nodes show, as a set, kept per nodes list (a
-- picture decoded asks every root whether it shows it).
local shown = setmetatable({}, { __mode = "k" }) :: any
function M.shows(nodes: { any }?, key: string): boolean
	if not nodes then
		return false
	end
	local set = shown[nodes]
	if not set then
		set = {}
		for _, it in nodes do
			for _, p in it.fill or {} do
				local src = p.src
				if type(src) == "string" and string.sub(src, 1, 4) == "img:" then
					set[string.sub(src, 5)] = true
				end
			end
		end
		shown[nodes] = set
	end
	return set[key] == true
end

-- Bursts, one redraw. Each font face loaded drew every root again (and
-- made the index again); a Design with six faces drew itself six times in
-- a row. Each picture decoded drew the roots showing it, one picture at a
-- time. Now: one redraw `M.WAIT` ms after the first of a burst, all of it
-- in one `ui.batch` (one draw of each root, one index).
M.WAIT = 40
local pending_all = false
function M.redraw_all(redrawers: { () -> () })
	if pending_all then
		return
	end
	pending_all = true
	ui.after(M.WAIT, function()
		pending_all = false
		ui.batch(function()
			for _, f in redrawers do
				f()
			end
		end)
	end)
end

local pending_pics: { string } = {}
function M.picture(key: string, listeners: { (key: string) -> () })
	table.insert(pending_pics, key)
	if #pending_pics > 1 then
		return
	end
	ui.after(M.WAIT, function()
		local keys = pending_pics
		pending_pics = {}
		ui.batch(function()
			for _, k in keys do
				for _, l in listeners do
					(l :: any)(k, keys)
				end
			end
		end)
	end)
end

-- Large boards use per-item drawing for every retained pass, including
-- mixed native and streamed materials. Small static passes are whole draws.
function M.large(list: {any}): boolean
    local count = 0
    for _, root in list do
        count += #(root.nodes or {})
        if count > 1600 then return true end
    end
    return false
end

-- Bitmap arrivals are paint changes. Avoid invalidating the hit index,
-- selection, panels and drag state for every image. Shader passes also
-- depend on the root identity, so invalidate those once per burst.
local serial = 0
function M.refresh(roots: any, keys: {string}?, hasLive: any)
    local list = roots:peek()
    local composite = not M.large(list) and hasLive(list)
    serial += 1
    ui.batch(function()
        for i, root in list do
            local hit = keys == nil
            for _, key in keys or {} do
                if M.shows(root.nodes, key) then hit = true break end
            end
            if not hit then continue end
            if composite then
                local nextRoot = table.clone(root)
                nextRoot.pics = serial
                local live = roots:live_at(i)
                roots:set_key(i, nextRoot)
                if live then roots:set_live(i, live) end
            else
                roots.items:set_key({i, "asset"}, serial)
            end
        end
    end)
end

return M
