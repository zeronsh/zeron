local SIDE = "#shell-sidebar"
local LAUNCHED = "screens/shell/route.luau::shell_launch_opened"
local LAST = "screens/shell/route.luau::shell_last_route"

local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	return app
end

local function relaunch(): any
	local app = open()
	app:set_state(LAUNCHED, false)
	return app
end

local function history(app: any): { entries: { string }, at: number }
	return app:state("shell_route_history") :: any
end

test("a relaunch opens the session viewed last, even with another more recently active", function()
	local first = open()
	first:click(`{SIDE} >> role:button "Answer the review"`)
	first:frames(30)
	expect(first:state("shell_route_path")).to_be("/session/b2")
	expect(first:state("shell_last_route")).to_be("/session/b2")

	local app = relaunch()
	expect(app:state("shell_route_path")).to_be("/session/b2")
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_launch_opened")).to_be(true)
	expect(app:state("shell_route_path")).to_be("/session/b2")
	expect(history(app).entries).to_equal({ "/session/b2" })
	expect(app:has("#session-header")).to_be(true)
	expect(app:text("#page-title")).to_contain("Answer the review")
end)

test("a relaunch from settings opens the session under it", function()
	local first = open()
	first:click(`{SIDE} >> role:button "Tidy the tests"`)
	first:frames(10)
	first:command("shell.settings")
	first:frames(30)
	expect(first:state("shell_route_path")).to_be("/settings/general")
	expect(first:state("shell_last_route")).to_be("/session/a3")

	local app = relaunch()
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_route_path")).to_be("/session/a3")
end)

test("a relaunch left on a new chat stays on a new chat", function()
	local first = open()
	first:click(`{SIDE} >> role:button "Tidy the tests"`)
	first:frames(10)
	first:command("shell.new_chat")
	first:frames(30)
	expect(first:state("shell_last_route")).to_be("/")

	local app = relaunch()
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_launch_opened")).to_be(true)
	expect(app:state("shell_route_path")).to_be("/")
end)

test("a relaunch whose session was archived since opens the most recent", function()
	local first = open()
	first:set_state(LAST, "/session/z1")
	first:frames(30)

	local app = relaunch()
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_route_path")).to_be("/session/a4")
	expect(history(app).entries).to_equal({ "/session/a4" })
end)

test("a relaunch whose session is gone opens the most recent, after a moment for it to arrive", function()
	local first = open()
	first:set_state(LAST, "/session/gone")
	first:frames(30)

	local app = relaunch()
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_route_path")).to_be("/session/gone")
	app:frames(150)
	expect(app:state("shell_launch_opened")).to_be(true)
	expect(app:state("shell_route_path")).to_be("/session/a4")
	expect(history(app).entries).to_equal({ "/session/a4" })
end)

test("a relaunch whose session arrives late stays on it", function()
	local first = open()
	first:set_state(LAST, "/session/a4")
	first:frames(30)

	local app = relaunch()
	app:command("work")
	app:frames(10)
	expect(app:state("shell_launch_opened")).to_be(false)
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_launch_opened")).to_be(true)
	app:frames(150)
	expect(app:state("shell_route_path")).to_be("/session/a4")
	expect(history(app).entries).to_equal({ "/session/a4" })
end)

test("a link followed as it launches wins over where it was left", function()
	local first = open()
	first:click(`{SIDE} >> role:button "Answer the review"`)
	first:frames(30)

	local app = relaunch()
	app:set_state("app.link", { seq = 1, chat = "a2" })
	app:frames(5)
	expect(app:state("shell_route_path")).to_be("/session/a2")
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_route_path")).to_be("/session/a2")
	app:frames(30)
	expect(app:state("shell_last_route")).to_be("/session/a2")
end)

test("a first launch, nothing saved, opens the most recent", function()
	local app = relaunch()
	expect(app:state("shell_route_path")).to_be("/")
	app:command("arrive")
	app:frames(10)
	expect(app:state("shell_route_path")).to_be("/session/a4")
	expect(history(app).entries).to_equal({ "/session/a4" })
end)

-- A `zeron://settings/<page>` link a reply wrote (the host's `open_url` sets
-- it as `app.link`, `settings` a page's id, "" for none).
test("a Settings link opens its page, or Settings as it was left", function()
	local app = open()
	app:set_state("app.link", { seq = 1, settings = "providers" })
	app:frames(5)
	expect(app:state("shell_route_path")).to_be("/settings/providers")
	-- No page named: where Settings is, it stays.
	app:set_state("app.link", { seq = 2, settings = "" })
	app:frames(5)
	expect(app:state("shell_route_path")).to_be("/settings/providers")
	-- From the chats, with none named: the page it was last on (the next launch's).
	local next_launch = open()
	next_launch:set_state("app.link", { seq = 1, settings = "" })
	next_launch:frames(5)
	expect(next_launch:state("shell_route_path")).to_be("/settings/providers")
	expect(app:error()).to_be(nil)
	expect(next_launch:error()).to_be(nil)
end)
