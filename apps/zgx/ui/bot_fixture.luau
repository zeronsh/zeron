-- The main window on a bot's page, in orchestration's sample world with its
-- bots (account/orchestration_sample's `with_bots`): the orchestrator
-- fixture's window and stubs (ui/orchestrator_fixture.luau: its ops noted in
-- `orch_calls`, one a line, and answered at once), Vigie's page open, its
-- conversation a few turns long; the account's connectors (Gmail, GitHub,
-- Slack, Sentry) and their tools as `mcp.tools` would give them. For
-- tests/bot_page.test.luau and the audit's pictures. Commands:
--   bot.vigie / bot.scout / bot.orch   a page: Vigie's, Scout's, an
--                                      orchestrator's (Orchestrators)
--   bot.new                            New bot, at its sentence
--   bot.make                           Make it a bot… for "Relay reconnect flake"
--   bot.crew                           Give it a crew, asked for Vigie
--   bot.no_triggers                    Vigie with nothing to start it
--   bot.tools_failed                   Gmail's tools as a failed lookup
--   bot.dark / bot.light               the theme

local shell = require("./orchestrator_fixture")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local mcp = require("@account/mcp")
local route = require("@app/screens/shell/route")
local actions = require("@app/screens/orchestrator/actions")
local base = require("@account/orchestration_sample")

