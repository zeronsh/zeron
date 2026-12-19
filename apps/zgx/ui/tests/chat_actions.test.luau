local function settle(app: any)
	app:frames(30)
end

local function open(app: any, id: string)
	app:command(`go_{id}`)
	settle(app)
end

test("a message typed in a session goes to it, and shows at once", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:type("role:textbox", "Ship it")
	app:key("Enter")
	settle(app)
	expect(app:wait('~"Ship it"', { timeout_ms = 1000 })).to_be(true)
	expect(app:state("calls")).to_contain("send:s2:Ship it")
	expect(app:text("role:textbox")).to_be("")
end)

test("a new chat is made in the project, sent its first message, and opened", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_home")
	settle(app)
	app:type("role:textbox", "Start the release")
	app:key("Enter")
	settle(app)
	local calls = app:state("calls")
	expect(calls).to_contain("create:atlas:")
	expect(calls).to_contain("send:new1:Start the release")
	expect(calls).to_contain("open:new1")
	expect(calls:find("open:new1", 1, true) < calls:find("send:new1", 1, true)).to_be(true)
	expect(app:wait('~"Start the release"', { timeout_ms = 2000 })).to_be(true)
end)

test("an approval shows in the composer, allowed once", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("ask_approval")
	settle(app)
	expect(app:has('~"rm -rf build"')).to_be(true)
	expect(app:has('role:button "Always allow"')).to_be(false)
	app:click('role:button "Allow"')
	settle(app)
	expect(app:state("calls")).to_contain("approve:s1:r1:once")
	expect(app:wait('~"rm -rf build"', { gone = true, timeout_ms = 2000 })).to_be(true)
end)

local function running_with(app: any): string
	local s = app:state("chat.session") or {}
	return `{s.harness or "-"}|{s.model or "-"}`
end

local function configured(app: any, id: string): boolean
	return string.find(app:state("calls") or "", `configure:{id}:`, 1, true) ~= nil
end

test("a model picked in a session waits for a message: nothing of the session changes", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	expect(app:state("chat_model")).to_be("sonnet")
	local before = running_with(app)
	app:set_state("chat_model", "gpt")
	settle(app)
	expect(app:state("chat_model")).to_be("gpt")
	expect(configured(app, "s2")).to_be(false)
	expect(running_with(app)).to_be(before)
end)

test("a pick goes with the message, and the session takes it then", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("catalog_grows")
	settle(app)
	open(app, "s2")
	app:set_state("chat_model", "gpt")
	settle(app)
	app:type('role:textbox "Message"', "Try it with GPT")
	app:key("Enter")
	settle(app)
	expect(app:wait('~"Try it with GPT"', { timeout_ms = 1000 })).to_be(true)
	settle(app)
	local calls = app:state("calls")
	expect(calls).to_contain("send:s2:Try it with GPT")
	expect(calls).to_contain("took:s2:codex|gpt|")
	expect(running_with(app)).to_be("codex|gpt")
	expect(configured(app, "s2")).to_be(false)
	expect(app:state("chat.composer.picks").s2).to_be(nil)
end)

test("picking another provider while running sends it on the queued message and keeps the pick", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("catalog_grows")
	settle(app)
	open(app, "s2")
	local before = running_with(app)
	app:command("start_reply")
	settle(app)
	app:set_state("chat_model", "gpt")
	settle(app)
	app:type('role:textbox "Message"', "Switch on next turn")
	app:key("Enter")
	settle(app)
	local calls = app:state("calls")
	expect(calls).to_contain("send:s2:Switch on next turn")
	expect(calls).to_contain("took:s2:codex|gpt|")
	expect(running_with(app)).to_be(before)
	expect(app:state("chat_model")).to_be("gpt")
	expect(app:state("chat.composer.picks").s2.model).to_be("gpt")
end)

test("a queued message that switches provider offers Send now instead of Steer", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("queue_switch")
	settle(app)
	app:click('role:button "Open Queued"')
	settle(app)
	app:hover('role:listitem "1. Switch to GPT"')
	settle(app)
	expect(app:has('role:button "Send now"')).to_be(true)
	expect(app:has('role:button "Steer"')).to_be(false)
end)

