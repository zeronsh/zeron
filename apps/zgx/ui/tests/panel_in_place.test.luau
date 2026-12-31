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

local function open_panel(): any
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:error()).to_be_nil()
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	return app
end

local function tab_titles(app: any): string
	if not app:has("#panel-strip") then
		return ""
	end
	local out: { string } = {}
	for name in app:tree("#panel-strip"):gmatch('tab "([^"]+)"') do
		table.insert(out, name)
	end
	return table.concat(out, ",")
end

local function open_files(app: any)
	app:click("#panel-open-files")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
end

local function type_into(app: any, name: string, text: string)
	app:wait('"never shown, only waited past"', { timeout_ms = 300 })
	app:scroll('"10"', 1200)
	app:frames(20)
	app:type(`role:textbox "{name}"`, text)
	app:frames(5)
end

local function pick(app: any, name: string)
	app:click(`role:treeitem "{name}"`)
	expect(app:wait(`role:textbox "{name}"`, { timeout_ms = 15000 })).to_be(true)
end

test("the empty page opens each kind of tab, and + goes back to it", function()
	local app = open_panel()
	expect(tab_titles(app)).to_be("")
	expect(app:has('role:button "New Tab"')).to_be(false)
	open_files(app)
	expect(tab_titles(app)).to_be("Files")
	app:click('role:button "New Tab"')
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-open-terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Files,Terminal 1"
	end)).to_be(true)
end)

test("the empty page's titled rows each show their key, and the key opens it", function()
	local app = open_panel()
	expect(app:has('#panel-empty >> "Open"')).to_be(true)
	for _, k in { "B", "F", "T" } do
		expect(app:has(`#panel-empty >> "{k}"`)).to_be(true)
	end
	for _ = 1, 12 do
		if app:tree("#panel-empty"):find("focused", 1, true) then
			break
		end
		app:key("Tab")
		app:frames(2)
	end
	app:key("t")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1"
	end)).to_be(true)
end)

test("a clean file is replaced; a dirty one keeps its tab and the next opens beside it", function()
	local app = open_panel()
	open_files(app)
	pick(app, "long.txt")
	expect(tab_titles(app)).to_be("long.txt")
	pick(app, "code.luau")
	expect(tab_titles(app)).to_be("code.luau")
	type_into(app, "code.luau", "x")
	expect(app:has('#panel-strip >> "Unsaved changes"')).to_be(true)
	expect(app:has('#panel-strip >> role:img "Unsaved changes"')).to_be(true)
	app:click('role:treeitem "zeta.txt"')
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "code.luau,zeta.txt"
	end)).to_be(true)
	expect(app:wait('role:textbox "zeta.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-strip >> role:tab \"code.luau\"")
	expect(app:wait('role:textbox "code.luau"', { timeout_ms = 15000 })).to_be(true)
	expect(app:text('role:textbox "code.luau"')).to_contain("x")
end)

test("tabs keep what they show across switches, sessions and a reload", function()
	local app = open_panel()
	open_files(app)
	pick(app, "long.txt")
	app:click('role:button "New Tab"')
	open_files(app)
	pick(app, "zeta.txt")
	expect(tab_titles(app)).to_be("long.txt,zeta.txt")
	app:click('#panel-strip >> role:tab "long.txt"')
	expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_panel_session", { id = "chat-2", cwd = "/proj" })
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_panel_session", { id = "chat-1", cwd = "/proj" })
	expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("long.txt,zeta.txt")
	app:set_state("test_panel_generation", 2)
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "long.txt,zeta.txt" and app:has('role:textbox "long.txt"')
	end)).to_be(true)
	app:click('#panel-strip >> role:tab "zeta.txt"')
	expect(app:wait('role:textbox "zeta.txt"', { timeout_ms = 15000 })).to_be(true)
end)

test("a terminal tab survives a switch to another tab and back", function()
	local app = open_panel()
	app:click("#panel-open-terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1"
	end)).to_be(true)
	app:click('role:button "New Tab"')
	open_files(app)
	app:click('#panel-strip >> role:tab "Terminal 1"')
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1,Files" and not app:has("#panel-empty")
	end)).to_be(true)
end)

