-- What the board says of a card nobody is working on (ui/orch_board_places_fixture.luau):
-- a thread stopped on purpose is Stopped, in Planned, with Continue; a
-- thread whose turn ended while its orchestrator is idle is out of Running,
-- "waiting on its orchestrator"; a usage limit whose reset passed says its
-- resume is coming, never "until" a time gone by.

local DRAWERS = { snoozed = true, planned = true, earlier = true }

local function board(): any
	local app = mount("orch_board_places_fixture.luau")
	app:resize(1700, 1200)
	app:set_state("board_drawers", DRAWERS)
	app:frames(30)
	expect(app:error()).to_be_nil()
	return app
end

local function calls(app: any): string
	return app:state("calls") or ""
end

test("board: a stopped thread's card is Stopped in Planned, and Continue sends it on", function()
	local app = board()
	expect(app:text("#orch-col-running >> .orch-column-count")).to_be("5")
	app:command("engine_stopped")
	app:frames(90)
	-- (Planned is a drawer under Running's cards.)
	expect(app:text("#orch-col-running >> .orch-column-count")).to_be("4")
	local card = "#orch-drawer-planned >> #orch-card-it-tool"
	expect(app:has(card)).to_be(true)
	expect(app:text(`{card} >> .orch-card-status`)).to_be("Stopped")
	-- Never "Orchestrator checking", and its foot has Continue.
	expect(string.find(app:tree(card) :: string, "Orchestrator checking", 1, true)).to_be_nil()
	expect(app:has(`{card} >> .orch-card-continue`)).to_be(true)
	app:click(`{card} >> .orch-card-continue`)
	app:frames(90)
	expect(calls(app)).to_be("resume:it-tool")
	expect(app:text("#orch-col-running >> .orch-column-count")).to_be("5")
	expect(app:has("#orch-drawer-planned >> #orch-card-it-tool")).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("board: a stopped card's menu has Continue, not Pause", function()
	local app = board()
	app:command("engine_stopped")
	app:frames(90)
	app:right_click("#orch-card-it-tool")
	app:frames(10)
	expect(app:has('role:menuitem "Continue"')).to_be(true)
	expect(app:has('role:menuitem "Pause"')).to_be(false)
	app:click('role:menuitem "Continue"')
	app:frames(75)
	expect(calls(app)).to_be("resume:it-tool")
end)

test("board: a thread idle with its orchestrator idle is out of Running", function()
	local app = board()
	app:command("engine_idle")
	app:frames(90)
	expect(app:text("#orch-col-running >> .orch-column-count")).to_be("4")
	local card = "#orch-drawer-planned >> #orch-card-it-release"
	expect(app:text(`{card} >> .orch-card-status`)).to_be("Reported, waiting on its orchestrator")
	expect(app:error()).to_be_nil()
end)

test("board: a usage limit whose reset passed says its resume is coming", function()
	local app = board()
	app:command("engine_limit_past")
	app:frames(30)
	local card = "#orch-col-running >> #orch-card-it-ios"
	expect(app:text(`{card} >> .orch-card-status`)).to_be("Waiting for usage limit")
	expect(app:text(`{card} >> .orch-card-clock`)).to_be("resuming shortly")
	expect(string.find(app:tree(card) :: string, "until ", 1, true)).to_be_nil()
	expect(app:error()).to_be_nil()
end)
