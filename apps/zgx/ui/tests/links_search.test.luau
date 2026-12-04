
local function setup(): any
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:command("agent_turn")
	app:frames(30)
	return app
end

local function calls(app: any): string
	return app:state("calls") :: string
end

local function count(text: string, word: string): number
	local _, n = string.gsub(text, word, "")
	return n
end

local function link(name: string): string
	return `#transcript >> role:link "{name}"`
end

local function until_(app: any, n: number, ok: () -> boolean): boolean
	for _ = 1, n do
		if ok() then
			return true
		end
		app:frames(1)
	end
	return ok()
end

test("a path written short opens where the agent moved to, by the commands above its reply", function()
	local app = setup()
	app:click(link("now"))
	app:frames(5)
	expect(app:state("resolve_cmds")).to_be("cd apps/zgx && cargo test")
	expect(calls(app)).to_contain("open_file:s2:apps/zgx/src/chat.rs@9")
	expect(app:error()).to_be(nil)
end)

test("the same words in an earlier reply, before the agent moved, are not the later one's: not found there", function()
	local app = setup()
	app:click(link("early"))
	app:frames(5)
	expect(app:state("resolve_cmds")).to_be("")
	expect(calls(app)).never.to_contain("open_file:")
	expect(app:has('"Couldn\'t find src/chat.rs:9"')).to_be(true)
	app:click(link("now"))
	app:frames(5)
	expect(calls(app)).to_contain("open_file:s2:apps/zgx/src/chat.rs@9")
	expect(count(calls(app), "source:href:src/chat%.rs:9")).to_be(2)
	app:click(link("now"))
	app:frames(5)
	app:click(link("early"))
	app:frames(5)
	expect(count(calls(app), "source:href:src/chat%.rs:9")).to_be(2)
	expect(app:error()).to_be(nil)
end)

test("inline code is a link in the reply the agent had moved before, code in the one before it", function()
	local app = setup()
	app:frames(30)
	expect(app:count(link("src/chat.rs:9"))).to_be(1)
	app:click(link("src/chat.rs:9"))
	app:frames(5)
	expect(calls(app)).to_contain("open_file:s2:apps/zgx/src/chat.rs@9")
	expect(app:error()).to_be(nil)
end)

test("a command that isn't a shell's (a tool 'Used') or has no cd goes nowhere", function()
	local app = setup()
	app:click(link("now"))
	app:frames(5)
	expect(app:state("resolve_cmds")).never.to_contain("github.search")
	expect(app:state("resolve_cmds")).never.to_contain("ls src")
	expect(app:error()).to_be(nil)
end)

test("a long reply the host set aside still tells where the agent moved, to its own links and those below", function()
	local app = mount("chat_fixture.luau")
	app:resize(960, 700)
	app:frames(20)
	app:command("long_agent_thread")
	app:command("go_s7")
	app:frames(40)
	app:wait("#never-shown", { timeout_ms = 60 })
	app:frames(10)
	app:command("ask_agent_cmds_aside")
	expect(app:state("agent_cmds_aside")).to_be("cd apps/zgx && cargo build;cd apps/zgx && cargo build")
	app:click(link("after"))
	app:frames(5)
	expect(app:state("resolve_cmds")).to_be("cd apps/zgx && cargo build")
	expect(calls(app)).to_contain("open_file:s7:apps/zgx/src/chat.rs@9")
	expect(count(calls(app), "reply_blocks:lg1")).to_be(1)
	expect(app:error()).to_be(nil)
end)

local function item(name: string): string
	return `menuitem "{name}"`
end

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
		if string.find(line, item(name) .. " ", 1, true) then
			return true
		end
	end
	return false
end

local function menu_open(app: any): boolean
	return #rows(app) > 0
end

local function wait_menu(app: any, open: boolean)
	for _ = 1, 40 do
		if menu_open(app) == open then
			return
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
end

local function pick(app: any, name: string)
	app:click(`role:{item(name)}`)
	wait_menu(app, false)
	app:frames(5)
end

