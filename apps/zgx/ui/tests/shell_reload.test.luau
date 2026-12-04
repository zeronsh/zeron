local function calls(app: any): { string }
	return (app:state("settings_stub_calls") :: any) or {}
end

local function asked(app: any, entry: string): boolean
	return table.find(calls(app), entry) ~= nil
end

local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	return app
end

local function search(app: any, text: string)
	if app:state("shell_palette_open") ~= true then
		app:command("shell.palette")
		app:frames(20)
	end
	app:fill('role:textbox "Search"', text)
	app:frames(30)
end

test("the palette finds Reload Zeron by reload, restart and relaunch", function()
	local app = open()
	search(app, "reload")
	expect(app:has('#palette-list >> role:option "Reload Zeron"')).to_be(true)
	expect(app:has('#palette-list >> role:option "Reload interface"')).to_be(true)
	for _, word in { "restart", "relaunch" } do
		search(app, word)
		expect(app:has('#palette-list >> role:option "Reload Zeron"')).to_be(true)
	end
end)

test("picking Reload Zeron asks the host to relaunch the app", function()
	local app = open()
	search(app, "Reload Zeron")
	expect(asked(app, "app.relaunch")).to_be(false)
	app:click('#palette-list >> role:option "Reload Zeron"')
	app:frames(20)
	expect(asked(app, "app.relaunch")).to_be(true)
	expect(asked(app, "app.reload_interface")).to_be(false)
end)

test("picking Reload interface asks the host to reload the scripts, not the app", function()
	local app = open()
	search(app, "Reload interface")
	app:click('#palette-list >> role:option "Reload interface"')
	app:frames(20)
	expect(asked(app, "app.reload_interface")).to_be(true)
	expect(asked(app, "app.relaunch")).to_be(false)
end)

test("each is a command of its own (zgx inspect command, a key Settings gives it)", function()
	local app = open()
	app:command("shell.reload")
	app:frames(5)
	expect(asked(app, "app.relaunch")).to_be(true)
	app:command("shell.reload_interface")
	app:frames(5)
	expect(asked(app, "app.reload_interface")).to_be(true)
end)

test("the palette finds Refresh models by refresh, reload and models", function()
	local app = open()
	for _, word in { "refresh", "reload", "models" } do
		search(app, word)
		expect(app:has('#palette-list >> role:option "Refresh models"')).to_be(true)
	end
end)

test("picking Refresh models asks the host for every agent's models again, past their caches", function()
	local app = open()
	search(app, "Refresh models")
	expect(asked(app, "chat.refresh_models")).to_be(false)
	app:click('#palette-list >> role:option "Refresh models"')
	app:frames(20)
	expect(asked(app, "chat.refresh_models")).to_be(true)
	expect(asked(app, "app.relaunch")).to_be(false)
	expect(asked(app, "app.reload_interface")).to_be(false)
	expect(app:has('"Models refreshed"')).to_be(true)
end)

test("Refresh models is a command of its own too", function()
	local app = open()
	app:command("shell.refresh_models")
	app:frames(5)
	expect(asked(app, "chat.refresh_models")).to_be(true)
end)
