-- Settings' pages: General, Appearance, Notifications and Profile (yours, your account included); Providers (this Mac's agents), Devices and Projects (the folders

local settings = require("@app/screens/shell/settings")
local route = require("@app/screens/shell/route")
local auth = require("@account/auth")
local search = require("@app/screens/settings/search")
local store = require("@app/screens/settings/store")
require("@app/screens/settings/chimes")

local general = require("@app/screens/settings/general")
local appearance = require("@app/screens/settings/appearance")
local activity_page = require("@app/screens/settings/activity")
local notifications = require("@app/screens/settings/notifications")
local profile = require("@app/screens/settings/profile")
local providers = require("@app/screens/settings/providers")
local mcp_page = require("@app/screens/settings/mcp")
local devices = require("@app/screens/settings/devices")
local projects_page = require("@app/screens/settings/projects")
local files = require("@app/screens/settings/files")
local browser = require("@app/screens/settings/browser")
local browser_history = require("@app/screens/settings/browser_history")
local shortcuts = require("@app/screens/settings/shortcuts")
local voice = require("@app/screens/settings/voice")
local appshots = require("@app/screens/settings/appshots")
local members = require("@app/screens/settings/members")
local about = require("@app/screens/settings/about")
local cloud_page = require("@app/screens/settings/cloud")
local billing_page = require("@app/screens/settings/billing")
local cloud = require("@account/cloud")
local plugins = require("@account/plugins")

type Module = { ID: string, TITLE: string, view: () -> Node }

local function ahead(): string
	for _, id in settings.pages:peek() do
		if id == "plugins" or id == "archived" then
			return id
		end
	end
	return "archived"
end

local function add(m: Module, icon: string, group: string, private: boolean?)
	settings.add {
		id = m.ID,
		title = m.TITLE,
		icon = icon,
		group = group,
		view = m.view,
		before = ahead(),
		private = private,
	}
end

add(general, "settings-minimalistic", "Personal")
add(appearance, "tuning", "Personal")
add(activity_page, "inbox", "Personal")
-- Orchestration: Orchestrators' (its `settings_page`), listed and its
-- module loaded only while it's on.
local function orchestrators_on(): boolean
	return plugins.on("orchestrators")
end
settings.add {
	id = "orchestration",
	title = "Orchestration",
	icon = "users-group-rounded",
	group = "Personal",
	view = function(): Node
		return plugins.module("orchestrators").settings_page.view()
	end,
	before = ahead(),
	shown = orchestrators_on,
}
add(notifications, "bell", "Personal")
add(voice, "microphone", "Personal")
add(files, "folder", "Personal")
add(shortcuts, "keyboard", "Personal")
add(appshots, "gallery", "Personal")
add(profile, "user-rounded", "Personal")
add(browser, "global", "Browser")
add(browser_history, "clock-circle", "Browser")
add(providers, "widget", "Devices")
add(mcp_page, "remote-server", "Devices", true)
add(devices, "laptop", "Devices")
add(projects_page, "folder-with-files", "Devices")
add(members, "users-group-rounded", "Organization")
settings.add {
	id = about.ID,
	title = about.TITLE,
	icon = "info-square",
	group = "Zeron",
	view = about.view,
}

settings.extra("cloud", function(): { any }
	if not cloud.offered() then
		return {}
	end
	return {
		{ id = cloud_page.ID, title = cloud_page.TITLE, icon = "cloud", group = "Cloud", view = cloud_page.view, private = true },
		{ id = billing_page.ID, title = billing_page.TITLE, icon = "wallet", group = "Cloud", view = billing_page.view, private = true },
	}
end)
ui.effect(function()
	if cloud.offered() then
		search.index(cloud_page.ID, ui.t("settings.cloud.title"), cloud_page.TERMS, cloud_page.ROWS)
		search.index(billing_page.ID, ui.t("settings.billing.title"), billing_page.TERMS, billing_page.ROWS)
	else
		search.unindex(cloud_page.ID)
		search.unindex(billing_page.ID)
	end
end)
ui.effect(function()
	local orch = plugins.module("orchestrators")
	if orch then
		orch.settings_page.index()
	else
		search.unindex("orchestration")
	end
end)
local cloud_for = ui.state("settings_cloud_for", "")
ui.effect(function()
	local u = auth.user:get()
	if auth.state:get() == "signed_in" and u then
		if cloud_for:peek() ~= u.id or cloud.now:peek().phase == "unknown" then
			cloud_for:set(u.id)
			cloud.load()
		end
	elseif cloud_for:peek() ~= "" then
		cloud_for:set("")
		cloud.forget()
	end
end)

settings.head(search.Field, {
	replaces = function(): boolean
		return search.query:get() ~= ""
	end,
})

ui.effect(function()
	local r = route.current:get()
	if r.name == "settings" and r.page == "account" then
		search.open({ page = "profile", key = "email", title = "", where = "", score = 0 })
	end
end)

local asked_me = ui.state("settings_me_asked_for", "")
ui.effect(function()
	local u = auth.user:get()
	if u and asked_me:peek() ~= u.id then
		asked_me:set(u.id)
		store.load_me()
	end
end)

ui.effect(function()
	if auth.state:get() == "signed_out" then
		store.forget()
	end
end)

return {}
