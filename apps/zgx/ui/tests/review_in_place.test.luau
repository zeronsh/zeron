local function node(app: any, scope: string, label: string): (string?, number?)
	for line in app:tree(scope):gmatch("[^\n]+") do
		if line:find(label, 1, true) then
			return line:match("@(%d+)"), tonumber(line:match(" %-?%d+,(%-?%d+) %d+x%d+"))
		end
	end
	return nil, nil
end

local function settle(app: any)
	app:frames(30)
end

test("a comment opens and lands in place in the diff", function()
	local app = mount("review_fixture.luau")
	app:resize(1300, 900)
	settle(app)
	app:set_state("ex_gr_tab", "code")
	settle(app)
	local content = node(app, "#diff-content", "#diff-content")
	local line = node(app, "#diff-content", '"    local text = props[1]"')
	expect(content).never.to_be_nil()

	app:set_state("ex_gr_composing", "ui/ds/badge.luau|n44")
	settle(app)
	local now_content, top = node(app, "#diff-content", "#diff-content")
	expect(`diff @{now_content}`).to_be(`diff @{content}`)
	local now_line = node(app, "#diff-content", '"    local text = props[1]"')
	expect(`line @{now_line}`).to_be(`line @{line}`)
	expect(app:tree("#diff-content"):find('textbox "Comment" ="" [^\n]* focused') ~= nil).to_be(true)
	local _, cancel = node(app, "#diff-content", 'button "Cancel"')
	expect((cancel :: number) > 435 and (cancel :: number) + 28 <= 645).to_be(true)

	app:fill('role:textbox "Comment"', "Should this follow the theme?")
	app:click('role:button "Comment"')
	settle(app)
	expect(app:has('#diff-content >> ~"Should this follow the theme?"')).to_be(true)
	local after_content = node(app, "#diff-content", "#diff-content")
	expect(`diff @{after_content}`).to_be(`diff @{content}`)
	expect(`line @{node(app, "#diff-content", '"    local text = props[1]"')}`).to_be(`line @{line}`)
	expect(top).never.to_be_nil()
end)
