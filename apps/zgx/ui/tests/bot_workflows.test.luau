-- A bot's workflows (screens/orchestrator/workflows, steps, flows) on the
-- sample's bots (ui/bot_fixture.luau, whose ops answer at once): its
-- Workflows, opened from its profile, list each one with what starts it and
-- its last run; a row opens the shipped editor on it over them, the panel
-- expanded over the conversation until asked back beside it; a Bot step says the
-- connectors it may use, an Action its connector, tool, arguments and whether it waits for
-- you; a step whose connector isn't on its machine is flagged, counted, and
-- Run asks first; an edit is sent as the flow's own row; the entry says what
-- starts it; New workflow makes one and opens it.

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

local function calls(app: any): string
	return app:state("orch_calls") :: string
end

-- Its Workflows, from its chat's panel's profile.
local function workflows_tab(app: any)
	app:click('#titlebar >> role:button "Panel"')
	settle(app)
	app:click("#bot-open-workflows")
	settle(app)
end

-- A bot's page, its Workflows open.
local function open(bot: string?): any
	local app = mount("bot_fixture.luau")
	app:resize(1440, 900)
	settle(app)
	if bot then
		app:command(bot)
		settle(app)
	end
	workflows_tab(app)
	return app
end

-- Its flow open on the field, step `node` selected.
local function step(app: any, row: string, node: string)
	app:click(row)
	settle(app)
	app:set_state("orch_flow_selected", { node = node })
	settle(app)
end

test("workflows: its Workflows list each one, what starts it and its last run", function()
	local app = open("bot.scout")
	expect(app:has('#orch-panel-workflows >> "Triage"')).to_be(true)
	expect(app:has('#orch-panel-workflows >> ~"An issue opens on zeronsh/zeron"')).to_be(true)
	expect(app:has('#orch-panel-workflows >> ~"Last run"')).to_be(true)
	-- Vigie's digest: its schedule is off, so by hand.
	app:command("bot.vigie")
	settle(app)
	-- (Each bot's panel its own: Vigie's shut.)
	workflows_tab(app)
	expect(app:has('#orch-panel-workflows >> ~"By hand"')).to_be(true)
end)

test("workflows: a row opens the shipped editor on it over them, over the conversation until asked back", function()
	local app = open()
	app:click("#bot-flow-fl-vigie-digest")
	settle(app)
	expect(app:has('#panel-strip >> role:tab "Evening digest"')).to_be(false)
	expect(app:has('#bot-profile-bar >> "Evening digest"')).to_be(true)
	expect(shown(app, "#orch-flow-view")).to_be(true)
	expect(app:has("#orch-flow-field")).to_be(true)
	-- (The canvas wants the room: the panel over the conversation.)
	expect(shown(app, "#transcript")).to_be(false)
	-- Its control brings the conversation back beside it.
	app:click("#panel-expand")
	settle(app)
	expect(shown(app, "#transcript")).to_be(true)
	expect(shown(app, "#orch-flow-view")).to_be(true)
	-- Back: its Workflows again.
	app:click("#bot-profile-back")
	settle(app)
	expect(app:has("#orch-flow-view")).to_be(false)
	expect(shown(app, "#orch-panel-workflows")).to_be(true)
end)

test("workflows: an Action says its call and whether it waits; its machine's lack is flagged", function()
	local app = open()
	step(app, "#bot-flow-fl-vigie-digest", "3")
	-- Slack is this desk's own: the step set to run on the macbook can't.
	expect(app:has('#orch-flow-flag >> "Slack isn\'t on macbook"')).to_be(true)
	expect(app:has("#orch-flow-flags >> \"1 step can't run where it's set\"")).to_be(true)
	local action = "#bot-step-action"
	expect(app:tree(`{action} >> role:button "Connector"`)).to_contain("Slack")
	expect(app:tree(`{action} >> role:button "Tool"`)).to_contain("post_message")
	-- Slack's writes ask you by the account's default.
	expect(app:has('#bot-step-level >> "It waits for your approval before it runs"')).to_be(true)
	expect(app:tree(`{action} >> role:textbox "Arguments"`)).to_contain("channel: #support")
	-- Run asks first.
	app:click("#orch-flow-run")
	settle(app)
	expect(shown(app, "#orch-flow-run-flags")).to_be(true)
	expect(app:has('#orch-flow-run-flags >> ~"Post to #support: Slack isn\'t on macbook"')).to_be(true)
end)

test("workflows: an Action's arguments, changed, go as the flow's own row", function()
	local app = open()
	step(app, "#bot-flow-fl-vigie-digest", "3")
	app:fill('#bot-step-action >> role:textbox "Arguments"', "channel: #team\ntext: {{steps.2.output}}")
	app:frames(60)
	-- (Sent once the edits rest.)
	app:frames(90)
	expect(calls(app)).to_contain("putFlow:flow=")
	-- A line that isn't one says so, and nothing goes.
	app:fill('#bot-step-action >> role:textbox "Arguments"', "just words")
	app:frames(60)
	app:frames(90)
	expect(app:has('#bot-step-action >> "Write each line as name: value"')).to_be(true)
end)

test("workflows: a Bot step says what it may use; the entry what starts it", function()
	local app = open("bot.scout")
	step(app, "#bot-flow-fl-scout-triage", "2")
	expect(app:has('#bot-step-uses >> role:checkbox "GitHub"')).to_be(true)
	-- (Skills aren't offered: the engine doesn't hold a step to them yet.)
	expect(app:has('#bot-step-uses >> role:textbox "Skills"')).to_be(false)
	app:set_state("orch_flow_selected", { node = "1" })
	settle(app)
	expect(app:has('#bot-step-starts >> "An issue opens on zeronsh/zeron"')).to_be(true)
	app:click("#bot-step-add-start")
	settle(app)
	-- A new start for this workflow.
	expect(app:state("bot_trigger_open")).to_be(true)
	expect(app:state("bot_trigger_then")).to_be("flow")
	expect(app:state("bot_trigger_flow")).to_be("fl-scout-triage")
end)

test("workflows: New workflow makes one of the bot's own and opens it", function()
	local app = open("bot.scout")
	app:click("#bot-flows-new >> role:button")
	settle(app)
	expect(calls(app)).to_contain("putFlow:flow=")
	expect(shown(app, "#orch-flow-view")).to_be(true)
	expect(app:has("#orch-flow-field")).to_be(true)
end)
