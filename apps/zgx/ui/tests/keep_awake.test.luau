-- Keep Mac awake settings in General, without calling pmset or asking permission.
local PREFIX = "screens/settings/keep_awake.luau::settings_awake_"
local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:command("shell.settings")
	app:frames(30)
	return app
end

test("keep awake is off by default and its switch is in General settings", function()
	local app = open()
	expect(app:state(PREFIX .. "enabled")).to_be(false)
	expect(app:has('role:switch "Keep Mac awake"')).to_be(true)
end)

test("keep awake shows fresh work and the between-turn grace separately", function()
	local app = open()
	app:set_state(PREFIX .. "holding", true)
	app:set_state(PREFIX .. "working", true)
	app:frames(5)
	expect(app:has('"Keeping this Mac awake while local agents work."')).to_be(true)
	app:set_state(PREFIX .. "working", false)
	app:frames(5)
	expect(app:has('"Work finished. Normal sleep returns in 20 seconds unless work resumes."')).to_be(true)
end)

test("keep awake displays failures and hides the Mac-only switch elsewhere", function()
	local app = open()
	app:set_state(PREFIX .. "problem", "Permission was not granted.")
	app:frames(5)
	expect(app:has('"Permission was not granted."')).to_be(true)
	app:set_state(PREFIX .. "problem", "")
	app:set_state(PREFIX .. "supported", false)
	app:frames(5)
	expect(app:has('role:switch "Keep Mac awake"')).to_be(false)
	expect(app:has('"Available on macOS only."')).to_be(true)
end)