test("a click on a name two files share opens a menu of them at the link, the choice opens", function()
	local app = setup()
	app:click(link("amb"))
	wait_menu(app, true)
	expect(shows(app, "ui/screens/chat/lane_tab.luau")).to_be(true)
	expect(shows(app, "ui/templates/lane_tab.luau")).to_be(true)
	expect(shows(app, "Copy as written")).to_be(true)
	expect(calls(app)).never.to_contain("open_file:")
	pick(app, "ui/templates/lane_tab.luau")
	expect(calls(app)).to_contain("open_file:s2:ui/templates/lane_tab.luau")
	expect(app:error()).to_be(nil)
end)

test("a link followed from the keys, the pointer never over one, asks which in the window's middle", function()
	local app = setup()
	app:set_state("test_link_target", "lane_tab.luau")
	app:set_state("test_link_mod", "none")
	app:command("open_link_held")
	wait_menu(app, true)
	expect(shows(app, "ui/screens/chat/lane_tab.luau")).to_be(true)
	expect(shows(app, "ui/templates/lane_tab.luau")).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("inline code that names two files is a link that asks which, as a link does", function()
	local app = setup()
	app:frames(30)
	app:click(link("lane_tab.luau"))
	wait_menu(app, true)
	expect(shows(app, "ui/screens/chat/lane_tab.luau")).to_be(true)
	expect(shows(app, "ui/templates/lane_tab.luau")).to_be(true)
	pick(app, "ui/screens/chat/lane_tab.luau")
	expect(calls(app)).to_contain("open_file:s2:ui/screens/chat/lane_tab.luau")
	expect(app:error()).to_be(nil)
end)

test("the menu of a name in a folder, outside the folder and a file: a folder is shown, an outside one in Finder", function()
	local app = setup()
	app:command("panel_reveals_dirs")
	app:click(link("dirs"))
	wait_menu(app, true)
	expect(shows(app, "ui/util/")).to_be(true)
	expect(shows(app, "/work/other/util/")).to_be(true)
	expect(shows(app, "tools/util.rs")).to_be(true)
	pick(app, "ui/util/")
	expect(calls(app)).to_contain("reveal_dir:s2:ui/util")
	app:click(link("dirs"))
	wait_menu(app, true)
	pick(app, "/work/other/util/")
	expect(calls(app)).to_contain("reveal:s2:/work/atlas:/work/other/util")
	app:click(link("dirs"))
	wait_menu(app, true)
	pick(app, "tools/util.rs")
	expect(calls(app)).to_contain("open_file:s2:tools/util.rs")
	expect(app:error()).to_be(nil)
end)

test("the context menu of a name two files share: each of them, then Copy as written", function()
	local app = setup()
	app:right_click(link("amb"))
	wait_menu(app, true)
	expect(shows(app, "ui/screens/chat/lane_tab.luau")).to_be(true)
	expect(shows(app, "ui/templates/lane_tab.luau")).to_be(true)
	pick(app, "Copy as written")
	expect(app:clipboard()).to_be("lane_tab.luau")
	expect(app:error()).to_be(nil)
end)

test("a name nowhere says so, and offers to look in the Files pane", function()
	local app = setup()
	app:command("panel_finds_files")
	app:click(link("gone"))
	app:frames(5)
	expect(app:has('"Couldn\'t find src/nope.rs"')).to_be(true)
	expect(app:has('"Find in files"')).to_be(true)
	app:click('"Find in files"')
	app:frames(5)
	expect(calls(app)).to_contain("find_in_files:s2:nope.rs")
	expect(app:error()).to_be(nil)
end)

test("a panel that can't find in files offers none: the toast, nothing more", function()
	local app = setup()
	app:click(link("gone"))
	app:frames(5)
	expect(app:has('"Couldn\'t find src/nope.rs"')).to_be(true)
	expect(app:has('"Find in files"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("the menu of a name nowhere: Find in files, Copy as written", function()
	local app = setup()
	app:command("panel_finds_files")
	app:right_click(link("gone"))
	wait_menu(app, true)
	expect(shows(app, "Find in files")).to_be(true)
	expect(shows(app, "Copy as written")).to_be(true)
	pick(app, "Find in files")
	expect(calls(app)).to_contain("find_in_files:s2:nope.rs")
	expect(app:error()).to_be(nil)
end)

test("a name the index can't judge yet is asked again once, and opens when it can", function()
	local app = setup()
	app:set_state("index_building", true)
	app:click(link("idx"))
	app:frames(5)
	expect(app:has('~"Couldn\'t find"')).to_be(false)
	expect(calls(app)).never.to_contain("open_file:")
	expect(count(calls(app), "source:href:src/idx%.rs")).to_be(1)
	app:set_state("index_building", false)
	expect(until_(app, 120, function(): boolean
		return string.find(calls(app), "open_file:s2:src/idx.rs", 1, true) ~= nil
	end)).to_be(true)
	expect(count(calls(app), "source:href:src/idx%.rs")).to_be(2)
	expect(app:has('~"Couldn\'t find"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("a name still not judged after the second ask says the index is being built, not that it isn't there", function()
	local app = setup()
	app:set_state("index_building", true)
	app:click(link("idx"))
	app:command("panel_finds_files")
	expect(app:wait('~"Still looking through atlas"', { timeout_ms = 3000 })).to_be(true)
	expect(app:has('"Find in files"')).to_be(true)
	expect(app:has('~"Couldn\'t find"')).to_be(false)
	expect(count(calls(app), "source:href:src/idx%.rs")).to_be(2)
	expect(calls(app)).never.to_contain("open_file:")
	app:set_state("index_building", false)
	app:click(link("idx"))
	app:frames(5)
	expect(calls(app)).to_contain("open_file:s2:src/idx.rs")
	expect(count(calls(app), "source:href:src/idx%.rs")).to_be(3)
	expect(app:error()).to_be(nil)
end)

test("inline code the index can't judge yet is asked again once, and is a link when it can", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:set_state("index_building", true)
	app:command("agent_turn")
	app:frames(10)
	expect(app:count(link("src/idx.rs"))).to_be(0)
	expect(count(calls(app), "source:code:src/idx%.rs")).to_be(1)
	app:set_state("index_building", false)
	expect(until_(app, 120, function(): boolean
		return app:count(link("src/idx.rs")) == 1
	end)).to_be(true)
	expect(count(calls(app), "source:code:src/idx%.rs")).to_be(2)
	app:click(link("src/idx.rs"))
	app:frames(5)
	expect(calls(app)).to_contain("open_file:s2:src/idx.rs")
	expect(app:error()).to_be(nil)
end)

test("inline code still not judged after the second ask stays code", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:set_state("index_building", true)
	app:command("agent_turn")
	app:frames(90)
	expect(app:count(link("src/idx.rs"))).to_be(0)
	expect(count(calls(app), "source:code:src/idx%.rs")).to_be(2)
	expect(app:error()).to_be(nil)
end)

local function tip(app: any, target: string): string
	app:set_state("tip_text", "")
	app:set_state("test_tip_target", target)
	app:set_state("test_tip_source", "link")
	app:command("ask_tip")
	until_(app, 120, function(): boolean
		return app:state("tip_text") ~= ""
	end)
	return app:state("tip_text") :: string
end

test("a tooltip says how a path was found; a name nobody judged yet says it is being looked for", function()
	local app = setup()
	expect(tip(app, "b.rs")).to_be("crates/b/src/b.rs\nFound by its name")
	expect(tip(app, "src/chat.rs:3")).to_be("apps/zgx/src/chat.rs:3\nIn apps/zgx, the folder the agent moved to")
	expect(tip(app, "lane_tab.luau")).to_be("2 files match · click to choose")
	expect(tip(app, "src/nope.rs")).to_be("Not found in atlas")
	app:set_state("index_building", true)
	expect(tip(app, "src/idx.rs")).to_be("Still looking through atlas…")
	expect(app:error()).to_be(nil)
end)
