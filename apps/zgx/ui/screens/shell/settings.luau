-- Settings, in the main window's page: its pages listed at the left, the one open beside them (the route's `settings/:page`).

local motion = require("@ds/motion")
local control = require("@ds/control")
local ds = require("@ds")
local route = require("@app/screens/shell/route")

local M = {}

export type Page = {
	id: string,
	title: string,
	icon: string?,
	view: () -> Node,
	before: string?,
	private: boolean?,
	group: string?,
	tile: { label: string, hue: string? }?,
	-- Listed (and opened) only while it says so: a built-in plugin's page
	-- while the plugin is on. Read where it's listed, so the list follows.
	shown: (() -> boolean)?,
}

local order = ui.state("shell_settings_pages", {} :: { string })
local pages: { [string]: Page } = {}
M.pages = order

local extras: { [string]: () -> { Page } } = {}
local extra_names: { string } = {}

function M.extra(name: string, list: () -> { Page })
	if not extras[name] then
		table.insert(extra_names, name)
	end
	extras[name] = list
end

local function extra_pages(): { Page }
	local out: { Page } = {}
	for _, name in extra_names do
		for _, page in extras[name]() do
			table.insert(out, page)
		end
	end
	return out
end

local function listed(page: Page?): boolean
	return page ~= nil and (page.shown == nil or page.shown())
end

function M.page(id: string): Page?
	if pages[id] then
		return if listed(pages[id]) then pages[id] else nil
	end
	for _, page in extra_pages() do
		if page.id == id then
			return page
		end
	end
	return nil
end

local head: (() -> Node)? = nil
local replaces: (() -> boolean)? = nil
function M.head(build: () -> Node, opts: { replaces: (() -> boolean)? }?)
	head = build
	replaces = if opts then opts.replaces else nil
end

M.scroll = ui.state("shell_settings_scroll", 0)

function M.add(page: Page)
	pages[page.id] = page
	if table.find(order:peek(), page.id) then
		return
	end
	local ids = table.clone(order:peek())
	local at = if page.before then table.find(ids, page.before) else nil
	table.insert(ids, at or #ids + 1, page.id)
	order:set(ids)
end

-- The list's width (the sidebar's least), and the title bar's strip over
-- the window (Zeron's: the window's buttons sit in it).
local TITLE_H = require("@app/screens/chat/dock").TITLE_H
-- The group the pages that come and go list ahead of.
local EXTRAS_BEFORE = "Zeron"

M.add {
	id = "archived",
	title = "Archived",
	icon = "archive-minimalistic",
	group = "Workspace",
	view = function(): Node
		return require("@app/screens/settings/archived").view()
	end,
}

local BACK = "::back"

local TITLE_KEYS: { [string]: { string } } = {
	general = { "General", "settings.general.title" },
	appearance = { "Appearance", "settings.appearance.title" },
	activity = { "Activity", "settings.activity.title" },
	notifications = { "Notifications", "settings.notifications.title" },
	voice = { "Voice", "settings.voice.title" },
	files = { "Files", "settings.files.title" },
	browser = { "Browsing", "settings.browser.page_title" },
	browser_history = { "History", "settings.browser_history.title" },
	shortcuts = { "Shortcuts", "settings.shortcuts.title" },
	appshots = { "Appshots", "settings.appshots.title" },
	providers = { "Providers", "settings.providers.title" },
	mcp = { "MCP", "settings.mcp.title" },
	devices = { "Devices", "settings.devices.title" },
	projects = { "Projects", "settings.projects.title" },
	members = { "Members", "settings.members.title" },
	profile = { "Account", "settings.profile.title" },
	cloud = { "Cloud", "settings.cloud.title" },
	billing = { "Billing", "settings.billing.title" },
	about = { "About & updates", "settings.about.title" },
	archived = { "Archived", "settings.archived.title" },
	plugins = { "Plugins", "plugins.page.title" },
	themes = { "Themes", "themes.page.title" },
	templates = { "Templates", "templates.page.title" },
}
local GROUP_KEYS: { [string]: string } = {
	Personal = "settings.shell.group.personal",
	Browser = "settings.shell.group.browser",
	Devices = "settings.shell.group.devices",
	Organization = "settings.shell.group.organization",
	Workspace = "settings.shell.group.workspace",
	Cloud = "settings.shell.group.cloud",
	Customize = "settings.shell.group.customize",
	Plugins = "settings.shell.group.plugins",
}
local function title_of(id: string, title: string): string
	local known = TITLE_KEYS[id]
	return if known and known[1] == title then ui.t(known[2]):get() else title
