--!nonstrict
-- Live browser entry points (lane 19): palette, right-click rows, Esc, and
-- the Browser section under Properties for a browser layer.
local ui = require("../pointer").ui
local Browser = require("../browser")
local Model = require("../../engine/browser_model")
local Live = require("../browser_live")
local Preview = require("../browser_preview")

local M = { id = "19-browser" }

local function one(ctx: any): any
	return Browser.selected_layer(ctx)
end

local function live_here(ctx: any): any
	local s = Live.current()
	return if s and s.did == ctx.source.did then s else nil
end

function M.actions(ctx: any, add: (any) -> ())
	add({ section = "View", label = "Open browser", icon = "link", run = function()
		if Browser.workspace_open() then
			Browser.close_workspace()
		else
			local wsd = (Browser.data().ws or {})[ctx.source.did]
			Browser.open_workspace(ctx, wsd and wsd.url ~= "" and wsd.url or nil, { device = wsd and wsd.device })
		end
	end })
	add({ section = "Insert", label = "Browser layer", icon = "frame", run = function()
		local s = Live.current()
		local url = if s and s.place == "sidebar" and not s.artifact then s.url else nil
		Browser.insert_layer(ctx, if url then Model.strip_sensitive(url) else "", if s then s.device.id else nil)
	end })
	add({ section = "View", label = "Go live", icon = "play", why = function()
		return if one(ctx) then nil else "Select one browser layer"
	end, run = function()
		Browser.go_live(ctx, one(ctx))
	end })
	add({ section = "View", label = "Freeze live page", icon = "eye", why = function()
		return if live_here(ctx) then nil else "No live page"
	end, run = Browser.freeze })
	add({ section = "View", label = "Capture browser preview", icon = "eye", why = function()
		if not Preview.available() then
			return "Previews need the page inspector"
		end
		return if live_here(ctx) then nil else "Go live first"
	end, run = function()
		Browser.capture_preview(nil)
	end })
	add({ section = "View", label = "Present browser", icon = "play", why = function()
		local s = live_here(ctx)
		return if #Browser.selected_layers(ctx) > 0 or (s and s.place ~= "present") then nil else "Select a browser layer"
	end, run = function()
		local s = live_here(ctx)
		if #Browser.selected_layers(ctx) == 0 and s and s.place == "sidebar" then
			Browser.present(ctx, "workspace")
		else
			Browser.present(ctx, nil)
		end
	end })
	-- Devices, also from the keyboard: the selected browser layer's, else the
	-- browser workspace's.
	for _, d in Model.DEVICES do
		add({ section = "View", label = "Browser device: " .. d.label, icon = "smartphone", why = function()
			if one(ctx) or Browser.workspace_open() then
				return nil
			end
			return "Select a browser layer or open the browser"
		end, run = function()
			local l = one(ctx)
			if l then
				Browser.set_layer_device(ctx, l.id, d.id)
			else
				Browser.set_workspace_device(ctx.source.did, d.id)
			end
		end })
	end
	add({ section = "Tools", label = "Open HTML artifact in browser…", icon = "code", run = function()
		Browser.open_artifact(ctx)
	end })
	add({ section = "Tools", label = "Browser project folder…", icon = "folder", run = function()
		Browser.choose_project(ctx)
	end })
	add({ section = "Tools", label = if Browser.data().private then "Use normal browser session" else "Use private browser session", icon = "lock", run = function()
		Browser.change(function(d)
			d.private = not d.private
		end)
		Browser.toast(if Browser.data().private then "Private browser session on" else "Private browser session off")
	end })
	add({ section = "Tools", label = "Clear browser history and site data", icon = "trash", run = function()
		Browser.clear_data(ctx)
	end })
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	if #ids ~= 1 then
		return
	end
	local l = Browser.layer(ctx.source.did, ids[1])
	if not l then
		return
	end
	local key = Browser.board_key(ctx.source.did, l.id)
	if Live.get(key) then
		add("Freeze live page", "Esc", function()
			Live.freeze(key)
		end)
	else
		add("Go live", nil, function()
			Browser.go_live(ctx, l)
		end, { disabled = (l.url or "") == "" })
	end
	add("Present browser", nil, function()
		Browser.present(ctx, nil)
	end, { disabled = (l.url or "") == "" })
	add("Open in browser", nil, function()
		local r = Browser.resolve(l.url or "", ctx.source.did)
		if r.ok then
			Browser.open_workspace(ctx, r.url, { device = l.deviceId })
		else
			Browser.toast(r.why)
		end
	end, { disabled = (l.url or "") == "" })
	add("Open in system browser", nil, function()
		local o = Model.origin(l.url)
		if o and o ~= "file://" then
			require("../../zeron")("design-lab").open_url(l.url)
		else
			Browser.toast("Only web addresses open in the system browser")
		end
	end, { disabled = Model.origin(l.url) == nil or Model.origin(l.url) == "file://" })
	sep()
end

function M.key(ctx: any, k: any): boolean
	if k.editing or k.key ~= "Escape" then
		return false
	end
	if Browser.presenting() then
		Browser.stop_presenting(ctx)
		return true
	end
	local s = live_here(ctx)
	if s and s.place == "board" then
		Browser.freeze()
		return true
	end
	return false
end

