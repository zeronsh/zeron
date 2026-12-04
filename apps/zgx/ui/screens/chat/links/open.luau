-- A link clicked, opened where it is: what it names is
-- resolved by the host (`links.resolve`, one candidate, cached), then
--
--   workspace_file   the owner's panel, at its line, the line washed
--   workspace_dir    the owner's Files pane, the folder shown (needs
--                    `Panel.reveal_dir`; without it a toast with the path)
--   outside_file     read-only in a `file` tab of the owner's panel
--   remote_outside   (`Panel.open_host_file`; without it a toast and
--                    Copy path)
--   chat             `links.open_chat` (the host compares workspaces)
--   web              ds/links `open` with the owner (`Open.web_owner`: the
--                    chat whose panel the browser tab is) and the keys
--                    held: ⌘ (or a middle click) the system's browser, ⌥
--                    the browser tab; a `zeron://settings/…` route is the
--                    host's (`open_url`: Settings' page opens). A link to
--                    localhost is the owner's, not this Mac's: ds/links'
--                    gate (loopback.luau, installed below) takes it by
--                    every road — its dev server's preview address, the
--                    link as it is on this Mac, or a toast when it is
--                    another machine's — and delivers it from there
--   ambiguous        a menu of what it may be, at the pointer: each file
--                    opens as above, a folder is shown in the Files tree
--   missing          a toast saying what wasn't found, with Find in files
--                    (the Files pane's filter set to its name: find.luau)
--   pending          a missing one the host's index couldn't judge yet
--                    (cache.luau asked again once): a toast that the index
--                    is being built, not that it isn't there, with Find in
--                    files too
--   anything else    a toast that it can't be opened
--
-- The panel is the **owner's** (`ctx.owner`), never the chat on show; a
-- lane that has none (a side chat's or subagent's tab lives in its parent's
-- panel: `ctx.panel`) opens in that one, and its folder's files, when that
-- panel's Files read another folder (`not ctx.in_panel`), as a read-only
-- `file` tab by their whole path.
--
--   Open.open(target, ctx, mods?, source?)   a click. `mods`: the keys held
--       (a ClickEvent's `cmd`, `alt`): ⌘ opens a file of this Mac in its
--       default app, ⌥ shows it in Finder. `source`: "href" (the default: a
--       link's target), "code" (inline code) or "tool" (a tool row's exact
--       path), as `links.resolve` takes them.
--   Open.act(resolution, ctx, mods?, raw?)   what a click on a resolved
--       link does (for menus: Open on a candidate)
--   Open.cancel()                            any click still waiting is dropped
--   Open.busy:get()                          the target waiting past 300 ms
--       ("" when none): a view marks its cursor busy by it
--   Open.menu(target, ctx, source?)   a link's context menu: its entries
--       (menu.luau) once the link is resolved, from the cache at once, else
--       a `Links.Later` (the menu says "Looking…" until they come); nil for
--       what has none
--   Open.tip(target, ctx, source?, label?)  a link's tooltip: a promise of
--       its text (tip.luau), nil for no tooltip; `label`: the words the link
--       is written with (a web link's tooltip is always there when they
--       aren't its address)
--
-- A click that waits more than 2 s gives up ("Looking took too long"); one
-- is dropped too when a newer click comes, or the owner's panel changes
-- (another tab, another file shown) meanwhile: the reader has moved on
-- (t3code's `markUserAction`).

local ds = require("@ds")
local Links = require("@ds/links")
local files = require("@app/screens/files/api")
local route = require("@app/screens/shell/route")
local boundary = require("@app/screens/shell/boundary")
local PanelState = require("@app/screens/panel/state")
local ChatLinks = require("@app/screens/chat/chat_links")
local MenuAt = require("@ds/menu_at")
local Cache = require("@app/screens/chat/links/cache")
local Find = require("@app/screens/chat/links/find")
local api = require("@app/screens/chat/links/api")
local Menu = require("@app/screens/chat/links/menu")
local Tip = require("@app/screens/chat/links/tip")
local Loopback = require("@app/screens/chat/links/loopback")

local M = {}

-- (Every web link of a localhost address goes through the gate, from here
-- on: ds/links asks it before any opener.)
Loopback.install()

export type Mods = { cmd: boolean?, alt: boolean?, shift: boolean?, ctrl: boolean?, meta: boolean? }

local BUSY_AFTER = 300
local GIVE_UP_AFTER = 2000

M.busy = ui.state("chat_links_busy", "")

-- Bumped by each click and by `cancel`: a click acts only while it is the
-- latest.
local intent = 0

ds.toast.action("chat_links.copy", function(text: any)
	Links.copy(tostring(text))
end)

local function base_name(path: string): string
	return string.match(path, "([^/]+)/*$") or path
end

local function say(title: any, tone: string, copy: string?)
	ds.toast.show {
		title = title,
		tone = tone :: any,
		action = if copy and Links.can_copy then { label = ui.t("chat.links.copy_path"), run = "chat_links.copy", value = copy } else nil,
	}
end

local function panel(): any
	return (boundary.load("@app/screens/panel"))
end

local function at_of(r: api.Resolution): any
	if not r.line then
		return nil
	end
	return { line = r.line, column = r.column, end_line = r.end_line }
end

-- Where the owner's files are, as `files.*` takes it.
local function target_of(ctx: any): files.Target
	return { chat = ctx.owner, device = ctx.device, root = ctx.root }
end

-- The chat whose panel the words open in: the owner's, or the one a lane is
-- a tab of.
local function panel_of(ctx: any): string
	return ctx.panel or ctx.owner
end

-- The same for a web link's browser tab (nil without a chat).
function M.web_owner(ctx: any): string?
	return if ctx then panel_of(ctx) else nil
end

-- A path of the owner's folder, whole (for the panel of another folder).
local function whole(ctx: any, path: string): string
	return `{(string.gsub(ctx.root or "", "/+$", ""))}/{path}`
end

-- What the owner's panel shows, as a word: it differs once the reader has
-- gone to another tab or opened another file in it.
local function stamp(ctx: any): string
	local k = PanelState.key(panel_of(ctx), nil)
	if not k then
		return ""
	end
	local s = PanelState.of(k)
	local shown = ""
	local active = if s.active then PanelState.find(k, s.active) else nil
	if active and active.kind == "files" then
		local ok, found = pcall(function(): any
			local Files: any = (boundary.load("@app/screens/files"))
			return if Files and Files.tab_file then (Files.tab_file :: any)(active.id) else nil
		end)
		if ok and type(found) == "string" then
			shown = found
		end
	end
	return `{s.active or ""}|{#s.tabs}|{shown}`
end

-- A file of this Mac in its default app (⌘) or Finder (⌥); `whole`: the path
-- is a whole one, outside the folder.
local function outside_app(ctx: any, path: string, whole: boolean, reveal: boolean)
	local call = if reveal then files.reveal else files.open_external
	call(target_of(ctx), path, if whole then true else nil):after(function() end, function()
		ds.toast.show {
			title = ui.t(if reveal then "files.workspace.not_revealed" else "files.workspace.not_opened", { name = base_name(path), platform = ds.Locale.platform() }),
			tone = "danger",
		}
	end)
end

local function open_host_file(ctx: any, r: api.Resolution, path_in: string?)
	local path = path_in or r.path :: string
	local host: any = panel()
	local open = if host then host.open_host_file else nil
	if not open then
		-- (A panel without the read-only tab: say where it is.)
		say(ui.t("chat.links.no_host_tab", { name = base_name(path) }), "warning", path)
		return
	end
	-- (This Mac as nil, never its id; `path` whole, `~` expanded: the host's.)
	open(panel_of(ctx), path, ctx.device, at_of(r))
end

local function open_chat(url: string)
	api.open_chat(url):after(function(word: any)
		if word == "other_workspace" then
			say(ui.t("chat.links.other_workspace"), "warning")
		elseif word == "unknown" or word == "not_ready" then
			say(ui.t("chat.links.chat_unavailable"), "warning")
		end
	end, function()
		say(ui.t("chat.links.chat_unavailable"), "warning")
	end)
end

function M.act(r: api.Resolution, ctx: any, mods: Mods?, raw: string?)
	local m = mods or {}
	local kind = r.kind
	local path = r.path
	-- (Only a Mac's own files go to its apps.)
	local here = ctx.here == true
	if (kind == "workspace_file" or kind == "outside_file") and path and here and m.cmd then
		outside_app(ctx, path, kind == "outside_file", false)
	elseif (kind == "workspace_file" or kind == "workspace_dir" or kind == "outside_file") and path and here and m.alt then
		outside_app(ctx, path, kind == "outside_file", true)
	elseif kind == "workspace_file" and path and ctx.in_panel == false then
		-- (The panel's Files read another folder: this one as it is, read-only.)
		open_host_file(ctx, r, whole(ctx, path))
	elseif kind == "workspace_file" and path then
		local host: any = panel()
		if host and host.open_file then
			(host.open_file :: any)(panel_of(ctx), path, route.project:peek(), at_of(r))
		end
	elseif kind == "workspace_dir" and path then
		local host: any = panel()
		if host and host.reveal_dir and ctx.in_panel ~= false then
			(host.reveal_dir :: any)(panel_of(ctx), path, route.project:peek())
		else
			say(ui.t("chat.links.folder_here", { name = base_name(path) }), "neutral", if ctx.in_panel == false then whole(ctx, path) else path)
		end
	elseif (kind == "outside_file" or kind == "remote_outside") and path then
		open_host_file(ctx, r)
	elseif kind == "chat" and raw then
		open_chat(raw)
	elseif kind == "web" and r.url then
		if string.match(r.url, "^zeron://") then
			-- (A route inside the app: not the web's to open.)
			Links.route(r.url)
		else
			Links.open(r.url, M.web_owner(ctx), mods)
		end
	elseif kind == "ambiguous" then
		-- (Which of them is the reader's to say: at the link, as its menu.)
		MenuAt.show_at_pointer(Menu.entries(r, ctx, raw or "", M.act, panel()))
	elseif kind == "missing" and r.pending then
		local name = base_name(ctx.root or "")
		-- (Find in files too: its own search may be ready.)
		Find.missing(ctx, raw or path or "", panel(), ui.t("chat.links.indexing", { root = if name ~= "" then name else raw or "" }))
	elseif kind == "missing" then
		Find.missing(ctx, raw or path or "", panel())
	else
		say(ui.t("chat.links.not_link"), "warning")
	end
end

function M.cancel()
	intent += 1
	M.busy:set("")
end

function M.open(target: string, ctx: any, mods: Mods?, source: string?)
	target = string.match(target, "^%s*(.-)%s*$") or target
	if target == "" then
		return
	end
	intent += 1
	local mine = intent
	M.busy:set("")
	-- A chat's own link needs no folder and no lookup.
	if ChatLinks.id_of(target) then
		open_chat(target)
		return
	end
	if not ctx then
		say(ui.t("chat.links.not_link"), "warning")
		return
	end
	local kept = stamp(ctx)
	local settled = false
	local stop_slow: (() -> ())?, stop_late: (() -> ())?
	local function finish()
		settled = true
		if stop_slow then
			stop_slow()
		end
		if stop_late then
			stop_late()
		end
		if M.busy:peek() == target then
			M.busy:set("")
		end
	end
	local function current(): boolean
		return intent == mine and stamp(ctx) == kept
	end
	local how = (source or "href") :: string
	-- (From the cache at once, with no wait to show.)
	local hit = Cache.get(ctx, target, how)
	if hit then
		M.act(hit, ctx, mods, target)
		return
	end
	stop_slow = ui.after(BUSY_AFTER, function()
		if not settled and intent == mine then
			M.busy:set(target)
		end
	end)
	stop_late = ui.after(GIVE_UP_AFTER, function()
		if settled then
			return
		end
		finish()
		-- (Not said to a reader who has moved on.)
		if current() then
			say(ui.t("chat.links.too_slow"), "warning")
		end
	end)
	Cache.resolve(ctx, target, how, function(r: api.Resolution)
		if settled then
			return
		end
		finish()
		if current() then
			M.act(r, ctx, mods, target)
		end
	end, function(message: string)
		if settled then
			return
		end
		finish()
		if not current() then
			return
		end
		if message == "offline" then
			say(ui.t("chat.links.offline", { name = target }), "danger", nil)
		else
			say(ui.t("files.workspace.not_opened", { name = target }), "danger")
		end
	end)
end

-- A link's context menu. Entries at once when the cache knows what it is
-- (a link hovered or clicked before), else a `Later` that asks the host.
function M.menu(target: string, ctx: any, source: string?): Links.Menu?
	target = string.match(target, "^%s*(.-)%s*$") or target
	-- (A `#section` of the document, a link with nothing in it: no menu.)
	if not ctx or target == "" or string.sub(target, 1, 1) == "#" then
		return nil
	end
	local how = source or "href"
	local function entries(r: api.Resolution): { Links.Entry }
		return Menu.entries(r, ctx, target, M.act, panel())
	end
	local hit = Cache.get(ctx, target, how)
	if hit then
		return entries(hit)
	end
	return {
		wait = function(done: ({ Links.Entry }?) -> ())
			Cache.resolve(ctx, target, how, function(r: api.Resolution)
				done(entries(r))
			end, function()
				-- (The device can't be reached: what is known without it.)
				done(Menu.entries({ kind = "not_link" }, ctx, target, M.act, panel()))
			end)
		end,
	}
end

-- A link's tooltip: a promise (`:after(on_text, on_error)`) of its text, nil
-- for none. A chat's is its title as the sessions list has it; the rest
-- wait for the host (the cache first). While it waits a view shows the
-- link as written.
function M.tip(target: string, ctx: any, source: string?, label: string?): any
	target = string.match(target, "^%s*(.-)%s*$") or target
	-- (A web link's is made of the link itself, and what is known of where
	-- its localhost goes: it needs no host.)
	if Links.web(target) and string.find(target, "^%a[%w+.%-]*://") then
		local extra = if Links.loopback(target) then Loopback.tip(target, M.web_owner(ctx)) else nil
		local text = Tip.web(target, label, extra)
		if not text then
			return nil
		end
		return {
			after = function(_self: any, ok: (text: string?) -> (), _fail: ((message: string) -> ())?)
				ok(text)
			end,
		}
	end
	if not ctx or target == "" or string.sub(target, 1, 1) == "#" then
		return nil
	end
	local chat = ChatLinks.chip_id(target)
	return {
		after = function(_self: any, ok: (text: string?) -> (), fail: ((message: string) -> ())?)
			if chat then
				ok(Tip.chat(chat))
				return
			end
			Cache.resolve(ctx, target, (source or "href") :: string, function(r: api.Resolution)
				ok(Tip.text(r, ctx, target))
			end, function(message: string)
				if fail then
					fail(message)
				end
			end)
		end,
	}
end

return M
