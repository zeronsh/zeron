local function node(app: any, kind: string, label: string?): string?
	local pattern = if label then ` {kind} "{label}"` else ` {kind} `
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(pattern, 1, true) then
			return line:match("@(%d+)")
		end
	end
	return nil
end

local function settle(app: any)
	app:frames(30)
end

test("a notice that moves on stays one row of the alerts", function()
	local app = mount("composer_fixture.luau")
	app:resize(700, 500)
	settle(app)
	app:set_state("test_composer_notice", { text = "Uploading 1 of 3", spinner = true })
	settle(app)
	expect(app:has('role:button "Open Alerts"')).to_be(true)
	app:click('role:button "Open Alerts"')
	settle(app)
	local row = node(app, "listitem")
	local words = node(app, "text", "Uploading 1 of 3")
	expect(row).never.to_be_nil()
	expect(app:has('role:button "Dismiss Uploading 1 of 3"')).to_be(false)

	app:set_state("test_composer_notice", { text = "Uploading 2 of 3", spinner = true })
	settle(app)
	expect(`row @{node(app, "listitem")}`).to_be(`row @{row}`)
	expect(`words @{node(app, "text", "Uploading 2 of 3")}`).to_be(`words @{words}`)

	app:set_state("test_composer_notice", { text = "One file didn't upload", tone = "danger", action = "Retry", dismissable = true })
	settle(app)
	expect(`row @{node(app, "listitem")}`).to_be(`row @{row}`)
	expect(app:has('role:button "Retry"')).to_be(true)
	expect(app:has('role:button "Dismiss One file didn\'t upload"')).to_be(true)

	app:set_state("test_composer_notice", nil)
	settle(app)
	expect(app:has('role:button "Open Alerts"')).to_be(false)
	expect(app:has('role:tab "Fold Alerts"')).to_be(false)
	expect(app:error()).to_be(nil)
end)
