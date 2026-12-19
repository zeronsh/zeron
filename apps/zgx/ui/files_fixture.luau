ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local stub = require("@app/files_stub")
local Files = require("@app/screens/files")
local Workspace = require("@app/screens/files/workspace")

local generation = ui.state("test_files_generation", 1)
local built_generation = generation:peek()

local session = ui.state("test_files_session", { id = "chat-1", cwd = "/proj" } :: any)

return ui.column {
	w_full = true,
	h_full = true,
	ui.presence(function(): string
		return tostring(generation:get())
	end, function(): Node
		if generation:peek() ~= built_generation then
			built_generation = generation:peek()
			Workspace.forget()
		end
		return Files.Pane {
			session = session,
			project = { id = "p1", path = "/proj", name = "proj" },
			on_add_to_chat = function(paths: { string }, root: string?)
				stub.note(`add:{table.concat(paths, "+")}@{root or ""}`)
			end,
			w_full = true,
			h_full = true,
		}
	end, { w_full = true, grow = 1, min_h = 0 }),
}
