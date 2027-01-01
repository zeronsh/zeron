local SIDE = "#shell-sidebar"

local function open(): (any, (string) -> string)
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	local mac = app:has(`{SIDE} >> "⌘N"`)
	expect(mac or app:has(`{SIDE} >> "Ctrl+N"`)).to_be(true)
	return app, function(letter: string): string
		return if mac then `⌘{letter}` else `Ctrl+{letter}`
	end
end

local function bind(app: any, map: { [string]: string })
	app:set_state("shell_keymap", map)
	app:frames(10)
end

test("the sidebar's New chat and Search show the keys they're bound to, following a rebind and a reset", function()
	local app, shown = open()
	expect(app:has(`{SIDE} >> "{shown("K")}"`)).to_be(true)

	bind(app, { ["shell.new_chat"] = "cmd+u", ["shell.palette"] = "cmd+y" })
	expect(app:has(`{SIDE} >> "{shown("U")}"`)).to_be(true)
	expect(app:has(`{SIDE} >> "{shown("Y")}"`)).to_be(true)
	expect(app:has(`{SIDE} >> "{shown("N")}"`)).to_be(false)
	expect(app:has(`{SIDE} >> "{shown("K")}"`)).to_be(false)

	bind(app, {})
	expect(app:has(`{SIDE} >> "{shown("N")}"`)).to_be(true)
	expect(app:has(`{SIDE} >> "{shown("K")}"`)).to_be(true)
end)

test("the Panel button's tooltip shows the key Toggle panel is bound to", function()
	local app, shown = open()
	app:click(`{SIDE} >> role:button "Fix the build"`)
	app:frames(30)
	bind(app, { ["shell.toggle_files"] = "cmd+u" })
	app:hover('#titlebar >> role:button "Panel"')
	expect(app:wait(`~"{shown("U")}"`, { timeout_ms = 5000 })).to_be(true)
	expect(app:has(`~"{shown("R")}"`)).to_be(false)
end)

test("a panel tab's × shows the key Close is bound to", function()
	local app, shown = open()
	app:click(`{SIDE} >> role:button "Fix the build"`)
	app:frames(30)
	app:click('#titlebar >> role:button "Panel"')
	expect(app:wait("#panel-open-files", { timeout_ms = 15000 })).to_be(true)
	app:frames(60)
	app:click("#panel-open-files")
	expect(app:wait("#panel-strip >> role:tab", { timeout_ms = 15000 })).to_be(true)
	app:frames(30)
	bind(app, { ["shell.close"] = "cmd+u" })
	app:hover("#panel-strip >> role:tab")
	app:frames(10)
	app:hover('#panel-strip >> role:button "Close Tab"')
	expect(app:wait(`~"{shown("U")}"`, { timeout_ms = 5000 })).to_be(true)
	expect(app:has(`~"{shown("W")}"`)).to_be(false)
end)
