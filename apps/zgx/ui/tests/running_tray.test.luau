local function snapshot(n: number, word: string): { any }
	local list = {}
	for i = 1, n do
		table.insert(list, { id = `b{i}`, kind = "process", name = `job {i}`, detail = `{word} {i}`, since = os.time() - 60 * i })
	end
	return list
end

local function rows(app: any): ({ [string]: string }, number)
	local out, count = {}, 0
	for line in app:tree():gmatch("[^\n]+") do
		local id, name = line:match('@(%d+) button "Stop (job %d+)"')
		if id then
			out[name] = id
			count += 1
		end
	end
	return out, count
end

test("the Running tray stays folded to its header until opened", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 600)
	app:frames(10)
	app:set_state("test_running_tasks", snapshot(20, "first"))
	app:frames(30)
	expect(app:has('role:button "Open Running"')).to_be(true)
	expect(app:has('role:tab "Fold Running"')).to_be(false)
	expect(app:has('~"20"')).to_be(true)
	expect(app:state("test_running_tray")).to_be(nil)
	app:set_state("test_running_tasks", snapshot(21, "second"))
	app:frames(30)
	expect(app:state("test_running_tray")).to_be(nil)
	expect(app:has('role:button "Open Running"')).to_be(true)
	app:click('role:button "Open Running"')
	app:frames(30)
	expect(app:state("test_running_tray")).to_be("tasks")
	expect(app:has('role:tab "Fold Running"')).to_be(true)
	local _, open = rows(app)
	expect(open).to_be(21)
	app:click('role:button "Stop job 3"')
	app:frames(5)
	expect(app:state("calls")).to_contain("stop:b3")
	expect(app:error()).to_be(nil)
end)

test("alternating snapshots of the same processes keep every row in place", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 900)
	app:frames(10)
	app:set_state("test_running_tasks", snapshot(20, "first"))
	app:set_state("test_running_tray", "tasks")
	app:frames(40)
	local before, count = rows(app)
	expect(count).to_be(20)
	for round = 1, 6 do
		local list = if round % 2 == 1 then snapshot(21, `round {round}`) else snapshot(20, `round {round}`)
		app:set_state("test_running_tasks", list)
		for _ = 1, 8 do
			app:frames(1)
			local now = rows(app)
			for i = 1, 20 do
				local name = `job {i}`
				expect(`{name} @{now[name]}`).to_be(`{name} @{before[name]}`)
			end
		end
		expect(app:state("test_running_tray")).to_be("tasks")
	end
	expect(app:error()).to_be(nil)
end)

local function agents(running: number, done: number): { any }
	local list = {}
	for i = 1, running do
		table.insert(list, { id = `a{i}`, kind = "agent", name = `agent {i}` })
	end
	for i = 1, done do
		table.insert(list, { id = `f{i}`, kind = "agent", name = `old agent {i}`, ended = if i % 3 == 0 then "failed" else "done", failed = i % 3 == 0 or nil })
	end
	return list
end

local function shown(app: any, label: string): boolean
	for line in app:tree():gmatch("[^\n]+") do
		if line:find(`button "{label}"`, 1, true) then
			return not line:find(" hidden", 1, true) and not line:find(" 0x0", 1, true)
		end
	end
	return false
end
local function list_height(app: any): number
	for line in app:tree():gmatch("[^\n]+") do
		local h = line:match("scroll %-?%d+,%-?%d+ %d+x(%d+)$")
		if h then
			return tonumber(h) :: number
		end
	end
	return 0
end

