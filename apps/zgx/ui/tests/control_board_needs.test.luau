-- The Board's Needs you counts the one list every Needs-you figure counts
-- (ds/orch_data `needs`, data.waiting_for_you): the page's head, the
-- widget, the sidebar's badge and the Board's column and tab say the same
-- number. An ask of no Needs-you card is a row of its own in the column,
-- with Needs you's own controls (ds/orch_asks): its options answer it, its
-- dismiss dismisses it. A filtered board says how much of the list it shows
-- ("2 of 4"), the head still everyone's. On
-- ui/control_needs_cards_fixture.luau (three Needs-you cards, CI speed's
-- ask on no card).

local COL = "#orch-col-needs_you"

local function board(): any
	local app = mount("control_needs_cards_fixture.luau")
	app:resize(1440, 900)
	app:frames(30)
	app:command("fx.board")
	app:frames(30)
	return app
end

local function calls(app: any): string
	return tostring(app:state("calls") or "")
end

local function tab_count(app: any, name: string): string?
	return string.match(app:tree("#orch-board-tabs"), `"{name}"[^\n]*\n[^\n]*"(%d+)"`)
end

test("board needs: the column, its tab and the head count one list", function()
	local app = board()
	local data = require("@ds/orch_data")
	local n = #data.waiting_for_you(app:state("orchestration"), app:state("sessions")).needs
	-- Three cards and CI speed's ask of no card.
	expect(n).to_be(4)
	expect(app:text(`{COL} >> .orch-column-count`)).to_be("4")
	expect(app:tree("#control-summary")).to_contain(`"{n} need you"`)
	expect(app:tree("#orch-board-tabs")).to_contain('"4"')
	expect(app:error()).to_be_nil()
end)

test("board needs: an ask of no card is a row in the column, answered from it", function()
	local app = board()
	expect(app:has(`{COL} >> #orch-needs-loose >> .orch-need`)).to_be(true)
	expect(app:count(`{COL} >> #orch-needs-loose >> .orch-need`)).to_be(1)
	local row = app:tree(`{COL} >> #orch-needs-loose`)
	expect(row).to_contain("Pause the nightly iOS lane")
	expect(row).to_contain('"CI speed"')
	-- (The cards stay cards: none of them is a row here.)
	expect(row).never.to_contain("Orchestrator screen")
	-- Its option answers it, as Needs you's does.
	app:click(`{COL} >> #orch-needs-loose >> role:button "Pause it"`)
	expect(app:wait(`{COL} >> role:button "Undo"`, { gone = true, timeout_ms = 8000 })).to_be(true)
	app:frames(30)
	expect(calls(app)).to_contain("answer:ak-free:1:")
	expect(app:error()).to_be_nil()
end)

test("board needs: its dismiss dismisses the ask", function()
	local app = board()
	app:click(`{COL} >> #orch-needs-loose >> role:button "Dismiss"`)
	app:frames(30)
	expect(calls(app)).to_contain("dismiss:ak-free")
	expect(app:error()).to_be_nil()
end)

test("board needs: filtered, the column says how much of the list it shows; the head counts all", function()
	local app = board()
	app:click("#orch-board-filter")
	app:frames(10)
	app:click('role:menuitemcheckbox "CI speed"')
	app:frames(20)
	-- CI speed's: its sccache card and its ask of no card, that row still
	-- there.
	expect(app:text(`{COL} >> .orch-column-count`)).to_be("2 of 4")
	expect(tab_count(app, "Needs you")).to_be("2")
	expect(app:count(`{COL} >> #orch-needs-loose >> .orch-need`)).to_be(1)
	expect(app:tree("#control-summary")).to_contain('"4 need you"')
	expect(app:error()).to_be_nil()
end)

test("board needs: a chat awaiting input on no card is a row too", function()
	local data = require("@ds/orch_data")
	local now = { items = {}, asks = {} }
	local sessions = { chats = { { id = "th-x", title = "Loose thread", status = "input" } } }
	local needs = data.needs(now, sessions)
	expect(#needs).to_be(1)
	expect(needs[1].kind).to_be("input")
	-- (Everyone's, and none of an orchestrator's.)
	expect(#data.needs_of(now, needs, nil)).to_be(1)
	expect(#data.needs_of(now, needs, "orc-a")).to_be(0)
end)
