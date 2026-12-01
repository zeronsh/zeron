-- A file outside the chat's folder opens in a read-only tab of the chat's
-- panel (Panel.open_host_file, screens/panel/host_file): on this Mac and on
-- another device, with a bar saying so, Open in Default App and Reveal only
-- for a file here, the line asked for, nothing typed, one tab per file and
-- device, the tab kept across a reload (and its file read again), and a file
-- that's gone, too big, not text or out of reach said as Files says it. On the
-- panel in ui/panel_fixture.luau, over the host of ui/files_stub.luau
-- (`read_host`: /tmp/outside/…).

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

local function calls(app: any): string
	return app:state("test_files_calls") or ""
end

local function count(app: any, what: string): number
	local n = 0
	for _ in string.gmatch(calls(app), what, 1) do
		n += 1
	end
	return n
end

-- Opens `path` as a link to it does (on `device`, "" this Mac; `at`).
local function open(app: any, path: string, device: string?, at: any?)
	app:set_state("test_open_host", path)
	app:set_state("test_open_host_device", device or "")
	app:set_state("test_open_host_at", at)
	app:command("test.open_host_file")
end

local function status(app: any): string
	return if app:has('role:button "Go to Line"') then app:text('role:button "Go to Line"') else ""
end

local function tabs_of(app: any, chat: string): any
	return app:state("panel_sessions")[`chat:{chat}`].tabs
end

test("outside file: a file outside the folder opens read-only in a tab of its own, with its path and what it is", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("build.log")
	expect(app:text('role:textbox "build.log"')).to_contain("build line 1")
	-- Read by its whole path, on this Mac.
	expect(calls(app)).to_contain("read_host:here:/tmp/outside/build.log")
	-- What it is: its path, and that it isn't the chat's.
	expect(app:has("#host-file-bar")).to_be(true)
	expect(app:has('#host-file-bar >> "Outside the chat\'s folder"')).to_be(true)
	expect(app:has('#host-file-bar >> "On another device"')).to_be(false)
	expect(app:has('#file-viewer-head >> "/tmp/outside/build.log"')).to_be(true)
	-- The tab is what the panel keeps of it: its kind, whole path, device.
	local tab = tabs_of(app, "chat-1")[1]
	expect(tab.kind).to_be("file")
	expect(tab.path).to_be("/tmp/outside/build.log")
	expect(tab.device).to_be(nil)
	expect(app:error()).to_be(nil)
end)

-- Typed into a file's editor where its view's middle is (the editor holds a
-- window of the file, taller than the view: scrolled into it first).
local function type_into(app: any, name: string, text: string)
	app:wait('"never shown, only waited past"', { timeout_ms = 300 })
	app:scroll('"10"', 1200)
	app:frames(20)
	app:type(`role:textbox "{name}"`, text)
	app:frames(5)
end

