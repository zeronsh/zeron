local function node(app: any, kind: string, label: string): string?
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(` {kind} "{label}"`, 1, true) then
			return line:match("@(%d+)")
		end
	end
	return nil
end

local function settle(app: any)
	app:frames(30)
end

local function same(app: any, kind: string, label: string, was: string?)
	expect(`{label} @{node(app, kind, label)}`).to_be(`{label} @{was}`)
end

test("a colour scheme chosen keeps the step and its picker", function()
	local app = mount("demo_fixture.luau")
	app:resize(1000, 760)
	settle(app)
	local group = node(app, "radiogroup", "Color scheme")
	local dark = node(app, "radio", "Dark")
	local accent = node(app, "radio", "Orange")
	expect(dark).never.to_be_nil()
	app:click('role:radio "Dark"')
	settle(app)
	same(app, "radiogroup", "Color scheme", group)
	same(app, "radio", "Dark", dark)
	same(app, "radio", "Orange", accent)
	expect(app:tree():find('radio "Dark" [^\n]* checked') ~= nil).to_be(true)
end)

test("a search keeps the rows it still finds", function()
	local app = mount("demo_fixture.luau")
	app:resize(1000, 760)
	app:set_state("test_demo", "members")
	settle(app)
	local theo = node(app, "text", "Theo Lindqvist")
	expect(theo).never.to_be_nil()
	app:type('role:textbox "Find someone"', "t")
	settle(app)
	same(app, "text", "Theo Lindqvist", theo)
	app:type('role:textbox "Find someone"', "h")
	settle(app)
	same(app, "text", "Theo Lindqvist", theo)
	expect(node(app, "text", "Priya Raman")).to_be_nil()

	app:set_state("test_demo", "plugins")
	settle(app)
	local focus = node(app, "text", "Focus")
	expect(focus).never.to_be_nil()
	app:type('role:textbox "Search plugins"', "f")
	settle(app)
	same(app, "text", "Focus", focus)
end)
