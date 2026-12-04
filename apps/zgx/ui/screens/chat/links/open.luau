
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

Loopback.install()

export type Mods = { cmd: boolean?, alt: boolean?, shift: boolean?, ctrl: boolean?, meta: boolean? }

local BUSY_AFTER = 300
local GIVE_UP_AFTER = 2000

M.busy = ui.state("chat_links_busy", "")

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

local function target_of(ctx: any): files.Target
	return { chat = ctx.owner, device = ctx.device, root = ctx.root }
end

local function panel_of(ctx: any): string
	return ctx.panel or ctx.owner
end

function M.web_owner(ctx: any): string?
	return if ctx then panel_of(ctx) else nil
end

local function whole(ctx: any, path: string): string
	return `{(string.gsub(ctx.root or "", "/+$", ""))}/{path}`
end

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
		say(ui.t("chat.links.no_host_tab", { name = base_name(path) }), "warning", path)
		return
	end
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
	local here = ctx.here == true
	if (kind == "workspace_file" or kind == "outside_file") and path and here and m.cmd then
		outside_app(ctx, path, kind == "outside_file", false)
	elseif (kind == "workspace_file" or kind == "workspace_dir" or kind == "outside_file") and path and here and m.alt then
		outside_app(ctx, path, kind == "outside_file", true)
	elseif kind == "workspace_file" and path and ctx.in_panel == false then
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
			Links.route(r.url)
		else
			Links.open(r.url, M.web_owner(ctx), mods)
		end
	elseif kind == "ambiguous" then
		MenuAt.show_at_pointer(Menu.entries(r, ctx, raw or "", M.act, panel()))
	elseif kind == "missing" and r.pending then
		local name = base_name(ctx.root or "")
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

function M.menu(target: string, ctx: any, source: string?): Links.Menu?
	target = string.match(target, "^%s*(.-)%s*$") or target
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
				done(Menu.entries({ kind = "not_link" }, ctx, target, M.act, panel()))
			end)
		end,
	}
end

function M.tip(target: string, ctx: any, source: string?, label: string?): any
	target = string.match(target, "^%s*(.-)%s*$") or target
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
