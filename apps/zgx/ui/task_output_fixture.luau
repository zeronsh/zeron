ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local api = require("@app/screens/panel/task_output_api") :: any
local state = require("@app/screens/panel/state")
local Output = require("@app/screens/panel/task_output")
Output.POLL_MS = 200

-- What the engine answers each read with (nil: it knows no such task), or the error a read fails with.
local answer = ui.state("test_output", (if api.unknown then nil else api.start or { text = "" }) :: any)
local failing = ui.state("test_output_error", nil :: string?)
local reads = ui.state("test_output_reads", 0)
local calls = ui.state("calls", {} :: { string })
local function call(what: string)
	local list = table.clone(calls:peek())
	table.insert(list, what)
	calls:set(list)
end

-- Answers as the next frame comes, with what the test set by then.
local function settle(value: () -> any, failure: () -> string?): any
	return {
		after = function(_, ok: (any) -> (), fail: ((any) -> ())?)
			ui.after(0, function()
				local err = failure()
				if err then
					if fail then
						fail({ message = err })
					end
				else
					ok(value())
				end
			end)
		end,
	}
end

api.read = function(_session: string, _task: string): any
	reads:set(reads:peek() + 1)
	return settle(function(): any
		return answer:peek()
	end, function(): string?
		return failing:peek()
	end)
end
api.stop = function(_session: string, task: string): any
	call(`stop:{task}`)
	return settle(function(): any
		return true
	end, function(): string?
		return nil
	end)
end

local key = state.key("chat-1", nil) :: string
local tab = state.open(key, "output", {
	chat = "chat-1",
	title = "dev server",
	data = { id = "b1", name = "dev server", command = "npm run dev -- --port 5173", since = os.time() - 125 },
})

return ui.column {
	w_full = true,
	h_full = true,
	Output.Output { key = key, tab = tab },
}
