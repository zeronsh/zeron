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

test("a folder joining the stack leaves the one there the same node", function()
	local app = mount("tree_fixture.luau")
	app:resize(400, 500)
	settle(app)
	app:set_state("test_tree_offset", 900)
	settle(app)
	local alpha = node(app, "button", "Go to alpha")
	expect(alpha).never.to_be_nil()
	expect(node(app, "button", "Go to beta")).to_be_nil()
	app:set_state("test_tree_offset", 30)
	settle(app)
	expect(node(app, "button", "Go to beta")).never.to_be_nil()
	expect(`alpha @{node(app, "button", "Go to alpha")}`).to_be(`alpha @{alpha}`)
	app:set_state("test_tree_offset", 900)
	settle(app)
	expect(node(app, "button", "Go to beta")).to_be_nil()
	expect(`alpha @{node(app, "button", "Go to alpha")}`).to_be(`alpha @{alpha}`)
end)

test("the note keeps its node as a name is typed", function()
	local app = mount("tree_fixture.luau")
	app:resize(400, 500)
	app:set_state("test_tree_offset", 0)
	settle(app)
	app:click('role:treeitem "b05.txt"')
	app:frames(5)
	app:key("b")
	app:frames(2)
	local first = node(app, "text", "b")
	expect(first).never.to_be_nil()
	app:key("1")
	app:frames(2)
	expect(`note @{node(app, "text", "b1")}`).to_be(`note @{first}`)
end)
