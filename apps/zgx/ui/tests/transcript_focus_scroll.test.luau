local function box(app: any, target: string): (number, number, number, number)
	local line = string.match(app:tree(target), "[^\n]+") or ""
	local x, y, w, h = line:match(" (%-?%d+),(%-?%d+) (%d+)x(%d+)")
	return tonumber(x) or 0, tonumber(y) or 0, tonumber(w) or 0, tonumber(h) or 0
end

local function focused(app: any): (string?, number, number)
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		if line:find(" focused", 1, true) then
			local y, h = line:match(" %-?%d+,(%-?%d+) %d+x(%d+)")
			return line, tonumber(y) or 0, (tonumber(y) or 0) + (tonumber(h) or 0)
		end
	end
	return nil, 0, 0
end

local function long_chat(): any
	local app = mount("chat_fixture.luau")
	app:resize(960, 700)
	app:frames(40)
	return app
end

local function walk(app: any)
	local _, top = box(app, "#transcript")
	local _, composer = box(app, "#chat-composer")
	expect(composer > top).to_be(true)
	local seen = 0
	local function check(how: string)
		local line, y, bottom = focused(app)
		if line then
			seen += 1
			expect(`{how}: {line} clear of the top {y >= top + 24}`).to_be(`{how}: {line} clear of the top true`)
			expect(`{how}: {line} clear of the composer {bottom <= composer}`).to_be(`{how}: {line} clear of the composer true`)
		end
	end
	app:click("#chat-composer >> role:textbox")
	app:frames(5)
	for i = 1, 14 do
		app:key("shift+Tab")
		app:frames(8)
		check(`⇧Tab {i}`)
	end
	for i = 1, 14 do
		app:key("Tab")
		app:frames(8)
		check(`Tab {i}`)
	end
	expect(seen).to_be(27)
end

test("Tab and ⇧Tab through a long chat bring each focused row clear of the title fade and the composer", function()
	walk(long_chat())
end)

test("after a chat switched away and back, ⇧Tab goes on up through every row", function()
	local app = long_chat()
	app:command("go_s2")
	app:frames(20)
	app:command("go_s1")
	app:frames(40)
	walk(app)
end)
