-- The styleguide's Setup pages show the real steps (screens/onboarding/*),
-- fed by a made-up app. This module is the only place that app lives:
-- what Zeron answers (account/api), GitHub and the agents as the engine
-- would report them (account/github, account/agents), the onboarding state
-- a step reads, and the side effects neutered, so a page is the step as it
-- ships, and follows every change to it.
--
--   fixture.stage { states = …, state = shown, key = …, scene = function() … end, screen = function(scene) … end }
--
-- How it stays out of the rest of the gallery and of the app:
-- - The stubs answer only while a Setup page is mounted (`active`); at any
--   other time each calls whatever was there before it (the real host
--   call, or another fixture's stub). Each page re-asserts them as it
--   mounts (`ensure`), so a stub installed later doesn't reach the real
--   account from here (a username claimed, an organization made).
-- - What would leave the page is noted instead (`M.went`, shown under the
--   window): moving between steps, finishing setup (`app.open_main`),
--   signing out, working in an organization. Those write persisted state
--   (`last_org`, `onboarding_done`) that the app, sharing the gallery's
--   app id, would read on its next launch.
-- - Make it yours takes its three choices as props (the app's settings
--   when left out): its page passes `M.look`, this page's own states, so
--   its choices stay in its window.
-- - A step's field is its own `ui.use_state`: no prop seeds it. While the
--   step is built, ds.TextField and ds.TokenField are wrapped to fill the
--   first field with the scene's `seed` (each state shows a name typed),
--   and put back as soon as the step returns.
-- - Module state is the module's own (onboarding/state's `step` is not the
--   gallery's), and `onboarding.*` shared states are only read. GitHub's and
--   the agents' shared states are set for the page and put back on leaving
--   it, unless the host has published since.
--
-- Still real, on a click only: Your card's Share on X opens X's draft in the
-- browser and Copy link writes the clipboard (`ui.invoke` and
-- `ui.clipboard` are read-only globals, out of a fixture's reach).

local ds = require("@ds")
local kit = require("@demos/example_kit")
local look = require("@ds/look")
local api = require("@account/api")
local auth = require("@account/auth")
local github = require("@account/github")
local agents = require("@account/agents")
local state = require("@screens/onboarding/state")
local actions = require("@screens/onboarding/actions")

local M = {}

M.state = state
M.actions = actions

-- A reply from Zeron: a `value`, a failure's `word`, or none yet
-- (`wait`), after `ms` if given.
export type Reply = { value: any?, word: string?, wait: boolean?, ms: number? }
export type Answer = Reply | (...any) -> Reply

-- What Zeron answers, by call (account/api's).
export type Zeron = {
	username: Answer?,
	check: Answer?,
	claim: Answer?,
	card: Answer?,
	orgs: Answer?,
	create_org: Answer?,
	choose_org: Answer?,
	invite: Answer?,
	onboarding: Answer?,
	onboarded: Answer?,
}

-- What a page's window holds: the step, on which way through, and the app
-- round it.
export type Scene = {
	step: state.Step,
	path: state.Path?,
	-- Someone who already had Zeron (state.WELCOME's way through).
	welcome: boolean?,
	-- The step's field as it opens: a name, or a list of addresses.
	seed: any?,
	zeron: Zeron?,
	-- The organization worked in, if any.
	org: { name: string, admin: boolean }?,
	invited: { string }?,
	-- The card already had (a claim a moment ago).
	card: api.Card?,
	github: github.Now?,
	agents: { any }?,
	agents_state: string?,
}

-- The card a claim deals, and the one asked for (made up).
M.CARD = {
	username = "mara",
	first_name = "Mara",
	number = 1378,
	joined_on = "2026-10-30",
	badges = {},
	scene = 2,
	holo = "glyph",
	sky = 0,
} :: api.Card

-- Usernames already spoken for, as Zeron would answer them.
local TAKEN: { [string]: string } = {
	theo = "taken",
	priya = "taken",
	ada = "taken",
	admin = "reserved",
	zeron = "reserved",
	support = "reserved",
}

local DEFAULT: Zeron = {
	username = { value = nil },
	check = function(name: string): Reply
		local why = TAKEN[name]
		return { value = if why then { available = false, reason = why } else { available = true } }
	end,
	claim = { value = M.CARD, ms = 500 },
	card = { value = M.CARD },
	orgs = { value = {} },
	create_org = { value = { organization_id = "org_halcyon" }, ms = 500 },
	choose_org = { value = true },
	invite = function(_org: string, emails: { string }): Reply
		return { value = { sent = table.clone(emails), failed = {} }, ms = 500 }
	end,
	onboarding = { value = {} },
	onboarded = { value = true },
}

-- The scene the window shows (set as it's built), read by the stubs when
-- the step calls them.
local current: Scene = { step = "signin" }
-- Setup pages mounted: the stubs answer only while there is one.
local active = 0

-- What the step last asked of the app beyond itself, in its words.
M.went = ui.state("setup_fixture_went", "")
local function went(what: string)
	local before = M.went:peek()
	M.went:set(if before == "" then what else `{before} Then {what}`)
end

-- A callback that notes what the app would do.
function M.note(what: string): (...any) -> ()
	return function(...: any)
		went(what)
	end
end

-- A promise as the host's `:after(on_value, on_error)` takes it.
local function settle(r: Reply): any
	local p = {}
	function p.after(_self: any, ok: ((any) -> ())?, bad: ((any) -> ())?)
		if r.wait then
			return
		end
		local function go()
			if r.word then
				if bad then
					bad { message = r.word }
				end
			elseif ok then
				ok(r.value)
			end
		end
		if r.ms then
			ui.after(r.ms, go)
		else
			go()
		end
	end
	return p
end

local function answer(name: string, ...: any): any
	local z = (current.zeron or {}) :: any
	local a: any = z[name]
	if a == nil then
		a = (DEFAULT :: any)[name]
	end
	if type(a) == "function" then
		local call: (...any) -> Reply = a
		return settle(call(...))
	end
	return settle(a :: Reply)
end

-- Stubs, each installed over whatever was there, answering only while a
-- Setup page is mounted.
type Stub = { module: any, name: string, fake: (...any) -> ...any, installed: any }
local stubs: { Stub } = {}

local function install(s: Stub)
	local before = s.module[s.name]
	local fake = s.fake
	s.installed = function(...: any): ...any
		if active > 0 then
			return fake(...)
		end
		return before(...)
	end
	s.module[s.name] = s.installed
end

local function stub(module: any, name: string, fake: (...any) -> ...any)
	local s: Stub = { module = module, name = name, fake = fake, installed = nil }
	install(s)
	table.insert(stubs, s)
end

-- Every stub ours again (another fixture may have put its own over one).
local function ensure()
	for _, s in stubs do
		if s.module[s.name] ~= s.installed then
			install(s)
		end
	end
end

-- Zeron.
for _, name in
	{ "username", "check", "claim", "card", "orgs", "create_org", "choose_org", "invite", "onboarding", "onboarded" }
do
	stub(api, name, function(...: any): any
		return answer(name, ...)
	end)
end

-- Signing out, finishing, and moving between steps leave the page: noted.
stub(auth, "sign_out", function(_done: any)
	went("auth.sign_out(): the account signs out, and setup goes back to Sign in.")
end)
stub(actions, "next", function()
	went("actions.next(): on to the next step of the way through.")
end)
stub(actions, "back", function()
	went("actions.back(): back to the step before.")
end)
stub(actions, "go", function(step: string)
	went(`actions.go("{step}")`)
end)
stub(actions, "finish", function()
	went("actions.finish(): setup's window gives way to Zeron's main window (app.open_main).")
end)
stub(actions, "signed_out", function()
	went("actions.signed_out(): the session went; back to Sign in.")
end)
stub(actions, "work_in", function(org: any)
	went(`actions.work_in({org.name}): works in the organization already had, and passes over naming one.`)
end)
stub(actions, "org_made", function(_id: string, name: string)
	went(`actions.org_made("{name}"): works in it from now on, and goes on to inviting to it.`)
end)
-- The whole window's scheme and chrome are the gallery's own (its Light /
-- Dark switch), on every page: the app's scheme applied here would restyle
-- the gallery, and a test host has no `appearance` action to call. Not
-- gated, then: Settings → Appearance (screens/shell/appearance applies the
-- scheme as it loads) mounted by another page is quiet too.
local function quiet() end
actions.apply_scheme = quiet
actions.appearance = quiet

-- GitHub, as the engine would move it.
local CODE = "8F2C-71DA"
local function publish_github(now: any)
	local n = table.clone(now)
	n.fixture = true
	github.now:set(n)
end
local function github_now(): any
	return github.now:peek()
end
stub(github, "load", function() end)
stub(github, "connect", function()
	publish_github { phase = "starting", repos = {} }
	ui.after(900, function()
		if github_now().phase == "starting" then
			publish_github { phase = "waiting", code = CODE, repos = {} }
		end
	end)
end)
stub(github, "cancel", function()
	publish_github { phase = "idle", repos = {} }
end)
stub(github, "disconnect", function()
	publish_github { phase = "idle", repos = {} }
end)
stub(github, "open", function()
	went("github.open(): GitHub's device page opens in the browser, the code copied.")
end)
stub(github, "choose", function()
	went("github.choose(): GitHub's page for the repositories Cloud may open.")
end)

-- The agents on this Mac, as the engine would publish them.
local model: { any } = {}
local model_state = "ready"
local function publish_agents()
	local list = {}
	for _, a in model do
		local item = table.clone(a)
		local accounts = {}
		for _, acc in a.accounts do
			table.insert(accounts, table.clone(acc))
		end
		item.accounts = accounts
		table.insert(list, item)
	end
	agents.now:set({ state = model_state, list = list, fixture = true } :: any)
end
local function find(id: string): any
	for _, a in model do
		if a.id == id then
			return a
		end
	end
	return {}
end
local function login(id: string, word: string)
	find(id).login = word
	publish_agents()
end
stub(agents, "load", function() end)
stub(agents, "sign_in", function(id: string)
	login(id, "waiting")
end)
stub(agents, "sign_in_to", function(id: string)
	login(id, "waiting")
end)
stub(agents, "retry", function(a: any)
	login(a.id, "waiting")
end)
stub(agents, "cancel", function(id: string)
	login(id, "idle")
end)
stub(agents, "dismiss", function(id: string)
	login(id, "idle")
end)
stub(agents, "complete", function(id: string)
	login(id, "idle")
end)
stub(agents, "set_enabled", function(id: string, on: boolean)
	find(id).enabled = on
	publish_agents()
end)
stub(agents, "switch", function(id: string, account: string): any
	for _, acc in find(id).accounts do
		acc.active = acc.id == account
	end
	publish_agents()
	return settle { value = true }
end)
stub(agents, "remove", function(id: string, account: string)
	local a = find(id)
	local left = {}
	for _, acc in a.accounts do
		if acc.id ~= account then
			table.insert(left, acc)
		end
	end
	a.accounts = left
	publish_agents()
end)
stub(agents, "install", function(id: string)
	find(id).installing = true
	publish_agents()
	ui.after(1500, function()
		local a = find(id)
		a.installing = false
		a.installed = true
		publish_agents()
	end)
end)
stub(agents, "add_key", function(): any
	return settle { value = true }
end)
stub(agents, "rename", function(): any
	return settle { value = true }
end)

-- An agent and an account of one (the engine's shapes, account/agents).
function M.agent(id: string, name: string, mark: string, installed: boolean, accounts: { any }?): any
	return {
		id = id,
		name = name,
		mark = mark,
		installed = installed,
		can_install = mark ~= "cursor",
		enabled = true,
		version = if installed then "1.4.2" else nil,
		installing = false,
		login = "idle",
		accounts = accounts or {},
	}
end
function M.account(id: string, email: string, plan: string, session: number, week: number): any
	return { id = id, email = email, plan = plan, session = session, week = week, active = true }
end

-- Make it yours' choices, the page's own (the app's are its settings).
M.look = {
	scheme = ui.state("setup_fixture_scheme", "system"),
	frosted = ui.state("setup_fixture_frosted", true),
	accent = ui.state("setup_fixture_accent", "default"),
}

-- Fields of tables swapped while `build` runs, put back as it returns
-- (or fails).
type Swap = { into: any, key: string, value: any }
local function swapped(swaps: { Swap }, build: () -> Node): (boolean, any)
	local before: { any } = {}
	for i, s in swaps do
		before[i] = s.into[s.key]
		s.into[s.key] = s.value
	end
	local ok, result = pcall(build)
	for i = #swaps, 1, -1 do
		local s = swaps[i]
		s.into[s.key] = before[i]
	end
	return ok, result
end

-- A field constructor that fills the first field built with `seed`.
local function seeding(make: any, seed: () -> any?): any
	return function(props: any): Node
		local v = seed()
		local value = props.value
		if v ~= nil and value ~= nil and type(value) ~= "function" then
			local now = value:peek()
			if now == "" or (type(now) == "table" and #now == 0) then
				value:set(v)
			end
		end
		return make(props)
	end
end

-- The onboarding state a step reads, as the scene has it.
local function set_state(scene: Scene)
	state.welcome = scene.welcome == true
	state.path:set(scene.path or "signed_in")
	state.step:set(scene.step)
	state.name_done:set(false)
	state.claimed:set(scene.card ~= nil)
	state.card:set(scene.card)
	state.card_dealt:set(false)
	local org = scene.org
	state.org_done:set(false)
	state.org_name:set(if org then org.name else "")
	state.org_admin:set(if org then org.admin else false)
	state.invited:set(scene.invited or {})
	-- A visit of its own: what the step asks as it opens is asked again.
	state.visit:set(state.visit:peek() + 1)
end

-- Shared states set for the pages: what the host had published before the
-- first, put back once the last page has gone, unless it has published
-- since.
local borrowed: { [any]: any } = {}
local function borrow(s: State<any>)
	local now = s:peek()
	if not (type(now) == "table" and now.fixture) then
		borrowed[s] = now
	end
end
local function give_back()
	for s, was in borrowed do
		local now = s:peek()
		if type(now) == "table" and now.fixture then
			s:set(was)
		end
	end
	borrowed = {}
end

local WIN_W = ui.shared("onboarding.width", 680):peek() :: number
local WIN_H = ui.shared("onboarding.height", 500):peek() :: number

-- What shows through a frosted window: a desktop under it, blurred as the
-- glass blurs it, its edges past the window's so the blur doesn't fade at
-- them. (The page's stand-in for the Mac's desktop.)
local DESKTOP = "assets/cards/violet-dusk/sky.webp"
local DESKTOP_BLUR = 48
local BLEED = 96
local function desktop(): Node
	return ui.show(
		function()
			return M.look.frosted:get()
		end,
		ui.div {
			absolute = true,
			left = -BLEED,
			top = -BLEED,
			right = -BLEED,
			bottom = -BLEED,
			blur = DESKTOP_BLUR,
			pointer_events = "none",
			ui.image { src = DESKTOP, w_full = true, h_full = true, fit = "cover" },
		}
	)
end

-- What a step that didn't build says in its place.
local function fault(why: any): Node
	return ui.column {
		w_full = true,
		h_full = true,
		items = "center",
		justify = "center",
		px = "$space.6",
		ds.Text { `The step didn't build: {tostring(why)}`, style = "caption", tone = "danger", wrap = true },
	}
end

-- The window: setup's frame and its dots (each step at its place in its
-- way through, state.position), the step built in it.
local Window = ui.component(function(props: { scene: Scene, screen: (Scene) -> Node, look: boolean? }): Node
	active += 1
	ensure()
	local scene = props.scene
	current = scene
	M.went:set("")
	set_state(scene)
	if scene.github then
		borrow(github.now)
		publish_github(scene.github)
	end
	if scene.agents then
		borrow(agents.now)
		model = scene.agents
		model_state = scene.agents_state or "ready"
		publish_agents()
	end
	ui.on_cleanup(function()
		active -= 1
		if active == 0 then
			give_back()
		end
	end)

	local seed = scene.seed
	local function take(): any?
		local v = seed
		seed = nil
		return v
	end
	local swaps: { Swap } = {
		{ into = ds, key = "TextField", value = seeding(ds.TextField, take) },
		{ into = ds, key = "TokenField", value = seeding(ds.TokenField, take) },
	}
	local ok, built = swapped(swaps, function(): Node
		return props.screen(scene)
	end)
	-- (Marked: tests/styleguide.test.luau checks each Screens page shows the
	-- app's own screen.)
	local step = if ok then ui.column { id = "real-screen", w_full = true, h_full = true, built } else fault(built)

	local frame = ds.Onboarding.Frame {
		opaque = if props.look
			then function()
				return not M.look.frosted:get()
			end
			else nil,
		steps = {
			count = function(): number
				local _, count = state.position(state.step:get())
				return count
			end,
			current = function(): number?
				local n = state.position(state.step:get())
				return n
			end,
		},
		if props.look
			then ui.column {
				w_full = true,
				h_full = true,
				-- The accent chosen, on what the step draws (the frame wears
				-- the gallery's).
				theme = function()
					local a = M.look.accent:get()
					return look.theme(a) or { accent = look.ink(look.find(a)) }
				end,
				step,
			}
			else step,
	}
	if not props.look then
		return frame
	end
	-- The scheme chosen, on the whole window (System: the gallery's), over
	-- a desktop that shows through it while it's frosted.
	return ui.column {
		w_full = true,
		h_full = true,
		relative = true,
		theme = (function(): string?
			local s = M.look.scheme:get()
			return if s == "system" then nil else `zeron-{s}`
		end) :: any,
		desktop(),
		frame,
	}
end)

export type Stage = {
	states: { { value: string, label: string } }?,
	state: State<string>?,
	also: Node?,
	-- What rebuilds the window (the states its switches set).
	key: () -> string,
	scene: () -> Scene,
	-- The real step, built as the app builds it (screens/onboarding/init's STEPS).
	screen: (Scene) -> Node,
	-- Make it yours: its choices kept to the window.
	look: boolean?,
	-- What stands under the window.
	foot: Node?,
}

-- A Setup page's specimen: the real step in setup's window at its size,
-- its states a switch away, and under it what it last asked of the app.
function M.stage(props: Stage): Node
	return ui.column {
		w_full = true,
		gap = "$space.3",
		items = "start",
		kit.stage {
			states = props.states,
			state = props.state,
			also = props.also,
			w = WIN_W,
			h = WIN_H,
			ui.presence(props.key, function(_key: string): Node
				return Window { scene = props.scene(), screen = props.screen, look = props.look }
			end, { w_full = true, h_full = true }),
		},
		ds.Text {
			function(): string
				local w = M.went:get()
				return if w == ""
					then "Nothing asked of the app yet: its ways on and back are noted here, not taken."
					else w
			end,
			style = "caption",
			tone = "tertiary",
			wrap = true,
			max_w = WIN_W,
		},
		if props.foot then ui.column { w_full = true, pt = "$space.5", props.foot } else nil,
	}
end

-- A switch for which way through: signed in, or without an account.
function M.path_switch(value: State<string>): Node
	return ui.row {
		gap = "$space.2",
		items = "center",
		ds.Text { "Way through", style = "caption", tone = "tertiary" },
		ds.Segmented {
			value = value,
			label = "Way through",
			options = {
				{ value = "signed_in", label = "Signed in" },
				{ value = "skipped", label = "Without an account" },
			},
		},
	}
end

return M
