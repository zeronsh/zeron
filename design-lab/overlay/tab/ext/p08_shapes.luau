--!strict
-- (design-lab p08) Palette and context menu entries for shapes and layout
-- (reports/CONTRACT-01.md). They give keyboard access to what lane 08 adds:
-- the polygon and icon tools, SVG paste, arc presets, and the flex frame's
-- "Include stroke in layout" and "Remove flex layout" (Shift+Alt+A, the format's
-- key). No rail buttons: the toolbar stays compact.
local ui = require("../pointer").ui
local P08 = require("../canvas_p08")
local Props = require("../shape_props_p08")

local function kinds(ctx: any, ids: { string }): { string }
	local out = {}
	local index = P08.index_of(ctx)
	for _, id in ids do
		local n = index and index.by and index.by[id]
		table.insert(out, if n and n.it then n.it.t else "")
	end
	return out
end

local function all_of(ctx: any, ids: { string }, t: string): boolean
	if #ids == 0 then
		return false
	end
	for _, k in kinds(ctx, ids) do
		if k ~= t then
			return false
		end
	end
	return true
end

local function flex_frames(ctx: any, ids: { string }): boolean
	local index = P08.index_of(ctx)
	if #ids == 0 or not index or not index.by then
		return false
	end
	-- (any flex frame or instance among them: the op skips the rest)
	for _, id in ids do
		local n = index.by[id]
		local t = n and n.it and n.it.t
		if (t == "frame" or t == "instance") and n.it.lay then
			return true
		end
	end
	return false
end

local function each(ctx: any, ids: { string }, props: { [string]: any }, label: string)
	local ops = {}
	for _, id in ids do
		table.insert(ops, { op = "update", id = id, props = props })
	end
	if #ops > 0 then
		ctx.edit(ops, label)
	end
end

-- Toggle the flex frames' layoutIncludeStroke: on unless every one has it.
local function toggle_include(ctx: any, ids: { string })
	local left = #ids
	local all_on = true
	for _, id in ids do
		ctx.source.node(id, function(info: any?)
			local node = if type(info) == "table" then (info.node or info) else nil
			if not (type(node) == "table" and node.layoutIncludeStroke == true) then
				all_on = false
			end
			left -= 1
			if left == 0 then
				each(ctx, ids, { layoutIncludeStroke = if all_on then "__null" else true }, "Include stroke in layout")
			end
		end)
	end
end

-- the format's remove-layout: one unlayout op (frames keep their size, children
-- stay put). False when no flex frame is selected.
local function remove_flex(ctx: any, ids: { string }): boolean
	if not flex_frames(ctx, ids) then
		return false
	end
	local nodes = {}
	for _, id in ids do
		nodes[id] = { type = "frame", layout = "vertical" }
	end
	local ops = Props.unlayout_ops(ids, nodes)
	if not ops then
		return false
	end
	ctx.edit(ops, "Remove flex layout")
	return true
end

local function is_remove_key(k: any): boolean
	local key = if type(k.key) == "string" then string.lower(k.key) else ""
	return k.shift == true and k.alt == true and not k.cmd and key == "a"
end

local ARCS = {
	{ label = "Half ellipse", props = { startAngle = "__null", sweepAngle = 180, innerRadius = "__null" } },
	{ label = "Quarter ellipse", props = { startAngle = "__null", sweepAngle = 90, innerRadius = "__null" } },
	{ label = "Ring", props = { startAngle = "__null", sweepAngle = "__null", innerRadius = 0.6 } },
	{ label = "Reset arc", props = { startAngle = "__null", sweepAngle = "__null", innerRadius = "__null" } },
}