test("an unsent pick stays with its chat; picking the session's own again leaves none", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:set_state("chat_model", "gpt")
	settle(app)
	open(app, "s1")
	expect(app:state("chat_model")).to_be("opus")
	expect(app:state("chat_effort")).to_be("high")
	open(app, "s2")
	expect(app:state("chat_model")).to_be("gpt")
	expect(configured(app, "s2")).to_be(false)
	app:set_state("chat_model", "sonnet")
	settle(app)
	expect(app:state("chat.composer.picks").s2).to_be(nil)
	expect(configured(app, "s2")).to_be(false)
end)

test("Stop interrupts the running turn", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	settle(app)
	app:click('role:button "Stop"')
	settle(app)
	expect(app:state("calls")).to_contain("interrupt:s1")
end)

test("words inserted from elsewhere land in the draft, with the keys", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	settle(app)
	app:type("role:textbox", "Look at")
	app:command("insert_words")
	settle(app)
	expect(app:text("role:textbox")).to_be("Look at\nsrc/chat.rs")
end)

test("@ lists the session's files as it's typed, and a pick lands in the draft", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:type('role:textbox "Message"', "Look at @chat")
	app:wait("#never-shown", { timeout_ms = 300 })
	settle(app)
	expect(app:state("calls")).to_contain("search:s1:chat")
	expect(app:wait('role:option ~"chat.rs"', { timeout_ms = 2000 })).to_be(true)
	expect(app:has('role:option ~"main.rs"')).to_be(false)
	app:key("Enter")
	settle(app)
	expect(app:text('role:textbox "Message"')).to_contain("chat.rs")
end)

test("an @ pick goes out as Zeron's file mention", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:type('role:textbox "Message"', "Look at @chat")
	app:wait("#never-shown", { timeout_ms = 300 })
	settle(app)
	expect(app:wait('role:option ~"chat.rs"', { timeout_ms = 2000 })).to_be(true)
	app:key("Enter")
	settle(app)
	expect(app:text('role:textbox "Message"')).to_contain("@chat.rs")
	app:key("Enter")
	settle(app)
	expect(app:wait('~"Look at"', { timeout_ms = 1000 })).to_be(true)
	app:wait("#never-shown", { timeout_ms = 100 })
	expect(app:state("calls")).to_contain("send:s2:Look at [chat.rs](zeron-file:src/chat.rs)")
end)

test("a file mention link escapes its name and encodes its path, as production's", function()
	local shared = require("../screens/chat/file_links")
	expect(shared.link("src/a file#[x].rs")).to_be("[a file#\\[x\\].rs](zeron-file:src/a%20file%23%5Bx%5D.rs)")
	expect(shared.link("src/components/", true)).to_be("[components](zeron-file:src/components/)")
	expect(shared.path_of("zeron-file:src/a%20file%23%5Bx%5D.rs")).to_be("src/a file#[x].rs")
	expect(shared.path_of("zeron-file:src/components/")).to_be("src/components/")
	expect(shared.path_of("zeron-file:../a.rs")).to_be(nil)
	expect(shared.path_of("zeron-file:/etc/passwd")).to_be(nil)
	expect(shared.path_of("https://example.com")).to_be(nil)
end)

test("a queued message edits in the composer and saves, the draft put back", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:type('role:textbox "Message"', "My own draft")
	app:command("queue_one")
	settle(app)
	app:click('role:button "Open Queued"')
	settle(app)
	app:hover('role:listitem "1. Queued words"')
	settle(app)
	app:click('role:button "Edit"')
	settle(app)
	expect(app:state("calls")).to_contain("queue_edit:s1:q1")
	expect(app:text('role:textbox "Message"')).to_be("Queued words")
	app:key("Backspace")
	app:click('role:button "Save to queue"')
	settle(app)
	expect(app:state("calls")).to_contain("queue_finish:s1:q1:commit:Queued word")
	expect(app:text('role:textbox "Message"')).to_be("My own draft")
end)

test("opening a session never hands it the new chat's model", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	settle(app)
	app:set_state("chat_model", "opus")
	settle(app)
	app:command("model_less")
	app:command("go_s3")
	settle(app)
	expect(app:state("calls")).never.to_contain("configure:s3")
	app:set_state("chat_model", "sonnet")
	settle(app)
	expect(app:state("calls")).never.to_contain("configure:s3")
	expect(app:state("chat.composer.picks").s3.model).to_be("sonnet")
end)

