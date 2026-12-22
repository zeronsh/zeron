--!nonstrict
-- Lane 05 (Pen parity 023-032): palette rows, right-click rows and the
-- Scale inspector section for selection, transform, scale, paste to
-- replace, groups, order and alignment (reports/CONTRACT-01.md §3).
-- The board's keys and drags are in tab/p05_select.luau, patched into the
-- Canvas by parity/p05_selection.py.
local Sel = require("../p05_select")
local Scale = require("../p05_scale")
local Tree = require("../p05_tree")

local function index(ctx: any): any
	local api = ctx.api()
	local ix = api and api.index
	return if ix then ix:peek() else { by = {}, kids = { [""] = {} }, order = {} }
end

local function root_ok(ctx: any): ((id: string) -> boolean)?
	local ps = ctx.source.page_source
	return if ps and ps.on_page then ps.on_page else nil
end

local function top(ctx: any): { string }
	return Sel.topmost(index(ctx), ctx.selection())
end

local function select(ctx: any, ids: { string })
	local api = ctx.api()
	if api and api.select then
		api.select(ids)
	else
		ctx.source.selection:set(ids)
	end
end

-- One edit; the layers it made selected when asked (ungroup, replace).
local function run(ctx: any, ops: { any }, label: string, select_made: boolean?)
	ctx.source.edit(ops, label, {
		done = function(ok: boolean, res: any)
			if not ok then
				return -- (service_source says why)
			end
			if select_made and type(res) == "table" and type(res.ids) == "table" and #res.ids > 0 then
				local ids = {}
				for _, id in res.ids do
					if type(id) == "string" then
						table.insert(ids, id)
					end
				end
				ctx.source.selection:set(ids)
				if ctx.source.select then
					ctx.source.select(ids)
				end
			end
			Scale.say_warnings(res, label)
		end,
	})
end

local function has_inner(ids: { string }): boolean
	for _, id in ids do
		if string.find(id, "/", 1, true) then
			return true
		end
	end
	return false
end

local function has_container(ctx: any, ids: { string }): boolean
	local i = index(ctx)
	for _, id in ids do
		local n = i.by[id]
		if n and n.it.t == "frame" and not string.find(id, "/", 1, true) then
			return true
		end
	end
	return false
end

local ALIGN_ROWS = {
	{ "left", "Align left", "alignL", "A" },
	{ "hcenter", "Align horizontal centres", "alignHC", "H" },
	{ "right", "Align right", "alignR", "D" },
	{ "top", "Align top", "alignT", "W" },
	{ "vcenter", "Align vertical centres", "alignVC", "V" },
	{ "bottom", "Align bottom", "alignB", "S" },
}

