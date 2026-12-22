--!nonstrict
-- Lane 10 Compositor, window side (reports/CONTRACT-01.md section 3,
-- reports/render.md): a Compositing section in Properties (blend mode per
-- fill and per shadow, mask, how exactly the canvas draws it), palette rows
-- and a context menu row for masks, inner shadows, blurs and blend modes.
local ui = require("../pointer").ui
local C = require("../../engine/composite")

local M = { id = "10-compositor" }

local SHAPES = { rectangle = true, ellipse = true, polygon = true, path = true }

local function list(v: any): { any }
	if v == nil then
		return {}
	end
	if type(v) ~= "table" or v[1] == nil then
		return if type(v) == "table" and next(v) == nil then {} else { v }
	end
	return v
end

local function put(l: { any }): any
	return if #l == 0 then "__null" elseif #l == 1 then l[1] else l
end

-- Each selected node, as the file has it, then `done(nodes)`.
local function nodes_of(ctx: any, ids: { string }, done: (nodes: { any }) -> ())
	local got, left = {}, #ids
	if left == 0 then
		done({})
		return
	end
	for k, id in ids do
		ctx.source.node(id, function(info: any?)
			got[k] = if info and info.node then table.clone(info.node) else false
			left -= 1
			if left == 0 then
				local out = {}
				for i2 = 1, #ids do
					if got[i2] then
						out[#out + 1] = got[i2]
						got[i2].id = got[i2].id or ids[i2]
					end
				end
				done(out)
			end
		end)
	end
end

-- One undo step over every selected node: `make(node)` gives its props.
local function update_all(ctx: any, make: (n: any) -> any?, label: string, ids: { string }?)
	local sel = ids or ctx.selection()
	nodes_of(ctx, sel, function(nodes)
		local ops = {}
		for _, n in nodes do
			local p = make(n)
			if p and next(p) ~= nil then
				table.insert(ops, { op = "update", id = n.id, props = p })
			end
		end
		if #ops > 0 then
			ctx.edit(ops, label)
		else
			ctx.toast(`{label}: nothing to change`, "Select layers that support it")
		end
	end)
end

-- Fills as a list of tables (a bare colour string becomes a color fill).
local function fills_of(n: any): { any }
	local out = {}
	for _, f in list(n.fill) do
		if type(f) == "string" then
			table.insert(out, { type = "color", color = f })
		elseif type(f) == "table" then
			table.insert(out, table.clone(f))
		end
	end
	return out
end

local function set_fill_blend(ctx: any, mode: string, index: number?, ids: { string }?)
	update_all(ctx, function(n)
		local l = fills_of(n)
		if #l == 0 then
			return nil
		end
		for k, f in l do
			if index == nil or index == k then
				f.blendMode = if mode == "normal" then nil else C.DESIGN_FILE[mode] or mode
			end
		end
		return { fill = put(l) }
	end, "Blend mode", ids)
end

local function set_shadow_blend(ctx: any, mode: string, index: number, ids: { string }?)
	update_all(ctx, function(n)
		local l = {}
		for _, e in list(n.effect) do
			-- (a JSON null in the list arrives as userdata: kept as it was)
			table.insert(l, if type(e) == "table" then table.clone(e) else e)
		end
		local e = l[index]
		if type(e) ~= "table" or e.type ~= "shadow" then
			return nil
		end
		e.blendMode = if mode == "normal" then nil else C.DESIGN_FILE[mode] or mode
		return { effect = put(l) }
	end, "Shadow blend mode", ids)
end

local function add_effect(ctx: any, e: any, label: string)
	update_all(ctx, function(n)
		if n.type == "text" or n.type == "icon" then
			return nil
		end
		local l = {}
		for _, x in list(n.effect) do
			table.insert(l, x)
		end
		table.insert(l, e)
		return { effect = put(l) }
	end, label)
end

local function set_mask(ctx: any, on: boolean, ids: { string }?)
	update_all(ctx, function(n)
		if not SHAPES[n.type] then
			return nil
		end
		return { mask = if on then true else "__null" }
	end, if on then "Use as mask" else "Release mask", ids)
end

local function mode_label(name: any): string
	local m = if type(name) == "string" then C.mode(name) or "normal" else "normal"
	return C.LABELS[m] or "Normal"
end

-- What the inspector shows of a node, in plain strings and booleans. The
-- service's reply is never kept in ui.state: it can be frozen and carries
-- JSON nulls as userdata (an unset fill, null metadata), which state refuses.
local function summary(n: any): any
	local s = { type = if type(n.type) == "string" then n.type else "", mask = n.mask == true, fills = {}, shadows = {} }
	for k, f in fills_of(n) do
		s.fills[k] = mode_label(f.blendMode)
	end
	for k, e in list(n.effect) do
		if type(e) == "table" and e.type == "shadow" then
			table.insert(s.shadows, { k = k, inner = e.shadowType == "inner", label = mode_label(e.blendMode) })
		end
	end
	return s
end
M.summary = summary

-- Palette ----------------------------------------------------------------------

local function why_sel(ctx: any): () -> string?
	return function(): string?
		return if #ctx.selection() == 0 then "Select layers" else nil
	end
end

function M.actions(ctx: any, add: (any) -> ())
	add({ section = "Paint", label = "Use as mask", icon = "layers", why = why_sel(ctx), run = function()
		set_mask(ctx, true)
	end })
	add({ section = "Paint", label = "Release mask", icon = "layers", why = why_sel(ctx), run = function()
		set_mask(ctx, false)
	end })
	add({ section = "Paint", label = "Add inner shadow", icon = "plus", why = why_sel(ctx), run = function()
		add_effect(ctx, { type = "shadow", shadowType = "inner", offset = { x = 0, y = 2 }, blur = 6, color = "#00000040" }, "Add inner shadow")
	end })
	add({ section = "Paint", label = "Add layer blur", icon = "plus", why = why_sel(ctx), run = function()
		add_effect(ctx, { type = "blur", radius = 8 }, "Add layer blur")
	end })
	add({ section = "Paint", label = "Add background blur", icon = "plus", why = why_sel(ctx), run = function()
		add_effect(ctx, { type = "background_blur", radius = 16 }, "Add background blur")
	end })
	for _, mode in C.MODES do
		add({ section = "Paint", label = `Fill blend mode {C.LABELS[mode]}`, icon = "palette", why = why_sel(ctx), run = function()
			set_fill_blend(ctx, mode)
		end })
	end
end

function M.context_menu(ctx: any, ids: { string }, add: any, _sep: any)
	if #ids == 0 then
		return
	end
	add("Use as mask", nil, function()
		set_mask(ctx, true, ids)
	end)
	add("Release mask", nil, function()
		set_mask(ctx, false, ids)
	end)
end

-- Inspector --------------------------------------------------------------------

local function dropdown(ctx: any, o: { id: string, label: string, value: string, options: { string }, pick: (m: string) -> () }): any
	local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
	local open = ui.use_state(false)
	local anchor: any = {
		id = o.id, label = o.label, w_full = true, h = 28, pl = 8, pr = 8, gap = 6, rounded = 8, border = 0,
		bg = L.field, hover = { bg = L.field_active }, focus = { outline = 0 }, items = "center",
		on_click = ui.toggle(open),
		ui.text { o.value, text_size = 12, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
		ui.div { shrink = 0, color = L.faint, Kit.icon("chevDown", 13) },
	}
	local mp: any = { open = open, label = o.label, anchor = ui.button(anchor) }
	for _, m in o.options do
		table.insert(mp, Kit.menu_item(L, { label = C.LABELS[m], checked = (C.LABELS[m] == o.value), on_click = function()
			open:set(false)
			o.pick(m)
		end }))
	end
	for k, v in Kit.pop_style(L) do
		mp[k] = v
	end
	mp.w = 180
	return ui.menu(mp)
end

local function row(ctx: any, label: string, control: any): any
	return ui.row {
		w_full = true, gap = 8, items = "center", h = 32,
		ui.text { label, text_size = 12, color = ctx.L.faint, font = ctx.Look.UI, w = 76, shrink = 0, truncate = true },
		ui.div { grow = 1, min_w = 0, control },
	}
end

function M.inspector(ctx: any, ids: { string }): any
	if #ids ~= 1 then
		return nil
	end
	local id = ids[1]
	return ui.component(function(): any
		local state = ui.use_state({ id = "", node = false :: any })
		ui.effect(function()
			local _ = ctx.source.roots and ctx.source.roots:get()
			ctx.source.node(id, function(info: any?)
				if type(info) == "table" and type(info.node) == "table" then
					state:set({ id = id, node = summary(info.node) })
				end
			end)
		end)
		return ui.presence(function()
			return state:get()
		end, function(s: any)
			local n = s.node
			if not n or s.id ~= id or n.type == "text" or n.type == "icon" or n.type == "instance" then
				return ui.div {}
			end
			local L, Kit = ctx.L, ctx.Kit
			local body = {}
			for k, label in n.fills do
				table.insert(body, row(ctx, if k == 1 then "Fill blend" else `Fill {k}`, dropdown(ctx, {
					id = `p10-fill-blend-{k}`, label = `Fill {k} blend mode`, value = label,
					options = C.MODES, pick = function(m)
						set_fill_blend(ctx, m, k, { id })
					end,
				})))
			end
			for si, sh in n.shadows do
				local k = sh.k
				table.insert(body, row(ctx, if sh.inner then "Inner blend" else "Shadow blend", dropdown(ctx, {
					id = `p10-shadow-blend-{k}`, label = `Shadow {si} blend mode`, value = sh.label,
					options = C.MODES, pick = function(m)
						set_shadow_blend(ctx, m, k, { id })
					end,
				})))
			end
			if SHAPES[n.type] then
				table.insert(body, Kit.check(L, { id = "p10-mask", label = "Use as mask", get = function()
					return n.mask
				end, set = function(on)
					set_mask(ctx, on, { id })
				end }))
			end
			if #body == 0 then
				return ui.div {}
			end
			return ui.div { id = "p10-compositing", w_full = true, Kit.section(L, "Compositing", nil, body) }
		end, { w_full = true })
	end)({})
end

return M
