-- The Control room scrolled down stays where the person left it
-- (screens/control/page, ds/kept_scroll): Notes and the Board, as the world
-- moves under them (a crew report, a thread showing in Progress, a Board
-- card deleted), when Notes' content is short for a moment and grows back,
-- and when another page opened from it is left for it again.

local function open(fixture: string?, h: number?): any
	local app = mount(fixture or "control_page_fixture.luau")
	app:resize(1440, h or 900)
	app:frames(30)
	return app
end

-- A person's pause: the view's moves after it aren't their scroll's
-- (ds/kept_scroll), as a test's frames come at once. (Frames drawn for at
-- least 0.6 s of the process's time, so as long of the clock's.)
local function pause(app: any)
	local from = os.clock()
	while os.clock() - from < 0.6 do
		app:frames(1)
	end
end

-- Where the tab's content is drawn (Notes' blocks, the Board's figures):
-- its top, in the window. (The head, the tabs in it, stays.)
local MARK = "#control-notes"
local function top(app: any): number
	local line = string.match(app:tree(MARK), "[^\n]+") or ""
	return tonumber(string.match(line, " %-?[%d%.]+,(%-?[%d%.]+) ")) or 0
end

-- Scrolled down `by`, then `change`: the content as far up after as
-- before. (`board`: on the Board's tab.)
local function holds(fixture: string, by: number, change: (any) -> (), board: boolean?)
	-- (Short windows, for each tab to scroll; the Board's room for a whole
	-- card over Capture's bar.)
	local app = open(fixture, if board then 460 else 420)
	MARK = if board then "#control-board-figures" else "#control-notes"
	app:set_state("control_tab", if board then "board" else "notes")
	app:frames(30)
	local start = top(app)
	app:scroll(if board then "#control-board-scroll" else "#control-notes-scroll", by)
	app:frames(30)
	pause(app)
	local scrolled = top(app)
	expect(scrolled < start - 200).to_be(true)
	change(app)
	app:frames(30)
	expect(top(app)).to_be(scrolled)
	-- (The shell's fixture stands in for no `appearance` host action: its
	-- own error, not the page's.)
	if fixture == "control_page_fixture.luau" then
		expect(app:error()).to_be(nil)
	end
end

test("control scroll: a crew report keeps the place", function()
	holds("control_page_fixture.luau", 400, function(app)
		app:command("fixture.report")
	end)
end)

test("control scroll: a thread showing in Progress keeps the place", function()
	holds("control_page_fixture.luau", 400, function(app)
		app:command("fixture.progress_proxy")
		app:frames(5)
		app:command("fixture.activity")
	end)
end)

test("control scroll: a Board card deleted keeps the place", function()
	holds("control_fixture.luau", 250, function(app)
		-- (A card in view where the Board is scrolled to.)
		local view = string.match(app:tree("#control-board-scroll", 0), "[^\n]+") or ""
		local _, vy, _, vh = string.match(view, " (%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x([%d%.]+)")
		local top, bottom = tonumber(vy) or 0, (tonumber(vy) or 0) + (tonumber(vh) or 0)
		local pick = 1
		for i = 1, app:count("#control-board-tab >> .orch-card") do
			local line = string.match(app:tree(`#control-board-tab >> .orch-card [{i}]`, 0), "[^\n]+") or ""
			local _, y, _, h = string.match(line, " (%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x([%d%.]+)")
			if tonumber(y) and tonumber(y) >= top and tonumber(y) + tonumber(h) <= bottom then
				pick = i
				break
			end
		end
		app:right_click(`#control-board-tab >> .orch-card [{pick}]`)
		app:frames(10)
		app:click('role:menuitem "Delete from the board"')
	end, true)
end)

-- Notes' blocks gone for a frame (the Scratchpad opened to the page and
-- folded back), then back: the page was too short to hold the place
-- meanwhile.
test("control scroll: content short for a moment, the place comes back", function()
	holds("control_page_fixture.luau", 400, function(app)
		app:set_state("control_scratchpad_open", true)
		app:frames(2)
		app:set_state("control_scratchpad_open", false)
	end)
end)

-- Another page opened from it (a thread, Settings), and Back: the page
-- made again opens where it was.
test("control scroll: back from another page, the place is kept", function()
	holds("control_fixture.luau", 400, function(app)
		app:command("fixture.leave")
		app:frames(30)
		expect(app:has("#control-room")).to_be(false)
		app:command("fixture.control")
	end)
end)

-- Scrolled back to the top, it opens at the top.
test("control scroll: scrolled back up, the top is kept", function()
	MARK = "#control-notes"
	local app = open("control_fixture.luau", 420)
	app:set_state("control_tab", "notes")
	app:frames(30)
	local start = top(app)
	app:scroll("#control-notes-scroll", 400)
	app:frames(30)
	app:scroll("#control-notes-scroll", -2000)
	app:frames(30)
	expect(top(app)).to_be(start)
	app:command("fixture.leave")
	app:frames(30)
	app:command("fixture.control")
	app:frames(30)
	expect(top(app)).to_be(start)
end)

-- An orchestrator's Tasks (screens/orchestrator/panel_tabs, a tab of its
-- chat's panel): kept as the host's orchestration is a moment unknown, and
-- as the tab is made again, its chat left and come back to.
test("orchestrator scroll: its Tasks keep their place, orchestration republished or its chat left", function()
	local app = mount("orchestrator_fixture.luau")
	-- (Short: its Tasks list taller than the panel.)
	app:resize(1440, 450)
	app:frames(30)
	local function at(): number
		local line = string.match(app:tree("#orch-list-done"), "[^\n]+") or ""
		return tonumber(string.match(line, " %-?[%d%.]+,(%-?[%d%.]+) ")) or 0
	end
	local start = at()
	app:scroll("#orch-live", 400)
	app:frames(30)
	pause(app)
	local scrolled = at()
	expect(scrolled < start - 100).to_be(true)
	app:command("orch.unknown")
	app:frames(5)
	app:command("orch.known")
	app:frames(30)
	expect(at()).to_be(scrolled)
	-- A crew thread's chat, its panel shut: the tab gone. Back, made
	-- again where it was.
	app:click('#shell-sidebar >> role:button "Orchestrator screen"')
	app:frames(30)
	expect(app:state("orch_route")).to_be("session:th-ui-orch")
	expect(app:has("#orch-live")).to_be(false)
	app:click('#sidebar-orchestration >> role:button "Orchestrators"')
	app:frames(30)
	expect(app:has("#orch-live")).to_be(true)
	expect(at()).to_be(scrolled)
end)

-- A board's column past its twelve (ds/orch_board): Show n more, the page
-- where it was.
test("control scroll: a board's column shown in full keeps the place", function()
	-- (Short, for the Board's tab to scroll.)
	local app = open(nil, 500)
	MARK = "#control-board-figures"
	app:set_state("control_tab", "board")
	app:frames(30)
	local n = table.clone(app:state("orchestration") :: any)
	local items = table.clone(n.items or {})
	local now = os.time()
	for i = 1, 14 do
		table.insert(items, {
			id = `it-many{i}`, orchestrator_id = (items[1] or {}).orchestrator_id, title = `Finished thing {i}`,
			state = "done", priority = "normal", order = 100 + i, updated = now - 60, done = now - 60,
		})
	end
	n.items = items
	app:set_state("orchestration", n)
	app:frames(30)
	local start = top(app)
	local more = "#control-board >> #orch-col-done >> .orch-show-more"
	-- (Once the column has laid its cards out: a loaded runner's frames can
	-- come before it has.)
	expect(app:wait(more, { timeout_ms = 3000 })).to_be(true)
	-- (Scrolled down until the button is in the middle of the view.)
	local line = string.match(app:tree(more), "[^\n]+") or ""
	local y = tonumber(string.match(line, " %-?[%d%.]+,(%-?[%d%.]+) ")) or 0
	app:scroll("#control-board-scroll", math.max(300, y - 250))
	app:frames(30)
	pause(app)
	local scrolled = top(app)
	expect(scrolled < start - 200).to_be(true)
	local before = app:count("#control-board >> #orch-col-done >> .orch-card")
	app:click(more)
	app:frames(30)
	expect(app:count("#control-board >> #orch-col-done >> .orch-card") > before).to_be(true)
	expect(app:has(more)).to_be(false)
	expect(top(app)).to_be(scrolled)
	expect(app:error()).to_be(nil)
end)
