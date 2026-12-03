local M = {}

export type Account = {
	slot: string?,
	login: string,
	avatar: string?,
	status: string,
}
export type Now = {
	phase: string,
	code: string?,
	account: string?,
	accounts: { Account }?,
	already: string?,
	repos: { string },
	failure: string?,
}

M.now = ui.shared("github", { phase = "checking", repos = {} } :: Now)

function M.load()
	local p = M.now:peek().phase
	if p == "starting" or p == "waiting" then
		return
	end
	ui.invoke("github.load")
end

function M.accounts(now: Now): { Account }
	local list = now.accounts
	if list and #list > 0 then
		return list
	end
	if now.phase == "connected" and now.account then
		return { { login = now.account, status = "connected" } }
	end
	return {}
end

function M.many(now: Now): boolean
	return #M.accounts(now) > 1
end

function M.connecting(now: Now): boolean
	return now.phase == "starting" or now.phase == "waiting"
end

function M.connect()
	ui.invoke("github.connect")
end

function M.cancel()
	ui.invoke("github.cancel")
end

function M.open()
	ui.invoke("github.open")
end

function M.choose()
	ui.invoke("github.choose")
end

function M.disconnect()
	ui.invoke("github.disconnect")
end

function M.forget(account: Account)
	if account.slot then
		ui.invoke("github.forget", { slot = account.slot })
	else
		M.disconnect()
	end
end

return M
