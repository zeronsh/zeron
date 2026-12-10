-- What a bot may use and what it asks before it sends (ui/bot_fixture.luau,
-- whose ops answer at once): Vigie's profile shows what it needs; its Approval opens whole in the shipped overlay, saying what
-- will be sent, where, and until when; Approve, Edit then Approve, Send back
-- (words in the reply) and Dismiss each answer it (`resolveAction`, with the
-- digest shown); cut short, Show all comes first; past held, what came of
-- it. Can use: a connector's level and its tools', never looser than the
-- account's; who it may message. Capabilities' connector page: the account's
-- defaults, and the bots with their own. And the transcript's lines for a
-- start and another bot's message.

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

local function open(): any
	local app = mount("bot_fixture.luau")
	app:resize(1440, 1000)
	settle(app)
	return app
end

-- Vigie's Approval, open in the overlay.
local function approval(app: any)
	app:set_state("orch_decide_shown", "ak-vigie-1")
	settle(app)
end

local function resolved(app: any): any
	return app:state("bot_last_resolve")
end

-- Its panel opened on its profile.
local function profile(app: any)
	app:click('#titlebar >> role:button "Panel"')
	settle(app)
end

-- Its Can use, from its profile.
local function can_use(app: any)
	profile(app)
	app:click("#bot-open-can_use")
	settle(app)
end

test("approval: a bot's profile shows what it needs", function()
	local app = open()
	profile(app)
	expect(shown(app, "#bot-needs")).to_be(true)
	expect(app:has('#bot-needs >> ~"Send this reply to Lena Fischer?"')).to_be(true)
	-- Scout needs nothing: none.
	app:command("bot.scout")
	settle(app)
	profile(app)
	expect(shown(app, "#bot-needs")).to_be(false)
end)

test("approval: the overlay says what will be sent, where, and until when", function()
	local app = open()
	approval(app)
	local a = "#orch-action"
	expect(app:has(`{a} >> "Send an email to Lena Fischer"`)).to_be(true)
	expect(app:has(`{a} >> ~"Gmail · send_email"`)).to_be(true)
	expect(app:has(`{a} >> ~"on desk"`)).to_be(true)
	expect(app:has(`{a} >> ~"Expires in"`)).to_be(true)
	expect(app:has(`{a} >> "lena.fischer@example.com"`)).to_be(true)
	expect(app:has(`{a} >> "Re: Video export stops at 92%"`)).to_be(true)
	-- Its ways out: the action's, not a decision's.
	expect(shown(app, "#orch-action-approve")).to_be(true)
	expect(shown(app, "#orch-action-edit")).to_be(true)
	expect(shown(app, "#orch-action-dismiss")).to_be(true)
end)

test("approval: Approve sends it as held, with the digest shown", function()
	local app = open()
	approval(app)
	app:click("#orch-action-approve")
	settle(app)
	local op = resolved(app)
	expect(op.op).to_be("resolveAction")
	expect(op.askId).to_be("ak-vigie-1")
	expect(op.actionId).to_be("act-1")
	expect(op.digest).to_be("9f2c41d07ab35e18")
	expect(op.verdict.kind).to_be("approve")
	expect(op.args).to_be(nil)
	expect(app:state("orch_decide_shown")).to_be(nil)
end)

test("approval: Edit makes its fields fields; Approve then sends the edits", function()
	local app = open()
	approval(app)
	app:click("#orch-action-edit")
	settle(app)
	app:fill('#orch-action >> role:textbox "subject"', "Re: Video export, fixed in 0.42.3")
	settle(app)
	app:click("#orch-action-approve")
	settle(app)
	local op = resolved(app)
	expect(op.verdict.kind).to_be("approve")
	expect(op.args.subject).to_be("Re: Video export, fixed in 0.42.3")
	expect(op.args.to).to_be("lena.fischer@example.com")
end)

test("approval: words in the reply make the primary Send back", function()
	local app = open()
	approval(app)
	expect(shown(app, "#orch-action-send-back")).to_be(false)
	app:type('role:textbox "Reply"', "Shorter, and in English")
	settle(app)
	expect(shown(app, "#orch-action-send-back")).to_be(true)
	expect(shown(app, "#orch-action-approve")).to_be(false)
	expect(shown(app, "#orch-action-edit")).to_be(false)
	app:click("#orch-action-send-back")
	settle(app)
	local op = resolved(app)
	expect(op.verdict.kind).to_be("sendBack")
	expect(op.verdict.words).to_be("Shorter, and in English")
end)

test("approval: Dismiss", function()
	local app = open()
	approval(app)
	app:click("#orch-action-dismiss")
	settle(app)
	expect(resolved(app).verdict.kind).to_be("dismiss")
end)