test("⌘↩ sends under \"mod_enter\", where ↩ breaks the line", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:set_state("settings_send_with", "mod_enter")
	settle(app)
	app:type("role:textbox", "Line one")
	app:key("Enter")
	settle(app)
	expect(app:state("calls")).never.to_contain("send:s2")
	expect(app:text("role:textbox")).to_contain("\n")
	app:key("cmd+Enter")
	app:wait("#never-shown", { timeout_ms = 400 })
	settle(app)
	expect(app:state("calls")).to_contain("send:s2:Line one")
	app:set_state("settings_send_with", "enter")
	settle(app)
	app:type("role:textbox", "Two")
	app:key("Enter")
	app:wait("#never-shown", { timeout_ms = 400 })
	settle(app)
	expect(app:state("calls")).to_contain("send:s2:Two")
end)

test("Escape stops the running agent only with the setting on", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	settle(app)
	app:type("role:textbox", "x")
	app:key("Backspace")
	app:key("Escape")
	settle(app)
	expect(app:state("calls")).never.to_contain("interrupt:s1")
	expect(app:tree():find('textbox "[^"\n]*" focused')).to_be(nil)
	app:set_state("settings_escape_stops", true)
	settle(app)
	app:click("role:textbox")
	app:key("Escape")
	settle(app)
	expect(app:state("calls")).to_contain("interrupt:s1")
	app:set_state("settings_escape_stops", false)
end)

test("a compact transcript folds each reply's work into one group, its reply shown", function()
	local app = mount("chat_fixture.luau")
	app:resize(960, 640)
	open(app, "s8")
	expect(app:has('~"First I\'ll look around the tests."')).to_be(true)
	app:set_state("settings_compact_transcript", true)
	settle(app)
	expect(app:has('role:button "Worked for 12s"')).to_be(true)
	expect(app:has('~"First I\'ll look around the tests."')).to_be(false)
	expect(app:has('~"It passes now"')).to_be(true)
	app:click('role:button "Worked for 12s"')
	settle(app)
	expect(app:wait('~"First I\'ll look around the tests."', { timeout_ms = 1000 })).to_be(true)
	expect(app:has('role:button "Ran 1 command · read 1 file"')).to_be(true)
	app:set_state("settings_compact_transcript", false)
	settle(app)
	expect(app:has('role:button "Worked for 12s"')).to_be(false)
end)

local function chip(app: any): (number?, { [string]: number })
	local tree = app:tree('role:button "Model"')
	local w: number? = nil
	local texts: { [string]: number } = {}
	for line in tree:gmatch("[^\n]+") do
		if not w then
			w = tonumber(line:match(" %-?%d+,%-?%d+ (%d+)x%d+"))
		end
		local s, x = line:match('text "([^"]*)" (%-?%d+),')
		if s and not line:find("hidden") then
			texts[s] = tonumber(x)
		end
	end
	return w, texts
end

