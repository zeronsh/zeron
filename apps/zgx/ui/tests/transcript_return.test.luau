local function place(app: any): string
	local top, h = 0, 0
	local best: string? = nil
	local best_y = 0
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local y, sh = line:match("#transcript scroll.- %-?%d+,(%-?%d+) %d+x(%d+)")
		if y then
			top, h = tonumber(y) :: number, tonumber(sh) :: number
		end
		local id, ry, rh = line:match("#(u%d+) article .- %-?%d+,(%-?%d+) %d+x(%d+)")
		if id then
			local y0, y1 = tonumber(ry) :: number, (tonumber(ry) :: number) + (tonumber(rh) :: number)
			if y1 > top and y0 < top + h and (best == nil or y0 < best_y) then
				best, best_y = id, y0
			end
		end
	end
	return if best then `{best} at {best_y - top}` else "nothing"
end

local function at_end(app: any): boolean
	return app:has('#transcript >> "Question number 30: how does part 30 work?"')
end

local function settle(app: any)
	app:wait("#never-shown", { timeout_ms = 250 })
	app:frames(10)
end

local function open(): any
	local app = mount("chat_fixture.luau")
	app:resize(960, 700)
	app:frames(40)
	settle(app)
	return app
end

local function away(app: any)
	app:command("go_s2")
	app:frames(20)
	settle(app)
end

local function back(app: any)
	app:command("go_s1")
	app:frames(20)
	settle(app)
end

test("a chat scrolled up comes back to the same message at the same height", function()
	local app = open()
	app:scroll("#transcript", -1250)
	app:frames(20)
	settle(app)
	local before = place(app)
	expect(at_end(app)).to_be(false)
	away(app)
	back(app)
	expect(place(app)).to_be(before)
end)

test("a chat scrolled up comes back there when its newest rows come first", function()
	local app = open()
	app:command("tail_first")
	app:scroll("#transcript", -900)
	app:frames(20)
	settle(app)
	local before = place(app)
	expect(at_end(app)).to_be(false)
	away(app)
	back(app)
	app:command("history")
	app:frames(20)
	settle(app)
	expect(place(app)).to_be(before)
	app:frames(30)
	settle(app)
	expect(place(app)).to_be(before)
end)

test("a chat scrolled far up comes back there once its history arrives", function()
	local app = open()
	app:command("tail_first")
	app:scroll("#transcript", -2400)
	app:frames(20)
	settle(app)
	local before = place(app)
	away(app)
	back(app)
	app:command("history")
	app:frames(20)
	settle(app)
	expect(place(app)).to_be(before)
	away(app)
	back(app)
	app:command("history")
	app:frames(20)
	settle(app)
	expect(place(app)).to_be(before)
end)

test("a chat opened at its end and scrolled to its very top comes back at its top", function()
	local app = open()
	expect(at_end(app)).to_be(true)
	app:scroll("#transcript", -100000)
	app:frames(20)
	settle(app)
	local before = place(app)
	expect(string.match(before, "^u1 at ") ~= nil).to_be(true)
	away(app)
	back(app)
	expect(place(app)).to_be(before)
	expect(at_end(app)).to_be(false)
end)

test("a chat left at its end comes back at its end when its newest rows come first", function()
	local app = open()
	app:command("tail_first")
	expect(at_end(app)).to_be(true)
	away(app)
	back(app)
	expect(at_end(app)).to_be(true)
	app:command("history")
	app:frames(20)
	settle(app)
	expect(at_end(app)).to_be(true)
end)
