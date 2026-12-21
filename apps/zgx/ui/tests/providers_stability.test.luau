type Seen = { id: string, y: number }

local function seen(tree: string, kind: string, label: string): Seen?
	for line in tree:gmatch("[^\n]+") do
		if line:find(` {kind} "{label}"`, 1, true) then
			local id = line:match("@(%d+)")
			local y = line:match(" %-?%d+,(%-?%d+) %d+x%d+")
			if id and y then
				return { id = id, y = tonumber(y) :: number }
			end
		end
	end
	return nil
end

local WATCHED = {
	{ "text", "Codex" },
	{ "switch", "Codex on" },
	{ "button", "Actions for ada@example.com" },
	{ "button", "Add account" },
	{ "text", "Cursor" },
	{ "switch", "Cursor on" },
	{ "text", "Grok" },
	{ "switch", "Grok on" },
	{ "switch", "Devin on" },
	{ "button", "Connect a Devin account" },
}

local function watch(app: any): { [string]: Seen }
	local tree = app:tree()
	local out: { [string]: Seen } = {}
	for _, w in WATCHED do
		local s = seen(tree, w[1], w[2])
		if s then
			out[`{w[1]} {w[2]}`] = s
		end
	end
	return out
end

local function unmoved(before: { [string]: Seen }, after: { [string]: Seen }, step: string, swapped: { string }?)
	local b, a = before["text Codex"], after["text Codex"]
	expect(`{step}: Codex at {a and a.y}`).to_be(`{step}: Codex at {b and b.y}`)
	for name, was in before do
		local now = if table.find(swapped or {}, name) then was else after[name]
		expect(`{step}: {name} is {if now then "@" .. now.id else "gone"}`).to_be(`{step}: {name} is @{was.id}`)
	end
end

local function settle(app: any)
	app:frames(30)
end

test("Antigravity shows account errors without empty usage meters", function()
	local app = mount("providers_fixture.luau")
	app:resize(680, 650)
	settle(app)
	app:command("usage_unavailable")
	settle(app)
	expect(app:has('"Run agy usage to check your login."')).to_be(true)
	expect(app:has('"0%"')).to_be(false)
	app:command("sign_in_warning")
	settle(app)
	expect(app:has('"Could not check Antigravity sign-in."')).to_be(true)
	expect(app:has('"Run agy usage to check your login."')).to_be(false)
end)

test("Your agents changes in place, the page holding its scroll", function()
	local app = mount("providers_fixture.luau")
	app:resize(680, 500)
	settle(app)
	app:scroll("#scroll_step", 240)
	settle(app)
	local first = watch(app)
	expect(first["switch Codex on"]).never.to_be_nil()
	expect(first["switch Devin on"]).never.to_be_nil()

	app:click('role:switch "Codex on"')
	settle(app)
	expect(app:state("calls")).to_contain("set_enabled:codex:false")
	unmoved(first, watch(app), "switch off")
	app:click('role:switch "Codex on"')
	settle(app)
	unmoved(first, watch(app), "switch on")

	app:click('#scroll_step >> "Add account"')
	settle(app)
	expect(app:has('"Signing in to Codex"')).to_be(true)
	expect(app:tree():find('button "Cancel" [^\n]*focused') ~= nil).to_be(true)
	local signing = watch(app)
	unmoved(first, signing, "sign-in started", { "button Add account" })
	app:click('#scroll_step >> "Cancel"')
	settle(app)
	expect(app:state("calls")).to_contain("cancel:codex")
	expect(app:has('#scroll_step >> "Add account"')).to_be(true)
	unmoved(first, watch(app), "sign-in cancelled", { "button Add account" })
	first["button Add account"] = watch(app)["button Add account"]

	app:command("usage")
	settle(app)
	expect(app:has('"90%"')).to_be(true)
	expect(app:has('"v1.0.1"')).to_be(true)
	unmoved(first, watch(app), "usage moved")

	app:command("add_account")
	settle(app)
	expect(app:has('"bo@example.com"')).to_be(true)
	local with = watch(app)
	unmoved(first, with, "account added")
	expect(with["switch Grok on"] and with["switch Grok on"].id).to_be(first["switch Grok on"].id)
	app:command("remove_account")
	settle(app)
	expect(app:has('"bo@example.com"')).to_be(false)
	unmoved(first, watch(app), "account removed")
end)

test("Connect GitHub changes in place as its account and repositories do", function()
	local app = mount("github_fixture.luau")
	app:resize(680, 500)
	settle(app)
	local tree = app:tree()
	local disconnect = seen(tree, "button", "Disconnect")
	local choose = seen(tree, "button", "Choose on GitHub")
	local count = seen(tree, "text", "2 repositories")
	expect(disconnect).never.to_be_nil()
	expect(choose).never.to_be_nil()
	expect(count).never.to_be_nil()

	app:command("more_repos")
	settle(app)
	tree = app:tree()
	local three = seen(tree, "text", "3 repositories")
	expect(three and three.id).to_be(count and count.id)
	expect(app:has('"example/one and 2 more"')).to_be(true)
	local still = seen(tree, "button", "Choose on GitHub")
	expect(still and still.id).to_be(choose and choose.id)

	app:command("renamed")
	settle(app)
	tree = app:tree()
	expect(app:has('"octo-renamed"')).to_be(true)
	local after = seen(tree, "button", "Disconnect")
	expect(after and after.id).to_be(disconnect and disconnect.id)
	local kept = seen(tree, "text", "3 repositories")
	expect(kept and kept.id).to_be(count and count.id)
end)
