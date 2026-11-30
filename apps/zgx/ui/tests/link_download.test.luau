-- Download, for a file on another device (screens/files/download): in a
-- link's menu (a file of the chat's folder and one outside it, not a
-- folder, nothing for a chat on this Mac) and in the header of the read-only
-- tab of an outside file; the file read through the host (`files.read`,
-- `files.read_host`) and written where the save dialog says, as the file held
-- it (CRLF and BOM put back); what has no text to give (a picture, a binary
-- file, one too big, one that can't be reached) says so and writes nothing.
-- Menus on ui/chat_fixture.luau (`download_turn`), the tab on
-- ui/panel_fixture.luau.

local function until_(app: any, done: () -> boolean)
	for _ = 1, 40 do
		if done() then
			return
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
end

-- The menu rows drawn now (a closed menu's are listed `hidden`).
local function rows(app: any): { string }
	local out = {}
	local text = app:tree()
	if app:has("role:menu") then
		text ..= "\n" .. app:tree("role:menu")
	end
	for line in string.gmatch(text, "[^\n]+") do
		if string.find(line, " menuitem ", 1, true) and not string.find(line, "hidden", 1, true) then
			table.insert(out, line)
		end
	end
	return out
end

local function shows(app: any, name: string): boolean
	for _, line in rows(app) do
		if string.find(line, `menuitem "{name}" `, 1, true) then
			return true
		end
	end
	return false
end

local function menu(app: any, target: string)
	app:right_click(target)
	until_(app, function()
		return #rows(app) > 0
	end)
end

local function pick(app: any, name: string)
	app:click(`role:menuitem "{name}"`)
	until_(app, function()
		return #rows(app) == 0
	end)
	app:frames(5)
end

local function shut(app: any)
	app:key("Escape")
	until_(app, function()
		return #rows(app) == 0
	end)
end

local function calls(app: any): string
	return app:state("calls") or ""
end

-- A chat on `device` ("box": another; none: this Mac) with the turn of links.
local function setup(device: string?): any
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s2")
	app:frames(30)
	app:command("set_links")
	app:command("download_turn")
	app:frames(30)
	if device then
		app:command(`session_on_{device}`)
		app:frames(10)
	end
	return app
end

-- Saves what Download writes to `name` of the app's own folder, picks the
-- entry, and gives back what was written (nil when nothing was).
local function download(app: any, link: string, name: string): string?
	app:save_to(name)
	menu(app, `role:link "{link}"`)
	pick(app, "Download…")
	for _ = 1, 40 do
		local ok, text = pcall(function(): string
			return app:read_file(name)
		end)
		if ok then
			return text
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
	return nil
end

test("a file on another device: Open, Download, Copy path; no Reveal in Finder", function()
	local app = setup("box")
	menu(app, 'role:link "text"')
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Download…")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Reveal in Finder")).to_be(false)
	shut(app)
	-- Outside the chat's folder: the same.
	menu(app, 'role:link "log"')
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Download…")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Open in default app")).to_be(false)
	shut(app)
	expect(app:error()).to_be(nil)
end)

test("a folder has no Download, on another device or not", function()
	local app = setup("box")
	menu(app, 'role:link "the folder"')
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Download…")).to_be(false)
	shut(app)
	expect(app:error()).to_be(nil)
end)

test("a file on this Mac has no Download: it is here already", function()
	local app = setup(nil)
	menu(app, 'role:link "text"')
	expect(shows(app, "Reveal in Finder")).to_be(true)
	expect(shows(app, "Download…")).to_be(false)
	shut(app)
	menu(app, 'role:link "log"')
	expect(shows(app, "Open in default app")).to_be(true)
	expect(shows(app, "Download…")).to_be(false)
	shut(app)
	expect(app:error()).to_be(nil)
end)

