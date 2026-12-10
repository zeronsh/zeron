-- What starts a bot (screens/orchestrator/runs_when, trigger_editor) in its
-- Runs when tab, on Vigie's page (ui/bot_fixture.luau, whose ops answer at
-- once): Edit opens a
-- trigger's fields as it is and Save sends it whole; a new one is checked
-- before it goes; its last starts show, repeats folded into one line, older
-- ones on asking; Run now and Delete (asked once in place); a tripped fuse
-- says so first; the keys reach Edit and Escape closes it.

local function settle(app: any)
	app:frames(30)
end

-- Its Runs when tab, from its chat's panel's home.
local function runs_tab(app: any)
	app:click('#titlebar >> role:button "Panel"')
	settle(app)
	app:click("#bot-open-runs")
	settle(app)
end

local function open(): any
	local app = mount("bot_fixture.luau")
	app:resize(1440, 900)
	settle(app)
	runs_tab(app)
	return app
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

-- The last trigger sent, whole.
local function last_trigger(app: any): any
	return app:state("bot_last_trigger")
end

local EDITOR = "#bot-trigger-editor"

test("runs when: Edit opens a trigger as it is; Save sends it whole, changed", function()
	local app = open()
	app:click('#orch-panel-runs >> role:button "Edit: Weekdays at 09:00"')
	settle(app)
	expect(app:has('role:dialog >> "Weekdays at 09:00"')).to_be(true)
	expect(app:tree(`{EDITOR} >> role:textbox "At"`)).to_contain("09:00")
	expect(app:tree(`{EDITOR} >> role:checkbox "Weekdays only"`)).to_contain("checked")
	app:fill(`{EDITOR} >> role:textbox "At"`, "08:30, 13:00")
	app:click('role:dialog >> role:button "Save"')
	settle(app)
	local t = last_trigger(app)
	expect(t.id).to_be("tr-vigie-morning")
	expect(t.botId).to_be("bot-vigie")
	expect(t.source.kind).to_be("schedule")
	expect(t.source.at[1]).to_be("08:30")
	expect(t.source.at[2]).to_be("13:00")
	expect(t.source.weekdaysOnly).to_be(true)
	expect(t.source.tz).to_be("Europe/Paris")
	expect(t["then"].kind).to_be("wake")
	expect(t["then"].prompt).to_contain("support@")
end)

test("runs when: a new one is checked before it goes, and says why", function()
	local app = open()
	app:click('#bot-runs-add >> role:button')
	settle(app)
	expect(app:has('role:dialog >> "When should it run?"')).to_be(true)
	-- A time that isn't one.
	app:fill(`{EDITOR} >> role:textbox "At"`, "9h")
	app:click('role:dialog >> role:button "Add"')
	settle(app)
	expect(app:has('role:dialog >> "Write times as 09:00, separated by commas"')).to_be(true)
	expect(string.find(calls(app), "putTrigger:", 1, true) == nil).to_be(true)
	-- A GitHub event: its repository as owner/name.
	app:set_state("bot_trigger_kind", "github")
	settle(app)
	app:fill(`{EDITOR} >> role:textbox "Repository"`, "zeron")
	app:click('role:dialog >> role:button "Add"')
	settle(app)
	expect(app:has('role:dialog >> "Write the repository as owner/name"')).to_be(true)
	app:fill(`{EDITOR} >> role:textbox "Repository"`, "zeronsh/zeron")
	app:fill(`{EDITOR} >> role:textbox "Skip repeats of"`, "issue.number")
	app:click('role:dialog >> role:button "Add"')
	settle(app)
	local t = last_trigger(app)
	expect(t.source.kind).to_be("github")
	expect(t.source.repo).to_be("zeronsh/zeron")
	expect(t.source.event).to_be("issue.opened")
	expect(t.gate.dedupeKey).to_be("issue.number")
	expect(t.botId).to_be("bot-vigie")
	expect(app:state("bot_trigger_open")).to_be(false)
end)