test("closing a tab with unsaved changes asks first; ⌘W closes the active one", function()
	local app = open_panel()
	open_files(app)
	pick(app, "code.luau")
	type_into(app, "code.luau", "x")
	app:hover('#panel-strip >> role:tab "code.luau"')
	app:hover('#panel-strip >> role:tab "code.luau"')
	app:click('#panel-strip >> role:button "Close Tab"')
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	app:wait('"never shown, only waited past"', { timeout_ms = 400 })
	app:click('role:dialog >> role:button "Close"')
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "" and app:has("#panel-empty")
	end)).to_be(true)
	app:wait('"Close this tab?"', { gone = true, timeout_ms = 15000 })
	app:wait('"never shown, only waited past"', { timeout_ms = 300 })
	open_files(app)
	app:click("#panel-strip >> role:tab")
	app:key("cmd+w")
	expect(eventually(app, function(): boolean
		return app:has("#panel-empty")
	end)).to_be(true)
end)


local function layout_of(app: any): string
	local out: { string } = {}
	local skip_deeper: number? = nil
	local parts: { string } = { app:tree("#panel-strip"), app:tree("role:tree") }
	if app:has("#file-viewer") then
		local header = {}
		for line in app:tree("#file-viewer"):gmatch("[^\n]+") do
			if line:find("#code-editor", 1, true) or line:find(" scroll ", 1, true) then
				break
			end
			table.insert(header, line)
		end
		table.insert(parts, table.concat(header, "\n"))
	end
	for line in table.concat(parts, "\n"):gmatch("[^\n]+") do
		local indent = #(line:match("^%s*") or "")
		if skip_deeper and indent > skip_deeper then
			continue
		end
		skip_deeper = nil
		if line:find("more (narrow with", 1, true) then
			continue
		end
		if line:find('"Tooltip"', 1, true) then
			skip_deeper = indent
			continue
		end
		if line:match("^%s*@%d+ img ") then
			continue
		end
		local plain = line:gsub("@%d+ ", ""):gsub(" focused", "")
		if plain:find("#code-editor textbox", 1, true) then
			plain = plain:gsub(' ="[^"]*"', ""):gsub("(%-?%d+,%-?%d+ %d+)x%d+", "%1")
			skip_deeper = indent
		end
		local y, h = plain:match(" %-?%d+,(%-?%d+) %d+x(%d+)")
		local top, tall = tonumber(y), tonumber(h)
		if not top or (top + (tall or 0) > 0 and top < 640) then
			table.insert(out, plain)
		end
	end
	return table.concat(out, "\n")
end

local function first_difference(a: string, b: string): string
	local la, lb = {}, {}
	for l in a:gmatch("[^\n]+") do
		table.insert(la, l)
	end
	for l in b:gmatch("[^\n]+") do
		table.insert(lb, l)
	end
	for i = 1, math.max(#la, #lb) do
		if la[i] ~= lb[i] then
			return `line {i}: {la[i - 1] or ""} / {la[i] or "(none)"}  →  {lb[i - 1] or ""} / {lb[i] or "(none)"} / {lb[i + 1] or ""}`
		end
	end
	return ""
end

test("a reload keeps the panel exactly as it was: its tabs, the one showing, still", function()
	local app = open_panel()
	open_files(app)
	pick(app, "long.txt")
	app:click('role:button "New Tab"')
	app:click("#panel-open-terminal")
	app:click('#panel-strip >> role:tab "long.txt"')
	expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:wait('"never shown, only waited past"', { timeout_ms = 700 })
	local before = layout_of(app)
	app:set_state("test_panel_generation", 2)
	app:frames(1)
	for frame = 2, 15 do
		app:frames(1)
		expect(`frame {frame}: {first_difference(before, layout_of(app))}`).to_be(`frame {frame}: `)
	end
end)

local function term_calls(app: any): string
	return app:state("test_term_calls") or ""
end

test("a terminal tab opens one engine terminal and keeps it across switches and a reload", function()
	local app = open_panel()
	app:click("#panel-open-terminal")
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	expect(term_calls(app)).to_be("open:term-1,start:tab1:bridge term-1")
	app:click('role:button "New Tab"')
	open_files(app)
	app:click('#panel-strip >> role:tab "Terminal 1"')
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_panel_generation", 2)
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	expect(term_calls(app)).to_be("open:term-1,start:tab1:bridge term-1")
end)

local function last_terminal(late_claim: boolean?): any
	local app = open_panel()
	app:set_state("settings_close_panel_with_last_tab", true)
	app:set_state("shell_panel_open", { home = true })
	app:set_state("test_term_claim_ready", not late_claim)
	app:click("#panel-open-terminal")
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	expect(eventually(app, function(): boolean
		local tab = app:state("panel_sessions")["chat:chat-1"].tabs[1]
		return tab ~= nil and tab.terminal == (if late_claim then nil else "term-1")
	end)).to_be(true)
	return app
end

test("the closing panel keeps its live terminal until the panel is torn down", function()
	local app = last_terminal(true)
	app:command("test.close_active_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed") == 1
	end)).to_be(true)
	app:frames(3)
	expect(#app:state("panel_sessions")["chat:chat-1"].tabs).to_be(1)
	app:set_state("test_term_claim_ready", true)
	expect(eventually(app, function(): boolean
		local tab = app:state("panel_sessions")["chat:chat-1"].tabs[1]
		return tab ~= nil and tab.terminal == "term-1"
	end)).to_be(true)
	expect(app:has("#stub-terminal")).to_be(true)
	expect(term_calls(app)).never.to_contain("close:")
	app:set_state("test_panel_generation", 2)
	expect(eventually(app, function(): boolean
		return app:has("#panel-empty") and #app:state("panel_sessions")["chat:chat-1"].tabs == 0
	end)).to_be(true)
	expect(term_calls(app)).to_be("open:term-1,start:tab1:bridge term-1,end:tab1,close:term-1")
end)

