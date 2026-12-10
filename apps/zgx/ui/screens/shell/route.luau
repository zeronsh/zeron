-- Where the main window is: a new chat (`home`), a session (`session/:id`) or a page of settings (`settings/:page`), in one `ui.router` with the history behind an

local sessions = require("@account/sessions")
local look = require("@app/screens/shell/project_look")
local plugins = require("@account/plugins")

local M = {}

export type Current = {
	name: string,
	project: string?,
	session: string?,
	page: string?,
	plugin: string?,
	orchestrator: string?,
	item: string?,
}
export type Project = { id: string, device: string?, path: string?, name: string? }
export type Session = { id: string, device: string?, cwd: string?, title: string?, project: string? }
export type Choice = { value: string, label: string, hue: string?, src: string?, emoji: string?, project: string? }

local ROUTES = {
	home = "/",
	session = "/session/:id",
	settings = "/settings/:page",
	plugin = "/plugin/:plugin/:page",
	control = "/control",
	capabilities = "/capabilities",
	capability = "/capabilities/:tab/:id",
	orchestrator = "/orchestrator/:id",
}
type Route = { name: string, params: { [string]: string }, path: string }
local router: any = nil
local made = ui.state("shell_route_made", 0)

-- An id in a path: what isn't a letter, a digit, - _ or . written as ~XX.
function M.escape(id: string): string
	return (
		string.gsub(id, "[^%w%-_%.]", function(c: string): string
			return string.format("~%02X", string.byte(c))
		end)
	)
end

function M.unescape(id: string): string
	return (
		string.gsub(id, "~(%x%x)", function(h: string): string
			return string.char(tonumber(h, 16) :: number)
		end)
	)
end

local function parse(path: string): Route
	local id = string.match(path, "^/session/([^/]+)$")
	if id then
		return { name = "session", params = { id = id }, path = path }
	end
	local page = string.match(path, "^/settings/([^/]+)$")
	if page then
		return { name = "settings", params = { page = page }, path = path }
	end
	local plugin, ppage = string.match(path, "^/plugin/([^/]+)/([^/]+)$")
	if plugin then
		return { name = "plugin", params = { plugin = plugin, page = ppage }, path = path }
	end
	if path == "/control" then
		return { name = "control", params = {}, path = path }
	end
	if path == "/capabilities" then
		return { name = "capabilities", params = {}, path = path }
	end
	local tab, item = string.match(path, "^/capabilities/([^/]+)/([^/]+)$")
	if tab then
		return { name = "capability", params = { tab = tab, id = item :: string }, path = path }
	end
	local orchestrator = string.match(path, "^/orchestrator/([^/]+)$")
	if orchestrator then
		return { name = "orchestrator", params = { id = orchestrator }, path = path }
	end
	return { name = "home", params = {}, path = "/" }
end
local last = ui.persist("shell_last_route", nil :: string?)
local function saved(): string?
	local p = last:peek()
	if type(p) ~= "string" then
		return nil
	end
	local r = parse(p)
	return if r.name == "settings" then nil else r.path
end
local start = ui.state("shell_launch_start", saved() or "")
local kept = ui.state("shell_route_path", if start:peek() ~= "" then start:peek() else "/")
local function here(): Route
	made:get()
	return if router then router.route:get() else parse(kept:get())
end
local function at(): Route
	return if router then router.route:peek() else parse(kept:peek())
end
type History = { entries: { string }, at: number }
local history = ui.state("shell_route_history", { entries = { kept:peek() }, at = 1 } :: History)
local HISTORY_MAX = 100
local replacing = false
local replaying = false

local function go(name: string, params: { [string]: string }?, replace: boolean?)
	if router then
		if replace then
			replacing = true
			router.replace(name, params)
		else
			router.navigate(name, params)
		end
		return
	end
	local path = (ROUTES :: any)[name] :: string
	for k, v in params or {} do
		path = string.gsub(path, `:{k}`, v)
	end
	kept:set(path)
end

function M.make()
	local h = history:peek()
	local entries = h.entries
	if #entries == 0 or entries[h.at] ~= kept:peek() then
		entries, h = { kept:peek() }, { entries = { kept:peek() }, at = 1 }
		history:set(h)
	end
	router = ui.router {
		routes = ROUTES,
		initial = entries[1],
		scheme = "zeron",
		history = math.huge,
	}
	replaying = true
	ui.batch(function()
		for i = 2, #entries do
			router.open(entries[i])
		end
		for _ = h.at + 1, #entries do
			router.back()
		end
	end)
	replaying = false
	made:set(made:peek() + 1)
