-- The gallery as a styleguide (styleguide/): every page is in one chapter,
-- every page builds in both themes and both materials, the find field
-- narrows the contents and Enter opens what it finds, and a chapter folds.
local PARTS = require("@styleguide/chapters")

-- Every page the chapters name, in order.
local function ids(): { string }
	local out: { string } = {}
	for _, part in PARTS do
		for _, chapter in part.chapters do
			for _, id in chapter.pages do
				table.insert(out, id)
			end
		end
	end
	return out
end

-- Whether a node is there and shown (a folded chapter keeps its rows,
-- hidden).
local function visible(app: any, target: string): boolean
	if not app:has(target) then
		return false
	end
	local first = string.match(app:tree(target), "^[^\n]*") or ""
	return string.find(first, " hidden", 1, true) == nil
end

local function open(): any
	local app = mount("gallery.luau")
	app:set_state("styleguide_folded", {})
	app:set_state("styleguide_query", "")
	app:set_state("styleguide_finding", false)
	app:resize(1400, 2800)
	app:frames(30)
	return app
end

test("every page is in exactly one chapter", function()
	local app = open()
	expect(app:has("#chapter-unsorted")).to_be(false)
	local seen: { [string]: boolean } = {}
	for _, id in ids() do
		expect(seen[id]).to_be_nil()
		seen[id] = true
		expect(app:has(`#page-{id}`)).to_be(true)
	end
end)

test("every page builds, in dark and light, frosted and opaque", function()
	local app = open()
	for _, theme in { "Dark", "Light" } do
		app:click(`role:radiogroup "Theme" >> role:radio "{theme}"`)
		for _, material in { "Frosted", "Opaque" } do
			app:click(`role:radiogroup "Window" >> role:radio "{material}"`)
			app:frames(2)
			for _, id in ids() do
				app:set_state("page", id)
				app:frames(2)
				expect(app:state("page")).to_be(id)
				expect(app:error()).to_be_nil()
			end
		end
	end
end)

test("the find field narrows the contents, and Enter opens what it finds", function()
	local app = open()
	expect(app:has("#styleguide-find")).to_be(true)
	app:command("styleguide.find")
	app:frames(10)
	app:type('role:textbox "Find a page"', "segm")
	app:frames(4)
	expect(app:has("#page-segmented")).to_be(true)
	expect(app:has("#page-buttons")).to_be(false)
	app:key("Enter")
	app:frames(10)
	expect(app:state("page")).to_be("segmented")
	app:fill('role:textbox "Find a page"', "")
	app:frames(4)
	expect(app:has("#page-buttons")).to_be(true)
end)

test("a chapter folds its pages away and back", function()
	local app = open()
	app:click("#chapter-primitives")
	app:frames(40)
	expect(visible(app, "#page-buttons")).to_be(false)
	expect(visible(app, "#page-colour")).to_be(true)
	app:click("#chapter-primitives")
	app:frames(40)
	expect(visible(app, "#page-buttons")).to_be(true)
end)

test("the page shown opens its folded chapter", function()
	local app = open()
	app:click("#chapter-primitives")
	app:frames(40)
	expect(visible(app, "#page-segmented")).to_be(false)
	app:set_state("page", "segmented")
	app:frames(10)
	expect(visible(app, "#page-segmented")).to_be(true)
end)

test("Toggle sidebar (⌘B) folds the sidebar away and back", function()
	local app = open()
	app:command("styleguide.toggle_sidebar")
	app:frames(40)
	expect(app:state("styleguide_collapsed")).to_be(true)
	expect(visible(app, "#styleguide-sidebar")).to_be(false)
	app:command("styleguide.toggle_sidebar")
	app:frames(40)
	expect(app:state("styleguide_collapsed")).to_be(false)
	expect(visible(app, "#styleguide-sidebar")).to_be(true)
end)

