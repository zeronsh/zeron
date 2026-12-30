local PAGE = "#settings-page"
local NAV = "#settings-nav"
local SWITCH = `{PAGE} >> role:switch "Heavier text"`

local function appearance(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:command("settings_stub.sign_in")
	app:command("shell.settings")
	app:frames(20)
	app:click(`{NAV} >> role:tab "Appearance"`)
	app:frames(30)
	app:scroll(PAGE, 200)
	app:frames(10)
	return app
end

local function told(app: any): { string }
	local out = {}
	for _, c in (app:state("settings_stub_calls") :: any) or {} do
		local on = string.match(c, "^appearance%.set_heavier_text:(.+)$")
		if on then
			table.insert(out, on)
		end
	end
	return out
end

test("Appearance: text is thin until Heavier text is on, and the host draws it heavier or thin as it's flipped", function()
	local app = appearance()
	expect(app:has(SWITCH)).to_be(true)
	expect(app:state("settings_heavier_text")).to_be(false)
	local before = #told(app)
	app:click(SWITCH)
	app:frames(10)
	expect(app:state("settings_heavier_text")).to_be(true)
	local said = told(app)
	expect(#said).to_be(before + 1)
	expect(said[#said]).to_be("true")
	app:click(SWITCH)
	app:frames(10)
	expect(app:state("settings_heavier_text")).to_be(false)
	said = told(app)
	expect(#said).to_be(before + 2)
	expect(said[#said]).to_be("false")
end)