test("a terminal status reply after a rebuild closes the terminal and leaves the new panel open", function()
	local app = last_terminal()
	app:set_state("test_defer_term_status", true)
	app:command("test.close_active_tab")
	app:set_state("test_panel_generation", 2)
	app:frames(5)
	expect(app:has("#stub-terminal")).to_be(true)
	expect(term_calls(app)).never.to_contain("close:")
	app:command("test.reply_term_status")
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	expect(#app:state("panel_sessions")["chat:chat-1"].tabs).to_be(0)
	expect(term_calls(app)).to_be("open:term-1,start:tab1:bridge term-1,end:tab1,close:term-1")
	expect(app:state("test_panel_closed")).to_be(0)
	expect(app:state("shell_panel_open").home).to_be(true)
end)

test("a late busy reply leaves the terminal open for confirmation on the rebuilt panel", function()
	local app = last_terminal()
	app:set_state("test_term_busy", true)
	app:set_state("test_defer_term_status", true)
	app:command("test.close_active_tab")
	app:set_state("test_panel_generation", 2)
	app:frames(5)
	app:command("test.reply_term_status")
	app:frames(3)
	expect(app:has("#stub-terminal")).to_be(true)
	expect(app:state("panel_sessions")["chat:chat-1"].tabs[1].terminal).to_be("term-1")
	expect(term_calls(app)).never.to_contain("close:")
	expect(app:has('"Close this tab?"')).to_be(false)
	app:set_state("test_defer_term_status", false)
	app:command("test.close_active_tab")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
end)

test("an old idle reply preserves the rebuilt panel's newer busy confirmation", function()
	local app = last_terminal()
	app:set_state("test_defer_term_status", true)
	app:command("test.close_active_tab")
	app:set_state("test_panel_generation", 2)
	app:frames(5)
	app:set_state("test_term_busy", true)
	app:set_state("test_defer_term_status", false)
	app:command("test.close_active_tab")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	app:command("test.reply_term_status")
	app:frames(3)
	expect(app:has("#stub-terminal")).to_be(true)
	expect(app:has('"Close this tab?"')).to_be(true)
	expect(app:state("panel_sessions")["chat:chat-1"].tabs[1].terminal).to_be("term-1")
	expect(term_calls(app)).never.to_contain("close:")
end)

test("confirming an older close request leaves the terminal for the newer request", function()
	local app = last_terminal()
	app:set_state("test_term_busy", true)
	app:command("test.close_active_tab")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_term_busy", false)
	app:set_state("test_defer_term_status", true)
	app:command("test.close_active_tab")
	app:wait('"never shown, only waited past"', { timeout_ms = 400 })
	app:click('role:dialog >> role:button "Close"')
	app:frames(3)
	expect(app:state("test_panel_closed")).to_be(0)
	expect(app:has("#stub-terminal")).to_be(true)
	expect(term_calls(app)).never.to_contain("close:")
	app:command("test.reply_term_status")
	expect(app:state("test_panel_closed")).to_be(1)
end)

test("a late idle reply leaves the rebuilt panel's held terminal for it to close once", function()
	local app = last_terminal()
	app:set_state("test_defer_term_status", true)
	app:command("test.close_active_tab")
	app:set_state("test_panel_generation", 2)
	app:frames(5)
	app:set_state("test_defer_term_status", false)
	app:command("test.close_active_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed") == 1
	end)).to_be(true)
	app:command("test.reply_term_status")
	app:frames(3)
	expect(app:has("#stub-terminal")).to_be(true)
	expect(term_calls(app)).never.to_contain("close:")
	app:set_state("test_panel_generation", 3)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	expect(term_calls(app)).to_be("open:term-1,start:tab1:bridge term-1,end:tab1,close:term-1")
end)