function M.inspector(ctx: any, ids: { string }): any
	if #ids ~= 1 then
		return nil
	end
	local l = Browser.layer(ctx.source.did, ids[1])
	if not l then
		return nil
	end
	local L, Kit = ctx.L, ctx.Kit
	local id = l.id
	local function cur(): any
		return Browser.layer(ctx.source.did, id) or l
	end
	local did = ctx.source.did
	local key = Browser.board_key(did, id)
	local function is_live(): boolean
		local _ = Live.follow()
		return Live.get(key) ~= nil
	end
	local function lab(): any
		return cur().lab or {}
	end
	local function set_lab(fields: any)
		Preview.set_lab(did, id, fields, function(ok: boolean, why: string?)
			if not ok then
				ctx.toast("Browser layer not changed", why, "danger")
			end
		end)
	end
	return Kit.section(L, "Browser", nil, {
		ui.column {
			id = "browser-inspector",
			w_full = true,
			gap = 6,
			ui.row {
				w_full = true,
				gap = 6,
				items = "center",
				ui.presence(function(): string
					return if is_live() then "live" else "frozen"
				end, function(which: string): any
					if which == "live" then
						return Kit.button(L, { id = "browser-layer-freeze", label = "Freeze", icon = "eye", kind = "secondary", grow = 1, on_click = function()
							Live.freeze(key)
						end })
					end
					return Kit.button(L, { id = "browser-layer-go-live", label = "Go live", icon = "play", kind = "primary", grow = 1, on_click = function()
						Browser.go_live(ctx, cur())
					end })
				end, { grow = 1, direction = "row" }),
				Kit.button(L, { id = "browser-layer-present", label = "Present", kind = "secondary", grow = 1, on_click = function()
					Browser.present(ctx, nil)
				end }),
				Kit.icon_btn(L, { id = "browser-open-workspace", icon = "external", label = "Open in browser", on_click = function()
					local r = Browser.resolve(cur().url or "", ctx.source.did)
					if r.ok then
						Browser.open_workspace(ctx, r.url, { device = cur().deviceId })
					else
						ctx.toast("Cannot open this layer", r.why, "danger")
					end
				end }),
			},
			Kit.field(L, {
				id = "browser-layer-url",
				icon = "link",
				tip = "Address",
				placeholder = "Search or enter address",
				value = function(): string?
					return cur().url or ""
				end,
				commit = function(text: string)
					if text == "" then
						Browser.edit_layer(ctx, id, { url = "" }, "Browser address")
						return
					end
					local r = Browser.resolve(text, ctx.source.did)
					if not r.ok then
						ctx.toast("Address not changed", r.why, "danger")
						return
					end
					Browser.edit_layer(ctx, id, { url = r.url }, "Browser address")
					local s = live_here(ctx)
					if s and s.node_id == id then
						Browser.navigate(s, r.url)
					end
				end,
			}),
			ui.row {
				w_full = true,
				gap = 6,
				items = "center",
				Browser.device_menu(L, function(): string
					return cur().deviceId or "responsive"
				end, function(dev: string)
					Browser.set_layer_device(ctx, id, dev)
				end, { id = "browser-layer-device", size = 24 }),
				ui.text {
					function(): string
						local d = Model.device(cur().deviceId)
						return if d.w then `{d.label}  {d.w} × {d.h}` else d.label
					end,
					text_size = 12,
					color = L.fg,
					font = ctx.Look.UI,
					truncate = true,
					grow = 1,
					min_w = 0,
				},
				ui.div {
					w = 76,
					shrink = 0,
					Kit.num(L, {
						id = "browser-layer-zoom",
						label = "Z",
						tip = "Page zoom",
						unit = "%",
						get = function(): number?
							return math.floor((cur().zoom or 1) * 100 + 0.5)
						end,
						set = function(n: number)
							Browser.edit_layer(ctx, id, { zoom = Model.clamp_zoom(cur().deviceId, n / 100) }, "Browser zoom")
						end,
						min = 10,
						max = 150,
						step = 5,
					}),
				},
			},
			ui.row {
				w_full = true,
				gap = 6,
				items = "center",
				ui.div {
					grow = 1,
					min_w = 0,
					Kit.button(L, { id = "browser-layer-capture", label = "Capture preview", icon = "eye", kind = "secondary", grow = 1, on_click = function()
						if not is_live() then
							ctx.toast("Go live first", "A preview is taken from the live page", "danger")
							return
						end
						Browser.capture_preview(key)
					end }),
				},
				ui.show(function(): boolean
					return lab().preview ~= nil
				end, Kit.icon_btn(L, { id = "browser-layer-drop-preview", icon = "trash", label = "Remove kept preview", on_click = function()
					Preview.drop_kept(did, id, function(ok: boolean, why: string?)
						if not ok then
							ctx.toast("Preview not removed", why, "danger")
						end
					end)
				end })),
			},
			Kit.check(L, { id = "browser-layer-keep-preview", label = "Keep preview in file", get = function(): boolean?
				return lab().keepPreview == true
			end, set = function(on: boolean)
				set_lab({ keepPreview = on })
			end }),
			Kit.check(L, { id = "browser-layer-play-live", label = "Live in Play", get = function(): boolean?
				return lab().playLive == true
			end, set = function(on: boolean)
				set_lab({ playLive = on })
			end }),
		},
	})
end

return M
