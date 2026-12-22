local function eventually(app: any, ok: () -> boolean, ms: number?): boolean
	local tries = math.ceil((ms or 15000) / 50)
	for _ = 1, tries do
		if ok() then
			return true
		end
		app:wait('"never shown, only waited past"', { timeout_ms = 50 })
	end
	return ok()
end

local function closed(app: any, title: string): boolean
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(`dialog "{title}"`, 1, true) then
			return line:find(" hidden", 1, true) ~= nil
		end
	end
	return true
end

local function kinds(app: any, id: string): string
	local s = ((app:state("panel_sessions") :: any) or {})[`chat:{id}`]
	local out: { string } = {}
	for _, t in (if s then s.tabs else {}) do
		table.insert(out, t.kind)
	end
	return table.concat(out, ",")
end

local function show_chat(app: any, title: string)
	app:click(`#shell-sidebar >> role:button "{title}"`)
	app:frames(20)
end

local function open_home(app: any)
	app:click('#titlebar >> role:button "Panel"')
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
end

test("an unresolved session leaves the no-project panel on the home route", function()
	local app = mount("panel_route_fixture.luau")
	app:resize(900, 640)
	expect(app:wait('"Nothing open"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has("#panel-open-terminal")).to_be(false)
	app:command("test.new_chat")
	expect(app:wait("#panel-open-terminal", { timeout_ms = 15000 })).to_be(true)
	expect(app:has("#panel-open-files")).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("the home's letter keys work from the title bar's Panel button, as the panel opens", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	show_chat(app, "Fix the build")
	open_home(app)
	app:key("t")
	expect(eventually(app, function(): boolean
		return kinds(app, "a1") == "terminal"
	end)).to_be(true)
end)

test("a panel home hidden by fit ignores its terminal shortcut", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	show_chat(app, "Fix the build")
	open_home(app)
	app:resize(300, 800)
	expect(eventually(app, function(): boolean
		app:frames(5)
		return app:state("shell_files_shown_width") == 0
	end)).to_be(true)
	expect((app:state("shell_panel_open") :: any).a1).to_be(true)
	app:key("t")
	app:frames(10)
	expect(kinds(app, "a1")).to_be("")
end)

test("the panel beside Settings handles launcher keys and panel commands", function()
	local app = mount("shell_fixture.luau")
	app:resize(1400, 800)
	app:frames(30)
	show_chat(app, "Fix the build")
	open_home(app)
	app:command("shell.settings")
	expect(app:wait("#shell-settings")).to_be(true)
	app:key("b")
	app:frames(20)
	expect(kinds(app, "a1")).to_be("browser")
	app:command("shell.toggle_files_tab")
	app:frames(20)
	expect(kinds(app, "a1")).to_be("browser,files")
	expect(app:has("#files-pane")).to_be(true)
	app:command("fixture.show_files")
	expect(app:state("fixture_show_files_handled")).to_be(true)
	expect(app:has("#shell-settings")).to_be(true)
end)

test("the home's letter keys work from + in the strip", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	show_chat(app, "Fix the build")
	open_home(app)
	app:click("#panel-open-files")
	expect(app:wait('#panel-strip >> role:tab', { timeout_ms = 15000 })).to_be(true)
	app:click('role:button "New Tab"')
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:key("b")
	expect(eventually(app, function(): boolean
		return kinds(app, "a1") == "files,browser"
	end)).to_be(true)
end)

test("typing in the composer never opens anything from the home", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	show_chat(app, "Fix the build")
	open_home(app)
	app:type('role:textbox "Message"', "bft")
	app:frames(20)
	expect(kinds(app, "a1")).to_be("")
	expect(app:text('role:textbox "Message"')).to_contain("bft")
end)

local function home(): any
	local app = mount("panel_home_fixture.luau")
	app:resize(1000, 900)
	app:frames(20)
	expect(app:error()).to_be_nil()
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:frames(10)
	return app
end

local function calls(app: any): string
	return tostring(app:state("calls") or "")
end

local function tabs_of(app: any, id: string?): { any }
	local s = ((app:state("panel_sessions") :: any) or {})[`chat:{id or "chat-1"}`]
	return if s then s.tabs else {}
end

local function home_kinds(app: any): string
	local out: { string } = {}
	for _, t in tabs_of(app) do
		table.insert(out, t.kind)
	end
	return table.concat(out, ",")
end

local function back_home(app: any)
	app:click('role:button "New Tab"')
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:frames(5)
end

test("the home says where the session runs: its device, project and branch, by name alone", function()
	local app = home()
	expect(app:has('#panel-home-device >> \"work-laptop\"')).to_be(true)
	expect(app:has('#panel-home-project >> \"comet-native\"')).to_be(true)
	expect(app:has('#panel-home-branch >> \"zeron/panel-home\"')).to_be(true)
	app:frames(10)
	expect(app:has('#panel-home-branch >> "+324962"')).to_be(false)
	expect(app:has("#panel-home-branch-slot")).to_be(true)
	expect(string.find(calls(app), "totals:", 1, true)).to_be(nil)
end)

test("another device's session: its name, away when it can't be reached; no project says so", function()
	local app = home()
	app:set_state("test_home_session", { id = "chat-2", cwd = "/srv" })
	expect(app:wait('#panel-home-device >> "devbox"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('#panel-home-project >> \"No project\"')).to_be(true)
	expect(app:has('#panel-home-device >> role:img "Away: it can\'t be reached now"')).to_be(false)
	app:command("away")
	app:frames(10)
	expect(app:has('#panel-home-device >> role:img "Away: it can\'t be reached now"')).to_be(true)
	expect(app:has("#panel-home-actions")).to_be(false)
end)

test("each row opens what it says: browser, file viewer, terminal, side chat, fork", function()
	local app = home()
	app:click("#panel-open-browser")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "browser"
	end)).to_be(true)
	back_home(app)
	app:click("#panel-open-files")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "browser,files"
	end)).to_be(true)
	back_home(app)
	app:click("#panel-open-terminal")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "browser,files,terminal"
	end)).to_be(true)
	back_home(app)
	app:click("#panel-open-side-chat")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "browser,files,terminal,side_chat" and app:has(".side-chat-tab")
	end)).to_be(true)
	expect(calls(app)).never.to_contain("create:")
	back_home(app)
	app:click("#panel-open-fork")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "browser,files,terminal,side_chat,side_chat" and calls(app):find("fork:chat-1:", 1, true) ~= nil
	end)).to_be(true)
end)