test("⌃Tab falls through while the panel holds its only tab", function()
	local app = last_terminal()
	app:click('#panel-strip >> role:tab "Terminal 1"')
	app:command("test.close_active_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed") == 1
	end)).to_be(true)
	app:key("ctrl+tab")
	expect(app:state("test_panel_stepped")).to_be("false")
	expect(#app:state("panel_sessions")["chat:chat-1"].tabs).to_be(1)
	expect(term_calls(app)).never.to_contain("close:")
end)

test("reopening a plugin tab during the slide creates a fresh tab", function()
	local app = open_panel()
	app:set_state("settings_close_panel_with_last_tab", true)
	app:command("test.open_git")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Changes"
	end)).to_be(true)
	local old = app:state("panel_sessions")["chat:chat-1"].active
	app:command("test.close_active_tab")
	expect(app:state("test_panel_closed")).to_be(1)
	app:set_state("test_git_session", "chat-2")
	app:command("test.open_git")
	app:frames(5)
	expect(#app:state("panel_sessions")["chat:chat-2"].tabs).to_be(1)
	expect(app:state("panel_sessions")["chat:chat-1"].active).to_be(old)
	expect(app:state("shell_panel_open").home).to_be_nil()
	app:set_state("test_git_session", "chat-1")
	app:command("test.open_git")
	app:frames(5)
	local s = app:state("panel_sessions")["chat:chat-1"]
	expect(#s.tabs).to_be(1)
	expect(s.tabs[1].id).never.to_be(old)
	expect(s.active).to_be(s.tabs[1].id)
	expect(tab_titles(app)).to_be("Changes")
end)

test("an idle terminal's delayed close leaves the newly shown chat's panel open", function()
	local app = last_terminal()
	app:command("test.close_and_switch_chat")
	expect(eventually(app, function(): boolean
		return string.find(term_calls(app), "close:term-1", 1, true) ~= nil
	end)).to_be(true)
	expect(#app:state("panel_sessions")["chat:chat-1"].tabs).to_be(0)
	expect(app:state("test_panel_closed")).to_be(0)
	expect(app:state("shell_panel_open").home).to_be(true)
	expect(app:has("#panel-empty")).to_be(true)
end)

test("closing a terminal with a program running asks first; an idle one closes at once", function()
	local app = open_panel()
	app:click("#panel-open-terminal")
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_term_busy", true)
	app:click('#panel-strip >> role:tab "Terminal 1"')
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-1"]
		return s ~= nil and s.tabs[1] ~= nil and s.tabs[1].terminal ~= nil
	end)).to_be(true)
	app:key("cmd+w")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	expect(term_calls(app)).never.to_contain("close:")
	app:wait('"never shown, only waited past"', { timeout_ms = 400 })
	app:click('role:dialog >> role:button "Close"')
	expect(eventually(app, function(): boolean
		return string.find(term_calls(app), "close:term-1", 1, true) ~= nil and app:has("#panel-empty")
	end)).to_be(true)
	expect(term_calls(app)).to_contain("end:tab1")
	app:wait('"Close this tab?"', { gone = true, timeout_ms = 15000 })
	app:wait('"never shown, only waited past"', { timeout_ms = 300 })
	app:set_state("test_term_busy", false)
	app:click("#panel-open-terminal")
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	app:click('#panel-strip >> role:tab "Terminal 1"')
	app:key("cmd+w")
	expect(eventually(app, function(): boolean
		return string.find(term_calls(app), "close:term-2", 1, true) ~= nil
	end)).to_be(true)
end)

local function tab_at(app: any): (number?, number?)
	for line in app:tree("#panel-strip"):gmatch("[^\n]+") do
		if line:find('tab "', 1, true) then
			local x, y = line:match(" (%-?%d+),(%-?%d+) %d+x%d+")
			return tonumber(x), tonumber(y)
		end
	end
	return nil, nil
end
local function tab_x(app: any): number?
	return (tab_at(app))
end

test("the app's ⌘W closes the panel's active tab only while the panel has the keyboard", function()
	local app = open_panel()
	open_files(app)
	pick(app, "code.luau")
	app:frames(4)
	app:command("test.close_focused_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed_focused") == "true" and app:has("#panel-empty")
	end)).to_be(true)
	open_files(app)
	app:click("#outside")
	app:frames(4)
	app:command("test.close_focused_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed_focused") == "false"
	end)).to_be(true)
	expect(tab_titles(app)).to_be("Files")
end)

