-- A web link says where it goes, and a link to localhost goes where its
-- chat's machine has it: the dev server of the chat's project through the
-- preview proxy, the address as written on this Mac, a
-- toast and no browser for a port of another machine. By every road: a
-- click, ⌘, ⌥, a middle click, the menu's entries. On ui/chat_fixture.luau
-- (`localhost_turn`: a chat whose folder is /work/atlas, on this Mac, the
-- box with `chat_on_box`) and ui/markdown_links_fixture.luau (a VM with no
-- gate).

local DEV = "http://localhost:3000/app?x=1#top"
local PREVIEW = "http://web.proj.localhost:7400/app?x=1#top"
local WEB = { id = "svc-1", name = "web", port = 3000, url = "http://web.proj.localhost:7400", project = "atlas", device = "MacBook Pro", cwd = "/work/atlas", remote = false, started = 1 }
local BOX_WEB = { id = "svc-2", name = "api", port = 3000, url = "http://api.proj.localhost:7400", project = "atlas", device = "Build box", cwd = "/srv/atlas", remote = true, started = 1 }

local function chat(): any
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:command("set_links")
	app:command("localhost_turn")
	app:frames(30)
	return app
end

local function calls(app: any): string
	return app:state("calls") :: string
end

-- (What the host says of the chat's previews, once it has.)
local function serving(app: any, chat_id: string, services: { any })
	app:set_state("previews", { chat = chat_id, ready = true, services = services })
	app:frames(2)
end

local function until_(app: any, done: () -> boolean)
	for _ = 1, 40 do
		if done() then
			return
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
end

-- (The test driver's click holds no key: a view's `open` is told them.)
local function held(app: any, mod: string, target: string, owner: string?)
	app:set_state("test_link_target", target)
	app:set_state("test_link_mod", mod)
	if owner then
		app:set_state("test_link_owner", owner)
		app:command("open_link_in_lane")
	else
		app:command("open_link_held")
	end
	app:frames(5)
end

local function dev(app: any)
	app:click('#transcript >> role:link "the dev server"')
	app:frames(5)
end

-- -- what is localhost ------------------------------------------------------------

test("localhost is localhost, 127.x, ::1, ::, 0.0.0.0, *.localhost: and never a host that only looks like it", function()
	local app = mount("chat_fixture.luau")
	app:command("probe_loopback")
	local says = app:state("loopback_ports") :: string
	local want = {
		"http://localhost:3000=3000",
		"https://localhost=443",
		"http://localhost/a=80",
		"http://LOCALHOST.:3000/x=3000",
		"http://127.0.0.1:8080/x=8080",
		"http://127.1:3000=3000",
		"http://127.0.0.2:3000=3000",
		"http://[::1]:3000=3000",
		"http://[0::1]:3000=3000",
		"http://[0:0:0:0:0:0:0:1]:3000=3000",
		"http://[::]:3000=3000",
		"http://[::ffff:127.0.0.1]:3000=3000",
		"http://[::ffff:8.8.8.8]:3000=-",
		"http://[::2]:3000=-",
		"http://0.0.0.0:9000=9000",
		"http://0:3000=3000",
		"https://app.localhost:5173/x?y#z=5173",
		"http://web.proj.localhost:7400=7400",
		"http://127.evil.com:3000=-",
		"http://localhost.evil.com:3000=-",
		"http://evil.localhost.com/=-",
		"https://example.com:3000=-",
		"http://localhost:99999=-",
		"http://localhost:/x=-",
		-- (A port is a port whatever the scheme: only http(s) goes to the gate.)
		"ftp://localhost:21=21",
		"mailto:a@localhost=-",
		"src/a.rs=-",
	}
	expect(says).to_be(table.concat(want, " "))
	expect(app:error()).to_be(nil)
end)

-- -- the tooltip -------------------------------------------------------------------

local function tip(app: any, target: string, label: string?): string
	app:set_state("test_tip_target", target)
	app:set_state("test_tip_label", label or "")
	app:set_state("tip_text", "")
	app:command("ask_tip")
	app:frames(3)
	return app:state("tip_text") :: string
end

test("a web link's tooltip names where it goes, host first, always when its words aren't its address", function()
	local app = chat()
	local says = tip(app, "https://evil.example/a", "docs")
	local lines = string.split(says, "\n")
	expect(lines[1]).to_be("evil.example")
	expect(lines[2]).to_be("https://evil.example/a")
	expect(lines[3]).to_be(nil)
	-- (Its port is part of where it goes.)
	expect(string.split(tip(app, "https://evil.example:8443/a", "see this"), "\n")[1]).to_be("evil.example:8443")
	-- Written as its address, there is nothing to tell a reader.
	expect(tip(app, "https://example.com/a", "https://example.com/a")).to_be("-")
	expect(tip(app, "https://example.com/a", "example.com")).to_be("-")
	-- (No label known: it is told.)
	expect(string.split(tip(app, "https://example.com/a", nil), "\n")[1]).to_be("example.com")
	-- A mail address has none.
	expect(tip(app, "mailto:a@b.co", "mail")).to_be("-")
	expect(app:error()).to_be(nil)
end)

test("a localhost link's tooltip says where it goes for its chat: its preview, or another machine", function()
	local app = chat()
	-- (Nothing known of the chat's previews: just where it is written to.)
	expect(tip(app, DEV, "the dev server")).to_be(`localhost:3000\n{DEV}`)
	serving(app, "s2", { WEB })
	local lines = string.split(tip(app, DEV, "the dev server"), "\n")
	expect(lines[1]).to_be("localhost:3000")
	expect(lines[3]).to_be("→ preview web")
	-- On the box, with none there: it is not this computer's.
	app:command("chat_on_box")
	serving(app, "s2", {})
	expect(string.split(tip(app, DEV, "the dev server"), "\n")[3]).to_be("On Build box, not this computer")
	expect(app:error()).to_be(nil)
end)

-- -- a click -----------------------------------------------------------------------

test("a link to a port the chat serves opens its preview, with the link's path, query and fragment", function()
	local app = chat()
	serving(app, "s2", { WEB })
	dev(app)
	expect(calls(app)).to_contain(`panel_for:s2:{PREVIEW}`)
	expect(calls(app)).never.to_contain("panel_for:s2:http://localhost")
	expect(#app:opened()).to_be(0)
	-- Written bare, with another loopback name: the same port, the same service.
	app:click('#transcript >> role:link "http://127.0.0.1:3000/b"')
	app:frames(5)
	expect(calls(app)).to_contain("panel_for:s2:http://web.proj.localhost:7400/b")
	expect(app:error()).to_be(nil)
end)

test("by the system's browser when links open there: still the preview, never localhost", function()
	local app = chat()
	app:set_state("test_open_links", "external")
	serving(app, "s2", { WEB })
	dev(app)
	expect(app:state("links_last")).to_be(`system:{PREVIEW}`)
	expect(calls(app)).never.to_contain("panel")
	expect(#app:opened()).to_be(0)
	expect(app:error()).to_be(nil)
end)

test("a chat on another machine serves its own: the preview opens from here, whatever its device is called", function()
	local app = chat()
	app:command("chat_on_box")
	-- (The account calls the box "Build box"; the catalog's name for it is
	-- another, as after a rename: the host's list is the box's alone.)
	local renamed = table.clone(BOX_WEB)
	renamed.device = "box-before-the-rename"
	serving(app, "s2", { renamed })
	dev(app)
	expect(calls(app)).to_contain("panel_for:s2:http://api.proj.localhost:7400/app?x=1#top")
	expect(app:error()).to_be(nil)
end)

test("a service whose address is a bare localhost is no preview: another machine's chat gets the toast", function()
	local app = chat()
	app:command("chat_on_box")
	serving(app, "s2", { { id = "bare", name = "web", port = 3000, url = "http://localhost:3000", device = "Build box" } })
	dev(app)
	expect(app:has('"localhost:3000 is on Build box"')).to_be(true)
	expect(calls(app)).never.to_contain("panel_for")
	expect(app:state("links_last")).to_be("")
	-- (The same link, written as that bare address, is not "already a preview".)
	held(app, "cmd", "http://localhost:3000/x")
	expect(app:state("links_last")).to_be("")
	-- On this Mac the link as it is written is the same address.
	local mine = chat()
	serving(mine, "s2", { { id = "bare", name = "web", port = 3000, url = "http://localhost:3000", device = "MacBook Pro" } })
	dev(mine)
	expect(calls(mine)).to_contain(`panel_for:s2:{DEV}`)
	expect(app:error()).to_be(nil)
	expect(mine:error()).to_be(nil)
end)

test("no service, the chat on this Mac: the address as it is written, in the tab or outside", function()
	local app = chat()
	serving(app, "s2", { { id = "other", name = "db", port = 5432, url = "http://db.proj.localhost:7400", device = "MacBook Pro" } })
	dev(app)
	expect(calls(app)).to_contain(`panel_for:s2:{DEV}`)
	app:set_state("test_open_links", "external")
	app:set_state("links_last", "")
	dev(app)
	expect(app:state("links_last")).to_be(`system:{DEV}`)
	expect(app:error()).to_be(nil)
end)

test("the localhost toast writes the port as it is: 3000 and 12345, never 3,000", function()
	local app = chat()
	app:command("chat_on_box")
	serving(app, "s2", {})
	for _, port in { "3000", "8080", "12345" } do
		app:set_state("links_last", "")
		held(app, "", `http://localhost:{port}/x`)
		expect(app:has(`"localhost:{port} is on Build box"`)).to_be(true)
		expect(app:has('"localhost:3,000 is on Build box"')).to_be(false)
		expect(app:state("links_last")).to_be("")
	end
end)

test("no service, the chat on another machine: a toast with Copy link, and nothing opens", function()
	local app = chat()
	app:command("chat_on_box")
	serving(app, "s2", {})
	dev(app)
	expect(app:has('"localhost:3000 is on Build box"')).to_be(true)
	expect(app:has('role:button "Copy link"')).to_be(true)
	expect(calls(app)).never.to_contain("panel")
	expect(app:state("links_last")).to_be("")
	expect(#app:opened()).to_be(0)
	app:click('role:button "Copy link"')
	app:frames(3)
	expect(app:clipboard()).to_be(DEV)
	expect(app:error()).to_be(nil)
end)

test("⌘ and a middle click never take localhost to the system's browser as written", function()
	local app = chat()
	-- On another machine with no service: a toast, no `open_url`.
	app:command("chat_on_box")
	serving(app, "s2", {})
	held(app, "cmd", DEV)
	expect(app:has('"localhost:3000 is on Build box"')).to_be(true)
	expect(app:state("links_last")).to_be("")
	expect(calls(app)).never.to_contain("panel")
	-- With a service: the system's browser, at the preview.
	serving(app, "s2", { BOX_WEB })
	held(app, "cmd", DEV)
	expect(app:state("links_last")).to_be("system:http://api.proj.localhost:7400/app?x=1#top")
	-- On this Mac with none: the address as written (it is this Mac's own).
	local mine = chat()
	serving(mine, "s2", {})
	held(mine, "cmd", DEV)
	expect(mine:state("links_last")).to_be(`system:{DEV}`)
	expect(app:error()).to_be(nil)
	expect(mine:error()).to_be(nil)
end)

test("⌥ opens the preview in the owner's tab, in a lane the lane's chat's", function()
	local app = chat()
	app:set_state("test_open_links", "external")
	serving(app, "s2", { WEB })
	held(app, "alt", DEV)
	expect(calls(app)).to_contain(`panel_for:s2:{PREVIEW}`)
	expect(app:state("links_last")).to_be(`app:{PREVIEW}`)
	-- A lane's owner is another chat: the service is the one of that chat.
	serving(app, "lane9", { { id = "l", name = "lane-web", port = 3000, url = "http://lane.proj.localhost:7400", device = "MacBook Pro" } })
	held(app, "alt", DEV, "lane9")
	expect(calls(app)).to_contain("panel_for:lane9:http://lane.proj.localhost:7400/app?x=1#top")
	-- On the box with none: nothing opens.
	app:command("chat_on_box")
	serving(app, "s2", {})
	app:set_state("links_last", "")
	held(app, "alt", DEV)
	expect(app:state("links_last")).to_be("")
	expect(app:has('"localhost:3000 is on Build box"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("an address of the preview proxy itself is left as it is, whichever chat's it is", function()
	local app = chat()
	app:command("chat_on_box")
	serving(app, "s2", { BOX_WEB })
	-- (The box's preview address: one of its services' own.)
	app:click('#transcript >> role:link "here"')
	app:frames(5)
	expect(calls(app)).never.to_contain("panel_for:s2:http://web.proj.localhost:7400/x")
	serving(app, "s2", { WEB, BOX_WEB })
	app:click('#transcript >> role:link "here"')
	app:frames(5)
	expect(calls(app)).to_contain("panel_for:s2:http://web.proj.localhost:7400/x")
	expect(app:error()).to_be(nil)
end)

-- -- the host's previews are asked for the owner at the click -------------------------

test("the chat's previews not watched: watched from the click, the answer waited for", function()
	local app = chat()
	-- (Another chat is the one the host watches.)
	serving(app, "chat-9", { WEB })
	dev(app)
	expect(calls(app)).never.to_contain("panel_for")
	-- The host answers a moment later.
	app:wait("#no-such-node", { timeout_ms = 100 })
	serving(app, "s2", { WEB })
	until_(app, function(): boolean
		return string.find(calls(app), "panel_for", 1, true) ~= nil
	end)
	expect(calls(app)).to_contain(`panel_for:s2:{PREVIEW}`)
	expect(app:error()).to_be(nil)
end)

test("no answer in half a second: as if it served nothing", function()
	local app = chat()
	dev(app)
	expect(calls(app)).never.to_contain("panel_for")
	until_(app, function(): boolean
		return string.find(calls(app), "panel_for", 1, true) ~= nil
	end)
	-- (On this Mac: the address as written.)
	expect(calls(app)).to_contain(`panel_for:s2:{DEV}`)
	-- On the box, the same silence is a toast.
	local far = chat()
	far:command("chat_on_box")
	dev(far)
	until_(far, function(): boolean
		return far:has('"localhost:3000 is on Build box"')
	end)
	expect(far:has('"localhost:3000 is on Build box"')).to_be(true)
	expect(calls(far)).never.to_contain("panel_for")
	expect(app:error()).to_be(nil)
	expect(far:error()).to_be(nil)
end)

-- -- the menu ---------------------------------------------------------------------

local function rows(app: any): { string }
	local out = {}
	local text = app:tree()
	if app:count("role:menu") == 1 then
		text ..= "\n" .. app:tree("role:menu")
	end
	for line in string.gmatch(text, "[^\n]+") do
		if string.find(line, " menuitem ", 1, true) and not string.find(line, "hidden", 1, true) then
			table.insert(out, line)
		end
	end
	return out
end

local function shows(app: any, name: string): boolean
	for _, line in rows(app) do
		if string.find(line, `menuitem "{name}" `, 1, true) then
			return true
		end
	end
	return false
end

local function menu(app: any, target: string)
	app:right_click(target, { x = 16, y = 12 })
	until_(app, function()
		return #rows(app) > 0
	end)
end

local function pick(app: any, name: string)
	app:click(`role:menuitem "{name}"`)
	until_(app, function()
		return #rows(app) == 0
	end)
	app:frames(5)
end

test("a localhost link's menu adds Open preview when the chat serves the port, and each entry goes through it", function()
	local app = chat()
	serving(app, "s2", { WEB })
	menu(app, '#transcript >> role:link "the dev server"')
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Open preview")).to_be(true)
	expect(shows(app, "Open in default browser")).to_be(true)
	expect(shows(app, "Copy link")).to_be(true)
	-- (A heading says where it goes.)
	expect(app:tree()).to_contain("localhost:3000 → preview web")
	pick(app, "Open preview")
	expect(calls(app)).to_contain(`panel_for:s2:{PREVIEW}`)
	menu(app, '#transcript >> role:link "the dev server"')
	pick(app, "Open in default browser")
	expect(app:state("links_last")).to_be(`system:{PREVIEW}`)
	menu(app, '#transcript >> role:link "the dev server"')
	pick(app, "Open")
	expect(calls(app)).to_contain(`panel_for:s2:{PREVIEW}`)
	expect(app:error()).to_be(nil)
end)

test("the menu of a localhost link with no service has no Open preview; on another machine its entries are the toast", function()
	local app = chat()
	serving(app, "s2", {})
	menu(app, '#transcript >> role:link "the dev server"')
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Open preview")).to_be(false)
	pick(app, "Open in default browser")
	expect(app:state("links_last")).to_be(`system:{DEV}`)
	-- The box's: Open, Open in default browser and the panel are all the toast.
	app:command("chat_on_box")
	serving(app, "s2", {})
	app:set_state("links_last", "")
	menu(app, '#transcript >> role:link "the dev server"')
	expect(shows(app, "Open preview")).to_be(false)
	expect(app:tree()).to_contain("localhost:3000 · on Build box")
	pick(app, "Open in default browser")
	expect(app:state("links_last")).to_be("")
	expect(app:has('"localhost:3000 is on Build box"')).to_be(true)
	menu(app, '#transcript >> role:link "the dev server"')
	pick(app, "Copy link")
	expect(app:clipboard()).to_be(DEV)
	expect(app:error()).to_be(nil)
end)

test("a web link whose words aren't its address says where it goes in its menu", function()
	local app = chat()
	menu(app, '#transcript >> role:link "docs"')
	expect(app:tree()).to_contain("evil.example")
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Copy link")).to_be(true)
	expect(app:error()).to_be(nil)
end)

-- -- a VM that has no gate (a plugin's) --------------------------------------------

test("a plugin's VM, with no gate, takes a link to localhost as any web link", function()
	local app = mount("markdown_links_fixture.luau")
	app:resize(700, 700)
	app:frames(10)
	app:click('#local >> role:link "dev"')
	app:frames(3)
	expect(app:state("md_calls")).to_contain("opener:lane9:http://localhost:3000/a")
	expect(app:error()).to_be(nil)
end)
