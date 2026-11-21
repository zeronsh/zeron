-- The composer's Work in panel: its rows opening their choices beside it as
-- the pointer reaches them, the pointer on its way to one keeping it open
-- (ds/safe_triangle), and the keys through all of it. On
-- ui/composer_place_fixture.luau.

local DEVICE, PROJECT = 'role:menuitem "Device"', 'role:menuitem "Project"'
local DEVICES, PROJECTS = '"Search devices…"', '"Search projects…"'
local BRANCHES = 'role:textbox "Search branches…"'

local function opened(): any
	local app = mount("composer_place_fixture.luau")
	app:resize(1000, 800)
	app:frames(20)
	app:set_state("test_place_devices", {
		{ value = "fedora", label = "fedora", you = true },
		{ value = "mac", label = "Mac" },
	})
	app:set_state("test_place_device", "fedora")
	app:frames(20)
	app:click('role:button "Branch"')
	app:frames(20)
	return app
end
local function line(app: any, sel: string): string
	return string.match(app:tree(sel .. "[1]"), "[^\n]+") or ""
end
local function showing(app: any, sel: string): boolean
	return app:has(sel) and string.find(line(app, sel), " hidden", 1, true) == nil
end
local function focused(app: any, sel: string): boolean
	return string.find(line(app, sel), " focused", 1, true) ~= nil
end
-- A row's chevron, at its end: from the middle of the row above, a diagonal
-- toward what that row opened.
local function end_of(app: any, row: string): string
	local glyphs = `{row} >> role:img`
	return `{glyphs}[{app:count(glyphs)}]`
end

test("where: Device stays open as the pointer crosses Project on its way there", function()
	local app = opened()
	app:hover(DEVICE)
	app:frames(2)
	expect(showing(app, DEVICES)).to_be(true)
	app:hover(end_of(app, PROJECT))
	for _ = 1, 6 do
		app:frames(1)
		expect(showing(app, DEVICES)).to_be(true)
		expect(showing(app, PROJECTS)).to_be(false)
	end
	-- Reached, it stays, and a choice there is taken.
	app:hover('role:option ~"Mac"')
	app:frames(40)
	expect(showing(app, DEVICES)).to_be(true)
	app:click('role:option ~"Mac"')
	app:frames(20)
	expect(app:state("test_place_device")).to_be("mac")
	expect(app:error()).to_be_nil()
end)

test("where: resting 300 ms on Project hands over to it", function()
	local app = opened()
	app:hover(DEVICE)
	app:frames(2)
	app:hover(end_of(app, PROJECT))
	app:frames(12)
	expect(showing(app, DEVICES)).to_be(true)
	app:frames(10)
	expect(showing(app, DEVICES)).to_be(false)
	expect(showing(app, PROJECTS)).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("where: a submenu the pointer opens leaves the keys in the branch search", function()
	local app = opened()
	expect(focused(app, BRANCHES)).to_be(true)
	app:hover(DEVICE)
	app:frames(3)
	expect(showing(app, DEVICES)).to_be(true)
	expect(focused(app, BRANCHES)).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("where: a submenu being typed in stays open when the pointer leaves it", function()
	local app = opened()
	app:hover(PROJECT)
	app:frames(3)
	app:click('role:textbox "Search projects…"')
	app:frames(3)
	app:hover('"Work in"')
	app:frames(25)
	expect(showing(app, PROJECTS)).to_be(true)
	expect(focused(app, 'role:textbox "Search projects…"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("where: Tab reaches its rows, → goes in, ← comes back, the panel staying", function()
	local app = opened()
	-- From the search, round to the first row.
	local reached = false
	for _ = 1, 6 do
		app:key("Tab")
		app:frames(1)
		if focused(app, DEVICE) then
			reached = true
			break
		end
	end
	expect(reached).to_be(true)
	expect(showing(app, BRANCHES)).to_be(true)
	app:key("ArrowRight")
	app:frames(4)
	expect(showing(app, DEVICES)).to_be(true)
	expect(focused(app, 'role:textbox "Search devices…"')).to_be(true)
	app:key("ArrowLeft")
	app:frames(4)
	expect(showing(app, DEVICES)).to_be(false)
	expect(focused(app, DEVICE)).to_be(true)
	expect(showing(app, BRANCHES)).to_be(true)
	expect(app:error()).to_be_nil()
end)