test("a long list of subagents stays one folded line, then one list that scrolls", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 500)
	app:frames(10)
	app:set_state("test_running_tasks", agents(17, 33))
	app:frames(30)
	expect(app:has('role:button "Open Subagents"')).to_be(true)
	expect(app:has('role:button "Open Running"')).to_be(false)
	expect(shown(app, "Open agent 1")).to_be(false)
	app:click('role:button "Open Subagents"')
	app:frames(30)
	expect(shown(app, "Open agent 1")).to_be(true)
	expect(app:has('role:button "Show 33 finished"')).to_be(true)
	expect(app:has('role:button "Open old agent 1"')).to_be(false)
	local cap = list_height(app)
	expect(cap > 0 and cap <= 216).to_be(true)
	app:click('role:button "Open agent 2"')
	expect(app:state("calls")).to_contain("open:a2")
	app:scroll('role:button "Open agent 5"', 2000)
	app:frames(10)
	app:click('role:button "Show 33 finished"')
	app:frames(30)
	expect(app:has('role:button "Hide 33 finished"')).to_be(true)
	expect(shown(app, "Open old agent 1")).to_be(true)
	expect(list_height(app)).to_be(cap)
	expect(app:error()).to_be(nil)
end)

test("with nothing running the tray stays for whoever has it open, and goes when folded", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 500)
	app:frames(10)
	app:set_state("test_running_tasks", agents(2, 3))
	app:set_state("test_running_tray", "agents")
	app:frames(30)
	expect(app:has('role:tab "Fold Subagents"')).to_be(true)
	app:set_state("test_running_tasks", agents(0, 5))
	app:frames(30)
	expect(app:has('role:tab "Fold Subagents"')).to_be(true)
	expect(app:has('role:button "Open old agent 1"')).to_be(true)
	app:click('role:tab "Fold Subagents"')
	app:frames(30)
	expect(app:state("test_running_tray")).to_be(nil)
	expect(app:has('role:button "Open Subagents"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("a command of several lines shows on one line in its row", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 600)
	app:frames(10)
	app:set_state("test_running_tasks", {
		{ id = "b1", kind = "process", name = "Check the build", detail = "cd repo\n  cargo check\ncargo test", since = os.time() - 5 },
	})
	app:frames(20)
	app:click('role:button "Open Running"')
	app:frames(30)
	expect(app:has('~"cd repo cargo check cargo test"')).to_be(true)
	expect(app:has('~"cargo check\ncargo test"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("a running command's row opens its output, and its Stop only stops", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 600)
	app:frames(10)
	app:set_state("test_running_tasks", snapshot(2, "tail -f"))
	app:set_state("test_running_tray", "tasks")
	app:frames(30)
	expect(app:has('role:button "Show output of job 1"')).to_be(true)
	app:click('role:button "Show output of job 2"')
	app:frames(5)
	expect(app:state("calls")).to_contain("open:b2")
	app:click('role:button "Stop job 1"')
	app:frames(5)
	expect(app:state("calls")).to_contain("stop:b1")
	expect(app:state("calls")).never.to_contain("open:b1")
	expect(app:error()).to_be(nil)
end)

test("an ended command stays as a finished row that still opens, without Stop", function()
	local app = mount("running_tray_fixture.luau")
	app:resize(700, 600)
	app:frames(10)
	local list = snapshot(1, "npm run dev")
	table.insert(list, { id = "b9", kind = "process", name = "cargo test", since = os.time() - 90, ended = "ended" })
	table.insert(list, { id = "b8", kind = "process", name = "cargo build", since = os.time() - 90, ended = "Failed with code 101", failed = true })
	app:set_state("test_running_tasks", list)
	app:set_state("test_running_tray", "tasks")
	app:frames(30)
	expect(app:has('role:button "Show 2 finished"')).to_be(true)
	app:click('role:button "Show 2 finished"')
	app:frames(30)
	expect(app:has('role:button "Show output of cargo test"')).to_be(true)
	expect(app:has('~"Ended"')).to_be(true)
	expect(app:has('~"Failed with code 101"')).to_be(true)
	expect(app:has('role:button "Stop cargo test"')).to_be(false)
	app:click('role:button "Show output of cargo test"')
	app:frames(5)
	expect(app:state("calls")).to_contain("open:b9")
	expect(app:error()).to_be(nil)
end)
