-- What a link says of itself (plan §6.3, §7.1–7.2, §7.4): its context menu
-- by what it resolved to, a chat's chip with the title the chat has now
-- (and dim when it isn't listed), a link's tooltip text, and what a copy of
-- selected text puts on the clipboard. On ui/chat_fixture.luau's `links_turn`
-- (the host's answers stubbed there: `RESOLVED`), in a chat whose folder is
-- /work/atlas.

local function setup(): any
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:command("links_turn")
	app:frames(30)
	return app
end

local function calls(app: any): string
	return app:state("calls") :: string
end

-- ── Menus ─────────────────────────────────────────────────────────────
-- (A closed menu's rows are listed `hidden`: what shows is what isn't.)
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

local function until_(app: any, done: () -> boolean)
	for _ = 1, 40 do
		if done() then
			return
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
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

local function link(label: string): string
	return `#transcript >> role:link "{label}"`
end

test("a file in the folder: Open, Reveal in Finder, Copy path, Copy relative path; no Download", function()
	local app = setup()
	menu(app, link("dot"))
	for _, name in { "Open", "Reveal in Finder", "Copy path", "Copy relative path" } do
		expect(shows(app, name)).to_be(true)
	end
	-- (Not there yet: Download is another device's, "Open in" needs a list of editors.)
	expect(shows(app, "Download")).to_be(false)
	expect(shows(app, "Open in")).to_be(false)
	pick(app, "Copy path")
	expect(app:clipboard()).to_be("/work/atlas/src/a.rs")
	menu(app, link("dot"))
	pick(app, "Copy relative path")
	expect(app:clipboard()).to_be("src/a.rs")
	-- A choice does what the click does.
	menu(app, link("dot"))
	pick(app, "Open")
	expect(calls(app)).to_contain("open_file:s2:src/a.rs")
	menu(app, link("dot"))
	pick(app, "Reveal in Finder")
	expect(calls(app)).to_contain("reveal:s2:/work/atlas:src/a.rs")
	expect(app:error()).to_be(nil)
end)

test("a link focused from the keys opens its menu with Shift+F10", function()
	local app = setup()
	-- Tab on to the first link of the reply.
	local focused = false
	for _ = 1, 40 do
		app:key("Tab")
		for line in string.gmatch(app:tree(), "[^\n]+") do
			if string.find(line, ' link "dot" ', 1, true) and string.find(line, "focused", 1, true) then
				focused = true
			end
		end
		if focused then
			break
		end
	end
	expect(focused).to_be(true)
	app:key("shift+F10")
	until_(app, function()
		return #rows(app) > 0
	end)
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Copy relative path")).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a file of a chat on another device: Open and Copy path, no Finder", function()
	local app = setup()
	app:command("session_on_box")
	app:frames(10)
	menu(app, link("dot"))
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Reveal in Finder")).to_be(false)
	expect(shows(app, "Copy relative path")).to_be(false)
	expect(shows(app, "Download")).to_be(false)
	shut(app)
	-- One outside the folder, there: read in the panel, no default app.
	menu(app, link("home"))
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Open in default app")).to_be(false)
	expect(shows(app, "Reveal in Finder")).to_be(false)
	expect(shows(app, "Copy path")).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a file outside the folder: Open, Open in default app, Reveal in Finder, Copy path", function()
	local app = setup()
	menu(app, link("home"))
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Open in default app")).to_be(true)
	expect(shows(app, "Reveal in Finder")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Copy relative path")).to_be(false)
	pick(app, "Open in default app")
	expect(calls(app)).to_contain("open_external:s2:/Users/me/notes.md:whole")
	menu(app, link("home"))
	pick(app, "Open")
	expect(calls(app)).to_contain("open_host_file:s2:/Users/me/notes.md:")
	expect(app:error()).to_be(nil)
end)

test("without the read-only tab a file outside the folder isn't offered Open", function()
	local app = setup()
	app:command("no_host_panel")
	menu(app, link("home"))
	expect(shows(app, "Open")).to_be(false)
	expect(shows(app, "Open in default app")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a folder: Reveal in files where the panel can, Reveal in Finder, Copy path", function()
	local app = setup()
	menu(app, link("dir"))
	expect(shows(app, "Reveal in files")).to_be(false)
	expect(shows(app, "Reveal in Finder")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Copy relative path")).to_be(false)
	expect(shows(app, "Download")).to_be(false)
	pick(app, "Copy path")
	expect(app:clipboard()).to_be("/work/atlas/src")
	app:command("panel_reveals_dirs")
	menu(app, link("dir"))
	expect(shows(app, "Reveal in files")).to_be(true)
	pick(app, "Reveal in files")
	expect(calls(app)).to_contain("reveal_dir:s2:src")
	menu(app, link("dir"))
	pick(app, "Reveal in Finder")
	expect(calls(app)).to_contain("reveal:s2:/work/atlas:src")
	expect(app:error()).to_be(nil)
end)

test("a file that isn't found: its words to copy, nothing to open", function()
	local app = setup()
	menu(app, link("gone"))
	expect(shows(app, "Copy as written")).to_be(true)
	expect(shows(app, "Open")).to_be(false)
	expect(shows(app, "Find in files")).to_be(false)
	pick(app, "Copy as written")
	expect(app:clipboard()).to_be("src/nope.rs")
	expect(app:error()).to_be(nil)
end)

test("a name two files share: each opens, and the words copy", function()
	local app = setup()
	menu(app, link("amb"))
	expect(shows(app, "ui/screens/chat/lane_tab.luau")).to_be(true)
	expect(shows(app, "ui/templates/lane_tab.luau")).to_be(true)
	expect(shows(app, "Copy as written")).to_be(true)
	pick(app, "ui/templates/lane_tab.luau")
	expect(calls(app)).to_contain("open_file:s2:ui/templates/lane_tab.luau")
	menu(app, link("amb"))
	pick(app, "Copy as written")
	expect(app:clipboard()).to_be("lane_tab.luau")
	expect(app:error()).to_be(nil)
end)

test("a chat: Open, Copy link; a chat not listed has no menu of its own", function()
	local app = setup()
	menu(app, link("Long chat"))
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Copy link")).to_be(true)
	expect(shows(app, "Copy path")).to_be(false)
	shut(app)
	menu(app, link("ghost"))
	expect(shows(app, "Copy link")).to_be(false)
	expect(shows(app, "Open")).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("a menu asked before the host answers says so, then has its entries", function()
	local app = setup()
	app:set_state("links_hold", true)
	app:right_click(link("dot"))
	until_(app, function()
		return shows(app, "Looking…")
	end)
	expect(shows(app, "Looking…")).to_be(true)
	expect(shows(app, "Copy path")).to_be(false)
	app:command("links_release")
	until_(app, function()
		return shows(app, "Copy path")
	end)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Looking…")).to_be(false)
	expect(shows(app, "Open")).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("an answer coming after the menu was closed opens nothing", function()
	local app = setup()
	app:set_state("links_hold", true)
	app:right_click(link("dot"))
	until_(app, function()
		return shows(app, "Looking…")
	end)
	expect(shows(app, "Looking…")).to_be(true)
	shut(app)
	app:command("links_release")
	app:frames(20)
	expect(#rows(app)).to_be(0)
	expect(app:error()).to_be(nil)
end)

test("a device that can't be reached still has the words to copy", function()
	local app = setup()
	app:set_state("links_offline", true)
	menu(app, link("dot"))
	expect(shows(app, "Copy as written")).to_be(true)
	expect(shows(app, "Open")).to_be(false)
	pick(app, "Copy as written")
	expect(app:clipboard()).to_be("./a.rs")
	expect(app:error()).to_be(nil)
end)

-- ── Chat chips ────────────────────────────────────────────────────────
test("a chat's chip says the title it has now, and follows its renaming", function()
	local app = setup()
	-- (`enc` wrote its own words; the chip says the chat's.)
	expect(app:has(link("Long chat"))).to_be(true)
	expect(app:has(link("enc"))).to_be(false)
	app:command("rename_s1")
	app:frames(10)
	expect(app:has(link("Renamed chat"))).to_be(true)
	expect(app:has(link("Long chat"))).to_be(false)
	-- Still opens that chat.
	app:click(link("Renamed chat"))
	app:frames(10)
	expect(app:state("route_session")).to_be("s1")
	expect(app:error()).to_be(nil)
end)

test("a chat that isn't listed keeps the words its link wrote, as a chip of its own", function()
	local app = setup()
	-- (`ghost` was never a chat; `other` is one of another workspace.)
	expect(app:has(link("ghost"))).to_be(true)
	app:command("drop_s1")
	app:frames(10)
	-- The chat gone from the list: its chip says what the link wrote of it
	-- (`enc`), not a title it no longer has.
	expect(app:has(link("Long chat"))).to_be(false)
	expect(app:has(link("enc"))).to_be(true)
	expect(app:error()).to_be(nil)
end)

-- ── Tooltips ──────────────────────────────────────────────────────────
local function tip(app: any, target: string, source: string?): string
	app:set_state("tip_text", "")
	app:set_state("test_tip_target", target)
	app:set_state("test_tip_source", source or "link")
	app:command("ask_tip")
	app:frames(3)
	return app:state("tip_text") :: string
end

test("a link's tooltip is the path it resolved to, and how it was found when that isn't how it was written", function()
	local app = setup()
	expect(tip(app, "./a.rs")).to_be("src/a.rs")
	expect(tip(app, "/work/atlas/src/main.rs:40:5-9")).to_be("src/main.rs:40")
	expect(tip(app, "b.rs")).to_be("crates/b/src/b.rs\nFound by its name")
	expect(tip(app, "src/chat.rs:3")).to_be("apps/zgx/src/chat.rs:3\nIn apps/zgx, the folder the agent moved to")
	expect(tip(app, "apps/zgx/src/x.rs")).to_be("src/x.rs\nWithout the folder it repeated")
	expect(tip(app, "src/")).to_be("src/")
	expect(app:error()).to_be(nil)
end)

test("a file outside the folder: its whole path and that it is outside; the rest by what they are", function()
	local app = setup()
	expect(tip(app, "../b/c.rs:7")).to_be("/work/b/c.rs:7\nOutside this chat's folder · opens in its default app")
	expect(tip(app, "~/notes.md")).to_be("/Users/me/notes.md\nOutside this chat's folder · opens in its default app")
	expect(tip(app, "src/nope.rs")).to_be("Not found in atlas")
	expect(tip(app, "lane_tab.luau")).to_be("2 files match · click to choose")
	-- (Not a link: nothing to say.)
	expect(tip(app, "#section")).to_be("-")
	-- A tool row's path asks the same, as the exact path.
	expect(tip(app, "file:///work/atlas/src/lexer.rs", "tool")).to_be("src/lexer.rs")
	expect(app:error()).to_be(nil)
end)

test("on another device a file outside the folder says no default app", function()
	local app = setup()
	app:command("session_on_box")
	app:frames(10)
	expect(tip(app, "~/notes.md")).to_be("/Users/me/notes.md\nOutside this chat's folder")
	expect(app:error()).to_be(nil)
end)

test("a chat's tooltip is its title now; one not listed says it isn't here", function()
	local app = setup()
	expect(tip(app, "zeron-chat:s1")).to_be("Long chat")
	expect(tip(app, "zeron://open/chat/s1?workspace=w1")).to_be("Long chat")
	app:command("rename_s1")
	app:frames(5)
	expect(tip(app, "zeron-chat:s1")).to_be("Renamed chat")
	expect(tip(app, "zeron-chat:ghost")).to_contain("isn't here any more")
	-- (A chat's tooltip asks no host: the list says.)
	expect(calls(app)).never.to_contain("resolve:zeron-chat:s1")
	expect(app:error()).to_be(nil)
end)

test("a tooltip is looked up once however often it is asked", function()
	local app = setup()
	tip(app, "./a.rs")
	tip(app, "./a.rs")
	app:click(link("dot"))
	app:frames(5)
	local _, looked = string.gsub(calls(app), "resolve:%./a%.rs", "")
	expect(looked).to_be(1)
	expect(app:error()).to_be(nil)
end)

test("a device that can't be reached gives its tooltip no text, with the reason", function()
	local app = setup()
	app:set_state("links_offline", true)
	expect(tip(app, "./a.rs")).to_be("error:offline")
	expect(app:error()).to_be(nil)
end)

-- ── Copy ──────────────────────────────────────────────────────────────
test("selected text with links copies the words the agent wrote, not what they resolve to", function()
	local app = setup()
	app:click(link("dot"))
	app:frames(5)
	expect(app:command("select-all")).to_be_truthy()
	expect(app:command("copy")).to_be_truthy()
	local text = app:clipboard() :: string
	-- The links' own words…
	for _, written in { "dot", "up", "home", "box", "main", "gone", "dir", "amb" } do
		expect(text).to_contain(written)
	end
	-- …and none of the paths they came to. (A chat's chip is the exception:
	-- it says the chat's title now, and that is what is copied.)
	for _, resolved in { "src/a.rs", "/work/b/c.rs", "/Users/me/notes.md", "crates/b/src", "ui/screens/chat/lane_tab.luau" } do
		expect(text).never.to_contain(resolved)
	end
	expect(text).to_contain("Long chat")
	expect(app:error()).to_be(nil)
end)

-- ── The tool row's menu ───────────────────────────────────────────────
test("a tool row's path has the file menu: Reveal in Finder, Copy relative path", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:command("nav_turn")
	app:frames(30)
	menu(app, '#transcript >> "lexer.rs"')
	for _, name in { "Open", "Reveal in Finder", "Copy path", "Copy relative path" } do
		expect(shows(app, name)).to_be(true)
	end
	pick(app, "Copy relative path")
	expect(app:clipboard()).to_be("src/lexer.rs")
	expect(app:error()).to_be(nil)
end)

test("a tool row's menu resolves its path as a tool's, once, with the same cache as its click", function()
	local app = setup()
	app:set_state("test_tip_target", "file:///work/atlas/src/lexer.rs")
	app:command("ask_path_menu")
	app:frames(3)
	expect(app:state("path_menu_text")).to_be("Open|Reveal in Finder|Copy path|Copy relative path")
	app:command("ask_path_menu")
	app:frames(3)
	local _, looked = string.gsub(calls(app), "resolve:file:///work/atlas/src/lexer%.rs", "")
	expect(looked).to_be(1)
	-- (The same path asked as a tool's tooltip: from the cache.)
	expect(tip(app, "file:///work/atlas/src/lexer.rs", "tool")).to_be("src/lexer.rs")
	local _, again = string.gsub(calls(app), "resolve:file:///work/atlas/src/lexer%.rs", "")
	expect(again).to_be(1)
	expect(app:error()).to_be(nil)
end)

test("an answer that comes the moment the menu is asked for still replaces its 'Looking…'", function()
	local app = setup()
	app:set_state("links_hold", true)
	app:right_click(link("dot"))
	-- (Before the menu has had a frame to open.)
	app:command("links_release")
	until_(app, function()
		return shows(app, "Copy path")
	end)
	expect(shows(app, "Copy path")).to_be(true)
	expect(shows(app, "Looking…")).to_be(false)
	expect(app:error()).to_be(nil)
end)
