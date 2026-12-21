local function timer(app: any): string?
	for line in app:tree():gmatch("[^\n]+") do
		local value = string.match(line, 'text "(%d+:%d%d)"')
		if value then
			return value
		end
	end
	return nil
end

local function listening(): any
	local app = mount("dictation_fixture.luau")
	app:resize(960, 700)
	app:frames(30)
	app:command("listen")
	app:frames(5)
	expect(app:error()).to_be_nil()
	return app
end

local function command(app: any, id: string)
	app:command(id)
	app:frames(5)
	expect(app:error()).to_be_nil()
end

local function wait(app: any, ms: number)
	app:wait("#never-shown", { timeout_ms = ms })
	app:frames(3)
	expect(app:error()).to_be_nil()
end

test("dictation timer counts capture time, freezes while transcribing, and restarts at zero", function()
	local app = listening()
	expect(timer(app)).to_be("0:00")
	wait(app, 1100)
	expect(timer(app)).to_be("0:01")

	command(app, "finalizing")
	expect(timer(app)).to_be("0:01")
	wait(app, 600)
	command(app, "late")
	expect(timer(app)).to_be("0:01")
	wait(app, 600)
	expect(timer(app)).to_be("0:01")

	command(app, "fail")
	command(app, "starting")
	expect(timer(app)).to_be("0:00")
	app:set_state("dictation", { serial = 0, phase = "cancelled", target = "main" })
	app:frames(5)
	command(app, "starting")
	expect(timer(app)).to_be("0:00")
	command(app, "listen")
	expect(timer(app)).to_be("0:00")
	wait(app, 1100)
	expect(timer(app)).to_be("0:01")
	expect(app:error()).to_be_nil()
end)
