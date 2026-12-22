--!nonstrict
-- Lane 09 Typography, window side (reports/CONTRACT-01.md section 3):
-- palette rows and keys for text alignment and styles (the format's
-- Ctrl+Alt+L / T / R / J; Ctrl+I, Ctrl+U, Ctrl+Shift+X), Custom fonts,
-- missing fonts, and the Custom fonts dialog's mount point.
local Panel = require("../type_panel")
local Dialog = require("../type_fonts_dialog")
local zeron = require("../../zeron")("design-lab")

local M = { id = "09-typography" }

-- The selected layers when they are all text (the Typography section's
-- view of them), else nil.
local function text_sel(ctx: any): ({ string }?, { any }?)
	local ids = ctx.selection()
	if #ids == 0 then
		return nil, nil
	end
	local cur = Panel.current
	if #cur.ids ~= #ids then
		return nil, nil
	end
	for i, id in ids do
		if cur.ids[i] ~= id then
			return nil, nil
		end
	end
	return ids, cur.nodes
end

local function set_all(ctx: any, props: any, label: string): boolean
	local ids, nodes = text_sel(ctx)
	if not ids then
		return false
	end
	local ops = {}
	for i, id in ids do
		local p = if type(props) == "function" then props(nodes[i]) else props
		table.insert(ops, { op = "update", id = id, props = p })
		for k, v in p do
			nodes[i][k] = if v == "__null" then nil else v
		end
	end
	ctx.edit(ops, label)
	return true
end

-- A flag on (all on) toggles off, else on.
local function toggle(ctx: any, key: string, on_value: any, label: string): boolean
	local ids, nodes = text_sel(ctx)
	if not ids then
		return false
	end
	local all = true
	for _, n in nodes do
		if n[key] ~= on_value then
			all = false
		end
	end
	return set_all(ctx, { [key] = if all then "__null" else on_value }, label)
end

local ALIGN = {
	{ "left", "Text align left", "L" },
	{ "center", "Text align center", "T" },
	{ "right", "Text align right", "R" },
	{ "justify", "Text align justified", "J" },
}
local VALIGN = {
	{ "top", "Text align top" },
	{ "middle", "Text align middle" },
	{ "bottom", "Text align bottom" },
}

local function why_text(ctx: any): () -> string?
	return function(): string?
		return if text_sel(ctx) then nil else "Select text layers"
	end
end

function M.actions(ctx: any, add: (any) -> ())
	for _, a in ALIGN do
		add({ section = "Text", label = a[2], icon = "text", keys = { "Ctrl", "Alt", a[3] }, why = why_text(ctx), run = function()
			set_all(ctx, { textAlign = if a[1] == "left" then "__null" else a[1] }, "Text align")
		end })
	end
	for _, a in VALIGN do
		add({ section = "Text", label = a[2], icon = "text", why = why_text(ctx), run = function()
			set_all(ctx, { textAlignVertical = if a[1] == "top" then "__null" else a[1] }, "Text vertical align")
		end })
	end
	add({ section = "Text", label = "Toggle italic", icon = "text", keys = { "Ctrl", "I" }, why = why_text(ctx), run = function()
		toggle(ctx, "fontStyle", "italic", "Italic")
	end })
	add({ section = "Text", label = "Toggle underline", icon = "text", keys = { "Ctrl", "U" }, why = why_text(ctx), run = function()
		toggle(ctx, "underline", true, "Underline")
	end })
	add({ section = "Text", label = "Toggle strikethrough", icon = "text", keys = { "Ctrl", "Shift", "X" }, why = why_text(ctx), run = function()
		toggle(ctx, "strikethrough", true, "Strikethrough")
	end })
	add({ section = "Text", label = "Manage custom fonts…", icon = "text", run = function()
		Panel.dialog:set(true)
	end })
	add({ section = "Text", label = "Select layers with missing fonts", icon = "alert", run = function()
		local did = ctx.source and ctx.source.did
		zeron.service():call("type_fonts", { did = did }):after(function(r: any)
			Panel.set_info(r)
			local ids, fams = {}, {}
			for _, m in r.missing or {} do
				table.insert(fams, m.family)
				for _, id in m.layers do
					if not string.find(id, "/", 1, true) then
						table.insert(ids, id)
					end
				end
			end
			if #fams == 0 then
				ctx.toast("No missing fonts")
				return
			end
			if #ids > 0 and ctx.source.selection then
				ctx.source.selection:set(ids)
			end
			ctx.toast(`Missing: {table.concat(fams, ", ")}`, `{#ids} layers selected`)
		end, function(e: any)
			ctx.toast("Could not check fonts", tostring(e), "danger")
		end)
	end })
end

function M.key(ctx: any, k: any): boolean
	if k.editing or not k.cmd then
		return false
	end
	local key = string.upper(tostring(k.key or ""))
	if k.alt and not k.shift then
		for _, a in ALIGN do
			if key == a[3] then
				return set_all(ctx, { textAlign = if a[1] == "left" then "__null" else a[1] }, "Text align")
			end
		end
		return false
	end
	if k.alt then
		return false
	end
	if key == "I" and not k.shift then
		return toggle(ctx, "fontStyle", "italic", "Italic")
	elseif key == "U" and not k.shift then
		return toggle(ctx, "underline", true, "Underline")
	elseif key == "X" and k.shift then
		return toggle(ctx, "strikethrough", true, "Strikethrough")
	end
	return false
end

function M.inspector(ctx: any, _ids: { string }): any
	if Panel.dialog:get() then
		return Dialog.mount(ctx)
	end
	return nil
end

return M
