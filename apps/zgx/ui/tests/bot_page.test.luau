-- A bot's page, its chat (screens/chat/session), in the sample world with
-- its bots (ui/bot_fixture.luau, whose ops answer at once): a bot opens on
-- its conversation alone, no band over it, its panel shut. Its panel's home
-- is its profile (screens/orchestrator/panel_tabs), its content inline: who
-- it is and how it stands, its routines, what it remembers, what it's
-- working on, its limits; what a group's action opens shows in the home's
-- place with the way back, never a tab; its limits' Edit edits its settings
-- there, saved in place; under it, Orchestrate takes its limits before it
-- gives it a crew, and asks before it stands down. Its routines, Can use and
-- Memory say their part and change it; the keys reach a row and what it
-- opens. And the three doors: New bot from one sentence, Make it a bot… on a
-- chat, Give it a crew; and an agent's proposals in its conversation.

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

-- Its panel opened, its profile there; then thing `kind` opened from it.
local function profile(app: any)
	app:click(PANEL)
	settle(app)
end
-- The panel's home scrolled until `sel` shows whole.
local function box(app: any, sel: string): { y: number, h: number }
	local first = string.match(app:tree(sel, 0), "[^\n]+") or ""
	local y, h = string.match(first, " %-?[%d%.]+,(%-?[%d%.]+) [%d%.]+x([%d%.]+)")
	return { y = tonumber(y) or 0, h = tonumber(h) or 0 }
end
local function into_view(app: any, sel: string)
	local at, view = box(app, sel), box(app, "#panel-empty")
	if at.y + at.h > view.y + view.h then
		app:scroll("#panel-empty", at.y + at.h - view.y - view.h + 24)
		settle(app)
	end
end
local ORCHESTRATE = "#orch-orchestrate-row >> role:switch"
local function thing(app: any, kind: string)
	profile(app)
	app:click(`#bot-open-{kind}`)
	settle(app)
end

test("bot page: a bot opens on its conversation alone, no band over it", function()
	local app = open()
	expect(shown(app, "#transcript")).to_be(true)
	expect(panel_open(app, "bot-vigie")).to_be(false)
	expect(app:has("#orch-name")).to_be(false)
end)

