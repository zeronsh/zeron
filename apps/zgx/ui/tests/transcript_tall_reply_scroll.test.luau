-- A short chat whose one reply is far taller than the view, opened at its
-- end and scrolled up: the view goes up step by step and stays where the
-- person took it. When the reply's first run of blocks comes back into
-- view, its tables must lay out wrapped on their first frame rather than
-- unwrapped (which made the reply ~680 points shorter for one frame,
-- pulled the list's end past the view, and pinned the scroll back to the
-- end). On chat_fixture's `tall_reply` (ui/tall_reply_fixture.luau).

local function settle(app: any)
	app:wait("#never-shown", { timeout_ms = 250 })
	app:frames(10)
end

local function offset(app: any): number
	return app:state("chat.transcript.offset")
end

local function open(): any
	local app = mount("chat_fixture.luau")
	app:resize(960, 700)
	app:frames(20)
	app:command("tall_reply")
	app:command("go_s7")
	app:frames(30)
	settle(app)
	return app
end

for _, case in { { name = "a trackpad's steps", dy = 24, steps = 60 }, { name = "a trackpad's small steps", dy = 8, steps = 120 } } do
	test(`a tall reply scrolled up from its end stays where it was taken: {case.name}`, function()
		local app = open()
		local was = offset(app)
		local jumps = {}
		for i = 1, case.steps do
			app:wheel("#transcript", { dy = -case.dy })
			app:frames(1)
			local now = offset(app)
			if math.abs((was - now) - case.dy) > 1 then
				table.insert(jumps, `step {i}: {was} to {now}`)
			end
			was = now
		end
		expect(table.concat(jumps, "; ")).to_be("")
		settle(app)
		settle(app)
		expect(math.abs(offset(app) - was) < 1).to_be(true)
	end)
end
