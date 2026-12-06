-- A dropdown from the keys: rows out of reach passed over, Home, End, typing
-- and Space in a list with no search, and Tab through a panel holding more
-- than its list. On ui/dropdown_keys_fixture.luau.

local function opened(name: string): any
	local app = mount("dropdown_keys_fixture.luau")
	app:resize(1000, 760)
	app:frames(10)
	app:click(`role:button "{name}"`)
	app:frames(10)
	return app
end
-- The line of the first node `sel` matches.
local function line(app: any, sel: string): string
	return string.match(app:tree(sel .. "[1]"), "[^\n]+") or ""
end
local function focused(app: any, sel: string): boolean
	return string.find(line(app, sel), " focused", 1, true) ~= nil
end
-- A tree line's top and height.
local function box(text: string): (number, number)
	local _, y, _, h = string.match(text, "(%-?[%d%.]+),(%-?[%d%.]+) ([%d%.]+)x([%d%.]+)")
	return tonumber(y) :: number, tonumber(h) :: number
end
local function option(name: string): string
	return `role:option ~"{name}"`
end

test("dropdown keys: the arrows pass over rows out of reach, round both ends", function()
	local app = opened("Plain")
	expect(focused(app, option("Alpha"))).to_be(true)
	app:key("ArrowDown")
	app:frames(2)
	expect(focused(app, option("Beta"))).to_be(true)
	app:key("ArrowUp")
	app:key("ArrowUp")
	app:frames(2)
	-- Past Alpha, the action at the end: Away is passed over.
	expect(focused(app, 'role:button "Do it"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("dropdown keys: Home, End, typing and Space in a list with no search", function()
	local app = opened("Plain")
	app:key("End")
	app:frames(2)
	expect(focused(app, 'role:button "Do it"')).to_be(true)
	app:key("Home")
	app:frames(2)
	expect(focused(app, option("Alpha"))).to_be(true)
	app:key("c")
	app:frames(2)
	expect(focused(app, option("Cedar"))).to_be(true)
	local from = os.clock()
	while os.clock() - from < 0.8 do
	end
	-- A space in the middle of a name is part of it.
	for _, k in { "b", "l", "u", "e", "Space", "m" } do
		app:key(k)
	end
	app:frames(2)
	expect(focused(app, option("Blue moon"))).to_be(true)
	expect(app:state("test_plain")).to_be_nil()
	from = os.clock()
	while os.clock() - from < 0.8 do
	end
	app:key("Space")
	app:frames(5)
	expect(app:state("test_plain")).to_be("blue")
	expect(app:error()).to_be_nil()
end)

test("dropdown keys: a row out of reach takes no highlight, and the keys go on from it", function()
	local app = opened("Plain")
	app:hover(option("Gone"))
	app:frames(2)
	expect(string.find(line(app, option("Gone")), "disabled", 1, true) ~= nil).to_be(true)
	app:key("Enter")
	app:frames(3)
	expect(app:state("test_plain")).to_be_nil()
	app:key("ArrowDown")
	app:frames(2)
	expect(focused(app, option("Beta"))).to_be(true)
	app:click(option("Gone"))
	app:frames(3)
	expect(app:state("test_plain")).to_be_nil()
	expect(app:has(option("Beta"))).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("dropdown keys: with rows out of reach, the row the arrows reach is in view", function()
	local app = opened("Searched")
	local field = 'role:textbox "Search rows…"'
	expect(focused(app, field)).to_be(true)
	for _ = 1, 20 do
		app:key("ArrowDown")
	end
	app:frames(3)
	-- A row in three is out of reach: the 21st that can be taken is Row 32,
	-- whole inside the list's window.
	local y, h = box(line(app, 'role:option ~"Row 32"'))
	local top, tall = box(line(app, 'role:listbox "Searched" >> role:scroll'))
	expect(y >= top).to_be(true)
	expect(y + h <= top + tall).to_be(true)
	app:key("Enter")
	app:frames(5)
	expect(app:state("test_searched")).to_be("row-32")
	expect(app:error()).to_be_nil()
end)

test("dropdown keys: Tab goes through a panel holding more than its list, and a plain list closes", function()
	local app = opened("Beside")
	expect(focused(app, option("One"))).to_be(true)
	app:key("Tab")
	app:frames(2)
	expect(focused(app, 'role:switch "Extra switch"')).to_be(true)
	app:key("Space")
	app:frames(2)
	expect(app:state("test_switched")).to_be(true)
	app:key("Tab")
	app:frames(2)
	expect(focused(app, option("One"))).to_be(true)
	app:key("Escape")
	app:frames(5)
	expect(focused(app, 'role:button "Beside"')).to_be(true)

	local plain = opened("Plain")
	plain:key("Tab")
	plain:frames(5)
	expect(string.find(line(plain, option("Alpha")), "hidden", 1, true) ~= nil or not plain:has(option("Alpha"))).to_be(
		true
	)
	expect(focused(plain, 'role:button "Plain"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("dropdown keys: a kept-open panel keeps the keys after a click, folded or not", function()
	local app = opened("Folding")
	expect(app:state("test_opened_out")).to_be(false)
	-- Folded, the arrows open it out, into its search.
	app:key("ArrowDown")
	app:frames(4)
	expect(app:state("test_opened_out")).to_be(true)
	expect(focused(app, 'role:textbox "Search folding…"')).to_be(true)
	-- A pick folds it, the panel staying, and the keys still open it out.
	app:click(option("Three"))
	app:frames(4)
	expect(app:state("test_folding")).to_be("three")
	expect(app:state("test_opened_out")).to_be(false)
	app:key("ArrowUp")
	app:frames(4)
	expect(app:state("test_opened_out")).to_be(true)
	expect(focused(app, 'role:textbox "Search folding…"')).to_be(true)
	-- Escape folds it, and typing then opens it out with what was typed.
	app:key("Escape")
	app:frames(4)
	expect(app:state("test_opened_out")).to_be(false)
	app:key("t")
	app:frames(4)
	expect(app:state("test_opened_out")).to_be(true)
	expect(app:text('role:textbox "Search folding…"')).to_be("t")
	expect(focused(app, 'role:textbox "Search folding…"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("dropdown keys: each row has an id of its own for the search to name", function()
	local app = opened("Searched")
	local id = string.match(line(app, option("Row 3")), "#(dropdown%-%d+%-row%-3)")
	expect(id ~= nil).to_be(true)
	expect(app:count(`#{id}`)).to_be(1)
	expect(app:error()).to_be_nil()
end)