test("closing the active tab ignores outside focus but leaves hidden and empty panels alone", function()
	local app = open_panel()
	open_files(app)
	app:click("#outside")
	app:set_state("test_panel_visible", false)
	app:command("test.close_active_tab")
	expect(app:state("test_panel_closed_focused")).to_be("false")
	expect(tab_titles(app)).to_be("Files")
	app:set_state("test_panel_visible", true)
	app:command("test.close_active_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed_focused") == "true" and app:has("#panel-empty")
	end)).to_be(true)
	app:command("test.close_active_tab")
	expect(app:state("test_panel_closed_focused")).to_be("false")
end)

test("closing the active tab from outside preserves the unsaved-file confirmation", function()
	local app = open_panel()
	open_files(app)
	pick(app, "code.luau")
	type_into(app, "code.luau", "x")
	app:click("#outside")
	app:command("test.close_active_tab")
	expect(app:state("test_panel_closed_focused")).to_be("true")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("code.luau")
end)

test("closing the active tab from outside preserves the busy-terminal confirmation", function()
	local app = open_panel()
	app:click("#panel-open-terminal")
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-1"]
		return s ~= nil and s.tabs[1] ~= nil and s.tabs[1].terminal ~= nil
	end)).to_be(true)
	app:set_state("test_term_busy", true)
	app:click("#outside")
	app:command("test.close_active_tab")
	expect(app:state("test_panel_closed_focused")).to_be("true")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("Terminal 1")
end)

test("closing the last tab closes the panel; one of two doesn't; a busy terminal's asks first", function()
	local app = open_panel()
	app:set_state("settings_close_panel_with_last_tab", true)
	open_files(app)
	app:click('#panel-strip >> role:button "New Tab"')
	expect(app:wait("#panel-open-terminal", { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-open-terminal")
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-1"]
		return s ~= nil and s.tabs[2] ~= nil and s.tabs[2].terminal ~= nil
	end)).to_be(true)
	app:click('#panel-strip >> role:tab "Files"')
	app:key("cmd+w")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1"
	end)).to_be(true)
	expect(app:state("test_panel_closed")).to_be(0)
	app:set_state("test_term_busy", true)
	app:click('#panel-strip >> role:tab "Terminal 1"')
	app:key("cmd+w")
	expect(app:wait('"Close this tab?"', { timeout_ms = 15000 })).to_be(true)
	expect(app:state("test_panel_closed")).to_be(0)
	app:wait('"never shown, only waited past"', { timeout_ms = 400 })
	app:click('role:dialog >> role:button "Close"')
	expect(eventually(app, function(): boolean
		return app:state("test_panel_closed") == 1
	end)).to_be(true)
	expect(app:has("#panel-empty")).to_be(true)
	expect(tab_titles(app)).to_be("")
end)

test("⌘↵ in the tree opens the file in a tab of its own; the one showing stays", function()
	local app = open_panel()
	open_files(app)
	pick(app, "code.luau")
	app:key("down")
	app:frames(5)
	app:key("cmd+enter")
	expect(eventually(app, function(): boolean
		local titles = tab_titles(app)
		return string.find(titles, ",", 1, true) ~= nil
	end)).to_be(true)
	local first, second = string.match(tab_titles(app), "^([^,]+),([^,]+)$")
	expect(first).to_be("code.luau")
	expect(second).never.to_be("code.luau")
	expect(second).never.to_be("Files")
end)

test("⌘↵ on the file showing keeps the one tab, active: a file is never open twice", function()
	local app = open_panel()
	open_files(app)
	pick(app, "code.luau")
	app:key("cmd+enter")
	app:wait('"never shown, only waited past"', { timeout_ms = 400 })
	expect(tab_titles(app)).to_be("code.luau")
	local s = app:state("panel_sessions")["chat:chat-1"]
	expect(s.active).to_be(s.tabs[1].id)
end)

local function step(app: any, n: number)
	for _ = 1, math.abs(n) do
		app:key(if n > 0 then "down" else "up")
		app:frames(2)
	end
end

local function two_tabs(app: any)
	open_files(app)
	pick(app, "zeta.txt")
	step(app, -3)
	app:key("cmd+enter")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "zeta.txt,code.luau"
	end)).to_be(true)
end

local function active_is(app: any, n: number): boolean
	local s = app:state("panel_sessions")["chat:chat-1"]
	return s ~= nil and s.tabs[n] ~= nil and s.active == s.tabs[n].id
end

