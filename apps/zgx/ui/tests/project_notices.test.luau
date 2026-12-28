local NOTICE = 'role:status >> "Added comet on devbox"'
local UNDO = 'role:status >> role:button "Undo"'
local PAGE = "#settings-page"
local DIALOG = 'role:dialog "Remove “comet”?"'

local function run(app: any, commands: { string })
	for _, c in commands do
		app:command(c)
		app:frames(30)
		expect(app:error()).to_be_nil()
	end
end

local function open(commands: { string }): any
	local app = mount("project_notices_fixture.luau")
	app:resize(1200, 800)
	app:frames(30)
	run(app, commands)
	return app
end

local function calls(app: any): string
	return (app:state("calls") :: any) or ""
end

test("a project an agent adds is announced once, with its device and the chat that added it", function()
	local app = open { "notices.already_there", "notices.ready" }
	expect(app:count("role:status")).to_be(0)
	run(app, { "notices.agent" })
	expect(app:has(NOTICE)).to_be(true)
	expect(app:has('role:status >> "By “Ship the release”"')).to_be(true)
	run(app, { "notices.ready" })
	expect(app:count("role:status")).to_be(1)
	app:frames(700)
	expect(app:count("role:status")).to_be(0)
	run(app, { "notices.ready" })
	expect(app:count("role:status")).to_be(0)
end)

test("a person's project, and one added hours ago, come without a notice", function()
	local app = open { "notices.ready", "notices.person", "notices.hours_ago" }
	expect(app:count("role:status")).to_be(0)
end)

test("a notice whose chat is gone doesn't name it", function()
	local app = open { "notices.ready", "notices.author_gone" }
	expect(app:has('role:status >> "Added orphan on devbox"')).to_be(true)
	expect(app:has('role:status >> ~"By "')).to_be(false)
end)

test("a notice goes with its project", function()
	local app = open { "notices.ready", "notices.agent" }
	expect(app:has(NOTICE)).to_be(true)
	run(app, { "notices.removed" })
	expect(app:has(NOTICE)).to_be(false)
end)

test("Undo removes a project that has no sessions at once", function()
	local app = open { "notices.ready", "notices.agent" }
	app:click(UNDO)
	app:frames(30)
	expect(calls(app)).to_contain("delete_project:comet")
	expect(app:has(DIALOG)).to_be(false)
end)

for name, command in { ["a session"] = "notices.session", ["a subagent"] = "notices.subagent", ["an archived subagent"] = "notices.archived_subagent" } do
	test(`Undo asks first when the project's only chat is {name}`, function()
		local app = open { "notices.ready", "notices.agent", command }
		app:click(UNDO)
		app:frames(40)
		expect(calls(app)).never.to_contain("delete_project")
		expect(app:has(PAGE)).to_be(true)
		expect(app:has(`{DIALOG} >> ~"Its session is deleted for good, on every device."`)).to_be(true)
		app:click(`{DIALOG} >> role:button "Remove project"`)
		app:frames(30)
		expect(calls(app)).to_contain("delete_project:comet")
	end)
end

test("the confirm counts delegated chats and stops the ones running", function()
	local app = open { "notices.ready", "notices.agent", "notices.subagent" }
	app:click(UNDO)
	app:frames(40)
	expect(app:has(`{DIALOG} >> ~"It's running now and is stopped first."`)).to_be(true)
	expect(app:tree(PAGE)).to_contain("1 session · /home/sam/code/comet")
	app:click(`{DIALOG} >> role:button "Remove project"`)
	app:frames(30)
	local said = calls(app)
	local stop_at, delete_at = string.find(said, "stop:k1", 1, true), string.find(said, "delete_project:comet", 1, true)
	expect(stop_at ~= nil and delete_at ~= nil and stop_at < delete_at).to_be(true)
end)

test("the sidebar's own confirm counts them too", function()
	local app = open { "notices.ready", "notices.agent", "notices.subagent" }
	app:right_click('role:button "comet"')
	app:frames(20)
	app:click('role:menu >> ~"Remove…"')
	app:frames(30)
	expect(app:has('role:dialog "Remove project?" >> ~"permanently deletes its 1 session on devbox"')).to_be(true)
end)