test("approval: cut short, it says so; Show all reads it whole, then it can be approved", function()
	local app = open()
	app:command("bot.action_cut")
	settle(app)
	approval(app)
	expect(shown(app, "#orch-action-cut")).to_be(true)
	expect(app:tree("#orch-action-approve")).to_contain("disabled")
	expect(app:tree("#orch-action-edit")).to_contain("disabled")
	app:click('#orch-action-cut >> role:button "Show all"')
	settle(app)
	expect(shown(app, "#orch-action-cut")).to_be(false)
	expect(app:has('#orch-action >> ~"Aide › Journal"')).to_be(true)
	app:click("#orch-action-approve")
	settle(app)
	local op = resolved(app)
	expect(op.op).to_be("resolveAction")
	expect(op.verdict.kind).to_be("approve")
	expect(op.digest).to_be("9f2c41d07ab35e18")
end)

test("approval: past held, it says what came of it, and only Dismiss", function()
	local app = open()
	app:command("bot.action_expired")
	settle(app)
	approval(app)
	expect(app:has('#orch-action-state >> "Expired. Nothing was sent."')).to_be(true)
	expect(shown(app, "#orch-action-approve")).to_be(false)
	expect(shown(app, "#orch-action-dismiss")).to_be(true)
end)

test("can use: a connector's level and its tools', never looser than your defaults", function()
	local app = open()
	can_use(app)
	app:click('#bot-can-use-list >> role:button "Gmail"')
	settle(app)
	expect(shown(app, "#bot-can-use-detail")).to_be(true)
	expect(app:tree('#bot-levels >> role:button "Level"')).to_contain("Asks you")
	-- Its tools in two groups; delete_email its own Off; a read by the
	-- connector's own word says so.
	expect(app:has('#bot-levels >> "search_email"')).to_be(true)
	expect(app:has('#bot-levels >> "send_email"')).to_be(true)
	expect(app:has('#bot-levels >> ~"The connector says it only reads"')).to_be(true)
	expect(app:tree('#bot-levels >> role:button "Level for delete_email"')).to_contain("Off")
	-- A tool's own level never looser than its class (writes ask you).
	app:click('#bot-levels >> role:button "Level for send_email"')
	settle(app)
	expect(app:tree('role:menuitem "Allowed"')).to_contain("disabled")
	app:key("Escape")
	settle(app)
	-- Reads only.
	app:click('#bot-levels >> role:button "Level"')
	settle(app)
	-- (Allowed is past your defaults' Asks you: out of reach.)
	expect(app:tree('role:menuitem "Allowed"')).to_contain("disabled")
	app:click('role:menuitem "Reads"')
	settle(app)
	local op = app:state("bot_last_grants")
	expect(op.orchestratorId).to_be("bot-vigie")
	expect(op.grants.connectors.gmail.reads).to_be("allowed")
	expect(op.grants.connectors.gmail.writes).to_be("off")
	-- (Its other connectors kept as they were.)
	expect(op.grants.connectors.sentry.writes).to_be("off")
	app:click("#bot-can-use-back")
	settle(app)
	expect(shown(app, "#bot-can-use-list")).to_be(true)
end)

test("can use: a connector Zeron can't hold the calls of isn't given while it asks you or is off", function()
	local app = open()
	can_use(app)
	expect(app:has('#bot-can-use-list >> ~"Not given to it: approval can\'t be enforced"')).to_be(true)
	app:click('#bot-can-use-list >> role:button "Sentry"')
	settle(app)
	expect(shown(app, "#bot-levels-not-enforced")).to_be(true)
	expect(app:has('#bot-levels-not-enforced >> ~"it isn\'t given to this bot at all"')).to_be(true)
end)

test("can use: who it may message", function()
	local app = open()
	can_use(app)
	app:click('#bot-can-message >> role:radio "Only these bots"')
	settle(app)
	local op = app:state("bot_last_grants")
	expect(op.grants.message.bots ~= nil).to_be(true)
	expect(app:has('#bot-can-message >> role:checkbox "Scout"')).to_be(true)
	app:click('#bot-can-message >> role:checkbox "Scout"')
	settle(app)
	op = app:state("bot_last_grants")
	expect(op.grants.message.bots[1]).to_be("bot-scout")
end)

test("capabilities: a connector's page says what bots may do, and which have their own", function()
	local app = open()
	app:command("bot.gmail")
	settle(app)
	expect(app:has('#capabilities-bot-defaults >> "What bots may do"')).to_be(true)
	-- Vigie's Gmail is its own (delete_email Off): listed, opening its page.
	expect(app:has('#capabilities-bot-defaults >> "Bots with their own"')).to_be(true)
	expect(app:has('#capabilities-bot-defaults >> role:button "Vigie"')).to_be(true)
	app:click('#capabilities-bot-defaults >> role:button "Level"')
	settle(app)
	app:click('role:menuitem "Allowed"')
	settle(app)
	local op = app:state("bot_last_grants")
	expect(op.orchestratorId).to_be(nil)
	expect(op.grants.connectors.gmail.writes).to_be("allowed")
end)

test("transcript: a start says what started it; another bot's message says who sent it", function()
	local app = open()
	expect(app:has('#transcript >> "Started: Weekdays at 09:00"')).to_be(true)
	expect(app:has('#transcript >> "From Scout"')).to_be(true)
end)
