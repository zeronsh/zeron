local store = require("@app/screens/chat/store")

local function long(n: number): { any }
	local out = {}
	for i = 1, n do
		table.insert(out, { id = `u{i}`, role = "user", text = `Question number {i}: how does part {i} work?` })
		table.insert(out, {
			id = `a{i}`,
			role = "assistant",
			text = `Part {i} works like this.\n\nIt reads its input, then it writes **its answer**, then it stops.`,
			model = "Opus",
		})
	end
	return out
end

local node = require("./shell_fixture")

local stub = store :: any
stub.refresh_models = function(): any
	return { after = function() end }
end
local opened: string? = nil
stub.open = function(id: string?)
	if id == opened then
		return
	end
	opened = id
	if not id then
		return
	end
	store.messages:set(long(30))
	store.draft:set { id = "", text = "" }
	store.session:set { id = id, state = "ready", title = "Fix the build", project = "atlas", model = "opus", effort = "high", access = "full", plan = false }
end

return node
