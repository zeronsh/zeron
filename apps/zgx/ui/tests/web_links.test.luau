-- A web link in a reply goes where its owner is, with the key held on the
-- click deciding (⌘ or a middle click the system's browser, ⌥ the browser
-- tab); what isn't a link (a scheme Zeron doesn't open, an address that isn't
-- sound) is words with only Copy link; an editor's link is the file
-- pipeline; Settings' link opens a page of Settings. On
-- ui/markdown_links_fixture.luau (ds/markdown alone, with its owner) and
-- ui/chat_fixture.luau (`web_turn`: a chat whose folder is /work/atlas).

local URL = "https://example.com/a.rs"

-- (`has` sees a closed menu's rows too: what shows is read from the tree,
-- whose closed rows say `hidden`. The menu opens, and a choice acts, a
-- moment later: time passed for it, a frame's wait at a time.)
local function rows(app: any): { string }
	local out = {}
	local text = app:tree()
	-- (Each menu shown leaves its closed one behind: `role:menu` is one only at first.)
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

local function until_(app: any, done: () -> boolean)
	for _ = 1, 40 do
		if done() then
			return
		end
		app:wait("#no-such-node", { timeout_ms = 50 })
	end
end

-- (On the link's words, at the block's left: its paragraph is as wide as it.)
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

-- -- ds/markdown alone ----------------------------------------------------------

local function blocks(): any
	local app = mount("markdown_links_fixture.luau")
	app:resize(700, 700)
	app:frames(10)
	return app
end

local function told(app: any): string
	return app:state("md_calls") :: string
end

test("a web link is told whose it is: its page's owner, none for a plugin's", function()
	local app = blocks()
	app:click('#plain >> role:link "docs"')
	app:frames(3)
	app:click('#lane >> role:link "docs"')
	app:frames(3)
	expect(told(app)).to_be(`opener:-:{URL}\nopener:lane9:{URL}\n`)
	expect(app:state("links_last")).to_be(`app:{URL}`)
	-- Written bare, the same.
	app:click('#bare >> role:link "https://example.com/z"')
	app:frames(3)
	expect(told(app)).to_contain("opener:lane9:https://example.com/z")
	-- None is the page's `open`, which a web link isn't.
	expect(told(app)).never.to_contain("open:")
	expect(app:error()).to_be(nil)
end)

test("the owner may change: a link asks for it as it is clicked", function()
	local app = blocks()
	app:click('#follow >> role:link "docs"')
	app:frames(3)
	app:click("#move")
	app:frames(3)
	app:click('#follow >> role:link "docs"')
	app:frames(3)
	expect(told(app)).to_be("opener:lane1:https://example.com/b.rs\nopener:lane2:https://example.com/b.rs\n")
	expect(app:error()).to_be(nil)
end)

test("a web link's menu opens it for its owner", function()
	local app = blocks()
	menu(app, '#lane >> role:link "docs"')
	expect(shows(app, "Open")).to_be(true)
	expect(shows(app, "Open in default browser")).to_be(true)
	expect(shows(app, "Copy link")).to_be(true)
	pick(app, "Open")
	expect(told(app)).to_be(`opener:lane9:{URL}\n`)
	menu(app, '#lane >> role:link "docs"')
	pick(app, "Open in default browser")
	expect(app:state("links_last")).to_be(`system:{URL}`)
	expect(told(app)).to_be(`opener:lane9:{URL}\n`)
	expect(app:error()).to_be(nil)
end)

test("a scheme Zeron doesn't open, an address that isn't sound: words, with Copy link alone", function()
	local app = blocks()
	for _, one in {
		{ "slack", "slack", "slack://x" },
		{ "phone", "phone", "tel:123" },
		{ "creds", "creds", "https://user:pw@evil.example/" },
		{ "odd", "odd", "https://a.com/%zz" },
		{ "broken", "broken", "javascript:alert(1)" },
	} do
		local id, label, target = one[1], one[2], one[3]
		expect(app:has(`#{id} >> "{label}"`)).to_be(true)
		expect(app:has(`#{id} >> role:link "{label}"`)).to_be(false)
		-- (A click does nothing: not the opener's, not the page's.)
		app:click(`#{id}`)
		app:frames(3)
		menu(app, `#{id}`)
		expect(shows(app, "Copy link")).to_be(true)
		expect(shows(app, "Open")).to_be(false)
		expect(shows(app, "Open in default browser")).to_be(false)
		pick(app, "Copy link")
		expect(app:clipboard()).to_be(target)
	end
	expect(told(app)).to_be("")
	expect(app:error()).to_be(nil)
end)

test("the address of a link that didn't take is never a link, however bare it reads", function()
	local app = blocks()
	-- (A space in `[broken](https://exa mple.com)`: CommonMark leaves it as
	-- words, and `https://exa` in them is no link, whether the `](` is in
	-- the run's words or split from them by a bold label.)
	for _, id in { "spaced", "spaced_run" } do
		expect(app:has(`#{id} >> "[broken](https://exa mple.com) and ok"`)).to_be(true)
		expect(app:has(`#{id} >> role:link "https://exa"`)).to_be(false)
		-- (`ok` beside it still is one.)
		expect(app:has(`#{id} >> role:link "ok"`)).to_be(true)
	end
	app:click('#spaced >> role:link "ok"')
	app:frames(3)
	expect(told(app)).to_be("opener:-:https://example.com\n")
	-- (Bare addresses are links as ever: the sentence's end is out of it,
	-- brackets that were not the address's own too.)
	expect(app:has('#sentence >> role:link "https://github.com"')).to_be(true)
	expect(app:has('#bracketed >> role:link "https://a.com"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a link the page's `open` takes is told no keys when none are held", function()
	local app = blocks()
	app:click('#editor >> role:link "editor"')
	app:click('#route >> role:link "prefs"')
	app:click('#path >> role:link "parser"')
	app:frames(3)
	expect(told(app)).to_be("open:vscode://file/work/a.rs:12:-\nopen:zeron://settings/providers:-\nopen:Cargo.toml:12:-\n")
	expect(app:error()).to_be(nil)
end)

-- -- the chat ---------------------------------------------------------------------

local function chat(): any
	local app = mount("chat_fixture.luau")
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:command("set_links")
	app:command("web_turn")
	app:frames(30)
	return app
end

local function calls(app: any): string
	return app:state("calls") :: string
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

test("a link in the chat opens the browser tab of that chat", function()
	local app = chat()
	app:click('#transcript >> role:link "docs"')
	app:frames(5)
	expect(calls(app)).to_contain(`panel_for:s2:{URL}`)
	expect(app:state("links_last")).to_be(`app:{URL}`)
	expect(app:error()).to_be(nil)
end)

test("a link in a lane or a split pane opens the tab of the chat it belongs to, not the one on show", function()
	local app = chat()
	expect(app:state("route_session")).to_be("s2")
	held(app, "", URL, "lane9")
	expect(calls(app)).to_contain(`panel_for:lane9:{URL}`)
	expect(calls(app)).never.to_contain("panel_for:s2")
	expect(app:error()).to_be(nil)
end)

test("⌥ in a lane opens its owner's tab even when links open in the default browser", function()
	local app = chat()
	app:set_state("test_open_links", "external")
	held(app, "alt", URL, "lane9")
	expect(calls(app)).to_contain(`panel_for:lane9:{URL}`)
	expect(calls(app)).never.to_contain("panel_for:s2")
	-- (A mail address has no tab: ⌥ is no different there.)
	held(app, "alt", "mailto:a@b.co", "lane9")
	expect(calls(app)).never.to_contain("panel_for:lane9:mailto")
	expect(app:error()).to_be(nil)
end)

test("⌘ (or a middle click) opens the system's browser, whatever the setting", function()
	local app = chat()
	held(app, "cmd", URL)
	expect(app:state("links_last")).to_be(`system:{URL}`)
	expect(calls(app)).never.to_contain("panel")
	app:set_state("test_open_links", "external")
	app:set_state("links_last", "")
	held(app, "cmd", URL, "lane9")
	expect(app:state("links_last")).to_be(`system:{URL}`)
	expect(calls(app)).never.to_contain("panel")
	expect(app:error()).to_be(nil)
end)

test("⌥ opens the browser tab even when links open in the default browser", function()
	local app = chat()
	app:set_state("test_open_links", "external")
	held(app, "alt", URL)
	expect(calls(app)).to_contain(`panel_for:s2:{URL}`)
	expect(app:state("links_last")).to_be(`app:{URL}`)
	-- Not held, the setting wins: the system's browser, by the host's
	-- `open_url` (which asks the address sound), never zgx's own href.
	app:set_state("links_last", "")
	app:click('#transcript >> role:link "docs"')
	app:frames(5)
	expect(app:state("links_last")).to_be(`system:{URL}`)
	expect(#app:opened()).to_be(0)
	expect(app:error()).to_be(nil)
end)

test("what isn't a link isn't one: no role, no click", function()
	local app = chat()
	for _, label in { "slack", "phone", "creds" } do
		expect(app:has(`#transcript >> role:link "{label}"`)).to_be(false)
	end
	expect(app:has('#transcript >> role:link "docs"')).to_be(true)
	expect(calls(app)).never.to_contain("resolve:slack")
	expect(app:error()).to_be(nil)
end)

test("an editor's link is the file pipeline: the owner's panel, at its line", function()
	local app = chat()
	app:click('#transcript >> role:link "code"')
	app:frames(5)
	expect(calls(app)).to_contain("resolve:vscode://file/work/atlas/src/parse.rs:12")
	expect(calls(app)).to_contain("open_file:s2:src/parse.rs@12")
	-- Outside the folder: read-only in the panel, at its line.
	app:click('#transcript >> role:link "cur"')
	app:frames(5)
	expect(calls(app)).to_contain("open_host_file:s2:/Users/me/x/a.rs:@3")
	-- Never the system's: a click opened no browser, no tab.
	expect(#app:opened()).to_be(0)
	expect(calls(app)).never.to_contain("panel")
	-- ⌘ is the file's own (its default app).
	held(app, "cmd", "vscode://file/work/atlas/src/parse.rs:12")
	expect(calls(app)).to_contain("open_external:s2:src/parse.rs")
	expect(app:error()).to_be(nil)
end)

test("a Settings link goes to the host's route, never to a browser tab", function()
	local app = chat()
	app:click('#transcript >> role:link "prefs"')
	app:frames(5)
	expect(app:state("links_last")).to_be("route:zeron://settings/providers")
	expect(calls(app)).never.to_contain("panel")
	expect(calls(app)).never.to_contain("opener")
	expect(#app:opened()).to_be(0)
	expect(app:error()).to_be(nil)
end)

test("ds/links reads a click's keys and says what isn't a link", function()
	local app = mount("chat_fixture.luau")
	app:command("probe_links")
	local says = app:state("mods_said") :: string
	local keys, targets = string.match(says, "^([^;]*);(.*)$")
	-- (⌘ or the platform's command key, ⌥; a middle click comes as ⌘.)
	expect(keys).to_be("-,cmd,cmd,cmd,alt,cmdalt,-,-")
	local want = {
		"https://example.com/a?b=c%20d=link",
		"http://localhost:3000=link",
		"mailto:a@b.co=link",
		"https://user:pw@evil.example/=inert",
		"https://exa mple.com=inert",
		"https://a.com/%zz=inert",
		"https://a.com/x\\y=inert",
		"https:///x=inert",
		"https://=inert",
		"mailto:=inert",
		"https://a.com/x\u{A0}y=inert",
		"https://a.com/\u{202E}x=inert",
		"https://a.com/x\u{2028}y=inert",
		"https://a.com/\u{200F}x=inert",
		"https://a.com/x\u{2066}y=inert",
		"https://a.com\u{3000}/x=inert",
		"https://a.com:99999/=inert",
		"https://a.com:0/=inert",
		"https://a.com:abc/=inert",
		"https://a.com:/x=inert",
		"https://:80/=inert",
		"https://a%41.com/=inert",
		"HTTPS://u:p@x=inert",
		"HTTPS://example.com/a=link",
		"https://a.com:65535/x=link",
		"https://[::1]:8080/x=link",
		"https://[::1/x=inert",
		"https://[zz::1]/=inert",
		"https://[1:2:3:4:5:6:7:8]/=link",
		"https://[1:2:3:4:5:6:7]/=inert",
		"https://[::ffff:1.2.3.4]/=link",
		"https://[::1]x/=inert",
		"main:12=inert",
		"lib:3=inert",
		"README:3=link",
		"Makefile:3=link",
		"a.b:12=link",
		"slack://x=inert",
		"tel:123=inert",
		"javascript:alert(1)=inert",
		"data:text/plain,hi=inert",
		"ftp://x/y=inert",
		"vscode://other/x=inert",
		"zeron://other/x=inert",
		"src/a.rs:12=link",
		"Cargo.toml:12=link",
		"C:\\x\\y=link",
		"./a.rs=link",
		"#sec=link",
		"a.rs=link",
		"vscode://file/Users/me/a.rs:12=link",
		"cursor://file/x=link",
		"windsurf://FILE/x=link",
		"zeron://settings/providers=link",
		"zeron://open/chat/s1=link",
		"zeron-chat:s1=link",
		"zeron-file:src/a.rs=link",
		"sandbox:/x/a.rs=link",
		"file:///x/a.rs=link",
		"zeron-invoke:x=link",
		"Foo::bar=link",
	}
	expect(targets).to_be(table.concat(want, " "))
	expect(app:error()).to_be(nil)
end)