test("Download of a file of the folder writes its text, read through files.read", function()
	local app = setup("box")
	expect(download(app, "text", "parse.rs")).to_be("fn parse() {}\n")
	expect(calls(app)).to_contain("read:box:src/parse.rs")
	expect(calls(app)).never.to_contain("read_host:")
	expect(app:wait('"Saved parse.rs"', { timeout_ms = 3000 })).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("Download of a file outside the folder writes its text, read through files.read_host by its whole path", function()
	local app = setup("box")
	expect(download(app, "log", "build.log")).to_be("build ok\n")
	expect(calls(app)).to_contain("read_host:box:/var/log/build.log")
	expect(app:error()).to_be(nil)
end)

test("Download writes the file as it was: CRLF line endings and a BOM put back", function()
	local app = setup("box")
	expect(download(app, "crlf", "crlf.txt")).to_be("one\r\ntwo\r\n")
	expect(download(app, "bom", "bom.txt")).to_be("\239\187\191héllo\n")
	expect(app:error()).to_be(nil)
end)

test("Download of a picture, a binary file, one too big or in an encoding Zeron can't read says so and writes nothing", function()
	local app = setup("box")
	for _, case in { { "picture", "logo.png", "isn't a text file" }, { "blob", "blob.bin", "isn't a text file" }, { "big", "big.txt", "too big" }, { "latin", "latin.txt", "encoding Zeron can" } } do
		expect(download(app, case[1], case[2])).to_be(nil)
		expect(app:wait(`"Couldn't download {case[2]}"`, { timeout_ms = 3000 })).to_be(true)
		expect(app:wait(`~"{case[3]}"`, { timeout_ms = 3000 })).to_be(true)
	end
	expect(app:error()).to_be(nil)
end)

test("Download of a file on a device that can't be reached says so and writes nothing", function()
	local app = setup("box")
	app:command("read_offline")
	expect(download(app, "text", "parse.rs")).to_be(nil)
	expect(app:wait('"Couldn\'t download parse.rs"', { timeout_ms = 3000 })).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("Download with the save dialog cancelled writes nothing and says nothing", function()
	local app = setup("box")
	-- (No `save_to`: the dialog is dismissed.)
	menu(app, 'role:link "text"')
	pick(app, "Download…")
	app:frames(20)
	expect(calls(app)).to_contain("read:box:src/parse.rs")
	expect(app:has('"Saved parse.rs"')).to_be(false)
	expect(app:has('"Couldn\'t download parse.rs"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

-- The read-only tab of a file outside the folder (ui/panel_fixture.luau over
-- ui/files_stub.luau's `read_host`: /tmp/outside/…), opened as a link does.
local function open_tab(path: string, device: string?): any
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:set_state("test_open_host", path)
	app:set_state("test_open_host_device", device or "")
	app:command("test.open_host_file")
	return app
end

local function bar_has(app: any, button: string): boolean
	return app:has(`#host-file-bar >> role:button "{button}"`)
end

test("the tab of a file on another device has Download: it saves the text that shows", function()
	local app = open_tab("/tmp/outside/other.log", "mac-2")
	expect(app:wait('role:textbox "other.log"', { timeout_ms = 15000 })).to_be(true)
	expect(app:wait('#host-file-bar >> role:button "Download"', { timeout_ms = 3000 })).to_be(true)
	-- (Nothing to open or reveal there.)
	expect(bar_has(app, "Open in Default App")).to_be(false)
	expect(bar_has(app, "Reveal in Finder")).to_be(false)
	app:save_to("other.log")
	app:click('#host-file-bar >> role:button "Download"')
	local text: string? = nil
	for _ = 1, 40 do
		local ok, read = pcall(function(): string
			return app:read_file("other.log")
		end)
		if ok then
			text = read
			break
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
	expect(text).to_be("other\n")
	expect(app:error()).to_be(nil)
end)

test("the tab of a file on this Mac has no Download", function()
	local app = open_tab("/tmp/outside/other.log", nil)
	expect(app:wait('role:textbox "other.log"', { timeout_ms = 15000 })).to_be(true)
	expect(app:wait('#host-file-bar >> role:button "Open in Default App"', { timeout_ms = 15000 })).to_be(true)
	expect(bar_has(app, "Download")).to_be(false)
end)

test("the tab of a picture, a binary file, one too big or one that's gone has no Download", function()
	for _, path in { "/tmp/outside/shot.png", "/tmp/outside/blob.bin", "/tmp/outside/huge.log", "/tmp/outside/dir", "/tmp/outside/gone.txt" } do
		local app = open_tab(path, "mac-2")
		local name = string.match(path, "[^/]+$")
		expect(app:wait("#host-file-bar", { timeout_ms = 15000 })).to_be(true)
		-- (Read, and settled: its state shows before the check.)
		expect(app:wait(`~"{name}"`, { timeout_ms = 15000 })).to_be(true)
		app:frames(20)
		expect(bar_has(app, "Download")).to_be(false)
	end
end)

test("the tab of a text between 1 and 8 MiB (too big to show) has Download, and it saves all of it", function()
	local app = open_tab("/tmp/outside/mid.log", "mac-2")
	expect(app:wait('"mid.log is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	expect(app:wait('#host-file-bar >> role:button "Download"', { timeout_ms = 3000 })).to_be(true)
	app:save_to("mid.log")
	app:click('#host-file-bar >> role:button "Download"')
	local text: string? = nil
	for _ = 1, 40 do
		local ok, read = pcall(function(): string
			return app:read_file("mid.log")
		end)
		if ok then
			text = read
			break
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
	expect(text).to_be("mid line 1\nmid line 2\nmid line 3\nmid line 4\nmid line 5\n")
	expect(app:error()).to_be(nil)
end)
