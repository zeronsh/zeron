local function node(app: any, pattern: string): string?
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(pattern, 1, true) then
			return line:match("@(%d+)")
		end
	end
	return nil
end

local function last(app: any, pattern: string): string?
	local found = nil
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(pattern, 1, true) then
			found = line:match("@(%d+)")
		end
	end
	return found
end

local function settle(app: any)
	app:frames(30)
end

local function open(app: any, id: string)
	app:command(`go_{id}`)
	settle(app)
end

test("a session's transcript shows from its end", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	expect(app:state("calls")).to_contain("open:s1")
	expect(app:wait('~"Question number 30"', { timeout_ms = 2000 })).to_be(true)
	expect(app:has('~"Question number 1:"')).to_be(false)
end)

test("a streaming reply grows in place, earlier rows untouched", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	settle(app)
	local prompt = node(app, "Question number 30")
	local earlier = node(app, "Part 30 works like this.")
	expect(prompt).never.to_be_nil()
	expect(earlier).never.to_be_nil()
	app:command("stream_words")
	settle(app)
	expect(app:has('~"Here is a longer"')).to_be(true)
	local reply = last(app, 'article "Reply"')
	app:command("stream_words")
	app:command("stream_words")
	settle(app)
	expect(app:has('~"written a few"')).to_be(true)
	expect(`prompt @{node(app, "Question number 30")}`).to_be(`prompt @{prompt}`)
	expect(`earlier @{node(app, "Part 30 works like this.")}`).to_be(`earlier @{earlier}`)
	app:command("add_tool")
	settle(app)
	expect(app:has('~"1 command"')).to_be(true)
	expect(`reply @{last(app, 'article "Reply"')}`).to_be(`reply @{reply}`)
	app:command("end_reply")
	settle(app)
	expect(`prompt @{node(app, "Question number 30")}`).to_be(`prompt @{prompt}`)
	expect(`reply @{last(app, 'article "Reply"')}`).to_be(`reply @{reply}`)
	expect(app:has('~"written a few"')).to_be(true)
end)

test("scrolled up, the view holds while a reply streams", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:scroll("#transcript", -900)
	settle(app)
	local at = app:state("chat.transcript.offset")
	expect(at < 1e8).to_be(true)
	app:command("start_reply")
	settle(app)
	for _ = 1, 6 do
		app:command("stream_words")
		app:frames(4)
	end
	settle(app)
	expect(math.abs(app:state("chat.transcript.offset") - at) < 1).to_be(true)
	expect(app:wait('role:button "Jump to latest"', { text = "New reply", timeout_ms = 2000 })).to_be(true)
end)

test("each chat keeps its own draft; the composer stays one node with the keys", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	settle(app)
	local field = node(app, "textbox")
	local function line(): string
		return app:tree():match("[^\n]*textbox[^\n]*") or ""
	end
	open(app, "s1")
	app:type('role:textbox "Message"', "Draft for one")
	settle(app)
	open(app, "s2")
	expect(`field @{node(app, "textbox")}`).to_be(`field @{field}`)
	expect(app:text('role:textbox "Message"')).to_be("")
	expect(line()).to_contain("focused")
	app:type('role:textbox "Message"', "Draft for two")
	settle(app)
	open(app, "s1")
	expect(app:text('role:textbox "Message"')).to_be("Draft for one")
	app:command("go_home")
	settle(app)
	expect(`field @{node(app, "textbox")}`).to_be(`field @{field}`)
	expect(app:text('role:textbox "Message"')).to_be("")
	app:type('role:textbox "Message"', "A new idea")
	settle(app)
	open(app, "s2")
	expect(app:text('role:textbox "Message"')).to_be("Draft for two")
	app:command("go_home")
	settle(app)
	expect(app:text('role:textbox "Message"')).to_be("A new idea")
	open(app, "s2")
	app:key("Enter")
	app:wait('~"Draft for two"', { timeout_ms = 1000 })
	expect(app:text('role:textbox "Message"')).to_be("")
	open(app, "s1")
	expect(app:text('role:textbox "Message"')).to_be("Draft for one")
end)

local function top(app: any): string
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local y = tonumber(line:match(" %-?%d+,(%-?%d+) "))
		if line:find('text "', 1, true) and y and y >= 38 then
			return `{line:match('text "([^"]*)"')} @{y}`
		end
	end
	return "?"
