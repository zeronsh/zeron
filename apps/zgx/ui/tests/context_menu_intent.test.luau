-- A context menu's submenus and the pointer on its way to them (ds/safe_triangle),
-- and the keys meeting a submenu the pointer opened. On
-- ui/context_menu_fixture.luau: Copy, Move to and Sleep one under another.

-- A row's glyph (at its start) and chevron (at its end): the pointer goes
-- from one row's start to the next one's end, as a diagonal does.
local function start_of(row: string): string
	return `role:menuitem "{row}" >> role:img[1]`
end
local function end_of(row: string): string
	return `role:menuitem "{row}" >> role:img[3]`
end

local function opened(): any
	local app = mount("context_menu_fixture.luau")
	app:resize(900, 700)
	app:frames(5)
	app:right_click("#menu-target")
	app:frames(5)
	return app
end

-- Whether what's named shows (a closed submenu's rows stay in the tree,
-- hidden).
local function showing(app: any, sel: string): boolean
	if not app:has(sel) then
		return false
	end
	local first = string.match(app:tree(sel .. "[1]"), "[^\n]+") or ""
	return string.find(first, " hidden", 1, true) == nil
end
local function focused(app: any, row: string): boolean
	local first = string.match(app:tree(`role:menuitem "{row}"[1]`), "[^\n]+") or ""
	return string.find(first, " focused", 1, true) ~= nil
end

local LINK, INBOX, HOUR = 'role:menuitem "Link"', 'role:menuitem "Inbox"', 'role:menuitem "An hour"'

test("context menu: Copy stays open as the pointer crosses Move to on its way there", function()
	local app = opened()
	app:hover(start_of("Copy"))
	app:frames(2)
	expect(showing(app, LINK)).to_be(true)
	app:hover(end_of("Move to"))
	for _ = 1, 6 do
		app:frames(1)
		expect(showing(app, LINK)).to_be(true)
		expect(showing(app, INBOX)).to_be(false)
	end
	-- Reached, it stays, however long the pointer rests there.
	app:hover('role:menuitem "Summary"')
	app:frames(40)
	expect(showing(app, LINK)).to_be(true)
	expect(showing(app, INBOX)).to_be(false)
	app:click('role:menuitem "Summary"')
	app:frames(20)
	expect(app:state("test_chosen")).to_be("Summary")
	expect(app:error()).to_be_nil()
end)