test("the letters work from a button outside the panel, and S and K make a side chat and a fork", function()
	local app = home()
	expect(app:has('#panel-open-side-chat >> "S"')).to_be(true)
	expect(app:has('#panel-open-fork >> "K"')).to_be(true)
	app:click("#outside")
	app:key("s")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "side_chat"
	end)).to_be(true)
	back_home(app)
	app:click("#outside")
	app:key("k")
	expect(eventually(app, function(): boolean
		return calls(app):find("fork:chat-1:", 1, true) ~= nil and home_kinds(app) == "side_chat,side_chat"
	end)).to_be(true)
	back_home(app)
	app:type('role:textbox "Message"', "tfb")
	app:frames(10)
	expect(home_kinds(app)).to_be("side_chat,side_chat")
end)

test("a letter the home has no row for is passed on to plugins' rows; none from a text field", function()
	local app = home()
	app:click("#outside")
	app:key("c")
	app:frames(3)
	local passed = app:state("panel_home_key") :: any
	expect(passed.key).to_be("C")
	local n = passed.n
	app:key("h")
	app:frames(3)
	passed = app:state("panel_home_key") :: any
	expect(passed.key).to_be("H")
	expect(passed.n).to_be(n + 1)
	app:type('role:textbox "Message"', "c")
	app:frames(3)
	expect((app:state("panel_home_key") :: any).n).to_be(n + 1)
end)

test("an action runs in a terminal tab of its own, titled by it, attached to the engine's terminal", function()
	local app = home()
	expect(app:wait('role:button "Run Dev server"', { timeout_ms = 15000 })).to_be(true)
	expect(calls(app)).to_contain("actions:p1:d")
	app:click('role:button "Run Dev server"')
	expect(eventually(app, function(): boolean
		return app:has("#stub-terminal") and app:text("#stub-terminal"):find("bridge term-action", 1, true) ~= nil
	end)).to_be(true)
	expect(calls(app)).to_contain("run:p1:chat-1:d:a1")
	expect(calls(app)).to_contain("term:attach:term-action")
	expect(app:has('#panel-strip >> role:tab "Dev server"')).to_be(true)
end)

