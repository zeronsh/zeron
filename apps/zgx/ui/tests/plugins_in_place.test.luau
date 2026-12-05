local function node(app: any, kind: string, label: string): string?
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(` {kind} "{label}"`, 1, true) then
			return line:match("@(%d+)")
		end
	end
	return nil
end

local function row(app: any, name: string): string?
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(`"{name}"`, 1, true) and line:find("text", 1, true) then
			return line:match("@(%d+)")
		end
	end
	return nil
end

local function open(): any
	local app = mount("plugins_fixture.luau")
	app:resize(1000, 900)
	app:frames(20)
	return app
end

test("each plugin shows who made it and what it can do now", function()
	local app = open()
	local tree = app:tree()
	expect(tree).to_contain("Compact sidebar")
	expect(tree).to_contain("by you")
	expect(tree).to_contain("by @ada")
	expect(app:has('role:switch "Focus"')).to_be(true)
	expect(app:has('role:button "Review"')).to_be(false)
end)

test("a plugin arriving, a new version and a status change keep every row", function()
	local app = open()
	local compact = row(app, "Compact sidebar")
	local focus = row(app, "Focus")
	local focus_switch = node(app, "switch", "Focus")
	expect(compact).never.to_be_nil()
	expect(focus).never.to_be_nil()

	app:command("arrive")
	app:frames(20)
	expect(app:has('role:button "Review"')).to_be(true)
	expect(app:tree()).to_contain("Unknown author")
	expect(`compact @{row(app, "Compact sidebar")}`).to_be(`compact @{compact}`)
	expect(`focus @{row(app, "Focus")}`).to_be(`focus @{focus}`)
	expect(`switch @{node(app, "switch", "Focus")}`).to_be(`switch @{focus_switch}`)

	app:command("bump")
	app:frames(20)
	expect(app:tree()).to_contain("1.1.0")
	expect(`focus @{row(app, "Focus")}`).to_be(`focus @{focus}`)
	expect(`switch @{node(app, "switch", "Focus")}`).to_be(`switch @{focus_switch}`)

	app:command("tamper")
	app:frames(20)
	expect(app:has('role:switch "Focus"')).to_be(false)
	expect(app:tree()).to_contain("Changed since you allowed it")
	expect(`focus @{row(app, "Focus")}`).to_be(`focus @{focus}`)
	expect(`compact @{row(app, "Compact sidebar")}`).to_be(`compact @{compact}`)

	app:command("break")
	app:frames(20)
	expect(app:tree()).to_contain("permission Zeron doesn")
	expect(app:has('role:button "Show folder"')).to_be(true)
end)

test("the switch, Review and Remove ask the host", function()
	local app = open()
	local function landed()
		app:wait("#the-knob-lands", { timeout_ms = 400 })
		app:frames(10)
	end
	app:click('role:switch "Focus"')
	app:frames(2)
	expect(app:state("calls") or "").never.to_contain("set_off:focus:true")
	landed()
	expect(app:state("calls")).to_contain("set_off:focus:true")
	app:click('role:switch "Focus"')
	landed()
	expect(app:state("calls")).to_contain("set_off:focus:false")

	app:command("arrive")
	app:frames(20)
	app:click('role:button "Review"')
	expect(app:state("calls")).to_contain("review:ping")

	app:click('role:button "Remove Ping"')
	app:frames(20)
	app:click('role:button "Remove"')
	app:frames(20)
	expect(app:state("calls")).to_contain("remove:ping")
	expect(app:has('role:button "Review"')).to_be(false)
end)

test("search narrows the list and Yours holds only yours", function()
	local app = open()
	app:type('role:textbox "Search plugins"', "focus")
	app:frames(20)
	expect(app:has('role:switch "Focus"')).to_be(true)
	expect(app:has('role:switch "Compact sidebar"')).to_be(false)
	app:fill('role:textbox "Search plugins"', "nothing like it")
	app:frames(20)
	expect(app:tree()).to_contain("Nothing matches")
	app:fill('role:textbox "Search plugins"', "")
	app:frames(20)
	app:click('role:tab "Yours"')
	app:frames(20)
	expect(app:has('role:switch "Compact sidebar"')).to_be(true)
	expect(app:has('role:switch "Focus"')).to_be(false)
end)

local function later(_name: string, _body: () -> ()) end

later("with none, it says how to get one, and New plugin makes one of yours", function()
	local app = open()
	app:command("empty")
	app:frames(20)
	expect(app:tree()).to_contain("No plugins yet")
	app:click('"New plugin"[1]')
	app:frames(20)
	app:type('role:textbox "Name"', "My plugin")
	app:click('role:button "Make it"')
	app:frames(20)
	expect(app:state("calls")).to_contain("new:My plugin")
	expect(app:has('role:switch "My plugin"')).to_be(true)
end)

test("a plugin aiming at an element the template in use dropped keeps its description", function()
	local app = open()
	app:command("hidden")
	app:frames(20)
	expect(app:tree()).never.to_contain("Not shown in this template")
end)

test("a plugin placed where what it needs isn't says so on its row", function()
	local app = open()
	app:command("problem")
	app:frames(20)
	expect(app:tree()).to_contain("Focus needs a session, but it's in the title bar")
end)

test("the list changing under an open page asks nothing of the host", function()
	local app = open()
	for _, change in { "arrive", "bump", "allowed", "declined", "engine_off", "engine_on", "engine_off", "tamper", "break" } do
		app:command(change)
		app:frames(10)
	end
	expect(app:state("calls")).to_be("")
	expect(app:has('role:button "Review"')).to_be(true)
end)