test("a tree pick of a file open in another tab shows that tab; the tab picked from stays as it was", function()
	local app = open_panel()
	two_tabs(app)
	app:click('#panel-strip >> role:tab "zeta.txt"')
	expect(app:wait('role:textbox "zeta.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "code.luau"')
	expect(eventually(app, function(): boolean
		return active_is(app, 2)
	end)).to_be(true)
	expect(tab_titles(app)).to_be("zeta.txt,code.luau")
end)

test("Open in New Tab on a file open already shows its tab; no new one", function()
	local app = open_panel()
	two_tabs(app)
	expect(app:wait('role:textbox "code.luau"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "code.luau"')
	app:frames(3)
	step(app, 3)
	app:key("cmd+enter")
	expect(eventually(app, function(): boolean
		return active_is(app, 1)
	end)).to_be(true)
	expect(tab_titles(app)).to_be("zeta.txt,code.luau")
end)

test("a file open with unsaved edits is shown with its edits as they were", function()
	local app = open_panel()
	open_files(app)
	pick(app, "code.luau")
	type_into(app, "code.luau", "Q")
	app:click('role:treeitem "zeta.txt"')
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "code.luau,zeta.txt"
	end)).to_be(true)
	expect(app:wait('role:textbox "zeta.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "code.luau"')
	expect(eventually(app, function(): boolean
		return active_is(app, 1)
	end)).to_be(true)
	expect(app:wait('role:textbox "code.luau"', { timeout_ms = 15000 })).to_be(true)
	expect(app:text('role:textbox "code.luau"')).to_contain("Q")
	expect(tab_titles(app)).to_be("code.luau,zeta.txt")
end)

test("a file mentioned in a chat opens in its tab if open; per chat; never twice", function()
	local app = open_panel()
	two_tabs(app)
	app:set_state("test_open_path", "zeta.txt")
	app:command("test.open_file")
	expect(eventually(app, function(): boolean
		return active_is(app, 1)
	end)).to_be(true)
	expect(tab_titles(app)).to_be("zeta.txt,code.luau")
	app:set_state("test_panel_session", { id = "chat-2", cwd = "/proj" })
	app:frames(5)
	app:command("test.open_file")
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-2"]
		return s ~= nil and #s.tabs == 1
	end)).to_be(true)
	expect(#app:state("panel_sessions")["chat:chat-1"].tabs).to_be(2)
end)

test("the tree button and shortcut both reopen the tree in the same Files tab", function()
	for _, width in { 420, 600 } do
		local app = open_panel()
		app:resize(width, 700)
		app:set_state("files_tree", false)
		app:click("#outside")
		app:set_state("test_open_path", "long.txt")
		app:command("test.open_file")
		expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
		app:frames(30)
		local tab = app:state("panel_sessions")["chat:chat-1"].active
		app:command("panel.toggle_file_tree")
		app:frames(30)
		pick(app, "zeta.txt")
		app:frames(30)
		expect(tab_titles(app)).to_be("zeta.txt")
		expect(app:state("panel_sessions")["chat:chat-1"].active).to_be(tab)
		local toggle = '#files-pane >> role:button "Toggle File Tree"'
		if width == 600 then
			app:click(toggle)
			app:frames(30)
		end
		app:click(toggle)
		app:frames(30)
		pick(app, "long.txt")
		expect(tab_titles(app)).to_be("long.txt")
		expect(app:state("panel_sessions")["chat:chat-1"].active).to_be(tab)
		expect(app:error()).to_be_nil()
	end
end)

test("the tree shortcut leaves a hidden Files panel alone", function()
	local app = open_panel()
	open_files(app)
	pick(app, "long.txt")
	app:click("#outside")
	app:set_state("test_panel_visible", false)
	app:command("panel.toggle_file_tree")
	app:frames(30)
	expect(app:state("files_tree")).to_be(true)
	app:set_state("test_panel_visible", true)
	app:command("panel.toggle_file_tree")
	app:frames(30)
	expect(app:state("files_tree")).to_be(false)
end)

test("what plugins place by is there: the panel, its strip, the files pane, its tree, header and file", function()
	local app = open_panel()
	expect(app:has("#panel")).to_be(true)
	expect(app:has("#panel-empty")).to_be(true)
	open_files(app)
	pick(app, "code.luau")
	for _, target in { "#panel-strip", "#files-pane", "#file-tree", "#files-header", "#file-viewer" } do
		expect(`{target}: {app:has(target)}`).to_be(`{target}: true`)
	end
end)

test("⌃Tab from the shell steps the panel's tabs only while the panel has the keyboard", function()
	local app = open_panel()
	open_files(app)
	app:click('role:button "New Tab"')
	expect(app:wait("#panel-open-terminal", { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-open-terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Files,Terminal 1"
	end)).to_be(true)
	app:click('#panel-strip >> role:tab "Files"')
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "long.txt"')
	app:frames(4)
	app:command("test.step_tab")
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-1"]
		return app:state("test_panel_stepped") == "true" and s.active == s.tabs[2].id
	end)).to_be(true)
	app:frames(4)
	app:click("#outside")
	app:frames(4)
	app:command("test.step_tab")
	expect(eventually(app, function(): boolean
		return app:state("test_panel_stepped") == "false"
	end)).to_be(true)
