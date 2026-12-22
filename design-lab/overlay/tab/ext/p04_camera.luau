-- Lane 04 (camera, zoom, snapping, pixel grid): palette rows, the empty
-- canvas's right-click toggles and a Canvas section under Properties when
-- nothing is selected. The keys (Z zoom tool, Shift+', Ctrl+Shift+') live in
-- the canvas itself (tab/cam.luau), so they work wherever its keys arrive.
local ui = require("../pointer").ui
local Prefs = require("../cam_prefs")
local Cam = require("../cam")

local function camera(ctx: any): any
	local api = ctx.api()
	return if api then api.camera else nil
end

local function need_camera(ctx: any): () -> string?
	return function(): string?
		return if camera(ctx) then nil else "Open a design first"
	end
end

-- The properties panel with nothing selected, showing the Canvas section.
local function open_settings(ctx: any)
	local sel = ctx.source and ctx.source.selection
	if sel and #(sel:peek() or {}) > 0 then
		sel:set({})
	end
	Cam.prefs_panel():set(true)
end

-- A toggle's palette label says what choosing it does.
local SWITCH = {
	pixel_grid = { "Hide pixel grid", "Show pixel grid" },
	snap_pixels = { "Turn off snap to pixel grid", "Snap to pixel grid" },
	snap_objects = { "Turn off snap to objects", "Snap to objects" },
	snap_spacing = { "Turn off equal-spacing snaps", "Snap to equal spacing" },
	spacing_hints = { "Hide spacing hints", "Show spacing hints" },
	wheel_zoom = { "Use scroll wheel to pan", "Use scroll wheel to zoom" },
	invert_zoom = { "Restore zoom direction", "Invert zoom direction" },
	momentum = { "Turn off momentum scrolling", "Momentum scrolling" },
	reduce_motion = { "Restore camera motion", "Reduce camera motion" },
}
local KEYS = {
	pixel_grid = { "⇧", "'" },
	snap_pixels = { "Ctrl", "⇧", "'" },
}
local ICONS = {
	pixel_grid = "hash",
	snap_pixels = "hash",
	snap_objects = "target",
	snap_spacing = "gap",
	spacing_hints = "padding",
	wheel_zoom = "click",
	invert_zoom = "swap",
	momentum = "hand",
	reduce_motion = "sparkles",
}

local function prefs_section(ctx: any): any
	local L, Kit = ctx.L, ctx.Kit
	local rows = {}
	for _, key in Prefs.ORDER do
		-- (a row: a column's items = "center" centred each check horizontally)
		table.insert(rows, ui.row {
			id = `camera-pref-{key}`,
			w_full = true,
			h = 24,
			items = "center",
			justify = "start",
			Kit.check(L, {
				label = Prefs.LABELS[key],
				get = function(): boolean
					return Prefs.get(key) == true
				end,
				set = function(on: boolean)
					Prefs.set(key, on)
				end,
			}),
		})
	end
	for _, key in { "small_nudge", "big_nudge" } do
		table.insert(rows, ui.row {
			id = `camera-pref-{key}`,
			w_full = true,
			h = 28,
			gap = 8,
			items = "center",
			Kit.text(L, Prefs.LABELS[key], { size = 12, color = L.val, grow = 1, truncate = true }),
			ui.div {
				w = 72,
				Kit.num(L, {
					tip = Prefs.LABELS[key],
					get = function(): number
						return Prefs.get(key)
					end,
					set = function(n: number)
						local ok, err = pcall(Prefs.set, key, n)
						if not ok then
							ctx.toast("Nudge not changed", tostring(err), "danger")
						end
					end,
					min = Prefs.NUDGE_MIN,
					max = Prefs.NUDGE_MAX,
					step = 1,
					unit = "pt",
				}),
			},
		})
	end
	table.insert(rows, ui.div {
		w_full = true,
		pt = 4,
		Kit.button(L, {
			id = "camera-prefs-reset",
			label = "Reset canvas preferences",
			kind = "secondary",
			w_full = true,
			on_click = function()
				Prefs.reset()
			end,
		}),
	})
	return ui.div { id = "camera-prefs", w_full = true, Kit.section(L, "Canvas", nil, rows) }
end

return {
	id = "04-camera",
	-- Keys the canvas handles itself (tab/cam.luau), for the shortcuts sheet;
	-- Zoom to region, the pixel grid and pixel snapping come from `actions`.
	shortcuts = {
		{ section = "View", label = "Zoom in at pointer", keys = { "Z", "Click" } },
		{ section = "View", label = "Zoom out at pointer", keys = { "Z", "Alt", "Click" } },
		-- Ctrl held while a move is under way (the format's), not Ctrl at the press:
		-- that is lane 05's Deep box select (Ctrl+Drag).
		{ section = "Edit", label = "Skip snapping while moving", keys = { "Drag", "Hold Ctrl" } },
	},
	actions = function(ctx: any, add: (any) -> ())
		local need = need_camera(ctx)
		for _, z in { 0.5, 1, 2 } do
			add({
				section = "View",
				label = `Zoom to {math.floor(z * 100)}%`,
				icon = "search",
				why = need,
				run = function()
					local c = camera(ctx)
					if c then
						c.zoom_to(z)
					end
				end,
			})
		end
		add({
			section = "View",
			label = "Zoom to region",
			icon = "search",
			keys = { "Z", "Drag" },
			why = need,
			run = function()
				ctx.toast("Hold Z and drag over the board")
			end,
		})
		for _, key in Prefs.ORDER do
			local on = Prefs.peek(key)
			add({
				section = "View",
				label = SWITCH[key][if on then 1 else 2],
				icon = ICONS[key],
				keys = KEYS[key],
				run = function()
					Cam.toggle(key)
				end,
			})
		end
		add({
			section = "View",
			label = "Canvas settings",
			icon = "sliders",
			why = need,
			run = function()
				open_settings(ctx)
			end,
		})
		add({
			section = "View",
			label = "Reset canvas preferences",
			icon = "rotate",
			run = function()
				Prefs.reset()
				ctx.toast("Canvas preferences reset")
			end,
		})
	end,
	context_menu = function(ctx: any, ids: { string }, add: any, sep: any)
		if #ids > 0 then
			return
		end
		sep()
		add(Prefs.LABELS.pixel_grid, "Shift '", function()
			Cam.toggle("pixel_grid")
		end, { checked = Prefs.peek("pixel_grid") })
		add(Prefs.LABELS.snap_pixels, "Ctrl Shift '", function()
			Cam.toggle("snap_pixels")
		end, { checked = Prefs.peek("snap_pixels") })
		add(Prefs.LABELS.snap_objects, nil, function()
			Cam.toggle("snap_objects")
		end, { checked = Prefs.peek("snap_objects") })
		add("Canvas settings", nil, function()
			open_settings(ctx)
		end)
	end,
	-- With nothing selected, once Canvas settings opened the panel (not under
	-- the brief or the Flows).
	inspector = function(ctx: any, ids: { string }): any
		if #ids > 0 or not Cam.prefs_panel():get() then
			return nil
		end
		return prefs_section(ctx)
	end,
}
