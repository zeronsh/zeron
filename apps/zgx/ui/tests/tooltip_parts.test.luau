-- ds/tooltip: a tip's text is shown as it is, braces and all, whether
-- one text or several pieces (`parts`, a session row's facts). On
-- ui/tooltip_parts_fixture.luau.

local function open(): any
	local app = mount("tooltip_parts_fixture.luau")
	app:resize(600, 300)
	app:frames(10)
	return app
end

test("tooltip: one text is literal", function()
	local app = open()
	expect(app:tree("#tip-one")).to_contain('"one {main}"')
	expect(app:error()).to_be_nil()
end)

test("tooltip: each of its parts is literal too", function()
	local app = open()
	local tree = app:tree("#tip-parts")
	expect(tree).to_contain('"branch {main}"')
	expect(tree).to_contain('"2 {files}"')
	expect(app:error()).to_be_nil()
end)