test("outside file: nothing can be typed into it, as can be into a file of the folder", function()
	local app = open_panel()
	-- (The control: a file of the folder, typed into the same way, is edited.)
	app:click("#panel-open-files")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "long.txt"')
	expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
	type_into(app, "long.txt", "typed")
	expect(app:has('#panel-strip >> "Unsaved changes"')).to_be(true)
	-- The outside file: the same, and nothing changes.
	open(app, "/tmp/outside/build.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	type_into(app, "build.log", "typed")
	expect(app:text('role:textbox "build.log"')).to_contain("build line")
	expect(app:text('role:textbox "build.log"')).never.to_contain("typed")
	expect(app:has('role:button "Save"')).to_be(false)
	-- Never written back.
	expect(calls(app)).never.to_contain("write:build.log")
	expect(calls(app)).never.to_contain("write:/tmp")
end)

test("outside file: on this Mac: Open in Default App and Reveal in Finder go by the file's canonical path", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log")
	expect(app:wait('#host-file-bar >> role:button "Open in Default App"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Reveal in Finder"')).to_be(true)
	app:click('#host-file-bar >> role:button "Open in Default App"')
	expect(eventually(app, function(): boolean
		return string.find(calls(app), "open_external_abs:/private/tmp/outside/build.log", 1, true) ~= nil
	end)).to_be(true)
	app:click('#host-file-bar >> role:button "Reveal in Finder"')
	expect(eventually(app, function(): boolean
		return string.find(calls(app), "reveal_abs:/private/tmp/outside/build.log", 1, true) ~= nil
	end)).to_be(true)
end)

test("outside file: on another device: read from there, said so, and nothing to open or reveal", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log", "mac-2")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	expect(calls(app)).to_contain("read_host:mac-2:/tmp/outside/build.log")
	expect(app:has('#host-file-bar >> "Outside the chat\'s folder"')).to_be(true)
	expect(app:has('#host-file-bar >> "On another device"')).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Open in Default App"')).to_be(false)
	expect(app:has('#host-file-bar >> role:button "Reveal in Finder"')).to_be(false)
	expect(tabs_of(app, "chat-1")[1].device).to_be("mac-2")
	-- (Typed into: nothing, as here.)
	type_into(app, "build.log", "typed")
	expect(app:text('role:textbox "build.log"')).never.to_contain("typed")
end)

test("outside file: a line asked for is gone to, a range selected; asked again, the same tab goes there", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log", nil, { line = 200 })
	expect(eventually(app, function(): boolean
		return string.find(status(app), "Ln 200,", 1, true) ~= nil
	end)).to_be(true)
	expect(tab_titles(app)).to_be("build.log")
	open(app, "/tmp/outside/build.log", nil, { line = 50, column = 3 })
	expect(eventually(app, function(): boolean
		return string.find(status(app), "Ln 50, Col 3", 1, true) ~= nil
	end)).to_be(true)
	open(app, "/tmp/outside/build.log", nil, { line = 10, end_line = 12 })
	expect(eventually(app, function(): boolean
		return string.find(status(app), "selected", 1, true) ~= nil
	end)).to_be(true)
	expect(tab_titles(app)).to_be("build.log")
	expect(#tabs_of(app, "chat-1")).to_be(1)
end)

test("outside file: the same file, owner and device is one tab; another device, file or chat is its own", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	open(app, "/tmp/outside/other.log")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log,other.log"
	end)).to_be(true)
	-- build.log again: its tab comes forward, nothing new.
	open(app, "/tmp/outside/build.log")
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-1"]
		return s.active == s.tabs[1].id
	end)).to_be(true)
	expect(tab_titles(app)).to_be("build.log,other.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	-- The same path on another device is another file.
	open(app, "/tmp/outside/build.log", "mac-2")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log,other.log,build.log"
	end)).to_be(true)
	open(app, "/tmp/outside/build.log", "mac-2")
	app:frames(10)
	expect(#tabs_of(app, "chat-1")).to_be(3)
	-- Another chat's panel is its own: this chat's tab doesn't count there.
	app:set_state("test_panel_session", { id = "chat-2", cwd = "/proj" })
	app:frames(5)
	open(app, "/tmp/outside/build.log")
	expect(eventually(app, function(): boolean
		local s = app:state("panel_sessions")["chat:chat-2"]
		return s ~= nil and #s.tabs == 1
	end)).to_be(true)
	expect(#tabs_of(app, "chat-1")).to_be(3)
end)

test("outside file: the tab outlives a reload, and its file is read again as it shows", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	open(app, "/tmp/outside/notes.md", "mac-2")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log,notes.md"
	end)).to_be(true)
	local reads = count(app, "read_host:")
	-- Made again, as a reload does: the same tabs, the one showing still, its
	-- file read again.
	app:set_state("test_panel_generation", 2)
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log,notes.md" and count(app, "read_host:") > reads
	end)).to_be(true)
	expect(app:has("#host-file-bar")).to_be(true)
	app:click('#panel-strip >> role:tab "build.log"')
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	expect(tabs_of(app, "chat-1")[1].path).to_be("/tmp/outside/build.log")
	expect(tabs_of(app, "chat-1")[2].device).to_be("mac-2")
	-- A file that went meanwhile: the tab stays, and says so.
	app:command("outside_gone")
	app:set_state("test_panel_generation", 3)
	expect(app:wait('"That file isn\'t there any more."', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("build.log,notes.md")
end)

test("outside file: a file that isn't there says so, with Try again; one out of reach says why", function()
	local app = open_panel()
	open(app, "/tmp/outside/gone.txt")
	expect(app:wait('"Couldn\'t open gone.txt"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('"That file isn\'t there any more."')).to_be(true)
	expect(app:has('role:textbox "gone.txt"')).to_be(false)
	-- (Nothing to open: there's no such file.)
	expect(app:has('#host-file-bar >> role:button "Open in Default App"')).to_be(false)
	local reads = count(app, "read_host:")
	expect(app:wait('role:button "Try again"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:button "Try again"')
	expect(eventually(app, function(): boolean
		return count(app, "read_host:") > reads
	end)).to_be(true)
	-- The device can't be reached.
	open(app, "/tmp/outside/build.log", "off")
	expect(app:wait('"Zeron can\'t reach this session\'s device right now."', { timeout_ms = 15000 })).to_be(true)
	-- Zeron's own file is never shown.
	open(app, "/etc/zeron/secret")
	expect(app:wait('"That\'s one of Zeron\'s own files, so it isn\'t shown."', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Reveal in Finder"')).to_be(false)
	open(app, "//share/x.txt")
	expect(app:wait('"That\'s a network path, which Zeron doesn\'t open."', { timeout_ms = 15000 })).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("outside file: too big, not text and not a file are the Files pane's states, with Open in Default App here", function()
	local app = open_panel()
	open(app, "/tmp/outside/huge.log")
	expect(app:wait('"huge.log is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Open in Default App"')).to_be(true)
	open(app, "/tmp/outside/blob.bin")
	expect(app:wait('"blob.bin isn\'t text"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Open in Default App"')).to_be(true)
	open(app, "/tmp/outside/dir")
	expect(app:wait('"Couldn\'t open dir"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('"It isn\'t a regular file, so there\'s nothing here to read."')).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Reveal in Finder"')).to_be(true)
	-- On another device: the same words, nothing to open there.
	open(app, "/tmp/outside/huge.log", "mac-2")
	expect(app:wait('"huge.log is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	expect(eventually(app, function(): boolean
		return not app:has('#host-file-bar >> role:button "Open in Default App"')
	end)).to_be(true)
end)

test("outside file: Markdown is set for reading and a picture shows, read-only", function()
	local app = open_panel()
	open(app, "/tmp/outside/notes.md")
	expect(app:wait('"A note kept elsewhere."', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('role:textbox "notes.md"')).to_be(false)
	expect(app:has('role:button "Save"')).to_be(false)
	open(app, "/tmp/outside/shot.png")
	expect(app:wait('role:img "shot.png"', { timeout_ms = 15000 })).to_be(true)
	-- (On this Mac, from its path: the engine's bytes aren't asked for.)
	expect(calls(app)).never.to_contain("read_bytes:")
end)

test("outside file: a picture on another device shows as one, its bytes read once as the tab opens", function()
	local app = open_panel()
	open(app, "/tmp/outside/shot.png", "mac-2")
	expect(app:wait('role:img "shot.png"', { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	expect(app:has('"shot.png isn\'t text"')).to_be(false)
	-- Read from there by its whole path, as a picture, once.
	expect(count(app, "read_host:mac%-2:/tmp/outside/shot.png")).to_be(1)
	expect(count(app, "read_bytes:mac%-2:/tmp/outside/shot.png:image")).to_be(1)
	expect(calls(app)).never.to_contain(":data")
	-- Read-only, said to be on another device, nothing to open or reveal; Download is.
	expect(app:has('#host-file-bar >> "On another device"')).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Open in Default App"')).to_be(false)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("outside file: a picture over the host's 8 MiB on another device shows too, read once as bytes (to 10 MiB)", function()
	local app = open_panel()
	open(app, "/tmp/outside/nine.png", "mac-2")
	expect(app:wait('role:img "nine.png"', { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	expect(app:has('"nine.png is too big to show here"')).to_be(false)
	expect(count(app, "read_bytes:mac%-2:/tmp/outside/nine.png:image")).to_be(1)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(true)
	-- Not a picture: still too big to show, but it can be downloaded.
	open(app, "/tmp/outside/nine.bin", "mac-2")
	expect(app:wait('"nine.bin is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(true)
	-- Over 10 MiB too: as it was, nothing to save.
	open(app, "/tmp/outside/twenty.png", "mac-2")
	expect(app:wait('"twenty.png is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(false)
	-- (On this Mac nothing is asked of the engine: it opens from its path.)
	local asked = count(app, "read_bytes:")
	open(app, "/tmp/outside/nine.png")
	expect(app:wait('"nine.png is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	expect(count(app, "read_bytes:")).to_be(asked)
	expect(app:error()).to_be(nil)
end)

test("outside file: a binary file on another device that isn't a picture says it isn't text, even one named .png", function()
	local app = open_panel()
	for _, name in { "blob.bin", "fake.png" } do
		open(app, `/tmp/outside/{name}`, "mac-2")
		expect(app:wait(`"{name} isn't text"`, { timeout_ms = 15000 })).to_be(true)
		expect(count(app, `read_bytes:mac%-2:/tmp/outside/{name}:image`)).to_be(1)
		expect(app:has(`role:img "{name}"`)).to_be(false)
	end
	-- (On this Mac a binary file stays one without asking for its bytes.)
	local asked = count(app, "read_bytes:")
	open(app, "/tmp/outside/blob.bin")
	expect(app:wait('#host-file-bar >> role:button "Open in Default App"', { timeout_ms = 15000 })).to_be(true)
	expect(count(app, "read_bytes:")).to_be(asked)
end)

test("outside file: a device from before the bytes call, or one that says something odd, keeps its binary file", function()
	local app = open_panel()
	for _, name in { "old.png", "old.bin", "odd.png" } do
		open(app, `/tmp/outside/{name}`, "mac-2")
		expect(app:wait(`"{name} isn't text"`, { timeout_ms = 15000 })).to_be(true)
		expect(app:has("#panel-strip")).to_be(true)
	end
	-- (Not an error: no Try again, no words of the host's.)
	expect(app:has('role:button "Try again"')).to_be(false)
	-- The older device has no bytes to save; the other may have.
	open(app, "/tmp/outside/old.png", "mac-2")
	expect(app:wait('"old.png isn\'t text"', { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(false)
	open(app, "/tmp/outside/odd.png", "mac-2")
	expect(app:wait('"odd.png isn\'t text"', { timeout_ms = 15000 })).to_be(true)
	app:frames(20)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("outside file: bytes that can't be read say why as a read does: gone, not a file, too big, out of reach", function()
	local app = open_panel()
	open(app, "/tmp/outside/vanished.png", "mac-2")
	expect(app:wait('"That file isn\'t there any more."', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('role:button "Try again"')).to_be(true)
	open(app, "/tmp/outside/swapped.png", "mac-2")
	expect(app:wait('"It isn\'t a regular file, so there\'s nothing here to read."', { timeout_ms = 15000 })).to_be(true)
	open(app, "/tmp/outside/changing.png", "mac-2")
	expect(app:wait('"The file kept changing while it was being read. Try again."', { timeout_ms = 15000 })).to_be(true)
	open(app, "/tmp/outside/mega.bin", "mac-2")
	expect(app:wait('"mega.bin is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	expect(app:has('#host-file-bar >> role:button "Download"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("outside file: closing the tab lets it go; the panel's other tabs are as they were", function()
	local app = open_panel()
	open(app, "/tmp/outside/build.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	open(app, "/tmp/outside/other.log")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log,other.log"
	end)).to_be(true)
	app:click('#panel-strip >> role:tab "other.log"')
	app:command("test.close_active_tab")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log"
	end)).to_be(true)
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	-- Asked for again, it's a new tab (nothing of the old one kept).
	open(app, "/tmp/outside/other.log")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "build.log,other.log"
	end)).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("outside file: this Mac's own id is no other device, so the file is one tab; a path that isn't whole opens none", function()
	local app = open_panel()
	app:set_state("test_here", "mac-1")
	app:command("test.set_here")
	open(app, "/tmp/outside/build.log")
	expect(app:wait('role:textbox "build.log"', { timeout_ms = 15000 })).to_be(true)
	-- By this Mac's own id: the same file, so the same tab (and read here).
	open(app, "/tmp/outside/build.log", "mac-1")
	app:frames(10)
	expect(#tabs_of(app, "chat-1")).to_be(1)
	expect(tabs_of(app, "chat-1")[1].device).to_be(nil)
	-- Another device's id is another file.
	open(app, "/tmp/outside/build.log", "mac-2")
	expect(eventually(app, function(): boolean
		return #tabs_of(app, "chat-1") == 2
	end)).to_be(true)
	-- Opened first by its id, then by none: still one.
	open(app, "/tmp/outside/other.log", "mac-1")
	expect(eventually(app, function(): boolean
		return #tabs_of(app, "chat-1") == 3
	end)).to_be(true)
	expect(tabs_of(app, "chat-1")[3].device).to_be(nil)
	open(app, "/tmp/outside/other.log")
	app:frames(10)
	expect(#tabs_of(app, "chat-1")).to_be(3)
	-- Not a whole path: nothing opens (nothing to read by).
	open(app, "~/notes.md")
	open(app, "outside/notes.md")
	open(app, "")
	app:frames(10)
	expect(#tabs_of(app, "chat-1")).to_be(3)
end)

test("outside file: too big and no canonical path to open by: neither Open nor Reveal", function()
	local app = open_panel()
	-- (A tab as an older run kept it: `~/…`, which no link makes any more.)
	app:set_state("panel_sessions", {
		["chat:chat-1"] = { tabs = { { id = "t1", kind = "file", path = "~/huge.log" } }, active = "t1", visited = { "t1" } },
	})
	expect(app:wait('"huge.log is too big to show here"', { timeout_ms = 15000 })).to_be(true)
	app:frames(10)
	expect(app:has('#host-file-bar >> role:button "Open in Default App"')).to_be(false)
	expect(app:has('#host-file-bar >> role:button "Reveal in Finder"')).to_be(false)
end)
