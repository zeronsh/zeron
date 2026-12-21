local PAGE = "#settings-page"
local LABEL = "Send crash and error reports"

local function shows(app: any, scope: string, text: string): boolean
	return app:tree(scope):find(text, 1, true) ~= nil
end

local function asked(app: any, entry: string): boolean
	for _, c in (app:state("settings_stub_calls") :: any) or {} do
		if c == entry then
			return true
		end
	end
	return false
end

local function open(before_open: ((app: any) -> ())?): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:command("settings_stub.sign_in")
	if before_open then
		before_open(app)
	end
	app:command("shell.settings")
	app:frames(20)
	return app
end

test("error reporting defaults on, toggles off, and reverts if saving fails", function()
	local app = open()
	local switch = `{PAGE} >> role:switch "{LABEL}"`
	expect(asked(app, "errors.get")).to_be(true)
	expect(app:tree(switch)).never.to_contain("unchecked")
	expect(shows(app, PAGE, "Automatically send scrubbed crash and error reports to Zeron")).to_be(true)
	app:click(switch)
	app:frames(10)
	expect(asked(app, "errors.set")).to_be(true)
	expect(app:tree(switch)).to_contain("unchecked")
	app:command("settings_stub.refuse_next")
	app:click(switch)
	app:frames(10)
	expect(app:tree(switch)).to_contain("unchecked")
end)

test("error reporting shows env override and locks switch off when disabled by env", function()
	local app = open(function(a)
		a:command("settings_stub.error_reporting_env_disabled")
	end)
	local switch = `{PAGE} >> role:switch "{LABEL}"`
	expect(app:tree(switch)).to_contain("unchecked")
	expect(shows(app, PAGE, "Disabled by ZERON_DISABLE_ERROR_REPORTING.")).to_be(true)
	app:click(switch)
	app:frames(10)
	expect(asked(app, "errors.set")).to_be(false)
	expect(app:tree(switch)).to_contain("unchecked")
end)