-- What sticks out past the page's right edge, or past its cell in a state
-- grid, on the page shown: a line of the tree for each.
local function past(app: any): { string }
	local lines: { string } = {}
	for line in string.gmatch(app:tree("#page-body"), "[^\n]+") do
		table.insert(lines, line)
	end
	local function box(line: string): (number?, number?)
		local x, w = string.match(line, " (%-?[%d.]+),%-?[%d.]+ ([%d.]+)x[%d.]+")
		return tonumber(x), tonumber(w)
	end
	local bx, bw = box(lines[1])
	local out: { string } = {}
	-- (A state grid scrolls sideways: past the page is fine inside one.)
	local grid_depth: number? = nil
	for i, line in lines do
		local x, w = box(line)
		local depth = #(string.match(line, "^ *") :: string)
		if grid_depth and depth <= grid_depth then
			grid_depth = nil
		end
		if not grid_depth and string.find(line, "#matrix-grid", 1, true) then
			grid_depth = depth
		end
		if not grid_depth and x and w and bx and bw and x + w > bx + bw + 1 then
			table.insert(out, line)
		end
		local next_line = lines[i + 1]
		if string.find(line, "#matrix-cell", 1, true) and next_line then
			local deeper = #(string.match(next_line, "^ *") :: string) > #(string.match(line, "^ *") :: string)
			local kx, kw = box(next_line)
			if deeper and x and w and kx and kw and kx + kw > x + w + 1 then
				table.insert(out, next_line)
			end
		end
	end
	return out
end

test("the design system's pages fit, at 1200 and 1440 wide", function()
	local app = open()
	for _, width in { 1200, 1440 } do
		app:resize(width, 4000)
		app:frames(40)
		for _, chapter in PARTS[1].chapters do
			if chapter.id ~= "patterns" then
				for _, id in chapter.pages do
					app:set_state("page", id)
					app:frames(40)
					local over = past(app)
					expect(`{id} at {width}: {#over}{if over[1] then " " .. over[1] else ""}`).to_be(
						`{id} at {width}: 0`
					)
				end
			end
		end
	end
end)

-- The Screens chapter shows the app: each page renders the app's own screen
-- module on a fake app (marked `real-screen` by demos/example_kit.real and
-- styleguide/fixtures/setup). Drawn for now: the intro, a scene the host and
-- the engine drive, shown as stills round its real pill; and the git
-- journey, whose real pages are plugins (plugins-builtin/git, github), which
-- need the plugin runtime and the host's git service.
local DRAWN = { ex_way_in = true, ex_git_commit = true, ex_git_pr = true, ex_git_review = true, ex_git_merge = true }

test("every Screens page shows the app's own screen", function()
	local app = open()
	app:resize(1400, 1400)
	for _, part in PARTS do
		for _, chapter in part.chapters do
			if chapter.id == "screens" then
				for _, id in chapter.pages do
					if not DRAWN[id] then
						app:set_state("page", id)
						app:frames(40)
						local shown = if app:has("#real-screen") then "real" else "drawn"
						expect(`{id}: {shown}`).never.to_be(`{id}: drawn`)
					end
				end
			end
		end
	end
end)

test("Icons shows every glyph once, and its filter narrows them", function()
	local app = open()
	app:set_state("page", "icons")
	app:frames(20)
	local svgs = require("@ds/icon_svgs") :: { [string]: string }
	local n = 0
	for name in svgs do
		n += 1
		expect(app:has(`#icon-{name}`)).to_be(true)
	end
	expect(n > 100).to_be(true)
	expect(app:has("#icon-settings")).to_be(true)
	app:set_state("icons_query", "git-")
	app:frames(10)
	expect(visible(app, "#icon-git-branch")).to_be(true)
	expect(visible(app, "#icon-settings")).to_be(false)
	app:set_state("icons_query", "")
	app:frames(10)
	expect(visible(app, "#icon-settings")).to_be(true)
end)
