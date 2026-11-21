-- A comment opened under a line of a pull request's diff opens in place:
-- the diff and its lines stay the same nodes, the comment box under the
-- line, focused (the pane scrolling only as far as brings it into view);
-- made, it stands there as a thread in the same diff. (The diff was
-- built again for every comment opened or made: it faded out and in, and
-- the box, opening in a diff being made again, scrolled it a third of a
-- pane past the box.) On GitHub's real viewer in ui/review_fixture.luau, at
-- the window's width. (Its own words are their keys under `zgx test`: only
-- the app's host publishes them.)

-- A line low in the pane, so its box has to bring itself into view.
local LINE = '"     seen: HashMap<String, Node>,"'
local PLUS = 'role:button "Comment on line 14"'

-- A node's identity and top, by the text or label on its line: `@id`, y.
local function node(app: any, scope: string, label: string): (string?, number?)
	for line in app:tree(scope):gmatch("[^\n]+") do
		if line:find(label, 1, true) then
			return line:match("@(%d+)"), tonumber(line:match(" %-?%d+,(%-?%d+) %d+x%d+"))
		end
	end
	return nil, nil
end

-- The pane's top and bottom, and the node that scrolls in it.
local function pane(app: any): (number, number, string?)
	local tree = app:tree("#github-pr-diff")
	local y, h = tree:match("^[^\n]* %-?%d+,(%-?%d+) %d+x(%d+)")
	return tonumber(y) :: number, (tonumber(y) :: number) + (tonumber(h) :: number), tree:match("\n%s*@(%d+) scroll ")
end

local function settle(app: any)
	app:frames(30)
end

test("a comment opens and lands in place in the diff", function()
	local app = mount("review_fixture.luau")
	app:resize(1300, 900)
	settle(app)
	app:set_state("ex_gr_state", "approved")
	settle(app)
	app:click('#github-pr-tabs >> role:tab "viewer.tabs.code"')
	settle(app)
	local content = node(app, "#github-pr-diff", "#github-pr-diff")
	local _, _, scroller = pane(app)
	local line, was = node(app, "#github-pr-diff", LINE)
	expect(content).never.to_be_nil()
	expect(scroller).never.to_be_nil()
	expect(line).never.to_be_nil()

	-- A comment opened on line 14, from its own +.
	app:hover(LINE)
	app:frames(5)
	app:click(PLUS)
	settle(app)
	expect(`diff @{node(app, "#github-pr-diff", "#github-pr-diff")}`).to_be(`diff @{content}`)
	local top, bottom, now_scroller = pane(app)
	expect(`scroll @{now_scroller}`).to_be(`scroll @{scroller}`)
	local now_line, at = node(app, "#github-pr-diff", LINE)
	expect(`line @{now_line}`).to_be(`line @{line}`)
	expect(app:tree("#github-pr-diff"):find('textbox "Comment" ="" [^\n]* focused') ~= nil).to_be(true)
	-- Just into view: the pane had to move, its buttons are inside it, and
	-- not past its middle.
	expect((at :: number) < (was :: number)).to_be(true)
	local _, cancel = node(app, "#github-pr-diff", 'button "Cancel"')
	expect((cancel :: number) > (top + bottom) / 2 and (cancel :: number) + 28 <= bottom).to_be(true)

	-- Written and sent: a thread in its place, the diff where it was.
	app:fill('.github-writer >> role:textbox "Comment"', "Should this follow the theme?")
	app:click('.github-writer >> role:button "viewer.comment"')
	settle(app)
	expect(app:has('#github-pr-diff >> .github-thread >> ~"Should this follow the theme?"')).to_be(true)
	expect(app:has(".github-writer")).to_be(false)
	expect(`diff @{node(app, "#github-pr-diff", "#github-pr-diff")}`).to_be(`diff @{content}`)
	local _, _, after_scroller = pane(app)
	expect(`scroll @{after_scroller}`).to_be(`scroll @{scroller}`)
	local after_line, after_at = node(app, "#github-pr-diff", LINE)
	expect(`line @{after_line}`).to_be(`line @{line}`)
	expect(`line at {after_at}`).to_be(`line at {at}`)
	expect(app:error()).to_be_nil()
end)
