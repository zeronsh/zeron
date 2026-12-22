--!nonstrict
-- Live browser in Design Lab (Pen parity 122-127, 137, 155).
--
-- Three surfaces share one page controller per preview, so a page keeps its
-- state as it moves between them:
--   * the board: the selected browser layer goes live in place (explicit
--     "Go live"), drawn at its CSS viewport and scaled with the camera so
--     canvas zoom never changes the page's breakpoints;
--   * the browser workspace: a floating island beside the design (the
--     palette's "Open browser"), for any address, project file, agent
--     preview or HTML artifact;
--   * presentation: browser layers at actual size or filling the window,
--     side by side, with device changes; leaving returns to the camera it
--     started from.
--   * Play: browser layers stay static (stand-in or kept preview); one the
--     person allowed goes live on a click, closed to agents.
-- A few pages run at once, independent (tab/browser_live.luau): only the
-- focused one takes input; the others draw under a shield, frozen ones show
-- their stand-in or a preview the person took (tab/browser_preview.luau). Pages use the plugin's own web profile (never the app's),
-- or an ephemeral one for private sessions and artifacts. Navigation off the
-- opened origin stops and asks. Nothing loads until the person asks for it.
local ui = require("./pointer").ui
local zeron = require("../zeron")("design-lab")
local Model = require("../engine/browser_model")
local Live = require("./browser_live")
local Preview = require("./browser_preview")
local Kit = require("./kit")
local Look = require("./look")

local M = {}
M.Live = Live
M.Model = Model

-- Agent consent follows browser_live's policy (tab/browser_agents.luau).
require("./browser_agents")

local CLEAR = "#00000000"
local CHIP_H = 32
local WS_W, WS_WIDE = 440, 860

------------------------------------------------------------------------------
-- Icons this module needs beyond the panel set (24-box strokes, Lucide).
local ICONS = {
	globe = '<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20"/>',
	back = '<path d="m12 19-7-7 7-7M19 12H5"/>',
	forward = '<path d="M5 12h14M12 5l7 7-7 7"/>',
	stop = '<path d="M18 6 6 18M6 6l12 12"/>',
	monitor = '<rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/>',
	tablet = '<rect x="4" y="2" width="16" height="20" rx="2"/><path d="M12 18h.01"/>',
	laptop = '<path d="M20 16V7a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9m16 0H4m16 0 1.28 2.55a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45L4 16"/>',
	present = '<path d="M2 3h20M21 3v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V3M7 21l5-5 5 5"/>',
	expand = '<path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/>',
	shrink = '<path d="m14 10 7-7M20 10h-6V4M3 21l7-7M4 14h6v6"/>',
	live = '<circle cx="12" cy="12" r="3"/><path d="M16.24 7.76a6 6 0 0 1 0 8.49M7.76 16.24a6 6 0 0 1 0-8.49M19.07 4.93a10 10 0 0 1 0 14.14M4.93 19.07a10 10 0 0 1 0-14.14"/>',
	camera = '<path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z"/><circle cx="12" cy="13" r="3"/>',
	pause = '<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>',
	pin = '<path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
	shield = '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>',
}

