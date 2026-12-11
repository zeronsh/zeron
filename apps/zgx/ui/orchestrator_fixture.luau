-- The main window on an orchestrator's page, in orchestration's sample world
-- (account/orchestration_sample): the shell (ui/shell_fixture.luau's, its
-- host stubbed), its sessions and devices the sample's, the Orchestrators
-- orchestrator open (its chat, its panel open on its Tasks in its
-- profile's place), its conversation holding a Crew updates card. For tests/orchestrator_page.test.luau and the audit's
-- pictures.
--
-- The `Orchestrate` ops asked are noted in `orch_calls` (one a line,
-- `op:key=value,…`) and answered at once. Commands:
--   orch.dark / orch.light      the theme
--   orch.vpn                    Exnomic VPN's page instead
--   orch.rich                   replies in its conversation too (markdown)
--   orch.unknown / orch.known   orchestration as the host has it before its
--                               first publish, and the sample again

-- (Orchestrators on, as these are its: off is the default everywhere.)
require("@account/plugins").set({ orchestrators = true })
local shell = require("./shell_fixture")
local sessions = require("@account/sessions")
local orchestration = require("@account/orchestration")
-- (The sample as of now, so its times read as it means them; its todo
-- counts kept as they are, which `at` would shift with the times.)
local sample = (function(): any
	local base = require("@account/orchestration_sample")
	local moved = base.at(os.time())
	for i, c in moved.chats :: { any } do
		c.todo = (base.chats[i] :: any).todo
		-- (A row's `agent` is ds.Mark's name for its harness, as the host
		-- has it: Codex's is OpenAI's.)
		if c.agent == "codex" then
			c.harness = "codex"
			c.agent = "openai"
		end
	end
	return moved
end)()
local route = require("@app/screens/shell/route")
local activity = require("@app/screens/shell/activity")

local NOW = sample.NOW
local function ago(s: number): number
	return NOW - s
end

-- The chats as the host has them: crew threads under their orchestrator
-- (`children`), the rest top-level; a few of the person's own beside them.
local chats: { any }, children: { [string]: { any } } = {}, {}
for _, c in sample.chats do
	if c.parent then
		children[c.parent] = children[c.parent] or {}
		table.insert(children[c.parent], c)
	else
		table.insert(chats, table.clone(c))
	end
end
for _, c in chats do
	if c.id == "th-titlebar" then
		c.project = "zeron"
	end
end
table.insert(chats, { id = "own-relay", title = "Relay reconnect flake", project = "zeron", device = "dev-desk", status = "working", updated = ago(70), created = ago(4000), agent = "claude", model = "claude-sonnet-5-5" })
table.insert(chats, { id = "own-docs", title = "Plugin docs pass", project = "zeron", device = "dev-mac", updated = ago(5400), created = ago(9000), agent = "openai", harness = "codex" })
table.insert(chats, { id = "own-vpn", title = "wg exporter dashboards", project = "exnomic", device = "dev-desk", status = "done", updated = ago(8000), created = ago(12000), agent = "claude" })
activity.on:set(true)
sessions.now:set({
	state = "ready",
	here = "dev-desk",
	devices = sample.devices,
	projects = {
		{ id = "zeron", name = "zeron", device = "dev-desk", path = "/home/me/zeron", git = true },
		{ id = "exnomic", name = "exnomic", device = "dev-desk", path = "/home/me/exnomic", git = true },
	},
	chats = chats,
	archived = {},
	children = children,
	places = { pinned = {}, sections = {} },
	places_ready = true,
} :: any)
orchestration.now:set(sample.now)
orchestration.comms:set(sample.comms)
orchestration.loads:set(sample.loads)
orchestration.progress:set(sample.progress)

-- Its conversation: the person's ask, its plan, the crew's reports filed
-- as one Crew updates card, and its answer to them.
local function report(id: string, from: string, state: string, summary: string, at: number): any
	return { id = id, from_chat = from, state = state, summary = summary, at = at }
end
local function conversation(rich: boolean): { any }
	local out: { any } = {
		{ id = "o-1", role = "user", text = "Ship Orchestrators and the Control room in zgx. Engine first, then both screens; one thread each.", at = "Nov 12, 4:41 PM" },
	}
	if rich then
		table.insert(out, {
			id = "o-2",
			role = "assistant",
			text = "Four items on the board, one thread each:\n\n- **Engine state + RPC**: registry kinds, `WatchOrchestration`\n- **Reports, asks, MCP tools**\n- **Control room**\n- **Orchestrator screen**\n\nThe two UI threads build against the sample until the engine lands.",
			at = "Nov 12, 4:43 PM",
		})
	end
	table.insert(out, {
		id = "o-3",
		role = "crew_reports",
		text = "",
		at = "Nov 12, 6:37 PM",
		reports = {
			report("rp-1", "th-engine-state", "progress", "Registry kinds + WatchOrchestration in; ops next", ago(600)),
			report("rp-2", "th-engine-flow", "progress", "CrewReports part renders; coalesced wake works in tests", ago(300)),
			report("rp-3", "th-ui-orch", "blocked", "Needs a decision: tabs or split for the orchestrator page", ago(200)),
			report("rp-6", "th-ui-control", "message", "Map lanes in; board next", ago(150)),
		},
	})
	if rich then
		table.insert(out, {
			id = "o-4",
			role = "assistant",
			text = "Engine is moving. The orchestrator screen is waiting on you: **side by side or tabs** is in Needs you.",
			at = "Nov 12, 6:38 PM",
		})
	end
	return out
end
local function vpn_conversation(): { any }
	return {
		{ id = "v-1", role = "user", text = "Phase 2 migration, safely. Nothing touches prod without asking me.", at = "Nov 9, 10:02 AM" },
		{
			id = "v-2",
			role = "crew_reports",
			text = "",
			at = "Nov 12, 5:42 PM",
			reports = {
				report("rp-4", "th-vpn-moscow", "done", "Reboot plan ready; needs your OK for 02:00 MSK", ago(3500)),
				report("rp-7", "th-vpn-merge", "progress", "#412 green; merging", ago(40)),
			},
		},
	}
end
local fixture_chats = ui.shared("fixture.chats", {} :: { [string]: any })
local function show(rich: boolean)
	local c: { [string]: any } = {}
	for _, id in { "orc-orch", "orc-vpn" } do
		c[id] = {
			messages = if id == "orc-vpn" then vpn_conversation() else conversation(rich),
			session = { id = id, state = "ready", title = id, device = "dev-desk", harness = "claude-code", model = "claude-code/opus-5.5" },
		}
	end
	fixture_chats:set(c)
end
show(false)

local calls = ui.state("orch_calls", "")
local creates = ui.state("orch_creates", {} :: { any })
local function settled(value: any): any
	return {
		after = function(_self: any, done: (any) -> (), _failed: ((any) -> ())?)
			done(value)
		end,
	}
end
local function said(op: { [string]: any }): string
	local keys: { string } = {}
	for k in op do
		if k ~= "op" then
			table.insert(keys, k)
		end
	end
	table.sort(keys)
	local parts: { string } = {}
	for _, k in keys do
		local v = op[k]
		table.insert(parts, `{k}={if type(v) == "table" then "{…}" else tostring(v)}`)
	end
	return `{op.op}:{table.concat(parts, ",")}`
end
-- (The Control room's loads, wanted as its Machines show: none to send.)
;(orchestration :: any).loads_wanted = function(_on: boolean) end
-- (A composer's agents and models, for its picker: the Brain dump's too.)
do
	local store = require("@app/screens/chat/store") :: any
	store.catalog_on = function() end
	store.load_catalog = function() end
	store.catalog:set({
		state = "ready",
		harnesses = { { id = "claude-code", label = "Claude", mark = "claude" } },
		complete = true,
		models = {
			{ value = "claude-code/claude-opus-5-5", label = "Opus 5.5", harness = "claude-code" },
			{ value = "claude-code/claude-haiku-5-5", label = "Haiku 5.5", harness = "claude-code" },
		},
	})
end
-- The crew policy's usage-limit part, as the last `updateOrchestrator`
-- with a crew sent it: "switchAccount=…,switchHarness=…" (none: none sent).
local on_limit = ui.state("orch_on_limit", "")
;(orchestration :: any).op = function(op: { [string]: any }): any
	local line = said(op)
	calls:set(if calls:peek() == "" then line else `{calls:peek()}\n{line}`)
	if op.op == "createOrchestrator" then
		-- (Each create whole, for the tests to read its crew and rules.)
		creates:push(op)
		-- "Fresh start": a new orchestrator whose chat is empty, as a real
		-- create's is, to land on.
		if op.name == "Fresh start" then
			local now = table.clone(orchestration.now:peek())
			local list = table.clone(now.orchestrators or {})
			table.insert(list, { id = "orc-fresh", name = op.name, goal = op.goal or "", hue = 210, crew = { devices = {} }, paused = false, archived = false })
			now.orchestrators = list
			orchestration.now:set(now)
			local s = table.clone(sessions.now:peek())
			local cs = table.clone(s.chats or {})
			table.insert(cs, { id = "orc-fresh", title = op.name, device = "dev-desk", updated = NOW, created = NOW, agent = "claude" })
			s.chats = cs
			sessions.now:set(s)
			fixture_chats:set_key({ "orc-fresh" }, { messages = {}, session = { id = "orc-fresh", state = "ready", title = op.name, device = "dev-desk", harness = "claude-code", model = "claude-code/opus-5.5" } })
			return settled({ id = "orc-fresh" })
		end
	end
	local policy = op.crew and op.crew.onLimit
	if op.op == "updateOrchestrator" and policy then
		on_limit:set(`switchAccount={tostring(policy.switchAccount)},switchHarness={tostring(policy.switchHarness)}`)
	end
	if op.op == "orchestrateChat" or op.op == "makeBot" then
		return settled({ id = op.chatId })
	elseif op.op == "standDown" then
		return settled({ id = op.id, done = op.mode == "now" })
	end
	return settled({ id = "orc-orch" })
end

-- An ask answered (account/orchestration's `answer`: its host call,
-- `orchestration.answer_ask`), noted as an op is: `answer_ask:id=…,option=…`.
;(orchestration :: any).answer = function(id: string, opts: any): any
	local o = if type(opts) == "string" then { text = opts } else opts
	local line = said({ op = "answer_ask", id = id, option = o.option, text = o.text })
	calls:set(if calls:peek() == "" then line else `{calls:peek()}\n{line}`)
	-- (The engine's state after: that ask answered, in every place.)
	local now = table.clone(orchestration.now:peek())
	local asks = {}
	for _, a in now.asks or {} do
		-- (A proposal's second answer is the app's: it stays open.)
		if a.id == id and not (a.kind == "proposal" and o.option == 2) then
			a = table.clone(a)
			a.state = "answered"
			a.answered = os.time()
			local opt = o.option and a.options and a.options[o.option]
			a.answer = if opt then opt.label else (o.text or "")
			if opt and a.kind == "proposal" then
				a.answer = `Option {o.option}: {opt.label}`
			end
		end
		table.insert(asks, a)
	end
	now.asks = asks
	orchestration.now:set(now)
	return settled({ id = id })
end

-- Where the route stands, for the tests to read.
local where = ui.state("orch_route", "")
ui.effect(function()
	local c = route.current:get()
	where:set(`{c.name}:{c.session or ""}`)
end)

ui.command { id = "orch.dark", title = "Dark", run = function()
	ui.theme.follow_system(false)
	ui.theme.current:set("zeron-dark")
end }
ui.command { id = "orch.light", title = "Light", run = function()
	ui.theme.follow_system(false)
	ui.theme.current:set("zeron-light")
end }
-- Its settings sheet open: Orchestrators' (every field filled) or CI
-- speed's (rules, crew rules and notes empty).
ui.command { id = "orch.settings", title = "Settings", run = function()
	require("@app/screens/orchestrator/actions").settings("orc-orch")
end }
ui.command { id = "orch.settings_empty", title = "Settings, empty", run = function()
	require("@app/screens/orchestrator/actions").settings("orc-ci")
end }
-- Seven more open asks from Orchestrators' crew: past Needs you's six,
-- "n more".
ui.command { id = "orch.many_asks", title = "Many asks", run = function()
	local now = table.clone(orchestration.now:peek())
	local asks = table.clone(now.asks or {})
	for i = 1, 7 do
		table.insert(asks, {
			id = `ak-many-{i}`,
			from_chat = "th-engine-state",
			orchestrator_id = "orc-orch",
			kind = "question",
			question = `Extra question {i}?`,
			options = { { label = `Yes {i}` }, { label = `No {i}` } },
			urgent = false,
			state = "open",
			created = os.time() - 100 * i,
		})
	end
	now.asks = asks
	orchestration.now:set(now)
end }
-- Two of Orchestrators' cards whose PR waits for review, both carrying the
-- engine's one ask for its open PRs (`prs-orc-orch`, naming no card), as
-- the engine's rows have them: one row of its own in Needs you.
ui.command { id = "orch.shared_pr_ask", title = "Two review cards sharing the PR ask", run = function()
	local t = os.time()
	local n: any = table.clone(orchestration.now:peek())
	local items = table.clone(n.items or {})
	local cards = table.clone(n.cards or {})
	local asks = table.clone(n.asks or {})
	local links = {}
	for i, pr in { 1570, 1571 } do
		local id = `it-review-{i}`
		local url = `https://github.com/zeronsh/zeron/pull/{pr}`
		table.insert(links, { kind = "pr", label = `PR #{pr}`, target = url })
		table.insert(items, { id = id, orchestrator_id = "orc-orch", title = `Review card {i}`, state = "review", priority = "normal", threads = {}, links = { { kind = "pr", label = `PR #{pr}`, target = url } }, order = 50 + i, created = t - 7200, updated = t - 3600 * i })
		table.insert(cards, { id = id, place = "needs_you", status = "review", old_state = "review", since = t - 3600 * i, status_since = t - 3600 * i, asks = { "prs-orc-orch" }, finish = { line = "pr", pr = url }, chip = { kind = "pr", label = `PR #{pr}`, target = url }, events = {} })
	end
	table.insert(asks, {
		id = "prs-orc-orch", from_chat = "orc-orch", orchestrator_id = "orc-orch", kind = "approval", origin = "review",
		question = "12 PRs to review", options = {}, urgent = false, state = "open", created = t - 7000, links = links,
	})
	n.items, n.cards, n.asks = items, cards, asks
	orchestration.now:set(n)
end }
ui.command { id = "orch.control", title = "Control room", run = function()
	route.control()
end }
ui.command { id = "orch.vpn", title = "Exnomic VPN", run = function()
	route.orchestrator("orc-vpn")
end }
ui.command { id = "orch.orch", title = "Orchestrators", run = function()
	route.orchestrator("orc-orch")
end }
ui.command { id = "orch.rich", title = "Replies too", run = function()
	show(true)
end }
local published = orchestration.now:peek()
ui.command { id = "orch.unknown", title = "Orchestration unknown", run = function()
	published = orchestration.now:peek()
	orchestration.now:set({ state = "loading", orchestrators = {}, crew = {}, items = {}, asks = {}, dumps = {} })
end }
ui.command { id = "orch.known", title = "Orchestration again", run = function()
	orchestration.now:set(published)
end }
-- None of the person's own yet (the Brain dump alone), or CI speed
-- archived.
local function with_orchestrators(keep: (o: any) -> any?)
	local now = table.clone(orchestration.now:peek())
	local list = {}
	for _, o in now.orchestrators or {} do
		local kept = keep(o)
		if kept then
			table.insert(list, kept)
		end
	end
	now.orchestrators = list
	orchestration.now:set(now)
end
ui.command { id = "orch.none", title = "No orchestrators", run = function()
	with_orchestrators(function(o: any): any?
		return if o.kind == "brain_dump" then o else nil
	end)
end }
ui.command { id = "orch.archive_ci", title = "CI speed archived", run = function()
	with_orchestrators(function(o: any): any?
		if o.id == "orc-ci" then
			local c = table.clone(o)
			c.archived = true
			return c
		end
		return o
	end)
end }

-- A new orchestrator, nothing yet for its panel, its page open; then its
-- first task.
ui.command { id = "orch.fresh", title = "A new orchestrator", run = function()
	local now = table.clone(orchestration.now:peek())
	local list = table.clone(now.orchestrators or {})
	table.insert(list, {
		id = "orc-fresh", kind = "standard", name = "Release train", goal = "Ship a release every Friday.",
		hue = 210, crew = { devices = {} }, paused = false, archived = false, created = NOW, updated = NOW,
	})
	now.orchestrators = list
	orchestration.now:set(now)
	-- (Its chat, as the host lists a new one's: its page is that chat's.)
	local s = table.clone(sessions.now:peek())
	local cs = table.clone(s.chats or {})
	table.insert(cs, { id = "orc-fresh", title = "Release train", device = "dev-desk", updated = NOW, created = NOW, agent = "claude" })
	s.chats = cs
	sessions.now:set(s)
	-- (Its conversation empty, as a new one's is.)
	local c = table.clone(fixture_chats:peek())
	c["orc-fresh"] = { messages = {}, session = { id = "orc-fresh", state = "ready", title = "Release train", device = "dev-desk", harness = "claude-code", model = "claude-code/opus-5.5" } }
	fixture_chats:set(c)
	route.orchestrator("orc-fresh")
end }
ui.command { id = "orch.fresh_task", title = "The new one's first task", run = function()
	local now = table.clone(orchestration.now:peek())
	local items = table.clone(now.items or {})
	table.insert(items, { id = "it-fresh", orchestrator_id = "orc-fresh", title = "Release notes", detail = "", state = "planned",
		priority = "normal", threads = {}, links = {}, order = 0, created = NOW, updated = NOW })
	now.items = items
	orchestration.now:set(now)
end }
-- Orchestrators' crew grown past every cap: 8 more working, 3 failed, 7
-- idle (done), each a thread under it.
ui.command { id = "orch.big_crew", title = "A big crew", run = function()
	local now = table.clone(orchestration.now:peek())
	local crew = table.clone(now.crew or {})
	local s = table.clone(sessions.now:peek()) :: any
	local kids = table.clone(s.children or {})
	local mine = table.clone(kids["orc-orch"] or {})
	local function add(id: string, title: string, st: string, age: number)
		table.insert(crew, { orchestrator_id = "orc-orch", chat_id = id, role = "ui", joined = ago(age + 60) })
		table.insert(mine, {
			id = id, title = title, name = title, parent = "orc-orch", device = "dev-desk", status = st,
			agent = "claude", model = "claude-opus-5-5", updated = ago(age), created = ago(age + 60),
			activity = if st == "working" then { kind = "edit", label = `Editing {title}`, since = ago(age) } else nil,
		})
	end
	for i = 1, 8 do
		add(`th-big-w{i}`, `Busy thread {i}`, "working", 30 * i)
	end
	for i = 1, 3 do
		add(`th-big-f{i}`, `Broken thread {i}`, "failed", 400 + 30 * i)
	end
	for i = 1, 7 do
		add(`th-big-i{i}`, `Quiet thread {i}`, "done", 2000 + 60 * i)
	end
	kids["orc-orch"] = mine
	s.children = kids
	now.crew = crew
	sessions.now:set(s)
	orchestration.now:set(now)
end }

-- A crew of `n` working threads and 42 idle (as one person's was), only
-- these: the Crew tab's Working filling its room (orch.crew_6, _12, _30).
local function crew_of(n: number)
	local now = table.clone(orchestration.now:peek())
	local crew = {}
	for _, m in now.crew or {} do
		if m.orchestrator_id ~= "orc-orch" then
			table.insert(crew, m)
		end
	end
	local s = table.clone(sessions.now:peek()) :: any
	local kids = table.clone(s.children or {})
	local mine = {}
	local TOOLS = { "edit", "test", "build", "read" }
	local function add(id: string, title: string, st: string, age: number, k: number)
		table.insert(crew, { orchestrator_id = "orc-orch", chat_id = id, role = "ui", joined = ago(age + 60) })
		table.insert(mine, {
			id = id, title = title, name = title, parent = "orc-orch", device = "dev-desk", status = st,
			agent = if k % 4 == 0 then "openai" else "claude", model = if k % 4 == 0 then "gpt-5.5" else "claude-opus-5-5",
			updated = ago(age), created = ago(age + 60),
			activity = if st == "working" then { kind = TOOLS[k % #TOOLS + 1], label = `Step {k} of {title}`, since = ago(age) } else nil,
		})
	end
	for i = 1, n do
		add(`th-crew-w{i}`, `Working thread {i}`, "working", 20 * i, i)
	end
	for i = 1, 42 do
		add(`th-crew-i{i}`, `Idle thread {i}`, "done", 3000 + 60 * i, i)
	end
	kids["orc-orch"] = mine
	s.children = kids
	now.crew = crew
	now.asks = {}
	sessions.now:set(s)
	orchestration.now:set(now)
end
for _, n in { 6, 12, 30 } do
	ui.command { id = `orch.crew_{n}`, title = `A crew, {n} working`, run = function()
		crew_of(n)
	end }
end

route.orchestrator("orc-orch")
-- (Its panel open on its Tasks, as a person opens it: an orchestrator opens
-- on its conversation alone.)
require("@app/screens/orchestrator/panel_tabs").open("orc-orch", "tasks")
return shell
