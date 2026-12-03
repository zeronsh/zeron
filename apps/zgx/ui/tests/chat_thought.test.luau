local LINE = 20
local FOLD = 4 * LINE
local BUTTON = 20
local ROOM = BUTTON + 6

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

local function show_all(app: any): number?
	local n = app:tree():match('button "Show all (%d+) lines"')
	return if n then tonumber(n) else nil
end

local function clip_height(app: any, first_words: string): number
	local _, top = box(app, `text "{first_words}`)
	local _, b_y, _, b_h = box(app, 'button "Show')
	return b_y + b_h - ROOM - top
end

local function settle(app: any)
	app:frames(30)
end

test("a thought shows its words as markdown, folded to four lines under Show all", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s6")
	settle(app)
	app:click('role:button ~"Thought process"')
	settle(app)
	expect(app:has('~"Reading the frame"')).to_be(true)
	expect(app:has('~"Layout runs twice a frame."')).to_be(true)
	expect(app:has('~"**"')).to_be(false)
	expect(app:count('role:button "Thought process"')).to_be(1)
	expect(clip_height(app, "Reading the frame")).to_be(FOLD)
	local n = show_all(app)
	expect(n ~= nil).to_be(true)
	expect((n :: number) > 4).to_be(true)
	expect(app:has('role:button "Show fewer lines"')).to_be(false)
	app:click('role:button ~"Show all"')
	settle(app)
	expect(app:has('role:button "Show fewer lines"')).to_be(true)
	expect(show_all(app)).to_be(nil)
	expect(clip_height(app, "Reading the frame") > FOLD + LINE).to_be(true)
	app:click('role:button "Show fewer lines"')
	settle(app)
	expect(show_all(app)).to_be(n)
	expect(clip_height(app, "Reading the frame")).to_be(FOLD)
	expect(app:error()).to_be(nil)
end)

test("opened stays opened: the chat left and come back to", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s6")
	settle(app)
	app:click('role:button ~"Thought process"')
	settle(app)
	app:click('role:button ~"Show all"')
	settle(app)
	app:command("go_s1")
	settle(app)
	app:command("go_s6")
	settle(app)
	expect(app:has('role:button "Show fewer lines"')).to_be(true)
	expect(clip_height(app, "Reading the frame") > FOLD + LINE).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a thought being written folds to its first lines, as a settled one does", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s2")
	settle(app)
	app:command("thinking_turn")
	settle(app)
	expect(app:has('~"Weighing the parser first."')).to_be(true)
	expect(show_all(app)).to_be(nil)
	local _, was_top = box(app, 'text "Weighing the parser first."')
	app:command("thought_grows")
	settle(app)
	expect(show_all(app) ~= nil).to_be(true)
	expect(clip_height(app, "Weighing the parser first.")).to_be(FOLD)
	local _, first_y = box(app, 'text "Weighing the parser first."')
	expect(first_y).to_be(was_top)
	app:command("thought_settles")
	settle(app)
	app:click('role:button ~"Thought process"')
	settle(app)
	expect(show_all(app) ~= nil).to_be(true)
	expect(clip_height(app, "Weighing the parser first.")).to_be(FOLD)
	local _, head_y = box(app, 'text "Weighing the parser first."')
	expect(head_y).to_be(was_top)
	expect(app:error()).to_be(nil)
end)

test("a thought being written shows its words as they arrive", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s2")
	settle(app)
	app:command("thinking_turn")
	settle(app)
	expect(app:has('~"Then the host."')).to_be(false)
	app:command("thought_streams")
	settle(app)
	expect(app:has('~"Weighing the parser first. Then the host."')).to_be(true)
	app:command("thought_written")
	settle(app)
	app:click('role:button ~"Thought process"')
	settle(app)
	expect(app:has('~"Weighing the parser first. Then the host."')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a thought that fits shows no button", function()
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("go_s2")
	settle(app)
	app:command("thinking_turn")
	settle(app)
	app:command("thought_settles")
	settle(app)
	app:click('role:button ~"Thought process"')
	settle(app)
	expect(app:has('~"Weighing the parser first."')).to_be(true)
	expect(show_all(app)).to_be(nil)
	expect(app:has('role:button "Show fewer lines"')).to_be(false)
	expect(app:count('role:button "Thought process"')).to_be(1)
	expect(app:error()).to_be(nil)
end)