-- (As the orchestrator fixture's: the sample as of now.)
local world = base.with_bots(base.at(os.time()))
local NOW = world.NOW

-- Its orchestration: the fixture's, with the bots.
orchestration.now:set(world.now)
do
	local s = table.clone(sessions.now:peek()) :: any
	local chats = table.clone(s.chats or {})
	for _, c in world.bots.chats do
		table.insert(chats, table.clone(c))
	end
	s.chats = chats
	sessions.now:set(s)
end

-- The account's connectors, and each one's tools (no host here asks).
mcp.now:set({ loaded = true, storage = "vault", vaultAvailable = true, presets = {}, servers = base.connectors } :: any)
-- (Capabilities asks for a fresh read as it mounts: the same list again.)
;(mcp :: any).refresh = function(): any
	return {
		after = function(_self: any, done: (any) -> (), _failed: ((any) -> ())?)
			done(nil)
		end,
	}
end
;(mcp :: any).reload_tools = function(id: string, device: string?)
	mcp.tools:set_key({ mcp.tools_key(id, device) }, { state = "ready", tools = (base.tools :: any)[id] or {} })
end
ui.command { id = "bot.tools_failed", title = "Gmail's tools failed", run = function()
	local m: any = mcp
	m.reload_tools = function(id: string, device: string?)
		mcp.tools:set_key({ mcp.tools_key(id, device) }, { state = "failed", tools = {}, error = "The engine didn't answer" })
	end
	mcp.tools:set({})
end }

-- Vigie's conversation: a start by its schedule, its reply.
local fixture_chats = ui.shared("fixture.chats", {} :: { [string]: any })
local function session(id: string, title: string): any
	return { id = id, state = "ready", title = title, device = "dev-desk", harness = "claude-code", model = "claude-code/sonnet-5.5" }
end
fixture_chats:set_key({ "bot-vigie" }, {
	messages = {
		{ id = "v-1", role = "user", text = "Watch support@ and draft the replies. Never send without asking me.", at = "Dec 6, 9:12 AM" },
		{ id = "v-2", role = "assistant", text = "Understood. I'll read support@ every weekday at 09:00 and when you mention me, and draft each reply for you to approve.", at = "Dec 6, 9:12 AM" },
		{ id = "v-2b", role = "user", text = "Read the new mail in support@ and draft the replies.", injected = { kind = "trigger", trigger_id = "tr-vigie-morning", taint = "person", hops = 0 }, at = "Dec 10, 9:00 AM" },
		{ id = "v-2c", role = "user", text = "Two new issues mention export; worth a look for support.", injected = { kind = "bot_message", by = "bot-scout", hops = 1 }, at = "Dec 10, 9:01 AM" },
		{ id = "v-3", role = "assistant", text = "Three new mails this morning. Two answered from the docs; Lena's needs a reply, drafted and waiting for your approval.", at = "Dec 10, 9:03 AM" },
	},
	session = session("bot-vigie", "Vigie"),
})
fixture_chats:set_key({ "bot-scout" }, { messages = {}, session = session("bot-scout", "Scout") })

-- What the engine says of a trigger's last starts (`triggerLog`), newest
-- first: a page of 20 (a start, four skips folded into one line, …), then,
-- asked for older, the rest. And the last trigger put, whole
-- (`bot_last_trigger`), for the tests to read its fields.
local last_trigger = ui.state("bot_last_trigger", nil :: any)
-- (And the last answer to a held action, and the last grants set, whole.)
local last_resolve = ui.state("bot_last_resolve", nil :: any)
local last_grants = ui.state("bot_last_grants", nil :: any)
local last_crew = ui.state("bot_last_crew", nil :: any)
do
	local inner = orchestration.op
	local function iso(secs: number): string
		return os.date("!%Y-%m-%dT%H:%M:%SZ", secs) :: string
	end
	;(orchestration :: any).op = function(op: { [string]: any }): any
		local p = inner(op)
		-- (A crew given, its limits set, or taken away: the engine's state
		-- after, and the last limits sent, whole.)
		local crew: any = nil
		if op.op == "giveCrew" then
			crew = { devices = {} }
		elseif op.op == "updateOrchestrator" and type(op.crew) == "table" then
			local c: any = op.crew
			last_crew:set(c)
			crew = { devices = c.devices or {}, max_running = c.maxRunning }
		end
		if crew or op.op == "removeCrew" then
			local id = op.orchestratorId or op.id
			local now = table.clone(orchestration.now:peek())
			local list = {}
			for _, o in now.orchestrators or {} do
				-- (Limits change a crew it has, never give it one.)
				if o.id == id and (op.op ~= "updateOrchestrator" or o.crew ~= nil) then
					o = table.clone(o)
					o.crew = crew
				end
				table.insert(list, o)
			end
			now.orchestrators = list
			orchestration.now:set(now)
		end
		if op.op == "putTrigger" then
			last_trigger:set(op.trigger)
		elseif op.op == "resolveAction" then
			last_resolve:set(op)
		elseif op.op == "setGrants" then
			last_grants:set(op)
		elseif op.op == "heldArgs" then
			-- (The whole of what Vigie would send, its digest the call's.)
			return {
				after = function(_self: any, done: (any) -> (), _failed: ((any) -> ())?)
					done({
						args = {
							to = "lena.fischer@example.com",
							subject = "Re: Video export stops at 92%",
							body = "Bonjour Lena,\n\nMerci pour le rapport. La correction est dans la 0.42.3, sortie ce matin : mettez à jour et relancez l'export.\n\nSi l'export bloque encore, envoyez-nous le fichier du projet et le journal (Aide › Journal).\n\nL'équipe Zeron",
						},
						digest = "9f2c41d07ab35e18",
					})
				end,
			}
		elseif op.op == "triggerLog" then
			local entries: { any } = {}
			if op.before == nil then
				table.insert(entries, { triggerId = op.triggerId, at = iso(NOW - 3600), result = { kind = "fired" }, summary = "3 new mails" })
				table.insert(entries, { triggerId = op.triggerId, at = iso(NOW - 90000), result = { kind = "skipped", reason = "paused" }, summary = "", count = 4 })
				for i = 3, 20 do
					table.insert(entries, { triggerId = op.triggerId, at = iso(NOW - 86400 * i), result = { kind = "fired" }, summary = `Morning round {i}` })
				end
			else
				table.insert(entries, { triggerId = op.triggerId, at = iso(NOW - 86400 * 30), result = { kind = "fired" }, summary = "The first round" })
			end
			return {
				after = function(_self: any, done: (any) -> (), _failed: ((any) -> ())?)
					done({ entries = entries })
				end,
			}
		end
		return p
	end
end

ui.command { id = "bot.vigie", title = "Vigie", run = function()
	route.orchestrator("bot-vigie")
end }
ui.command { id = "bot.scout", title = "Scout", run = function()
	route.orchestrator("bot-scout")
end }
ui.command { id = "bot.orch", title = "Orchestrators", run = function()
	route.orchestrator("orc-orch")
end }
ui.command { id = "bot.new", title = "New bot", run = function()
	actions.new_bot()
end }
ui.command { id = "bot.make", title = "Make it a bot", run = function()
	actions.make_bot("own-relay")
end }
ui.command { id = "bot.crew", title = "Give Vigie a crew", run = function()
	actions.give_crew("bot-vigie")
end }
ui.command { id = "bot.no_triggers", title = "Vigie, nothing to start it", run = function()
	local now = table.clone(orchestration.now:peek())
	local list = {}
	for _, t in now.triggers or {} do
		if t.bot_id ~= "bot-vigie" then
			table.insert(list, t)
		end
	end
	now.triggers = list
	orchestration.now:set(now)
end }
-- Vigie's held action as the engine might say it: cut short, or past held.
local function with_action(change: (a: any) -> ())
	local now = table.clone(orchestration.now:peek())
	local asks = {}
	for _, a in now.asks or {} do
		if a.id == "ak-vigie-1" then
			a = table.clone(a)
			a.action = table.clone(a.action)
			change(a.action)
		end
		table.insert(asks, a)
	end
	now.asks = asks
	orchestration.now:set(now)
end
ui.command { id = "bot.action_cut", title = "The held action cut short", run = function()
	with_action(function(a: any)
		a.truncated = true
	end)
end }
ui.command { id = "bot.action_expired", title = "The held action expired", run = function()
	with_action(function(a: any)
		a.state = "expired"
	end)
end }
ui.command { id = "bot.gmail", title = "Capabilities: Gmail", run = function()
	route.capability("connectors", "gmail")
end }

ui.command { id = "bot.dark", title = "Dark", run = function()
	ui.theme.follow_system(false)
	ui.theme.current:set("zeron-dark")
end }
ui.command { id = "bot.light", title = "Light", run = function()
	ui.theme.follow_system(false)
	ui.theme.current:set("zeron-light")
end }

local _ = NOW
-- (The page fixture's orchestrator as a person finds it here: on its
-- conversation alone, its panel shut.)
require("@app/screens/orchestrator/panel_tabs").back("orc-orch")
require("@app/screens/shell/view").panels:set_key("orc-orch", nil)
route.orchestrator("bot-vigie")
return shell