test("context menu: resting 300 ms on the row crossed hands over to it", function()
	local app = opened()
	app:hover(start_of("Copy"))
	app:frames(2)
	app:hover(end_of("Move to"))
	app:frames(12)
	expect(showing(app, LINK)).to_be(true)
	app:frames(10)
	expect(showing(app, LINK)).to_be(false)
	expect(showing(app, INBOX)).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: straight down, not heading for the submenu, the next row takes over at once", function()
	local app = opened()
	app:hover(start_of("Copy"))
	app:frames(2)
	app:hover(start_of("Move to"))
	app:frames(1)
	expect(showing(app, LINK)).to_be(false)
	expect(showing(app, INBOX)).to_be(true)
	app:hover(start_of("Sleep"))
	app:frames(1)
	expect(showing(app, INBOX)).to_be(false)
	expect(showing(app, HOUR)).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: a plain row crossed on the way holds too, and takes over when rested on", function()
	local app = opened()
	app:hover(start_of("Sleep"))
	app:frames(2)
	expect(showing(app, HOUR)).to_be(true)
	app:hover('role:menuitem "Stop waiting" >> role:img[2]')
	app:frames(3)
	expect(showing(app, HOUR)).to_be(true)
	app:frames(20)
	expect(showing(app, HOUR)).to_be(false)
	expect(focused(app, "Stop waiting")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: resting on a row out of reach closes the submenu, and lights nothing", function()
	local app = opened()
	app:hover(start_of("Sleep"))
	app:frames(2)
	expect(showing(app, HOUR)).to_be(true)
	app:hover('role:menuitem "Locked"')
	app:frames(25)
	expect(showing(app, HOUR)).to_be(false)
	expect(focused(app, "Locked")).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("context menu: Escape closes the submenu the pointer opened, and only it", function()
	local app = opened()
	app:hover(start_of("Copy"))
	app:frames(2)
	app:key("Escape")
	app:frames(3)
	expect(showing(app, LINK)).to_be(false)
	expect(showing(app, 'role:menuitem "Rename"')).to_be(true)
	expect(focused(app, "Copy")).to_be(true)
	-- A move on the row doesn't bring it straight back.
	app:hover('role:menuitem "Copy" >> role:img[2]')
	app:frames(3)
	expect(showing(app, LINK)).to_be(false)
	app:key("Escape")
	app:frames(3)
	expect(showing(app, 'role:menuitem "Rename"')).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("context menu: the keys go into a submenu the pointer opened, and back", function()
	local app = opened()
	app:hover(start_of("Copy"))
	app:frames(2)
	expect(focused(app, "Copy")).to_be(true)
	app:key("ArrowRight")
	app:frames(2)
	expect(focused(app, "Link")).to_be(true)
	app:key("ArrowLeft")
	app:frames(2)
	expect(showing(app, LINK)).to_be(false)
	expect(focused(app, "Copy")).to_be(true)
	-- Enter goes in as well.
	app:hover(start_of("Move to"))
	app:frames(2)
	app:key("Enter")
	app:frames(2)
	expect(focused(app, "Inbox")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: arrowing off a row closes the submenu the pointer opened there", function()
	local app = opened()
	app:hover(start_of("Copy"))
	app:frames(2)
	app:key("ArrowDown")
	app:frames(2)
	expect(focused(app, "Move to")).to_be(true)
	expect(showing(app, LINK)).to_be(false)
	expect(app:error()).to_be_nil()
end)

test("context menu: → opens a closed submenu from the keys, focus inside", function()
	local app = opened()
	app:key("ArrowDown")
	app:key("ArrowDown")
	app:frames(2)
	expect(focused(app, "Copy")).to_be(true)
	app:key("ArrowRight")
	app:frames(3)
	expect(showing(app, LINK)).to_be(true)
	expect(focused(app, "Link")).to_be(true)
	app:key("Escape")
	app:frames(3)
	expect(showing(app, LINK)).to_be(false)
	expect(focused(app, "Copy")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: right to left, the arrows are mirrored", function()
	local app = mount("context_menu_fixture.luau")
	app:resize(900, 700)
	app:set_state("test_dir", "rtl")
	app:frames(5)
	app:right_click("#menu-target")
	app:frames(5)
	app:key("ArrowDown")
	app:key("ArrowDown")
	app:frames(2)
	expect(focused(app, "Copy")).to_be(true)
	-- → is back there, and opens nothing.
	app:key("ArrowRight")
	app:frames(3)
	expect(showing(app, LINK)).to_be(false)
	app:key("ArrowLeft")
	app:frames(3)
	expect(focused(app, "Link")).to_be(true)
	app:key("ArrowRight")
	app:frames(3)
	expect(showing(app, LINK)).to_be(false)
	expect(focused(app, "Copy")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: a space while typing a name is part of it, and runs nothing", function()
	local app = opened()
	for _, k in { "s", "t", "o", "p", " ", "w" } do
		app:key(if k == " " then "Space" else k)
	end
	app:frames(2)
	expect(focused(app, "Stop waiting")).to_be(true)
	expect(app:state("test_chosen")).to_be("")
	expect(showing(app, 'role:menuitem "Rename"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("context menu: the armed row still asks once more, and a second press does it", function()
	local app = opened()
	for _ = 1, 6 do
		app:key("ArrowDown")
	end
	app:frames(2)
	app:key("Enter")
	app:frames(30)
	expect(app:state("test_chosen")).to_be("")
	-- (The double-click guard reads the wall clock, which frames don't move.)
	local from = os.clock()
	while os.clock() - from < 0.32 do
	end
	app:key("Enter")
	app:frames(20)
	expect(app:state("test_chosen")).to_be("Delete")
	expect(app:error()).to_be_nil()
end)