end)

test("arrowing to a terminal keeps focus on its tab until clicked", function()
	local app = open_panel()
	open_files(app)
	local terminal = '#panel-strip >> role:tab "Terminal 1"'
	app:set_state("test_hold_stub_replies", true)
	app:command("test.show_terminal")
	app:click('#panel-strip >> role:tab "Files"')
	app:key("ArrowRight")
	expect(app:has("#stub-terminal")).to_be(false)
	app:set_state("test_hold_stub_replies", false)
	expect(app:wait("#stub-terminal", { timeout_ms = 15000 })).to_be(true)
	app:frames(10)
	expect(app:tree(terminal)).to_contain("focused")
	app:click(terminal)
	expect(eventually(app, function(): boolean
		return string.find(app:tree("#stub-terminal"), "focused", 1, true) ~= nil
	end)).to_be(true)
end)

test("a terminal opened or turned to takes the keyboard: typing reaches its shell, no click", function()
	local app = open_panel()
	local function terminal_has_keys(): boolean
		return string.find(app:tree("#stub-terminal"), "focused", 1, true) ~= nil
	end
	local function typed(key: string): boolean
		eventually(app, function(): boolean
			return app:has("#stub-terminal") and terminal_has_keys()
		end, 3000)
		app:key(key)
		return eventually(app, function(): boolean
			return string.find(term_calls(app), `key:{key}`, 1, true) ~= nil
		end, 3000)
	end
	app:click("#panel-open-terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1"
	end)).to_be(true)
	expect(typed("a")).to_be(true)
	app:click('role:button "New Tab"')
	open_files(app)
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "long.txt"')
	app:click('#panel-strip >> role:tab "Terminal 1"')
	expect(typed("b")).to_be(true)
	app:click('#panel-strip >> role:tab "long.txt"')
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "long.txt"')
	app:frames(4)
	app:command("test.step_tab")
	expect(typed("c")).to_be(true)
	app:click('#panel-strip >> role:tab "long.txt"')
	app:click("#outside")
	app:command("test.toggle_terminal")
	expect(typed("d")).to_be(true)
	app:click("#outside")
	app:frames(4)
	app:set_state("test_panel_generation", 2)
	app:wait('"never shown, only waited past"', { timeout_ms = 300 })
	expect(typed("e")).to_be(false)
end)

test("/terminal opens a new terminal each time, with the keyboard; /files shows the one files tab", function()
	local app = open_panel()
	app:command("test.show_terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1"
	end)).to_be(true)
	app:command("test.show_terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1,Terminal 2"
	end)).to_be(true)
	expect(eventually(app, function(): boolean
		return app:has("#stub-terminal") and string.find(app:tree("#stub-terminal"), "focused", 1, true) ~= nil
	end)).to_be(true)
	app:key("q")
	expect(eventually(app, function(): boolean
		return string.find(term_calls(app), "key:q", 1, true) ~= nil
	end)).to_be(true)
	app:command("test.show_files")
	app:command("test.show_files")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Terminal 1,Terminal 2,Files"
	end)).to_be(true)
	app:frames(10)
	expect(tab_titles(app)).to_be("Terminal 1,Terminal 2,Files")
end)

test("a file opened at a line shows with the caret on it, in a new tab or the one it's in; a range is selected", function()
	local app = open_panel()
	local function status(): string
		return if app:has('role:button "Go to Line"') then app:text('role:button "Go to Line"') else ""
	end
	app:set_state("test_open_path", "long.txt")
	app:set_state("test_open_at", { line = 200 })
	app:command("test.open_file")
	expect(eventually(app, function(): boolean
		return string.find(status(), "Ln 200,", 1, true) ~= nil
	end)).to_be(true)
	expect(tab_titles(app)).to_be("long.txt")
	app:set_state("test_open_at", { line = 50, column = 3 })
	app:command("test.open_file")
	expect(eventually(app, function(): boolean
		return string.find(status(), "Ln 50, Col 3", 1, true) ~= nil
	end)).to_be(true)
	expect(tab_titles(app)).to_be("long.txt")
	app:set_state("test_open_at", { line = 10, end_line = 12 })
	app:command("test.open_file")
	expect(eventually(app, function(): boolean
		return string.find(status(), "selected", 1, true) ~= nil
	end)).to_be(true)
	app:set_state("test_open_at", 7)
	app:command("test.open_file")
	expect(eventually(app, function(): boolean
		return string.find(status(), "Ln 7,", 1, true) ~= nil
	end)).to_be(true)
end)