test("Add action asks for a name and a command, then adds it; an import comes filled in", function()
	local app = home()
	expect(app:wait('role:button "Add action"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:button "Add action"')
	expect(app:wait('role:dialog >> "Add action"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	app:click('role:button "Save action"')
	app:frames(5)
	expect(app:has('#panel-home-editor-problem >> \"Action name is required\"')).to_be(true)
	app:type('role:textbox "Name"', "Lint")
	app:click('role:button "Save action"')
	app:frames(5)
	expect(app:has('#panel-home-editor-problem >> \"Action command is required\"')).to_be(true)
	app:type('role:textbox "Command"', "cargo clippy")
	app:click('role:radio "Lint"')
	app:click('role:checkbox "Run automatically on worktree creation"')
	app:click('role:checkbox "Run automatically on worktree deletion"')
	app:click('role:button "Save action"')
	expect(eventually(app, function(): boolean
		return app:has('role:button "Run Lint (setup)"') or app:has('role:button "Run Lint"')
	end)).to_be(true)
	expect(calls(app)).to_contain("save:p1:new:Lint:cargo clippy:lint:true:true")
	expect(app:has('#panel-home-actions >> "Lint (setup, teardown)"')).to_be(true)
	expect(eventually(app, function(): boolean
		return closed(app, "Add action")
	end)).to_be(true)
	app:click('role:button "Import Tests"')
	expect(app:wait('role:dialog >> "Add action"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	app:click('role:button "Save action"')
	expect(eventually(app, function(): boolean
		return calls(app):find("save:p1:new:Tests:cargo test:test:false:false", 1, true) ~= nil
	end)).to_be(true)
end)

test("an action's gear edits it; Delete asks first, then it's gone", function()
	local app = home()
	expect(app:wait('role:button "Run Dev server"', { timeout_ms = 15000 })).to_be(true)
	local function gear_line(): string
		for line in app:tree():gmatch("[^\n]+") do
			if line:find('button "Edit Dev server"', 1, true) then
				return line
			end
		end
		return ""
	end
	expect(gear_line()).to_contain("hidden")
	app:hover('role:button "Run Dev server"')
	app:frames(5)
	expect(gear_line()).never.to_contain("hidden")
	app:click('role:button "Edit Dev server"')
	expect(app:wait('role:dialog >> "Edit action"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	expect(app:text('role:textbox "Name"')).to_contain("Dev server")
	expect(calls(app)).never.to_contain("run:")
	app:type('role:textbox "Name"', " 2")
	app:click('role:button "Save action"')
	expect(eventually(app, function(): boolean
		return app:has('role:button "Run Dev server 2"')
	end)).to_be(true)
	expect(calls(app)).to_contain("save:p1:a1:Dev server 2:npm run dev:play:false:false")
	expect(eventually(app, function(): boolean
		return closed(app, "Edit action")
	end)).to_be(true)
	app:hover('role:button "Run Dev server 2"')
	app:frames(5)
	app:click('role:button "Edit Dev server 2"')
	expect(app:wait('role:button "Delete action"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	app:click('role:button "Delete action"')
	expect(app:wait('"Delete action?"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	app:click('role:button "Delete"')
	expect(eventually(app, function(): boolean
		return not app:has('role:button "Run Dev server 2"')
	end)).to_be(true)
	expect(calls(app)).to_contain("delete:p1:a1")
end)

local function ask_to_delete(app: any)
	expect(app:wait('role:button "Delete worktree"', { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-home-delete-worktree")
	expect(app:wait('role:dialog >> "Delete worktree?"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
end

test("Delete worktree says what goes, asks first, then the row is gone, until a later session has a worktree there", function()
	local app = home()
	app:command("teardown_action")
	app:command("worktree_mate")
	ask_to_delete(app)
	expect(app:has('role:dialog >> "/proj"')).to_be(true)
	expect(app:tree()).to_contain("zeron/panel-home")
	expect(app:tree()).to_contain("1 other session also works in it.")
	expect(calls(app)).never.to_contain("delete_worktree:")
	app:click('role:dialog >> role:button "Cancel"')
	expect(eventually(app, function(): boolean
		return closed(app, "Delete worktree?")
	end)).to_be(true)
	expect(calls(app)).never.to_contain("delete_worktree:")
	ask_to_delete(app)
	app:click('role:dialog >> role:button "Delete worktree"')
	expect(eventually(app, function(): boolean
		return not app:has("#panel-home-delete-worktree") and closed(app, "Delete worktree?")
	end)).to_be(true)
	expect(calls(app)).to_contain("delete_worktree:p1:d:/Users/me/comet-native:/proj:false")
	app:command("same_path_again")
	expect(app:wait("#panel-home-delete-worktree", { timeout_ms = 15000 })).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a failed teardown keeps the worktree and shows its output; Cancel leaves it, Delete anyway skips the teardown", function()
	local app = home()
	app:command("teardown_fails")
	for _, choice in { "Cancel", "Delete anyway" } do
		ask_to_delete(app)
		app:click('role:dialog >> role:button "Delete worktree"')
		expect(app:wait('role:dialog >> "Teardown failed"', { timeout_ms = 15000 })).to_be(true)
		app:frames(30)
		expect(app:tree()).to_contain("“Stop services” ended with exit code 1.")
		expect(app:text("#panel-worktree-output")).to_contain("permission denied")
		expect(app:has("#panel-home-delete-worktree")).to_be(true)
		expect(calls(app)).never.to_contain("/proj:true")
		app:click(`role:dialog >> role:button "{choice}"`)
		expect(eventually(app, function(): boolean
			return closed(app, "Teardown failed")
		end)).to_be(true)
	end
	expect(calls(app)).to_contain("delete_worktree:p1:d:/Users/me/comet-native:/proj:true")
	expect(app:has("#panel-home-delete-worktree")).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("a deletion under way can't be cancelled, closed or asked for twice", function()
	local app = home()
	app:command("delete_waits")
	ask_to_delete(app)
	app:click('role:dialog >> role:button "Delete worktree"')
	app:frames(5)
	expect(app:tree('role:dialog >> role:button "Cancel"')).to_contain("disabled")
	app:click('role:dialog >> role:button "Cancel"')
	app:key("Escape")
	app:click('role:dialog >> role:button "Delete worktree"')
	app:frames(30)
	expect(closed(app, "Delete worktree?")).to_be(false)
	local _, asked = calls(app):gsub("delete_worktree:", "")
	expect(asked).to_be(1)
	app:command("delete_finishes")
	expect(eventually(app, function(): boolean
		return closed(app, "Delete worktree?") and not app:has("#panel-home-delete-worktree")
	end)).to_be(true)
end)

test("a deletion the engine refuses says why and keeps the dialog", function()
	local app = home()
	app:command("delete_refused")
	ask_to_delete(app)
	app:click('role:dialog >> role:button "Delete worktree"')
	expect(app:wait('#panel-worktree-problem >> "A session is still working in this worktree. Stop it first."', { timeout_ms = 15000 })).to_be(true)
	expect(app:has("#panel-home-delete-worktree")).to_be(true)
end)

test("an engine from before teardown is offered neither the deletion nor the action's option, and its flag isn't touched", function()
	local app = home()
	app:command("older_engine")
	expect(eventually(app, function(): boolean
		return not app:has("#panel-home-delete-worktree")
	end)).to_be(true)
	expect(app:wait('role:button "Import Tests"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:button "Import Tests"')
	expect(app:wait('role:dialog >> "Add action"', { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	expect(app:has('role:checkbox "Run automatically on worktree deletion"')).to_be(false)
	app:click('role:button "Save action"')
	expect(eventually(app, function(): boolean
		return calls(app):find("save:p1:new:Tests:cargo test:test:false:nil", 1, true) ~= nil
	end)).to_be(true)
end)

test("a session in the project's own folder has no worktree to delete", function()
	local app = home()
	expect(app:has("#panel-home-delete-worktree")).to_be(true)
	app:command("own_folder")
	expect(eventually(app, function(): boolean
		return not app:has("#panel-home-delete-worktree")
	end)).to_be(true)
end)

test("actions that couldn't load say why, and Retry loads them", function()
	local app = home()
	app:command("actions_fail")
	app:set_state("panel_home_actions", {})
	app:set_state("test_home_generation", 2)
	app:frames(20)
	expect(app:wait('"The engine couldn\'t read zeron.json"', { timeout_ms = 15000 })).to_be(true)
	app:command("actions_ok")
	app:click("#panel-home-actions-retry")
	expect(app:wait('role:button "Run Dev server"', { timeout_ms = 15000 })).to_be(true)
end)

local function built(app: any, what: string): number
	local n = 0
	for _ in app:tree():gmatch(what) do
		n += 1
	end
	return n
end

test("the side chats and subagents lists open their lanes' tabs", function()
	local app = home()
	expect(app:has('#panel-home-side >> "Side chats"')).to_be(true)
	expect(app:has('#panel-home-subagents >> "Subagents"')).to_be(true)
	app:click('role:button "Open side chat Why does the sync test flake?"')
	expect(eventually(app, function(): boolean
		return app:has(".side-chat-tab") and calls(app):find("watch:side-a", 1, true) ~= nil
	end)).to_be(true)
	back_home(app)
	app:click('role:button "Open subagent scan the repo"')
	expect(eventually(app, function(): boolean
		return app:has(".subagent-tab") and calls(app):find("watch:chat-1--sub--1", 1, true) ~= nil
	end)).to_be(true)
	back_home(app)
	app:click('role:button "Open subagent read the docs"')
	expect(eventually(app, function(): boolean
		return calls(app):find("watch:chat-1--sub--2:frozen", 1, true) ~= nil
	end)).to_be(true)
end)

test("hundreds of lanes: the first five and those needing you, then Show N more; shown whole, the home scrolls to the last, building only the rows it shows", function()
	local app = home()
	app:command("many")
	app:frames(30)
	app:click("#panel-home-side-head")
	app:frames(30)
	app:click("#panel-home-subagents-head")
	app:frames(30)
	app:hover("#panel-home-open")
	app:frames(10)
	expect(app:has('#panel-home-side-head >> "302"')).to_be(true)
	expect(app:has('#panel-home-subagents-head >> "202"')).to_be(true)
	app:click("#panel-home-subagents-head")
	app:frames(30)
	app:click("#panel-home-side-head")
	app:frames(30)
	expect(built(app, 'button "Open side chat ')).to_be(6)
	expect(app:has('role:button "Open side chat Side chat 250"')).to_be(true)
	expect(app:has('role:button "Open side chat Side chat 4"')).to_be(false)
	expect(app:has('#panel-home-side-list-pager >> "Show 296 more"')).to_be(true)
	local function subagents_shown(): number
		local h = app:tree("#panel-home-subagent-list"):match("^%s*@%d+[^\n]- [%-%d.]+,[%-%d.]+ [%d.]+x([%d.]+)")
		return (tonumber(h) :: number) / 32
	end
	expect(subagents_shown() > 5).to_be(true)
	local seen = {}
	for i = 2, 202 do
		seen[`chat-1--sub--{i}`] = os.time()
	end
	app:set_state("screens/panel/lanes_seen.luau::panel_lanes_seen", seen)
	app:frames(30)
	expect(subagents_shown()).to_be(5)
	expect(app:has('#panel-home-subagent-list-pager >> "Show 197 more"')).to_be(true)
	app:scroll("#panel-empty", 1200)
	app:frames(5)
	local function pager_y(): number
		return tonumber(app:tree("#panel-home-side-list-pager"):match(",([%-%d.]+) [%d.]+x")) :: number
	end
	local from = pager_y()
	app:click("#panel-home-side-list-pager")
	app:frames(4)
	local moving = pager_y()
	app:frames(30)
	expect(moving > from and moving < pager_y()).to_be(true)
	expect(app:has('#panel-home-side-list-pager >> "Show less"')).to_be(true)
	local view = app:tree("#panel-empty"):match("^%s*@%d+[^\n]- [%-%d.]+,[%-%d.]+ [%d.]+x([%d.]+)")
	local fits = math.ceil((tonumber(view) :: number) / 32) + 4
	expect(built(app, 'button "Open side chat ') <= fits).to_be(true)
	app:click("#panel-home-side-head")
	app:frames(30)
	app:click("#panel-home-side-head")
	app:frames(30)
	local shown = built(app, 'button "Open side chat ')
	expect(shown > 0 and shown <= fits).to_be(true)
	local most = 0
	for _ = 1, 40 do
		app:scroll("#panel-empty", 600)
		app:frames(2)
		most = math.max(most, built(app, 'button "Open side chat '))
	end
	expect(most > 0 and most <= fits).to_be(true)
	expect(app:has('role:button "Open side chat Side chat 300"')).to_be(true)
	app:click('role:button "Open side chat Side chat 300"')
	expect(eventually(app, function(): boolean
		return calls(app):find("watch:side-300", 1, true) ~= nil
	end)).to_be(true)
	back_home(app)
	for _ = 1, 40 do
		app:scroll("#panel-empty", 600)
		app:frames(2)
	end
	app:click("#panel-home-side-list-pager")
	app:frames(30)
	expect(built(app, 'button "Open side chat ')).to_be(6)
end)

test("Show N more and Show less ease the list, what's under it going with it, over rows that are still there", function()
	local app = home()
	app:command("many")
	app:frames(30)
	local seen = {}
	for i = 2, 202 do
		seen[`chat-1--sub--{i}`] = os.time()
	end
	app:set_state("screens/panel/lanes_seen.luau::panel_lanes_seen", seen)
	app:frames(30)
	local function y_of(target: string): number
		return tonumber(app:tree(target):match(",([%-%d.]+) [%d.]+x")) :: number
	end
	local function pager_y(): number
		return y_of("#panel-home-side-list-pager")
	end
	local function under_y(): number
		return y_of("#panel-home-subagents-head")
	end
	local from = pager_y()
	local apart = under_y() - from
	app:click("#panel-home-side-list-pager")
	app:frames(4)
	local moving = pager_y()
	expect(under_y() - moving).to_be(apart)
	app:frames(30)
	expect(moving > from and moving < pager_y()).to_be(true)
	expect(under_y() - pager_y()).to_be(apart)
	for _ = 1, 40 do
		app:scroll("#panel-empty", 600)
		app:frames(2)
	end
	local list_y = y_of("#panel-home-side-list")
	app:click("#panel-home-side-list-pager")
	app:frames(4)
	local going = y_of("#panel-home-side-list")
	expect(going > list_y).to_be(true)
	expect(built(app, 'button "Open side chat ') > 6).to_be(true)
	expect(under_y() - pager_y()).to_be(apart)
	app:frames(30)
	expect(y_of("#panel-home-side-list") > going).to_be(true)
	expect(built(app, 'button "Open side chat ')).to_be(6)
	expect(app:has('#panel-home-side-list-pager >> "Show 296 more"')).to_be(true)
	expect(under_y() - pager_y()).to_be(apart)
end)

test("with motion reduced, Show N more and Show less land at once, no row put away left behind", function()
	local app = home()
	app:set_state("motion_reduce", true)
	app:command("many")
	app:frames(30)
	local function list_h(): number
		local h = app:tree("#panel-home-side-list"):match("^%s*@%d+[^\n]- [%-%d.]+,[%-%d.]+ [%d.]+x([%d.]+)")
		return tonumber(h) :: number
	end
	local function under_y(): number
		return tonumber(app:tree("#panel-home-subagents-head"):match(",([%-%d.]+) [%d.]+x")) :: number
	end
	expect(list_h()).to_be(192)
	app:click("#panel-home-side-list-pager")
	app:frames(2)
	local y = under_y()
	expect(list_h() > 192).to_be(true)
	app:frames(30)
	expect(under_y()).to_be(y)
	app:scroll("#panel-empty", y - 300)
	app:frames(5)
	app:click("#panel-home-side-list-pager")
	app:frames(2)
	expect(list_h()).to_be(192)
end)

test("a part folded stays folded for its session, across sessions and a reload; another's is its own", function()
	local app = home()
	app:click("#panel-home-side-head")
	app:frames(30)
	expect(app:has('role:button "Open side chat Why does the sync test flake?"')).to_be(false)
	expect(app:has('role:button "Open subagent scan the repo"')).to_be(true)
	app:set_state("test_home_session", { id = "chat-2", cwd = "/srv" })
	expect(app:wait('#panel-home-device >> "devbox"', { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_home_session", { id = "chat-1", cwd = "/proj" })
	expect(app:wait('#panel-home-device >> "work-laptop"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('role:button "Open side chat Why does the sync test flake?"')).to_be(false)
	app:set_state("test_home_generation", 2)
	expect(app:wait('#panel-home-side-head', { timeout_ms = 15000 })).to_be(true)
	app:frames(10)
	expect(app:has('role:button "Open side chat Why does the sync test flake?"')).to_be(false)
	app:click("#panel-home-side-head")
	app:frames(10)
	expect(app:has('role:button "Open side chat Why does the sync test flake?"')).to_be(true)
end)

local function span_of(app: any, target: string): (number, number)
	local line = string.match(app:tree(target), "[^\n]+") or ""
	local y, h = line:match(" %-?%d+,(%-?%d+) %d+x(%d+)")
	return tonumber(y) or 0, tonumber(h) or 0
end

local function centred(app: any, lift: number): boolean
	local py, ph = span_of(app, "#panel-empty")
	local by, bh = span_of(app, "#panel-home-block")
	if bh >= ph then
		return by == py
	end
	local over, under = by - py, py + ph - by - bh
	return math.abs((under - over) - math.min(lift, ph - bh)) <= 1
end

test("the home stands a little over the panel's middle as its parts open, close and grow", function()
	local app = home()
	app:resize(1000, 1000)
	app:frames(10)
	local py, ph = span_of(app, "#panel-empty")
	local by, bh = span_of(app, "#panel-home-block")
	local lift = (py + ph - by - bh) - (by - py)
	expect(lift > 40).to_be(true)
	app:click("#panel-home-subagents-head")
	app:frames(30)
	expect(centred(app, lift)).to_be(true)
	app:click("#panel-home-subagents-head")
	app:command("many")
	app:frames(30)
	expect(centred(app, lift)).to_be(true)
end)

local function left_of(app: any, target: string): number?
	for line in app:tree(target):gmatch("[^\n]+") do
		local x = line:match(" (%-?%d+),%-?%d+ %d+x%d+")
		if x then
			return tonumber(x)
		end
	end
	return nil
end

test("side chats and subagents are the sidebar's rows: its header, its pager, its view's Harness", function()
	local app = home()
	expect(app:has("#panel-home-side-head")).to_be(true)
	expect(app:has("#panel-home-side-list >> .panel-home-lane >> .session-title")).to_be(true)
	local with_mark = left_of(app, '#panel-home-side-list >> "Why does the sync test flake?"') :: number
	app:set_state("sidebar.view", { details = { harness = false } })
	app:frames(30)
	local without = left_of(app, '#panel-home-side-list >> "Why does the sync test flake?"') :: number
	expect(without < with_mark).to_be(true)
	app:set_state("sidebar.view", { details = { harness = true } })
	app:frames(30)
	expect(left_of(app, '#panel-home-side-list >> "Why does the sync test flake?"')).to_be(with_mark)
end)

local function lane_row(app: any, label: string): string
	return app:tree(`role:button "{label}"`)
end

test("a finished lane shows its check until its tab is opened, then its time; finishing again shows it again", function()
	local app = home()
	expect(lane_row(app, "Open subagent read the docs")).to_contain("Completed")
	app:click('role:button "Open subagent read the docs"')
	expect(eventually(app, function(): boolean
		return calls(app):find("watch:chat-1--sub--2:frozen", 1, true) ~= nil
	end)).to_be(true)
	back_home(app)
	expect(lane_row(app, "Open subagent read the docs")).never.to_contain("Completed")
	expect(lane_row(app, "Open subagent read the docs")).to_contain("5m")

	app:command("side_done")
	app:frames(10)
	expect(lane_row(app, "Open side chat Draft the release notes")).to_contain("Completed")
	app:click('role:button "Open side chat Draft the release notes"')
	expect(app:wait(".side-chat-tab", { timeout_ms = 15000 })).to_be(true)
	back_home(app)
	expect(lane_row(app, "Open side chat Draft the release notes")).never.to_contain("Completed")
	app:command("side_done")
	app:frames(10)
	expect(lane_row(app, "Open side chat Draft the release notes")).to_contain("Completed")
	local kept = (app:state("screens/panel/lanes_seen.luau::panel_lanes_seen") :: any) or {}
	expect(kept["chat-1--sub--2"] ~= nil).to_be(true)
end)

test("unseen finished lanes count as those needing you: they show past the first five", function()
	local app = home()
	app:command("many")
	app:frames(30)
	expect(app:has('#panel-home-subagent-list-pager')).to_be(false)
end)

local function groups(app: any, list: string): { string }
	local out = {}
	for line in app:tree(list):gmatch("[^\n]+") do
		local name = line:match(' button "([^"]+)"')
		if name and not name:find("^Open ") and not name:find("^Show ") then
			table.insert(out, name)
		end
	end
	return out
end

test("side chats are grouped as the sidebar's view groups sessions (by project, by device, or one list); subagents never are", function()
	local app = home()
	app:command("side_elsewhere")
	app:frames(10)
	expect(#groups(app, "#panel-home-side-list")).to_be(0)
	app:set_state("sidebar.view", { organize = "project" })
	app:frames(30)
	expect(table.concat(groups(app, "#panel-home-side-list"), ",")).to_be("comet-native")
	expect(#groups(app, "#panel-home-subagent-list")).to_be(0)
	app:set_state("sidebar.view", { organize = "device" })
	app:frames(30)
	expect(table.concat(groups(app, "#panel-home-side-list"), ",")).to_be("devbox,work-laptop")
	expect(#groups(app, "#panel-home-subagent-list")).to_be(0)
	expect(app:has('#panel-home-subagent-list >> role:button "Open subagent scan the repo"')).to_be(true)
	app:click('#panel-home-side-list >> role:button "devbox"')
	app:frames(30)
	expect(app:has('role:button "Open side chat Try it on the devbox"')).to_be(false)
	expect(app:has('role:button "Open side chat Draft the release notes"')).to_be(true)
end)

test("side chats on separate Cloud sandboxes group together under one Cloud device group", function()
	local app = home()
	app:command("side_cloud")
	app:frames(10)
	app:set_state("sidebar.view", { organize = { "project", "device" } })
	app:frames(30)
	expect(table.concat(groups(app, "#panel-home-side-list"), ",")).to_be("comet-native,Cloud session,work-laptop")
	expect(app:has('role:button "Open side chat Cloud run one"')).to_be(true)
	expect(app:has('role:button "Open side chat Cloud run two"')).to_be(true)
	expect(app:has('role:button "Open side chat Cloud run archived sandbox"')).to_be(true)
	app:click('#panel-home-side-list >> role:button "Cloud session"')
	app:frames(30)
	expect(app:has('role:button "Open side chat Cloud run one"')).to_be(false)
	expect(app:has('role:button "Open side chat Cloud run two"')).to_be(false)
	expect(app:has('role:button "Open side chat Cloud run archived sandbox"')).to_be(false)
	expect(app:has('role:button "Open side chat Draft the release notes"')).to_be(true)
	app:set_state("sidebar.view", { organize = "device" })
	app:frames(30)
	app:hover('#panel-home-side-list >> role:button "Cloud session"')
	app:frames(10)
	expect(app:has('#panel-home-side-list-new-device:cloud')).to_be(false)
	app:hover("#panel-home-device")
	app:frames(10)
	expect(table.concat(groups(app, "#panel-home-side-list"), ",")).to_be("Cloud session,work-laptop")
end)

test("a lane's tab in front from anywhere (a spawn chip, the lanes card) counts as seeing it", function()
	local app = home()
	expect(lane_row(app, "Open subagent read the docs")).to_contain("Completed")
	app:set_state("panel_sessions", {
		["chat:chat-1"] = { tabs = { { id = "chip-tab", kind = "subagent", chat = "chat-1--sub--2", title = "read the docs" } }, active = "chip-tab", visited = { "chip-tab" } },
	})
	app:frames(10)
	local kept = (app:state("screens/panel/lanes_seen.luau::panel_lanes_seen") :: any) or {}
	expect(kept["chat-1--sub--2"] ~= nil).to_be(true)
end)

local function row_h(app: any, scope: string, label: string): number?
	for line in app:tree(scope):gmatch("[^\n]+") do
		if line:find(` button "{label}"`, 1, true) then
			return tonumber(line:match(" %-?%d+,%-?%d+ %d+x(%d+)"))
		end
	end
	return nil
end

test("side chats follow the sidebar's density: compact rows as the sidebar's, regular with their second line", function()
	local shell = mount("shell_fixture.luau")
	shell:resize(1200, 800)
	shell:frames(30)
	local sidebar_compact = row_h(shell, "#shell-sidebar", "Fix the build") :: number
	shell:set_state("screens/shell/sidebar.luau::shell_sidebar_compact", false)
	shell:frames(40)
	local sidebar_regular = row_h(shell, "#shell-sidebar", "Fix the build") :: number
	expect(sidebar_regular > sidebar_compact).to_be(true)

	local app = home()
	app:set_state("sidebar.view", { compact = true, organize = "project" })
	app:frames(30)
	expect(row_h(app, "#panel-home-side-list", "Open side chat Draft the release notes")).to_be(sidebar_compact)
	app:set_state("sidebar.view", { compact = false, organize = "project" })
	app:frames(40)
	expect(row_h(app, "#panel-home-side-list", "Open side chat Draft the release notes")).to_be(sidebar_regular)
	expect(app:tree('role:button "Open side chat Draft the release notes"')).to_contain("work-laptop")
	app:set_state("sidebar.view", { compact = false, organize = "project", details = { location = false } })
	app:frames(40)
	expect(row_h(app, "#panel-home-side-list", "Open side chat Draft the release notes")).to_be(sidebar_compact)
	app:set_state("sidebar.view", { compact = true, organize = "project" })
	app:frames(40)
	expect(row_h(app, "#panel-home-side-list", "Open side chat Draft the release notes")).to_be(sidebar_compact)
end)

test("a side chat row's menu is the sidebar's, without pin or move; a top-level chat's keeps them", function()
	local app = home()
	app:set_state("test_menu_of", "side-a")
	app:command("session_menu")
	local side = tostring(app:state("test_menu_labels"))
	for _, item in { "Rename", "Copy", "Archive", "Delete…" } do
		expect(side).to_contain(item)
	end
	expect(side).never.to_contain("Pin")
	expect(side).never.to_contain("Move to")
	app:set_state("test_menu_of", "chat-1")
	app:command("session_menu")
	local top = tostring(app:state("test_menu_labels"))
	expect(top).to_contain("Pin")
	expect(top).to_contain("Move to")
end)

test("a subagent row's menu only opens it", function()
	local app = home()
	app:command("subagent_menu")
	app:frames(20)
	expect(tostring(app:state("test_menu_labels"))).to_be("Open")
	expect(eventually(app, function(): boolean
		return home_kinds(app) == "subagent"
	end)).to_be(true)
end)

local function ports(app: any, n: number, extra: { [string]: any }?)
	local services = {}
	for i = 1, n do
		local name = if i == 1 then "web" else `port-{i}`
		table.insert(services, { id = `svc-{i}`, name = name, port = 2999 + i, url = `http://{name}.proj.localhost:7400`, project = "comet-native", device = "work-laptop", cwd = "/proj", remote = false, started = 1 })
	end
	local p: { [string]: any } = { chat = "chat-1", ready = true, services = services }
	for k, v in extra or {} do
		p[k] = v
	end
	app:set_state("previews", p)
	app:frames(20)
end

test("Ports show only while the session has some; a port opens in a browser tab of the panel", function()
	local app = home()
	expect(app:has("#panel-home-ports")).to_be(false)
	ports(app, 2)
	expect(app:has('#panel-home-ports-head >> "Ports"')).to_be(true)
	expect(app:has('role:button "Open web preview"')).to_be(true)
	expect(app:has('role:button "Open web preview" >> ":3000"')).to_be(true)
	app:set_state("previews", { chat = "chat-9", ready = true, services = { { id = "x", name = "other", port = 1, url = "http://x.localhost:7400" } } })
	app:frames(10)
	expect(app:has("#panel-home-ports")).to_be(false)
	ports(app, 2)
	app:click('role:button "Open web preview"')
	expect(eventually(app, function(): boolean
		local t = tabs_of(app)
		return #t == 1 and t[1].kind == "browser" and t[1].url == "http://web.proj.localhost:7400"
	end)).to_be(true)
end)

test("Ports fold, and show their first five then Show N more", function()
	local app = home()
	ports(app, 8)
	expect(app:has('role:button "Open port-5 preview"')).to_be(true)
	expect(app:has('role:button "Open port-6 preview"')).to_be(false)
	app:scroll("#panel-empty", 1200)
	app:frames(5)
	expect(app:has('#panel-home-port-list-pager >> "Show 3 more"')).to_be(true)
	app:click("#panel-home-port-list-pager")
	app:frames(30)
	expect(app:has('role:button "Open port-8 preview"')).to_be(true)
	app:click("#panel-home-ports-head")
	app:frames(30)
	expect(app:has('role:button "Open web preview"')).to_be(false)
	expect(((app:state("panel_home_folds") :: any) or {})["chat-1/ports"]).to_be(true)
end)

test("a port's menu opens it, opens it in the default browser, or copies its address", function()
	local app = home()
	app:command("port_menu")
	expect(tostring(app:state("test_menu_labels"))).to_be("Open,Open in Default Browser,Copy URL")
	app:set_state("test_menu_pick", "Open in Default Browser")
	app:command("port_menu_pick")
	expect(calls(app)).to_contain("external:http://web.proj.localhost:7400")
	app:set_state("test_menu_pick", "Open")
	app:command("port_menu_pick")
	expect(calls(app)).to_contain("port_open")
end)

local function serving(app: any, services: { any })
	app:set_state("previews", { chat = "chat-1", ready = true, services = services })
end

local function test_server(id: string, port: number): any
	return {
		id = id,
		name = "HTTP server",
		port = port,
		url = `http://{id}.proj.localhost:7400`,
		process = "python3 -m http.server",
		command = `python3 -m http.server {port}`,
	}
end

local function seconds(app: any, s: number)
	app:frames(math.ceil(s * 60))
end

test("a port open under five seconds never shows; one open longer shows, then stays a while once closed", function()
	local app = home()
	serving(app, {})
	seconds(app, 0.5)
	serving(app, { test_server("blip", 41001) })
	seconds(app, 1)
	expect(app:has("#panel-home-ports")).to_be(false)
	serving(app, {})
	seconds(app, 6)
	expect(app:has("#panel-home-ports")).to_be(false)
	serving(app, { test_server("dev", 8000) })
	seconds(app, 4)
	expect(app:has("#panel-home-ports")).to_be(false)
	seconds(app, 1.5)
	expect(app:has('role:button "Open python3 -m http.server preview"')).to_be(true)
	serving(app, {})
	seconds(app, 8)
	expect(app:has('role:button "Open python3 -m http.server preview"')).to_be(true)
	serving(app, { test_server("dev", 8000) })
	seconds(app, 0.5)
	serving(app, {})
	seconds(app, 9)
	expect(app:has('role:button "Open python3 -m http.server preview"')).to_be(true)
	seconds(app, 1.5)
	expect(app:has("#panel-home-ports")).to_be(false)
end)

test("a port's row names the process serving it, its command line in its tooltip", function()
	local app = home()
	local sv = test_server("dev", 8000)
	sv.started = 1
	serving(app, { sv })
	app:frames(20)
	expect(app:has('role:button "Open python3 -m http.server preview" >> ":8000"')).to_be(true)
	expect(app:has('"HTTP server"')).to_be(false)
	app:hover('role:button "Open python3 -m http.server preview"')
	expect(app:wait('"python3 -m http.server 8000"', { timeout_ms = 5000 })).to_be(true)
	serving(app, { { id = "web", name = "Vite", port = 5173, url = "http://web.proj.localhost:7400", started = 1 } })
	seconds(app, 0.5)
	seconds(app, 5.5)
	expect(app:has('role:button "Open Vite preview"')).to_be(true)
end)

test("local previews that can't open say so in one plain line, never the system's words", function()
	local app = home()
	ports(app, 1, { error = "Local previews could not start: Address already in use (os error 48)" })
	expect(app:has('#panel-home-ports-trouble >> "Local previews aren\'t available right now"')).to_be(true)
	expect(app:has('~"os error"')).to_be(false)
	expect(app:has('~"Address already in use"')).to_be(false)
	ports(app, 0, { error = "Local previews could not start: Address already in use (os error 48)" })
	expect(app:has("#panel-home-ports-trouble")).to_be(false)
end)

local function y_of(app: any, target: string): number?
	if not app:has(target) then
		return nil
	end
	for line in app:tree(target):gmatch("[^\n]+") do
		local v = line:match(" %-?%d+,(%-?%d+) %d+x%d+")
		if v then
			return tonumber(v)
		end
	end
	return nil
end

test("the wheel over a part's rows scrolls the home while the part has nothing to scroll", function()
	local app = home()
	app:resize(1000, 760)
	app:frames(20)
	ports(app, 2)
	for _, over in {
		'#panel-home-side-list >> role:button "Open side chat Draft the release notes"',
		'#panel-home-subagent-list >> role:button "Open subagent scan the repo"',
		'role:button "Open web preview"',
		"#panel-home-side-head",
	} do
		app:scroll("#panel-empty", -3000)
		app:frames(10)
		local steps = 0
		while not app:has(over) and steps < 40 do
			app:scroll("#panel-empty", 150)
			app:frames(3)
			steps += 1
		end
		app:wait('"never shown, only waited past"', { timeout_ms = 700 })
		local at = y_of(app, over) :: number
		if at > 380 then
			app:scroll("#panel-empty", at - 380)
			app:frames(10)
			app:wait('"never shown, only waited past"', { timeout_ms = 700 })
		end
		local before = y_of(app, "#panel-home-device") :: number
		app:scroll(over, 150)
		app:frames(10)
		local after = y_of(app, "#panel-home-device") :: number
		if after == before then
			app:wait('"never shown, only waited past"', { timeout_ms = 700 })
			app:scroll(over, -150)
			app:frames(10)
			after = y_of(app, "#panel-home-device") :: number
		end
		expect(`{over}: moved {after ~= before}`).to_be(`{over}: moved true`)
	end
end)

test("a part never scrolls on its own: the wheel over its rows scrolls the home, shown whole or not", function()
	local app = home()
	app:command("many")
	app:frames(30)
	for _ = 1, 20 do
		if pcall(function()
			app:click("#panel-home-side-list-pager")
		end) then
			break
		end
		app:scroll("#panel-empty", 120)
		app:frames(3)
	end
	app:frames(30)
	expect(app:has('#panel-home-side-list-pager >> "Show less"')).to_be(true)
	app:scroll("#panel-empty", -3000)
	app:frames(10)
	app:wait('"never shown, only waited past"', { timeout_ms = 700 })
	local page = y_of(app, "#panel-home-device") :: number
	local first = y_of(app, '#panel-home-side-list >> role:button "Open side chat Side chat 1"') :: number
	app:scroll('#panel-home-side-list >> role:button "Open side chat Side chat 1"', 300)
	app:frames(10)
	local moved = page - (y_of(app, "#panel-home-device") :: number)
	expect(moved > 0).to_be(true)
	expect(first - (y_of(app, '#panel-home-side-list >> role:button "Open side chat Side chat 1"') :: number)).to_be(moved)
end)

local function item_line(app: any, name: string): string?
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(` "{name}" `, 1, true) and line:find(" menuitem", 1, true) and not line:find("hidden", 1, true) then
			return line
		end
	end
	return nil
end
local function item_shows(app: any, name: string): boolean
	return item_line(app, name) ~= nil
end

local function close_menu(app: any)
	app:key("Escape")
	expect(eventually(app, function(): boolean
		return not item_shows(app, "Working first") and not item_shows(app, "Rename")
	end, 3000)).to_be(true)
end

local function top_of(app: any, label: string): number?
	for line in app:tree(`role:button "{label}"`):gmatch("[^\n]+") do
		local y = line:match(" %-?%d+,(%-?%d+) %d+x%d+")
		if y then
			return tonumber(y)
		end
	end
	return nil
end

test("a lanes part's menu: Working first puts lanes at work above the rest, kept, for side chats and subagents alike", function()
	local app = home()
	app:command("lanes_at_work")
	app:frames(20)
	local SIDE_IDLE, SIDE_WORKING = "Open side chat Draft the release notes", "Open side chat Long-running refactor"
	local SUB_DONE, SUB_RUNNING = "Open subagent read the docs", "Open subagent watch the build"
	expect((top_of(app, SIDE_IDLE) :: number) < (top_of(app, SIDE_WORKING) :: number)).to_be(true)
	expect((top_of(app, SUB_DONE) :: number) < (top_of(app, SUB_RUNNING) :: number)).to_be(true)
	app:right_click("#panel-home-side-head")
	app:frames(20)
	expect(item_shows(app, "Working first")).to_be(true)
	expect(item_shows(app, "Mark all done as read")).to_be(true)
	app:click('role:menuitem "Working first"')
	app:frames(30)
	expect(item_shows(app, "Working first")).to_be(true)
	expect(item_line(app, "Working first")).to_contain(" checked")
	expect(app:state("screens/panel/home.luau::panel_home_working_first")).to_be(true)
	close_menu(app)
	expect((top_of(app, SIDE_WORKING) :: number) < (top_of(app, SIDE_IDLE) :: number)).to_be(true)
	expect((top_of(app, "Open side chat Why does the sync test flake?") :: number) < (top_of(app, SIDE_WORKING) :: number)).to_be(true)
	expect((top_of(app, SUB_RUNNING) :: number) < (top_of(app, SUB_DONE) :: number)).to_be(true)
	expect((top_of(app, "Open subagent scan the repo") :: number) < (top_of(app, SUB_RUNNING) :: number)).to_be(true)
	app:right_click("#panel-home-subagents-head")
	app:frames(20)
	app:click('role:menuitem "Working first"')
	app:frames(30)
	close_menu(app)
	expect(app:state("screens/panel/home.luau::panel_home_working_first")).to_be(false)
	expect((top_of(app, SIDE_IDLE) :: number) < (top_of(app, SIDE_WORKING) :: number)).to_be(true)
	expect((top_of(app, SUB_DONE) :: number) < (top_of(app, SUB_RUNNING) :: number)).to_be(true)
end)

test("a lanes part's menu: Mark all done as read clears every finished lane's check at once; with none, it's disabled", function()
	local app = home()
	app:command("side_done")
	app:frames(10)
	expect(lane_row(app, "Open subagent read the docs")).to_contain("Completed")
	expect(lane_row(app, "Open side chat Draft the release notes")).to_contain("Completed")
	app:right_click("#panel-home-subagents-head")
	app:frames(20)
	expect(item_line(app, "Mark all done as read")).never.to_contain("disabled")
	app:click('role:menuitem "Mark all done as read"')
	app:frames(30)
	expect(lane_row(app, "Open subagent read the docs")).never.to_contain("Completed")
	expect(lane_row(app, "Open side chat Draft the release notes")).never.to_contain("Completed")
	local kept = (app:state("screens/panel/lanes_seen.luau::panel_lanes_seen") :: any) or {}
	expect(kept["chat-1--sub--2"] ~= nil).to_be(true)
	expect(kept["side-b"] ~= nil).to_be(true)
	expect(kept["side-a"]).to_be_nil()
	app:right_click("#panel-home-side-head")
	app:frames(20)
	expect(item_line(app, "Mark all done as read")).to_contain("disabled")
end)

test("a lanes part's title has the sidebar's \"…\" under the pointer, opening the same menu without folding it; a row keeps its own menu", function()
	local app = home()
	expect(app:has("#panel-home-side-options")).to_be(false)
	app:hover("#panel-home-side-head")
	app:frames(10)
	expect(app:has("#panel-home-side-options")).to_be(true)
	app:click("#panel-home-side-options")
	app:frames(20)
	expect(item_shows(app, "Working first")).to_be(true)
	expect(app:has('role:button "Open side chat Draft the release notes"')).to_be(true)
	close_menu(app)
	app:right_click('role:button "Open side chat Draft the release notes"')
	app:frames(20)
	expect(item_shows(app, "Rename")).to_be(true)
	expect(item_shows(app, "Working first")).to_be(false)
	close_menu(app)
	expect(app:has("#panel-home-ports-options")).to_be(false)
end)

local function newest_start(app: any): (string?, any)
	local unsent = (app:state("chat_lanes_unsent") :: any) or {}
	local starts = (app:state("chat_lanes_starts") :: any) or {}
	for id in unsent do
		if starts[id] then
			return id, starts[id]
		end
	end
	return nil, nil
end

test("a side chats' group has the sidebar's \"+\" under the pointer: a new side chat there, its project and device chosen", function()
	local app = home()
	app:command("box_project")
	app:command("side_elsewhere")
	app:frames(10)
	app:set_state("sidebar.view", { organize = "device" })
	app:frames(30)
	local PLUS = "#panel-home-side-list-new-device:box"
	expect(app:has(PLUS)).to_be(false)
	app:hover('#panel-home-side-list >> role:button "devbox"')
	app:frames(10)
	expect(app:has(PLUS)).to_be(true)
	expect(app:tree(PLUS)).to_contain('"New side chat on devbox"')
	app:click(PLUS)
	expect(app:wait(".side-chat-tab", { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	local id, at = newest_start(app)
	expect(id ~= nil).to_be(true)
	expect(((app:state("chat_lanes_unsent") :: any) or {})[id :: string]).to_be("chat-1")
	expect(at.device).to_be("box")
	expect(at.project).to_be("p2")
	expect(app:state(`chat_lane_device_{id}`)).to_be("box")
	expect(app:state(`chat_lane_project_{id}`)).to_be("p2")
	app:type(".side-chat-tab >> role:textbox", "first words")
	app:key("Enter")
	expect(eventually(app, function(): boolean
		return calls(app):find(`place:{id}:p2:box`, 1, true) ~= nil
	end)).to_be(true)
	expect(calls(app)).to_contain(`create:chat-1:{id}`)
	back_home(app)
	expect(app:has('role:button "Open side chat Try it on the devbox"')).to_be(true)

	app:set_state("sidebar.view", { organize = "project" })
	app:frames(30)
	app:hover('#panel-home-side-list >> role:button "comet-native"')
	app:frames(10)
	local IN = "#panel-home-side-list-new-project:p1"
	expect(app:tree(IN)).to_contain('"New side chat in comet-native"')
	app:set_state("chat_lanes_starts", {})
	app:click(IN)
	expect(eventually(app, function(): boolean
		return newest_start(app) ~= nil
	end)).to_be(true)
	local id2, at2 = newest_start(app)
	expect(at2.project).to_be("p1")
	expect(at2.device).to_be("d")
	app:frames(20)
	expect(app:state(`chat_lane_project_{id2}`)).to_be("p1")
end)
