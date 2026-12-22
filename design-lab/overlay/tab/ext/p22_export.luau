--!nonstrict
-- Lane 22: Export in the inspector, the palette and the context menu.
-- Replaces the built-in Export section (parity/p22_export.py) with one that
-- adds SVG (outlined text), vector PDF, scopes, JPEG quality, tiled oversized
-- pictures and a pixel-size preview. The work is in ../vx_export.luau.
local ui = require("../pointer").ui
local Look = require("../look")
local VX = require("../vx_export")

local SCOPES = {
	{ value = "selection", label = "Selection" },
	{ value = "page", label = "Page" },
	{ value = "document", label = "All pages" },
}

local function scope_label(v: string): string
	for _, s in SCOPES do
		if s.value == v then
			return s.label
		end
	end
	return "Selection"
end

local function quality_label(q: number): string
	for _, p in VX.QUALITY do
		if p.value == q then
			return p.label
		end
	end
	return `{q}`
end

local function status_state(did: string): any
	return ui.state(`vx.export.status.{did}`, "")
end

-- Run an export as a task: progress and the result in the status line, a
-- toast for failures and for what a vector file only approximates.
local function start(ctx: any, o: any, label: string?)
	local did = ctx.source.did
	local status = status_state(did)
	ui.task(function()
		status:set("Exporting")
		o.status = function(s: string)
			status:set(s)
		end
		local ok, res = pcall(VX.run, ctx, o)
		if not ok then
			status:set("")
			if ctx.toast then
				ctx.toast(`Couldn't {string.lower(label or "export")}`, VX.message(res), "danger")
			end
			return
		end
		if res.cancelled then
			status:set("")
			return
		end
		status:set(res.note or "Exported")
		local warns = res.warnings or {}
		if #warns > 0 and ctx.toast then
			ctx.toast("Exported with approximations", table.concat(warns, "\n"))
		elseif ctx.toast and o.from_palette then
			ctx.toast(label or "Exported", res.note)
		end
	end)
end

local function copy_svg(ctx: any, ids: { string }?, outline: boolean?)
	ui.task(function()
		local ok, res = pcall(VX.copy_svg, ctx, { ids = ids, outline = outline ~= false })
		if not ctx.toast then
			return
		end
		if not ok then
			ctx.toast("Couldn't copy as SVG", VX.message(res), "danger")
		elseif #(res.warnings or {}) > 0 then
			ctx.toast("Copied with approximations", table.concat(res.warnings, "\n"))
		else
			ctx.toast("Copied as SVG", res.note)
		end
	end)
end

