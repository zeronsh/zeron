-- A bot's page, its chat (screens/chat/session, its head
-- screens/orchestrator/head), in the sample world with its bots
-- (ui/bot_fixture.luau, whose ops answer at once): a bot without a crew
-- opens on its conversation, its panel shut; its head says what it is, when
-- it next starts and what it can use, each chip opening its tab of the
-- chat's panel (screens/orchestrator/panel_tabs); the panel's home lists
-- what the bot has (an orchestrator opens on its Tasks and Crew); Runs
-- when, Can use and Memory say their part and change it; the keys reach a
-- chip and the tab it opens. And the three doors: New bot from one
-- sentence, Make it a bot… on a chat, Give it a crew.

local function settle(app: any)
	app:frames(30)
end

local function open(w: number?, h: number?): any
	local app = mount("bot_fixture.luau")
	app:resize(w or 1440, h or 900)
	settle(app)
	return app
end

-- Whether a node shows (there, and not hidden).
local function shown(app: any, sel: string): boolean
	if not app:has(sel) then
		return false
	end
	local first = string.match(app:tree(sel), "[^\n]+") or ""
	return string.find(first, " hidden", 1, true) == nil
end

-- The ops asked, one a line.
local function calls(app: any): string
	return app:state("orch_calls") :: string
end
local function asked(app: any, op: string): boolean
	for line in (calls(app) .. "\n"):gmatch("([^\n]*)\n") do
		if string.find(line, op .. ":", 1, true) == 1 then
			return true
		end
	end
	return false
end
local function line_of(app: any, op: string): string
	for line in (calls(app) .. "\n"):gmatch("([^\n]*)\n") do
		if string.find(line, op .. ":", 1, true) == 1 then
			return line
		end
	end
	return ""
end

-- Tab until `sel` holds the keys (at most `n` presses).
local function tab_to(app: any, sel: string, n: number?): boolean
	for _ = 1, n or 40 do
		if app:has(sel) and string.find(string.match(app:tree(sel), "[^\n]+") or "", "focused", 1, true) then
			return true
		end
		app:key("Tab")
		app:frames(2)
	end
	return false
end

-- Tab until the keys are somewhere in `sel` (at most `n` presses).
local function tab_into(app: any, sel: string, n: number?): boolean
	for _ = 1, n or 40 do
		app:key("Tab")
		app:frames(2)
		if app:has(sel) and string.find(app:tree(sel), "focused", 1, true) then
			return true
		end
	end
	return false
end

-- The chat's panel (screens/panel): its switch in the title bar, and
-- whether it's open for chat `id`.
local PANEL = '#titlebar >> role:button "Panel"'
local function panel_open(app: any, id: string): boolean
	return ((app:state("shell_panel_open") :: any) or {})[id] == true
end

test("bot page: a bot opens on its conversation, its head saying what it is", function()
	local app = open()
	expect(app:has('#orch-name >> "Vigie"')).to_be(true)
	expect(app:has('#orch-goal >> "Watch support@ and draft the replies."')).to_be(true)
	expect(shown(app, "#transcript")).to_be(true)
	-- Its panel shut until asked for; no crew to count.
	expect(panel_open(app, "bot-vigie")).to_be(false)
	expect(shown(app, "#orch-crew-count")).to_be(false)
	-- When it next starts, what it can use.
	expect(shown(app, "#bot-chip-next")).to_be(true)
	expect(app:has('#bot-chip-next >> ~"Next"')).to_be(true)
	-- (Sentry, a local program whose calls can't be held, isn't given to it
	-- while its writes are off.)
	expect(app:has('#bot-chip-can-use >> "Gmail, GitHub +1"')).to_be(true)
end)

test("bot page: a head chip opens the panel on its tab", function()
	local app = open()
	app:click("#bot-chip-next")
	settle(app)
	expect(panel_open(app, "bot-vigie")).to_be(true)
	expect(app:has('#panel-strip >> role:tab "Runs when"')).to_be(true)
	expect(shown(app, "#orch-panel-runs")).to_be(true)
	expect(app:has('#orch-panel-runs >> "Weekdays at 09:00"')).to_be(true)
	-- The panel's switch shuts it; another chip opens it on its tab, beside
	-- the first.
	app:click(PANEL)
	settle(app)
	expect(panel_open(app, "bot-vigie")).to_be(false)
	app:click("#bot-chip-can-use")
	settle(app)
	expect(panel_open(app, "bot-vigie")).to_be(true)
	expect(shown(app, "#orch-panel-can_use")).to_be(true)
	expect(shown(app, "#orch-panel-runs")).to_be(false)
	expect(app:has('#panel-strip >> role:tab "Runs when"')).to_be(true)
	expect(app:has('#panel-strip >> role:tab "Can use"')).to_be(true)
end)

