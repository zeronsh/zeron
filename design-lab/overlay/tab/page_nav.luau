--!nonstrict
-- (lane 02, audit 013) Moving between a Design's pages in its tab: each page
-- keeps its own camera and selection (saved in the service's page_view,
-- restored on return; a first visit fits the page), a reveal switches page
-- and then selects and fits a layer, and the Pages list at the top of the
-- Layers panel adds, renames, duplicates, reorders, deletes and copies the
-- id of a page. Every page edit is one undo step in the service.
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Toast = require("./toast")

local M = {}

local CLEAR = "#00000000"

-- Per Design: { [page] = { camera, selection } }, this window's copy.
local views: { [string]: { [string]: any } } = {}
local loaded: { [string]: boolean } = {}

local function toast(title: string, body: string?, tone: string?)
	pcall(Toast.show, { title = title, body = body, tone = tone :: any })
end
M.toast = toast

local function did_of(source: any): string?
	return source and source.did
end

local function views_of(source: any): { [string]: any }
	local did = did_of(source) or "?"
	views[did] = views[did] or {}
	if not loaded[did] and source.call then
		loaded[did] = true
		source.call("page_view", {}):after(function(r: any)
			if type(r) == "table" and type(r.views) == "table" then
				for k, v in r.views do
					if views[did][k] == nil then
						views[did][k] = v
					end
				end
			end
		end, function() end)
	end
	return views[did]
end

-- The view now. Lane 04's api.camera when present: its glide and eased zoom
-- stop first, so the page left behind can't move the next one.
local function camera_of(api: any): any
	if api and type(api.camera) == "table" and api.camera.get then
		pcall(api.camera.cancel)
		local ok, v = pcall(api.camera.get)
		if ok and type(v) == "table" then
			return { x = v.x, y = v.y, zoom = v.zoom }
		end
	end
	local v = api and api.view and api.view:peek()
	if type(v) == "table" then
		return { x = v.x, y = v.y, zoom = v.zoom }
	end
	return nil
end

-- Calls `fn` once layer `id` (or any root, without an id) is on the board.
local function when_shown(get_api: () -> any, id: string?, fn: () -> (), tries: number?)
	local left = tries or 80
	local function check()
		local api = get_api()
		local ix = api and api.index and api.index:peek()
		local ready = ix and ix.by and (if id then ix.by[id] ~= nil else next(ix.by) ~= nil)
		if ready then
			fn()
		elseif left > 0 then
			left -= 1
			ui.after(40, check)
		end
	end
	check()
end

