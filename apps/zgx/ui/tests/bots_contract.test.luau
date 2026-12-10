-- Bots on the wire (account/bots_wire, sent by account/orchestration):
-- what the app sends for the engine's bots contract (crates/proto
-- orchestration/{grants,trigger,flow}.rs, camel case), from the shapes the
-- host gives scripts (snake case); and the sample world's bots
-- (account/orchestration_sample) in that same shape.

local wire = require("@account/bots_wire")
local sample = require("@account/orchestration_sample")

test("bots contract: grants go as the wire has them, empty maps left out", function()
	local g = wire.grants({
		connectors = { gmail = { reads = "allowed", writes = "ask", tools = { delete_email = "off" } }, slack = { reads = "allowed", writes = "off", tools = {} } },
		plugins = {},
		message = { kind = "bots", bots = { "bot-vigie" } },
	})
	expect(g.connectors.gmail.writes).to_be("ask")
	expect(g.connectors.gmail.tools.delete_email).to_be("off")
	-- (An empty map reads as a list: left out, the engine's default empty.)
	expect(g.connectors.slack.tools).to_be(nil)
	expect(g.plugins).to_be(nil)
	expect(g.message.bots[1]).to_be("bot-vigie")
	expect(wire.grants({ message = { kind = "none" } }).message).to_be("none")
	-- Every bot: the default, left out.
	expect(wire.grants({ message = { kind = "all" } }).message).to_be(nil)
	expect(wire.grants(nil).connectors).to_be(nil)
	-- A class left out stays out: its default (writes Asks you), never filled.
	local only_tools = wire.grants({ connectors = { gmail = { tools = { send_email = "off" } } } })
	expect(only_tools.connectors.gmail.reads).to_be(nil)
	expect(only_tools.connectors.gmail.writes).to_be(nil)
	expect(only_tools.connectors.gmail.tools.send_email).to_be("off")
end)

test("bots contract: a trigger goes in camel case, its times as dates", function()
	local t = wire.trigger({
		id = "tr-1",
		bot_id = "bot-vigie",
		enabled = true,
		source = { kind = "schedule", at = { "09:00" }, every_minutes = 30, weekdays_only = true, tz = "Europe/Paris" },
		gate = { dedupe_key = "issue.number", matches = {} },
		["then"] = { kind = "start_flow", flow_id = "fl-1" },
		created = 1794470400,
		updated = 1794470400,
	})
	expect(t.botId).to_be("bot-vigie")
	expect(t.source.everyMinutes).to_be(30)
	expect(t.source.weekdaysOnly).to_be(true)
	expect(t.source.tz).to_be("Europe/Paris")
	expect(t["then"].kind).to_be("startFlow")
	expect(t["then"].flowId).to_be("fl-1")
	expect(t.gate.dedupeKey).to_be("issue.number")
	expect(t.gate.matches).to_be(nil)
	expect(t.createdAt).to_be("2026-11-12T08:00:00Z")
	-- A wake keeps its prompt; no gate, none sent.
	local wake = wire.trigger({ id = "t", bot_id = "b", source = { kind = "mention" }, ["then"] = { kind = "wake", prompt = "Hi" } })
	expect(wake["then"].prompt).to_be("Hi")
	expect(wake.gate).to_be(nil)
	expect(wake.enabled).to_be(true)
end)

test("bots contract: a flow's Bot and Action steps carry what they use and where they run", function()
	local f = sample.bots.flows[2]
	local w = wire.flow(f)
	expect(w.botId).to_be("bot-vigie")
	local action = w.workflow.nodes[3]
	expect(action.kind).to_be("action")
	expect(action.action.server).to_be("slack")
	expect(action.deviceId).to_be("dev-mac")
	expect(w.workflow.next_id).to_be(5)
	local triage = wire.flow(sample.bots.flows[1]).workflow.nodes[2]
	expect(triage.uses.skills[1]).to_be("triage")
	expect(triage.deviceId).to_be(nil)
end)

test("bots contract: a held action's answers carry its digest; Edit is Approve with the edits", function()
	local ask = sample.bots.asks[1]
	local approve = wire.resolve(ask, "approve")
	expect(approve.op).to_be("resolveAction")
	expect(approve.askId).to_be("ak-vigie-1")
	expect(approve.actionId).to_be("act-1")
	expect(approve.digest).to_be("9f2c41d07ab35e18")
	expect(approve.verdict.kind).to_be("approve")
	expect(approve.args).to_be(nil)
	expect(wire.resolve(ask, "approve", nil, { to = "lena@example.com" }).args.to).to_be("lena@example.com")
	local back = wire.resolve(ask, "send_back", "Shorter, in English", { to = "x" })
	expect(back.verdict.kind).to_be("sendBack")
	expect(back.verdict.words).to_be("Shorter, in English")
	-- (Only Approve carries arguments.)
	expect(back.args).to_be(nil)
	expect(wire.resolve(ask, "dismiss").verdict.kind).to_be("dismiss")
end)

test("bots contract: the sample's bots join a world apart, and read as bots", function()
	local world = sample.with_bots(sample)
	local ids: { [string]: any } = {}
	for _, o in world.now.orchestrators do
		ids[o.id] = o
	end
	expect(ids["bot-vigie"] ~= nil).to_be(true)
	expect(type(ids["bot-vigie"].crew) == "table").to_be(false)
	expect(type(ids["orc-orch"].crew) == "table").to_be(true)
	-- (The world it came from keeps its own.)
	for _, o in sample.now.orchestrators do
		expect(o.id ~= "bot-vigie").to_be(true)
	end
	-- Shifted to another now, its bots' clocks move with it.
	local later = sample.with_bots(sample.at(sample.NOW + 100))
	local state: any = nil
	for _, s in later.now.trigger_states do
		if s.trigger_id == "tr-vigie-morning" then
			state = s
		end
	end
	expect(state.next_due).to_be(sample.NOW + 52200 + 100)
	-- Every trigger names a bot of the world, and a flow it starts is one
	-- of that bot's.
	local flows: { [string]: any } = {}
	for _, f in world.now.flows do
		flows[f.id] = f
	end
	for _, t in world.now.triggers do
		expect(ids[t.bot_id] ~= nil).to_be(true)
		if t["then"].kind == "start_flow" then
			expect(flows[t["then"].flow_id].bot_id).to_be(t.bot_id)
		end
	end
end)
