local function settle(app: any)
	app:wait("#never-shown", { timeout_ms = 250 })
	app:frames(10)
end

local function offset(app: any): number
	return app:state("chat.transcript.offset")
end

local function from_end(app: any): number
	local at = offset(app)
	app:scroll("#transcript", 1e6)
	app:frames(4)
	return offset(app) - at
end

local function open(): any
	local app = mount("chat_fixture.luau")
	app:resize(960, 700)
	app:frames(20)
	app:command("long_chat_sent")
	app:command("go_s7")
	app:frames(30)
	settle(app)
	return app
end

local function send(app: any)
	app:type("role:textbox", "three and one sounds like the most optional option")
	app:key("Enter")
end

local function scroll_up(app: any)
	for _ = 1, 10 do
		app:wheel("#transcript", { dy = -40 })
		app:frames(1)
	end
end

test("scrolled up while a send glides, the view stays where it was taken", function()
	local app = open()
	send(app)
	app:frames(3)
	scroll_up(app)
	settle(app)
	settle(app)
	expect(from_end(app) > 100).to_be(true)
end)

test("scrolled up just after a resize, a later resize leaves the view where it was", function()
	local app = open()
	send(app)
	app:frames(40)
	settle(app)
	for _ = 1, 60 do
		app:command("long_chat_streams")
		app:frames(2)
	end
	app:frames(10)
	app:resize(940, 700)
	app:frames(2)
	scroll_up(app)
	settle(app)
	app:wait("#never-shown", { timeout_ms = 800 })
	local at = offset(app)
	app:resize(900, 700)
	app:frames(10)
	settle(app)
	expect(math.abs(offset(app) - at) < 1).to_be(true)
	expect(from_end(app) > 100).to_be(true)
end)
