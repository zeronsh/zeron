-- An orchestrator's things in its chat's panel (screens/panel, its
-- profile screens/orchestrator/panel_tabs) on its page, in the sample world
-- (ui/orchestrator_fixture.luau, its panel open on its Tasks): its Tasks
-- and Crew in its profile's place, its crew on its profile; folding
-- sections kept for each orchestrator; the crew grouped, capped and said in
-- plain words; a card opened over its Tasks, and a thread (a Crew row, a
-- card's Open thread or thread row) opening its chat in one click; a new
-- orchestrator's profile and things saying what's empty; its pause; and no
-- symbol typed as text anywhere in it.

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

-- Its profile, back from what's open over it; then its thing `kind` open.
local function profile(app: any)
	while app:has("#bot-profile-back") do
		app:click("#bot-profile-back")
		settle(app)
	end
end
local function thing(app: any, kind: string)
	profile(app)
	-- (Its profile scrolled to it: its crew is low on it.)
	local at, view = box(app, `#bot-open-{kind}`), box(app, "#panel-empty")
	if at.y + at.h > view.y + view.h then
		app:scroll("#panel-empty", at.y + at.h - view.y - view.h + 24)
		settle(app)
	end
	app:click(`#bot-open-{kind}`)
	settle(app)
end
local function crew_tab(app: any)
	thing(app, "crew")
end

-- The panel's switch in the title bar, and whether it's open for chat `id`.
local PANEL = '#titlebar >> role:button "Panel"'
local function panel_open(app: any, id: string): boolean
	return ((app:state("shell_panel_open") :: any) or {})[id] == true
end

local function kept(app: any, id: string): any
	local all = app:state("orch_panel") :: any
	return (all and all[id]) or {}
end

test("side panel: Tasks and Crew open in its profile's place, never a tab; its crew on its profile", function()
	local app = open()
	expect(shown(app, "#orch-panel-tasks")).to_be(true)
	expect(app:has('#panel-strip >> role:tab "Tasks"')).to_be(false)
	crew_tab(app)
	expect(shown(app, "#orch-panel-crew")).to_be(true)
	expect(app:has("#orch-panel-tasks")).to_be(false)
	expect(app:has('#panel-strip >> role:tab "Crew"')).to_be(false)
	-- Of its four crew threads, three at work.
	profile(app)
	expect(app:has('#bot-open-crew >> "3 of 4 working"')).to_be(true)
	expect(app:error()).to_be_nil()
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
	-- Another orchestrator's own folds; back, still folded, and on its Crew.
	crew_tab(app)
	-- (As a person switches: the sidebar's row clicked, focus off the panel.)
	app:click('#sidebar-orchestration >> role:button "Exnomic VPN"')
	settle(app)
	expect(app:state("orch_route")).to_be("session:orc-vpn")
	-- (Its panel its own: shut until asked for.)
	app:click(PANEL)
	settle(app)
	thing(app, "tasks")
	expect(shown(app, "#orch-panel-tasks")).to_be(true)
	expect(shown(app, "#orch-row-it-moscow")).to_be(true)
	-- (The section's head says Bots: the one "Orchestrators" is its row.)
	app:click('#sidebar-orchestration >> role:button "Orchestrators"')
	settle(app)
	expect(app:state("orch_route")).to_be("session:orc-orch")
	expect(shown(app, "#orch-panel-crew")).to_be(true)
	thing(app, "tasks")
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
end)

test("side panel: a card's Open thread opens its chat in one click", function()
	local app = open()
	app:click("#orch-row-it-engine")
	settle(app)
	expect(shown(app, "#orch-detail")).to_be(true)
	app:click("#orch-detail-open")
	settle(app)
	expect(app:state("orch_route")).to_be("session:th-engine-state")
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

test("side panel: a card opens over its Tasks, the board's detail, its ask with its answers", function()
	local app = open()
	app:click("#orch-row-it-orch-screen")
	settle(app)
	expect(app:state("orch_route")).to_be("session:orc-orch")
	expect(app:has('#panel-strip >> role:tab "Orchestrator screen"')).to_be(false)
	expect(shown(app, "#orch-detail")).to_be(true)
	expect(app:has("#orch-panel-tasks")).to_be(false)
	expect(app:has('#bot-profile-bar >> "Orchestrator screen"')).to_be(true)
	-- The board's own detail (ds/orch_board_detail), not a second one.
	expect(app:has("#orch-detail >> .orch-detail")).to_be(true)
	expect(app:has('#orch-detail >> "Orchestrator screen"')).to_be(true)
	expect(app:has('#orch-detail >> role:button "Side by side"')).to_be(true)
	-- Back: Tasks again, nothing asked of the engine; back again, its profile.
	local before = app:state("orch_calls")
	app:click("#bot-profile-back")
	settle(app)
	expect(app:has("#orch-detail")).to_be(false)
	expect(shown(app, "#orch-panel-tasks")).to_be(true)
	expect(app:state("orch_calls")).to_be(before)
	app:click("#bot-profile-back")
	settle(app)
	expect(shown(app, "#bot-profile")).to_be(true)
end)

test("side panel: Mark done in a card's tab closes the card, the tab staying on it", function()
	local app = open()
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

test("side panel: a new orchestrator opens on its conversation; its profile and things say what's empty", function()
	local app = open()
	app:command("orch.fresh")
	settle(app)
	-- Its conversation alone, its empty chat saying what to type first.
	expect(shown(app, "#transcript")).to_be(true)
	expect(panel_open(app, "orc-fresh")).to_be(false)
	expect(shown(app, "#orch-first-hint")).to_be(true)
	-- Its profile, Tasks and Crew there.
	app:click(PANEL)
	settle(app)
	expect(app:has('#orch-name >> "Release train"')).to_be(true)
	expect(shown(app, "#bot-open-tasks")).to_be(true)
	expect(shown(app, "#bot-open-crew")).to_be(true)
	-- Tasks: the list's own empty sections.
	thing(app, "tasks")
	expect(app:wait('#orch-list-needs_you >> "Nothing needs you"', { timeout_ms = 2000 })).to_be(true)
	expect(app:has('#orch-list-running >> "Nothing is running"')).to_be(true)
	expect(app:has('#orch-list-done >> "Nothing finished today"')).to_be(true)
	-- Crew: no crew yet.
	crew_tab(app)
	expect(shown(app, "#orch-crew-list >> .orch-crew-empty")).to_be(true)
	expect(app:has('#orch-crew-list >> "No crew yet"')).to_be(true)
	-- Its first task: a row in the list.
	thing(app, "tasks")
	app:command("orch.fresh_task")
	settle(app)
	expect(shown(app, "#orch-row-it-fresh")).to_be(true)
	expect(app:has('#orch-row-it-fresh >> "Release notes"') or app:has('#orch-row-it-fresh "Release notes"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("side panel: the pause and settings say what they do; paused shows", function()
	local app = open()
	profile(app)
	expect(app:has('#orch-pause')).to_be(true)
	expect(app:has('#bot-status >> "Paused"')).to_be(false)
	app:command("orch.fresh")
	settle(app)
	app:command("orch.orch")
	settle(app)
	profile(app)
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
	expect(app:has('#bot-status >> "Paused"')).to_be(true)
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

test("side panel: no symbol typed as text, in its profile, tasks, crew or a detail", function()
	local app = open()
	app:command("orch.big_crew")
	settle(app)
	no_symbols(app, NEEDS_HEAD)
	no_symbols(app, '#orch-list-running >> role:button "Running"')
	crew_tab(app)
	app:scroll("#orch-crew-scroll", 2000)
	settle(app)
	app:click("#orch-crew-idle >> .orch-fold-head")
	settle(app)
	no_symbols(app, "#orch-crew-list")
	thing(app, "tasks")
	app:click(NEEDS_ROW)
	settle(app)
	no_symbols(app, "#orch-detail")
	profile(app)
	no_symbols(app, "#bot-profile")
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
