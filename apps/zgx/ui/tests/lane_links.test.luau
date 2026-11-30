-- What a lane's transcript links and its tool rows name opens as its owner's
-- (screens/chat/links/lane): a side chat's links are resolved against where
-- it works. It has no panel of its own (the page can't be on a side chat), so
-- they open in the panel it is a tab of: as the panel's own paths when that
-- reads the same folder, as read-only file tabs by their whole path when it
-- reads another. A subagent's are its parent's. On ui/lanes_fixture.luau,
-- whose parent `chat-1` works in /proj and whose side chat `side-a` in
-- /proj/.zeron/worktrees/feature.

local function calls(app: any): string
	return tostring(app:state("calls") or "")
end

local function open_side(): any
	local app = mount("lanes_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:click('#session-lanes >> role:button "Open side chat Looking at the tests"')
	app:frames(30)
	app:command("lane_links")
	app:frames(30)
	return app
end

test("a side chat in another folder is resolved where it works, opened read-only in the panel it is a tab of", function()
	local app = open_side()
	app:click('.side-chat-tab >> role:link "dot"')
	app:frames(10)
	-- (As the lane's chat: its folder, which is not the panel's.)
	expect(app:state("resolve_ctx")).to_be("side-a|-|/proj/.zeron/worktrees/feature|/proj/.zeron/worktrees/feature|chat")
	expect(calls(app)).to_contain("open_host_file:chat-1:/proj/.zeron/worktrees/feature/src/a.rs:@3")
	-- (Not the parent's own `src/a.rs`, which is another file.)
	expect(calls(app)).never.to_contain("open_file:")
	-- (Nothing moved: the panel it is a tab of is the one on show.)
	expect(calls(app)).never.to_contain("open:")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a web link in a side chat opens the browser tab of the panel it is a tab of, not the chat on show's by chance", function()
	local app = open_side()
	app:click('.side-chat-tab >> role:link "docs"')
	app:frames(10)
	-- (The side chat has no panel: the one it is a tab of, chat-1's.)
	expect(calls(app)).to_contain("panel_for:chat-1:https://example.com/a.rs")
	expect(calls(app)).never.to_contain("panel_for:side-a")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a side chat's reply is resolved with the commands its own agent ran above it", function()
	local app = open_side()
	app:command("lane_cd")
	app:frames(30)
	app:click('.side-chat-tab >> role:link "moved"')
	app:frames(10)
	-- (The lane's own transcript's, not the page's.)
	expect(calls(app)).to_contain("cmds:cd lib && make")
	expect(calls(app)).to_contain("resolve:href:src/moved.rs:5")
	expect(calls(app)).to_contain("open_host_file:chat-1:/proj/.zeron/worktrees/feature/lib/src/moved.rs:@5")
	-- (A reply with no command above it: none.)
	app:click('.side-chat-tab >> role:link "dot"')
	app:frames(10)
	expect(calls(app)).to_contain("cmds:,resolve:href:./a.rs")
	expect(app:error()).to_be(nil)
end)

test("a tool row of a side chat in another folder opens its file there, as a tool's path", function()
	local app = open_side()
	app:click('.side-chat-tab >> "lexer.rs"')
	app:frames(10)
	expect(calls(app)).to_contain("resolve:tool:file:///proj/.zeron/worktrees/feature/src/lexer.rs")
	expect(calls(app)).to_contain("open_host_file:chat-1:/proj/.zeron/worktrees/feature/src/lexer.rs:")
	expect(calls(app)).never.to_contain("open_file:")
	expect(app:error()).to_be(nil)
end)

test("a tool row's file outside every folder opens in a file tab of the panel", function()
	local app = open_side()
	app:click('.side-chat-tab >> "notes.md"')
	app:frames(10)
	expect(calls(app)).to_contain("open_host_file:chat-1:/Users/me/notes.md:")
	expect(calls(app)).never.to_contain("open_file:")
	expect(app:error()).to_be(nil)
end)

test("a side chat in the parent's folder opens as the panel's own path", function()
	local app = mount("lanes_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	-- (The parent in the side chat's own worktree: one folder.)
	app:command("parent_in_worktree")
	app:frames(10)
	app:click('#session-lanes >> role:button "Open side chat Looking at the tests"')
	app:frames(30)
	app:command("lane_links")
	app:frames(30)
	app:click('.side-chat-tab >> role:link "dot"')
	app:frames(10)
	-- (Resolved as the side chat's, opened as the panel's own path.)
	expect(app:state("resolve_ctx")).to_be("side-a|-|/proj/.zeron/worktrees/feature|/proj/.zeron/worktrees/feature|chat")
	expect(calls(app)).to_contain("open_file:chat-1:src/a.rs@3")
	expect(calls(app)).never.to_contain("open_host_file")
	expect(app:state("route_session")).to_be("chat-1")
	app:click('.side-chat-tab >> "lexer.rs"')
	app:frames(10)
	expect(calls(app)).to_contain("open_file:chat-1:src/lexer.rs")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a subagent's links are its parent's, in the parent's panel", function()
	local app = mount("lanes_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:click('#session-lanes >> role:button "Open subagent scan the repo"')
	app:frames(30)
	app:command("lane_links")
	app:frames(30)
	app:click('.subagent-tab >> role:link "dot"')
	app:frames(10)
	expect(app:state("resolve_ctx")).to_be("chat-1|-|/proj|/proj|chat")
	expect(calls(app)).to_contain("open_file:chat-1:src/a.rs@3")
	app:click('.subagent-tab >> "parent lexer.rs"')
	app:frames(10)
	expect(calls(app)).to_contain("resolve:tool:file:///proj/src/lexer.rs")
	expect(calls(app)).to_contain("open_file:chat-1:src/lexer.rs")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a chat's link in a lane goes to the host as any chat's, the lane's chat not brought on show", function()
	local app = open_side()
	app:click('.side-chat-tab >> role:link "Parent"')
	app:frames(10)
	expect(calls(app)).to_contain("open_chat:zeron-chat:chat-1")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a side chat not yet sent has no folder of its own: its links are the chat on show's", function()
	local app = mount("lanes_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:click('#session-lanes >> role:button "New side chat"')
	app:frames(30)
	app:command("lane_links")
	app:frames(30)
	app:click('.side-chat-tab >> role:link "dot"')
	app:frames(10)
	expect(app:state("resolve_ctx")).to_be("chat-1|-|/proj|/proj|chat")
	expect(calls(app)).to_contain("open_file:chat-1:src/a.rs@3")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a split pane's links are its own chat's, its own panel brought on show first", function()
	local app = mount("lanes_fixture.luau")
	app:resize(1400, 900)
	app:frames(30)
	app:command("split_pane")
	app:frames(30)
	app:set_state("test_link_slot", "split-slot")
	app:command("lane_links")
	app:frames(30)
	expect(app:state("route_session")).to_be("chat-1")
	app:click('#fixture-split >> role:link "dot"')
	app:frames(10)
	expect(app:state("resolve_ctx")).to_be("chat-2|-|/zephyr|/zephyr|chat")
	expect(calls(app)).to_contain("open:chat-2")
	expect(calls(app)).to_contain("open_file:chat-2:src/a.rs@3")
	expect(calls(app)).never.to_contain("open_host_file")
	expect(app:state("route_session")).to_be("chat-2")
	-- A chat's link doesn't bring the pane on show (it opens that chat).
	app:command("go_chat_1")
	app:frames(10)
	expect(app:state("route_session")).to_be("chat-1")
	app:click('#fixture-split >> role:link "Parent"')
	app:frames(10)
	expect(calls(app)).to_contain("open_chat:zeron-chat:chat-1")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a subagent spawned in a side chat's tab belongs to that side chat, not the chat on show", function()
	local app = open_side()
	app:command("lane_spawns")
	app:frames(20)
	app:click('.side-chat-tab >> role:button "Open subagent inner scan"')
	app:frames(30)
	expect(app:has(".subagent-tab")).to_be(true)
	-- (Its tab is the second one opened.)
	app:command("lane_slot_2")
	app:command("lane_links")
	app:frames(30)
	app:click('.subagent-tab >> role:link "dot"')
	app:frames(10)
	-- Resolved as the side chat's (its folder), read-only in the panel it is in.
	expect(app:state("resolve_ctx")).to_be("side-a|-|/proj/.zeron/worktrees/feature|/proj/.zeron/worktrees/feature|chat")
	expect(calls(app)).to_contain("open_host_file:chat-1:/proj/.zeron/worktrees/feature/src/a.rs:@3")
	expect(calls(app)).never.to_contain("open_file:")
	app:click('.subagent-tab >> "lexer.rs"')
	app:frames(10)
	expect(calls(app)).to_contain("open_host_file:chat-1:/proj/.zeron/worktrees/feature/src/lexer.rs:")
	expect(app:state("route_session")).to_be("chat-1")
	expect(app:error()).to_be(nil)
end)

test("a subagent spawned in a side chat shows the pictures its tools kept, read as the side chat's", function()
	local app = open_side()
	app:command("lane_spawns")
	app:frames(20)
	app:click('.side-chat-tab >> role:button "Open subagent inner scan"')
	app:frames(30)
	app:command("lane_slot_2")
	app:command("lane_picture")
	app:frames(30)
	app:click('.subagent-tab >> role:button "Read shot.png"')
	app:frames(30)
	expect(app:has('.subagent-tab >> "Open shot.png"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a subagent of the chat on show shows its tools' pictures as it did", function()
	local app = mount("lanes_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:click('#session-lanes >> role:button "Open subagent scan the repo"')
	app:frames(30)
	app:command("lane_picture")
	app:frames(30)
	app:click('.subagent-tab >> role:button "Read shot.png"')
	app:frames(30)
	expect(app:has('.subagent-tab >> "Open shot.png"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

-- The window's one menu host: its rows drawn now (a closed menu's are `hidden`).
local function menu_rows(app: any): { string }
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
	for _, line in menu_rows(app) do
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

test("a tool row's file in a lane has the file menu, resolved once for menu, tooltip and click alike", function()
	local app = open_side()
	app:right_click('.side-chat-tab >> "lexer.rs"')
	until_(app, function(): boolean
		return #menu_rows(app) > 0
	end)
	-- (§6.3: a file of the lane's folder, which is this Mac's.)
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Copy path")).to_be(true)
	app:click('role:menuitem "Open"')
	until_(app, function(): boolean
		return #menu_rows(app) == 0
	end)
	app:frames(5)
	-- (Open in the menu is the click's: the panel the lane is a tab of.)
	expect(calls(app)).to_contain("open_host_file:chat-1:/proj/.zeron/worktrees/feature/src/lexer.rs:")
	-- (The pointer resting on it asks the tooltip, from the same answer.)
	app:hover('.side-chat-tab >> "lexer.rs"')
	app:frames(40)
	app:click('.side-chat-tab >> "lexer.rs"')
	app:frames(5)
	local _, asked = string.gsub(calls(app), "resolve:tool:file:///proj/%.zeron/worktrees/feature/src/lexer%.rs", "")
	expect(asked).to_be(1)
	expect(calls(app)).never.to_contain("resolve:href:file:///proj/.zeron/worktrees/feature/src/lexer.rs")
	expect(app:error()).to_be(nil)
end)
