-- A bot's settings (screens/orchestrator/dialogs' form), edited in its
-- profile (its chat's panel) on the sample's bots (ui/bot_fixture.luau): in
-- groups (Identity, Brain, Runs; Crew an orchestrator's alone, a bot's ends
-- with Give it a crew); Brain says Instructions for a bot; Runs says where
-- it runs and its fuses, and archives it; Cancel leaves it as it was; the
-- sidebar's Settings… opens it there too.

local function settle(app: any)
	app:frames(30)
end

local function shown(app: any, sel: string): boolean
	if not app:has(sel) then
		return false
	end
	local first = string.match(app:tree(sel), "[^\n]+") or ""
	return string.find(first, " hidden", 1, true) == nil
end

-- Vigie's page, its settings open from its profile's gear.
local function open(): any
	local app = mount("bot_fixture.luau")
	app:resize(1440, 900)
	settle(app)
	app:click('#titlebar >> role:button "Panel"')
	settle(app)
	app:click("#orch-settings")
	settle(app)
	return app
end

test("bot settings: in groups; a bot's has no Crew, and ends with Give it a crew", function()
	local app = open()
	for _, g in { "identity", "brain", "runs" } do
		expect(shown(app, `#orch-settings-{g}`)).to_be(true)
	end
	expect(shown(app, "#orch-settings-give-crew")).to_be(true)
	expect(shown(app, "#orch-settings-crew")).to_be(false)
	-- An orchestrator's (its page, its profile): its Crew, no way to one.
	app:command("orch.settings")
	settle(app)
	expect(app:state("orch_route")).to_be("session:orc-orch")
	expect(shown(app, "#orch-settings-crew")).to_be(true)
	expect(shown(app, "#orch-settings-give-crew")).to_be(false)
end)

test("bot settings: Brain says Instructions; Runs where and how much, and archives it", function()
	local app = open()
	expect(app:has('#orch-settings-brain >> role:textbox "Instructions"')).to_be(true)
	expect(app:text('#orch-settings-brain >> role:textbox "Instructions"')).to_contain(
		"Draft, never send without asking."
	)
	expect(app:has('#orch-settings-runs >> "desk"')).to_be(true)
	expect(app:has('#orch-settings-runs >> "24"')).to_be(true)
	expect(app:has('#orch-settings-runs >> "Zeron\'s default"')).to_be(true)
	app:scroll("#orch-settings-scroll", 2000)
	settle(app)
	app:click("#orch-settings-archive")
	settle(app)
	expect(app:state("orch_calls")).to_contain("updateOrchestrator:archived=true,id=bot-vigie")
end)

test("bot settings: Cancel leaves it as it was, back on its profile", function()
	local app = open()
	app:fill('#orch-settings-identity >> role:textbox "Name"', "Not kept")
	settle(app)
	app:click("#orch-settings-cancel")
	settle(app)
	expect(app:state("orch_settings_open")).to_be(false)
	expect(shown(app, "#bot-profile")).to_be(true)
	expect(app:has('#orch-name >> "Vigie"')).to_be(true)
	expect(string.find(app:state("orch_calls") :: string, "name=", 1, true)).to_be(nil)
end)

test("bot settings: Give it a crew asks once", function()
	local app = open()
	app:scroll("#orch-settings-scroll", 2000)
	settle(app)
	app:click('#orch-settings-give-crew >> role:button "Give it a crew…"')
	settle(app)
	expect(app:state("orch_settings_open")).to_be(false)
	expect(app:state("bot_crew_open")).to_be(true)
end)

test("bot settings: the sidebar's Settings… opens them in its profile", function()
	local app = mount("bot_fixture.luau")
	app:resize(1440, 900)
	settle(app)
	app:right_click('#sidebar-orchestration >> role:button "Scout"')
	settle(app)
	app:click('role:menuitem "Settings…"')
	settle(app)
	expect(app:state("orch_route")).to_be("session:bot-scout")
	expect(((app:state("shell_panel_open") :: any) or {})["bot-scout"]).to_be(true)
	expect(shown(app, "#orch-settings")).to_be(true)
	expect(app:text('#orch-settings-identity >> role:textbox "Name"')).to_contain("Scout")
end)
