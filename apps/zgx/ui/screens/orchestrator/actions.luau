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
--   actions.promote(chat_id)      a chat made an orchestrator, then opened
--   actions.create(fields)        `createOrchestrator`, then opened: a promise
--                                 of its id (`crew = false`: a bot without one)
--   actions.new_bot(seed?)        New bot: one sentence, then Zeron's proposal
--                                 (screens/orchestrator/new_bot)
--   actions.make_bot(chat_id)     the same proposal for a chat of yours:
--                                 "Make it a bot…"
--   actions.give_crew(id)         "Give it a crew": asked, then `giveCrew`
--   actions.orchestrate(chat, limits, done?)  a chat orchestrating, its
--                                 crew's limits set: a plain chat promoted, a
--                                 bot given a crew; then its flow, if chosen,
--                                 started for what the chat is about (its
--                                 title); `done(ok)`
--   actions.set_limits(id, limits)  an orchestrator's crew's limits changed
--   actions.stand_down(id, mode)  orchestrating no more, back to a chat:
--                                 its threads let finish ("finish") or
--                                 stopped ("now")

local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local route = require("@app/screens/shell/route")
local locale = require("@ds/locale")
local toast = require("@ds/toast")
local data = require("@ds/orch_data")
local rows = require("@account/rows")
local flows = require("@app/screens/orchestrator/flows")

local M = {}

-- Which dialog is open, for screens/orchestrator/dialogs (kept across a
-- reload: a dialog open then is there again).
M.new_open = ui.state("orch_new_open", false)
-- New bot, and the chat it's made from ("Make it a bot…"), if any.
M.bot_open = ui.state("bot_new_open", false)
M.bot_from = ui.state("bot_new_from", nil :: string?)
M.bot_seed = ui.state("bot_new_seed", nil :: { project: string?, device: string? }?)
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
		M.bot_open:set(true)
	end)
end

function M.make_bot(chat_id: string)
	ui.batch(function()
		M.bot_from:set(chat_id)
		M.bot_seed:set(nil)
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

function M.promote(chat_id: string)
	local c = data.chats(sessions.now:peek())[chat_id]
	local name = if c and c.title and c.title ~= "" then c.title else locale.s("orch.actions.untitled")
	orchestration.op({ op = "promoteChat", chatId = chat_id, name = name }):after(function(reply: any)
		route.orchestrator(id_of(reply) or chat_id)
	end, failed("orch.actions.promote_failed"))
end

-- A crew's limits as `updateOrchestrator` takes them, whole (what's left out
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
	-- A flow to run at once: one of the bot's (`flow`), or a starter to make
	-- one of its own from (`starter`, screens/orchestrator/flows).
	flow: string?,
	starter: string?,
}

-- Its flow started for `task`, once it orchestrates.
local function start_flow(id: string, p: Orchestrate, task: string)
	local function run(flow: string)
		orchestration.start_flow(id, flow, task):after(function() end, failed("orch.flow.run.failed"))
	end
	if p.flow then
		run(p.flow)
	elseif p.starter then
		local f = flows.starter(p.starter)
		if f then
			flows.create(id, f):after(run, failed("bots.flows.create_failed"))
		end
	end
end

function M.orchestrate(chat_id: string, p: Orchestrate, done: ((ok: boolean) -> ())?)
	local c = data.chats(sessions.now:peek())[chat_id]
	local task: string = if c
			and c.title
			and c.title ~= ""
		then c.title :: string
		else locale.s("orch.actions.untitled")
	local function limits(id: string)
		M.update(id, { crew = crew_policy(rows.orchestrator(id), p) })
		start_flow(id, p, task)
		if done then
			done(true)
		end
	end
	local function no(key: string): (any) -> ()
		return function(err: any)
			failed(key)(err)
			if done then
				done(false)
			end
		end
	end
	if rows.orchestrator(chat_id) then
		orchestration.give_crew(chat_id):after(function()
			limits(chat_id)
		end, no("bots.crew.failed"))
		return
	end
	orchestration.op({ op = "promoteChat", chatId = chat_id, name = task }):after(function(reply: any)
		limits(id_of(reply) or chat_id)
	end, no("orch.actions.promote_failed"))
end

-- An orchestrator's crew's limits changed, as it works.
function M.set_limits(id: string, p: Orchestrate)
	M.update(id, { crew = crew_policy(rows.orchestrator(id), p) })
end

-- (Until the engine stands one down: its crew taken away, its threads
-- released, in either mode.)
function M.stand_down(id: string, mode: "finish" | "now")
	local _ = mode
	orchestration.remove_crew(id):after(function() end, failed("orch.orchestrate.stand_down_failed"))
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