test("Escape in a file's editor takes the keyboard to the file's tab (Tab indents there)", function()
	local app = open_panel()
	open_files(app)
	pick(app, "long.txt")
	local editor = 'role:textbox "long.txt"'
	expect(app:wait(editor, { timeout_ms = 15000 })).to_be(true)
	app:click(editor)
	expect(app:tree(editor)).to_contain("focused")
	app:key("Escape")
	expect(eventually(app, function(): boolean
		return string.find(app:tree('#panel-strip >> role:tab "long.txt"'), "focused", 1, true) ~= nil
	end)).to_be(true)
end)

test("a tab dragged over another takes its place, and stays when dropped", function()
	local app = open_panel()
	open_files(app)
	pick(app, "long.txt")
	app:click('role:button "New Tab"')
	open_files(app)
	pick(app, "zeta.txt")
	expect(tab_titles(app)).to_be("long.txt,zeta.txt")
	app:drag('#panel-strip >> role:tab "zeta.txt"', '#panel-strip >> role:tab "long.txt"')
	app:frames(20)
	expect(tab_titles(app)).to_be("zeta.txt,long.txt")
	expect(app:error()).to_be_nil()
end)

test("with its setting off, the panel stays open on its home when its last tab closes", function()
	local app = open_panel()
	app:set_state("settings_close_panel_with_last_tab", false)
	open_files(app)
	expect(tab_titles(app)).to_be("Files")
	app:click('#panel-strip >> role:tab "Files"')
	app:key("cmd+w")
	expect(eventually(app, function(): boolean
		return app:has("#panel-empty")
	end)).to_be(true)
	app:frames(30)
	expect(app:state("test_panel_closed")).to_be(0)
end)

local function bounds(app: any, target: string): (number, number, number, number)
	local line = string.match(app:tree(target), "[^\n]+") or ""
	local x, y, w, h = line:match(" (%-?%d+),(%-?%d+) (%d+)x(%d+)")
	return tonumber(x) or 0, tonumber(y) or 0, tonumber(w) or 0, tonumber(h) or 0
end

test("with more tabs than fit, + stays in view at the strip's end; with few, it follows the last tab", function()
	local app = open_panel()
	open_files(app)
	app:frames(20)
	local tx, _, tw = bounds(app, '#panel-strip >> role:tab "Files"')
	local nx = bounds(app, 'role:button "New Tab"')
	expect(nx >= tx + tw and nx < tx + tw + 24).to_be(true)
	for _ = 1, 8 do
		app:click('role:button "New Tab"')
		expect(app:wait("#panel-open-terminal", { timeout_ms = 15000 })).to_be(true)
		app:click("#panel-open-terminal")
		app:frames(10)
	end
	app:set_state("panel_strip_offset", 0)
	app:frames(30)
	local sx, _, sw = bounds(app, "#panel-strip")
	local px, _, pw = bounds(app, 'role:button "New Tab"')
	expect(px > 0 and px + pw <= sx + sw).to_be(true)
	expect(px + pw > sx + sw - 120).to_be(true)
end)

test("a plugin's tab asked for again is brought forward, not made twice; another kind is its own tab", function()
	local app = open_panel()
	app:command("test.open_git")
	expect(eventually(app, function()
		return tab_titles(app) == "Changes"
	end)).to_be(true)
	app:command("test.open_git_history")
	expect(eventually(app, function()
		return tab_titles(app) == "Changes,History"
	end)).to_be(true)
	expect(active_is(app, 2)).to_be(true)
	app:command("test.open_git")
	app:frames(10)
	expect(tab_titles(app)).to_be("Changes,History")
	expect(eventually(app, function()
		return active_is(app, 1)
	end)).to_be(true)
	app:command("test.open_git_history")
	app:frames(10)
	expect(tab_titles(app)).to_be("Changes,History")
	expect(app:error()).to_be_nil()
end)

test("a plugin tab with a key is found by it: two of one title are two tabs, the same one comes forward", function()
	local app = open_panel()
	app:command("test.open_commit_a")
	app:command("test.open_commit_b")
	expect(eventually(app, function()
		return tab_titles(app) == "Fix the build,Fix the build"
	end)).to_be(true)
	expect(active_is(app, 2)).to_be(true)
	app:command("test.open_commit_a")
	app:frames(10)
	expect(tab_titles(app)).to_be("Fix the build,Fix the build")
	expect(eventually(app, function()
		return active_is(app, 1)
	end)).to_be(true)
	expect(app:error()).to_be_nil()
end)