test("bot page: its panel's home lists what it has, each a tab; an orchestrator opens on Tasks and Crew", function()
	local app = open()
	app:click(PANEL)
	settle(app)
	expect(shown(app, "#panel-home-bot")).to_be(true)
	for _, kind in { "workflows", "runs", "can_use", "memory" } do
		expect(shown(app, `#bot-open-{kind}`)).to_be(true)
	end
	expect(shown(app, "#bot-open-tasks")).to_be(false)
	expect(shown(app, "#bot-open-crew")).to_be(false)
	-- Beside each, what its head's chip says.
	expect(app:has('#bot-open-runs >> ~"Next"')).to_be(true)
	expect(app:has('#bot-open-can_use >> "Gmail, GitHub +1"')).to_be(true)
	-- A row opens its tab; asked again, the same tab.
	app:click("#bot-open-runs")
	settle(app)
	expect(shown(app, "#orch-panel-runs")).to_be(true)
	app:click('#panel-strip >> role:button "New Tab"')
	settle(app)
	app:click("#bot-open-runs")
	settle(app)
	expect(app:count('#panel-strip >> role:tab "Runs when"')).to_be(1)
	-- An orchestrator, shown for the first time: its panel open on its
	-- Tasks, its Crew beside them; its home has both.
	app:command("bot.orch")
	settle(app)
	expect(panel_open(app, "orc-orch")).to_be(true)
	expect(app:has('#panel-strip >> role:tab "Tasks"')).to_be(true)
	expect(app:has('#panel-strip >> role:tab "Crew"')).to_be(true)
	expect(shown(app, "#orch-panel-tasks")).to_be(true)
	app:click('#panel-strip >> role:button "New Tab"')
	settle(app)
	expect(shown(app, "#bot-open-tasks")).to_be(true)
	expect(shown(app, "#bot-open-crew")).to_be(true)
	expect(shown(app, "#bot-open-runs")).to_be(true)
end)

test("bot page: Runs when says each trigger in plain words; a switch turns one off", function()
	local app = open()
	app:click("#bot-chip-next")
	settle(app)
	expect(app:has('#orch-panel-runs >> "When you mention it in a chat"')).to_be(true)
	-- What it does then: its prompt, or the workflow it starts.
	expect(app:has('#orch-panel-runs >> ~"Read the new mail in support@"')).to_be(true)
	expect(app:has('#orch-panel-runs >> "Every day at 18:00"')).to_be(true)
	expect(app:has('#orch-panel-runs >> ~"Starts Evening digest"')).to_be(true)
	app:click('#orch-panel-runs >> role:switch "When you mention it in a chat"')
	settle(app)
	local line = line_of(app, "putTrigger")
	expect(line).never.to_be("")
	-- With none, what starts it now and how.
	app:command("bot.no_triggers")
	settle(app)
	expect(app:has('#orch-panel-runs >> "It runs when you write to it"')).to_be(true)
end)

test("bot page: Can use shows each connector's level, what changed, and what its machine lacks", function()
	local app = open()
	app:click("#bot-chip-can-use")
	settle(app)
	local panel = "#orch-panel-can_use"
	-- Gmail: its own, writes asking; Sentry: reads only, changed from the
	-- account's; Slack and GitHub: the account's default.
	expect(app:has(`{panel} >> "Gmail"`)).to_be(true)
	expect(app:has(`{panel} >> "Sentry"`)).to_be(true)
	expect(app:tree(panel)).to_contain('"Reads"')
	expect(app:tree(panel)).to_contain('"Asks you"')
	expect(app:tree(panel)).to_contain('"Changed"')
	expect(app:has(`{panel} >> "Every bot"`)).to_be(true)
	-- Scout lives on the Cloud: Slack and Sentry, this desk's own, aren't
	-- there.
	app:command("bot.scout")
	settle(app)
	app:click("#bot-chip-can-use")
	settle(app)
	expect(app:has(`{panel} >> ~"Not on Cloud"`)).to_be(true)
	expect(app:has(`{panel} >> "Vigie"`)).to_be(true)
end)

test("bot page: Memory shows what it keeps, and Save sends your edit", function()
	local app = open()
	app:click(PANEL)
	settle(app)
	app:click("#bot-open-memory")
	settle(app)
	expect(app:has('#bot-memory >> ~"Lena (video export) prefers French"')).to_be(true)
	app:click("#bot-memory-edit")
	settle(app)
	app:type('#bot-memory-write >> role:textbox "Memory"', "- Ana handles refunds")
	app:click("#bot-memory-save")
	settle(app)
	expect(line_of(app, "updateOrchestrator")).to_contain("notes=")
end)

