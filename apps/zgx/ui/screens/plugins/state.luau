--!strict

local M = {}

export type Author = { kind: string, username: string? }
export type Item = {
	id: string,
	name: string,
	version: string,
	description: string?,
	author: Author,
	status: string,
	permissions: { string },
	allowed: { string },
	ask: { string },
	ui: { change: { string }?, replace: { string }? }?,
	tools: { any }?,
	mcp: boolean?,
	error: string?,
	own: boolean?,
	hash: string?,
	failed: string?,
	source: { kind: string, url: string?, ref: string? }?,
	update: { version: string, added: { string }, removed: { string }, refused: string? }?,
	-- "account": one switch for every device (absent: this device's own).
	scope: string?,
	default_off: boolean?,
}
export type Now = {
	state: string,
	replaced: { string }?,
	dirs: { plugins: string?, templates: string? }?,
	list: { Item },
}

M.now = ui.shared("plugins", { state = "loading", list = {} } :: Now)

M.list = ui.computed(function(): { Item }
	return M.now:get().list or {}
end)

M.waiting = ui.computed(function(): number
	local n = 0
	for _, p in M.now:get().list or {} do
		if p.status == "pending" or p.status == "tampered" then
			n += 1
		end
	end
	return n
end)

M.remote = ui.shared("plugins.remote", { state = "idle", list = {} } :: { device: string?, state: string, list: { Item } })

function M.device(): string?
	local d = M.remote:get().device
	return if type(d) == "string" and d ~= "" then d else nil
end

function M.target(device: string?)
	ui.invoke("plugins.target", device or ui.null)
end

M.shown = ui.computed(function(): { Item }
	if M.device() then
		return M.remote:get().list or {}
	end
	return M.list:get()
end)

function M.review(id: string, device: string?, device_name: string?)
	if device then
		ui.invoke("plugins.review", { id = id, device = device, device_name = device_name or "" })
	else
		ui.invoke("plugins.review", id)
	end
end

-- Whether its switch is the account's, never a device's.
function M.account(p: Item): boolean
	return p.scope == "account"
end

function M.set_off(id: string, off: boolean, device: string?): any
	return ui.call("plugins.set_off", { id = id, off = off, device = device })
end

function M.remove(id: string, device: string?): any
	return ui.call("plugins.remove", if device then { id = id, device = device } else id)
end

function M.new_plugin(name: string): any
	return ui.call("plugins.new", name)
end

function M.install(from: { path: string?, url: string?, device: string? }): any
	return ui.call("plugins.install", from)
end

function M.update(id: string, device: string?): any
	return ui.call("plugins.update", if device then { id = id, device = device } else id)
end

function M.check_updates(device: string?): any
	return ui.call("plugins.check_updates", if device then { device = device } else nil)
end

function M.open_folder(id: string?)
	ui.invoke("plugins.open_folder", id or ui.null)
end

return M