end
local function group_of(group: string): string
	local key = GROUP_KEYS[group]
	return if key then ui.t(key):get() else group
end

function M.title_of(id: string, fallback: string?): string
	local page = M.page(id)
	return title_of(id, if page then page.title else (fallback or id))
end

function M.View(props: { inset: boolean?, collapsed: State<boolean>? }?): Node
	local inset = props ~= nil and props.inset == true
	local collapsed = if props then props.collapsed else nil
	local list_open = ui.use_state(if collapsed and collapsed:peek() then 0 else 1)
	if collapsed then
		local was = collapsed:peek()
		ui.effect(function()
			local now = collapsed:get()
			if now ~= was then
				was = now
				anime.animate(list_open, motion.params({
					value = if now then 0 else 1,
					duration = motion.sidebar.duration,
					ease = motion.sidebar.ease,
				}) :: any)
			end
		end)
	end
	local function list_w(): number
		local fit: any = require("@app/screens/shell/fit")
		local sidebar: any = require("@app/screens/shell/sidebar")
		return math.clamp(sidebar.width:get(), fit.SIDEBAR_MIN, fit.SIDEBAR_MAX)
	end
	local target = M.scroll:peek()
	local shown = ui.use_state(target)
	local settled = target <= 0
	local view = ui.ref()
	local function laid_out(h: number)
		if settled then
			return
		end
		shown:set(target)
		if h - (view.height or 0) >= target - 0.5 then
			settled = true
			M.scroll:set(target)
		end
	end
	local function scrolled(): boolean
		if not settled then
			settled = true
			M.scroll:set(shown:peek())
		end
		return false
	end
	ui.effect(function()
		local y = shown:get()
		if settled and math.abs(M.scroll:peek() - y) > 0.5 then
			M.scroll:set(y)
		end
	end)
	-- The page's width as laid out, for its gutters.
	local page_w = ui.use_state(0)
	ui.effect(function()
		local want = M.scroll:get()
		if settled and math.abs(want - shown:peek()) > 0.5 then
			shown:set(want)
		end
	end)
	return ui.row {
		id = "settings",
		w_full = true,
		h_full = true,
		min_h = 0,
		pl = if inset then ui.raw(1, "as far in as the sidebar") else nil,
		ui.div {
			id = "settings-nav",
			hook = "settings.nav",
			h_full = true,
			shrink = 0,
			relative = true,
			rounded = if inset then control.PANE.rounded else nil,
			border = if inset then control.PANE.border else nil,
			border_color = if inset then control.PANE.border_color else nil,
			border_over = if inset then true else nil,
			bg = if inset then "$zeron.inset.bg" else nil,
			border = if inset then 1 else nil,
			border_color = if inset then "$zeron.inset.edge" else nil,
			overflow = if inset then "hidden" else nil,
			w = if inset
				then function(): number
					return list_open:get() * list_w()
				end
				else nil,
			mr = if inset
				then function(): number
					return ui.raw(list_open:get() * 4, "the window's gap between cards, closing with the list")
				end
				else nil,
			hidden = if inset
				then function(): boolean
					return list_open:get() <= 0
				end
				else nil,
			ds.Settings.Nav {
				card = inset,
				value = ui.computed(function(): string?
					return route.current:get().page
				end) :: any,
				on_choose = function(id: string)
					if id == BACK then
						route.leave_settings()
					else
						M.scroll:set(0)
						route.settings(id)
					end
				end,
				width = require("@app/screens/shell/sidebar").width,
				min_w = require("@app/screens/shell/fit").SIDEBAR_MIN,
				max_w = require("@app/screens/shell/fit").SIDEBAR_MAX,
				top = if inset then nil else TITLE_H,
				lead = { { value = BACK, label = ui.t("settings.shell.back") :: any, icon = "arrow-left" } },
				items = function(): { any }
					local out: { any } = {}
					local grouped = false
					for _, id in order:get() do
						grouped = grouped or (pages[id] ~= nil and listed(pages[id]) and pages[id].group ~= nil)
					end
					if not grouped then
						table.insert(out, { heading = ui.t("settings.shell.heading"):get() })
					end
					local last: string? = nil
					local extras_in = false
					local function add_extras()
						if extras_in then
							return
						end
						extras_in = true
						for _, page in extra_pages() do
							if page.group and page.group ~= last then
								table.insert(out, { heading = group_of(page.group) })
							end
							last = page.group
							table.insert(out, { value = page.id, label = title_of(page.id, page.title), icon = page.icon, tile = page.tile, class = "settings-nav-row" })
						end
					end
					for _, id in order:get() do
						local page = pages[id]
						if page and listed(page) then
							if page.group == EXTRAS_BEFORE then
								add_extras()
							end
							if page.group and page.group ~= last then
								table.insert(out, { heading = group_of(page.group) })
							end
							last = page.group
							table.insert(out, { value = id, label = title_of(id, page.title), icon = page.icon, class = "settings-nav-row" })
						end
					end
					add_extras()
					return out
				end,
				head = if head then head() else nil,
				hide_rows = replaces,
				foot = ui.slot("settings.nav", { w_full = true, gap = "$zeron.list.gap" }),
				account = (function(): Node?
					local sidebar: any = require("@app/screens/shell/sidebar")
					if not sidebar.account then
						return nil
					end
					return ds.AccountRow {
						name = function(): string
							return sidebar.user().name
						end,
						id = function(): string?
							return sidebar.user().id
						end,
						avatar = function(): string?
							return (sidebar.user() :: any).avatar
						end,
						on_user = sidebar.account.on_user,
						user_open = sidebar.account.user_open,
						on_settings = sidebar.account.on_settings,
						settings_open = sidebar.account.settings_open,
					}
				end)(),
			},
			if inset then nil else ui.div { id = "settings-nav-drag", absolute = true, left = 0, right = 0, top = 0, h = TITLE_H, window_drag = true },
		},
		ui.column {
			grow = 1,
			min_w = 0,
			h_full = true,
			hidden = if inset
				then function(): boolean
					return (require("@app/screens/shell/view") :: any).expanded:get() == true
				end
				else nil,
			rounded = if inset then control.PANE.rounded else nil,
			bg = if inset then "$zeron.inset.bg" else nil,
			border = if inset then control.PANE.border else nil,
			border_color = if inset then control.PANE.border_color else nil,
			overflow = if inset then "hidden" else nil,
			if inset then nil else ui.div { id = "settings-drag", h = TITLE_H, w_full = true, shrink = 0, window_drag = true },
			ui.scroll {
				w_full = true,
				grow = 1,
				min_h = 0,
				fade = { 16, 16 },
				fade_overflow = true,
				offset = shown,
				ref = view,
				on_wheel = scrolled,
				ui.column {
					id = "settings-page",
					hook = "settings.page",
					on_resize = function(size)
						laid_out(size.h)
						if math.abs(page_w:peek() - size.w) >= 1 then
							page_w:set(size.w)
						end
					end,
					w_full = true,
					-- (A page's gutters, by how wide its card is: ds/layout.)
					px = function(): string
						return ds.page.gutter(page_w:get())
					end,
					pt = ds.page.top,
					pb = ds.page.bottom,
					items = "center",
					ui.presence(function(): string
						local id = route.current:get().page
						if id and M.page(id) then
							return id
						end
						for _, first in order:get() do
							if listed(pages[first]) then
								return first
							end
						end
						return ""
					end, function(id: string): Node
						if id == "" then
							return ui.div {}
						end
						local page = M.page(id) :: Page
						return ui.column {
							hook = if page.private then false else nil,
							w_full = true,
							items = "center",
							page.view(),
						}
					end, { w_full = true, items = "center" }),
				},
			},
		},
	}
end

return M
