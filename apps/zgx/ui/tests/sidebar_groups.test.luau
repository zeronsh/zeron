local SIDE = "#shell-sidebar"
local ORGANIZE = "screens/shell/sidebar.luau::shell_sidebar_organize"
local KEEP = "screens/shell/sidebar.luau::shell_sidebar_keep_active"

local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	return app
end

local function node(app: any, kind: string, label: string): string?
	for line in app:tree(SIDE):gmatch("[^\n]+") do
		if line:find(` {kind} "{label}"`, 1, true) then
			return line:match("@(%d+)")
		end
	end
	return nil
end

local function top(app: any, label: string): number
	for line in app:tree(SIDE):gmatch("[^\n]+") do
		if line:find(` button "{label}"`, 1, true) then
			local y = line:match(" %-?%d+,(%-?%d+) ")
			return tonumber(y) :: number
		end
	end
	error(`no "{label}" in the sidebar`)
end

local function shows(app: any, label: string): boolean
	return app:has(`{SIDE} >> role:button "{label}"`)
end

local function order(app: any): string
	return table.concat((app:state("shell_sidebar_order") :: any) or {}, ",")
end

test("groups stand the most recently active first, by project and by device", function()
	local app = open()
	local atlas = node(app, "button", "Atlas")
	local borealis = node(app, "button", "Borealis")
	expect(top(app, "Atlas") < top(app, "Borealis")).to_be(true)

	app:command("borealis_moves")
	app:frames(30)
	expect(top(app, "Borealis") < top(app, "Atlas")).to_be(true)
	expect(`atlas @{node(app, "button", "Atlas")}`).to_be(`atlas @{atlas}`)
	expect(`borealis @{node(app, "button", "Borealis")}`).to_be(`borealis @{borealis}`)
	expect(order(app)).to_be("b2,b1,a1,a2,a3")

	app:set_state(ORGANIZE, "device")
	app:frames(40)
	expect(top(app, "devbox") < top(app, "MacBook Pro")).to_be(true)
end)

test("a long group shows five, then Show N more and Show less; the session open shows past them", function()
	local app = open()
	app:command("crowd_atlas")
	app:frames(30)
	expect(shows(app, "Atlas 2")).to_be(true)
	expect(shows(app, "Atlas 3")).to_be(false)
	expect(shows(app, "Show 4 more")).to_be(true)
	local pager = node(app, "button", "Show 4 more")

	app:set_state("shell_selected", "x5")
	app:frames(30)
	expect(shows(app, "Atlas 5")).to_be(true)
	expect(shows(app, "Atlas 4")).to_be(false)
	expect(shows(app, "Show 3 more")).to_be(true)
	expect(top(app, "Atlas 2") < top(app, "Atlas 5")).to_be(true)
	expect(top(app, "Atlas 5") < top(app, "Show 3 more")).to_be(true)
	expect(`pager @{node(app, "button", "Show 3 more")}`).to_be(`pager @{pager}`)

	local five = node(app, "button", "Atlas 5")
	app:click(`{SIDE} >> role:button "Show 3 more"`)
	app:frames(40)
	expect(shows(app, "Atlas 3")).to_be(true)
	expect(shows(app, "Atlas 6")).to_be(true)
	expect(top(app, "Atlas 4") < top(app, "Atlas 5")).to_be(true)
	expect(shows(app, "Show less")).to_be(true)
	expect(`five @{node(app, "button", "Atlas 5")}`).to_be(`five @{five}`)
	expect(((app:state("shell_sidebar_expanded") :: any) or {})["project:atlas"]).to_be(true)

	app:click(`{SIDE} >> role:button "Show less"`)
	app:frames(40)
	expect(shows(app, "Atlas 3")).to_be(false)
	expect(shows(app, "Atlas 5")).to_be(true)
	expect(shows(app, "Show 3 more")).to_be(true)
end)