end
ui.effect(function()
	local path = here().path
	if not router or replaying then
		return
	end
	local h = history:peek()
	local entries, at = table.clone(h.entries), h.at
	if entries[at] == path then
		return
	end
	if replacing then
		replacing = false
		entries[at] = path
	elseif at > 1 and entries[at - 1] == path and router.can_forward:peek() then
		at -= 1
	elseif at < #entries and entries[at + 1] == path then
		at += 1
	else
		for i = #entries, at + 1, -1 do
			table.remove(entries, i)
		end
		table.insert(entries, path)
		at = #entries
		while #entries > HISTORY_MAX do
			table.remove(entries, 1)
			at -= 1
		end
	end
	history:set({ entries = entries, at = at })
end)
ui.effect(function()
	local path = here().path
	if kept:peek() ~= path then
		kept:set(path)
	end
end)
function M.can_back(): boolean
	made:get()
	return router ~= nil and router.can_back:get()
end
function M.can_forward(): boolean
	made:get()
	return router ~= nil and router.can_forward:get()
end

local chosen = ui.persist("shell_project", nil :: string?)

local function same(a: any, b: any): boolean
	if type(a) ~= "table" or type(b) ~= "table" then
		return a == b
	end
	for k, v in a do
		if not same(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end
local function steady<T>(f: () -> T): any
	local last: any = nil
	return ui.computed(function(): T
		local next = f()
		if last ~= nil and same(last, next) then
			return last
		end
		last = next
		return next
	end)
end

local function chat_of(id: string?): sessions.Chat?
	if not id then
		return nil
	end
	local now = sessions.now:get()
	for _, c in now.chats do
		if c.id == id then
			return c
		end
	end
	for _, c in now.archived or {} do
		if c.id == id then
			return c
		end
	end
	-- A chat under another, opened as a chat of its own: an orchestrator's
	-- crew thread (from the Control room, a crew card, a crew update), a
	-- side chat. It works where its parent does unless it says otherwise.
	-- (Orchestrators' alone: off, a chat under another isn't one to open.)
	if not plugins.on("orchestrators") then
		return nil
	end
	for parent_id, kids in now.children or {} do
		for _, k in kids do
			if k.id == id then
				local c: any = table.clone(k)
				if c.project == nil then
					for _, p in now.chats do
						if p.id == parent_id then
							c.project = p.project
						end
					end
				end
				return c
			end
		end
	end
	return nil
end
local function project_of(id: string?): sessions.Project?
	if not id or id == "none" then
		return nil
	end
	for _, p in sessions.projects:get() do
		if p.id == id then
			return p
		end
	end
	return nil
end

M.find_chat = chat_of

local where = steady(function(): Current
	local r = here()
	if r.name == "session" then
		local c = chat_of(r.params.id)
		return { name = "session", session = r.params.id, project = if c then c.project else nil }
	elseif r.name == "settings" then
		return { name = "settings", page = r.params.page }
	elseif r.name == "plugin" then
		return { name = "plugin", plugin = r.params.plugin, page = r.params.page }
	elseif r.name == "control" and plugins.on("orchestrators") then
		return { name = "control" }
	elseif r.name == "capabilities" then
		return { name = "capabilities" }
	elseif r.name == "capability" then
		return { name = "capabilities", page = r.params.tab, item = M.unescape(r.params.id) }
	elseif r.name == "orchestrator" and plugins.on("orchestrators") then
		-- (A bot's page is its chat: an address from before, shown as one.)
		local c = chat_of(r.params.id)
		return { name = "session", session = r.params.id, project = if c then c.project else nil }
	end
	local p = chosen:get()
	if p and p ~= "none" and sessions.state:get() == "ready" and not project_of(p) then
		p = nil
	end
	return { name = "home", project = p }
end)
M.current = where

local held = ui.state("shell_chat_route", { name = "home" } :: Current)
ui.effect(function()
	local now = where:get()
	if now.name ~= "settings" and not same(now, held:peek()) then
		held:set(now)
	end
end)
M.chat = steady(function(): Current
	local now = where:get()
	if now.name ~= "settings" then
		return now
	end
	return held:get()
end)

M.page = steady(function(): { plugin: string, id: string }?
	local c = M.chat:get()
	if c.name ~= "plugin" or not c.plugin or not c.page then
		return nil
	end
	return { plugin = c.plugin, id = c.page }
end)

M.new_chat_project = ui.state("shell_new_chat_project", nil :: string?)
M.project = steady(function(): Project?
	local c = M.chat:get()
	local p = project_of(if c.name == "home" then (M.new_chat_project:get() or c.project) else c.project)
	if not p then
		return nil
	end
	return { id = p.id, device = p.device, path = p.path, name = p.name }
end)

M.session = steady(function(): Session?
	local c = chat_of(M.chat:get().session)
	if not c then
		return nil
	end
	return { id = c.id, device = c.device, cwd = c.cwd, title = c.title, project = c.project }
end)

M.device = steady(function(): string?
	local s = M.session:get()
	if s and s.device then
		return s.device
	end
	local p = M.project:get()
	if p and p.device then
		return p.device
	end
	return sessions.here:get()
end)

M.needs_project = ui.computed(function(): boolean
	return sessions.state:get() == "ready" and #sessions.projects:get() == 0 and M.chat:get().name == "home" and chosen:get() ~= "none"
end)

M.hue = look.hue
M.look = look.by_id

M.projects = steady(function(): { Choice }
	local out: { Choice } = {}
	for _, p in sessions.projects:get() do
		local l = look.of(p)
		table.insert(out, { value = p.id, label = p.name, hue = l.hue, src = l.src, emoji = l.emoji, project = p.id })
	end
	return out
end)

export type Focus = { session: string, message: string, seq: number }
M.focus = ui.state("shell_route_focus", nil :: Focus?)

M.opening = nil :: ((id: string) -> ())?

-- To session `id`; with `message` (a message's id: an ask's turn, the
-- message that asked), at that message, lit a moment. The session already
-- open, it only goes there.
function M.open_session(id: string, opts: { message: string? }?)
	local message = if opts then opts.message else nil
	local function ask()
		if message and message ~= "" then
			local was = M.focus:peek()
			M.focus:set({ session = id, message = message, seq = (if was then was.seq else 0) + 1 })
		end
	end
	local r = at()
	if r.name == "session" and r.params.id == id then
		ask()
		return
	end
	local opening = M.opening
	-- (The message asked, the chat shown and the route, in one step.)
	ui.batch(function()
		ask()
		if opening then
			opening(id)
		end
		go("session", { id = id })
	end)
end

M.launched = ui.state("shell_launch_opened", false)
local GRACE_MS = 2000
local awaiting = ui.state("shell_launch_awaiting", false)
local given_up = ui.state("shell_launch_given_up", false)
ui.effect(function()
	if awaiting:get() and not given_up:peek() then
		ui.after(GRACE_MS, function()
			given_up:set(true)
		end)
	end
end)
ui.effect(function()
	local now = sessions.now:get()
	local late = given_up:get()
	if M.launched:peek() then
		return
	end
	if now.state ~= "ready" then
		return
	end
	local from = start:peek()
	if at().path ~= (if from ~= "" then from else "/") then
		M.launched:set(true)
		return
	end
	local r = parse(from)
	if from ~= "" and r.name ~= "session" then
		M.launched:set(true)
		return
	end
	if r.name == "session" then
		local id = r.params.id
		for _, c in now.chats do
			if c.id == id then
				M.launched:set(true)
				return
			end
		end
		local archived = false
		for _, c in now.archived or {} do
			if c.id == id then
				archived = true
			end
		end
		if not archived and not late then
			if not awaiting:peek() then
				awaiting:set(true)
			end
			return
		end
	end
	M.launched:set(true)
	local latest: sessions.Chat? = nil
	for _, c in now.chats do
		if latest == nil or c.updated > (latest :: sessions.Chat).updated then
			latest = c
		end
	end
	if latest then
		go("session", { id = latest.id }, true)
	elseif r.name == "session" then
		go("home", nil, true)
	end
end)
ui.effect(function()
	local r = here()
	if not M.launched:get() or r.name == "settings" then
		return
	end
	if last:peek() ~= r.path then
		last:set(r.path)
	end
end)

local settings_page = ui.persist("shell_settings_page", nil :: string?)
ui.effect(function()
	local r = here()
	local page: string = r.params.page
	if r.name ~= "settings" or page == "profile" then
		return
	end
	if settings_page:peek() ~= page then
		settings_page:set(page)
	end
end)

M.device_pick = ui.state("shell_device_pick", nil :: { device: string }?)
M.project_pick = ui.state("shell_project_pick", nil :: { project: string? }?)
function M.take_project(): { project: string? }?
	local pick = M.project_pick:peek()
	if pick then
		M.project_pick:set(nil)
	end
	return pick
end
local keys_kept = false
function M.keep_keys()
	keys_kept = true
	ui.after(0, function()
		keys_kept = false
	end)
end
function M.take_keys_kept(): boolean
	local kept = keys_kept
	keys_kept = false
	return kept
end
function M.take_device(): string?
	local pick = M.device_pick:peek()
	if pick then
		M.device_pick:set(nil)
		return pick.device
	end
	return nil
end

local function placed(project: string?, device: string): (string?, string)
	local now = sessions.now:peek()
	for _, d in now.devices do
		if d.id == device and d.cloud then
			return project, "cloud"
		end
	end
	local p = project_of(project)
	if p == nil or p.device == device then
		return project, device
	end
	local named: sessions.Project? = nil
	for _, q in now.projects do
		if q.device == device then
			if p.repository and q.repository == p.repository then
				return q.id, device
			elseif p.github and q.github == p.github then
				return q.id, device
			elseif q.name == p.name or q.path == p.path then
				named = named or q
			end
		end
	end
	return if named then named.id else nil, device
end

local narrowed_to: () -> string? = function(): string?
	return nil
end
function M.narrowed_project(get: () -> string?)
	narrowed_to = get
end

local last_chat = ui.state("shell_last_chat", nil :: string?)
ui.effect(function()
	local c = M.chat:get()
	if c.name == "session" and c.session and c.session ~= last_chat:peek() then
		last_chat:set(c.session)
	end
end)

function M.new_chat(project: string?, device: string?)
	if project == nil and device == nil then
		project = narrowed_to()
		if project == nil then
			local c = chat_of(last_chat:peek())
			if c and c.device then
				project, device = c.project or "none", c.device
			end
		end
	end
	last_chat:set(nil)
	local on: string? = nil
	local unchosen = false
	if device then
		local asked = project
		project, on = placed(project, device)
		unchosen = asked ~= nil and project == nil
	end
	ui.batch(function()
		if project then
			chosen:set(project)
		elseif unchosen then
			chosen:set(nil)
		end
		if project or unchosen then
			M.project_pick:set({ project = project })
		end
		if on then
			M.device_pick:set({ device = on })
		end
		if at().name ~= "home" then
			go("home")
		end
	end)
end

function M.choose_project(id: string?)
	chosen:set(id)
end

local function reopened(): string
	local list: any = (require :: any)("@app/screens/shell/settings")
	local shown = settings_page:peek()
	return if shown and list.page(shown) then shown else "general"
end

function M.settings(page: string?)
	local r = at()
	local to = page or (if r.name == "settings" then r.params.page else nil) or reopened()
	if r.name == "settings" then
		if r.params.page ~= to then
			go("settings", { page = to }, true)
		end
		return
	end
	go("settings", { page = to })
end

local link = ui.shared("app.link", { seq = 0 } :: { seq: number, chat: string?, settings: string? })
local followed = ui.state("shell_link_followed", 0)
ui.effect(function()
	local l = link:get()
	if l.seq == 0 or l.seq == followed:peek() then
		return
	end
	followed:set(l.seq)
	if l.chat then
		M.open_session(l.chat)
	elseif l.settings then
		M.settings(l.settings)
	end
end)

function M.plugin_page(plugin: string, page: string)
	local r = at()
	if r.name == "plugin" then
		if r.params.plugin ~= plugin or r.params.page ~= page then
			go("plugin", { plugin = plugin, page = page }, true)
		end
		return
	end
	go("plugin", { plugin = plugin, page = page })
end

local OWN_PAGES: { [string]: boolean } =
	{ plugin = true, control = true, capabilities = true, capability = true }
function M.own_page(name: string?): boolean
	return name ~= nil and OWN_PAGES[name] == true
end

function M.control()
	if not plugins.on("orchestrators") then
		return
	end
	if at().name ~= "control" then
		go("control")
	end
end

-- What chats and bots can reach (connectors, skills, plugins) and where:
-- everyone's, not behind Orchestrators.
function M.capabilities()
	if at().name ~= "capabilities" then
		go("capabilities")
	end
end

-- An item's own page within Capabilities (`/capabilities/<tab>/<id>`), and
-- the way back to the list: back through the history when the list is what's
-- behind, else to it.
function M.capability(tab: string, id: string)
	local r = at()
	local esc = M.escape(id)
	if r.name == "capability" and r.params.tab == tab and r.params.id == esc then
		return
	end
	go("capability", { tab = tab, id = esc })
end

function M.capabilities_back()
	local h = history:peek()
	if router and router.can_back:peek() and h.entries[h.at - 1] == ROUTES.capabilities then
		router.back()
		return
	end
	go("capabilities")
end

function M.orchestrator(id: string)
	if not plugins.on("orchestrators") then
		return
	end
	-- (Its page is its chat, the session page: its head and its panel's
	-- tabs are what make it a bot's.)
	M.open_session(id)
end

function M.leave_settings()
	if at().name ~= "settings" then
		return
	end
	if router and router.can_back:peek() then
		router.back()
		return
	end
	local c = M.chat:peek()
	if c.name == "session" and c.session then
		go("session", { id = c.session })
	else
		go("home")
	end
end

function M.back()
	if router then
		router.back()
	end
end

function M.forward()
	if router then
		router.forward()
	end
end

function M.aux_click(e: { button: any }): boolean
	if e.button == 4 then
		M.back()
		return true
	elseif e.button == 5 then
		M.forward()
		return true
	end
	return false
end

return M
