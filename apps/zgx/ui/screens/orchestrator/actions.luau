-- What the person does to an orchestrator, from wherever it's asked (the
-- sidebar's row and its "+", a chat's menu, the palette, its page): each
-- one `Orchestrate` op (@account/orchestration), a word when it didn't go
-- through. The dialogs themselves are screens/orchestrator/dialogs.
--
--   actions.open(id)              to its page
--   actions.new()                 the New orchestrator dialog
--   actions.settings(id)          its settings, edited in its profile (its
--                                 chat's panel: screens/orchestrator/panel_tabs)
--   actions.set_paused(id, on)    paused (no new crew work, no wakes) or not
--   actions.archive(id)           archived: out of the sidebar, kept
--   actions.create(fields)        `createOrchestrator`, then opened: a promise
--                                 of its id (`crew = false`: a bot without one)
--   actions.new_bot(seed?)        New bot: one sentence, then Zeron's proposal
--                                 (screens/orchestrator/new_bot)
--   actions.make_bot(chat_id)     the same proposal for a chat of yours:
--                                 "Make it a bot…"
--   actions.propose_bot(ask)      New bot filled from an agent's proposal
--                                 ("Edit first"), its create answering it
--   actions.give_crew(id)         "Give it a crew": asked, then
--                                 `orchestrateChat`
--   actions.orchestrate(chat, limits, done?)  a chat orchestrating with its
--                                 limits, in one `orchestrateChat` (a plain
--                                 chat stays one, a bot is given a crew; a
--                                 flow chosen is its own, not started);
--                                 `done(ok)`
--   actions.set_limits(id, limits)  its limits changed as it orchestrates
--   actions.keep(id)              a stand-down under way called off
--   actions.stand_down(id, mode)  orchestrating no more, back to a chat:
--                                 its threads let finish ("finish") or
--                                 stopped ("now")

local orchestration = require("@account/orchestration")
local route = require("@app/screens/shell/route")
local locale = require("@ds/locale")
local toast = require("@ds/toast")
local rows = require("@account/rows")
local flow = require("@ds/orch_flow")
local flows = require("@app/screens/orchestrator/flows")

local M = {}

-- Which dialog is open, for screens/orchestrator/dialogs (kept across a
-- reload: a dialog open then is there again).
M.new_open = ui.state("orch_new_open", false)
-- New bot, and the chat it's made from ("Make it a bot…"), if any.
M.bot_open = ui.state("bot_new_open", false)
M.bot_from = ui.state("bot_new_from", nil :: string?)
M.bot_seed = ui.state("bot_new_seed", nil :: { project: string?, device: string? }?)
-- An agent's bot proposal it's filled from ("Edit first"): its ask's id
-- and its `proposal`.
M.bot_proposal = ui.state("bot_new_proposal", nil :: { ask: string, proposal: any }?)
-- Give it a crew: the bot asked about.
M.crew_open = ui.state("bot_crew_open", false)
M.crew_of = ui.state("bot_crew_of", nil :: string?)
-- Its settings being edited, in its profile, and whose; the one its form
-- was last filled for (filled again at each opening, not as it comes back).
M.settings_open = ui.state("orch_settings_open", false)
M.settings_of = ui.state("orch_settings_of", nil :: string?)
M.settings_filled = ui.state("orch_settings_filled", nil :: string?)
-- The New dialog's project and device to start on (a project's own "+").
M.new_seed = ui.state("orch_new_seed", nil :: { project: string?, device: string? }?)
-- The orchestrator just made here, until its page has given its composer
-- the keys (screens/orchestrator/page).
M.just_made = ui.state("orch_just_made", nil :: string?)

local function failed(key: string): (any) -> ()
	return function(_err: any)
		toast.show { title = locale.s(key), tone = "danger" }
	end
end

function M.open(id: string)
	route.orchestrator(id)
end

function M.new(seed: { project: string?, device: string? }?)
	ui.batch(function()
		M.new_seed:set(seed)
		M.new_open:set(true)
	end)
end

function M.new_bot(seed: { project: string?, device: string? }?)
	ui.batch(function()
		M.bot_from:set(nil)
		M.bot_seed:set(seed)
		M.bot_proposal:set(nil)
		M.bot_open:set(true)
	end)
end

function M.make_bot(chat_id: string)
	ui.batch(function()
		M.bot_from:set(chat_id)
		M.bot_seed:set(nil)
		M.bot_proposal:set(nil)
		M.bot_open:set(true)
	end)
end

function M.propose_bot(ask: any)
	local p = ask and ask.proposal
	if type(p) ~= "table" or p.kind ~= "bot" then
		return
	end
	ui.batch(function()
		M.bot_from:set(nil)
		-- (Where it runs: as proposed, else where the proposing chat does.)
		local c = rows.chat(ask.from_chat)
		M.bot_seed:set { project = p.space_id or (c and c.project), device = p.device_id or (c and c.device) }
		M.bot_proposal:set { ask = ask.id, proposal = p }
		M.bot_open:set(true)
	end)
end

function M.give_crew(id: string)
	ui.batch(function()
		M.crew_of:set(id)
		M.crew_open:set(true)
	end)
end

function M.settings(id: string)
	ui.batch(function()
		M.settings_of:set(id)
		M.settings_filled:set(nil)
		M.settings_open:set(true)
	end)
	-- (Required here: panel_tabs requires this module.)
	local tabs = (require :: any)("@app/screens/orchestrator/panel_tabs")
	tabs.profile(id)
end

-- One orchestrator's fields patched (`updateOrchestrator`): absent stays.
function M.update(id: string, fields: { [string]: any }): any
	local op: { [string]: any } = { op = "updateOrchestrator", id = id }
	for k, v in fields do
		op[k] = v
	end
	local p = orchestration.op(op)
	p:after(function() end, failed("orch.actions.bot_update_failed"))
	return p
