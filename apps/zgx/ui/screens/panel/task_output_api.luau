-- A background task's output and its Stop (src/chat.rs `chat.task_output`, `chat.stop_task`), behind one module so tests can stand in for the engine (ui/task_output_fixture.luau).

local M = {}

function M.read(session: string, task: string): any
	return ui.call("chat.task_output", { session = session, task = task })
end

function M.stop(session: string, task: string): any
	return ui.call("chat.stop_task", { session = session, task = task })
end

return M
