--!nonstrict
-- Lane 12 (image fills, strokes, media clipboard): palette rows, context menu
-- rows, keys and the Image section (reports/CONTRACT-01.md section 3).
-- Keys claimed: Ctrl+Shift+C (Copy as PNG). Ctrl+V and Ctrl+C are watched,
-- not taken over: Ctrl+V places a copied picture, SVG markup or another
-- Lab's layers and otherwise leaves the board's paste alone; Ctrl+C also puts
-- the layers on the system clipboard.

local Media = require("../media_clipboard")
local CropEditor = require("../image_crop_editor")

local function selected(ctx: any): { string }
	return ctx.selection() or {}
end

local function nothing(ctx: any): (() -> string?)
	return function(): string?
		return if #selected(ctx) == 0 then "Nothing selected" else nil
	end
end

local function has_image(ctx: any, id: string): boolean
	local api = ctx.api and ctx.api()
	local ix = api and api.index and api.index:peek()
	local n = ix and ix.by[id]
	if not n then
		return false
	end
	for _, p in n.it.fill or {} do
		if p.k == "image" then
			return true
		end
	end
	return false
end

-- Reset the crop of every selected layer's image fills, one edit.
local function reset_crops(ctx: any)
	local ids = selected(ctx)
	local left, ops = #ids, {}
	if left == 0 then
		return
	end
	local function finish()
		left -= 1
		if left > 0 then
			return
		end
		if #ops == 0 then
			ctx.toast("No cropped image fills selected")
			return
		end
		ctx.edit(ops, "Reset crop")
	end
	for _, id in ids do
		ctx.source.node(id, function(info: any?)
			local fill = type(info) == "table" and type(info.node) == "table" and info.node.fill
			local changed = false
			if type(fill) == "table" then
				local single = fill[1] == nil
				local list = if single then { fill } else fill
				local out = {}
				for i, p in list do
					if type(p) == "table" and p.type == "image" and p.transform ~= nil then
						-- (a turned or mirrored picture keeps its turn: only the crop goes)
						local t = CropEditor.reset_transform(p.transform)
						if not CropEditor.same(t, p.transform) then
							p = table.clone(p)
							p.transform = t
							changed = true
						end
					end
					out[i] = p
				end
				if changed then
					table.insert(ops, { op = "update", id = id, props = { fill = if single then out[1] else out } })
				end
			end
			finish()
		end)
	end
end

return {
	id = "12-media",
	actions = function(ctx: any, add: any)
		add({ section = "Insert", label = "Insert image or SVG…", icon = "image", run = function()
			Media.insert(ctx)
		end })
		add({ section = "Edit", label = "Paste image or SVG", icon = "image", run = function()
			Media.paste(ctx)
		end })
		add({ section = "Export", label = "Copy as PNG", icon = "copy", keys = { "Ctrl", "Shift", "C" }, why = nothing(ctx), run = function()
			Media.copy_png(ctx, selected(ctx))
		end })
		add({ section = "Export", label = "Copy as JSON", icon = "code", why = nothing(ctx), run = function()
			Media.copy_json(ctx, selected(ctx))
		end })
		add({ section = "Paint", label = "Reset image crop", icon = "refresh", why = nothing(ctx), run = function()
			reset_crops(ctx)
		end })
	end,
	context_menu = function(ctx: any, ids: { string }, add: any, sep: any)
		if #ids == 0 then
			add("Paste image or SVG", nil, function()
				Media.paste(ctx)
			end)
			add("Insert image or SVG…", nil, function()
				Media.insert(ctx)
			end)
			return
		end
		add("Copy as PNG", "Ctrl+Shift+C", function()
			Media.copy_png(ctx, ids)
		end)
		add("Copy as JSON", nil, function()
			Media.copy_json(ctx, ids)
		end)
		if #ids == 1 and has_image(ctx, ids[1]) then
			sep()
			add("Reset image crop", nil, function()
				reset_crops(ctx)
			end)
		end
	end,
	key = function(ctx: any, k: any): boolean
		if k.editing or not k.cmd then
			return false
		end
		local key = k.key
		if k.shift and not k.alt and (key == "c" or key == "C") then
			Media.copy_png(ctx, selected(ctx))
			return true
		end
		if not k.shift and not k.alt and (key == "v" or key == "V") then
			return Media.on_paste(ctx)
		end
		return false
	end,
	inspector = function(ctx: any, ids: { string }): any
		if #ids ~= 1 or string.find(ids[1], "/", 1, true) then
			return nil
		end
		return CropEditor.section(ctx, ids[1])
	end,
}
