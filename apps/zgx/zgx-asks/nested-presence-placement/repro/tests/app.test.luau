local function swapped(app: any): { [string]: boolean }
	local out = {}
	for _, id in { "slot-bare", "slot-root", "slot-child", "slot-nested-root", "slot-nested-child" } do
		out[id] = app:has(`#swapped-{id}`)
	end
	return out
end

test("a plugin replaces a slot that is a presence branch's root", function()
	local app = mount("app.luau")
	app:frames(10)
	local now = swapped(app)
	expect(now["slot-bare"]).to_be(true)
	expect(now["slot-child"]).to_be(true)
	expect(now["slot-nested-child"]).to_be(true)
	expect(now["slot-root"]).to_be(true)
	expect(now["slot-nested-root"]).to_be(true)
end)