test(
	"bot page: its panel's home is its profile, its content inline; See all and Edit open in its place; Orchestrate starts a crew and stands it down",
	function()
		local app = open()
		profile(app)
		-- Who it is and how it stands; its routines, what it remembers first,
		-- its limits in a sentence; its workflows and what it can use.
		expect(shown(app, "#bot-profile")).to_be(true)
		expect(app:has('#orch-name >> "Vigie"')).to_be(true)
		expect(app:has('#bot-status >> "Waiting on you"')).to_be(true)
		expect(app:has('#orch-goal >> "Watch support@ and draft the replies."')).to_be(true)
		-- (Its face edits it; no tab, so no band over the home.)
		expect(app:tree("#bot-face", 0)).to_contain('button "Edit Vigie"')
		expect(shown(app, "#panel-strip")).to_be(false)
		expect(app:has('#bot-routines >> "Weekdays at 09:00"')).to_be(true)
		expect(app:has('#bot-remembers >> "Lena (video export) prefers French"')).to_be(true)
		expect(app:text("#bot-limits-line")).to_contain("Runs on desk.")
		expect(app:text("#bot-limits-line")).to_contain("Asks you before it writes to")
		-- (A bot without a crew: nothing it's working on.)
		expect(shown(app, "#bot-working-on")).to_be(false)
		-- (Sentry, a local program whose calls can't be held, isn't given to it
		-- while its writes are off.)
		expect(app:has('#bot-open-can_use >> "Gmail, GitHub +1"')).to_be(true)
		-- See all opens its memory in the profile's place, no tab; back, the
		-- profile.
		app:click("#bot-open-memory")
		settle(app)
		expect(shown(app, "#bot-memory")).to_be(true)
		expect(shown(app, "#bot-profile")).to_be(false)
		expect(app:has('#panel-strip >> role:tab "Memory"')).to_be(false)
		app:click("#bot-profile-back")
		settle(app)
		expect(shown(app, "#bot-profile")).to_be(true)
		expect(app:has("#bot-memory")).to_be(false)
		-- Its limits' Edit: its settings in place, as they are; a new name saved.
		app:click("#bot-limits-edit")
		settle(app)
		expect(shown(app, "#orch-settings")).to_be(true)
		expect(shown(app, "#bot-profile")).to_be(false)
		expect(app:text('#orch-settings-identity >> role:textbox "Name"')).to_contain("Vigie")
		app:fill('#orch-settings-identity >> role:textbox "Name"', "Vigie support")
		settle(app)
		app:click("#orch-settings-save")
		settle(app)
		expect(line_of(app, "updateOrchestrator")).to_contain("name=Vigie support")
		expect(shown(app, "#bot-profile")).to_be(true)
		-- Orchestrate, under its profile: its limits first, nothing asked yet;
		-- Start sends them in one `orchestrateChat`, what it asks before and
		-- whether it stops by itself among them; switched off, it asks before
		-- it stands down.
		into_view(app, "#panel-home-orchestrate")
		expect(shown(app, "#orch-orchestrate-about")).to_be(true)
		expect(shown(app, "#orch-orchestrate-limits")).to_be(false)
		app:click(ORCHESTRATE)
		settle(app)
		expect(shown(app, "#orch-orchestrate-limits")).to_be(true)
		expect(app:has('#orch-orchestrate-asks >> role:checkbox "Publishing or merging"')).to_be(true)
		expect(asked(app, "orchestrateChat")).to_be(false)
		into_view(app, '#orch-orchestrate-limits >> role:checkbox "Starting each new thread"')
		app:click('#orch-orchestrate-limits >> role:checkbox "Starting each new thread"')
		app:click('#orch-orchestrate-limits >> role:checkbox ~"stops orchestrating by itself"')
		settle(app)
		into_view(app, "#orch-orchestrate-start")
		app:click("#orch-orchestrate-start")
		settle(app)
		expect(line_of(app, "orchestrateChat")).to_contain("chatId=bot-vigie")
		local sent = (app:state("bot_last_orchestrate") :: any) or {}
		expect(sent.crew.maxRunning).to_be(3)
		expect(table.concat(sent.askBefore or {}, "|")).to_be(
			"publishing or merging|touching anything outside this project|starting each new thread"
		)
		expect(sent.untilDone).to_be(true)
		expect(shown(app, "#orch-orchestrate-on")).to_be(true)
		expect(app:has('#orch-orchestrate-row >> "Orchestrating"')).to_be(true)
		expect(app:text("#orch-orchestrate-summary")).to_contain("Told to ask you before publishing or merging")
		app:click(ORCHESTRATE)
		settle(app)
		expect(shown(app, "#orch-orchestrate-down")).to_be(true)
		expect(asked(app, "standDown")).to_be(false)
		into_view(app, "#orch-orchestrate-stand-down")
		app:click("#orch-orchestrate-stand-down")
		settle(app)
		expect(line_of(app, "standDown")).to_contain("id=bot-vigie,mode=now")
		expect(shown(app, "#orch-orchestrate-about")).to_be(true)
		expect(shown(app, "#orch-orchestrate-on")).to_be(false)
		-- Standing down as its threads finish: it says so, and Keep
		-- orchestrating asks again.
		app:command("bot.finishing")
		settle(app)
		expect(app:has('#orch-orchestrate-row >> "Standing down when the crew finishes"')).to_be(true)
		into_view(app, "#orch-orchestrate-resume")
		app:click("#orch-orchestrate-resume")
		settle(app)
		expect(line_of(app, "orchestrateChat")).to_contain("chatId=bot-vigie")
		-- An orchestrator opens on its conversation, as any chat does; its
		-- profile says what it's working on, its crew among it.
		app:command("bot.orch")
		settle(app)
		expect(panel_open(app, "orc-orch")).to_be(false)
		profile(app)
		expect(shown(app, "#bot-working-on")).to_be(true)
		expect(app:has('#bot-working-on >> "Control room"')).to_be(true)
		expect(app:has('#bot-open-crew >> "3 of 4 working"')).to_be(true)
		app:click("#bot-open-tasks")
		settle(app)
		expect(shown(app, "#orch-panel-tasks")).to_be(true)
	end
)

test("bot page: its routines say each trigger in plain words; a routine opens its editor", function()
	local app = open()
	profile(app)
	expect(app:has('#bot-routines >> "When you mention it in a chat"')).to_be(true)
	-- What it does then: its prompt, or the workflow it starts.
	expect(app:has('#bot-routines >> ~"Read the new mail in support@"')).to_be(true)
	expect(app:has('#bot-routines >> "Every day at 18:00"')).to_be(true)
	expect(app:has('#bot-routines >> "Starts Evening digest"')).to_be(true)
	app:click('#bot-routines >> role:button ~"When you mention it in a chat"')
	settle(app)
	expect(app:has('role:dialog >> "When you mention it in a chat"')).to_be(true)
	app:key("Escape")
	settle(app)
	-- With none, what starts it now.
	app:command("bot.no_triggers")
	settle(app)
	expect(app:has('#bot-routines >> "It runs when you write to it"')).to_be(true)
end)

test("bot page: Can use shows each connector's level, what changed, and what its machine lacks", function()
	local app = open()
	thing(app, "can_use")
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
	thing(app, "can_use")
	expect(app:has(`{panel} >> ~"Not on Cloud"`)).to_be(true)
	expect(app:has(`{panel} >> "Vigie"`)).to_be(true)
end)

test("bot page: Memory shows what it keeps, and Save sends your edit", function()
	local app = open()
	thing(app, "memory")
	expect(app:has('#bot-memory >> ~"Lena (video export) prefers French"')).to_be(true)
	app:click("#bot-memory-edit")
	settle(app)
	app:type('#bot-memory-write >> role:textbox "Memory"', "- Ana handles refunds")
	app:click("#bot-memory-save")
	settle(app)
	expect(line_of(app, "updateOrchestrator")).to_contain("notes=")
end)

test("bot page: the keys reach a profile row, and what it opens", function()
	local app = open()
	profile(app)
	expect(tab_to(app, "#bot-open-can_use", 120)).to_be(true)
	app:key("Enter")
	settle(app)
	expect(shown(app, "#orch-panel-can_use")).to_be(true)
	-- And on, into its own controls.
	expect(tab_into(app, "#orch-panel-can_use")).to_be(true)
end)

test("new bot: one sentence, then Zeron's proposal; Create makes a bot without a crew, and what starts it", function()
	local app = open()
	app:command("bot.new")
	settle(app)
	expect(app:has('role:dialog >> "New bot"')).to_be(true)
	app:type('#bot-new-sentence >> role:textbox "What should it do?"', "Watch the release channel and sum it up")
	app:click('role:dialog >> role:button "Next"')
	settle(app)
	expect(shown(app, "#bot-new-proposal")).to_be(true)
	-- What it's for is the sentence; a name proposed; the lines to change.
	expect(app:tree('#bot-new-proposal >> role:textbox "What it\'s for"')).to_contain("Watch the release channel")
	expect(app:has('#bot-new-proposal >> "Runs when"')).to_be(true)
	expect(app:has('#bot-new-proposal >> "Can use"')).to_be(true)
	expect(app:has('#bot-new-proposal >> "Runs on"')).to_be(true)
	expect(app:has('#bot-new-proposal >> "Crew"')).to_be(true)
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
	expect(asked(app, "orchestrateChat")).to_be(false)
end)

test("make it a bot: with a crew asked for, the bot orchestrates too", function()
	local app = open()
	app:command("bot.make")
	settle(app)
	app:click('#bot-new-proposal >> role:switch "Crew"')
	app:frames(5)
	app:click('role:dialog >> role:button "Make it a bot"')
	settle(app)
	expect(line_of(app, "makeBot")).to_contain("chatId=own-relay")
	expect(line_of(app, "orchestrateChat")).to_contain("chatId=own-relay")
end)

test("give it a crew: asked once, then orchestrateChat", function()
	local app = open()
	app:command("bot.crew")
	settle(app)
	expect(app:has('role:dialog >> "Give Vigie a crew?"')).to_be(true)
	app:click('role:dialog >> role:button "Give it a crew"')
	settle(app)
	expect(line_of(app, "orchestrateChat")).to_contain("chatId=bot-vigie")
end)

test("proposal to orchestrate: under its reply; Adjust limits opens them filled, Start answers it", function()
	local app = open()
	app:command("bot.proposals")
	settle(app)
	local card = "#orch-proposal-ak-prop-orch"
	expect(shown(app, card)).to_be(true)
	expect(app:has(`{card} >> "Orchestrate this chat with a crew of 3?"`)).to_be(true)
	expect(app:has(`{card} >> "Threads: Windows installer, Code signing, Release notes"`)).to_be(true)
	expect(app:has(`{card} >> ~"Told to ask you before publishing or merging."`)).to_be(true)
	-- Adjust limits: answered as the app's, still open; its limits open,
	-- filled from it; their Start answers it.
	app:click(`{card} >> role:button "Adjust limits"`)
	settle(app)
	expect(calls(app)).to_contain("answer_ask:id=ak-prop-orch,option=2")
	expect(shown(app, card)).to_be(true)
	expect(shown(app, "#orch-orchestrate-limits")).to_be(true)
	into_view(app, "#orch-orchestrate-start")
	app:click("#orch-orchestrate-start")
	settle(app)
	expect(line_of(app, "orchestrateChat")).to_contain("askId=ak-prop-orch")
	local sent = (app:state("bot_last_orchestrate") :: any) or {}
	expect(sent.crew.maxRunning).to_be(4)
	expect(table.concat(sent.askBefore or {}, "|")).to_be("publishing or merging")
	expect(sent.untilDone).to_be(true)
	-- Start on the card: the engine's to act on; answered, the card goes.
	app:click(`{card} >> role:button "Start"`)
	settle(app)
	expect(calls(app)).to_contain("answer_ask:id=ak-prop-orch,option=1")
	expect(app:has(card)).to_be(false)
end)

test("proposal of a bot: Edit first opens New bot filled from it, its Create answers it", function()
	local app = open()
	app:command("bot.proposals")
	settle(app)
	local card = "#orch-proposal-ak-prop-bot"
	expect(app:has(`{card} >> "Create a bot: PR watch"`)).to_be(true)
	expect(app:has(`{card} >> ~"Check CI on your open pull requests"`)).to_be(true)
	app:click(`{card} >> role:button "Edit first"`)
	settle(app)
	expect(calls(app)).to_contain("answer_ask:id=ak-prop-bot,option=2")
	expect(app:tree('#bot-new-proposal >> role:textbox "Name"')).to_contain("PR watch")
	expect(app:has("#bot-new-routines")).to_be(true)
	app:click('role:dialog >> role:button "Create bot"')
	settle(app)
	expect(line_of(app, "createOrchestrator")).to_contain("askId=ak-prop-bot")
	expect(asked(app, "putTrigger")).to_be(true)
end)
