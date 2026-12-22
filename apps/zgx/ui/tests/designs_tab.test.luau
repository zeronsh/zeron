-- The Designs page's tab on the top bar (screens/shell/designs_tab) and the
-- list of designs closed beside an open board, in the main window
-- (ui/designs_tab_fixture.luau).

local function settle(app: any)
	app:frames(70)
end

local function open(): any
	local app = mount("designs_tab_fixture.luau")
	app:resize(1600, 900)
	settle(app)
	return app
end

local function run(app: any, command: string)
	app:command(command)
	settle(app)
end

local function box(app: any, sel: string): { x: number, y: number, w: number, h: number }
	local first = string.match(app:tree(sel, 0), "[^\n]+") or ""
	local x, y, w, h = string.match(first, " (%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x([%d%.]+)")
	return { x = tonumber(x) or 0, y = tonumber(y) or 0, w = tonumber(w) or 0, h = tonumber(h) or 0 }
end

local function selected(app: any): boolean
	return string.find(app:state("shell_last_route") :: string, "/plugin/design-lab/workspace", 1, true) ~= nil
end

local function tabs_of(app: any, key: string): { any }
	local s = (app:state("panel_sessions") :: any)[key]
	return if s then s.tabs else {}
end

test("designs tab: there once Designs is opened, and as chats change", function()
	local app = open()
	expect(app:has("#designs-tab")).to_be(false)
	run(app, "designs.page")
	expect(app:has("#designs-tab")).to_be(true)
	expect(selected(app)).to_be(true)
	run(app, "designs.chat")
	expect(app:has("#designs-tab")).to_be(true)
	expect(selected(app)).to_be(false)
	-- Before the chats' tabs, and clear of them.
	local own, chat = box(app, "#designs-tab"), box(app, "#session-tab-own-relay")
	expect(chat.w > 0 and own.x + own.w <= chat.x).to_be(true)
	run(app, "orch.vpn")
	expect(app:has("#designs-tab")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("designs tab: a click goes back to the board as it was left", function()
	local app = open()
	run(app, "designs.page")
	run(app, "designs.open_Tokens")
	run(app, "designs.chat")
	app:click("#designs-tab")
	settle(app)
	expect(selected(app)).to_be(true)
	expect(#tabs_of(app, "page:design-lab/workspace")).to_be(1)
	expect(box(app, "#shell-files").w >= 300).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("designs tab: closed, it goes, and back to the last chat", function()
	local app = open()
	run(app, "designs.chat")
	run(app, "designs.page")
	app:hover("#designs-tab")
	settle(app)
	app:click('#designs-tab >> role:button "Close Tab"')
	settle(app)
	expect(app:has("#designs-tab")).to_be(false)
	expect(app:has("#session-header")).to_be(true)
	-- Closed from elsewhere, the chat shown stays.
	run(app, "designs.page")
	run(app, "orch.vpn")
	app:hover("#designs-tab")
	settle(app)
	app:click('#designs-tab >> role:button "Close Tab"')
	settle(app)
	expect(app:has("#designs-tab")).to_be(false)
	expect(app:has("#orchestrator-page")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("designs tab: gone while its plugin is off", function()
	local app = open()
	run(app, "designs.page")
	run(app, "designs.chat")
	run(app, "designs.off")
	expect(app:has("#designs-tab")).to_be(false)
end)

test("designs list: its × leaves the board alone; the sidebar's Designs brings it back", function()
	local app = open()
	run(app, "designs.page")
	expect(app:has("#designs-close-list")).to_be(false)
	run(app, "designs.open_Tokens")
	expect(app:has("#designs-close-list")).to_be(true)
	-- At its own top right corner.
	local page, x = box(app, "#shell-page"), box(app, "#designs-close-list >> role:button")
	expect(page.x + page.w - (x.x + x.w) <= 12 and x.y - page.y <= 12).to_be(true)
	local before = box(app, "#shell-files").w
	app:click("#designs-close-list >> role:button")
	settle(app)
	expect(box(app, "#shell-files").w > before + 200).to_be(true)
	expect(app:has("#designs-close-list")).to_be(false)
	-- Closed still, after a chat.
	run(app, "designs.chat")
	app:click("#designs-tab")
	settle(app)
	expect(app:has("#designs-close-list")).to_be(false)
	app:click('#shell-sidebar >> role:button "Designs"')
	settle(app)
	expect(app:has("#designs-close-list")).to_be(true)
	expect(math.abs(box(app, "#shell-files").w - before) <= 2).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("designs list: back by the board's own button, and with the last board closed", function()
	local app = open()
	run(app, "designs.page")
	run(app, "designs.open_Tokens")
	app:click("#designs-close-list >> role:button")
	settle(app)
	app:click('role:button "Show the designs list"')
	settle(app)
	expect(app:has("#designs-close-list")).to_be(true)
	app:click("#designs-close-list >> role:button")
	settle(app)
	local id = tabs_of(app, "page:design-lab/workspace")[1].id
	app:hover(`#panel-tab-{id}`)
	settle(app)
	app:click(`#panel-tab-{id} >> role:button "Close Tab"`)
	settle(app)
	expect(#tabs_of(app, "page:design-lab/workspace")).to_be(0)
	expect(app:state("shell_panel_expanded")["page:design-lab/workspace"]).to_be_nil()
	expect(app:error()).to_be_nil()
end)

test("designs beside an orchestrator: Side holds a board, kept for that orchestrator", function()
	local app = open()
	app:click('#orch-view >> role:radio "Side"')
	settle(app)
	app:click("#panel-open-design")
	settle(app)
	local tabs = tabs_of(app, "chat:orc-orch")
	expect(#tabs).to_be(1)
	expect(tabs[1].plugin).to_be("design-lab")
	expect(app:has("#orch-conversation")).to_be(true)
	run(app, "designs.chat")
	run(app, "orch.orch")
	expect(#tabs_of(app, "chat:orc-orch")).to_be(1)
	expect(box(app, "#shell-files").w >= 300).to_be(true)
	expect(app:error()).to_be_nil()
end)