test("runs when: its last starts, repeats folded, older ones on asking", function()
	local app = open()
	-- (Tall enough for the dialog's whole log.)
	app:resize(1440, 1400)
	settle(app)
	app:click('#orch-panel-runs >> role:button "Edit: Weekdays at 09:00"')
	settle(app)
	local log = "#bot-trigger-log"
	expect(app:has(`{log} >> "3 new mails"`)).to_be(true)
	expect(app:has(`{log} >> "Skipped: paused"`)).to_be(true)
	expect(app:has(`{log} >> ~"4 times"`)).to_be(true)
	-- Five lines first, then the rest of the page, then the engine's older.
	expect(app:has(`{log} >> "Morning round 6"`)).to_be(false)
	app:click(`{log} >> role:button "Show older"`)
	settle(app)
	expect(app:has(`{log} >> "Morning round 6"`)).to_be(true)
	expect(app:has(`{log} >> "The first round"`)).to_be(false)
	-- (The dialog's fields scroll: its foot brought into view.)
	app:wheel("#bot-trigger-log", { dx = 0, dy = 4000 })
	settle(app)
	app:click(`{log} >> role:button "Show older"`)
	settle(app)
	app:wheel("#bot-trigger-log", { dx = 0, dy = 4000 })
	settle(app)
	app:click(`{log} >> role:button "Show older"`)
	settle(app)
	expect(app:has(`{log} >> "The first round"`)).to_be(true)
	expect(calls(app)).to_contain("triggerLog:before=")
end)

test("runs when: Run now starts it; Delete asks once, in place", function()
	local app = open()
	app:click('#orch-panel-runs >> role:button "Edit: When you mention it in a chat"')
	settle(app)
	app:click('#bot-trigger-actions >> role:button "Run now"')
	settle(app)
	expect(calls(app)).to_contain("fireTrigger:id=tr-vigie-mention")
	app:click('#bot-trigger-actions >> role:button "Delete"')
	settle(app)
	expect(app:has('#bot-trigger-actions >> "It won\'t start this way any more."')).to_be(true)
	expect(string.find(calls(app), "deleteTrigger:", 1, true) == nil).to_be(true)
	-- Asking, the keys are on Cancel; Enter there keeps it, the keys back
	-- on Delete.
	local function focused(sel: string): boolean
		return string.find(string.match(app:tree(sel), "[^\n]+") or "", "focused", 1, true) ~= nil
	end
	expect(focused("#bot-trigger-delete-cancel")).to_be(true)
	app:key("Enter")
	settle(app)
	expect(shown(app, "#bot-trigger-delete-cancel")).to_be(false)
	expect(focused("#bot-trigger-delete")).to_be(true)
	expect(string.find(calls(app), "deleteTrigger:", 1, true) == nil).to_be(true)
	app:click('#bot-trigger-actions >> role:button "Delete"')
	settle(app)
	app:click('#bot-trigger-actions >> role:button "Delete"')
	settle(app)
	expect(calls(app)).to_contain("deleteTrigger:id=tr-vigie-mention")
end)

test("runs when: a tripped fuse says so first, with the way to change it", function()
	local app = open()
	expect(shown(app, "#bot-runs-fuse")).to_be(false)
	app:command("bot.scout")
	settle(app)
	-- (Each bot's panel its own: Scout's shut.)
	runs_tab(app)
	expect(shown(app, "#bot-runs-fuse")).to_be(true)
	expect(app:has('#bot-runs-fuse >> "Today\'s 20 starts are used up"')).to_be(true)
	-- Its skipped start says why on its row.
	expect(app:has('#orch-panel-runs >> ~"the day\'s starts are used up"')).to_be(true)
	app:click('#bot-runs-fuse >> role:button "Change the limit"')
	settle(app)
	expect(app:state("orch_settings_open")).to_be(true)
end)

test("runs when: the keys reach Edit, Enter opens it, Escape closes it", function()
	local app = open()
	local target = '#orch-panel-runs >> role:button "Edit: Weekdays at 09:00"'
	-- (From its tab in the panel's strip, on into the tab.)
	app:click('#panel-strip >> role:tab "Runs when"')
	settle(app)
	local reached = false
	for _ = 1, 40 do
		if string.find(string.match(app:tree(target), "[^\n]+") or "", "focused", 1, true) then
			reached = true
			break
		end
		app:key("Tab")
		app:frames(2)
	end
	expect(reached).to_be(true)
	app:key("Enter")
	settle(app)
	expect(app:has('role:dialog >> "Weekdays at 09:00"')).to_be(true)
	app:key("Escape")
	settle(app)
	expect(app:state("bot_trigger_open")).to_be(false)
end)

test("runs when: a start this version doesn't know is kept as it is, never made one of ours", function()
	local app = open()
	local n = table.clone(app:state("orchestration") :: any)
	local list = {}
	for _, t in n.triggers do
		if t.id == "tr-vigie-mention" then
			t = table.clone(t)
			t.source = { kind = "other" }
		end
		table.insert(list, t)
	end
	n.triggers = list
	app:set_state("orchestration", n)
	settle(app)
	expect(app:has('#orch-panel-runs >> "A source this version doesn\'t know"')).to_be(true)
	expect(app:tree('#orch-panel-runs >> role:switch "A source this version doesn\'t know"')).to_contain("disabled")
end)
