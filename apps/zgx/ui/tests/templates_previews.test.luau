local function open(): any
	local app = mount("templates_fixture.luau")
	app:resize(1000, 900)
	app:frames(20)
	return app
end

local function previews(app: any, id: string): string
	local all = app:state("templates_previews") or {}
	return table.concat(all[id] or {}, ",")
end

test("every template's preview is drawn from its colours: the default's, both, only dark, none", function()
	local app = open()
	expect(previews(app, "zeron")).to_be("zeron-light,zeron-dark")
	expect(previews(app, "hot-pink")).to_be("preview-hot-pink-light,preview-hot-pink-dark")
	expect(previews(app, "night")).to_be("preview-night-dark")
	expect(previews(app, "airy")).to_be("zeron-light,zeron-dark")
	for _, id in { "zeron", "hot-pink", "night", "airy" } do
		expect(app:has(`#template-{id} >> .template-swatch`)).to_be(true)
	end
	app:command("theme_names")
	app:frames(5)
	local names = tostring(app:state("theme_names"))
	expect(names).to_contain("preview-hot-pink-dark")
	expect(names).to_contain("preview-night-dark")
end)

test("a template's values of its own are worn in its preview, over its palette or alone", function()
	local app = open()
	app:command("add_shaped")
	app:frames(10)
	expect(previews(app, "shaped")).to_be("preview-shaped-light,preview-shaped-dark")
	expect(previews(app, "inked")).to_be("preview-inked-dark")
	app:command("wear_shaped")
	app:frames(5)
	app:command("read_values")
	app:frames(5)
	expect(tostring(app:state("worn_values")):match("^9 33 ") ~= nil).to_be(true)
	app:command("wear_inked")
	app:frames(5)
	app:command("read_values")
	app:frames(5)
	expect(tostring(app:state("worn_values"))).to_be("9 33 #000000ff")
end)