-- Select layer `id` and fit its Screen (Find's way of showing a result).
local function show_layer(source: any, get_api: () -> any, id: string)
	when_shown(get_api, id, function()
		source.selection:set({ id })
		if source.select then
			source.select({ id })
		end
		local api = get_api()
		if api and api.zoom_to_root then
			api.zoom_to_root(id)
		end
	end)
end

-- Go to page `id`. opts: { reveal = layer id, push = true (Back to it) }.
function M.switch(source: any, get_api: () -> any, id: string?, opts: any?): boolean
	opts = opts or {}
	local ps = source.page_source
	if not ps or not id then
		return false
	end
	local old = source.page:peek()
	if old == id then
		if opts.reveal then
			show_layer(source, get_api, opts.reveal)
		end
		return true
	end
	local api = get_api()
	local cam = camera_of(api)
	local sel = table.clone(source.selection:peek() or {})
	local vs = views_of(source)
	if old then
		vs[old] = { camera = cam, selection = sel }
	end
	if opts.push then
		local ok, Nav = pcall(function(): any
			return require("./comp_nav")
		end)
		if ok and type(Nav) == "table" and Nav.push then
			pcall(Nav.push, { did = did_of(source), id = sel[1], page = old, camera = cam })
		end
	end
	if not ps.set(id) then
		return false
	end
	if source.call then
		source.call("page_view", { page = id, for_page = old, camera = cam, selection = sel }):after(function() end, function(err: any)
			print("page_view: " .. tostring(err))
		end)
	end
	local saved = vs[id]
	source.selection:set({})
	if source.select then
		source.select({})
	end
	if opts.reveal then
		if api and api.view then
			api.view:set(nil)
		end
		show_layer(source, get_api, opts.reveal)
		return true
	end
	if saved and type(saved.camera) == "table" and api and type(api.camera) == "table" and api.camera.set
		and pcall(api.camera.set, saved.camera) then
		-- (shown through lane 04's camera)
	elseif saved and type(saved.camera) == "table" and api and api.view then
		api.view:set(saved.camera)
	elseif api and api.view then
		-- (nil: the Canvas fits the page once its roots arrive)
		api.view:set(nil)
	end
	if saved and type(saved.selection) == "table" and #saved.selection > 0 then
		local want = saved.selection
		when_shown(get_api, want[1], function()
			local ix = get_api().index:peek()
			local ok = {}
			for _, s in want do
				if ix.by[s] then
					table.insert(ok, s)
				end
			end
			source.selection:set(ok)
			if source.select then
				source.select(ok)
			end
		end, 25)
	end
	return true
end

local function same_cam(a: any, b: any): boolean
	if type(a) ~= "table" or type(b) ~= "table" then
		return a == b
	end
	return math.abs(a.x - b.x) < 0.5 and math.abs(a.y - b.y) < 0.5 and math.abs(a.zoom - b.zoom) < 1e-4
end

local function show_camera(api: any, cam: any): boolean
	if api and type(api.camera) == "table" and api.camera.set and pcall(api.camera.set, cam) then
		return true
	end
	if api and api.view then
		api.view:set({ x = cam.x, y = cam.y, zoom = cam.zoom })
		return true
	end
	return false
end

local function peek_camera(api: any): any
	if api and type(api.camera) == "table" and api.camera.get then
		local ok, v = pcall(api.camera.get)
		if ok and type(v) == "table" then
			return v
		end
	end
	local v = api and api.view and api.view:peek()
	return if type(v) == "table" then v else nil
end

-- The window's first page shows where it was left: its saved camera and
-- selection (page_view) replace the Canvas's first fit, unless the person
-- moved before they arrived. Then, while the tab is open, the current page's
-- camera and selection are saved a moment after they settle, so a reopened
-- tab (or another window) comes back to the same place. Returns stop().
function M.keep_view(source: any, get_api: () -> any, opts: any?): () -> ()
	opts = opts or {}
	local every = opts.every or 1000
	local did = did_of(source) or "?"
	local stopped = false
	local restored = false
	local saved_reply: any = nil
	local shown_at: any = nil -- the view as the first roots appeared
	local shown = false
	local last_sent: any = { page = nil, camera = nil, sel = "" }

	local function apply()
		if restored or stopped or not shown or saved_reply == nil then
			return
		end
		restored = true
		local cur = source.page:peek()
		local entry = cur and type(saved_reply.views) == "table" and saved_reply.views[cur]
		local api = get_api()
		if type(entry) ~= "table" then
			return
		end
		local now = peek_camera(api)
		local untouched = now == nil or shown_at == nil or same_cam(now, shown_at)
		if type(entry.camera) == "table" and untouched then
			show_camera(api, entry.camera)
			last_sent.page, last_sent.camera = cur, entry.camera
		end
		local sel = source.selection:peek() or {}
		if type(entry.selection) == "table" and #entry.selection > 0 and #sel == 0 then
			local ix = api and api.index and api.index:peek()
			local ok = {}
			for _, s in entry.selection do
				if ix and ix.by and ix.by[s] then
					table.insert(ok, s)
				end
			end
			if #ok > 0 then
				source.selection:set(ok)
				if source.select then
					source.select(ok)
				end
			end
		end
	end

	if source.call then
		source.call("page_view", {}):after(function(r: any)
			saved_reply = if type(r) == "table" then r else {}
			local vs = views_of(source)
			for k, v in (if type(saved_reply.views) == "table" then saved_reply.views else {}) do
				if vs[k] == nil then
					vs[k] = v
				end
			end
			loaded[did] = true
			apply()
		end, function()
			saved_reply = {}
		end)
	else
		restored = true
	end
	when_shown(get_api, nil, function()
		-- (one tick later: the Canvas's first fit has run)
		ui.after(0, function()
			shown_at = peek_camera(get_api())
			shown = true
			apply()
		end)
	end, 250)

	local function tick()
		if stopped then
			return
		end
		if restored and source.call then
			local cur = source.page:peek()
			local cam = peek_camera(get_api())
			local sel = source.selection:peek() or {}
			local key = table.concat(sel, "\n")
			if cur and cam and (cur ~= last_sent.page or not same_cam(cam, last_sent.camera) or key ~= last_sent.sel) then
				local moved = cur == last_sent.page
				last_sent = { page = cur, camera = { x = cam.x, y = cam.y, zoom = cam.zoom }, sel = key }
				-- (a page just switched to was saved by switch())
				if moved then
					views_of(source)[cur] = { camera = last_sent.camera, selection = table.clone(sel) }
					source.call("page_view", { for_page = cur, camera = last_sent.camera, selection = sel }):after(function() end, function() end)
				end
			end
		end
		ui.after(every, tick)
	end
	ui.after(every, tick)
	local function stop()
		stopped = true
	end
	pcall(ui.on_cleanup, stop)
	return stop
end

-- The page after / before the current one (wrapping).
function M.step(source: any, get_api: () -> any, dir: number): boolean
	local list = source.pages:peek()
	local cur = source.page:peek()
	if #list < 2 then
		return false
	end
	for i, p in list do
		if p.id == cur then
			local j = ((i - 1 + dir) % #list) + 1
			return M.switch(source, get_api, list[j].id)
		end
	end
	return false
end

-- Locate any layer (or a design:… link) and show it, switching page.
function M.reveal(source: any, get_api: () -> any, id: string, push: boolean?)
	local ps = source.page_source
	local pg = ps and ps.page_of(id)
	if pg and pg ~= source.page:peek() then
		M.switch(source, get_api, pg, { reveal = id, push = push })
		return
	end
	if ps and ps.paged() and not pg then
		-- a layer inside a Screen: ask where it is
		source.call("locate", { id = id }):after(function(l: any)
			if type(l) == "table" and l.page and l.page ~= source.page:peek() then
				M.switch(source, get_api, l.page, { reveal = id, push = push })
			else
				show_layer(source, get_api, id)
			end
		end, function(err: any)
			toast("Layer not found", tostring(err), "danger")
		end)
		return
	end
	show_layer(source, get_api, id)
end

-- Page edits through the service: one undo step each. done(r) on success.
function M.edit(source: any, args: any, done: ((any) -> ())?)
	if not source.call then
		return
	end
	source.call("page", args):after(function(r: any)
		if type(r) == "table" and r.error then
			toast("Page not changed", tostring(r.error), "danger")
			return
		end
		if type(r) == "table" and type(r.pages) == "table" and source.page_source then
			-- the new list now; the scene catches up with the event
			source.pages:set(r.pages)
		end
		if done then
			done(r)
		end
	end, function(err: any)
		toast("Page not changed", (string.gsub(tostring(err), "^bad_params: ", "")), "danger")
	end)
end

function M.add(source: any, get_api: () -> any, name: string?)
	M.edit(source, { action = "add", name = name }, function(r: any)
		if r.page then
			M.switch(source, get_api, r.page.id)
		end
	end)
end

function M.duplicate(source: any, get_api: () -> any, id: string)
	M.edit(source, { action = "duplicate", id = id }, function(r: any)
		if r.page then
			M.switch(source, get_api, r.page.id)
		end
	end)
end

function M.delete(source: any, get_api: () -> any, id: string)
	local list = source.pages:peek()
	if #list <= 1 then
		toast("A design keeps at least one page")
		return
	end
	local was = source.page:peek()
	local next_id = nil
	for i, p in list do
		if p.id == id then
			next_id = (list[i + 1] or list[i - 1]).id
		end
	end
	M.edit(source, { action = "delete", id = id }, function(r: any)
		if was == id and next_id then
			M.switch(source, get_api, next_id)
		end
		-- The row that had focus is gone: give keys (Ctrl+Z first) back to the canvas.
		local api = get_api()
		if api and api.focus then
			pcall(api.focus)
		end
		local n = if r.removed then #r.removed else 0
		toast("Page deleted", if n > 0 then `{n} {if n == 1 then "layer" else "layers"} removed. Undo restores them.` else nil)
	end)
end

function M.move(source: any, id: string, dir: number)
	local list = source.pages:peek()
	for i, p in list do
		if p.id == id then
			local j = i + dir
			if j >= 1 and j <= #list then
				M.edit(source, { action = "move", id = id, to = j })
			end
			return
		end
	end
end

function M.copy(text: string, what: string)
	if pcall(ui.clipboard.write, text) then
		toast(`{what} copied`, text)
	else
		toast(`{what} not copied`, "The clipboard is unavailable.", "danger")
	end
end

-- design:<did>/<page>/<id>, the link agents and Find take.
function M.link(source: any, page: string?, id: string?): string
	local s = "design:" .. tostring(did_of(source))
	if page or id then
		s ..= "/" .. (page or "*")
		if id then
			s ..= "/" .. id
		end
	end
	return s
end

-- ── the Pages list (top of the Layers panel) ────────────────────────────

-- The page whose name is being edited (the palette's Rename starts it).
function M.renaming(source: any): any
	return ui.state(`design.{tostring(did_of(source))}.page_renaming`, nil :: string?) -- zgx-lint: allow(state-in-component)
end

local ROW = 28

function M.Panel(props: { L: any, source: any, api: () -> any }): Node
	local L, source, get_api = props.L, props.source, props.api
	if not source.pages then
		return ui.div {}
	end
	local open = ui.state(`design.{tostring(did_of(source))}.pages_open`, true)
	local renaming = M.renaming(source)
	local function row(p: any): Node
		local function on(): boolean
			return source.page:get() == p.id
		end
		local last = 0
		return ui.row {
			id = `page-row-{p.id}`,
			role = "option",
			label = p.name,
			w_full = true,
			h = ROW,
			pl = 4,
			pr = 6,
			gap = 6,
			rounded = 7,
			items = "center",
			shrink = 0,
			focusable = true,
			bg = function(): string
				return if on() then L.accent_soft else CLEAR
			end,
			hover = { bg = L.hover },
			on_click = function()
				local now = ui.now()
				if now - last < 450 then
					renaming:set(p.id)
					return
				end
				last = now
				M.switch(source, get_api, p.id)
			end,
			on_double_click = function()
				renaming:set(p.id)
			end,
			on_key = function(k: any): boolean?
				if k.key == "Enter" or k.key == " " then
					M.switch(source, get_api, p.id)
					return true
				elseif k.key == "F2" then
					renaming:set(p.id)
					return true
				elseif (k.key == "Delete" or k.key == "Backspace") and not k.editing then
					M.delete(source, get_api, p.id)
					return true
				elseif k.alt and k.key == "ArrowUp" then
					M.move(source, p.id, -1)
					return true
				elseif k.alt and k.key == "ArrowDown" then
					M.move(source, p.id, 1)
					return true
				end
				return nil
			end,
			context_menu = function(): { Node }
				local list = source.pages:peek()
				local i = 0
				for k, q in list do
					if q.id == p.id then
						i = k
					end
				end
				return {
					Kit.menu_item(L, { label = "Rename", shortcut = "F2", on_click = function() renaming:set(p.id) end }),
					Kit.menu_item(L, { label = "Duplicate page", on_click = function() M.duplicate(source, get_api, p.id) end }),
					Kit.menu_item(L, { label = "Copy page ID", on_click = function() M.copy(p.id, "Page ID") end }),
					Kit.menu_item(L, { label = "Copy link to page", on_click = function() M.copy(M.link(source, p.id), "Page link") end }),
					Kit.menu_sep(L),
					Kit.menu_item(L, { label = "Move up", shortcut = "Alt+Up", disabled = i <= 1, on_click = function() M.move(source, p.id, -1) end }),
					Kit.menu_item(L, { label = "Move down", shortcut = "Alt+Down", disabled = i >= #list, on_click = function() M.move(source, p.id, 1) end }),
					Kit.menu_sep(L),
					Kit.menu_item(L, { label = "Delete page", danger = true, disabled = #list <= 1, on_click = function() M.delete(source, get_api, p.id) end }),
				}
			end,
			context_menu_style = Kit.pop_style(L),
			ui.div {
				w = 16,
				h = 16,
				shrink = 0,
				items = "center",
				justify = "center",
				color = L.accent,
				ui.show(on, Kit.icon("check", 13)),
			},
			ui.presence(function(): string
				return if renaming:get() == p.id then "edit" else "show"
			end, function(which: string): Node
				if which == "edit" then
					return ui.input {
						id = `page-name-{p.id}`,
						label = "Page name",
						value = p.name,
						select_on_focus = true,
						on_commit = function(t: string)
							renaming:set(nil)
							local s = string.gsub(t, "^%s*(.-)%s*$", "%1")
							if s ~= "" and s ~= p.name then
								M.edit(source, { action = "rename", id = p.id, name = s })
							end
						end,
						on_key = function(k: any): boolean?
							if k.key == "Escape" then
								renaming:set(nil)
								return true
							end
							return nil
						end,
						on_mount = function(el: any)
							el:focus()
							el:select_all()
						end,
						w_full = true,
						h = 22,
						px = 6,
						rounded = 5,
						border = 1,
						border_color = L.accent,
						bg = L.panel_solid,
						focus = { outline = 0 },
						color = L.fg,
						text_size = 12,
						weight = 500,
						font = Look.UI,
					}
				end
				return ui.text {
					p.name,
					text_size = 12,
					font = Look.UI,
					truncate = true,
					min_w = 0,
					grow = 1,
					weight = function(): number
						return if on() then 600 else 400
					end,
					color = function(): string
						return if on() then L.accent_fg or L.fg else L.fg
					end,
				}
			end, { grow = 1, min_w = 0 }),
			ui.text { if (p.count or 0) > 0 then tostring(p.count) else "", text_size = 11, color = L.faint, font = Look.UI, shrink = 0 },
		}
	end
	return ui.column {
		id = "pages-panel",
		w_full = true,
		shrink = 0,
		gap = 2,
		ui.row {
			w_full = true,
			h = 28,
			gap = 2,
			items = "center",
			ui.button {
				id = "pages-toggle",
				label = "Pages",
				grow = 1,
				min_w = 0,
				h = 28,
				px = 4,
				gap = 4,
				rounded = 6,
				border = 0,
				items = "center",
				bg = CLEAR,
				hover = { bg = L.hover },
				focus = { outline = 0 },
				color = L.muted,
				on_click = function()
					open:set(not open:peek())
				end,
				ui.presence(open, function(o: boolean): Node
					return Kit.icon(if o then "chevDown" else "chevRight", 12)
				end),
				ui.text { "Pages", text_size = 12, weight = 600, color = L.fg, font = Look.UI, grow = 1, min_w = 0 },
				ui.text {
					function(): string
						local n = #source.pages:get()
						return if n > 1 then tostring(n) else ""
					end,
					text_size = 11,
					color = L.faint,
					font = Look.UI,
				},
			},
			Kit.icon_btn(L, { id = "pages-add", icon = "plus", label = "Add page", size = 24, icon_size = 14, color = L.muted, on_click = function()
				M.add(source, get_api)
			end }),
		},
		ui.show(function(): boolean
			return open:get()
		end, ui.scroll {
			id = "pages-list",
			w_full = true,
			-- as tall as its rows (a scroll fills its max height otherwise), six at most
			h = function(): number
				local n = math.max(1, math.min(#(source.pages:get() or {}), 6))
				return n * ROW + (n - 1) + 4
			end,
			ui.column {
				w_full = true,
				gap = 1,
				ui.each(source.pages, row, {
					key = function(p: any): string
						return p.id .. "\0" .. p.name .. "\0" .. tostring(p.count or 0)
					end,
				}),
			},
		}),
		ui.div { w_full = true, h = 1, bg = L.border, shrink = 0 },
	}
end

return M
