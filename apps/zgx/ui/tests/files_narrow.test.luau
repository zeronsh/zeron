local TREE = 288

local function settle(app: any)
	app:frames(60)
end

local function box(app: any, target: string): (number, number)
	local dump: string = app:tree(target)
	local line: string = string.match(dump, "[^\n]+") or ""
	local x, w = string.match(line, " (%-?%d+),%-?%d+ (%d+)x%d+")
	return tonumber(x) or 0, tonumber(w) or 0
end

local function width(app: any, target: string): number
	local _, w = box(app, target)
	return w
end

local function tree_out(app: any): (boolean, number)
	local x, w = box(app, "#files-tree-beside")
	return x + w > 1, x + w
end

local function open(w: number): any
	local app = mount("files_fixture.luau")
	app:resize(w, 700)
	settle(app)
	expect(app:error()).to_be_nil()
	expect(app:wait('role:treeitem "notes.md"', { timeout_ms = 15000 })).to_be(true)
	return app
end

local function pick(app: any, name: string)
	app:click(`role:treeitem "{name}"`)
	settle(app)
end

test("a narrow pane opens a file at its whole width and closes the tree", function()
	local app = open(420)
	local pane = width(app, "#files-pane")
	expect(pane < TREE + 240).to_be(true)
	pick(app, "notes.md")
	local out = tree_out(app)
	expect(`tree out: {out}`).to_be("tree out: false")
	expect(math.abs(width(app, "#file-viewer") - pane) <= 1).to_be(true)
end)

test("a narrow pane's tree opens at the pane's whole width", function()
	local app = open(420)
	local pane = width(app, "#files-pane")
	pick(app, "notes.md")
	app:click('role:button "Toggle File Tree"')
	settle(app)
	local out, shows = tree_out(app)
	expect(out).to_be(true)
	expect(math.abs(shows - pane) <= 1).to_be(true)
	app:click('role:button "Toggle File Tree"')
	settle(app)
	expect((tree_out(app))).to_be(false)
	expect(math.abs(width(app, "#file-viewer") - pane) <= 1).to_be(true)
end)

test("a file chosen from the narrow pane's tree goes back to the file", function()
	local app = open(420)
	local pane = width(app, "#files-pane")
	pick(app, "notes.md")
	app:click('role:button "Toggle File Tree"')
	settle(app)
	pick(app, "code.luau")
	expect(app:wait('role:textbox "code.luau"', { timeout_ms = 15000 })).to_be(true)
	expect((tree_out(app))).to_be(false)
	expect(math.abs(width(app, "#file-viewer") - pane) <= 1).to_be(true)
	app:click('role:button "Toggle File Tree"')
	settle(app)
	pick(app, "code.luau")
	expect((tree_out(app))).to_be(false)
	expect(math.abs(width(app, "#file-viewer") - pane) <= 1).to_be(true)
end)

test("a file's folder breadcrumb reopens the tree and lets another file be chosen", function()
	for _, w in { 420, 600 } do
		local app = open(w)
		pick(app, "notes.md")
		if w == 600 then
			app:click('role:button "Toggle File Tree"')
			settle(app)
		end
		expect((tree_out(app))).to_be(false)
		app:click('role:button "Show proj in the tree"')
		settle(app)
		expect((tree_out(app))).to_be(true)
		pick(app, "zeta.txt")
		expect(app:wait('role:textbox "zeta.txt"', { timeout_ms = 15000 })).to_be(true)
		expect((tree_out(app))).to_be(w == 600)
	end
end)

test("a wide pane keeps the tree beside the file, as before", function()
	local app = open(1000)
	local pane = width(app, "#files-pane")
	pick(app, "notes.md")
	local out, shows = tree_out(app)
	expect(out).to_be(true)
	expect(shows).to_be(TREE)
	expect(math.abs(width(app, "#file-viewer") - (pane - TREE)) <= 1).to_be(true)
	app:click('role:button "Toggle File Tree"')
	settle(app)
	expect((tree_out(app))).to_be(false)
	app:click('role:button "Toggle File Tree"')
	settle(app)
	out, shows = tree_out(app)
	expect(out).to_be(true)
	expect(shows).to_be(TREE)
end)

test("resizing across the width keeps the file, and brings the tree back beside it", function()
	local app = open(1000)
	pick(app, "notes.md")
	expect((tree_out(app))).to_be(true)
	app:resize(420, 700)
	settle(app)
	local pane = width(app, "#files-pane")
	expect((tree_out(app))).to_be(false)
	expect(math.abs(width(app, "#file-viewer") - pane) <= 1).to_be(true)
	expect(app:has('#file-viewer >> "notes.md"')).to_be(true)
	app:click('role:button "Toggle File Tree"')
	settle(app)
	app:resize(1000, 700)
	settle(app)
	local out, shows = tree_out(app)
	expect(out).to_be(true)
	expect(shows).to_be(TREE)
	expect(app:has('#file-viewer >> "notes.md"')).to_be(true)
	app:resize(420, 700)
	settle(app)
	expect((tree_out(app))).to_be(false)
	app:resize(1000, 700)
	settle(app)
	app:click('role:button "Toggle File Tree"')
	settle(app)
	expect((tree_out(app))).to_be(false)
	app:resize(420, 700)
	settle(app)
	app:resize(1000, 700)
	settle(app)
	expect((tree_out(app))).to_be(false)
end)
