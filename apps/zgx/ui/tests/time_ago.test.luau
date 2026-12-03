local CLOCK = "ds/status.luau::ds_status_clock"

local function corner(app: any): string
	return app:tree("#shell-sidebar")
end

test("a row's time moves on as the clock does, with nothing else changing", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	local before = corner(app)
	expect(before).to_contain('text "1h"')
	expect(before).to_contain('text "2h"')
	app:set_state(CLOCK, os.time() + 2 * 3600)
	app:frames(5)
	local after = corner(app)
	expect(after).to_contain('text "3h"')
	expect(after).to_contain('text "4h"')
	expect(after:find('text "1h"', 1, true) == nil).to_be(true)
	expect(app:error()).to_be_nil()
end)

local DUE = "ds/status.luau::ds_status_clock_due"

test("the clock moves as a corner would read otherwise, and no sooner", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	local due = app:state(DUE)
	expect(type(due)).to_be("number")
	expect(due > os.time() + 30).to_be(true)
	expect(due <= os.time() + 3600 + 30).to_be(true)
end)

test("corners hours old don't move the clock for most of an hour", function()
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	local at = os.time() + 2 * 3600
	app:set_state(DUE, math.huge)
	app:set_state(CLOCK, at)
	app:frames(5)
	expect(corner(app)).to_contain('text "3h"')
	local due = app:state(DUE)
	expect(due - at >= 30 * 60).to_be(true)
	expect(app:error()).to_be_nil()
end)
