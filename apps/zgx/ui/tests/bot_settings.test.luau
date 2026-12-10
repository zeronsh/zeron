-- A bot's settings (screens/orchestrator/dialogs' sheet) on the sample's
-- bots (ui/bot_fixture.luau): one sheet in groups, a jump tab each
-- (Identity, Brain, Knows, Does, Runs; Crew an orchestrator's alone); a tab
-- brings its group into view; a group leads to the home of what it
-- describes (its page's panel tab); Brain says Instructions for a bot; Runs
-- says where it runs and its fuses; a bot's ends with Give it a crew.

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

local function open(id: string?): any
	local app = mount("bot_fixture.luau")
	app:resize(1440, 900)
	settle(app)
	app:set_state("orch_settings_of", id or "bot-vigie")
	app:set_state("orch_settings_open", true)
	settle(app)
	return app
end

local TABS = "#orch-settings-groups"

test("bot settings: one sheet in groups; a bot's has no Crew, and ends with Give it a crew", function()
	local app = open()
	for _, g in { "Identity", "Brain", "Knows", "Does", "Runs" } do
		expect(shown(app, `{TABS} >> role:tab "{g}"`)).to_be(true)
	end
	expect(shown(app, `{TABS} >> role:tab "Crew"`)).to_be(false)
	expect(shown(app, "#orch-settings-give-crew")).to_be(true)
	expect(shown(app, "#orch-settings-crew")).to_be(false)
	-- An orchestrator: its Crew, no way to one.
	app:set_state("orch_settings_of", "orc-orch")
	settle(app)
	expect(shown(app, `{TABS} >> role:tab "Crew"`)).to_be(true)
	expect(shown(app, "#orch-settings-crew")).to_be(true)
	expect(shown(app, "#orch-settings-give-crew")).to_be(false)
end)

test("bot settings: a tab brings its group into view", function()
	local app = open()
	expect(app:state("orch_set_offset")).to_be(0)
	app:click(`{TABS} >> role:tab "Runs"`)
	settle(app)
	expect((app:state("orch_set_offset") :: number) > 0).to_be(true)
	-- (Its controls within reach.)
	app:click("#orch-settings-archive")
	settle(app)
	expect(app:state("orch_calls")).to_contain("updateOrchestrator:archived=true,id=bot-vigie")
end)

test("bot settings: a group leads to where its thing lives", function()
	local app = open()
	app:click(`{TABS} >> role:tab "Does"`)
	settle(app)
	app:click("#orch-settings-can-use")
	settle(app)
	expect(app:state("orch_settings_open")).to_be(false)
	expect(((app:state("shell_panel_open") :: any) or {})["bot-vigie"]).to_be(true)
	expect(app:has('#panel-strip >> role:tab "Can use"')).to_be(true)
	expect(shown(app, "#orch-panel-can_use")).to_be(true)
end)

test("bot settings: Brain says Instructions; Knows its memory's first line; Runs where and how much", function()
	local app = open()
	expect(app:has('#orch-settings-brain >> role:textbox "Instructions"')).to_be(true)
	expect(app:text('#orch-settings-brain >> role:textbox "Instructions"')).to_contain("Draft, never send without asking.")
	expect(app:has('#orch-settings-knows >> "- Lena (video export) prefers French"')).to_be(true)
	expect(app:has('#orch-settings-runs >> "desk"')).to_be(true)
	expect(app:has('#orch-settings-runs >> "24"')).to_be(true)
	expect(app:has('#orch-settings-runs >> "Zeron\'s default"')).to_be(true)
	expect(app:has('#orch-settings-runs >> ~"3 ways to start"')).to_be(true)
end)

test("bot settings: Give it a crew asks once", function()
	local app = open()
	app:click(`{TABS} >> role:tab "Runs"`)
	settle(app)
	app:click('#orch-settings-give-crew >> role:button "Give it a crew…"')
	settle(app)
	expect(app:state("orch_settings_open")).to_be(false)
	expect(app:state("bot_crew_open")).to_be(true)
end)
