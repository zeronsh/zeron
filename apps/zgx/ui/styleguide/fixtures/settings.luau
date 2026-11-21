--!strict
-- The one place the styleguide's Settings pages (Providers, Codex resets,
-- Add an agent, Plugins, Members, Profile) get their fake app: the real
-- screens (screens/settings/*, screens/plugins/page) run on it as they run
-- in the app, so what the gallery shows is what ships. What the engine
-- would answer is answered by ui/settings_stub.luau (and its registry and
-- Cloud stubs), with another cast than the tests': Mara of Halcyon Labs.
-- A page calls the one function for the state it shows (`providers("ready")`,
-- `members("loading")`...), which sets the stubs' model and publishes it as
-- the host would; nothing here draws a screen.
--
-- Nothing a click does leaves the gallery: opening a link, signing out in
-- the browser and the host's windows are the stub's (logged, not done), a
-- plugin's install and consent are answered here, and what's asked of the
-- engine ends where the stub says.
--
--   fixture.providers(mode)     "ready" | "signing_in" | "failed" |
--                               "looking" | "unavailable"
--   fixture.resets(mode)        Codex's resets: "limit" | "using" | "used" |
--                               "kept" | "failed" | "none"
--   fixture.registry(mode)      Add an agent: "ready" | "looking" |
--                               "unavailable" | "added" | "refused"
--   fixture.plugins(mode)       "ready" | "empty" | "loading" | "offline" |
--                               "setup"
--   fixture.members(mode)       "admin" | "member" | "loading" | "failed" |
--                               "list_failed" | "none"
--   fixture.profile(mode)       "card" | "no_card" | "signed_out"

local auth = require("@account/auth")
local agents = require("@account/agents")
local registry = require("@account/registry")
local sessions = require("@account/sessions")
local host = require("@app/screens/settings/host")
local store = require("@app/screens/settings/store")
local signing_keys = require("@app/screens/settings/signing_keys")
local plugins = require("@app/screens/plugins/state")
local stub = require("@app/settings_stub")

local M = {}

-- The real screens, loaded with the fixture (see demos/example_kit
-- `with_settings`) so what they keep reactive outlives any example.
M.screens = {
	providers = require("@app/screens/settings/providers"),
	add_agent = require("@app/screens/settings/add_agent"),
	plugins = require("@app/screens/plugins/page"),
	members = require("@app/screens/settings/members"),
	profile = require("@app/screens/settings/profile"),
}

local settled = stub.settled

-- A call still on its way, and one the engine can't answer.
local function pending(): any
	return { done = false, after = function() end }
end

-- What each call answers instead of the stub's, by name ("loading": never;
-- "failed"; "none": an empty list), while a state is shown.
local forced = ui.state("sg_settings_forced", {} :: { [string]: string })
local function force(calls: { [string]: string })
	forced:set(calls)
end

local function wrap(owner: any, field: string, name: string, none: any)
	local before = owner[field]
	owner[field] = function(...: any): any
		local how = forced:peek()[name]
		if how == "loading" then
			return pending()
		elseif how == "failed" then
			return settled(nil, "failed")
		elseif how == "none" then
			return settled(none)
		end
		return before(...)
	end
end

-- Who is who: Mara, an admin of Halcyon Labs, with her card.
local MARA_ID = "user_mara"
stub.cast {
	me = {
		first_name = "Mara",
		last_name = "Okafor",
		name = "Mara Okafor",
		email = "mara@halcyon.dev",
		title = "Staff engineer",
	},
	card = {
		username = "mara",
		first_name = "Mara",
		number = 1378,
		joined_on = "2026-10-30",
		badges = {},
		scene = 0,
		holo = "glyph",
		sky = 0,
	},
	username = "mara",
	org = "Halcyon Labs",
	role = "admin",
	members = {
		{
			id = "om_mara",
			name = "Mara Okafor",
			email = "mara@halcyon.dev",
			role = "admin",
			you = true,
			username = "mara",
			title = "Staff engineer",
		},
		{
			id = "om_theo",
			name = "Theo Lindqvist",
			email = "theo@halcyon.dev",
			role = "admin",
			title = "Engineering manager",
		},
		{ id = "om_priya", name = "Priya Raman", email = "priya@halcyon.dev", role = "member", title = "Designer" },
		{ id = "om_jonas", name = "Jonas Weber", email = "jonas@halcyon.dev", role = "member" },
		{ id = "om_ines", name = "Ines Duarte", email = "ines@halcyon.dev", role = "member", title = "Support" },
	},
	invitations = {
		{ id = "inv_sam", email = "sam@halcyon.dev", state = "pending", created_at = "2026-11-18T10:00:00Z" },
		{ id = "inv_lena", email = "lena@northwind.io", state = "expired", created_at = "2026-10-20T10:00:00Z" },
	},
}
wrap(host, "call", "account.members", {})
wrap(host, "call", "account.signing_keys", { keys = {}, new_keys = {} })
wrap(require("@account/api"), "orgs", "api.orgs", {})

-- Signed in as her, with two computers to choose between (the sessions the
-- window would have heard): once.
local seeded = false
local function sign_in()
	if auth.account:peek().state ~= "signed_in" then
		auth.account:set({
			state = "signed_in",
			env = "staging",
			user = { id = MARA_ID, email = "mara@halcyon.dev", first_name = "Mara" },
			organization_id = "org_1",
		} :: any)
	end
	if not seeded then
		seeded = true
		local now = table.clone(sessions.now:peek()) :: any
		now.state = "ready"
		now.here = "mac"
		now.devices = {
			{
				id = "mac",
				name = "Mara's MacBook Pro",
				platform = "macos",
				here = true,
				online = true,
				version = "0.3.12",
			},
			{ id = "box", name = "devbox", platform = "linux", here = false, online = true, version = "0.3.12" },
		}
		sessions.now:set(now)
	end
end

-- The account's own state, asked again as a page opens (the visits that ask
-- only once a visit don't, in a gallery that has no routes).
local function reload_account()
	store.load_me()
	store.load_card()
	store.load_org()
	signing_keys.load(true)
end

-- ---------------------------------------------------------------------
-- Providers
-- ---------------------------------------------------------------------

local NOW = os.time()
local DAY = 86400

local function account(
	id: string,
	email: string,
	plan: string,
	session: number,
	week: number,
	active: boolean,
	more: { [string]: any }?
): any
	local a: { [string]: any } = {
		id = id,
		email = email,
		plan = plan,
		session = session,
		week = week,
		active = active,
		session_resets = NOW + 2 * 3600,
		week_resets = NOW + 4 * DAY,
		switchable = true,
	}
	for k, v in more or {} do
		a[k] = v
	end
	return a
end

local function agent(id: string, name: string, mark: string?, accounts: { any }, more: { [string]: any }?): any
	local a: { [string]: any } = {
		id = id,
		name = name,
		mark = mark,
		installed = true,
		can_install = true,
		enabled = true,
		version = "1.0.0",
		installing = false,
		login = "idle",
		accounts = accounts,
	}
	for k, v in more or {} do
		a[k] = v
	end
	return a
end

local function codex_account(): any
	return account("cx1", "mara@halcyon.dev", "Plus", 1, 0.64, true, {
		banked = 2,
		-- Soonest to expire first, as the host sorts them.
		resets = {
			{ id = "c1", title = "Full reset (Weekly + 5 hr)", scope = "Week and session", expires = NOW + 2 * DAY },
			{ id = "c2", title = "Full reset (Weekly + 5 hr)", scope = "Week and session", expires = NOW + 10 * DAY },
		},
	})
end

-- The agents on this Mac, as the engine lists them.
local model: { any } = {}
local function reset_model()
	model = {
		agent("claude-code", "Claude Code", "claude", {
			account("cl1", "mara@halcyon.dev", "Max", 0.35, 0.52, true),
			account("cl2", "mara@personal.dev", "Pro", 0.8, 0.9, false),
		}, { version = "2.1.2", latest = "2.1.4" }),
		agent("codex", "Codex", "openai", { codex_account() }, { version = "0.58.0" }),
		agent("cursor", "Cursor", "cursor", {}, { installed = false, enabled = false, version = nil }),
		agent("opencode", "OpenCode", "opencode", {}, { installed = false, enabled = false, version = nil }),
	}
end
reset_model()

local function find(id: string): any
	for _, a in model do
		if a.id == id then
			return a
		end
	end
	return nil
end

local target: string? = nil
local looking = "ready"
local function publish()
	local list = {}
	for _, a in model do
		local item = table.clone(a)
		local accounts = {}
		for _, acc in a.accounts do
			local one = table.clone(acc)
			if acc.resets then
				one.resets = table.clone(acc.resets)
			end
			table.insert(accounts, one)
		end
		item.accounts = accounts
		table.insert(list, item)
	end
	-- Those added from the ACP registry, as the engine lists them among
	-- the agents (the registry stub's own).
	for _, r in registry.now:peek().agents do
		if r.added and not r.built_in then
			table.insert(list, {
				id = r.harness,
				name = r.name,
				registry = true,
				version = if r.added ~= "" then r.added else nil,
				latest = if r.added ~= "" and r.added ~= r.version then r.version else nil,
				icon = r.icon,
				installed = true,
				can_install = false,
				enabled = true,
				installing = false,
				login = "idle",
				accounts = {},
			})
		end
	end
	agents.now:set({ state = looking, list = if looking == "ready" then list else {}, target = target } :: any)
end

local agents_stub = agents :: any
local target_before = agents_stub.target
agents_stub.load = function()
	publish()
end
-- Another computer's agents are the stub's (one each); this one's are ours.
agents_stub.target = function(device: string?)
	target = device
	if device == nil then
		publish()
	else
		target_before(device)
	end
end
agents_stub.set_enabled = function(id: string, on: boolean)
	local a = find(id)
	if a then
		a.enabled = on
		publish()
	end
end
agents_stub.switch = function(id: string, account_id: string): any
	local a = find(id)
	if a then
		for _, acc in a.accounts do
			acc.active = acc.id == account_id
		end
		publish()
	end
	return settled(nil)
end
agents_stub.remove = function(id: string, account_id: string)
	local a = find(id)
	if a then
		local left = {}
		for _, acc in a.accounts do
			if acc.id ~= account_id then
				table.insert(left, acc)
			end
		end
		a.accounts = left
		publish()
	end
end
agents_stub.install = function(id: string)
	local a = find(id)
	if a then
		a.installing = true
		publish()
		ui.after(1500, function()
			a.installing = false
			a.installed = true
			a.enabled = true
			a.version = "1.0.0"
			publish()
		end)
	end
end
-- A sign-in under way on its agent's card (Claude's asks for a code pasted
-- back, the others wait on the browser); the code finishes it with an
-- account, Cancel gives it up, a failed one is let go.
agents_stub.sign_in = function(id: string)
	local a = find(id)
	if a then
		a.login = if id == "claude-code" then "code" else "waiting"
		publish()
	end
end
agents_stub.complete = function(id: string, _code: string)
	local a = find(id)
	if a then
		a.login = "idle"
		table.insert(a.accounts, account("new", "mara@work.example", "Max", 0.1, 0.2, false))
		publish()
	end
end
agents_stub.dismiss = function(id: string)
	local a = find(id)
	if a then
		a.login = "idle"
		publish()
	end
end
agents_stub.cancel = function(id: string)
	local a = find(id)
	if a then
		a.login = "idle"
		publish()
	end
end

-- Codex answering a reset: what it said lands on the account's row, as the
-- host publishes it (the limits started over: its windows at 0 and that
-- reset gone from the count).
local function codex(): any
	return model[2].accounts[1]
end
local function set_word(word: any)
	codex().reset = word
	publish()
end
agents_stub.use_reset = function(account_id: string, credit: string)
	local acc = codex()
	if account_id ~= acc.id then
		return
	end
	set_word { state = "using" }
	ui.after(1200, function()
		local left = {}
		for _, r in acc.resets do
			if r.id ~= credit then
				table.insert(left, r)
			end
		end
		acc.resets = left
		acc.banked = math.max(0, (acc.banked or 0) - 1)
		acc.session, acc.week = 0, 0
		set_word { state = "reset" }
	end)
end
agents_stub.dismiss_reset = function(account_id: string)
	if account_id == codex().id then
		set_word(nil)
	end
end

-- The registry as the Add an agent page sees it (see there).
local registry_mode = "ready"
local registry_stub = registry :: any
local registry_load_before = registry_stub.load
registry_stub.load = function(refresh: boolean?)
	registry_load_before(refresh)
	if registry_mode == "looking" or registry_mode == "unavailable" then
		registry.now:set_key({ "state" }, registry_mode)
	end
end
-- The Kimi CLI's download doesn't match the registry's checksum, as the
-- stub words it when asked to.
local refusing = false
local registry_add_before = registry_stub.add
registry_stub.add = function(id: string): any
	if refusing and id == "kimi" then
		return settled(nil, "Kimi CLI's download doesn't match the registry's checksum")
	end
	return registry_add_before(id)
end

function M.providers(mode: string)
	sign_in()
	target = nil
	reset_model()
	looking = if mode == "looking" or mode == "unavailable" then mode else "ready"
	if mode == "signing_in" then
		find("claude-code").login = "waiting"
	elseif mode == "failed" then
		find("codex").login = "failed"
		find("codex").login_note = "Codex didn't sign in: the browser window was closed before the sign-in finished."
	end
	registry_mode = "ready"
	refusing = false
	registry_stub.remove("kimi")
	registry_stub.load()
	publish()
	registry_stub.add("gemini")
end

function M.resets(mode: string)
	sign_in()
	target = nil
	reset_model()
	looking = "ready"
	local acc = codex()
	if mode == "none" then
		acc.banked, acc.resets = 0, {}
	elseif mode == "using" then
		acc.reset = { state = "using" }
	elseif mode == "used" then
		acc.session, acc.week, acc.banked = 0, 0, 1
		acc.resets = { acc.resets[2] }
		acc.reset = { state = "reset" }
	elseif mode == "kept" then
		acc.reset = { state = "nothing" }
		acc.session = 0.3
	elseif mode == "failed" then
		acc.reset = { state = "failed", why = "offline" }
	end
	registry_mode = "ready"
	registry_stub.load()
	publish()
end

-- ---------------------------------------------------------------------
-- Add an agent
-- ---------------------------------------------------------------------

function M.registry(mode: string)
	sign_in()
	target = nil
	reset_model()
	registry_mode = if mode == "looking" or mode == "unavailable" then mode else "ready"
	refusing = mode == "refused"
	-- (Added or not, for the pages that show one agent.)
	registry_stub.remove("gemini")
	registry_stub.remove("kimi")
	registry_stub.load()
	if mode == "added" then
		registry_stub.add("gemini")
	end
	publish()
end

-- ---------------------------------------------------------------------
-- Plugins
-- ---------------------------------------------------------------------

local function plugin(id: string, name: string, kind: string, status: string, more: { [string]: any }?): plugins.Item
	local p: { [string]: any } = {
		id = id,
		name = name,
		version = "1.0.0",
		description = `What {name} does.`,
		author = if kind == "verified" then { kind = kind, username = "ada" } else { kind = kind },
		status = status,
		permissions = { "ui.add" },
		allowed = if status == "on" or status == "off" then { "ui.add" } else {},
		ask = if status == "pending" then { "ui.add" } else {},
		hash = `{id}-1`,
		own = kind == "you",
	}
	for k, v in more or {} do
		p[k] = v
	end
	return p :: any
end

local plugins_list: { plugins.Item } = {}
local function reset_plugins()
	plugins_list = {
		plugin(
			"compact-sidebar",
			"Compact sidebar",
			"you",
			"on",
			{ description = "Folds the sidebar to its icons until the pointer is over it." }
		),
		plugin("focus", "Focus", "verified", "on", {
			version = "1.0.0",
			description = "Dims everything but the chat you are in.",
			source = { kind = "git", url = "https://github.com/ada/focus.git" },
			update = { version = "1.1.0", added = { "ui.replace" }, removed = {} },
		}),
		plugin("notes-tool", "Notes tool", "you", "off", { description = "A scratch pad in the panel." }),
		plugin("ping", "Ping", "unknown", "pending", {
			description = "Rings a bell when an agent is waiting for you.",
			permissions = { "devices" },
			ask = { "devices" },
			source = { kind = "link", url = "https://example.com/ping.zeron-plugin" },
		}),
		plugin("moodboard", "Moodboard", "unknown", "broken", {
			description = "Pins pictures from a chat to a board.",
			error = "Its manifest asks for a permission Zeron doesn't know: teleport",
		}),
	}
end
reset_plugins()

local plugins_mode = "ready"
local function publish_plugins()
	local list: { plugins.Item } = {}
	if plugins_mode == "ready" then
		for _, p in plugins_list do
			table.insert(list, table.clone(p))
		end
	end
	table.sort(list, function(a: plugins.Item, b: plugins.Item): boolean
		return a.name < b.name
	end)
	local state = if plugins_mode == "loading"
			or plugins_mode == "offline"
			or plugins_mode == "setup"
		then plugins_mode
		else "ready"
	plugins.now:set({
		state = state,
		dirs = {
			plugins = "~/Library/Application Support/Zeron/plugins",
			templates = "~/Library/Application Support/Zeron/templates",
		},
		list = list,
	} :: any)
end

local function find_plugin(id: string): (plugins.Item?, number?)
	for i, p in plugins_list do
		if p.id == id then
			return p, i
		end
	end
	return nil, nil
end

local plugins_stub = plugins :: any
plugins_stub.review = function(_id: string) end
plugins_stub.set_off = function(id: string, off: boolean): any
	local p = find_plugin(id)
	if p then
		p.status = if off then "off" else "on"
		publish_plugins()
	end
	return settled(nil)
end
plugins_stub.remove = function(id: string): any
	local _, i = find_plugin(id)
	if i then
		table.remove(plugins_list, i)
		publish_plugins()
	end
	return settled(nil)
end
plugins_stub.new_plugin = function(name: string): any
	table.insert(plugins_list, plugin("my-plugin", name, "you", "on"))
	publish_plugins()
	return settled("my-plugin")
end
plugins_stub.open_folder = function(_id: string?) end
plugins_stub.check_updates = function(_device: string?): any
	return nil
end
-- An install that the engine refuses, in its words.
plugins_stub.install = function(_from: any): any
	return settled(nil, "rate_limited: GitHub is turning away requests from this device for now")
end
plugins_stub.update = function(id: string): any
	local p = find_plugin(id)
	if p and p.update then
		p.version = p.update.version
		p.hash = `{id}-{p.version}`
		p.update = nil
		publish_plugins()
	end
	return nil
end
-- Another device's plugins: one list of its own, never loaded here.
plugins_stub.target = function(device: string?)
	if device == nil then
		plugins.remote:set({ state = "idle", list = {} } :: any)
		return
	end
	plugins.remote:set({
		device = device,
		state = "ready",
		list = {
			plugin("compact-sidebar", "Compact sidebar", "you", "on"),
			plugin("focus", "Focus", "verified", "off"),
		},
	} :: any)
end

function M.plugins(mode: string)
	sign_in()
	reset_plugins()
	plugins_stub.target(nil)
	plugins_mode = mode
	publish_plugins()
end

-- ---------------------------------------------------------------------
-- Members and Profile
-- ---------------------------------------------------------------------

function M.members(mode: string)
	sign_in()
	stub.cast { role = if mode == "member" then "member" else "admin" }
	local calls_forced: { [string]: string } = {}
	if mode == "loading" then
		calls_forced["api.orgs"] = "loading"
	elseif mode == "failed" then
		calls_forced["api.orgs"] = "failed"
	elseif mode == "list_failed" then
		calls_forced["account.members"] = "failed"
	elseif mode == "none" then
		calls_forced["api.orgs"] = "none"
	end
	force(calls_forced)
	store.forget()
	store.load_org()
end

function M.profile(mode: string)
	force {}
	if mode == "signed_out" then
		auth.account:set({ state = "signed_out", env = "staging" } :: any)
		store.forget()
		return
	end
	sign_in()
	stub.cast { username = if mode == "no_card" then false else "mara" }
	store.forget()
	reload_account()
end

return M
