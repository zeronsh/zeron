-- A background command's output in the panel (ui/screens/panel/task_output.luau), against a stand-in engine (ui/task_output_fixture.luau).

local TEXT = "#task-output-text-tab1"

local function open(): any
	local app = mount("task_output_fixture.luau")
	app:resize(520, 640)
	app:frames(5)
	return app
end

test("a running command's output opens with its command, its time and Stop", function()
	local app = open()
	expect(app:has('~"No output yet"')).to_be(true)
	expect(app:has('~"npm run dev -- --port 5173"')).to_be(true)
	expect(app:has('role:button "Stop dev server"')).to_be(true)
	expect(app:text("#task-output-clock-tab1")).to_contain("2m")
	app:set_state("test_output", { text = "ready on http://localhost:5173\n" })
	app:frames(20)
	expect(app:text(TEXT)).to_be("ready on http://localhost:5173\n")
	expect(app:has('~"No output yet"')).to_be(false)
	expect(app:has("#task-output-foot-tab1")).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("new output appears as it is printed, and the view keeps to its end", function()
	local app = open()
	local lines = {}
	for i = 1, 200 do
		table.insert(lines, `GET /api/items {i} 200`)
		if i % 50 == 0 then
			app:set_state("test_output", { text = table.concat(lines, "\n") })
			app:frames(20)
			expect(app:text(TEXT)).to_contain(`GET /api/items {i} 200`)
		end
	end
	expect(app:has('#task-output-scroll-tab1 >> ~"GET /api/items 200 200"')).to_be(true)
	app:set_state("test_output", { text = "older lines dropped\n", truncated = true })
	app:frames(20)
	expect(app:has('~"Showing the newest output"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("an ended command keeps its output, says how it ended and stops reading", function()
	local app = open()
	app:set_state("test_output", { text = "compiled 41 files\nerror: 1 test failed\n" })
	app:frames(20)
	app:set_state("test_output", {
		text = "compiled 41 files\nerror: 1 test failed\n",
		ended = { status = "failed", exit_code = 2, at = os.time() },
	})
	app:frames(20)
	expect(app:text(TEXT)).to_contain("error: 1 test failed")
	expect(app:has('~"Failed with code 2"')).to_be(true)
	expect(app:has('role:button "Stop dev server"')).to_be(false)
	local reads = app:state("test_output_reads")
	app:frames(60)
	expect(app:state("test_output_reads")).to_be(reads)
	expect(app:error()).to_be(nil)
end)

test("a command the engine has let go of keeps the output last read", function()
	local app = open()
	app:set_state("test_output", { text = "watching for changes\n" })
	app:frames(20)
	app:set_state("test_output", nil)
	app:frames(20)
	expect(app:text(TEXT)).to_be("watching for changes\n")
	expect(app:has('~"Ended"')).to_be(true)
	expect(app:has('role:button "Stop dev server"')).to_be(false)
end)

test("a stopped command says so, and Stop asks the engine", function()
	local app = open()
	app:set_state("test_output", { text = "serving\n" })
	app:frames(20)
	app:click('role:button "Stop dev server"')
	app:frames(5)
	expect(app:state("calls")).to_contain("stop:b1")
	app:set_state("test_output", { text = "serving\n", ended = { status = "stopped", exit_code = 143 } })
	app:frames(20)
	expect(app:has('~"Stopped"')).to_be(true)
	expect(app:has('~"Failed with code"')).to_be(false)
end)

test("output the agent doesn't share shows the not-available state", function()
	local app = open()
	app:set_state("test_output", { text = "", unavailable = true })
	app:frames(20)
	expect(app:has('~"Output not available"')).to_be(true)
	expect(app:has('~"doesn\'t share what its background commands print"')).to_be(true)
	expect(app:has('role:button "Stop dev server"')).to_be(true)
end)

test("an engine without the call, or out of reach, shows the not-available state", function()
	local app = open()
	app:set_state("test_output_error", "update")
	app:frames(20)
	expect(app:has('~"Output not available"')).to_be(true)
	expect(app:has('~"Update Zeron"')).to_be(true)
	app:set_state("test_output_error", "offline")
	app:frames(20)
	expect(app:has('~"can\'t reach"')).to_be(true)
end)

test("a task the engine never knew shows the not-available state", function()
	local app = mount("task_output_unknown_fixture.luau")
	app:resize(520, 640)
	app:frames(20)
	expect(app:has('~"Output not available"')).to_be(true)
end)
