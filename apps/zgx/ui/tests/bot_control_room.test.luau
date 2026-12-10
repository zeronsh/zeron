-- The Control room with bots (ds/orch_map_model, screens/control/page): every
-- bot is a hub from the first one, crew or not; a bot's hub says it has no
-- crew and when it next starts; the head counts bots; what a bot needs from
-- you is in Needs you; a first bot without a crew ends the invitation.

local model = require("@ds/orch_map_model")
local sample = require("@account/orchestration_sample")

local function settle(app: any)
	app:frames(30)
end

-- The sample's world with its bots, as the Map reads it.
local function world(): any
	local w = sample.with_bots(sample)
	local chats: { [string]: any } = {}
	for _, c in w.chats do
		chats[c.id] = c
	end
	return { here = "dev-desk", devices = w.devices, chats = chats, show = "all", clock = sample.NOW, projects = {}, now = w.now }
end

test("bot control room: every bot is a hub, crew or not; a bot's says it has none and when it next starts", function()
	local f = model.fleet(world())
	local vigie = f.threads["bot-vigie"]
	local scout = f.threads["bot-scout"]
	local orch = f.threads["orc-orch"]
	expect(vigie ~= nil and vigie.kind == "orchestrator").to_be(true)
	expect(scout ~= nil and scout.kind == "orchestrator").to_be(true)
	expect(vigie.crewed).to_be(false)
	expect(orch.crewed).to_be(true)
	-- Vigie's soonest start (its morning round; its digest is off).
	expect(vigie.next_due).to_be(sample.NOW + 52200)
	-- Scout's GitHub trigger has no time to come.
	expect(scout.next_due).to_be(nil)
	-- On the machine its chat lives on.
	expect(scout.device).to_be("dev-cloud")
end)

test("bot control room: the head counts bots, and a bot's Approval is in Needs you", function()
	local app = mount("bot_fixture.luau")
	app:resize(1600, 1000)
	settle(app)
	app:command("orch.control")
	settle(app)
	-- Orchestrators, Exnomic VPN, CI speed, and the two bots.
	expect(app:tree("#control-summary")).to_contain('"5 bots"')
	if app:has("#control-needs-float >> .orch-asks-more") then
		app:click("#control-needs-float >> .orch-asks-more")
		settle(app)
	end
	expect(app:has('#control-needs-float >> ~"Send this reply to Lena Fischer?"')).to_be(true)
end)

test("bot control room: a first bot, without a crew, ends the invitation", function()
	local app = mount("bot_fixture.luau")
	app:resize(1600, 1000)
	settle(app)
	app:command("orch.control")
	settle(app)
	local n = table.clone(app:state("orchestration") :: any)
	local only = {}
	for _, o in n.orchestrators do
		if o.kind == "brain_dump" then
			table.insert(only, o)
		end
	end
	n.orchestrators = only
	app:set_state("orchestration", n)
	settle(app)
	expect(app:has("#control-invite")).to_be(true)
	-- Vigie alone, no crew: the Control room is there.
	for _, o in (sample.bots.orchestrators :: any) do
		if o.id == "bot-vigie" then
			table.insert(only, o)
		end
	end
	n.orchestrators = only
	app:set_state("orchestration", table.clone(n))
	settle(app)
	expect(app:has("#control-invite")).to_be(false)
end)