test("bot page: the keys reach a head chip, and the tab it opens", function()
	local app = open()
	expect(tab_to(app, "#bot-chip-can-use")).to_be(true)
	app:key("Enter")
	settle(app)
	expect(panel_open(app, "bot-vigie")).to_be(true)
	expect(shown(app, "#orch-panel-can_use")).to_be(true)
	-- And on, into the tab's own controls.
	expect(tab_into(app, "#orch-panel-can_use")).to_be(true)
end)

test("new bot: one sentence, then Zeron's proposal; Create makes a bot without a crew, and what starts it", function()
	local app = open()
	app:command("bot.new")
	settle(app)
	expect(app:has('role:dialog >> "New bot"')).to_be(true)
	-- Next with nothing said: the sentence says what it needs, no step on.
	expect(app:has('#bot-new-sentence >> "Say what it should do"')).to_be(false)
	app:click('role:dialog >> role:button "Next"')
	settle(app)
	expect(shown(app, "#bot-new-proposal")).to_be(false)
	expect(app:has('#bot-new-sentence >> "Say what it should do"')).to_be(true)
	app:type('#bot-new-sentence >> role:textbox "What should it do?"', "Watch the release channel and sum it up")
	settle(app)
	expect(app:has('#bot-new-sentence >> "Say what it should do"')).to_be(false)
	app:click('role:dialog >> role:button "Next"')
	settle(app)
	expect(shown(app, "#bot-new-proposal")).to_be(true)
	-- What it's for is the sentence; a name proposed; the lines to change.
	expect(app:tree('#bot-new-proposal >> role:textbox "What it\'s for"')).to_contain("Watch the release channel")
	expect(app:has('#bot-new-proposal >> "Runs when"')).to_be(true)
	expect(app:has('#bot-new-proposal >> "Can use"')).to_be(true)
	expect(app:has('#bot-new-proposal >> "Runs on"')).to_be(true)
	expect(app:has('#bot-new-proposal >> "Crew"')).to_be(true)
	-- Back to the sentence, kept; on again unchanged, the proposal as left.
	app:type('#bot-new-proposal >> role:textbox "Name"', "Herald")
	app:click('role:dialog >> role:button "Back"')
	settle(app)
	expect(shown(app, "#bot-new-sentence")).to_be(true)
	expect(app:tree('#bot-new-sentence >> role:textbox "What should it do?"')).to_contain("Watch the release channel")
	expect(shown(app, 'role:dialog >> role:button "Back"')).to_be(false)
	app:click('role:dialog >> role:button "Next"')
	settle(app)
	expect(app:tree('#bot-new-proposal >> role:textbox "Name"')).to_contain("Herald")
	app:click('role:dialog >> role:button "Create bot"')
	settle(app)
	local create = line_of(app, "createOrchestrator")
	expect(create).to_contain("crew=false")
	expect(create).to_contain("goal=Watch the release channel and sum it up")
	-- What starts it (a mention, as proposed), and its face.
	expect(asked(app, "putTrigger")).to_be(true)
	expect(line_of(app, "updateOrchestrator")).to_contain("face=")
end)

test("make it a bot: a chat's proposal sends makeBot, its name the chat's", function()
	local app = open()
	app:command("bot.make")
	settle(app)
	expect(app:has('role:dialog >> "Make it a bot"')).to_be(true)
	expect(app:tree('#bot-new-proposal >> role:textbox "Name"')).to_contain("Relay reconnect flake")
	app:click('role:dialog >> role:button "Make it a bot"')
	settle(app)
	expect(line_of(app, "makeBot")).to_contain("chatId=own-relay")
	expect(asked(app, "promoteChat")).to_be(false)
end)

test("make it a bot: with a crew asked for, the chat becomes an orchestrator as it always could", function()
	local app = open()
	app:command("bot.make")
	settle(app)
	app:click('#bot-new-proposal >> role:switch "Crew"')
	app:frames(5)
	app:click('role:dialog >> role:button "Make it a bot"')
	settle(app)
	expect(line_of(app, "promoteChat")).to_contain("chatId=own-relay,name=Relay reconnect flake")
	expect(asked(app, "makeBot")).to_be(false)
end)

test("give it a crew: asked once, then giveCrew", function()
	local app = open()
	app:command("bot.crew")
	settle(app)
	expect(app:has('role:dialog >> "Give Vigie a crew?"')).to_be(true)
	app:click('role:dialog >> role:button "Give it a crew"')
	settle(app)
	expect(line_of(app, "giveCrew")).to_contain("orchestratorId=bot-vigie")
end)