-- A dropdown as the inspector's: a field (h28 r8), its value, a chevron, a Kit menu.
local function dropdown(ctx: any, o: { id: string, label: string, value: () -> string, items: { any }, menu_w: number? }): Node
	local L, Kit = ctx.L, ctx.Kit
	local open = ui.use_state(false)
	local anchor: any = {
		id = o.id, label = o.label, w_full = true, h = 28, pl = 8, pr = 8, gap = 6, rounded = 8, border = 0,
		bg = L.field, hover = { bg = L.field_active }, focus = { outline = 0 }, items = "center",
		on_click = ui.toggle(open),
		ui.text { o.value, text_size = 12, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
		ui.div { shrink = 0, color = L.faint, Kit.icon("chevDown", 13) },
	}
	local mp: any = { open = open, label = o.label, anchor = ui.button(anchor) }
	for _, it in o.items do
		table.insert(mp, Kit.menu_item(L, { label = it.label, checked = it.checked, on_click = it.on_click }))
	end
	for k, v in Kit.pop_style(L) do
		mp[k] = v
	end
	mp.w = o.menu_w or 140
	return ui.menu(mp)
end

local function cell(n: Node): Node
	return ui.div { grow = 1, basis = 0, min_w = 0, n }
end

local Section = ui.component(function(p: any): Node
	local ctx, ids = p.ctx, p.ids
	local L, Kit = ctx.L, ctx.Kit
	local did = ctx.source.did
	local prefs = VX.prefs(did)
	local caps = VX.caps()
	local status = status_state(did)
	local function get(k: string): any
		local v = prefs:get()[k]
		if v == nil then
			return VX.DEFAULTS[k]
		end
		return v
	end
	local function set(k: string, v: any)
		VX.set_pref(did, k, v)
	end
	local function formats(): { string }
		local c = caps:get()
		local list = { "PNG" }
		if c.jpeg then
			table.insert(list, "JPEG")
		end
		if c.webp then
			table.insert(list, "WEBP")
		end
		table.insert(list, "SVG")
		table.insert(list, "PDF")
		return list
	end
	local function fmt(): string
		local f = get("format")
		for _, x in formats() do
			if x == f then
				return f
			end
		end
		return "PNG"
	end
	local function raster(): boolean
		local f = fmt()
		return f ~= "SVG" and f ~= "PDF"
	end

	local format_drop = ui.presence(function(): string
		return table.concat(formats(), ",")
	end, function(_: string): Node
		local items = {}
		for _, f in formats() do
			table.insert(items, { label = f, checked = function(): boolean
				return fmt() == f
			end, on_click = function()
				set("format", f)
			end })
		end
		return dropdown(ctx, { id = "vx-export-format", label = "Export format", value = fmt, items = items })
	end, { grow = 1, basis = 0, min_w = 0 })

	local scale_items = {}
	for _, s in VX.SCALES do
		table.insert(scale_items, { label = VX.fmt_scale(s), checked = function(): boolean
			return get("scale") == s
		end, on_click = function()
			set("scale", s)
		end })
	end
	local scale_drop = dropdown(ctx, { id = "vx-export-scale", label = "Export scale", value = function(): string
		return VX.fmt_scale(get("scale"))
	end, items = scale_items, menu_w = 100 })

	local scope_items = {}
	for _, s in SCOPES do
		table.insert(scope_items, { label = s.label, checked = function(): boolean
			return get("scope") == s.value
		end, on_click = function()
			set("scope", s.value)
		end })
	end
	local scope_drop = dropdown(ctx, { id = "vx-export-scope", label = "Export scope", value = function(): string
		return scope_label(get("scope"))
	end, items = scope_items })

	local q_items = {}
	for _, q in VX.QUALITY do
		table.insert(q_items, { label = q.label, checked = function(): boolean
			return get("quality") == q.value
		end, on_click = function()
			set("quality", q.value)
		end })
	end
	local quality_drop = dropdown(ctx, { id = "vx-export-quality", label = "JPEG quality", value = function(): string
		return quality_label(get("quality"))
	end, items = q_items, menu_w = 120 })

	-- The second row: what the format adds (scale or quality, outline, tiles).
	local options = ui.presence(fmt, function(f: string): Node
		local row: any = { id = "vx-export-options", w_full = true, gap = 6, items = "center" }
		if f == "JPEG" then
			table.insert(row, cell(quality_drop))
		end
		if f == "SVG" then
			table.insert(row, Kit.check(L, { id = "vx-export-outline", label = "Outline text", get = function(): boolean
				return get("outline") ~= false
			end, set = function(on: boolean)
				set("outline", on)
			end }))
		elseif f ~= "PDF" then
			table.insert(row, cell(Kit.check(L, { id = "vx-export-tiles", label = "Tiles", get = function(): boolean
				return get("tiles") == true
			end, set = function(on: boolean)
				set("tiles", on)
			end })))
		end
		if #row == 0 then
			return ui.div { id = "vx-export-options", h = 0 }
		end
		return ui.row(row)
	end, { w_full = true })

	-- What comes out: pixel size for pictures, pages or files for vector.
	local function preview(): string
		local f = fmt()
		local scope = get("scope")
		if f == "PDF" then
			return if scope == "selection" then `{#ids} page{if #ids == 1 then "" else "s"}, vector` else `{scope_label(scope)}, vector`
		elseif f == "SVG" then
			return if scope == "selection" then `{#ids} file{if #ids == 1 then "" else "s"}, vector` else `{scope_label(scope)}, vector`
		end
		if scope ~= "selection" then
			return `{scope_label(scope)} at {VX.fmt_scale(get("scale"))}`
		end
		local s = VX.describe(VX.preview(ctx, ids, get("scale"), get("tiles")))
		if f == "WEBP" or f == "PNG" then
			s ..= if s == "" then "Lossless" else ", lossless"
		end
		return s
	end

	local function export()
		start(ctx, {
			format = fmt(), scale = get("scale"), quality = get("quality"), scope = get("scope"),
			ids = if get("scope") == "selection" then ids else nil,
			outline = get("outline") ~= false, tiles = get("tiles") == true,
		}, "Export")
	end

	return Kit.section(L, "Export", {
		Kit.icon_btn(L, { id = "vx-copy-svg", icon = "copy", label = "Copy as SVG", on_click = function()
			copy_svg(ctx, ids, get("outline") ~= false)
		end }),
	}, {
		ui.column {
			id = "vx-export",
			w_full = true,
			gap = 6,
			ui.row {
				w_full = true,
				gap = 6,
				format_drop,
				ui.presence(function(): string
					return if raster() then "scale" else "scope"
				end, function(which: string): Node
					return if which == "scale" then scale_drop else scope_drop
				end, { grow = 1, basis = 0, min_w = 0 }),
			},
			ui.presence(function(): string
				return if raster() then "scope" else "none"
			end, function(which: string): Node
				if which == "none" then
					return ui.div { h = 0 }
				end
				return ui.row { w_full = true, gap = 6, cell(scope_drop) }
			end, { w_full = true }),
			options,
			ui.row {
				id = "vx-export-size",
				w_full = true,
				h = 20,
				items = "center",
				Kit.text(L, preview, { size = 12, color = L.muted, truncate = true, grow = 1 }),
			},
			ui.row { w_full = true, Kit.button(L, { id = "vx-export-go", label = "Export", icon = "download", on_click = export, grow = 1 }) },
			ui.show(function(): boolean
				return status:get() ~= ""
			end, ui.div {
				id = "vx-export-status",
				role = "status",
				w_full = true,
				px = 10,
				py = 6,
				rounded = 8,
				bg = L.field,
				ui.text { status, text_size = 12, color = L.fg, font = Look.UI, wrap = true },
			}),
		},
	})
end)

local function sel(ctx: any): { string }
	return (ctx.selection and ctx.selection()) or {}
end

local function none(ctx: any): (() -> string?)
	return function(): string?
		return if #sel(ctx) == 0 then "Nothing selected" else nil
	end
end

local function palette_run(ctx: any, o: any, label: string)
	o.from_palette = true
	if (o.scope or "selection") == "selection" then
		o.ids = sel(ctx)
	end
	local prefs = VX.prefs(ctx.source.did):peek()
	o.quality = o.quality or prefs.quality
	o.tiles = if o.tiles == nil then prefs.tiles == true else o.tiles
	if o.outline == nil then
		o.outline = prefs.outline ~= false
	end
	start(ctx, o, label)
end

return {
	id = "22-export",
	actions = function(ctx: any, add: (any) -> ())
		add({ section = "Export", label = "Copy as SVG", icon = "copy", why = none(ctx), run = function()
			copy_svg(ctx, sel(ctx))
		end })
		local rows = {
			{ "Export selection as SVG", { format = "SVG" }, true, "code" },
			{ "Export selection as PDF", { format = "PDF" }, true, "download" },
			{ "Export page as PDF", { format = "PDF", scope = "page" }, false, "download" },
			{ "Export all pages as PDF", { format = "PDF", scope = "document" }, false, "download" },
			{ "Export page as SVG", { format = "SVG", scope = "page" }, false, "code" },
			{ "Export selection as PNG 1x", { format = "PNG", scale = 1 }, true, "image" },
			{ "Export selection as PNG 2x", { format = "PNG", scale = 2 }, true, "image" },
			{ "Export selection as PNG 3x", { format = "PNG", scale = 3 }, true, "image" },
			{ "Export selection as JPEG 2x", { format = "JPEG", scale = 2 }, true, "image" },
			{ "Export selection as WebP 2x", { format = "WEBP", scale = 2 }, true, "image" },
			{ "Export page as PNG 2x", { format = "PNG", scale = 2, scope = "page" }, false, "image" },
		}
		for _, r in rows do
			local label, base, needs, icon = r[1], r[2], r[3], r[4]
			add({ section = "Export", label = label, icon = icon, why = if needs then none(ctx) else nil, run = function()
				palette_run(ctx, table.clone(base), label)
			end })
		end
	end,
	context_menu = function(ctx: any, ids: { string }, add: any, sep: any)
		if #ids == 0 then
			return
		end
		sep()
		add("Copy as SVG", nil, function()
			copy_svg(ctx, ids)
		end)
		add("Export as SVG", nil, function()
			palette_run(ctx, { format = "SVG", ids = ids }, "Export as SVG")
		end)
		add("Export as PDF", nil, function()
			palette_run(ctx, { format = "PDF", ids = ids }, "Export as PDF")
		end)
	end,
	inspector = function(ctx: any, ids: { string }): any
		if #ids == 0 then
			return nil
		end
		return Section({ ctx = ctx, ids = ids })
	end,
}