end

test("a session page made again keeps its place, mid-reply", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	app:command("stream_words")
	settle(app)
	app:scroll("#transcript", -900)
	settle(app)
	app:wait("#never-shown", { timeout_ms = 400 })
	local was = top(app)
	app:command("remake_session")
	settle(app)
	app:wait("#never-shown", { timeout_ms = 200 })
	expect(top(app)).to_be(was)
	app:command("stream_words")
	settle(app)
	expect(top(app)).to_be(was)
	app:scroll("#transcript", 5000)
	settle(app)
	expect(app:has('~"Here is a longer answer, written"')).to_be(true)
end)

test("at the end, a page made again stays at the end", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("remake_session")
	settle(app)
	expect(app:wait('~"Question number 30"', { timeout_ms = 2000 })).to_be(true)
end)

test("scrolled up in a page made again, the way back to the latest shows", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	app:command("stream_words")
	settle(app)
	app:command("remake_session")
	settle(app)
	app:command("remake_session")
	settle(app)
	app:scroll("#transcript", -900)
	settle(app)
	expect(app:wait('role:button "Jump to latest"', { text = "New reply", timeout_ms = 2000 })).to_be(true)
	settle(app)
	app:click('role:button "Jump to latest"')
	expect(app:wait('role:button "Jump to latest"', { gone = true, timeout_ms = 2000 })).to_be(true)
end)

test("scrolled up after a send, the way back to the latest shows", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:type('role:textbox "Message"', "One more thing")
	app:key("Enter")
	settle(app)
	app:wait("#never-shown", { timeout_ms = 700 })
	expect(app:has('~"One more thing"')).to_be(true)
	app:command("start_reply")
	app:command("stream_words")
	settle(app)
	app:scroll("#transcript", -900)
	settle(app)
	expect(app:wait('role:button "Jump to latest"', { timeout_ms = 2000 })).to_be(true)
end)

test("the catalog changing keeps the composer, its draft and the keys", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	settle(app)
	local field = node(app, "textbox \"Message\"")
	app:type('role:textbox "Message"', "Halfway through a thought")
	app:command("catalog_grows")
	settle(app)
	expect(`field @{node(app, "textbox \"Message\"")}`).to_be(`field @{field}`)
	expect((app:tree():match("[^\n]*textbox \"Message\"[^\n]*")) or "").to_contain("focused")
	app:click('role:button "Model"')
	settle(app)
	expect(app:has('role:tab "Codex"')).to_be(true)
end)

test("a catalog with no agents shows the picker without failing", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("catalog_empty")
	app:set_state("chat_model", nil)
	settle(app)
	app:click('role:button "Model"')
	settle(app)
	expect(app:error()).to_be_nil()
	app:command("catalog_grows")
	settle(app)
	expect(app:error()).to_be_nil()
	expect(app:has('role:tab "Codex"')).to_be(true)
end)

local function box(app: any, pattern: string, last_one: boolean?): (number, number, number, number)
	local found: string? = nil
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(pattern, 1, true) then
			found = line
			if not last_one then
				break
			end
		end
	end
	assert(found, `nothing like {pattern}`)
	local x, y, w, h = (found :: string):match(" (%-?%d+),(%-?%d+) (%d+)x(%d+)")
	return tonumber(x) :: number, tonumber(y) :: number, tonumber(w) :: number, tonumber(h) :: number
end

test("the conversation runs under the composer, its end held clear of it", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	local _, list_y, _, list_h = box(app, "#transcript")
	local _, dock_y, _, dock_h = box(app, "#chat-composer")
	expect(list_y + list_h > dock_y + 40).to_be(true)
	expect(list_y + list_h <= dock_y + dock_h).to_be(true)
	local _, text_y, _, text_h = box(app, 'text "It reads its input', true)
	expect(text_y + text_h <= dock_y).to_be(true)
	app:scroll("#transcript", -600)
	settle(app)
	local behind = false
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local y, h = line:match('article "%a+" %-?%d+,(%-?%d+) %d+x(%d+)')
		local top, tall = tonumber(y), tonumber(h)
		if top and tall and top < dock_y + dock_h and top + tall > dock_y then
			behind = true
		end
	end
	expect(behind).to_be(true)
	expect(app:wait('role:button "Jump to latest"', { timeout_ms = 2000 })).to_be(true)
	app:wait("#never-shown", { timeout_ms = 300 })
	local _, pill_y, _, pill_h = box(app, 'button "Jump to latest"')
	expect(pill_y + pill_h <= dock_y).to_be(true)
end)

