local M = {}

export type State = "restoring" | "signed_out" | "waiting" | "signed_in"
export type Failure = "cancelled" | "denied" | "timed_out" | "offline" | "expired" | "failed"
export type User = { id: string, email: string, first_name: string? }
export type Account = { state: State, user: User?, failure: Failure?, env: string, organization_id: string? }

M.account = ui.shared("account", { state = "signed_out", env = "none" } :: Account)

M.state = ui.computed(function(): State
	return (M.account:get() :: Account).state
end)
M.user = ui.computed(function(): User?
	return (M.account:get() :: Account).user
end)
M.failure = ui.computed(function(): Failure?
	return (M.account:get() :: Account).failure
end)
M.signed_in = ui.computed(function(): boolean
	return M.state:get() == "signed_in"
end)
M.env = ui.computed(function(): string
	return (M.account:get() :: Account).env
end)

local attempt = 0

export type Kind = "create" | "existing"
function M.sign_in(kind: Kind, done: ((User?, Failure?) -> ())?)
	attempt += 1
	local mine = attempt
	ui.call("account.sign_in", kind):after(function(answer: unknown)
		local account = answer :: Account
		if mine == attempt and done then
			done(account.user, nil)
		end
	end, function(err: any)
		if mine == attempt and done then
			done(nil, err.message :: Failure)
		end
	end)
end

function M.cancel()
	attempt += 1
	ui.invoke("account.cancel")
end

function M.sign_out(done: (() -> ())?)
	attempt += 1
	ui.call("account.sign_out"):after(function()
		if done then
			done()
		end
	end, function() end)
end

local SAYS: { [string]: string } = {
	cancelled = "account.auth.says.cancelled",
	denied = "account.auth.says.denied",
	timed_out = "account.auth.says.timed_out",
	offline = "account.auth.says.offline",
	expired = "account.auth.says.expired",
	failed = "account.auth.says.failed",
}

function M.says(failure: string?): string?
	return if failure then ui.t(SAYS[failure] or SAYS.failed):get() else nil
end

return M
