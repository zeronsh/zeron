local BOX = 'role:textbox "Message"'
local ADDRESS = 'role:combobox "Address"'
local HAS_BOX = 'textbox "Message"'
local HAS_ADDRESS = 'combobox "Address"'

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

local function focused(app: any, scope: string?): string
	for line in app:tree(scope):gmatch("[^\n]+") do
		if line:find(" focused", 1, true) then
			return line
		end
	end
	return ""
end

local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	app:click('#shell-sidebar >> role:button "Fix the build"')
	app:frames(30)
	return app
end

local function away(app: any)
	app:click(`#chat-composer >> {BOX}`)
	app:key("Escape")
	app:frames(5)
	expect(focused(app)).never.to_contain("textbox")
end

local function open_panel(app: any)
	app:click('#titlebar >> role:button "Panel"')
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
end

local function open_browser(app: any)
	open_panel(app)
	app:click("#panel-open-browser")
	expect(app:wait(ADDRESS, { timeout_ms = 15000 })).to_be(true)
	app:frames(10)
end

local function hint(app: any): boolean
	return app:has('#chat-composer >> ~"to focus"')
end

test("⌘L from the transcript gives the composer the keys", function()
	local app = open()
	away(app)
	app:command("shell.focus_composer")
	app:frames(5)
	expect(focused(app)).to_contain(HAS_BOX)
end)

test("⌘L with the browser's tab holding the keyboard takes its address; with the keyboard in the chat, the composer", function()
	local app = open()
	open_browser(app)
	app:click('#panel-strip >> role:tab')
	app:frames(5)
	expect(focused(app)).to_contain('tab "')
	app:command("shell.focus_composer")
	app:frames(5)
	expect(focused(app)).to_contain(HAS_ADDRESS)
	away(app)
	app:command("shell.focus_composer")
	app:frames(5)
	expect(focused(app)).to_contain(HAS_BOX)
end)

test("⌘L with the browser's find bar left open and the keyboard in the chat goes to the composer", function()
	local app = open()
	open_browser(app)
	app:click('#panel-strip >> role:tab')
	app:frames(5)
	app:command("shell.find")
	expect(app:wait('role:textbox "Find in page"', { timeout_ms = 5000 })).to_be(true)
	away(app)
	expect(app:has('role:textbox "Find in page"')).to_be(true)
	app:command("shell.focus_composer")
	app:frames(5)
	expect(focused(app)).to_contain(HAS_BOX)
end)

test("⌘L with the panel hidden goes to the composer, never the hidden browser's address", function()
	local app = open()
	open_browser(app)
	app:click(ADDRESS)
	app:frames(5)
	expect(focused(app)).to_contain(HAS_ADDRESS)
	app:command("shell.toggle_files")
	app:frames(30)
	app:command("shell.focus_composer")
	app:frames(5)
	expect(focused(app)).to_contain(HAS_BOX)
end)

test("⌘L in a side chat gives its own composer the keys", function()
	local app = open()
	open_panel(app)
	app:click("#panel-open-side-chat")
	expect(eventually(app, function(): boolean
		return app:has(".side-chat-tab")
	end)).to_be(true)
	app:frames(20)
	app:click('#panel-strip >> role:tab')
	app:frames(5)
	expect(focused(app, ".side-chat-tab")).never.to_contain("textbox")
	app:command("shell.focus_composer")
	app:frames(5)
	expect(focused(app, ".side-chat-tab")).to_contain(HAS_BOX)
end)

test("Shortcuts lists Focus composer on ⌘L and Open Location with no key; a new key moves it, and the composer's hint with it", function()
	local app = open()
	app:command("shell.settings")
	app:frames(20)
	app:click('#settings-nav >> role:tab "Shortcuts"')
	app:frames(30)
	local page = app:tree("#settings-page")
	expect(page:find('"Change Focus composer, now ⌘L"', 1, true) ~= nil or page:find('"Change Focus composer, now Ctrl+L"', 1, true) ~= nil).to_be(true)
	expect(page).to_contain('"Change Open Location, now None"')
	app:click('#settings-page >> role:button ~"Change Focus composer"')
	app:frames(5)
	app:key("cmd+shift+l")
	app:frames(10)
	expect(((app:state("shell_keymap") :: any) or {})["shell.focus_composer"]).to_be("shift+cmd+l")
	app:key("Escape")
	app:frames(20)
	away(app)
	expect(app:has('#chat-composer >> "⇧⌘L to focus"') or app:has('#chat-composer >> "Ctrl+Shift+L to focus"')).to_be(true)
	app:set_state("shell_keymap", { ["shell.focus_composer"] = "" })
	app:frames(5)
	expect(hint(app)).to_be(false)
end)

test("the composer says ⌘L focuses it while it's empty and without the keys", function()
	local app = open()
	away(app)
	expect(hint(app)).to_be(true)
	app:click(`#chat-composer >> {BOX}`)
	app:frames(5)
	expect(hint(app)).to_be(false)
	app:key("Escape")
	app:frames(5)
	expect(hint(app)).to_be(true)
	app:type(`#chat-composer >> {BOX}`, "hello")
	app:key("Escape")
	app:frames(5)
	expect(focused(app)).never.to_contain("textbox")
	expect(hint(app)).to_be(false)
end)
