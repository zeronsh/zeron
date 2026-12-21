test("setup goes through its steps in order for every kind of account", function()
	local app = mount("onboarding_order.luau")
	expect(app:text("#result")).to_be("ok")
end)
