-- The panel home's host calls (src/session_home.rs), one place, so a fixture stands in for them.

local M = {}

local function call(name: string, arg: any): any
	local ok, promise = pcall(ui.call, name, arg)
	if ok then
		return promise
	end
	return {
		after = function(_self: any, _done: any, failed: ((any) -> ())?)
			if failed then
				failed({ message = "unsupported" })
			end
		end,
	}
end

function M.actions(space: string, device: string?): any
	return call("home.actions", { space = space, device = device })
end

function M.save_action(space: string, device: string?, draft: { [string]: any }): any
	local arg = table.clone(draft)
	arg.space, arg.device = space, device
	return call("home.save_action", arg)
end

function M.delete_action(space: string, device: string?, id: string): any
	return call("home.delete_action", { space = space, device = device, id = id })
end

function M.run_action(space: string, chat: string, device: string?, id: string): any
	return call("home.run_action", { space = space, chat = chat, device = device, id = id })
end

-- `skip` deletes without the teardown action. Answers `{ ok, failure? = { name?, reason, code?, output } }`.
function M.delete_worktree(at: { space: string, repo: string, device: string, worktree: string }, skip: boolean): any
	return call("home.delete_worktree", { space = at.space, repo = at.repo, device = at.device, worktree = at.worktree, skip = skip })
end

return M