test("a model's name rolls into place: the chip eases once, and nothing moves as the roll lets go", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:click('role:button "Model"')
	app:frames(30)
	local before = chip(app)
	app:set_state("chat_model", "opus")
	local widths: { number } = {}
	local last_rolling: { [string]: number }? = nil
	local settled_at: number? = nil
	for f = 1, 90 do
		app:wait("#never-shown", { timeout_ms = 16 })
		local w, texts = chip(app)
		table.insert(widths, w or 0)
		if texts["O"] then
			last_rolling = texts
		elseif texts["Opus"] and last_rolling and not settled_at then
			settled_at = f
			expect(texts["Opus"]).to_be(last_rolling["O"])
		end
	end
	expect(settled_at ~= nil).to_be(true)
	local final = widths[#widths]
	expect(final ~= before).to_be(true)
	local reached: number? = nil
	for i, w in widths do
		if not reached and math.abs(w - final) <= 1 then
			reached = i
		end
		if reached then
			expect(math.abs(w - final) <= 1).to_be(true)
		end
	end
	local grows = final > (before :: number)
	for i = 2, #widths do
		if grows then
			expect(widths[i] >= widths[i - 1] - 1).to_be(true)
		else
			expect(widths[i] <= widths[i - 1] + 1).to_be(true)
		end
	end
end)

test("an attached passage goes with the prompt, who said it and when, and shows on the sent message", function()
	local app = mount("chat_fixture.luau")
	app:resize(960, 640)
	open(app, "s6")
	app:command("attach_passage")
	app:command("attach_passage")
	settle(app)
	expect(app:count('#chat-composer >> ~"GPT-5.5"')).to_be(1)
	app:type('role:textbox "Message"', "Why this one?")
	app:key("Enter")
	app:wait('"never shown, only waited past"', { timeout_ms = 600 })
	settle(app)
	local calls = app:state("calls")
	expect(calls).to_contain("send:s6:Why this one?\n\nSelected from this conversation:\n- GPT-5.5, Sep 8, 1:43 PM: Layout dominates on both machines")
	expect(app:has('#transcript >> ~"Why this one?"')).to_be(true)
	expect(app:has('#transcript >> ~"Selected from this conversation"')).to_be(false)
	expect(app:has('#transcript >> ~"GPT-5.5, Sep 8, 1:43 PM"')).to_be(true)
	expect(app:has('#chat-composer >> ~"GPT-5.5"')).to_be(false)
end)

test("an attached passage's × takes it off, and nothing of it is sent", function()
	local app = mount("chat_fixture.luau")
	app:resize(960, 640)
	open(app, "s6")
	app:command("attach_passage")
	settle(app)
	app:hover('#chat-composer >> ~"GPT-5.5"')
	settle(app)
	app:click('role:button ~"Remove GPT-5.5"')
	settle(app)
	expect(app:has('#chat-composer >> ~"GPT-5.5"')).to_be(false)
	app:type('role:textbox "Message"', "Plain")
	app:key("Enter")
	app:wait('"never shown, only waited past"', { timeout_ms = 600 })
	settle(app)
	expect(app:state("calls")).to_contain("send:s6:Plain")
	expect(app:state("calls")).never.to_contain("Selected from this conversation")
end)

local function box_of(app: any, sel: string, pattern: string): { x: number, y: number, w: number, h: number }?
	for line in app:tree(sel):gmatch("[^\n]+") do
		if line:find(pattern, 1, true) then
			local x, y, w, h = line:match(" (%-?%d+),(%-?%d+) (%d+)x(%d+)")
			if x then
				return { x = tonumber(x) :: number, y = tonumber(y) :: number, w = tonumber(w) :: number, h = tonumber(h) :: number }
			end
		end
	end
	return nil
end

test("a command of five lines is one line in its row, and opened shows them all", function()
	local app = mount("chat_fixture.luau")
	app:resize(960, 700)
	open(app, "s6")
	app:command("script_turn_raw")
	settle(app)
	local ran = box_of(app, "#transcript", "button \"Ran echo") :: any
	local words = box_of(app, "#transcript", "text \"echo '--- extension-ish") :: any
	local used = box_of(app, "#transcript", "button \"Used ToolSearch\"") :: any
	expect(ran ~= nil and words ~= nil and used ~= nil).to_be(true)
	expect(ran.h).to_be(28)
	expect(words.h < 24).to_be(true)
	expect(words.y >= ran.y and words.y + words.h <= ran.y + ran.h).to_be(true)
	expect(used.y).to_be(ran.y + ran.h)

	app:command("script_turn")
	settle(app)
	local rows = {}
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local id = line:match("^%s*(@%d+) button \"Ran echo")
		if id then
			table.insert(rows, id)
		end
	end
	expect(#rows).to_be(2)
	app:click(rows[2])
	settle(app)
	local block = nil :: any
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		if line:find("text \"echo '--- extension-ish", 1, true) then
			local x, y, w, h = line:match(" (%-?%d+),(%-?%d+) (%d+)x(%d+)")
			if h and (tonumber(h) or 0) > 28 then
				block = { id = line:match("(@%d+)"), x = tonumber(x), y = tonumber(y), w = tonumber(w), h = tonumber(h) }
			end
		end
	end
	expect(block ~= nil).to_be(true)
	local full = app:text(block.id)
	expect(string.find(full, "--- issues", 1, true) ~= nil).to_be(true)
	expect(block.h >= 5 * 13 and block.h <= 5 * 18).to_be(true)
	local ran2 = box_of(app, "#transcript", rows[2]) :: any
	local after = nil :: any
	local seen = false
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		if line:find(rows[2], 1, true) then
			seen = true
		elseif seen and line:find("button \"Used ToolSearch\"", 1, true) then
			local _, y = line:match(" (%-?%d+),(%-?%d+) ")
			after = tonumber(y)
			break
		end
	end
	expect(after ~= nil and after >= block.y + block.h).to_be(true)
	expect(ran2.h).to_be(28)
	app:click(rows[2])
	settle(app)
	local tall = false
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local h = line:match("text \"echo '%-%-%- extension%-ish.* %-?%d+,%-?%d+ %d+x(%d+)")
		if h and (tonumber(h) or 0) > 28 then
			tall = true
		end
	end
	expect(tall).to_be(false)
end)

test("project files added to the chat are chips, sent where they are", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:command("add_to_chat")
	app:command("add_to_chat")
	settle(app)
	expect(app:count('#chat-composer >> ~"lib.rs"')).to_be(1)
	expect(app:has('#chat-composer >> ~"notes.md"')).to_be(true)
	app:type("role:textbox", "Look at these")
	app:key("Enter")
	settle(app)
	expect(app:wait('~"Look at these"', { timeout_ms = 1000 })).to_be(true)
	settle(app)
	local calls = app:state("calls")
	expect(calls).to_contain("att:/tmp/atlas/src/lib.rs|host")
	expect(calls).to_contain("att:/tmp/atlas/docs/notes.md|host")
end)

local function searching(app: any): boolean
	for line in app:tree():gmatch("[^\n]+") do
		if line:find('textbox "Search', 1, true) and not line:find(" hidden", 1, true) then
			return true
		end
	end
	return false
end
local function listed(app: any): boolean
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(" dialog ", 1, true) and not line:find(" hidden", 1, true) then
			return true
		end
	end
	return false
end

test("the model picker opens folded, the list a press away", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:click('role:button "Model"')
	settle(app)
	expect(listed(app)).to_be(true)
	expect(searching(app)).to_be(false)
	app:click(".folded")
	settle(app)
	expect(searching(app)).to_be(true)
	app:key("Escape")
	settle(app)
	expect(listed(app)).to_be(true)
	expect(searching(app)).to_be(false)
	app:key("Escape")
	settle(app)
	expect(listed(app)).to_be(false)
end)

test("a model's options are picked under it in the composer's picker", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:set_state("chat_model", "fusion")
	settle(app)
	app:click('role:button "Model"')
	settle(app)
	expect(app:has('role:button "Lead"')).to_be(true)
	app:click('role:button "Lead"')
	settle(app)
	app:click('role:option ~"GPT-6 Sol"')
	settle(app)
	expect(((app:state("chat_options") or {}) :: any).lead).to_be("sol")
	app:key("Escape")
	settle(app)
	app:type("role:textbox", "Go")
	app:key("Enter")
	settle(app)
	expect(app:wait('~"Go"', { timeout_ms = 1000 })).to_be(true)
	expect(app:state("calls")).to_contain("took:s2:claude-code|fusion|")
	expect(app:error()).to_be(nil)
end)

test("a project's picture shows as one when the project is on this computer", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:command("add_picture_to_chat")
	app:command("add_far_picture_to_chat")
	settle(app)
	local here, far = nil :: string?, nil :: string?
	for line in app:tree("#chat-composer"):gmatch("[^\n]+") do
		if line:find('"zgx.png"', 1, true) and not here then
			here = line
		elseif line:find('"logo.png"', 1, true) and not far then
			far = line
		end
	end
	expect(here ~= nil and far ~= nil).to_be(true)
	local w_here = tonumber(string.match(here :: string, " %-?%d+,%-?%d+ (%d+)x%d+"))
	local w_far = tonumber(string.match(far :: string, " %-?%d+,%-?%d+ (%d+)x%d+"))
	expect(w_here).to_be(56)
	expect((w_far or 0) > 56).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("the model picker opens from a shortcut", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	local function listed(): boolean
		for line in app:tree():gmatch("[^\n]+") do
			if line:find(" dialog ", 1, true) and not line:find(" hidden", 1, true) then
				return true
			end
		end
		return false
	end
	expect(listed()).to_be(false)
	app:command("open_model_picker")
	settle(app)
	expect(app:state("calls")).to_contain("model_picker:true")
	expect(listed()).to_be(true)
end)

test("the model picker opens from a shortcut after the composer is swapped", function()
	local app = mount("composer_count_fixture.luau")
	app:command("overlap")
	app:frames(2)
	expect(app:state("calls")).to_be("none:false,swapped:true,gone:false,floor:0")
	app:command("legacy")
	app:frames(2)
	expect(app:state("calls")).to_contain("true:true,counted:true,false:false")
	expect(app:error()).to_be(nil)
end)

test("an agent's completion settings decide what $ and / open", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	local function popup(): boolean
		for line in app:tree():gmatch("[^\n]+") do
			if line:find("mention-popover", 1, true) and not line:find(" hidden", 1, true) then
				return true
			end
		end
		return false
	end
	local function lists(name: string): boolean
		for line in app:tree():gmatch("[^\n]+") do
			if line:find(`"{name}"`, 1, true) and line:find("option", 1, true) and not line:find(" hidden", 1, true) then
				return true
			end
		end
		return false
	end
	local function typed(text: string)
		app:set_state("chat.composer.text", "")
		settle(app)
		app:type('role:textbox "Message"', text)
		settle(app)
	end
	typed("$")
	expect(popup()).to_be(true)
	expect(lists("Code Review")).to_be(true)
	typed("/")
	expect(lists("/review")).to_be(true)
	expect(lists("Code Review")).to_be(false)
	app:set_state("settings_skill_completion", { ["claude-code"] = { dollar = false, separate = false } })
	settle(app)
	typed("$")
	expect(popup()).to_be(false)
	typed("/")
	expect(lists("/review")).to_be(true)
	expect(lists("Code Review")).to_be(true)
	app:set_state("settings_skill_completion", { codex = { dollar = false } })
	settle(app)
	typed("$")
	expect(popup()).to_be(true)
end)

test("a dropped GIF or HEIC is a file chip, with no script error", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:command("drop_pictures")
	settle(app)
	local function chip_w(name: string): number
		for line in app:tree("#chat-composer"):gmatch("[^\n]+") do
			if line:find(`"{name}"`, 1, true) then
				return tonumber(string.match(line, " %-?%d+,%-?%d+ (%d+)x%d+")) or 0
			end
		end
		return 0
	end
	expect(chip_w("zgx.png")).to_be(56)
	expect(chip_w("spin.gif") > 56).to_be(true)
	expect(chip_w("photo.heic") > 56).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("review comments go with the message as Zeron's block", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:command("leave_comments")
	settle(app)
	expect(app:has('#chat-composer >> ~"app.rs:12"')).to_be(true)
	expect(app:has('#chat-composer >> ~"guide.md:3"')).to_be(true)
	app:click('role:textbox "Message"')
	app:key("Enter")
	settle(app)
	app:wait("#never-shown", { timeout_ms = 300 })
	settle(app)
	expect(app:state("calls")).to_contain(
		"send:s2:Address the review comments below.\n\nReview comments (each cites the workspace file and line it belongs to):\n- src/app.rs:12: Rename this.\n  It reads badly.\n- docs/guide.md:3: Typo here.\n  And here."
	)
	expect(app:has('#transcript >> ~"2 comments"')).to_be(true)
end)

test("a chat mentioned (a session dropped from the sidebar) goes as production's chat link", function()
	local links = require("../screens/chat/chat_links")
	expect(links.link("Brief  Hello\nInteraction", "0fd51606-ab")).to_be("[Brief Hello Interaction](zeron-chat:0fd51606-ab)")
	expect(links.link("a [b] `c` \\d", "x1")).to_be("[a \\[b\\] \\`c\\` \\\\d](zeron-chat:x1)")
	expect(links.link("t", "../etc")).to_be(nil)
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:command("mention_s1")
	app:command("mention_s1")
	settle(app)
	app:type('role:textbox "Message"', "Compare with")
	app:key("Enter")
	settle(app)
	app:wait("#never-shown", { timeout_ms = 100 })
	local calls = app:state("calls")
	expect(calls).to_contain("send:s2:Compare with\n\nChats attached:\n- [")
	expect(calls).to_contain("](zeron-chat:s1)")
	local _, n = string.gsub(calls, "zeron%-chat:s1", "")
	expect(n).to_be(1)
end)

test("a chat's footer shows its own branch, fixed, not the new chat's picker", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s2")
	app:frames(30)
	app:command("session_in_worktree")
	app:frames(30)
	expect(app:state("calls")).to_contain("refs:/tmp/atlas-wt/pr:here")
	expect(app:wait('~"zeron/readme-pr"', { timeout_ms = 2000 })).to_be(true)
	expect(app:has("#composer-place-lead >> .place-lead-worktree")).to_be(true)
	expect(app:text("#composer-place-project[1]")).to_be("Atlas")
	expect(app:has('role:button "Branch"')).to_be(false)
	app:command("go_home")
	app:frames(30)
	expect(app:has('role:button "Branch"')).to_be(true)
	expect(app:error()).to_be(nil)
end)
