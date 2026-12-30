local function settle(app: any)
	app:wait("#never-shown", { timeout_ms = 300 })
	app:frames(5)
end

local FULL = { selected = "hello", copyable = true, editable = true, clipboard = true, platform = true, looks_up = true }

local function with(changes: { [string]: any }): { [string]: any }
	local s = table.clone(FULL)
	for k, v in changes do
		s[k] = v
	end
	return s
end

local function open(app: any, editor: string, state: { [string]: any }): { { name: string, on: boolean } }
	app:key("Escape")
	settle(app)
	app:set_state("test_editor_state", state)
	app:frames(2)
	app:right_click(editor)
	settle(app)
	local rows = {}
	for line in app:tree("role:menu"):gmatch("[^\n]+") do
		local name = line:match('menuitem "([^"]*)"')
		if name then
			table.insert(rows, { name = name, on = not line:find(" disabled", 1, true) })
		end
	end
	return rows
end

local function names(rows: { { name: string, on: boolean } }): string
	local out = {}
	for _, r in rows do
		table.insert(out, r.name .. (if r.on then "" else " (off)"))
	end
	return table.concat(out, " | ")
end

local function mounted(): any
	local app = mount("editor_menu_fixture.luau")
	app:resize(600, 500)
	app:frames(5)
	return app
end

test("editor menu: a secondary click in an editor opens the design system's menu", function()
	local app = mounted()
	local rows = open(app, "#plain", FULL)
	expect(names(rows)).to_be("Look Up “hello” | Cut | Copy | Paste | Select All")
	local panel = string.match(app:tree("role:menu"), "^[^\n]*") or ""
	expect(string.find(panel, " 232x", 1, true) ~= nil).to_be(true)
	expect(string.find(app:tree('role:menuitem "Cut"'), " 222x28", 1, true) ~= nil).to_be(true)
	local function keyed(item: string, key: string): boolean
		return app:has(`role:menuitem "{item}" >> "⌘{key}"`) or app:has(`role:menuitem "{item}" >> "Ctrl+{key}"`)
	end
	expect(keyed("Cut", "X")).to_be(true)
	expect(keyed("Paste", "V")).to_be(true)
	rows = open(app, 'role:textbox "Field"', FULL)
	expect(rows[2].name).to_be("Cut")
	expect(app:error()).to_be(nil)
end)

test("editor menu: each item is enabled as zgx's own menu enabled it", function()
	local app = mounted()
	expect(names(open(app, "#plain", with({ selected = "", copyable = false })))).to_be("Cut (off) | Copy (off) | Paste | Select All")
	expect(names(open(app, "#plain", with({ editable = false })))).to_be("Look Up “hello” | Cut (off) | Copy | Paste (off) | Select All")
	expect(names(open(app, "#plain", with({ selected = "", copyable = false })))).to_be("Cut (off) | Copy (off) | Paste | Select All")
	expect(names(open(app, "#plain", with({ clipboard = false })))).to_be("Look Up “hello” | Cut | Copy | Paste (off) | Select All")
	expect(names(open(app, "#pictures", with({ clipboard = false })))).to_be("Look Up “hello” | Cut | Copy | Paste | Select All | Mention")
	expect(names(open(app, "#plain", with({ looks_up = false })))).to_be("Cut | Copy | Paste | Select All")
	expect(app:error()).to_be(nil)
end)

test("editor menu: each item does its action through the host", function()
	local app = mounted()
	for _, case in { { "Cut", "cut" }, { "Copy", "copy" }, { "Paste", "paste" }, { "Select All", "select_all" }, { "Look Up “hello”", "look_up" } } do
		app:set_state("test_editor_calls", "")
		open(app, "#plain", FULL)
		app:click(`role:menuitem "{case[1]}"`)
		settle(app)
		expect(app:state("test_editor_calls")).to_be(case[2] .. ",")
	end
	expect(app:error()).to_be(nil)
end)