local function paste_svg(ctx: any)
	local api = ctx.api()
	if not P08.clipboard_svg() then
		ctx.toast("No SVG on the clipboard", "Copy SVG markup, then paste it here.", "info")
		return
	end
	-- (this editor's Canvas only, and nothing left for a later Ctrl+V)
	P08.force_svg_once(ctx)
	if api and api.key then
		api.key({ key = "v", cmd = true, shift = false, alt = false, p08_ext = true })
	end
	P08.clear_once()
end

-- An .svg file as editable layers, placed as a paste would be, in the
-- editor that asked. If that editor closes before the file is read, nothing
-- happens: no other editor takes the import.
local function import_svg(ctx: any)
	local api = ctx.api()
	if not (api and api.key) then
		ctx.toast("Open a design first", nil, "info")
		return
	end
	local function fail(title: string): (err: any) -> ()
		return function(err: any)
			if P08.alive(ctx) then
				ctx.toast(title, tostring(err), "danger")
			end
		end
	end
	ui.open_files({ title = "Import SVG" } :: any):after(function(files: any)
		local f = files and files[1]
		if not f or not P08.alive(ctx) then
			return
		end
		local name = if type(f) == "table" then tostring(f.name or "") else ""
		ui.read_file(f):after(function(text: any)
			if not P08.alive(ctx) then
				return
			end
			local now = ctx.api()
			if not (now and now.key) then
				return
			end
			if type(text) ~= "string" or not P08.is_svg(text) then
				ctx.toast("Not an SVG file", if name ~= "" then name else nil, "danger")
				return
			end
			P08.import_once(text, (string.gsub(name, "%.[sS][vV][gG]$", "")), ctx)
			now.key({ key = "v", cmd = true, shift = false, alt = false, p08_ext = true })
			P08.clear_once()
		end, fail("Couldn't read the file"))
	end, fail("Couldn't open the file picker"))
end

return {
	id = "08-shapes",
	actions = function(ctx: any, add: (a: any) -> ())
		add({ section = "Insert", label = "Polygon tool", icon = "polygon", run = function()
			ctx.tool:set("polygon")
		end })
		add({ section = "Insert", label = "Icon tool", icon = "icon", run = function()
			ctx.tool:set("icon")
		end })
		add({ section = "Edit", label = "Paste SVG", icon = "code", run = function()
			paste_svg(ctx)
		end })
		add({ section = "Insert", label = "Import SVG file", icon = "code", run = function()
			import_svg(ctx)
		end })
		for _, a in ARCS do
			add({
				section = "Arrange",
				label = `Ellipse: {a.label}`,
				icon = "ellipse",
				why = function(): string?
					return if all_of(ctx, ctx.selection(), "ellipse") then nil else "Select ellipses"
				end,
				run = function()
					each(ctx, ctx.selection(), a.props, a.label)
				end,
			})
		end
		add({
			section = "Arrange",
			label = "Include stroke in layout",
			icon = "layV",
			why = function(): string?
				return if flex_frames(ctx, ctx.selection()) then nil else "Select frames with flex layout"
			end,
			run = function()
				toggle_include(ctx, ctx.selection())
			end,
		})
		add({
			section = "Arrange",
			label = "Remove flex layout",
			icon = "rows",
			keys = { "⇧", "Alt", "A" },
			why = function(): string?
				return if flex_frames(ctx, ctx.selection()) then nil else "Select frames with flex layout"
			end,
			run = function()
				remove_flex(ctx, ctx.selection())
			end,
		})
	end,
	key = function(ctx: any, k: any): boolean
		if is_remove_key(k) then
			return remove_flex(ctx, ctx.selection())
		end
		return false
	end,
	context_menu = function(ctx: any, ids: { string }, add: (label: string, shortcut: string?, fn: () -> (), o: any?) -> (), sep: () -> ())
		if all_of(ctx, ids, "ellipse") then
			sep()
			add("Half ellipse", nil, function()
				each(ctx, ids, ARCS[1].props, "Half ellipse")
			end)
			add("Ring", nil, function()
				each(ctx, ids, ARCS[3].props, "Ring")
			end)
			add("Reset arc", nil, function()
				each(ctx, ids, ARCS[4].props, "Reset arc")
			end)
		elseif flex_frames(ctx, ids) then
			sep()
			add("Include stroke in layout", nil, function()
				toggle_include(ctx, ids)
			end)
			add("Remove flex layout", "⇧ Alt A", function()
				remove_flex(ctx, ids)
			end)
		end
		if #ids <= 1 and P08.clipboard_svg() then
			sep()
			add("Paste SVG", "Ctrl V", function()
				paste_svg(ctx)
			end)
		end
	end,
}