test("⌘1–9 and Ctrl-Tab go by the sessions that show", function()
	local app = open()
	app:command("crowd_atlas")
	app:frames(30)
	expect(order(app)).to_be("a1,a2,a3,x1,x2,b1,b2")
	app:command("shell.session_6")
	app:frames(20)
	expect(app:state("shell_route_path")).to_be("/session/b1")
	app:command("shell.session_5")
	app:frames(20)
	expect(app:state("shell_route_path")).to_be("/session/x2")
	app:command("shell.next_session")
	app:frames(20)
	expect(app:state("shell_route_path")).to_be("/session/b1")
	app:click(`{SIDE} >> role:button "Show 4 more"`)
	app:frames(40)
	expect(order(app)).to_be("a1,a2,a3,x1,x2,x3,x4,x5,x6,b1,b2")
end)

test("a collapsed group still lists its sessions in a state, each leaving as it settles", function()
	local app = open()
	app:command("crowd_atlas")
	app:command("atlas_asks")
	app:frames(30)
	expect(shows(app, "Atlas 6")).to_be(true)
	expect(shows(app, "Show 3 more")).to_be(true)
	local fix = node(app, "button", "Fix the build")
	local six = node(app, "button", "Atlas 6")

	app:click(`{SIDE} >> role:button "Atlas"`)
	app:frames(60)
	expect(shows(app, "Write the docs")).to_be(false)
	expect(shows(app, "Atlas 1")).to_be(false)
	expect(shows(app, "Show 3 more")).to_be(false)
	expect(`fix @{node(app, "button", "Fix the build")}`).to_be(`fix @{fix}`)
	expect(`six @{node(app, "button", "Atlas 6")}`).to_be(`six @{six}`)
	expect(order(app)).to_be("a1,x6,b1,b2")

	app:command("atlas_answered")
	app:frames(30)
	expect(shows(app, "Atlas 6")).to_be(false)
	expect(shows(app, "Fix the build")).to_be(true)

	app:click(`{SIDE} >> role:button "Sidebar view options"`)
	app:frames(20)
	expect(app:has('role:menuitem "Active when collapsed"') or app:has('"Active when collapsed"')).to_be(true)
	app:key("Escape")
	app:frames(10)
	app:set_state(KEEP, false)
	app:frames(30)
	expect(shows(app, "Fix the build")).to_be(false)
	expect(order(app)).to_be("b1,b2")
end)

test("a group taller than the list folds and opens around a session in a state far down it", function()
	local app = open()
	app:command("tall_atlas")
	app:frames(30)
	app:click(`{SIDE} >> role:button "Show 47 more"`)
	app:frames(40)
	expect(order(app):find("y44,y45,y46", 1, true)).never.to_be_nil()

	local pitch = top(app, "Tidy the tests") - top(app, "Write the docs")
	app:click(`{SIDE} >> role:button "Atlas"`)
	local measured = 0
	for _ = 1, 60 do
		app:frames(1)
		if shows(app, "Atlas 45") and shows(app, "Borealis") then
			local over = top(app, "Atlas 45") - top(app, "Fix the build") - pitch
			local under = top(app, "Borealis") - top(app, "Atlas 45") - pitch
			if under >= pitch / 2 then
				measured += 1
				expect(`over {over}, under {under}: 46 to 6 {math.abs(over / under - 46 / 6) < 1}`).to_be(`over {over}, under {under}: 46 to 6 true`)
			end
		end
	end
	expect(measured > 0).to_be(true)
	expect(shows(app, "Fix the build")).to_be(true)
	expect(shows(app, "Atlas 45")).to_be(true)
	expect(shows(app, "Write the docs")).to_be(false)
	expect(shows(app, "Show less")).to_be(false)
	expect(order(app)).to_be("a1,y45,b1,b2")
	expect(top(app, "Atlas 45") - top(app, "Fix the build")).to_be(top(app, "Borealis") - top(app, "Atlas 45"))

	app:click(`{SIDE} >> role:button "Atlas"`)
	for _ = 1, 60 do
		app:frames(1)
	end
	expect(shows(app, "Write the docs")).to_be(true)
	expect(order(app):find("y44,y45,y46", 1, true)).never.to_be_nil()
	expect(top(app, "Write the docs") - top(app, "Fix the build")).to_be(top(app, "Tidy the tests") - top(app, "Write the docs"))
end)