local function _y_of(app: any, words: string): number?
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		if line:find(words, 1, true) then
			local y = line:match(" %-?%d+,(%-?%d+) ")
			return tonumber(y)
		end
	end
	return nil
end

local function glide(app: any, words: string): ({ number }, boolean, string?)
	app:type('role:textbox "Message"', words)
	app:key("Enter")
	local id: string? = nil
	local ys: { number } = {}
	local pill = false
	for _ = 1, 60 do
		app:frames(1)
		if not id then
			local ms = app:state("chat.messages")
			local last = ms[#ms]
			if last and last.text == words then
				id = last.id
			end
		end
		if id then
			local first: string = app:tree("#" .. id):match("[^\n]+") or ""
			local y = tonumber(first:match(" %-?%d+,(%-?%d+) "))
			if y then
				table.insert(ys, y)
			end
		end
		pill = pill or app:has('role:button "Jump to latest"')
	end
	return ys, pill, id
end

local function eased(ys: { number }): string?
	local from, to = ys[1], ys[#ys]
	if not from or from < 500 or to > 120 then
		return `from {from} to {to}: not from the foot to the top`
	end
	local between = 0
	for i = 2, #ys do
		local step = ys[i - 1] - ys[i]
		if step < -0.5 or step > 0.2 * (from - to) then
			return `frame {i}: {ys[i - 1]} to {ys[i]}`
		end
		if ys[i] < from - 2 and ys[i] > to + 2 then
			between += 1
		end
	end
	return if between >= 6 then nil else `only {between} frames between`
end

test("a sent prompt glides into its runway, and stays as its reply comes", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	local ys, pill, id = glide(app, "Rise into place")
	expect(eased(ys)).to_be_nil()
	expect(pill).to_be(false)
	local to = ys[#ys]
	local function at(): number?
		return tonumber((app:tree("#" .. (id :: string)):match("[^\n]+") or ""):match(" %-?%d+,(%-?%d+) "))
	end
	app:command("engine_copy")
	settle(app)
	expect(at()).to_be(to)
	app:command("start_reply")
	settle(app)
	expect(at()).to_be(to)
	app:command("stream_words")
	app:command("add_tool")
	settle(app)
	expect(at()).to_be(to)
	app:command("end_reply")
	settle(app)
	expect(at()).to_be(to)
end)

local function y_of_id(app: any, id: string): number?
	return tonumber((app:tree("#" .. id):match("[^\n]+") or ""):match(" %-?%d+,(%-?%d+) "))
end

local function steer(app: any, watch: string?): ({ number }, number?)
	app:click('role:button "Open Queued"')
	settle(app)
	app:hover('role:listitem "1. Queued words"')
	settle(app)
	local lowest: number? = if watch then y_of_id(app, watch) else nil
	local function look()
		local y = if watch then y_of_id(app, watch) else nil
		if y and (lowest == nil or y > (lowest :: number)) then
			lowest = y
		end
	end
	app:click('role:button "Steer"')
	for _ = 1, 4 do
		app:frames(1)
		look()
	end
	expect(app:state("calls")).to_contain("queue:s1:send:q1")
	app:command("steer_lands")
	local ys: { number } = {}
	for _ = 1, 60 do
		app:frames(1)
		local y = y_of_id(app, "q1")
		if y then
			table.insert(ys, y)
		end
		look()
	end
	return ys, lowest
end

test("a steered prompt glides into its runway, as a sent one does", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	app:command("stream_words")
	app:command("queue_one")
	settle(app)
	local ys = steer(app)
	expect(eased(ys)).to_be_nil()
	local top = tonumber((app:tree("#transcript"):match("[^\n]+") or ""):match(" %-?%d+,(%-?%d+) ")) :: number
	local to = ys[#ys]
	expect(to - top < 60).to_be(true)
	settle(app)
	expect(y_of_id(app, "q1")).to_be(to)
end)

test("a steer keeps the runway a send made, and the steered prompt takes it on", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	local _, _, id = glide(app, "Rise into place")
	app:command("engine_copy")
	app:command("start_reply")
	app:command("stream_words")
	app:command("queue_one")
	settle(app)
	local sent = y_of_id(app, id :: string) :: number
	local ys, lowest = steer(app, id)
	expect((lowest :: number) - sent <= 1).to_be(true)
	expect(eased(ys)).to_be_nil()
	expect(math.abs(ys[#ys] - sent) <= 2).to_be(true)
	settle(app)
	expect(math.abs((y_of_id(app, "q1") :: number) - sent) <= 2).to_be(true)
end)

local function bubbles(app: any): { number }
	local out = {}
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local h = line:match('article "You" %-?%d+,%-?%d+ %d+x(%d+)')
		if h then
			table.insert(out, tonumber(h) :: number)
		end
	end
	return out
end

test("long messages open folded, never at their whole height first; a click eases them", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 900)
	app:command("go_s4")
	local folded: number? = nil
	for frame = 1, 40 do
		app:frames(1)
		for _, h in bubbles(app) do
			folded = folded or h
			if h ~= folded then
				error(`frame {frame}: a long message stood {h} tall, not the fold's {folded}`)
			end
		end
	end
	expect(folded ~= nil).to_be(true)
	expect((folded :: number) < 260).to_be(true)
	local n = app:count('role:button "Expand message"')
	app:click(`role:button "Expand message"[{n}]`)
	local seen: { number } = {}
	for _ = 1, 30 do
		app:wait("#never-shown", { timeout_ms = 16 })
		local hs = bubbles(app)
		table.insert(seen, hs[#hs])
	end
	local full = seen[#seen]
	expect(full > (folded :: number) + 100).to_be(true)
	local between = false
	for _, h in seen do
		if h > (folded :: number) + 2 and h < full - 2 then
			between = true
		end
	end
	expect(between).to_be(true)
	app:command("go_s1")
	settle(app)
	app:command("go_s4")
	settle(app)
	local again = bubbles(app)
	expect(again[#again]).to_be(full)
end)

test("every send glides: the first after opening, and the next after a glide lands", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	local first, pill1 = glide(app, "The first one")
	expect(eased(first)).to_be_nil()
	expect(pill1).to_be(false)
	app:command("engine_copy")
	app:command("start_reply")
	app:command("stream_words")
	app:command("end_reply")
	settle(app)
	local second, pill2 = glide(app, "And the next one")
	expect(eased(second)).to_be_nil()
	expect(pill2).to_be(false)
end)

test("a reply's tools group between its text, and a tool joins the open group in place", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 900)
	open(app, "s5")
	local order = {}
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local what = line:match('text "(First I.ll)') or line:match('button "(Ran 2 commands)')
			or line:match('text "(The second check)') or line:match('button "(Read 2 files)')
		if what then
			table.insert(order, what)
		end
	end
	expect(table.concat(order, " | ")).to_be("First I'll | Ran 2 commands | The second check | Read 2 files")
	expect(app:has('~"main.rs"')).to_be(true)
	expect(app:has('~"git status"')).to_be(false)
	local first = node(app, 'button "Ran 2 commands')
	local words = node(app, "The second check")
	local open_group = node(app, 'button "Read 2 files')
	app:command("group_grows")
	settle(app)
	expect(app:has('~"fold"')).to_be(true)
	expect(`first @{node(app, 'button "Ran 2 commands')}`).to_be(`first @{first}`)
	expect(`words @{node(app, "The second check")}`).to_be(`words @{words}`)
	expect(`group @{node(app, 'button "Read 2 files')}`).to_be(`group @{open_group}`)
end)

local function y_in(tree: string, pattern: string): number?
	for line in tree:gmatch("[^\n]+") do
		if line:find(pattern, 1, true) then
			return tonumber(line:match(" %-?%d+,(%-?%d+) "))
		end
	end
	return nil
end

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

test("a send says it's sending at once, then working, then the reply takes over", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:type('role:textbox "Message"', "Say something")
	app:key("Enter")
	local prompt: number?, line: number? = nil, nil
	expect(eventually(app, function(): boolean
		local t = app:tree("#transcript")
		prompt, line = y_in(t, '"Say something"'), y_in(t, '"Sending…"')
		return prompt ~= nil
	end)).to_be(true)
	expect(line ~= nil).to_be(true)
	expect((line :: number) > (prompt :: number)).to_be(true)
	app:command("engine_copy")
	settle(app)
	expect(app:has('~"Sending…"')).to_be(true)
	expect(eventually(app, function(): boolean
		return y_in(app:tree("#transcript"), '"Say something"') ~= nil
	end)).to_be(true)
	app:wait('"never shown, only waited past"', { timeout_ms = 500 })
	local at = y_in(app:tree("#transcript"), '"Say something"')
	app:command("turn_starts")
	expect(eventually(app, function(): boolean
		return not app:has('~"Sending…"')
	end)).to_be(true)
	expect(eventually(app, function(): boolean
		return app:has('role:generic "Working"') or app:has('"Working"')
	end)).to_be(true)
	app:command("start_reply")
	expect(eventually(app, function(): boolean
		return app:count('"Working"') == 1
	end)).to_be(true)
	expect(y_in(app:tree("#transcript"), '"Say something"')).to_be(at)
end)

test("a send that wasn't delivered says so, and sends again", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("undelivered")
	settle(app)
	expect(app:has('~"Not delivered"')).to_be(true)
	app:click('role:button "Not delivered — send again"')
	settle(app)
	expect(app:state("calls")).to_contain("retry:s1:lost1")
end)

test("no byline over a reply; its time and Copy show under it on hover, as Zeron's", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s6")
	app:scroll("#transcript", -3000)
	settle(app)
	expect(app:has('~"GPT-5.5"')).to_be(false)
	expect(app:has('~"Sep 8"')).to_be(false)
	expect(app:has('role:button "Copy message"')).to_be(false)
	local tree = app:tree("#transcript")
	local paint = y_in(tree, '"Paint is second')
	app:hover('~"Paint is second"')
	settle(app)
	expect(app:has('"Sep 8, 1:43 PM"')).to_be(true)
	expect(app:count('role:button "Copy message"')).to_be(1)
	expect(y_in(app:tree("#transcript"), '"Paint is second')).to_be(paint)
	local stamp = y_in(app:tree("#transcript"), '"Sep 8, 1:43 PM"')
	expect(stamp ~= nil and paint ~= nil and stamp > paint).to_be(true)
	app:hover('~"Carry on from here"')
	settle(app)
	expect(app:has('"Sep 8, 1:42 PM"')).to_be(true)
	expect(app:has('"Sep 8, 1:43 PM"')).to_be(false)
end)

test("a move to another agent shows its seam over the prompt that moved it", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s6")
	app:scroll("#transcript", -3000)
	settle(app)
	expect(app:has('"Switched from Claude Code to Codex"')).to_be(true)
	local tree = app:tree("#transcript")
	local seam = y_in(tree, '"Claude Code"')
	local prompt = y_in(tree, '"Carry on from here')
	expect(seam ~= nil and prompt ~= nil and seam < prompt).to_be(true)
	expect(app:count('"Codex"')).to_be(1)
end)

test("an unloaded catalog still names and brands a switch to native Droid", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	app:command("native_droid_switch")
	settle(app)
	local seam = '"Switched from Devin to Factory Droid"'
	expect(app:has(seam)).to_be(true)
	expect(app:has(`{seam} >> .registry-mark`)).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("a settled reply with no time still shows Copy under the pointer", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("reply_without_time")
	settle(app)
	app:hover('~"Answered with no clock"')
	settle(app)
	expect(app:count('role:button "Copy message"')).to_be(1)
	app:click('role:button "Copy message"')
	settle(app)
	expect(app:error()).to_be(nil)
end)

test("a reply being written shows no time or Copy, even under the pointer", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:command("start_reply")
	app:command("stream_words")
	app:command("stream_words")
	settle(app)
	app:hover('~"Here is a longer"')
	settle(app)
	expect(app:has('"Sep 8, 5:00 PM"')).to_be(false)
	expect(app:has('role:button "Copy message"')).to_be(false)
end)

local function time_of(id: string): string
	return `Sep 8, 4:{10 + (tonumber(string.sub(id, 2)) :: number)} PM`
end

test("the lane goes with the pointer as the list scrolls under it", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	app:hover('~"Part 30 works like this"')
	settle(app)
	expect(app:state("transcript_hover")).to_be("a30")
	expect(app:count('"' .. time_of("a30") .. '"')).to_be(1)
	app:scroll("#transcript", -1500)
	app:wait("#never-shown", { timeout_ms = 120 })
	settle(app)
	local now = app:state("transcript_hover") :: string
	expect(now).never.to_be("a30")
	expect(app:has('~"' .. time_of("a30") .. '"')).to_be(false)
	local shown = 0
	for i = 1, 30 do
		if app:has('"' .. time_of(`a{i}`) .. '"') then
			shown += 1
			expect(`a{i}`).to_be(now)
		end
	end
	expect(shown <= 1).to_be(true)
end)

test("a chat opened as it stands shows its end, with no runway under its last turn", function()
	local app = mount("chat_fixture.luau")
	app:resize(960, 640)
	open(app, "s8")
	local tree = app:tree("#transcript")
	local first = y_in(tree, '"First I\'ll look around the tests."')
	local last = y_in(tree, '"Done. The release workflow is running."')
	expect(first ~= nil and first > 0).to_be(true)
	expect(last ~= nil and first ~= nil and last > (first :: number)).to_be(true)
	app:type('role:textbox "Message"', "One more thing")
	app:key("Enter")
	app:wait("#never-shown", { timeout_ms = 700 })
	settle(app)
	local prompt = y_in(app:tree("#transcript"), '"One more thing"')
	expect(prompt ~= nil and (prompt :: number) < 120).to_be(true)
end)

test("leaving sessions lets the watched chat go", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	expect(app:state("calls")).to_contain("open:s1")
	app:command("go_home")
	settle(app)
	app:wait("#never-shown", { timeout_ms = 100 })
	settle(app)
	expect(app:state("calls")).to_contain("open:none")
end)

test("the chat page's parts carry the names plugins place by", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s6")
	expect(app:has("#chat-session")).to_be(true)
	expect(app:has("#transcript")).to_be(true)
	expect(app:has("#chat-composer")).to_be(true)
	expect(app:has("#composer-toolbar")).to_be(true)
	app:command("go_home")
	settle(app)
	expect(app:has("#chat-home")).to_be(true)
	expect(app:has("#chat-session")).to_be(false)
end)

test("the conversation width setting widens the transcript and the composer", function()
	local app = mount("chat_fixture.luau")
	app:resize(1400, 800)
	open(app, "s2")
	local function width(sel: string): number
		local line = string.match(app:tree(sel), "[^\n]+") or ""
		return tonumber(string.match(line, " %-?%d+,%-?%d+ (%d+)x%d+")) or 0
	end
	local function widest_reply(): number
		local w = 0
		for line in app:tree("#transcript"):gmatch("[^\n]+") do
			if line:find('article "Reply"', 1, true) then
				w = math.max(w, tonumber(string.match(line, " %-?%d+,%-?%d+ (%d+)x%d+")) or 0)
			end
		end
		return w
	end
	expect(width("#chat-composer")).to_be(660)
	expect(widest_reply() <= 660 + 24).to_be(true)
	app:set_state("settings_conversation_width", 900)
	app:wait("#never-shown", { timeout_ms = 900 })
	settle(app)
	expect(width("#chat-composer")).to_be(900)
	local w = widest_reply()
	expect(w > 660 + 24 and w <= 900 + 24).to_be(true)
end)

test("switching provider shows its seam immediately on send and frames it inside the runway", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("catalog_grows")
	open(app, "s1")
	app:click('role:button "Model"')
	settle(app)
	app:click(".folded")
	settle(app)
	app:click('role:tab "Codex"')
	settle(app)
	app:click('role:option ~"GPT-5.5"')
	settle(app)

	app:type('role:textbox "Message"', "Tear it to pieces")
	app:key("Enter")
	local id: string? = nil
	local seam_id: string? = nil
	local saw_seam_on_first_frame = false
	local ys: { number } = {}
	local pill = false
	for _ = 1, 60 do
		app:frames(1)
		if not id then
			local ms = app:state("chat.messages")
			local tail = ms[#ms]
			if tail and tail.text == "Tear it to pieces" then
				id = tail.id
				local prev = ms[#ms - 1]
				if prev and prev.role == "switch" then
					seam_id = prev.id
					saw_seam_on_first_frame = true
				end
			end
		end
		if id then
			local y = y_of_id(app, id)
			if y then
				table.insert(ys, y)
			end
		end
		pill = pill or app:has('role:button "Jump to latest"')
	end
	expect(saw_seam_on_first_frame).to_be(true)
	expect(seam_id).never.to_be_nil()
	expect(eased(ys)).to_be_nil()
	expect(pill).to_be(false)

	local _, list_y = box(app, "#transcript")
	local seam_y = y_in(app:tree("#transcript"), '"Codex"')
	local prompt_y = y_of_id(app, id :: string)
	expect(seam_y ~= nil and prompt_y ~= nil).to_be(true)
	expect((seam_y :: number) >= list_y).to_be(true)
	expect((seam_y :: number) - list_y < 60).to_be(true)
	expect((prompt_y :: number) > (seam_y :: number)).to_be(true)

	app:command("engine_copy")
	settle(app)
	expect(math.abs((y_in(app:tree("#transcript"), '"Codex"') :: number) - (seam_y :: number)) <= 2).to_be(true)
	expect(math.abs((y_of_id(app, id :: string) :: number) - (prompt_y :: number)) <= 2).to_be(true)
	app:command("start_reply")
	app:command("stream_words")
	app:command("add_tool")
	settle(app)
	expect((y_in(app:tree("#transcript"), '"Codex"') :: number) >= list_y).to_be(true)
	expect(math.abs((y_of_id(app, id :: string) :: number) - (prompt_y :: number)) <= 2).to_be(true)
	app:command("end_reply")
	settle(app)
	expect(math.abs((y_in(app:tree("#transcript"), '"Codex"') :: number) - (seam_y :: number)) <= 2).to_be(true)
end)

test("a short chat's next message glides smoothly into its runway instead of cutting", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s2")
	local ys, pill, id = glide(app, "Follow up on short chat")
	expect(pill).to_be(false)
	expect(id).never.to_be_nil()
	local from, to = ys[1], ys[#ys]
	expect(from ~= nil and to ~= nil).to_be(true)
	expect((from :: number) > 150).to_be(true)
	expect((to :: number) < 120).to_be(true)
	local between = 0
	for i = 2, #ys do
		local step = ys[i - 1] - ys[i]
		expect(step >= -0.5).to_be(true)
		expect(step <= 0.25 * ((from :: number) - (to :: number))).to_be(true)
		if ys[i] < (from :: number) - 2 and ys[i] > (to :: number) + 2 then
			between += 1
		end
	end
	expect(between >= 5).to_be(true)
	settle(app)
	expect(math.abs((y_of_id(app, id :: string) :: number) - (to :: number)) <= 2).to_be(true)
	app:command("engine_copy")
	app:command("start_reply")
	app:command("stream_words")
	settle(app)
	expect(math.abs((y_of_id(app, id :: string) :: number) - (to :: number)) <= 2).to_be(true)
end)

test("consecutive sends settle flush at the top with no upward scroll drift", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	open(app, "s1")
	local ys1, pill1, id1 = glide(app, "First turn here")
	expect(eased(ys1)).to_be_nil()
	expect(pill1).to_be(false)
	local landed1 = ys1[#ys1]
	settle(app)
	expect(math.abs((y_of_id(app, id1 :: string) :: number) - landed1) <= 2).to_be(true)

	app:command("engine_copy")
	app:command("start_reply")
	for _ = 1, 4 do
		app:command("stream_words")
		app:frames(2)
	end
	app:command("end_reply")
	settle(app)

	local ys2, pill2, id2 = glide(app, "Second turn right after")
	expect(eased(ys2)).to_be_nil()
	expect(pill2).to_be(false)
	local landed2 = ys2[#ys2]
	local _, list_y = box(app, "#transcript")
	expect(landed2 >= list_y).to_be(true)
	expect(landed2 - list_y < 60).to_be(true)
	settle(app)
	expect(math.abs((y_of_id(app, id2 :: string) :: number) - landed2) <= 2).to_be(true)
end)

test("sending while composer shrinks and clamps scroll offset downward never hangs", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("catalog_grows")
	settle(app)
	open(app, "s1")
	app:set_state("chat_model", "gpt")
	settle(app)
	app:type('role:textbox "Message"', "Line 1")
	for i = 2, 5 do
		app:key("Shift+Enter")
		app:type('role:textbox "Message"', `Line {i}`)
	end
	app:key("Shift+Enter")
	app:type('role:textbox "Message"', "Testing")
	settle(app)
	app:key("Enter")
	app:resize(900, 820)
	settle(app)
	expect(app:wait('~"Testing"', { timeout_ms = 1000 })).to_be(true)
	expect(app:wait('~"Codex"', { timeout_ms = 1000 })).to_be(true)
end)


