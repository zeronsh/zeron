--!nonstrict
-- Inputs for a project shader (engine/lab_shader.luau M.scene roles),
-- captured once per scene revision with the reference drawing path:
--   object      the layer's own paints below the shader (@object in a fill)
--   background  everything drawn before the layer, ancestors included (@background)
--   content     the layer with its children, strokes and effects (@object in an effect)
--   mask        the layer's shape or glyphs in white (@sdf, and live text coverage)
-- All in the layer's box, at most 768 px a side; a turned layer is drawn
-- turned back, in its own space (the worker turns the output again). Nothing outside the root is
-- drawn. Pictures are loaded first so a pending one never becomes an input.
local MAX_SIDE = 768
-- (an input with nothing in it: transparent, as the reference editor samples an empty layer)
local EMPTY = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGBgAAAABQABpfZFQAAAAABJRU5ErkJggg=="

local function region(it: any, text: boolean?): any
	local b = it.box
	local y, h = b.y, b.h
	local t = it.text
	if text and t and t.th then
		h = math.min(b.h, t.th)
		local offset = if t.valign == "bottom" then b.h - h elseif t.valign == "middle" then (b.h - h) / 2 else 0
		y = b.y + offset
	end
	return { x = b.x, y = y, width = b.w, height = h, scale = math.min(1, MAX_SIDE / math.max(b.w, h, 1)) }
end

-- The node list each role draws.
local function nodes_for(root: any, at: number, role: string, layer: number): { any }?
	local it = root.nodes[at]
	if role == "background" then
		local out = table.create(at - 1)
		for i = 1, at - 1 do
			out[i] = root.nodes[i]
		end
		return out
	elseif role == "content" then
		local out = {}
		for i = at, at + (it.n or 0) do
			table.insert(out, root.nodes[i])
		end
		local first = table.clone(out[1])
		first.fxl, first.fxs = nil, nil
		out[1] = first
		return out
	elseif role == "object" then
		local base = table.clone(it)
		base.fill, base.n, base.stroke, base.fxl, base.fxs = {}, 0, nil, nil, nil
		for i = 1, layer - 1 do
			base.fill[i] = it.fill[i]
		end
		if it.text then
			-- (the text drawn with the paints under the shader)
			if #base.fill == 0 then return {} end
		end
		return { base }
	elseif role == "mask" then
		local base = table.clone(it)
		-- (render data, not a UI colour: only the mask's alpha is read)
		base.fill = { { k = "solid", color = "#ffffffff" } }
		base.n, base.stroke, base.fx, base.fxl, base.fxs, base.op = 0, nil, nil, nil, nil, nil
		return { base }
	end
	return nil
end

local function turned(xf: any): boolean
	return type(xf) == "table" and (math.abs(xf.b or 0) > 1e-9 or math.abs(xf.c or 0) > 1e-9
		or math.abs((xf.a or 1) - 1) > 1e-9 or math.abs((xf.d or 1) - 1) > 1e-9)
end

-- Maps for a turned layer: each top node of the list taken into the layer's
-- own space (a node's map carries to its subtree, so only the tops get one).
local function maps_for(Draw: any, it: any, nodes: { any }): any
	local back = Draw.invert(Draw.local_map(it))
	local maps, last = {}, 0
	for i, n in nodes do
		if i > last then
			maps[n.id] = back
		end
		last = math.max(last, i + (n.n or 0))
	end
	return maps
end

return function(ui: any, src: any, done: (png: string?) -> ())
	local Draw = require("./draw")
	local roles = src.roles or {}
	local root = src.root
	local at
	for i, it in (root and root.nodes) or {} do
		if it.id == roles.of then
			at = i
			break
		end
	end
	if not at then
		return done(nil)
	end
	local it = root.nodes[at]
	if not it.box or it.box.w < 1 or it.box.h < 1 then
		return done(nil)
	end
	local options = region(it, roles.text)
	local turn = turned(it.xf) and Draw.invert and Draw.local_map
	if turn then
		options.y -= it.box.y
		options.x = 0
	end
	local wanted = {}
	for _, role in { "object", "background", "content", "mask" } do
		if roles[role] then
			table.insert(wanted, role)
		end
	end
	local pngs = {}
	local function step(k: number)
		local role = wanted[k]
		if not role then
			src.pngs = pngs
			local first = pngs.content or pngs.object or pngs.background or pngs.mask
			return done(first or EMPTY)
		end
		local nodes = nodes_for(root, at, role, roles.layer or 1)
		if not nodes or #nodes == 0 then
			-- (nothing under the shader: a transparent input, as in the file format)
			pngs[role] = EMPTY
			return step(k + 1)
		end
		local part = table.clone(root)
		part.nodes = nodes
		part.live = nil
		local live = if turn then { v = part.v, maps = maps_for(Draw, it, nodes) } else nil
		local function capture()
			local ok, promise = pcall(ui.render_canvas, function(c)
				Draw.draw_root(c, part, live)
			end, options)
			if not ok then
				return done(nil)
			end
			promise:after(function(png)
				if type(png) == "string" and #png <= 3500000 then
					pngs[role] = png
				end
				step(k + 1)
			end, function()
				done(nil)
			end)
		end
		if Draw.ensure and Draw.picture_keys and role ~= "mask" then
			Draw.ensure(Draw.picture_keys(nodes), capture)
		else
			capture()
		end
	end
	step(1)
end
