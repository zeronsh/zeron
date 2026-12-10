local SIDE = "#shell-sidebar"

local function open(command: string): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 1000)
	app:frames(30)
	app:command(command)
	app:frames(20)
	return app
end

local function shows(app: any, scope: string, text: string): boolean
	return app:tree(scope):find(text, 1, true) ~= nil
end

test("local workspace and settings are available at startup", function()
	local app = open("fixture.sessions_loading")
	expect(shows(app, SIDE, "Local")).to_be(true)
	app:command("shell.settings")
	app:frames(20)
	expect(app:state("shell_route_path")).to_be("/settings/general")
end)

test("loading: the sidebar doesn't say there are no sessions", function()
	local app = open("fixture.sessions_loading")
	expect(app:has("#sidebar-empty")).to_be(false)
end)

test("answered with none: the sidebar says so", function()
	local app = open("fixture.no_sessions")
	expect(app:has("#sidebar-empty")).to_be(true)
end)
