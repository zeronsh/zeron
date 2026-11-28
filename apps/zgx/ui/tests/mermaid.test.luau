-- the same frame; a click (or Expand) opens the diagram in the lightbox,
-- which offers Save for it; one that
local function open_reply(): any
	local app = mount("mermaid_fixture.luau")
	app:resize(900, 900)
	app:command("test.stub")
	app:frames(4)
	expect(app:error()).to_be_nil()
	return app
end

local function diagrams(app: any): number
	return app:count('role:button "View diagram"')
end

test("a fence still being written is its code, and nothing is drawn until it closes", function()
	local app = open_reply()
	app:command("test.append")
	app:frames(20)
	expect(app:has('~"flowchart TD"')).to_be(true)
	expect(app:has('"Copy code"')).to_be(true)
	expect(app:count('role:button "Show source"')).to_be(0)
	expect(diagrams(app)).to_be(0)
	app:command("test.append")
	app:frames(20)
	expect(diagrams(app)).to_be(0)
	expect(app:state("test_mermaid_calls")).to_be(0)
	app:command("test.append")
	expect(app:wait('role:button "View diagram"', { timeout_ms = 2000 })).to_be(true)
	app:frames(20)
	expect(diagrams(app)).to_be(2)
	expect(app:count('role:button "Show source"')).to_be(2)
	expect(app:state("test_mermaid_calls")).to_be(2)
	expect(app:error()).to_be_nil()
end)

test("Show source and Show diagram swap the diagram and its code in its frame", function()
	local app = open_reply()
	app:command("test.all")
	expect(app:wait('role:button "View diagram"', { timeout_ms = 2000 })).to_be(true)
	app:frames(20)
	expect(diagrams(app)).to_be(2)
	app:click('role:button "Show source"[1]')
	app:frames(10)
	expect(diagrams(app)).to_be(1)
	expect(app:count('role:button "Show diagram"')).to_be(1)
	expect(app:has('~"flowchart TD"')).to_be(true)
	app:click('role:button "Show diagram"')
	app:frames(10)
	expect(diagrams(app)).to_be(2)
	expect(app:count('role:button "Show diagram"')).to_be(0)
	expect(app:state("test_mermaid_calls")).to_be(3)
	expect(app:error()).to_be_nil()
end)

test("a diagram opens in the lightbox, on the fence's fill", function()
	local app = open_reply()
	app:command("test.all")
	expect(app:wait('role:button "View diagram"', { timeout_ms = 2000 })).to_be(true)
	app:frames(20)
	app:click('role:button "View diagram"[1]')
	app:frames(90)
	local open = app:state("ds/lightbox.luau::open")
	expect(open).never.to_be_nil()
	expect(open.items[1].src).to_be("assets/composer/transcript.png")
	expect(open.items[1].name).to_be("Mermaid diagram")
	app:key("Escape")
	app:frames(120)
	expect(app:state("ds/lightbox.luau::open")).to_be_nil()
	expect(app:error()).to_be_nil()
end)

test("Expand opens the drawn diagram in the lightbox, which offers Save", function()
	local app = open_reply()
	app:command("test.all")
	expect(app:wait('role:button "View diagram"', { timeout_ms = 2000 })).to_be(true)
	app:frames(20)
	-- One Expand per drawn diagram (the fence that can't be drawn has none).
	expect(app:count('role:button "Expand diagram"')).to_be(diagrams(app))
	app:click('role:button "Expand diagram"[1]')
	app:frames(90)
	local open = app:state("ds/lightbox.luau::open")
	expect(open).never.to_be_nil()
	expect(open.items[1].name).to_be("Mermaid diagram")
	-- A diagram (its vectors with it) can be saved; the island says so.
	expect(open.items[1].svg).never.to_be_nil()
	-- It shows on a panel of its own fill (rounded as a dialog), not loose.
	expect(open.items[1].bg).to_be("#202022")
	expect(app:has('#reply')).to_be(true)
	expect(app:count('role:button "Save image"')).to_be(1)
	app:key("Escape")
	app:frames(120)
	expect(app:state("ds/lightbox.luau::open")).to_be_nil()
	-- Its source showing, there's nothing to expand.
	app:click('role:button "Show source"[1]')
	app:frames(10)
	expect(app:count('role:button "Expand diagram"')).to_be(diagrams(app))
	expect(app:error()).to_be_nil()
end)

test("diagrams taller than the reply's view open and close with the reply left where it is", function()
	local app = open_reply()
	app:command("test.all")
	expect(app:wait('role:button "View diagram"', { timeout_ms = 2000 })).to_be(true)
	app:frames(20)
	-- A view shorter than a diagram (as a long diagram shows in a reply).
	app:resize(900, 240)
	app:frames(10)
	local function top(n: number): number
		local line = app:tree(`role:button "View diagram"[{n}]`):match("[^\n]+") or ""
		return tonumber(line:match(" %-?[%d.]+,(%-?[%d.]+) ")) :: number
	end
	local function offset(): number
		return top(1)
	end
	-- Each diagram in turn, its top above the view, opened and closed by
	-- the pointer, twice; then the first again: the reply never moves (it
	-- did, back to the diagram closed before, or to show the one opened).
	local function round(n: number)
		app:scroll("role:scroll[1]", top(n) + 120)
		app:frames(20)
		local before = offset()
		expect(top(n) < -60).to_be(true)
		for _ = 1, 2 do
			app:click(`role:button "View diagram"[{n}]`)
			app:frames(90)
			expect(app:state("ds/lightbox.luau::open")).never.to_be_nil()
			expect(offset()).to_be(before)
			app:key("Escape")
			app:frames(120)
			expect(app:state("ds/lightbox.luau::open")).to_be_nil()
			expect(offset()).to_be(before)
		end
	end
	round(1)
	round(2)
	round(1)
	-- Expand pressed on the first (its strip in view: the button takes
	-- focus), then the second opened and closed: the reply stays on it.
	app:scroll("role:scroll[1]", top(1) - 20)
	app:frames(20)
	app:click('role:button "Expand diagram"[1]')
	app:frames(90)
	expect(app:state("ds/lightbox.luau::open")).never.to_be_nil()
	app:key("Escape")
	app:frames(120)
	round(2)
	-- From the keyboard: Tab to a diagram (which shows it), Enter, Escape:
	-- focus back on it, and the reply where Tab left it.
	for _ = 1, 12 do
		if (app:tree('role:button "View diagram"[1]'):match("[^\n]+") or ""):find("focused") then
			break
		end
		app:key("Tab")
		app:frames(4)
	end
	expect(app:tree('role:button "View diagram"[1]'):match("[^\n]+")).to_contain("focused")
	app:frames(20)
	local tabbed = offset()
	app:key("Enter")
	app:frames(90)
	expect(app:state("ds/lightbox.luau::open")).never.to_be_nil()
	app:key("Escape")
	app:frames(120)
	expect(app:state("ds/lightbox.luau::open")).to_be_nil()
	expect(offset()).to_be(tabbed)
	expect(app:tree('role:button "View diagram"[1]'):match("[^\n]+")).to_contain("focused")
	expect(app:error()).to_be_nil()
end)

test("a fence that can't be drawn stays code, with why under it", function()
	local app = open_reply()
	app:command("test.all")
	expect(app:wait('~"Couldn\'t draw this diagram"', { timeout_ms = 2000 })).to_be(true)
	expect(app:has('~"Parse error on line 1"')).to_be(true)
	expect(app:has('~"not a diagram at all"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a fence being written is told from one that has closed", function()
	local app = open_reply()
	expect(app:state("test_mermaid_writing")).to_be("true true false false false")
end)