test("a switch follows the engine's status without asking it", function()
	local app = open()
	local function checked(): boolean
		for line in app:tree():gmatch("[^\n]+") do
			if line:find('switch "Focus"', 1, true) then
				return line:find(" checked", 1, true) ~= nil
			end
		end
		return false
	end
	expect(checked()).to_be(true)
	app:command("engine_off")
	app:frames(10)
	expect(checked()).to_be(false)
	app:command("engine_on")
	app:frames(10)
	expect(checked()).to_be(true)
	expect(app:state("calls")).to_be("")
end)

test("with none installed, a search says nothing matches, and clearing it says how to get one", function()
	local app = open()
	app:command("empty")
	app:frames(20)
	expect(app:tree()).to_contain("No plugins yet")
	app:type('role:textbox "Search plugins"', "ping")
	app:frames(20)
	expect(app:tree()).to_contain("Nothing matches")
	expect(app:tree()).never.to_contain("No plugins yet")
	app:fill('role:textbox "Search plugins"', "")
	app:frames(20)
	expect(app:tree()).to_contain("No plugins yet")
end)

test("Zeron's own says so, shows what it can do, and can be turned off, not removed", function()
	local app = open()
	app:command("builtin")
	app:frames(20)
	local tree = app:tree()
	expect(tree).to_contain("by Zeron")
	expect(tree).to_contain("Your sessions' pull requests.")
	expect(tree).to_contain('"by Zeron"')
	expect(tree).to_contain('text "It can reach the internet, read and change your files, run programs on this computer')
	expect(app:has('role:switch "GitHub"')).to_be(true)
	expect(app:has('role:button "Remove GitHub"')).to_be(false)
	expect(app:has('role:button "Remove Focus"')).to_be(true)
end)

test("narrow, one of Zeron's own still shows all it's allowed, wrapped under its description", function()
	local app = open()
	app:command("builtin")
	app:frames(20)
	app:resize(560, 900)
	app:frames(20)
	local line = string.match(app:tree(), '[^\n]*text "It can reach the internet[^\n]*') or ""
	local h = tonumber(string.match(line, " %-?%d+,%-?%d+ %d+x(%d+)")) or 0
	expect(h > 20).to_be(true)
end)

test("the page checks sources as it opens, and a found update says what it asks and updates", function()
	local app = open()
	expect(app:state("checks")).to_be(1)
	expect(app:has('role:button "Update"')).to_be(false)
	local focus = row(app, "Focus")
	app:command("update_found")
	app:frames(20)
	expect(app:tree()).to_contain("Update available: 2.0.0.")
	expect(app:tree()).to_contain("It also asks to run programs on this computer")
	expect(row(app, "Focus")).to_be(focus)
	app:click('role:button "Update"')
	app:frames(20)
	expect(app:state("calls")).to_contain("update:focus")
	expect(app:has('role:button "Update"')).to_be(false)
	expect(app:tree()).never.to_contain("Update available")
	expect(app:tree()).to_contain("2.0.0")
end)

test("an update signed by someone else says so and offers nothing to press", function()
	local app = open()
	app:command("update_refused")
	app:frames(20)
	expect(app:tree()).to_contain("Version 6.6.6 wasn't installed: The new version is signed")
	expect(app:tree()).never.to_contain("new_signer")
	expect(app:has('role:button "Update"')).to_be(false)
end)

test("Install takes a link and the plugin arrives waiting for Review", function()
	local app = open()
	app:click('role:button "Install"')
	app:frames(20)
	expect(app:tree()).to_contain("Install a plugin")
	expect(app:has('role:button "Choose File"')).to_be(true)
	app:type('role:textbox "Link"', "ada/clock")
	app:click('role:dialog >> role:button "Install"')
	app:frames(20)
	expect(app:state("calls")).to_contain("install:ada/clock")
	expect(app:state("plugins_installing")).to_be(true)
	expect(app:state("plugins_install_busy")).to_be(true)
	app:command("installed")
	app:frames(20)
	expect(app:state("plugins_installing")).to_be(false)
	expect(app:has('role:button "Review"')).to_be(true)
end)

test("an install that fails keeps the dialog, to try again", function()
	local app = open()
	app:click('role:button "Install"')
	app:frames(20)
	app:type('role:textbox "Link"', "ada/nothing")
	app:click('role:dialog >> role:button "Install"')
	app:frames(10)
	app:command("install_failed")
	app:frames(20)
	expect(app:state("plugins_installing")).to_be(true)
	expect(app:state("plugins_install_busy")).to_be(false)
	expect(app:has('role:dialog >> role:button "Install"')).to_be(true)
	expect(app:state("calls")).to_contain("toast:GitHub is turning away requests from this device for now. Try again later")
	expect(app:state("calls")).never.to_contain("rate_limited")
end)

test("one Zeron can't vouch for says Unverified by its version, and where it came from", function()
	local app = open()
	local function badges(): number
		local _, n = string.gsub(app:tree(), '"Unverified"', "")
		return n
	end
	app:command("builtin")
	app:frames(20)
	expect(badges()).to_be(0)
	app:command("arrive")
	app:frames(20)
	expect(badges()).to_be(1)
	expect(app:tree()).to_contain("Unknown author")
	app:command("ping_from_github")
	app:frames(20)
	expect(app:tree()).to_contain("From github.com/eve/ping")
	expect(app:tree()).never.to_contain("Unknown author")
	expect(badges()).to_be(1)
end)


test("with the account's setup unfinished it says so, and the plugins load once it's done", function()
	local app = open()
	app:command("setup_incomplete")
	app:frames(20)
	local tree = app:tree()
	expect(tree).to_contain("Finish setting up your account")
	expect(tree).never.to_contain("Compact sidebar")
	app:command("set_up")
	app:frames(20)
	tree = app:tree()
	expect(tree).never.to_contain("Finish setting up your account")
	expect(tree).to_contain("Compact sidebar")
end)