end

function M.set_paused(id: string, on: boolean)
	M.update(id, { paused = on })
end

function M.archive(id: string)
	M.update(id, { archived = true })
	-- (Its page is its chat: archived from there, to the Control room.)
	local at = route.current:peek()
	if at.name == "session" and at.session == id then
		route.control()
	end
end

-- A reply's id (`{ id }`), else nil.
local function id_of(reply: any): string?
	if type(reply) == "table" and type(reply.id) == "string" then
		return reply.id
	end
	return if type(reply) == "string" then reply else nil
end

-- A crew's limits as `orchestrateChat` takes them, whole (what's left out
-- is reset): where its threads run (none: the chat's own device) and how
-- many at once (none: no limit), its model and usage-limit policy kept.
local function crew_policy(o: any, p: { devices: { string }?, max_running: number? }): { [string]: any }
	local was = (o and o.crew) or {}
	local policy = was.on_limit or {}
	return {
		devices = p.devices or {},
		maxRunning = p.max_running,
		harness = if was.model then was.harness else nil,
		model = was.model,
		onLimit = { switchAccount = policy.switch_account == true, switchHarness = policy.switch_harness == true },
	}
end

export type Orchestrate = {
	devices: { string }?,
	max_running: number?,
	-- The flow it follows: one of the bot's (`flow`), or a starter to make
	-- its own from (`starter`, screens/orchestrator/flows). Never started
	-- here: it's its flow, as its limits are.
	flow: string?,
	starter: string?,
	-- It stands down by itself once the work is done.
	until_done: boolean?,
	-- What its agent is told to ask the person before, in the agent's words.
	ask_before: { string }?,
	-- The agent's proposal this answers (its limits adjusted first).
	ask: string?,
}

-- The flow chosen, as the wire takes it (nil: none chosen).
local function workflow_of(p: Orchestrate): any
	local f: any = nil
	if p.flow then
		f = flows.row_of(p.flow) or flows.of(p.flow)
	elseif p.starter then
		f = flows.starter(p.starter)
	end
	return if f then flow.export(f) else nil
end

-- What `orchestrateChat` is sent for limits `p` on chat `id`.
local function fields_of(id: string, p: Orchestrate): { [string]: any }
	return {
		crew = crew_policy(rows.orchestrator(id), p),
		workflow = workflow_of(p),
		untilDone = p.until_done,
		askBefore = p.ask_before,
		askId = p.ask,
	}
end

function M.orchestrate(chat_id: string, p: Orchestrate, done: ((ok: boolean) -> ())?)
	orchestration.orchestrate(chat_id, fields_of(chat_id, p)):after(function()
		if done then
			done(true)
		end
	end, function(err: any)
		failed("orch.actions.orchestrate_failed")(err)
		if done then
			done(false)
		end
	end)
end

-- Its limits changed, as it orchestrates.
function M.set_limits(id: string, p: Orchestrate)
	orchestration.orchestrate(id, fields_of(id, p)):after(function() end, failed("orch.actions.limits_failed"))
end

-- Asked again to orchestrate as its threads finish: it no longer stands
-- down.
function M.keep(id: string)
	orchestration.orchestrate(id):after(function() end, failed("orch.actions.limits_failed"))
end

function M.stand_down(id: string, mode: "finish" | "now")
	orchestration.stand_down(id, mode):after(function() end, failed("orch.orchestrate.stand_down_failed"))
end

export type Crew = {
	-- Where its crew runs (none: the orchestrator's own device).
	devices: { string }?,
	-- How many at once (none: no limit).
	max_running: number?,
	harness: string?,
	model: string?,
}

export type Fields = {
	name: string,
	goal: string?,
	project: string?,
	device: string?,
	harness: string?,
	model: string?,
	-- Its rules (what it is told) and its crew's (what every crew thread is).
	rules: string?,
	crew_rules: string?,
	-- (`false`: a bot without a crew.)
	crew: (Crew | boolean)?,
	-- The opening's request id: the same one twice makes one orchestrator.
	request_id: string?,
	-- The agent's bot proposal it answers ("Edit first").
	ask: string?,
}

-- The access a new chat takes (the composer's remembered choice), in the
-- engine's words: a new bot starts with the same, never with more.
local ACCESS = { supervised = "supervised", edits = "auto-accept-edits", auto = "auto", full = "full-access" }
local chat_access = ui.state("chat_access", "full" :: string?)

function M.create(f: Fields): any
	local op: { [string]: any } = { op = "createOrchestrator", name = f.name, goal = f.goal or "" }
	op.access = ACCESS[chat_access:peek() or "full"]
	op.spaceId = f.project
	op.deviceId = f.device
	op.harness = f.harness
	op.model = f.model
	op.requestId = f.request_id
	op.askId = f.ask
	if f.rules and f.rules ~= "" then
		op.rules = f.rules
	end
	if f.crew_rules and f.crew_rules ~= "" then
		op.crewRules = f.crew_rules
	end
	local c = f.crew
	if type(c) == "boolean" then
		-- (On or off, the engine's default policy: never an empty table,
		-- which reads as a list.)
		op.crew = c
	elseif type(c) == "table" then
		op.crew = {
			devices = if c.devices and #c.devices > 0 then c.devices else nil,
			maxRunning = c.max_running,
			harness = if c.model then c.harness else nil,
			model = c.model,
		}
	end
	local p = orchestration.op(op)
	p:after(function(reply: any)
		local id = id_of(reply)
		if id then
			M.just_made:set(id)
			route.orchestrator(id)
		end
	end, failed("orch.actions.create_failed"))
	return p
end

return M
