test("cursor preview draws every style and picks a theme", function()
	local app = mount("cursor_preview_fixture.luau")
	app:frames(5)
	for _, style in { "signature_arc", "spring_settle", "magnetic", "comet_swoop", "adaptive", "classic" } do
		app:set_state("fx_motion", style)
		app:frames(20)
	end
	for _, rot in { "lean", "off" } do
		app:set_state("fx_rotate", rot)
		app:frames(5)
	end
	app:set_state("fx_badges", "off")
	app:set_state("fx_overlay", false)
	app:frames(5)
	app:click('#themes >> role:radio "Stock Cua"')
	app:frames(3)
	expect(app:state("fx_theme")).to_be("default")
end)
