local function settle(app: any)
	app:frames(30)
end

local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(40)
	return app
end

test("the sidebar's project groups wear .project-icon, one each", function()
	local app = open()
	expect(app:count("#shell-sidebar >> .project-icon")).to_be(2)
end)

test("the palette's projects wear .project-icon", function()
	local app = open()
	app:command("shell.palette")
	settle(app)
	app:type('role:textbox ~"Search"', "Atl")
	settle(app)
	expect(app:count("#palette-list >> .project-icon") > 0).to_be(true)
end)

test("a chat's panel shows its project's icon as .project-icon", function()
	local app = open()
	app:click('#shell-sidebar >> role:button "Fix the build"')
	settle(app)
	app:click('#titlebar >> role:button "Panel"')
	settle(app)
	expect(app:count("#panel-home-project >> .project-icon")).to_be(1)
end)