return {
	id = "05-selection",

	actions = function(ctx: any, add: any)
		local function need(): string?
			return if #ctx.selection() == 0 then "Nothing selected" else nil
		end
		local function need_frame(): string?
			return if #ctx.selection() == 0 then "Nothing selected" elseif not has_container(ctx, ctx.selection()) then "Select a group or frame" else nil
		end
		local function need_inner(): string?
			return if not has_inner(ctx.selection()) then "Select a layer inside an Instance" else nil
		end
		add({ section = "Select", label = "Select all", icon = "target", keys = { "Ctrl", "A" }, run = function()
			local all = Sel.all(index(ctx), ctx.selection(), root_ok(ctx))
			if all then
				select(ctx, all)
			end
		end })
		add({ section = "Select", label = "Select parent", icon = "arrowLeft", keys = { "⇧", "Enter" }, why = need, run = function()
			select(ctx, Sel.parents(index(ctx), ctx.selection()))
		end })
		add({ section = "Select", label = "Select children", icon = "arrowRight", keys = { "Enter" }, why = need, run = function()
			local out = Sel.children(index(ctx), ctx.selection())
			select(ctx, out)
		end })
		add({ section = "Arrange", label = "Show or hide selection", icon = "eye", keys = { "Ctrl", "⇧", "H" }, why = need, run = function()
			local list = ctx.source.tree and ctx.source.tree:peek() or {}
			local ops, label = Tree.set_ops(list, Tree.topmost(list, ctx.selection()), "hidden")
			if #ops > 0 then
				run(ctx, ops, label)
			end
		end })
		add({ section = "Arrange", label = "Lock or unlock selection", icon = "lock", keys = { "Ctrl", "⇧", "L" }, why = need, run = function()
			local list = ctx.source.tree and ctx.source.tree:peek() or {}
			local ops, label = Tree.set_ops(list, Tree.topmost(list, ctx.selection()), "lock")
			if #ops > 0 then
				run(ctx, ops, label)
			end
		end })
		add({ section = "Arrange", label = "Ungroup", icon = "group", keys = { "Ctrl", "⇧", "G" }, why = need_frame, run = function()
			run(ctx, { { op = "ungroup", ids = top(ctx) } }, "Ungroup", true)
		end })
		add({ section = "Arrange", label = "Bring forward", icon = "arrowDown", keys = { "Ctrl", "]" }, why = need, run = function()
			run(ctx, { { op = "order", ids = top(ctx), to = "forward" } }, "Bring forward")
		end })
		add({ section = "Arrange", label = "Send backward", icon = "arrowDown", keys = { "Ctrl", "[" }, why = need, run = function()
			run(ctx, { { op = "order", ids = top(ctx), to = "backward" } }, "Send backward")
		end })
		add({ section = "Arrange", label = "Scale tool", icon = "corners", keys = { "K" }, run = function()
			if Scale.on() then
				Scale.stop()
			else
				Scale.start()
			end
		end })
		add({ section = "Arrange", label = "Flip horizontal", icon = "flipH", keys = { "⇧", "H" }, why = need, run = function()
			run(ctx, { { op = "flip", ids = top(ctx), axis = "x" } }, "Flip")
		end })
		add({ section = "Arrange", label = "Flip vertical", icon = "flipV", keys = { "⇧", "V" }, why = need, run = function()
			run(ctx, { { op = "flip", ids = top(ctx), axis = "y" } }, "Flip")
		end })
		add({ section = "Arrange", label = "Rotate 90° right", icon = "rotate", why = need, run = function()
			run(ctx, { { op = "rotate90", ids = top(ctx), by = -90 } }, "Rotate")
		end })
		add({ section = "Arrange", label = "Rotate 90° left", icon = "rotate", why = need, run = function()
			run(ctx, { { op = "rotate90", ids = top(ctx), by = 90 } }, "Rotate")
		end })
		for _, a in ALIGN_ROWS do
			add({ section = "Arrange", label = a[2], icon = a[3], keys = { "Alt", a[4] }, why = need, run = function()
				run(ctx, { { op = "align", ids = top(ctx), to = a[1] } }, "Align")
			end })
		end
		add({ section = "Arrange", label = "Distribute horizontal spacing", icon = "padH", why = function()
			return if #ctx.selection() < 3 then "Select three or more layers" else nil
		end, run = function()
			run(ctx, { { op = "distribute", ids = top(ctx), axis = "x" } }, "Distribute")
		end })
		add({ section = "Arrange", label = "Distribute vertical spacing", icon = "padV", why = function()
			return if #ctx.selection() < 3 then "Select three or more layers" else nil
		end, run = function()
			run(ctx, { { op = "distribute", ids = top(ctx), axis = "y" } }, "Distribute")
		end })
		add({ section = "Edit", label = "Paste to replace", icon = "swap", keys = { "Ctrl", "⇧", "R" }, why = need, run = function()
			run(ctx, { { op = "replace", ids = top(ctx) } }, "Paste to replace", true)
		end })
		add({ section = "Components", label = "Replace inside instance", icon = "instance", keys = { "⇧", "Alt", "R" }, why = need_inner, run = function()
			run(ctx, { { op = "replace_inside", ids = ctx.selection() } }, "Replace inside instance", true)
		end })
	end,

	context_menu = function(ctx: any, ids: { string }, add: any, sep: any)
		if #ids == 0 then
			add("Select all", "Ctrl A", function()
				local all = Sel.all(index(ctx), {}, root_ok(ctx))
				if all then
					select(ctx, all)
				end
			end)
			return
		end
		add("Select parent", "⇧ Enter", function()
			select(ctx, Sel.parents(index(ctx), ids))
		end)
		if has_container(ctx, ids) then
			add("Ungroup", "Ctrl ⇧ G", function()
				run(ctx, { { op = "ungroup", ids = Sel.topmost(index(ctx), ids) } }, "Ungroup", true)
			end)
		end
		sep()
		add("Bring forward", "Ctrl ]", function()
			run(ctx, { { op = "order", ids = Sel.topmost(index(ctx), ids), to = "forward" } }, "Bring forward")
		end)
		add("Send backward", "Ctrl [", function()
			run(ctx, { { op = "order", ids = Sel.topmost(index(ctx), ids), to = "backward" } }, "Send backward")
		end)
		sep()
		add("Scale", "K", function()
			Scale.start()
		end, { checked = Scale.on() })
		add("Rotate 90° right", nil, function()
			run(ctx, { { op = "rotate90", ids = Sel.topmost(index(ctx), ids), by = -90 } }, "Rotate")
		end)
		if has_inner(ids) then
			add("Replace inside instance", "⇧ Alt R", function()
				run(ctx, { { op = "replace_inside", ids = ids } }, "Replace inside instance", true)
			end)
		end
	end,

	inspector = function(ctx: any, ids: { string }): any
		return Scale.section(ctx, ids)
	end,
}