local function icon(name: string, size: number?): any
	local body = ICONS[name]
	if not body then
		return Kit.icon(name, size or 14)
	end
	local s = size or 14
	return ui.svg {
		code = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{body}</svg>`,
		w = s,
		h = s,
		tint = "currentColor",
		label = "",
	}
end
M.icon = icon

local function device_icon(id: string?): string
	local d = Model.device(id)
	if d.id == "phone" then
		return "smartphone"
	elseif d.id == "tablet" or d.id == "tablet-landscape" then
		return "tablet"
	elseif d.id == "laptop" then
		return "laptop"
	end
	return "monitor"
end

local function btn(L: any, o: any): any
	local s = o.size or 28
	return ui.button {
		id = o.id,
		label = o.label,
		tooltip = Kit.tip(L, o.label),
		tooltip_placement = { side = "bottom", align = "center", offset = 6 },
		w = s,
		h = s,
		p = 0,
		rounded = 7,
		border = 0,
		shrink = 0,
		items = "center",
		justify = "center",
		focus = { outline = 0 },
		color = o.color or function(): string
			local on = o.on
			if type(on) == "function" then
				on = on()
			end
			return if on then L.accent elseif o.disabled and o.disabled() then L.faint or L.muted else L.fg_strong or L.fg
		end,
		bg = function(): string
			local on = o.on
			if type(on) == "function" then
				on = on()
			end
			return if on then L.accent_soft or L.tab_on else CLEAR
		end,
		opacity = function(): number
			return if o.disabled and o.disabled() then 0.4 else 1
		end,
		hover = { bg = L.hover },
		on_click = function()
			if o.disabled and o.disabled() then
				return
			end
			o.on_click()
		end,
		icon(o.icon, o.icon_size or 15),
	}
end

------------------------------------------------------------------------------
-- Named state lives in one module in ZGX: made here once, shared.
local states = {}
local function st(name: string, default: any): any
	local s = states[name]
	if not s then
		s = ui.state("design-lab.browser." .. name, default)
		states[name] = s
	end
	return s
end

local function toast(text: string)
	pcall(zeron.toast, "Design Lab: " .. text)
end
M.toast = toast

------------------------------------------------------------------------------
-- What survives a restart: visits and page state per preview (scroll and
-- zoom, never form contents, credentials stripped from addresses), allowed
-- origins, recent addresses, the workspace's last page, the private-session
-- and artifact-network switches. Kept with the plugin, out of Designs.
local store: any = nil
local mem: any = nil
local function kept(): any
	if store == nil then
		local ok, s = pcall(zeron.store, "browser", {})
		store = if ok then s else false
	end
	return store or nil
end

-- A writable copy all the way down: what the store gives back is frozen.
local function thaw(v: any, depth: number?): any
	if type(v) ~= "table" then
		return v
	end
	local d = depth or 0
	local out = {}
	if d > 12 then
		return out
	end
	for k, x in v do
		out[k] = thaw(x, d + 1)
	end
	return out
end
M._thaw = thaw

function M.data(): any
	if mem then
		return mem
	end
	local s = kept()
	local v = if s then s:peek() else nil
	mem = if type(v) == "table" then thaw(v) else {}
	return mem
end

local save_due = false
local function flush()
	save_due = false
	local s = kept()
	if s then
		pcall(s.set, s, M.data())
	end
end

function M.change(fn: (any) -> ())
	local d = M.data()
	fn(d)
	st("rev", 0):set(st("rev", 0):peek() + 1)
	if not save_due then
		save_due = true
		pcall(ui.after, 400, flush)
	end
end

function M.visits(key: string): { any }
	local v = M.data().visits
	return if type(v) == "table" and type(v[key]) == "table" then v[key] else {}
end

function M.recent(): { any }
	local r = M.data().recent
	return if type(r) == "table" then r else {}
end

local function record_visit(key: string, url: string, title: string?)
	if Model.origin(url) == nil then
		return
	end
	M.change(function(d)
		d.visits = d.visits or {}
		d.visits[key] = Model.visit(d.visits[key], url, title, os.time())
		-- (at most 64 previews keep their visits)
		local keys = {}
		for k in d.visits do
			table.insert(keys, k)
		end
		if #keys > Model.MAX_STATES then
			table.sort(keys, function(a, b)
				return ((d.visits[a][1] or {}).at or 0) > ((d.visits[b][1] or {}).at or 0)
			end)
			for i = Model.MAX_STATES + 1, #keys do
				d.visits[keys[i]] = nil
			end
		end
		d.recent = Model.visit(d.recent, url, title, os.time(), Model.MAX_RECENT)
	end)
end

local function save_page_state(key: string, url: string?, scroll: any, zoom: number?)
	local ps = Model.page_state(url, scroll, zoom, os.time())
	if not ps then
		return
	end
	M.change(function(d)
		d.states = d.states or {}
		d.states[key] = ps
		d.states = Model.prune_states(d.states)
	end)
end

local function allowed_origins(key: string): { string }
	local s = M.data().scopes
	return if type(s) == "table" and type(s[key]) == "table" then s[key] else {}
end

local function remember_allowed(key: string, url: string)
	local o = Model.origin(url)
	if not o then
		return
	end
	M.change(function(d)
		d.scopes = d.scopes or {}
		local list = table.clone(d.scopes[key] or {})
		if not table.find(list, o) then
			table.insert(list, o)
			while #list > 16 do
				table.remove(list, 1)
			end
		end
		d.scopes[key] = list
	end)
end

function M.private(): boolean
	local _ = st("rev", 0):get()
	return M.data().private == true
end

function M.artifact_network(): boolean
	local _ = st("rev", 0):get()
	return M.data().artifact_network == true
end

------------------------------------------------------------------------------
-- Browser layers of each open Design, from the service (browser_layers), kept
-- fresh by its "changed" events.
local layers: { [string]: any } = {}
local watching: { [string]: any } = {}

local function service(): any
	return zeron.service()
end

function M.refresh(did: string)
	if type(did) ~= "string" then
		return
	end
	service():call("browser_layers", { did = did }):after(function(r: any)
		if type(r) ~= "table" or type(r.layers) ~= "table" then
			return
		end
		local by = {}
		for _, l in r.layers do
			by[l.id] = l
		end
		layers[did] = { by = by, list = r.layers }
		st("layers", 0):set(st("layers", 0):peek() + 1)
		-- a live layer that went away (deleted, undone) is frozen
		for _, s in Live.list(function(x: any): boolean
			return x.did == did and x.node_id ~= nil and x.place ~= "sidebar"
		end) do
			if not by[s.node_id] then
				Live.freeze(s.key)
			end
		end
	end, function(_why: any) end)
end

function M.watch(did: string): () -> ()
	local w = watching[did]
	if w then
		w.n += 1
	else
		w = { n = 1 }
		w.off = service():on("changed", function(e: any)
			if type(e) == "table" and e.did == did then
				M.refresh(did)
			end
		end)
		watching[did] = w
		M.refresh(did)
	end
	return function()
		w.n -= 1
		if w.n <= 0 then
			pcall(w.off)
			watching[did] = nil
		end
	end
end

-- The browser layer `id` of `did` (reactive), or nil.
function M.layer(did: string, id: string?): any
	local _ = st("layers", 0):get()
	local l = layers[did]
	return if l and id then l.by[id] else nil
end

function M.selected_layer(ctx: any): any
	local ids = ctx.selection()
	if #ids ~= 1 then
		return nil
	end
	return M.layer(ctx.source.did, ids[1])
end

function M.selected_layers(ctx: any): { any }
	local out = {}
	for _, id in ctx.selection() do
		local l = M.layer(ctx.source.did, id)
		if l then
			table.insert(out, l)
		end
	end
	return out
end

-- An undoable change of a browser layer: node from the service, props from
-- the model (url, deviceId, zoom, scroll), one edit.
function M.edit_layer(ctx: any, id: string, changes: any, label: string)
	ctx.source.node(id, function(info: any)
		local node = info and info.node
		if type(node) ~= "table" then
			toast("That layer is gone")
			return
		end
		node = table.clone(node)
		node.id = id
		local props = Model.change(node, changes)
		if props then
			ctx.edit({ { op = "update", id = id, props = props } }, label)
		end
	end)
end

------------------------------------------------------------------------------
-- Pages

local function wid_of(key: string, d: any, private: boolean): string
	local id = string.gsub("dlb-" .. key .. "-" .. (d.platform or "desktop") .. (if private then "-p" else ""), "[^%w_%-]", "_")
	return string.sub(id, 1, 120)
end

local prompt = function(): any
	return st("prompt", nil :: any)
end

local function ask(kind: string, key: string, url: string)
	prompt():set({ kind = kind, key = key, url = url })
end

-- Opens a live session. o = { key, did, node_id?, place, url?, html?, device?,
-- zoom?, artifact?, title? }. The previous live page freezes.
function M.open(o: any): any
	local dev = Model.device(o.device)
	local private = o.artifact == true or M.data().private == true
	local wid = wid_of(o.key, dev, private)
	local prev = Live.get(o.key)
	if prev and prev.wid == wid then
		-- the same preview moving (board <-> presentation <-> Play), focused
		Live.focus(o.key)
		Live.update(o.key, { place = o.place, zoom = o.zoom or prev.zoom })
		if o.url and o.url ~= prev.url and not o.keep_page then
			prev.typed = true
			prev.scope = Model.scope_for(o.url, allowed_origins(o.key))
			prev.web:load(o.url)
			Live.update(o.key, { url = o.url })
		end
		return prev
	end
	local ok, web = pcall(ui.web, wid, {
		profile = if private then Model.PRIVATE_PROFILE else Model.PROFILE,
		user_agent = Model.user_agent(dev),
		messages = true,
		new_windows = true,
		inspectable = false,
	})
	if not ok or not web then
		toast("The browser could not start here: " .. tostring(web))
		return nil
	end
	local s: any = {
		key = o.key,
		did = o.did,
		node_id = o.node_id,
		place = o.place,
		web = web,
		wid = wid,
		url = o.url or "about:blank",
		title = o.title or "",
		device = dev,
		zoom = Model.clamp_zoom(dev.id, o.zoom or 1),
		artifact = o.artifact == true,
		private = private,
		typed = true,
		scope = if o.artifact then {} else Model.scope_for(o.url, allowed_origins(o.key)),
	}
	local state = M.data().states
	s.restore = if not o.artifact and type(state) == "table" then Model.restore_for(state[o.key], o.url) else nil
	s.on_freeze = function(was: any)
		if not was.artifact then
			local url = was.url
			pcall(function()
				url = if type(was.web.url) == "string" and was.web.url ~= "" then was.web.url else url
			end)
			save_page_state(was.key, url, was.scroll, was.zoom)
			if was.place == "sidebar" and was.did and Model.origin(url) then
				-- the workspace reopens where it was left (credentials stripped)
				M.change(function(d)
					d.ws = d.ws or {}
					local w = table.clone(d.ws[was.did] or {})
					w.url = Model.strip_sensitive(url)
					d.ws[was.did] = w
				end)
			end
		end
		local p = prompt():peek()
		if p and p.key == was.key then
			prompt():set(nil)
		end
		pcall(function()
			was.web:close()
		end)
	end
	Live.activate(s)
	if o.html then
		web:html(o.html, "about:blank")
	elseif s.url ~= "about:blank" then
		web:load(s.url)
	end
	return s
end

-- The page node of a live session, laid out at `size()` = { w, h, scale }
-- (its CSS viewport in points, drawn scaled). Handlers enforce the scope.
function M.page(s: any, size: () -> any, extra: any?): any
	local web = s.web
	local function on_nav(e: any)
		if type(e) ~= "table" or type(e.url) ~= "string" then
			return
		end
		local kind = e.kind
		if kind == "started" or kind == "committed" or kind == "changed" then
			local verdict = Model.navigation(s.scope, e.url)
			if verdict ~= "allow" then
				if s.typed and kind == "started" and verdict == "ask" then
					-- a redirect while opening what the person asked for
					s.scope = Model.allow(s.scope, e.url)
				else
					pcall(web.stop, web)
					if kind ~= "started" then
						pcall(web.back, web)
					end
					if verdict == "ask" then
						ask("navigate", s.key, e.url)
					else
						toast("Blocked a page address that cannot open here")
					end
					return
				end
			end
		end
		if kind == "committed" then
			s.typed = false
			s.error = nil
			Live.update(s.key, { url = e.url, error = false })
		elseif kind == "changed" then
			Live.update(s.key, { url = e.url })
		elseif kind == "failed" then
			s.typed = false
		end
	end
	local node: any = {
		web = web,
		absolute = true,
		left = 0,
		top = 0,
		origin = { 0, 0 },
		w = function(): number
			return size().w
		end,
		h = function(): number
			return size().h
		end,
		scale = function(): number
			return size().scale or 1
		end,
		on_navigate = on_nav,
		on_load = function(url: string)
			Live.update(s.key, { url = url })
			if not s.artifact then
				record_visit(s.key, url, s.title)
				pcall(web.run, web, Model.scroll_script())
				if s.restore and Model.restore_for(s.restore, url) then
					pcall(web.run, web, Model.restore_script(s.restore))
				end
				s.restore = nil
			end
		end,
		on_title = function(title: string)
			s.title = title
			Live.update(s.key, { title = title })
			if not s.artifact and s.url then
				record_visit(s.key, s.url, title)
			end
		end,
		on_message = function(value: any, origin: string, main: boolean)
			if type(value) == "table" and value.kind == "design-lab.browser" and value.t == "scroll" and main and Model.in_scope(s.scope, origin) then
				s.scroll = { x = tonumber(value.x) or 0, y = tonumber(value.y) or 0 }
			end
			Live.deliver(s.key, value, origin, main)
		end,
		on_error = function(url: string, err: string)
			s.error = if url == "" then "The page stopped responding. Reload to try again." else tostring(err)
			Live.update(s.key, { error = s.error })
		end,
		on_new_window = function(url: string)
			ask("popup", s.key, url)
		end,
		on_download = function(d: any)
			-- the person decides where a download goes, or nothing is saved
			local ok = pcall(function()
				d:ask({ on_finish = function(done: boolean, err: any)
					if done then
						toast("Saved " .. tostring(d.name or "download"))
					elseif err then
						toast("Download failed: " .. tostring(err))
					end
				end })
			end)
			if not ok then
				pcall(d.cancel, d)
			end
		end,
	}
	for k, v in extra or {} do
		node[k] = v
	end
	return ui.webview(node)
end

------------------------------------------------------------------------------
-- Prompts (scope and pop-ups), in whichever surface holds the page.

local function resolve(input: string, did: string?): any
	local roots = M.data().roots
	return Model.resolve(input, { root = if type(roots) == "table" and did then roots[did] else nil })
end
M.resolve = resolve

function M.prompt_bar(ctx: any, L: any, key_of: () -> string?): any
	return ui.show(function(): boolean
		local p = prompt():get()
		return p ~= nil and p.key == key_of()
	end, ui.column {
		id = "browser-prompt",
		w_full = true,
		px = 10,
		py = 8,
		gap = 6,
		bg = L.card,
		border_sides = { 0, 0, 1, 0 },
		border_color = L.line,
		ui.row {
		w_full = true,
		gap = 6,
		items = "center",
		ui.div { color = L.accent, shrink = 0, icon("shield", 14) },
		ui.text {
			function(): string
				local p = prompt():get()
				if not p then
					return ""
				end
				return (if p.kind == "popup" then "Pop-up " else "Leave for ") .. Model.host_of(p.url)
			end,
			text_size = 12,
			weight = 500,
			color = L.fg,
			font = Look.UI,
			truncate = true,
			min_w = 0,
			grow = 1,
		},
		},
		ui.presence(function(): string
			local p = prompt():get()
			return if p then p.kind .. "|" .. p.url else "none"
		end, function(which: string): any
			local p = prompt():peek()
			if which == "none" or not p then
				return ui.div {}
			end
			local s = Live.get(p.key)
			local row: any = { w_full = true, gap = 4, items = "center", flex_wrap = true }
			local function choice(label: string, kind: string?, run: () -> ())
				table.insert(row, ui.div {
					shrink = 0,
					Kit.button(L, { label = label, kind = kind or "secondary", h = 26, on_click = function()
						prompt():set(nil)
						run()
					end }),
				})
			end
			if p.kind == "navigate" then
				choice("Allow site", "primary", function()
					if s and Live.get(p.key) == s then
						Live.allow(p.url, p.key)
						remember_allowed(p.key, p.url)
						s.web:load(p.url)
					end
				end)
				choice("System browser", nil, function()
					zeron.open_url(p.url)
				end)
				choice("Stay", nil, function() end)
			else
				for _, c in Model.popup_choices(p.url, ctx ~= nil and ctx.source ~= nil) do
					choice(c.label, if c.id == "popup" then "primary" else nil, function()
						M.popup(ctx, c.id, p.url, s)
					end)
				end
			end
			return ui.row(row)
		end, { w_full = true }),
	})
end

-- A pop-up's choice: "popup" opens it in the browser workspace, "here"
-- navigates the page, "canvas" makes a browser layer beside, "external" the
-- system browser.
function M.popup(ctx: any, choice: string, url: string, s: any)
	if choice == "here" then
		if s then
			s.scope = Model.allow(s.scope, url)
			s.typed = true
			s.web:load(url)
		end
	elseif choice == "popup" then
		if ctx then
			M.open_workspace(ctx, url)
		end
	elseif choice == "canvas" then
		if ctx then
			M.insert_layer(ctx, url, if s then s.device.id else nil, s and s.node_id)
		end
	elseif choice == "external" then
		zeron.open_url(url)
	end
end

------------------------------------------------------------------------------
-- Board

function M.board_key(did: string, id: string): string
	return did .. ":" .. id
end

-- Makes a browser layer at the board's centre (or beside `beside`).
function M.insert_layer(ctx: any, url: string?, device: string?, beside: string?)
	local node = Model.layer(url, device, 1)
	local api = ctx.api()
	local x, y = 0, 0
	if api and api.view and api.index then
		local v = api.view:peek()
		local ix = api.index:peek()
		local b = beside and ix and ix.by[beside] and ix.by[beside].bounds
		if b then
			x, y = b[1] + b[3] + 80, b[2]
		elseif v then
			x = (-v.x + 480) / v.zoom
			y = (-v.y + 160) / v.zoom
		end
	end
	ctx.source.edit({ { op = "insert", node = node, at = { x = math.floor(x), y = math.floor(y) } } }, "Browser layer", {
		done = function(ok: boolean, res: any)
			if ok and type(res) == "table" and res.ids and res.ids[1] and api and api.select then
				pcall(api.select, { res.ids[1] })
			end
		end,
	})
end

-- Explicit activation of a browser layer on the board (122, 126: frames it
-- when it is mostly out of view).
function M.go_live(ctx: any, layer: any)
	if not layer then
		toast("Select a browser layer first")
		return
	end
	if layer.url == nil or layer.url == "" then
		toast("Give the layer an address first")
		return
	end
	local r = resolve(layer.url, ctx.source.did)
	if not r.ok then
		toast(r.why)
		return
	end
	local api = ctx.api()
	if api and api.view and api.index and api.zoom_to_node then
		local v = api.view:peek()
		local n = api.index:peek().by[layer.id]
		local f = n and Model.board_frame(n.bounds, v, layer.deviceId, layer.zoom)
		if f and Model.offscreen(f, st("size", { w = 1200, h = 800 }):peek()) then
			api.zoom_to_node(layer.id)
		end
	end
	M.open({
		key = M.board_key(ctx.source.did, layer.id),
		did = ctx.source.did,
		node_id = layer.id,
		place = "board",
		url = r.url,
		device = layer.deviceId,
		zoom = layer.zoom,
	})
end

function M.freeze()
	local s = Live.current()
	if s then
		Live.freeze(s.key)
	end
end

local function current_url(s: any): string
	local ok, u = pcall(function()
		return s.web.url
	end)
	return if ok and type(u) == "string" and u ~= "" then u else (s.url or "")
end

local function nav_row(L: any, s: any, o: any?): { any }
	local web = s.web
	local oo = o or {}
	return {
		btn(L, { label = "Back", icon = "back", size = oo.size, disabled = function()
			local ok, b = pcall(function()
				return web.can_go_back
			end)
			return not (ok and b)
		end, on_click = function()
			web:back()
		end }),
		btn(L, { label = "Forward", icon = "forward", size = oo.size, disabled = function()
			local ok, b = pcall(function()
				return web.can_go_forward
			end)
			return not (ok and b)
		end, on_click = function()
			web:forward()
		end }),
		ui.presence(function(): string
			local ok, l = pcall(function()
				return web.loading
			end)
			return if ok and l then "loading" else "idle"
		end, function(which: string): any
			if which == "loading" then
				return btn(L, { label = "Stop", icon = "stop", size = oo.size, on_click = function()
					web:stop()
				end })
			end
			return btn(L, { label = "Reload", icon = "refresh", size = oo.size, on_click = function()
				web:reload()
			end })
		end, { direction = "row" }),
	}
end

-- The address field: Enter opens what `resolve` makes of it.
local function address(L: any, s_of: () -> any, on_open: (url: string, r: any) -> (), o: any?): any
	local oo = o or {}
	local draft = ui.use_state(nil :: string?)
	local function commit(t: string)
		draft:set(nil)
		t = string.gsub(string.gsub(t, "^%s+", ""), "%s+$", "")
		local cur = s_of()
		if cur and t == current_url(cur) then
			return
		end
		if t == "" or t == "Artifact preview" then
			return
		end
		local r = resolve(t, oo.did and oo.did())
		if not r.ok then
			toast(r.why)
			return
		end
		on_open(r.url, r)
	end
	return ui.input {
		id = oo.id,
		label = "Address",
		placeholder = "Search or enter address",
		select_on_focus = true,
		inputmode = "url",
		value = function(): string
			local d = draft:get()
			if d ~= nil then
				return d
			end
			local _ = Live.follow()
			local s = s_of()
			if not s then
				return oo.empty or ""
			end
			if s.artifact then
				return "Artifact preview"
			end
			local u = current_url(s)
			return if u == "about:blank" then "" else u
		end,
		on_change = function(t: string)
			draft:set(t)
		end,
		on_key = function(k: any): boolean?
			if k.key == "Enter" or k.key == "Return" then
				local d = draft:get()
				if d ~= nil then
					commit(d)
				end
				return true
			end
			if k.key == "Escape" and draft:get() ~= nil then
				draft:set(nil)
				return true
			end
			return false
		end,
		on_commit = function(t: string)
			-- Enter normally arrives through on_key; this catches the rest once.
			if draft:get() ~= nil then
				commit(t)
			end
		end,
		h = oo.h or 28,
		px = 10,
		py = 0,
		grow = 1,
		shrink = 1,
		min_w = 60,
		text_size = 12,
		font = Look.UI,
		bg = L.field,
		color = L.fg,
		rounded = 8,
		border = 0,
	}
end

function M.navigate(s: any, url: string)
	if not s then
		return
	end
	Live.focus(s.key)
	s.typed = true
	if not Model.in_scope(s.scope, url) then
		s.scope = Model.scope_for(url, allowed_origins(s.key))
		Live.update(s.key, { scope = s.scope })
	end
	s.web:load(url)
	Live.update(s.key, { url = url })
end

-- Over a page without the focus: a click gives it the focus, so input only
-- ever reaches the page the person is using (the others keep running).
local function shield(L: any, key: string): any
	return ui.show(function(): boolean
		local cur = Live.follow()
		return cur == nil or cur.key ~= key
	end, ui.button {
		id = "browser-shield-" .. string.gsub(key, "[^%w]", "_"),
		label = "Use this page",
		absolute = true,
		left = 0,
		top = 0,
		right = 0,
		bottom = 0,
		p = 0,
		border = 0,
		rounded = 0,
		bg = L.hover,
		items = "center",
		justify = "center",
		focus = { outline = 0 },
		on_click = function()
			Live.focus(key)
		end,
		ui.div {
			px = 10,
			py = 5,
			rounded = 8,
			bg = L.card,
			border = 1,
			border_color = L.rim,
			shadow = L.island_shadow,
			ui.text { "Use this page", text_size = 12, weight = 500, color = L.fg, font = Look.UI },
		},
	})
end
M.shield = shield

-- Explicit preview of session `key`'s page: kept in memory, and saved into
-- the Design only when its layer has Keep preview on.
function M.capture_preview(key: string?)
	local s = if key then Live.get(key) else Live.current()
	if not s then
		toast("Go live first: a preview is taken from the live page")
		return
	end
	local k = s.key
	Preview.capture(k, function(p: any, why: string?)
		if not p then
			toast("Preview not taken. " .. tostring(why))
			return
		end
		local l = s.node_id and M.layer(s.did, s.node_id)
		if l and l.lab and l.lab.keepPreview then
			Preview.keep(k, s.did, s.node_id, function(ok: boolean, why2: string?)
				toast(if ok then "Preview saved in the Design" else "Preview kept until restart. " .. tostring(why2))
			end)
		else
			toast("Preview taken (until restart; Keep preview in file saves it)")
		end
	end)
end

-- Board slots: each running board session of a Design keeps its slot, so a
-- page never mounts again when the focus or the others change.
local board_slots: { [string]: { [number]: string } } = {}
local function slot_keys(did: string): { [number]: string }
	local slots = board_slots[did]
	if not slots then
		slots = {}
		board_slots[did] = slots
	end
	local running = {}
	for _, s in Live.list(function(x: any): boolean
		return x.did == did and x.place == "board"
	end) do
		running[s.key] = true
	end
	local have = {}
	for i = 1, Live.MAX do
		local k = slots[i]
		if k and not running[k] then
			slots[i] = nil
		elseif k then
			have[k] = true
		end
	end
	for k in running do
		if not have[k] then
			for i = 1, Live.MAX do
				if slots[i] == nil then
					slots[i] = k
					break
				end
			end
		end
	end
	return slots
end
M._slot_keys = slot_keys

-- The live layers over the board (each with its chip above it), the chip of
-- a selected frozen layer, and memory previews over frozen layers.
function M.BoardLayer(ctx: any): any
	local L = ctx.L
	local did = ctx.source.did
	local function frame_of(nid: string?, s: any?): any?
		local api = ctx.api()
		if not nid or not api or not api.view or not api.index then
			return nil
		end
		local n = api.index:get().by[nid]
		if not n then
			return nil
		end
		local l = M.layer(did, nid)
		local dev = if l and l.deviceId then l.deviceId elseif s then s.device.id else nil
		return Model.board_frame(n.bounds, api.view:get(), dev, if l and l.zoom then l.zoom elseif s then s.zoom else 1)
	end
	local function keeper(get: () -> any?): () -> any
		local last = { x = -10000, y = -10000, w = 1, h = 1, vw = 1, vh = 1, scale = 1 }
		return function(): any
			local r = get()
			if r then
				last = r
			end
			return last
		end
	end

	local function live_slot(i: number): any
		local function s_of(): any
			local _ = Live.follow()
			local k = slot_keys(did)[i]
			return if k then Live.get(k) else nil
		end
		local f = keeper(function(): any?
			local s = s_of()
			return s and frame_of(s.node_id, s)
		end)
		return ui.show(function(): boolean
			local s = s_of()
			return s ~= nil and frame_of(s.node_id, s) ~= nil
		end, ui.presence(function(): string
			local s = s_of()
			return if s then s.key .. "|" .. s.wid else "none"
		end, function(which: string): any
			local s = s_of()
			if which == "none" or not s then
				return ui.div {}
			end
			local key = s.key
			local function focused(): boolean
				local cur = Live.follow()
				return cur ~= nil and cur.key == key
			end
			local chip: any = {
				id = "browser-live-chip-" .. i,
				absolute = true,
				left = 0,
				top = 0,
				h = CHIP_H - 4,
				w = function(): number
					return math.max(f().w, 340)
				end,
				px = 4,
				gap = 2,
				items = "center",
				rounded = 8,
				bg = L.card,
				border = 1,
				border_color = L.rim,
				shadow = L.island_shadow,
				ui.div { w = 8, h = 8, rounded = 4, ml = 4, mr = 4, shrink = 0, bg = function(): string
					return if focused() then L.accent else L.muted
				end },
			}
			for _, n in nav_row(L, s, { size = 24 }) do
				table.insert(chip, n)
			end
			table.insert(chip, ui.text {
				function(): string
					local _ = Live.follow()
					local cur = Live.get(key)
					if not cur then
						return ""
					end
					if cur.error then
						return cur.error
					end
					return if cur.title and cur.title ~= "" then cur.title else Model.host_of(current_url(cur))
				end,
				text_size = 12,
				color = L.fg,
				font = Look.UI,
				truncate = true,
				min_w = 0,
				grow = 1,
				px = 4,
			})
			table.insert(chip, btn(L, { label = "Keep this page as the layer address", icon = "pin", size = 24, on_click = function()
				local cur = Live.get(key)
				if cur and cur.node_id then
					M.edit_layer(ctx, cur.node_id, { url = Model.strip_sensitive(current_url(cur)) }, "Browser address")
				end
			end }))
			table.insert(chip, btn(L, { label = "Capture preview", icon = "camera", size = 24, disabled = function(): boolean
				return not Preview.available()
			end, on_click = function()
				M.capture_preview(key)
			end }))
			table.insert(chip, btn(L, { label = "Present", icon = "present", size = 24, on_click = function()
				Live.focus(key)
				M.present(ctx, nil)
			end }))
			table.insert(chip, btn(L, { label = "Freeze live page  Esc", icon = "pause", size = 24, on_click = function()
				Live.freeze(key)
			end }))
			return ui.column {
				id = "browser-live-" .. i,
				w_full = true,
				h_full = true,
				ui.row(chip),
				ui.div {
					absolute = true,
					left = 0,
					top = CHIP_H,
					w = function(): number
						return f().w
					end,
					h = function(): number
						return f().h
					end,
					overflow = "hidden",
					rounded = 2,
					border = 2,
					border_color = function(): string
						return if focused() then L.accent else L.rim
					end,
					bg = L.card,
					M.page(s, function(): any
						local r = f()
						return { w = r.vw, h = r.vh, scale = r.scale }
					end),
					shield(L, key),
				},
				ui.div {
					absolute = true,
					left = 0,
					top = CHIP_H,
					w = function(): number
						return f().w
					end,
					h = 0,
					M.prompt_bar(ctx, L, function(): string?
						return key
					end),
				},
			}
		end, {
			absolute = true,
			left = function(): number
				return f().x
			end,
			top = function(): number
				return f().y - CHIP_H
			end,
			w = function(): number
				return math.max(f().w, 340)
			end,
			h = function(): number
				return f().h + CHIP_H
			end,
		}))
	end

	-- One selected browser layer that isn't live gets a small chip above its
	-- top right corner (Go live, Present), so it starts from the board
	-- without scrolling Properties.
	local IDLE_W = 132
	local function idle_id(): string?
		local ids = ctx.source.selection:get() or {}
		if #ids ~= 1 or M.presenting() then
			return nil
		end
		local _ = Live.follow()
		if not M.layer(did, ids[1]) or Live.get(M.board_key(did, ids[1])) then
			return nil
		end
		return ids[1]
	end
	local fi = keeper(function(): any?
		return frame_of(idle_id(), nil)
	end)
	local idle = ui.show(function(): boolean
		return frame_of(idle_id(), nil) ~= nil
	end, ui.presence(function(): string
		local id = idle_id()
		return if id then "idle|" .. id else "none"
	end, function(which: string): any
		if which == "none" then
			return ui.div {}
		end
		local id = string.sub(which, 6)
		return ui.row {
			id = "browser-idle-chip",
			absolute = true,
			right = 0,
			top = 0,
			h = CHIP_H - 4,
			px = 4,
			gap = 2,
			items = "center",
			rounded = 8,
			bg = L.card,
			border = 1,
			border_color = L.rim,
			shadow = L.island_shadow,
			ui.div {
				shrink = 0,
				Kit.button(L, { id = "browser-idle-go-live", label = "Go live", icon = "play", kind = "primary", h = 24, on_click = function()
					local l = M.layer(did, id)
					if l then
						M.go_live(ctx, l)
					end
				end }),
			},
			btn(L, { label = "Present", icon = "present", size = 24, on_click = function()
				M.present(ctx, nil)
			end }),
		}
	end, {
		absolute = true,
		left = function(): number
			return fi().x
		end,
		top = function(): number
			return fi().y - CHIP_H
		end,
		w = function(): number
			return math.max(fi().w, IDLE_W)
		end,
		h = CHIP_H,
	}))

	-- Memory previews over their frozen layers' page part (under the 32
	-- point address bar of the stand-in). They take no input.
	local function page_rect(nid: string): any?
		local r = frame_of(nid, nil)
		local api = ctx.api()
		local z = api and api.view and api.view:get().zoom or 1
		if not r then
			return nil
		end
		local bar = math.min(32 * z, r.h)
		return { x = r.x, y = r.y + bar, w = r.w, h = r.h - bar }
	end
	local previews = ui.presence(function(): string
		local parts = {}
		for _, p in Preview.list(did) do
			table.insert(parts, p.key .. (if p.bitmap then "+" else ""))
		end
		return table.concat(parts, ",")
	end, function(_which: string): any
		local box: any = { absolute = true, left = 0, top = 0, w = 0, h = 0 }
		for _, p in Preview.list(did) do
			if p.bitmap then
				local nid = p.node_id
				local pr = keeper(function(): any?
					return page_rect(nid)
				end)
				table.insert(box, ui.show(function(): boolean
					local _ = Live.follow()
					return Live.get(M.board_key(did, nid)) == nil and page_rect(nid) ~= nil
				end, ui.image {
					id = "browser-preview-" .. string.gsub(nid, "[^%w]", "_"),
					absolute = true,
					left = function(): number
						return pr().x
					end,
					top = function(): number
						return pr().y
					end,
					w = function(): number
						return pr().w
					end,
					h = function(): number
						return pr().h
					end,
					src = p.bitmap,
					fit = "cover",
					pointer_events = "none",
				}))
			end
		end
		return ui.div(box)
	end, { absolute = true, left = 0, top = 0, w = 0, h = 0 })

	local root: any = { id = "browser-board", absolute = true, left = 0, top = 0, w = 0, h = 0, previews }
	for i = 1, Live.MAX do
		table.insert(root, live_slot(i))
	end
	table.insert(root, idle)
	return ui.div(root)
end

------------------------------------------------------------------------------
-- Workspace: the browser beside the design.

local function ws_key(did: string): string
	return "ws:" .. did
end

-- A device for the open session: the same page re-laid out, or (another
-- platform, so another user agent) a new page at the same address.
local function apply_device(s: any, id: string)
	local dev = Model.device(id)
	if not s.artifact and dev.platform ~= s.device.platform then
		M.open({ key = s.key, did = s.did, node_id = s.node_id, place = s.place, url = current_url(s), device = id, zoom = s.zoom })
	else
		s.device = dev
		Live.update(s.key, { device = dev })
	end
end
M.apply_device = apply_device

function M.set_workspace_device(did: string, id: string)
	M.change(function(d)
		d.ws = d.ws or {}
		local w = table.clone(d.ws[did] or {})
		w.device = id
		d.ws[did] = w
	end)
	local s = Live.get(ws_key(did))
	if s and s.place == "sidebar" then
		apply_device(s, id)
	end
end

-- The device control's choice for a browser layer: an undoable edit, and the
-- live page follows when it is this layer's.
function M.set_layer_device(ctx: any, id: string, dev: string)
	M.edit_layer(ctx, id, { deviceId = dev }, "Browser device")
	local s = Live.get(M.board_key(ctx.source.did, id))
	if s then
		apply_device(s, dev)
	end
end

function M.workspace_open(): boolean
	return st("ws", nil :: any):get() ~= nil
end

function M.open_workspace(ctx: any, url: string?, o: any?)
	local did = ctx.source.did
	st("ws", nil :: any):set(did)
	local oo = o or {}
	if url then
		local wsd = (M.data().ws or {})[did] or {}
		M.open({ key = ws_key(did), did = did, place = "sidebar", url = url, device = oo.device or wsd.device, zoom = wsd.zoom })
		M.change(function(d)
			d.ws = d.ws or {}
			d.ws[did] = { url = Model.strip_sensitive(url), device = oo.device or wsd.device, zoom = wsd.zoom }
		end)
	end
end

function M.close_workspace()
	local did = st("ws", nil :: any):peek()
	st("ws", nil :: any):set(nil)
	local s = if did then Live.get(ws_key(did)) else nil
	if s and s.place == "sidebar" then
		Live.freeze(s.key)
	end
end

function M.open_artifact(ctx: any)
	ui.open_files({ title = "Open an HTML artifact" }):after(function(files: any)
		if not files or not files[1] then
			return
		end
		local file = files[1]
		ui.read_file(file):after(function(text: any)
			local a = Model.artifact(file.name or "artifact.html", text, M.artifact_network())
			if not a.ok then
				toast(a.why)
				return
			end
			for _, w in a.warnings do
				toast(w)
			end
			st("ws", nil :: any):set(ctx.source.did)
			M.open({ key = "art:" .. ctx.source.did, did = ctx.source.did, place = "sidebar", html = a.html, artifact = true,
				title = file.name or "Artifact", url = "about:blank" })
		end, function(why: any)
			toast("Could not read the artifact: " .. tostring(why))
		end)
	end, function(why: any)
		toast(tostring(why))
	end)
end

function M.choose_project(ctx: any)
	local ok, p = pcall(ui.open_folder, { title = "Project folder for local pages" })
	if not ok or not p then
		toast("Folders cannot be chosen here")
		return
	end
	p:after(function(folder: any)
		local path = folder and (folder.path or folder.dir)
		if type(path) ~= "string" or path == "" then
			if folder then
				toast("That folder has no local path")
			end
			return
		end
		M.change(function(d)
			d.roots = d.roots or {}
			d.roots[ctx.source.did] = path
		end)
		toast("Local pages open from " .. path)
	end, function(why: any)
		toast(tostring(why))
	end)
end

function M.clear_data(ctx: any)
	local s = Live.current()
	local did = ctx.source.did
	Preview.clear(did)
	M.change(function(d)
		d.recent = {}
		for _, tbl in { d.visits or {}, d.states or {}, d.scopes or {} } do
			for k in tbl do
				if string.find(k, did, 1, true) then
					tbl[k] = nil
				end
			end
		end
	end)
	if s and s.web and Model.origin(current_url(s)) then
		local ok, p = pcall(s.web.clear_site_data, s.web, current_url(s))
		if ok and p and p.after then
			p:after(function()
				pcall(s.web.reload, s.web)
			end, function() end)
		end
	end
	toast("Browser history and site data cleared")
end

local function device_menu(L: any, value: () -> string, set: (id: string) -> (), o: any?): any
	local open = ui.use_state(false)
	local oo = o or {}
	local items: any = {
		open = open,
		label = "Device",
		anchor = btn(L, { id = oo.id, label = "Device", icon = "monitor", size = oo.size, on_click = function()
			open:set(not open:peek())
		end }),
		Kit.menu_head(L, "Device"),
	}
	for _, d in Model.DEVICES do
		table.insert(items, ui.menu_item {
			label = d.label,
			checked = function(): boolean
				return value() == d.id
			end,
			on_click = function()
				set(d.id)
			end,
			h = 28,
			px = 8,
			rounded = 6,
			hover = { bg = L.pop_hl },
			ui.row {
				w_full = true,
				h = 28,
				gap = 8,
				items = "center",
				ui.div { color = L.muted, icon(device_icon(d.id), 14) },
				ui.text { d.label, text_size = 12, color = L.fg_strong, font = Look.UI, grow = 1 },
				ui.text { if d.w then `{d.w} × {d.h}` else "Fits", text_size = 11, color = L.faint or L.muted, font = Look.UI },
			},
		})
	end
	for k, v in Kit.pop_style(L) do
		items[k] = v
	end
	items.w = 230
	items.placement = oo.placement or { side = "bottom", align = "end", offset = 4 }
	return ui.menu(items)
end
M.device_menu = device_menu

-- The workspace island.
function M.Workspace(ctx: any): any
	local L = ctx.L
	local did = ctx.source.did
	local wide = st("wide", false)
	local more = ui.use_state(false)
	local function session(): any
		local _ = Live.follow()
		local s = Live.get(ws_key(did))
		return if s and s.place == "sidebar" then s else nil
	end
	local function ws(): any
		local _ = st("rev", 0):get()
		return (M.data().ws or {})[did] or {}
	end
	local function device_id(): string
		local s = session()
		return if s then s.device.id else (ws().device or "responsive")
	end
	local function set_device(id: string)
		M.set_workspace_device(did, id)
	end
	local area = ui.use_state({ w = WS_W - 16, h = 600 })
	local function page_size(): any
		local s = session()
		local a = area:get()
		if not s then
			return { w = 1, h = 1, scale = 1, x = 0, y = 0 }
		end
		local d = s.device
		local z = s.zoom or 1
		if Model.fixed(d) then
			local sc = math.min(1, a.w / d.w, a.h / d.h) * z
			sc = math.min(sc, math.min(a.w / d.w, a.h / d.h))
			return { w = d.w, h = d.h, scale = sc, x = (a.w - d.w * sc) / 2, y = 0 }
		end
		return { w = a.w / z, h = a.h / z, scale = z, x = 0, y = 0 }
	end
	local more_items: any = {
		open = more,
		label = "Browser options",
		anchor = btn(L, { id = "browser-more", label = "Browser options", icon = "dots", on_click = function()
			more:set(not more:peek())
		end }),
	}
	local function item(label: string, run: () -> (), o: any?)
		table.insert(more_items, ui.menu_item {
			label = label,
			on_click = run,
			checked = o and o.checked,
			disabled = o and o.disabled,
			h = 28,
			px = 8,
			rounded = 6,
			hover = { bg = L.pop_hl },
			ui.row {
				w_full = true,
				h = 28,
				gap = 8,
				items = "center",
				ui.text { label, text_size = 12, color = L.fg_strong, font = Look.UI, grow = 1 },
				if o and o.keys then ui.text { o.keys, text_size = 11, color = L.faint or L.muted, font = Look.UI } else ui.div {},
			},
		})
	end
	local function zoom_by(dir: number)
		local s = session()
		if not s then
			return
		end
		local z = if dir == 0 then 1 else Model.step_zoom(s.device.id, s.zoom or 1, dir)
		s.zoom = z
		Live.update(s.key, { zoom = z })
		M.change(function(d)
			d.ws = d.ws or {}
			local w = table.clone(d.ws[did] or {})
			w.zoom = z
			d.ws[did] = w
		end)
	end
	item("Zoom in", function()
		zoom_by(1)
	end)
	item("Zoom out", function()
		zoom_by(-1)
	end)
	item("Reset zoom to 100%", function()
		zoom_by(0)
	end)
	table.insert(more_items, Kit.menu_sep(L))
	item("Empty cache and reload", function()
		local s = session()
		if s and Model.origin(current_url(s)) then
			local ok, p = pcall(s.web.clear_site_data, s.web, current_url(s))
			if ok and p and p.after then
				p:after(function()
					s.web:reload()
				end, function()
					s.web:reload()
				end)
			else
				s.web:reload()
			end
		end
	end)
	item("Place on canvas", function()
		local s = session()
		if s and not s.artifact then
			M.insert_layer(ctx, Model.strip_sensitive(current_url(s)), s.device.id)
		else
			toast("Open a web page first")
		end
	end)
	item("Present", function()
		M.present(ctx, "workspace")
	end)
	item("Open in system browser", function()
		local s = session()
		local u = s and current_url(s)
		if u and Model.origin(u) and Model.origin(u) ~= "file://" then
			zeron.open_url(u)
		else
			toast("Only web addresses open in the system browser")
		end
	end)
	table.insert(more_items, Kit.menu_sep(L))
	item("Open HTML artifact…", function()
		M.open_artifact(ctx)
	end)
	item("Project folder…", function()
		M.choose_project(ctx)
	end)
	item("Private session", function()
		M.change(function(d)
			d.private = not d.private
		end)
		local s = session()
		if s and not s.artifact then
			M.open({ key = s.key, did = did, place = "sidebar", url = current_url(s), device = s.device.id, zoom = s.zoom })
		end
	end, { checked = M.private })
	item("Allow network in artifact previews", function()
		M.change(function(d)
			d.artifact_network = not d.artifact_network
		end)
	end, { checked = M.artifact_network })
	item("Clear history and site data", function()
		M.clear_data(ctx)
	end)
	for k, v in Kit.pop_style(L) do
		more_items[k] = v
	end
	more_items.w = 250
	more_items.placement = { side = "bottom", align = "end", offset = 4 }

	-- lane 20's inspector, when it is in this build
	local has_dom, Dom = pcall(function()
		return require("./dom_panel")
	end)
	local inspect = st("inspect", false)

	local function history(): any
		return ui.presence(function(): string
			local _ = st("rev", 0):get()
			local s = session()
			return (if s then s.key else ws_key(did)) .. "|" .. tostring(#M.recent()) .. "|" .. tostring(#M.visits(if s then s.key else ws_key(did)))
		end, function(_which: string): any
			local s = session()
			local list = M.visits(if s then s.key else ws_key(did))
			if #list == 0 then
				list = M.recent()
			end
			local col: any = { id = "browser-recent", w_full = true, gap = 2, px = 8, py = 8 }
			if #list == 0 then
				return ui.div {}
			end
			table.insert(col, Kit.text(L, "Recent", { size = 12, weight = 600, color = L.title or L.fg }))
			for i, v in list do
				if i > 12 then
					break
				end
				table.insert(col, ui.button {
					label = "Open " .. v.url,
					w_full = true,
					h = 32,
					px = 8,
					gap = 8,
					rounded = 8,
					border = 0,
					items = "center",
					bg = CLEAR,
					hover = { bg = L.hover },
					color = L.fg,
					on_click = function()
						M.open_workspace(ctx, v.url)
					end,
					ui.div { color = L.muted, shrink = 0, icon("globe", 14) },
					ui.column {
						grow = 1,
						min_w = 0,
						ui.text { v.title or Model.host_of(v.url), text_size = 12, color = L.fg, font = Look.UI, truncate = true },
						ui.text { v.url, text_size = 11, color = L.muted, font = Look.UI, truncate = true },
					},
				})
			end
			return ui.column(col)
		end, { w_full = true })
	end

	local offer = st("offer", nil :: any)
	local offer_bar = ui.show(function(): boolean
		local o = offer:get()
		return o ~= nil and (o.did == nil or o.did == did)
	end, ui.row {
		id = "browser-offer",
		w_full = true,
		h = 40,
		px = 10,
		gap = 6,
		items = "center",
		bg = L.accent_soft or L.field,
		ui.div { color = L.accent, icon("live", 14) },
		ui.text {
			function(): string
				local o = offer:get()
				return if o then (o.name or "Agent preview") .. "  " .. Model.host_of(o.url) else ""
			end,
			text_size = 12,
			weight = 500,
			color = L.fg,
			font = Look.UI,
			truncate = true,
			grow = 1,
			min_w = 0,
		},
		Kit.button(L, { label = "Open", kind = "primary", h = 26, on_click = function()
			local o = offer:peek()
			offer:set(nil)
			if o then
				M.open_workspace(ctx, o.url, { device = o.device })
			end
		end }),
		Kit.button(L, { label = "Dismiss", kind = "ghost", h = 26, on_click = function()
			offer:set(nil)
		end }),
	})

	local body = ui.presence(function(): string
		local s = session()
		return if s then "page|" .. s.key .. "|" .. s.wid else "empty"
	end, function(which: string): any
		local s = session()
		if which == "empty" or not s then
			return ui.column {
				id = "browser-empty",
				w_full = true,
				grow = 1,
				overflow_y = "auto",
				Kit.empty(L, { icon = "link", title = "Open a page", body = nil }),
				ui.row {
					w_full = true,
					gap = 6,
					px = 8,
					flex_wrap = true,
					justify = "center",
					Kit.button(L, { label = "Localhost 3000", kind = "secondary", on_click = function()
						M.open_workspace(ctx, "http://localhost:3000/")
					end }),
					Kit.button(L, { label = "HTML artifact", kind = "secondary", on_click = function()
						M.open_artifact(ctx)
					end }),
					Kit.button(L, { label = "Project folder", kind = "secondary", on_click = function()
						M.choose_project(ctx)
					end }),
				},
				history(),
			}
		end
		return ui.column {
			id = "browser-page",
			w_full = true,
			grow = 1,
			min_h = 0,
			M.prompt_bar(ctx, L, function(): string?
				local cur = session()
				return cur and cur.key
			end),
			ui.div {
				w_full = true,
				grow = 1,
				min_h = 0,
				overflow = "hidden",
				bg = L.board,
				on_resize = function(sz: any)
					local a = area:peek()
					if math.abs(a.w - sz.w) >= 1 or math.abs(a.h - sz.h) >= 1 then
						area:set({ w = math.max(1, sz.w), h = math.max(1, sz.h) })
					end
				end,
				ui.div {
					absolute = true,
					left = function(): number
						return page_size().x
					end,
					top = 0,
					w = function(): number
						local p = page_size()
						return p.w * p.scale
					end,
					h = function(): number
						local p = page_size()
						return p.h * p.scale
					end,
					overflow = "hidden",
					bg = L.card,
					M.page(s, page_size),
					shield(L, s.key),
				},
				ui.show(function(): boolean
					local _ = Live.follow()
					local cur = session()
					return cur ~= nil and cur.error ~= nil and cur.error ~= false
				end, ui.column {
					absolute = true,
					left = 0,
					right = 0,
					top = 0,
					bottom = 0,
					bg = L.card,
					items = "center",
					justify = "center",
					gap = 8,
					ui.div { color = L.danger, icon("alert", 18) },
					ui.text {
						function(): string
							local cur = session()
							return if cur and type(cur.error) == "string" then cur.error else ""
						end,
						text_size = 12,
						color = L.fg,
						font = Look.UI,
						wrap = true,
						align = "center",
						max_w = 300,
					},
					Kit.button(L, { label = "Reload", on_click = function()
						local cur = session()
						if cur then
							cur.error = nil
							Live.update(cur.key, { error = false })
							cur.web:reload()
						end
					end }),
				}),
			},
			if has_dom and type(Dom) == "table" and Dom.view then ui.show(function(): boolean
				return inspect:get() == true
			end, ui.div {
				w_full = true,
				h = 260,
				border_sides = { 1, 0, 0, 0 },
				border_color = L.line,
				-- a new page (another platform's user agent) mounts a new panel
				ui.presence(function(): string
					local cur = session()
					return if cur and not cur.artifact then cur.key .. "|" .. cur.wid else "none"
				end, function(which: string): any
					local cur = session()
					if which == "none" or not cur then
						return ui.div {}
					end
					return ui.component(function(): any
						return Dom.view({ web = cur.web, url = current_url(cur), did = did, L = L, dark = ctx.dark == true })
					end)({})
				end, { w_full = true, h = 260 }),
			}) else ui.div {},
		}
	end, { w_full = true, grow = 1, min_h = 0 })

	local toolbar: any = {
		w_full = true,
		h = 40,
		px = 6,
		gap = 2,
		items = "center",
		border_sides = { 0, 0, 1, 0 },
		border_color = L.line,
	}
	table.insert(toolbar, ui.presence(function(): string
		local s = session()
		return if s then s.key .. "|" .. s.wid else "none"
	end, function(which: string): any
		local s = session()
		if which == "none" or not s then
			return ui.div {}
		end
		local r: any = { gap = 2, items = "center" }
		for _, n in nav_row(L, s) do
			table.insert(r, n)
		end
		return ui.row(r)
	end, { direction = "row", items = "center" }))
	table.insert(toolbar, address(L, session, function(url: string)
		local s = session()
		if s and not s.artifact then
			M.navigate(s, url)
			M.change(function(d)
				d.ws = d.ws or {}
				local w = table.clone(d.ws[did] or {})
				w.url = Model.strip_sensitive(url)
				d.ws[did] = w
			end)
		else
			M.open_workspace(ctx, url)
		end
	end, { id = "browser-address", did = function()
		return did
	end }))
	table.insert(toolbar, device_menu(L, device_id, set_device, { id = "browser-device" }))

	return Kit.island(L, {
		id = "browser-workspace",
		right = Look.EDGE,
		top = Look.EDGE + Look.BAR_H + Look.INSET,
		bottom = Look.EDGE,
		w = function(): number
			return if wide:get() then WS_WIDE else WS_W
		end,
		overflow = "hidden",
		font = Look.UI,
		color = L.fg,
		ui.row {
			w_full = true,
			h = 40,
			pl = 12,
			pr = 6,
			gap = 2,
			items = "center",
			ui.div { color = L.muted, icon("globe", 15) },
			ui.text {
				function(): string
					local _ = Live.follow()
					local s = session()
					if s and s.title and s.title ~= "" then
						return s.title
					end
					return "Browser"
				end,
				text_size = 13,
				weight = 600,
				color = L.fg,
				font = Look.UI,
				truncate = true,
				grow = 1,
				min_w = 0,
				px = 6,
			},
			ui.show(function(): boolean
				return M.private()
			end, ui.div { color = L.muted, px = 4, icon("shield", 14) }),
			if has_dom and type(Dom) == "table" and Dom.view then btn(L, { label = "Inspect", icon = "target", on = function()
				return inspect:get() == true
			end, on_click = function()
				inspect:set(not inspect:peek())
			end }) else ui.div {},
			ui.menu(more_items),
			btn(L, { label = "Wide browser", icon = "expand", on = function()
				return wide:get()
			end, on_click = function()
				wide:set(not wide:peek())
			end }),
			btn(L, { label = "Close browser", icon = "x", on_click = M.close_workspace }),
		},
		offer_bar,
		ui.row(toolbar),
		body,
	})
end

------------------------------------------------------------------------------
-- Presentation (127, 155): the live page at actual size or filling the
-- window, side by side for several layers, device changes in place, and
-- the camera put back on leaving.

local presenting = function(): any
	return st("present", nil :: any)
end

function M.presenting(): boolean
	return presenting():get() ~= nil
end

function M.present(ctx: any, from: string?)
	local api = ctx.api()
	local camera = if api and api.view then api.view:peek() else nil
	local items = {}
	local s = if from == "workspace" then Live.get(ws_key(ctx.source.did)) else Live.current()
	if from == "workspace" then
		if not s or s.place ~= "sidebar" then
			toast("Open a page in the browser first")
			return
		end
		table.insert(items, { key = s.key, url = current_url(s), deviceId = s.device.id, zoom = s.zoom, from = "sidebar" })
	else
		local list = M.selected_layers(ctx)
		if #list == 0 and s and s.place == "board" then
			local l = M.layer(s.did, s.node_id)
			if l then
				list = { l }
			end
		end
		if #list == 0 then
			toast("Select a browser layer to present")
			return
		end
		for i, l in list do
			if i > 4 then
				break
			end
			local r = resolve(l.url or "", ctx.source.did)
			if r.ok then
				local api_ix = api and api.index and api.index:peek()
				local n = api_ix and api_ix.by[l.id]
				local vw, vh = Model.viewport(l.deviceId, l.zoom, n and n.bounds[3] or Model.RESPONSIVE_W, n and n.bounds[4] or Model.RESPONSIVE_H)
				table.insert(items, { key = M.board_key(ctx.source.did, l.id), node_id = l.id, url = r.url, deviceId = l.deviceId,
					zoom = l.zoom, viewport = { w = vw, h = vh }, from = if Live.get(M.board_key(ctx.source.did, l.id)) then "board" else nil })
			end
		end
		if #items == 0 then
			toast("Give the browser layer an address first")
			return
		end
	end
	presenting():set({ did = ctx.source.did, items = items, mode = "actual", camera = camera, from = from })
	-- the first item is the live session (moved, not reloaded, when it was live)
	local first = items[1]
	M.open({ key = first.key, did = ctx.source.did, node_id = first.node_id, place = "present", url = first.url,
		device = first.deviceId, zoom = first.zoom, keep_page = true })
end

function M.stop_presenting(ctx: any)
	local p = presenting():peek()
	if not p then
		return
	end
	presenting():set(nil)
	local first = p.items[1]
	local s = if first then Live.get(first.key) else nil
	if s then
		if first.from == "board" then
			Live.update(s.key, { place = "board" })
		elseif first.from == "sidebar" then
			Live.update(s.key, { place = "sidebar" })
		else
			Live.freeze(s.key)
		end
	end
	-- extra pages close with the view
	for i, it in p.items do
		if i > 1 and it.web then
			pcall(it.web.close, it.web)
		end
	end
	local api = ctx.api()
	local cam = p.camera
	if cam and api then
		if api.set_view then
			api.set_view(cam.x, cam.y, cam.zoom)
		elseif api.view then
			api.view:set(cam)
		end
	end
	if api and api.focus then
		pcall(api.focus)
	end
end

-- Escape from the canvas (its key handler asks here before clearing the
-- selection): ends a presentation, else freezes this window's live board
-- layer. False when there is neither, so Escape keeps its usual meaning.
local esc_ctx: { [string]: any } = {}
local editors = require("./pointer").still_open.of(esc_ctx)
function M.escape(did: string?): boolean
	local ctx = if did then esc_ctx[did] else nil
	if M.presenting() and ctx then
		M.stop_presenting(ctx)
		return true
	end
	local s = Live.current()
	if s and s.place == "board" and (did == nil or s.did == did) then
		M.freeze()
		return true
	end
	return false
end

function M.Present(ctx: any): any
	local L = ctx.L
	-- the presented session (the first item's), whichever page has the focus
	local function pres(): any
		local p = presenting():peek()
		local first = p and p.items[1]
		return if first then Live.get(first.key) else nil
	end
	local size = ui.use_state({ w = 1200, h = 800 })
	local TOP = 52
	return ui.show(function(): boolean
		local p = presenting():get()
		return p ~= nil and p.did == ctx.source.did
	end, ui.column {
		id = "browser-present",
		absolute = true,
		left = 0,
		top = 0,
		right = 0,
		bottom = 0,
		bg = L.board,
		on_resize = function(sz: any)
			size:set({ w = sz.w, h = sz.h })
		end,
		ui.presence(function(): string
			local p = presenting():get()
			local _ = Live.follow()
			local s = pres()
			return if p then tostring(#p.items) .. "|" .. (if s then s.key .. s.wid else "") else "none"
		end, function(which: string): any
			local p = presenting():peek()
			if which == "none" or not p then
				return ui.div {}
			end
			local s = pres()
			local function layout(): { any }
				local sz = size:get()
				local pp = presenting():get() or p
				local items = {}
				for _, it in pp.items do
					table.insert(items, { deviceId = it.deviceId, viewport = it.viewport or { w = sz.w - 16, h = sz.h - TOP - 16 } })
				end
				return Model.present_layout({ x = 0, y = TOP, w = sz.w, h = sz.h - TOP }, items, pp.mode)
			end
			local col: any = { w_full = true, h_full = true }
			-- the toolbar
			local bar: any = {
				id = "browser-present-bar",
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				h = TOP,
				px = 12,
				gap = 4,
				items = "center",
				bg = L.card,
				border_sides = { 0, 0, 1, 0 },
				border_color = L.line,
			}
			if s then
				for _, n in nav_row(L, s) do
					table.insert(bar, n)
				end
				table.insert(bar, address(L, function()
					return pres()
				end, function(url: string)
					M.navigate(pres(), url)
				end, { id = "browser-present-address", did = function()
					return ctx.source.did
				end }))
				table.insert(bar, device_menu(L, function(): string
					local cur = pres()
					return if cur then cur.device.id else "responsive"
				end, function(id: string)
					local cur = pres()
					local pp = presenting():peek()
					if not cur or not pp then
						return
					end
					local items = table.clone(pp.items)
					items[1] = table.clone(items[1])
					items[1].deviceId = id
					if not Model.fixed(Model.device(id)) then
						items[1].viewport = nil
					end
					local np = table.clone(pp)
					np.items = items
					presenting():set(np)
					if Model.device(id).platform ~= cur.device.platform then
						M.open({ key = cur.key, did = cur.did, node_id = cur.node_id, place = "present", url = current_url(cur), device = id, zoom = cur.zoom })
					else
						cur.device = Model.device(id)
						Live.update(cur.key, { device = cur.device })
					end
					if items[1].node_id then
						M.edit_layer(ctx, items[1].node_id, { deviceId = id }, "Browser device")
					end
				end, { id = "browser-present-device" }))
			else
				table.insert(bar, ui.div { grow = 1 })
			end
			table.insert(bar, ui.div {
				w = 200,
				shrink = 0,
				Kit.seg(L, {
					value = function(): string
						local pp = presenting():get()
						return if pp then pp.mode else "actual"
					end,
					options = { { value = "actual", label = "Actual size" }, { value = "fill", label = "Fill window" } },
					commit = function(v: string)
						local pp = presenting():peek()
						if pp then
							local np = table.clone(pp)
							np.mode = v
							presenting():set(np)
						end
					end,
				}),
			})
			table.insert(bar, Kit.button(L, { id = "browser-present-stop", label = "Stop presenting", icon = "x", kind = "secondary", on_click = function()
				M.stop_presenting(ctx)
			end }))
			-- the pages
			for i, it in p.items do
				local sess: any
				if i == 1 then
					sess = s
				else
					local dev = Model.device(it.deviceId)
					local okw, web = pcall(ui.web, wid_of(it.key .. "-present", dev, M.data().private == true), {
						profile = if M.data().private == true then Model.PRIVATE_PROFILE else Model.PROFILE,
						user_agent = Model.user_agent(dev), messages = true, new_windows = true, inspectable = false,
					})
					if okw and web then
						it.web = web
						sess = { key = it.key .. "-present", web = web, url = it.url, device = dev, zoom = it.zoom or 1,
							scope = Model.scope_for(it.url, allowed_origins(it.key)), typed = true, title = "" }
						web:load(it.url)
					end
				end
				if sess then
					local idx = i
					local function cell(): any
						return layout()[idx] or { rect = { x = 0, y = 0, w = 1, h = 1 }, viewport = { w = 1, h = 1 }, scale = 1 }
					end
					table.insert(col, ui.div {
						absolute = true,
						left = function(): number
							return cell().rect.x
						end,
						top = function(): number
							return cell().rect.y
						end,
						w = function(): number
							return cell().rect.w
						end,
						h = function(): number
							return cell().rect.h
						end,
						overflow = "hidden",
						rounded = 6,
						bg = L.card,
						M.page(sess, function(): any
							local c = cell()
							local z = sess.zoom or 1
							if Model.fixed(sess.device) then
								return { w = c.viewport.w, h = c.viewport.h, scale = c.scale }
							end
							return { w = c.viewport.w / z, h = c.viewport.h / z, scale = z }
						end),
					})
				end
			end
			table.insert(col, ui.row(bar))
			table.insert(col, ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = TOP,
				h = 0,
				M.prompt_bar(ctx, L, function(): string?
					local cur = pres()
					return cur and cur.key
				end),
			})
			return ui.column(col)
		end, { w_full = true, h_full = true }),
	})
end

------------------------------------------------------------------------------
-- Play: a browser layer stays what the Design draws (its stand-in, or the
-- preview kept in it). A layer whose person turned Live in Play on shows a
-- "Live page" button; a click opens its page there (one at a time, closed to
-- agents), and it freezes when Play closes or the layer leaves the screen.

-- The browser layer `id` names in any open Design, without following.
function M.find_layer(id: string): (string?, any?)
	for did, l in layers do
		local x = l.by[id]
		if x then
			return did, x
		end
	end
	return nil, nil
end

function M.play_key(did: string, id: string): string
	return "play:" .. did .. ":" .. id
end

function M.play_live(did: string, l: any): any
	local ok, why = Model.play_allowed(l.url, l.lab)
	if not ok then
		toast(tostring(why))
		return nil
	end
	local r = resolve(l.url, did)
	if not r.ok then
		toast(r.why)
		return nil
	end
	Live.freeze_all(nil, "play")
	return M.open({ key = M.play_key(did, l.id), did = did, node_id = l.id, place = "play", url = r.url, device = l.deviceId, zoom = l.zoom })
end

-- One browser layer in a Play layer: e = { id, layer, box } (canvas box),
-- placed in the Play layer element whose canvas origin is `org`, at zoom `z`.
function M.PlayBrowser(o: any): any
	local e, did = o.e, o.did
	local ctx = esc_ctx[did]
	local L = ctx and ctx.L
	if not L then
		return ui.div {}
	end
	local key = M.play_key(did, e.id)
	ui.on_cleanup(function()
		Live.freeze(key)
	end)
	local l = e.layer
	local allowed = Model.play_allowed(l.url, l.lab)
	local fr = Model.board_frame(e.box, { x = -o.org.x * o.z, y = -o.org.y * o.z, zoom = o.z }, l.deviceId, l.zoom)
	if not fr then
		return ui.div {}
	end
	return ui.div {
		id = "browser-play-" .. string.gsub(e.id, "[^%w]", "_"),
		absolute = true,
		left = fr.x,
		top = fr.y,
		w = fr.w,
		h = fr.h,
		overflow = "hidden",
		pointer_events = "none",
		ui.presence(function(): string
			local _ = Live.follow()
			local s = Live.get(key)
			return if s then s.wid else "off"
		end, function(which: string): any
			local s = Live.get(key)
			if which == "off" or not s then
				if not allowed then
					return ui.div {}
				end
				return ui.div {
					absolute = true,
					right = 8,
					bottom = 8,
					Kit.button(L, { id = "browser-play-live", label = "Live page", icon = "play", kind = "primary", h = 26, on_click = function()
						M.play_live(did, l)
					end }),
				}
			end
			return ui.div {
				w_full = true,
				h_full = true,
				M.page(s, function(): any
					return { w = fr.vw, h = fr.vh, scale = fr.scale }
				end),
				shield(L, key),
			}
		end, { w_full = true, h_full = true }),
	}
end

-- Play's hook (tab/play.luau, beside its GIF elements): the browser layers
-- of one Play layer, as elements in its children `kids`.
function M.play_add(kids: { any }, root: any, sid: any, org: any, z: number, hide: any)
	if type(root) ~= "table" or type(root.nodes) ~= "table" or type(org) ~= "table" or type(z) ~= "number" then
		return
	end
	local Draw = require("./draw")
	local seen_did: string? = nil
	local entries = Model.play_entries(root.nodes, hide, function(id: string): any?
		local did, l = M.find_layer(id)
		if l and (seen_did == nil or seen_did == did) then
			seen_did = did
			return l
		end
		return nil
	end, function(it: any): (number, number, number, number)
		return Draw.canvas_bounds(it, Draw.local_map(it))
	end, 4)
	for _, e in entries do
		table.insert(kids, ui.component(M.PlayBrowser)({ e = e, did = seen_did, sid = sid, org = org, z = z }))
	end
end

------------------------------------------------------------------------------
-- Mounted once per editor (the shell's overlay): the board layer, the
-- workspace, the presentation, plus the watches they need.

function M.Overlay(ctx: any, which: string): any
	editors.put(ctx.source.did, ctx, ctx)
	if which == "board" then
		return ui.component(function(): any
			ui.on_cleanup(function()
				editors.drop(ctx.source.did, ctx)
			end)
			ui.on_cleanup(M.watch(ctx.source.did))
			local off = service():on("browser_preview", function(o: any)
				if type(o) == "table" and type(o.url) == "string" and (o.did == nil or o.did == ctx.source.did) then
					st("offer", nil :: any):set(o)
					st("ws", nil :: any):set(ctx.source.did)
					toast("An agent offered a preview of " .. Model.host_of(o.url))
				end
			end)
			ui.on_cleanup(function()
				pcall(off)
				Live.freeze_all(ctx.source.did)
			end)
			return M.BoardLayer(ctx)
		end)({})
	elseif which == "workspace" then
		return ui.show(function(): boolean
			return st("ws", nil :: any):get() == ctx.source.did
		end, ui.component(function(): any
			return M.Workspace(ctx)
		end)({}))
	end
	return ui.component(function(): any
		return M.Present(ctx)
	end)({})
end

-- The board size the live layer frames against (the shell's on_resize).
function M.set_size(sz: any)
	st("size", { w = 1200, h = 800 }):set(sz)
end

return M
