-- Reload Zeron replaced the app whenever a short query (a file looked for in
-- an empty folder) left it on top and Enter came: a deliberate item runs on
-- Enter only once picked or named.

local function open(): any
	local app = mount("command_palette_deliberate_fixture.luau")
	app:resize(900, 600)
	app:frames(10)
	expect(app:error()).to_be_nil()
	return app
end

local function runs(app: any): string
	return table.concat((app:state("deliberate_runs") :: any) or {}, ",")
end

test("a short query that leaves a deliberate item on top doesn't run it on Enter", function()
	local app = open()
	app:type("role:textbox", "re")
	app:frames(5)
	expect(app:has(`role:option "Reload Zeron"`)).to_be(true)
	app:key("Enter")
	app:frames(5)
	expect(runs(app)).to_be("")
	expect(app:state("test_palette_open")).to_be(true)
end)

test("picked with the arrow keys, Enter runs it", function()
	local app = open()
	app:type("role:textbox", "re")
	app:frames(5)
	app:key("ArrowDown")
	app:frames(2)
	app:key("ArrowUp")
	app:frames(2)
	app:key("Enter")
	app:frames(5)
	expect(runs(app)).to_be("reload")
end)

test("a word of its name typed, Enter runs it", function()
	for _, word in { "reload", "relaunch", "restart", "reload zeron" } do
		local app = open()
		app:type("role:textbox", word)
		app:frames(5)
		app:key("Enter")
		app:frames(5)
		expect(runs(app)).to_be("reload")
	end
end)

test("everything else still runs on Enter from a short query", function()
	local app = open()
	app:type("role:textbox", "op")
	app:frames(5)
	app:key("Enter")
	app:frames(5)
	expect(runs(app)).to_be("open")
end)
