-- An orchestrator's side panel (screens/orchestrator/panel) on its page, in
-- the sample world (ui/orchestrator_fixture.luau): its Tasks and Crew tabs
-- and their counts; folding sections kept for each orchestrator; the crew
-- grouped, capped and said in plain words; the panel sized by its seam
-- within bounds; Work, Flow and Side, and Work at every width; a card opened in the
-- panel, and a thread (a Crew row, a card's Open thread or thread row)
-- opening its chat in one click; a new
-- orchestrator starting on its conversation alone; and no symbol typed as
-- text anywhere in it.

local function settle(app: any)
	app:frames(30)
end

local function open(w: number?, h: number?): any
	local app = mount("orchestrator_fixture.luau")
	app:resize(w or 1440, h or 900)
	settle(app)
	return app
end

-- Whether a node shows (there, and not hidden, nor anything over it).
local function shown(app: any, sel: string): boolean
	if not app:has(sel) then
		return false
	end
	local first = string.match(app:tree(sel), "[^\n]+") or ""
	if string.find(first, " hidden", 1, true) then
		return false
	end
	local box = string.match(first, " %-?[%d%.]+,%-?[%d%.]+ ([%d%.]+)x[%d%.]+")
	return box == nil or tonumber(box) :: number > 0
end

local function box(app: any, sel: string): { x: number, y: number, w: number, h: number }
	local first = string.match(app:tree(sel, 0), "[^\n]+") or ""
	local x, y, w, h = string.match(first, " (%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x([%d%.]+)")
	return { x = tonumber(x) or 0, y = tonumber(y) or 0, w = tonumber(w) or 0, h = tonumber(h) or 0 }
end

local function crew_tab(app: any)
	app:click("#orch-panel-tabs >> role:tab [2]")
	settle(app)
end

local function kept(app: any, id: string): any
	local all = app:state("orch_panel") :: any
	return (all and all[id]) or {}
end

test("side panel: Tasks and Crew tabs, each with its count", function()
	local app = open()
	expect(app:has('#orch-panel-tabs >> role:tab "Tasks"')).to_be(true)
	expect(app:has('#orch-panel-tabs >> role:tab "Crew"')).to_be(true)
	-- Its five tasks not done, its four crew threads.
	expect(app:has('#orch-panel-tabs >> role:tab "Tasks" >> "5"')).to_be(true)
	expect(app:has('#orch-panel-tabs >> role:tab "Crew" >> "4"')).to_be(true)
	expect(shown(app, "#orch-panel-tasks")).to_be(true)
	expect(shown(app, "#orch-panel-crew")).to_be(false)
	crew_tab(app)
	expect(shown(app, "#orch-panel-crew")).to_be(true)
	expect(shown(app, "#orch-panel-tasks")).to_be(false)
	expect(kept(app, "orc-orch").tab).to_be("crew")
	expect(app:error()).to_be_nil()
end)

test("side panel: the header says how many work, of how many", function()
	local app = open()
	expect(app:has('#orch-crew-count >> "3 of 4 running"')).to_be(true)
end)

-- (The Tasks tab's list, ds/orch_board_list: its Needs you head, and the
-- row under it.)
local NEEDS_HEAD = '#orch-list-needs_you >> role:button "Needs you"'
local NEEDS_ROW = "#orch-row-it-orch-screen"

test("side panel: sections fold, and stay folded for that orchestrator", function()
	local app = open()
	expect(shown(app, NEEDS_ROW)).to_be(true)
	app:click(NEEDS_HEAD)
	settle(app)
	expect(shown(app, NEEDS_ROW)).to_be(false)
	expect(kept(app, "orc-orch").folded.needs_you).to_be(true)
	-- Another orchestrator's own folds; back, still folded, and on its tab.
	crew_tab(app)
	-- (As a person switches: the sidebar's row clicked, focus off the tabs.)
	app:click('#sidebar-orchestration >> role:button "Exnomic VPN"')
	settle(app)
	expect(app:state("orch_route")).to_be("orchestrator:orc-vpn")
	expect(shown(app, "#orch-panel-tasks")).to_be(true)
	expect(shown(app, "#orch-row-it-moscow")).to_be(true)
	app:click('#sidebar-orchestration >> role:button "Orchestrators" [2]')
	settle(app)
	expect(app:state("orch_route")).to_be("orchestrator:orc-orch")
	expect(shown(app, "#orch-panel-crew")).to_be(true)
	app:click("#orch-panel-tabs >> role:tab [1]")
	settle(app)
	expect(shown(app, NEEDS_ROW)).to_be(false)
	app:click(NEEDS_HEAD)
	settle(app)
	expect(shown(app, NEEDS_ROW)).to_be(true)
	expect(kept(app, "orc-orch").folded.needs_you).to_be(false)
end)

test("side panel: the crew grouped Working, Waiting on you, Idle; each capped", function()
	local app = open()
	app:command("orch.big_crew")
	settle(app)
	crew_tab(app)
	-- 8 of its own working and 3 of the sample's: at least ten shown, the
	-- rest on "n more" only where they don't fit.
	local shown_n = app:count("#orch-crew-working >> .orch-crew-row")
	expect(shown_n >= 10).to_be(true)
	if shown_n < 11 then
		expect(app:has(`#orch-crew-working >> role:button "{11 - shown_n} more"`)).to_be(true)
		app:click(`#orch-crew-working >> role:button "{11 - shown_n} more"`)
		settle(app)
	end
	expect(app:count("#orch-crew-working >> .orch-crew-row")).to_be(11)
	-- Waiting on you: the three failed and the sample's thread with an ask.
	expect(app:has('#orch-crew-waiting >> "Broken thread 1"')).to_be(true)
	expect(app:has('#orch-crew-waiting >> "Orchestrator screen"')).to_be(true)
	-- Idle folded: its count and its latest thread, no rows.
	expect(app:count("#orch-crew-idle >> .orch-crew-row")).to_be(0)
	expect(app:has('#orch-crew-idle >> .orch-crew-latest >> "Quiet thread 1"')).to_be(true)
	expect(app:text("#orch-crew-idle >> .orch-fold-count")).to_be("7")
	app:scroll("#orch-crew-scroll", 2000)
	settle(app)
	app:click("#orch-crew-idle >> .orch-fold-head")
	settle(app)
	expect(app:count("#orch-crew-idle >> .orch-crew-row")).to_be(5)
	expect(kept(app, "orc-orch").folded.crew_idle).to_be(false)
	-- Each thread's name once; plain status words, never a playful verb.
	local all = app:tree("#orch-crew-list")
	local _, names = string.gsub(all, '"Busy thread 1"', "")
	expect(names).to_be(1)
	expect(app:has("#orch-crew-list >> .orch-working")).to_be(false)
	expect(app:has('#orch-crew-list >> "Failed"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

-- The Crew tab with `n` working and 42 idle, at a window `h` tall.
local function crew_of(n: number, h: number): any
	local app = open(1440, h)
	app:command(`orch.crew_{n}`)
	settle(app)
	crew_tab(app)
	settle(app)
	return app
end

local function working_rows(app: any): number
	return app:count("#orch-crew-working >> .orch-crew-row")
end

test("side panel: Working shows every thread while there's room", function()
	-- Six of 48, the person's: all six, no "n more", Idle folded.
	local app = crew_of(6, 1300)
	expect(working_rows(app)).to_be(6)
	expect(app:has("#orch-crew-working >> .orch-crew-more")).to_be(false)
	expect(app:count("#orch-crew-idle >> .orch-crew-row")).to_be(0)
	expect(app:text("#orch-crew-idle >> .orch-fold-count")).to_be("42")
	-- Twelve, tall enough for them: all twelve.
	app = crew_of(12, 1300)
	expect(working_rows(app)).to_be(12)
	expect(app:has("#orch-crew-working >> .orch-crew-more")).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("side panel: Working never folds below ten, and past that only what doesn't fit", function()
	-- Twelve in a short window: ten, then "2 more".
	local app = crew_of(12, 600)
	expect(working_rows(app)).to_be(10)
	expect(app:has('#orch-crew-working >> role:button "2 more"')).to_be(true)
	-- Thirty in a tall one: past ten, as many as fit; the rest folded.
	app = crew_of(30, 1300)
	local n = working_rows(app)
	expect(n > 10).to_be(true)
	expect(n < 30).to_be(true)
	expect(app:has(`#orch-crew-working >> role:button "{30 - n} more"`)).to_be(true)
	-- What shows fits the panel: its last row, "n more" and Idle's head in view.
	local view = box(app, "#orch-crew-scroll")
	local idle = box(app, "#orch-crew-idle >> .orch-fold-head")
	expect(idle.y + idle.h <= view.y + view.h).to_be(true)
	-- One more row would not have fit.
	local row = box(app, "#orch-crew-working >> .orch-crew-row [1]")
	expect(idle.y + idle.h + row.h > view.y + view.h - 24).to_be(true)
	-- Opened, every one; folded again, as before.
	app:click('#orch-crew-working >> .orch-crew-more')
	settle(app)
	expect(working_rows(app)).to_be(30)
	expect(app:has('#orch-crew-working >> role:button "Fewer"')).to_be(true)
	app:scroll("#orch-crew-scroll", 5000)
	settle(app)
	app:click('#orch-crew-working >> .orch-crew-more')
	settle(app)
	expect(working_rows(app)).to_be(n)
	expect(app:error()).to_be_nil()
end)

test("side panel: Working's n more is a control: a chevron and words where the rows' are", function()
	local app = crew_of(30, 900)
	local more = "#orch-crew-working >> .orch-crew-more"
	-- A button that says how many, with a chevron icon (never a typed glyph).
	expect(app:has(`#orch-crew-working >> role:button "{30 - working_rows(app)} more"`)).to_be(true)
	expect(app:has(`{more} >> role:img`)).to_be(true)
	expect(app:tree(more):find("Fewer") == nil).to_be(true)
	-- Its chevron where the rows' status icons stand, its words where their
	-- names start.
	local icon = box(app, `{more} >> role:img`)
	-- (A row's status icon stands centred in 16 points past its padding.)
	local first = box(app, "#orch-crew-working >> .orch-crew-row [1]")
	expect(math.abs(icon.x + icon.w / 2 - (first.x + 16)) <= 1).to_be(true)
	local name = box(app, "#orch-crew-working >> .orch-crew-row-name [1]")
	expect(math.abs(icon.x + icon.w + 9 - name.x) <= 2).to_be(true)
	-- As tall as a group's head, and as wide as the rows.
	local b = box(app, more)
	local row = box(app, "#orch-crew-working >> .orch-crew-row [1]")
	expect(b.h).to_be(32)
	expect(b.w).to_be(row.w)
	expect(app:error()).to_be_nil()
end)

-- (The seam's drag writes the width it asks for into what's kept, and the
-- page holds it within bounds; the test host moves no pointer, so the
-- width is asked for as the drag would ask.)
local function want_width(app: any, w: number)
	local all = table.clone((app:state("orch_panel") :: any) or {})
	local one = table.clone(all["orc-orch"] or {})
	one.w = w
	all["orc-orch"] = one
	app:set_state("orch_panel", all)
	settle(app)
end

test("side panel: its width as dragged, within its bounds", function()
	local app = open(1440, 900)
	expect(app:has("#orch-seam-handle")).to_be(true)
	local page = box(app, "#orch-body")
	local before = box(app, "#orch-side").w
	want_width(app, 520)
	expect(math.abs(box(app, "#orch-side").w - 520) < 1.5).to_be(true)
	expect(box(app, "#orch-side").w ~= before).to_be(true)
	-- Far too wide: as wide as leaves the conversation its least.
	want_width(app, 5000)
	expect(box(app, "#orch-conversation").w >= 360 - 1).to_be(true)
	expect(box(app, "#orch-side").w <= page.w - 360).to_be(true)
	-- Far too narrow: its least.
	want_width(app, 40)
	expect(math.abs(box(app, "#orch-side").w - 300) < 1.5).to_be(true)
	-- Kept as asked; a narrower window holds it within bounds again.
	want_width(app, 700)
	app:resize(1200, 900)
	settle(app)
	expect(box(app, "#orch-conversation").w >= 360 - 1).to_be(true)
	expect(box(app, "#orch-side").w >= 300 - 1).to_be(true)
end)

local function choose(app: any, name: string)
	app:click(`#orch-view >> role:radio "{name}"`)
	settle(app)
	app:frames(60)
end

test("side panel: Work, Flow and Side, one switch", function()
	local app = open(1600, 900)
	expect(app:has("#orch-mode")).to_be(false)
	expect(shown(app, "#orch-conversation")).to_be(true)
	expect(shown(app, "#orch-side")).to_be(true)
	expect(app:has("#shell-files-content")).to_be(true)
	expect(shown(app, "#panel-open-files")).to_be(false)
	-- Side: the conversation beside the window's right panel.
	choose(app, "Side")
	expect(shown(app, "#orch-conversation")).to_be(true)
	expect(shown(app, "#orch-side")).to_be(false)
	expect(box(app, "#shell-files").w >= 300).to_be(true)
	expect(shown(app, "#panel-open-files")).to_be(true)
	expect(shown(app, "#panel-open-terminal")).to_be(true)
	-- Its own: another orchestrator shows its work, this one comes back so.
	app:command("orch.vpn")
	settle(app)
	expect(shown(app, "#orch-side")).to_be(true)
	app:command("orch.orch")
	settle(app)
	expect(shown(app, "#orch-side")).to_be(false)
	expect(shown(app, "#panel-open-files")).to_be(true)
	choose(app, "Work")
	expect(shown(app, "#orch-side")).to_be(true)
	expect(box(app, "#shell-files").w < 2).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("side panel: the panel's own button is the switch's Side", function()
	local app = open(1600, 900)
	choose(app, "Flow")
	expect(shown(app, "#orch-flow-view")).to_be(true)
	app:click('#titlebar >> role:button "Panel"')
	app:frames(60)
	expect(shown(app, "#orch-flow-view")).to_be(false)
	expect(shown(app, "#orch-conversation")).to_be(true)
	expect(shown(app, "#panel-open-files")).to_be(true)
	-- Shut again: what it showed before.
	app:click('#titlebar >> role:button "Panel"')
	app:frames(60)
	expect(shown(app, "#orch-flow-view")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("side panel: a tab opened on an orchestrator's page is its own chat's", function()
	local app = open(1600, 900)
	choose(app, "Side")
	app:click("#panel-open-files")
	settle(app)
	local tabs = (app:state("panel_sessions") :: any)["chat:orc-orch"]
	expect(tabs ~= nil and #tabs.tabs).to_be(1)
	expect(tabs.tabs[1].kind).to_be("files")
	expect(app:error()).to_be_nil()
end)

test("side panel: Work, narrow, puts the panel under the conversation", function()
	local app = open(900, 800)
	expect(shown(app, "#orch-conversation")).to_be(true)
	expect(shown(app, "#orch-side")).to_be(true)
	expect(shown(app, "#orch-seam")).to_be(false)
	local talk, side = box(app, "#orch-conversation"), box(app, "#orch-side")
	expect(side.y >= talk.y + talk.h - 1).to_be(true)
	expect(math.abs(side.w - talk.w) <= 1).to_be(true)
	expect(talk.h >= 200).to_be(true)
	-- Widened, beside it again.
	app:resize(1600, 900)
	settle(app)
	talk, side = box(app, "#orch-conversation"), box(app, "#orch-side")
	expect(side.x >= talk.x + talk.w).to_be(true)
	expect(math.abs(side.y - talk.y) <= 1).to_be(true)
end)

-- A card's threads set (`threads`), and a crew thread's status and when it
-- was last heard from.
local function card_threads(app: any, item: string, threads: { string })
	local now = table.clone(app:state("orchestration") :: any)
	local items = {}
	for _, it in now.items do
		if it.id == item then
			it = table.clone(it)
			it.threads = threads
		end
		table.insert(items, it)
	end
	now.items = items
	app:set_state("orchestration", now)
	settle(app)
end
local function thread_row(app: any, chat: string, fields: { [string]: any })
	local s = table.clone(app:state("sessions") :: any)
	local kids = table.clone(s.children or {})
	local mine = {}
	for _, c in kids["orc-orch"] or {} do
		if c.id == chat then
			c = table.clone(c)
			for k, v in fields do
				c[k] = v
			end
		end
		table.insert(mine, c)
	end
	kids["orc-orch"] = mine
	s.children = kids
	app:set_state("sessions", s)
	settle(app)
end
local function updated_of(app: any, chat: string): number
	for _, c in (app:state("sessions") :: any).children["orc-orch"] do
		if c.id == chat then
			return c.updated
		end
	end
	error(`no thread {chat}`)
end

test("side panel: a Crew row opens its thread's chat in one click", function()
	local app = open()
	crew_tab(app)
	app:click('#orch-crew-list >> role:button "Open Engine: orchestration state"')
	settle(app)
	expect(app:state("orch_route")).to_be("session:th-engine-state")
	expect(app:state("orch_panel_detail")).to_be_nil()
end)

test("side panel: a card's Open thread opens its chat in one click", function()
	local app = open()
	app:click("#orch-row-it-engine")
	settle(app)
	expect(shown(app, "#orch-detail")).to_be(true)
	app:click("#orch-detail-open")
	settle(app)
	expect(app:state("orch_route")).to_be("session:th-engine-state")
	-- (Left for the chat: the panel back on its tabs.)
	expect(app:state("orch_panel_detail")).to_be_nil()
end)

test("side panel: each of a card's thread rows opens its own thread in one click", function()
	local app = open()
	card_threads(app, "it-engine", { "th-engine-state", "th-engine-flow" })
	app:click("#orch-row-it-engine")
	settle(app)
	expect(app:count("#orch-detail >> .orch-detail-thread")).to_be(2)
	app:click('#orch-detail >> role:button "Open “Engine: reports + MCP tools”"')
	settle(app)
	expect(app:state("orch_route")).to_be("session:th-engine-flow")
end)

test("side panel: a card of several threads opens the one at work, else the latest", function()
	-- One at work, listed second: that one.
	local app = open()
	card_threads(app, "it-engine", { "th-engine-flow", "th-engine-state" })
	thread_row(app, "th-engine-flow", { status = "done" })
	thread_row(app, "th-engine-state", { status = "working" })
	app:click("#orch-row-it-engine")
	settle(app)
	app:click("#orch-detail-open")
	settle(app)
	expect(app:state("orch_route")).to_be("session:th-engine-state")
	-- None at work: the one last heard from, listed second.
	app = open()
	card_threads(app, "it-engine", { "th-engine-state", "th-engine-flow" })
	thread_row(app, "th-engine-state", { status = "done" })
	thread_row(app, "th-engine-flow", { status = "done", updated = updated_of(app, "th-engine-state") + 500 })
	app:click("#orch-row-it-engine")
	settle(app)
	app:click("#orch-detail-open")
	settle(app)
	expect(app:state("orch_route")).to_be("session:th-engine-flow")
end)

test("side panel: a card opens in the panel as the board's detail, its ask with its answers", function()
	local app = open()
	app:click("#orch-row-it-orch-screen")
	settle(app)
	expect(app:state("orch_route")).to_be("orchestrator:orc-orch")
	expect(shown(app, "#orch-detail")).to_be(true)
	expect(shown(app, "#orch-panel-tabs")).to_be(false)
	-- The board's own detail (ds/orch_board_detail), not a second one.
	expect(app:has("#orch-detail >> .orch-detail")).to_be(true)
	expect(app:has('#orch-detail >> "Orchestrator screen"')).to_be(true)
	expect(app:has('#orch-detail >> role:button "Side by side"')).to_be(true)
	-- Back: the tabs again, nothing asked of the engine.
	local before = app:state("orch_calls")
	app:click('#orch-detail >> role:button "Back"')
	settle(app)
	expect(shown(app, "#orch-detail")).to_be(false)
	expect(shown(app, "#orch-panel-tabs")).to_be(true)
	expect(app:state("orch_calls")).to_be(before)
end)

test("side panel: a card's Back leaves it as it is; Mark done in its detail closes it", function()
	local app = open()
	app:click("#orch-row-it-orch-screen")
	settle(app)
	local before = app:state("orch_calls")
	app:click('#orch-detail >> role:button "Back"')
	settle(app)
	expect(app:state("orch_calls")).to_be(before)
	app:click("#orch-row-it-orch-screen")
	settle(app)
	app:click("#orch-detail-menu")
	app:frames(10)
	app:click('role:menuitem "Mark done"')
	settle(app)
	local after: string = app:state("orch_calls") or ""
	expect(after).to_contain("closeItem:")
	expect(after).to_contain("it-orch-screen")
	-- (Marked done: the detail stays on the card, not sent back.)
	expect(shown(app, "#orch-detail")).to_be(true)
end)

test("side panel: a new orchestrator shows the full layout, its panel saying what's empty", function()
	local app = open()
	app:command("orch.fresh")
	settle(app)
	expect(app:has('#orch-name >> "Release train"')).to_be(true)
	-- Its work from the start: the conversation, the panel, the switch.
	expect(shown(app, "#orch-conversation")).to_be(true)
	expect(shown(app, "#orch-side")).to_be(true)
	expect(app:has('#orch-view >> role:radio "Work"')).to_be(true)
	-- Its empty chat says what to type first.
	expect(shown(app, "#orch-first-hint")).to_be(true)
	-- Both tabs, their counts 0 (a count of 0 is not drawn).
	expect(app:has('#orch-panel-tabs >> role:tab "Tasks"')).to_be(true)
	expect(app:has('#orch-panel-tabs >> role:tab "Crew"')).to_be(true)
	expect(app:has('#orch-panel-tabs >> role:tab "Tasks" >> "1"')).to_be(false)
	expect(app:has('#orch-panel-tabs >> role:tab "Crew" >> "1"')).to_be(false)
	-- Tasks: the list's own empty sections.
	expect(app:wait('#orch-list-needs_you >> "Nothing needs you"', { timeout_ms = 2000 })).to_be(true)
	expect(app:has('#orch-list-running >> "Nothing is running"')).to_be(true)
	expect(app:has('#orch-list-done >> "Nothing finished today"')).to_be(true)
	-- Crew: no crew yet.
	crew_tab(app)
	expect(shown(app, "#orch-crew-list >> .orch-crew-empty")).to_be(true)
	expect(app:has('#orch-crew-list >> "No crew yet"')).to_be(true)
	-- Its first task: a row in the list.
	app:click("#orch-panel-tabs >> role:tab [1]")
	app:command("orch.fresh_task")
	settle(app)
	expect(shown(app, "#orch-row-it-fresh")).to_be(true)
	expect(app:has('#orch-row-it-fresh >> "Release notes"') or app:has('#orch-row-it-fresh "Release notes"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("side panel: a new orchestrator's side stays open as another's work shows", function()
	local app = open()
	app:command("orch.fresh")
	settle(app)
	choose(app, "Side")
	expect(shown(app, "#orch-side")).to_be(false)
	app:click('#sidebar-orchestration >> role:button "Exnomic VPN"')
	settle(app)
	expect(shown(app, "#orch-side")).to_be(true)
	app:click('#sidebar-orchestration >> role:button "Release train"')
	settle(app)
	expect(app:state("orch_route")).to_be("orchestrator:orc-fresh")
	expect(shown(app, "#orch-side")).to_be(false)
	expect(shown(app, "#orch-conversation")).to_be(true)
end)

test("side panel: the pause and settings say what they do; paused shows", function()
	local app = open()
	expect(app:has('#orch-pause')).to_be(true)
	expect(app:has('#orch-paused')).to_be(false)
	app:command("orch.fresh")
	settle(app)
	app:command("orch.orch")
	settle(app)
	local now = table.clone(app:state("orchestration") :: any)
	local list = {}
	for _, o in now.orchestrators do
		if o.id == "orc-orch" then
			o = table.clone(o)
			o.paused = true
		end
		table.insert(list, o)
	end
	now.orchestrators = list
	app:set_state("orchestration", now)
	settle(app)
	expect(app:has('#orch-paused >> "Paused"')).to_be(true)
	expect(app:has('#orch-pause >> "Resume"')).to_be(true)
end)

-- Symbols typed as text, never in the UI: icons and spacing instead.
local SYMBOLS = { "·", "•", "→", "←", "✓", "✔", "✗", "✕", "×", "▸", "▾", "›", "»" }
local function no_symbols(app: any, sel: string)
	local t = app:tree(sel)
	for _, s in SYMBOLS do
		if string.find(t, s, 1, true) then
			-- (Said with what it was found in.)
			local line = ""
			for l in t:gmatch("[^\n]+") do
				if string.find(l, s, 1, true) then
					line = l
					break
				end
			end
			expect(`{sel}: {line}`).to_be(`{sel}: no {s}`)
		end
	end
end

test("side panel: no symbol typed as text, in its head, tabs, crew or a detail", function()
	local app = open()
	app:command("orch.big_crew")
	settle(app)
	no_symbols(app, "#orch-head")
	no_symbols(app, "#orch-panel-tabs")
	no_symbols(app, NEEDS_HEAD)
	no_symbols(app, '#orch-list-running >> role:button "Running"')
	crew_tab(app)
	app:scroll("#orch-crew-scroll", 2000)
	settle(app)
	app:click("#orch-crew-idle >> .orch-fold-head")
	settle(app)
	no_symbols(app, "#orch-crew-list")
	app:click("#orch-panel-tabs >> role:tab [1]")
	settle(app)
	app:click(NEEDS_ROW)
	settle(app)
	no_symbols(app, "#orch-detail")
end)

-- A thread done with an ask of its still open: waiting on you, since it
-- asked, in its Crew row; "Completed" only once nothing is.
local function thread_status(app: any, chat: string, st: string)
	thread_row(app, chat, { status = st })
end

test("side panel: a finished thread with an open ask reads Waiting on you, not Completed", function()
	local app = open()
	thread_status(app, "th-ui-orch", "done")
	crew_tab(app)
	local ROW = '#orch-crew-waiting >> role:button "Open Orchestrator screen"'
	expect(app:has(`{ROW} >> .orch-status-input`)).to_be(true)
	expect(app:has(`{ROW} >> .orch-status-done`)).to_be(false)
	-- Its time is since it asked (the sample's ask: 200 s, "3m").
	expect(app:has(`{ROW} >> "3m"`)).to_be(true)
	-- Answered: nothing open, the thread done.
	local now = table.clone(app:state("orchestration") :: any)
	local asks = {}
	for _, a in now.asks do
		if a.id == "ak-1" then
			a = table.clone(a)
			a.state = "answered"
		end
		table.insert(asks, a)
	end
	now.asks = asks
	app:set_state("orchestration", now)
	settle(app)
	expect(app:has(ROW)).to_be(false)
	expect(app:has('#orch-crew-idle >> .orch-crew-latest >> "Orchestrator screen"')).to_be(true)
end)

-- The seam's drag (ds/orch_seam_drag), the page's handler itself, driven
-- with pointer positions: the width it keeps after each move.
test("side panel: the seam's drag keeps the width each position asks, within bounds", function()
	local SeamDrag = require("@ds/orch_seam_drag")
	local kept: number? = 480
	local page = 1200
	local seen: { { number } } = {}
	local drag = SeamDrag.new {
		width = function(): number
			return kept or 0
		end,
		page = function(): number
			return page
		end,
		set = function(w: number?)
			kept = w
		end,
		bounds = function(want: number, least: number, most: number)
			table.insert(seen, { want, least, most })
		end,
	}
	-- Not pressed: a move changes nothing.
	drag.move(100)
	expect(kept).to_be(480)
	drag.press(800)
	expect(drag.held()).to_be(true)
	-- Left 100: 100 wider.
	drag.move(700)
	expect(kept).to_be(580)
	-- Far left: as wide as leaves the conversation its least (1200 - 361).
	drag.move(100)
	expect(kept).to_be(839)
	expect(seen[#seen][1]).to_be(1180)
	expect(seen[#seen][2]).to_be(300)
	expect(seen[#seen][3]).to_be(839)
	-- Far right: its least.
	drag.move(1150)
	expect(kept).to_be(300)
	-- Back where it started, from the press (not the last move).
	drag.move(800)
	expect(kept).to_be(480)
	drag.release()
	expect(drag.held()).to_be(false)
	drag.move(600)
	expect(kept).to_be(480)
	-- A narrower page holds a press's width within it too.
	page = 700
	drag.press(500)
	drag.move(400)
	expect(kept).to_be(339)
	drag.release()
	-- A double press: back to its share (nothing kept).
	drag.press(500, 2)
	expect(kept).to_be_nil()
	expect(drag.held()).to_be(false)
end)
