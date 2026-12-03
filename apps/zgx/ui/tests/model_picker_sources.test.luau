local function settle(app: any)
	app:frames(30)
end

local function open(app: any)
	app:click('role:button "Model"')
	settle(app)
	app:click(".folded")
	settle(app)
end

local function box(app: any, row: string, text: string): { x: number, y: number, w: number, h: number }?
	local inside = false
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(` option "{row}"`, 1, true) then
			inside = true
		elseif inside and line:find(" option ", 1, true) then
			return nil
		elseif inside and line:find(` text "{text}"`, 1, true) then
			local x, y, w, h = line:match("(%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x([%d%.]+)")
			return { x = tonumber(x) :: number, y = tonumber(y) :: number, w = tonumber(w) :: number, h = tonumber(h) :: number }
		end
	end
	return nil
end
local function row_box(app: any, row: string): { x: number, w: number }
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(` option "{row}"`, 1, true) then
			local x, _, w = line:match("(%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x")
			return { x = tonumber(x) :: number, w = tonumber(w) :: number }
		end
	end
	return { x = -1, w = -1 }
end

local LONG = "GPT-5.5 Codex Max Preview Extended Context"

test("every model an agent names a provider for says it, and only those", function()
	local app = mount("picker_sources_fixture.luau")
	app:resize(600, 700)
	settle(app)
	open(app)
	expect(app:has('role:option "GPT-5.5 Codex" >> "Codex"')).to_be(true)
	expect(app:has('role:option "GPT-5.5 OpenCode" >> "OpenCode"')).to_be(true)
	expect(app:has('role:option "GPT-5.5 mini Codex" >> "Codex"')).to_be(true)
	expect(app:has('role:option "Big Pickle OpenCode" >> "OpenCode"')).to_be(true)
	local name = box(app, "GPT-5.5 Codex", "GPT-5.5") :: any
	local hint = box(app, "GPT-5.5 Codex", "Codex") :: any
	expect(name).never.to_be_nil()
	expect(hint).never.to_be_nil()
	expect(hint.y).to_be(name.y)
	expect(hint.h).to_be(name.h)
	expect(hint.x - (name.x + name.w)).to_be(8)

	app:click('role:tab "Claude"')
	settle(app)
	expect(app:has('role:option "GPT-5.5"')).to_be(true)
	expect(app:has('role:option "Opus"')).to_be(true)

	app:set_state("test_picker_favorites", { ["pi/openai-codex/gpt-5.5"] = true, ["pi/opencode/big-pickle"] = true })
	app:click('role:tab "Starred"')
	settle(app)
	expect(app:has('role:option "GPT-5.5 Codex" >> "Codex"')).to_be(true)
	expect(app:has('role:option "Big Pickle OpenCode" >> "OpenCode"')).to_be(true)

	local models = app:state("test_picker_models") :: { any }
	local kept = {}
	for _, m in models do
		if not (m.provider and m.provider.id == "opencode") then
			table.insert(kept, m)
		end
	end
	app:set_state("test_picker_models", kept)
	settle(app)
	expect(app:has('role:option "GPT-5.5 Codex" >> "Codex"')).to_be(true)
	expect(app:has('role:option ~"OpenCode"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("a search finds models by their provider, and says it on each row", function()
	local app = mount("picker_sources_fixture.luau")
	app:resize(600, 700)
	settle(app)
	open(app)
	app:type('role:textbox "Search"', "opencode")
	settle(app)
	expect(app:has('role:option "GPT-5.5 OpenCode" >> "OpenCode"')).to_be(true)
	expect(app:has('role:option "Big Pickle OpenCode" >> "OpenCode"')).to_be(true)
	expect(app:has(`role:option "{LONG} OpenCode"`)).to_be(true)
	expect(app:has('role:option ~"GPT-5.5 mini"')).to_be(false)
	expect(app:has('role:option "GPT-5.5 Codex"')).to_be(false)
	expect(app:has(`role:option "{LONG} Codex"`)).to_be(false)

	app:fill('role:textbox "Search"', "gpt-5.5 codex")
	settle(app)
	expect(app:has('role:option "GPT-5.5 Codex"')).to_be(true)
	expect(app:has('role:option "GPT-5.5 OpenCode"')).to_be(false)

	app:fill('role:textbox "Search"', "pickle")
	settle(app)
	expect(app:has('role:option "Big Pickle OpenCode" >> "OpenCode"')).to_be(true)

	app:fill('role:textbox "Search"', "pen")
	settle(app)
	expect(app:count("role:option")).to_be(0)
	app:fill('role:textbox "Search"', "code")
	settle(app)
	expect(app:has('role:option "Big Pickle OpenCode"')).to_be(true)

	app:click('role:tab "Claude"')
	app:fill('role:textbox "Search"', "codex")
	settle(app)
	expect(app:count("role:option")).to_be(0)
	expect(app:error()).to_be(nil)
end)

test("a line past its row fades at its right edge, and glides to its end while highlighted", function()
	local app = mount("picker_sources_fixture.luau")
	app:resize(600, 700)
	settle(app)
	open(app)
	local row = `{LONG} Codex`
	local function ends(): (number, number)
		local r = row_box(app, row)
		local hint = box(app, row, "Codex") :: any
		return hint.x + hint.w, r.x + r.w
	end
	local hint_end, row_end = ends()
	expect(hint_end > row_end).to_be(true)
	app:hover(`role:option "{row}"`)
	app:frames(240)
	hint_end, row_end = ends()
	expect(hint_end <= row_end).to_be(true)
	app:hover('role:option "GPT-5.5 Codex"')
	app:frames(30)
	hint_end, row_end = ends()
	expect(hint_end > row_end).to_be(true)
	app:set_state("motion_reduce", true)
	app:hover(`role:option "{row}"`)
	app:frames(240)
	hint_end, row_end = ends()
	expect(hint_end > row_end).to_be(true)
	local short = box(app, "GPT-5.5 Codex", "Codex") :: any
	app:set_state("motion_reduce", false)
	app:hover('role:option "GPT-5.5 Codex"')
	app:frames(240)
	expect((box(app, "GPT-5.5 Codex", "Codex") :: any).x).to_be(short.x)
	expect(app:error()).to_be(nil)
end)

test("the keys pick a namesake by its provider", function()
	local app = mount("picker_sources_fixture.luau")
	app:resize(600, 700)
	settle(app)
	open(app)
	app:type('role:textbox "Search"', "opencode")
	settle(app)
	app:key("Enter")
	settle(app)
	expect(app:state("test_picker_model")).to_be("pi/opencode/gpt-5.5")
	if not app:has('role:option ~"GPT-5.5"') then
		app:click('role:button "Model"')
		settle(app)
	end
	expect(app:has('role:option "GPT-5.5 OpenCode" >> "OpenCode"')).to_be(true)
	app:click(".folded")
	settle(app)
	app:key("ArrowDown")
	app:key("Enter")
	settle(app)
	expect(app:state("test_picker_model")).to_be("pi/openai-codex/gpt-5.5-mini")
	expect(app:error()).to_be(nil)
end)

test("a row gains its provider in place as the catalog names it", function()
	local app = mount("picker_sources_fixture.luau")
	app:resize(600, 700)
	local models = app:state("test_picker_models") :: { any }
	local bare = {}
	for _, m in models do
		local c = table.clone(m)
		c.provider = nil
		table.insert(bare, c)
	end
	app:set_state("test_picker_models", bare)
	settle(app)
	open(app)
	expect(app:has('role:option "GPT-5.5"')).to_be(true)
	expect(app:has('role:option ~"GPT-5.5" >> "Codex"')).to_be(false)
	app:set_state("test_picker_models", models)
	settle(app)
	expect(app:has('role:option "GPT-5.5 Codex" >> "Codex"')).to_be(true)
	expect(app:has('role:option "GPT-5.5 OpenCode" >> "OpenCode"')).to_be(true)
	expect(app:has('role:option "Big Pickle OpenCode" >> "OpenCode"')).to_be(true)
	expect(app:error()).to_be(nil)
end)
