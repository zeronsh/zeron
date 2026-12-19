--!strict

local M = {}

export type Permission = {
	title: string,
	description: (name: string) -> string,
	grant: string,
	key: string,
}

local function known(words: string, key: string): Permission
	return setmetatable({
		description = function(name: string): string
			return ui.t(`{words}.description`, { name = name }):get()
		end,
		key = key,
	}, {
		__index = function(_, field: string): string?
			if field == "title" or field == "grant" then
				return ui.t(`{words}.{field}`):get()
			end
			return nil
		end,
	}) :: any
end

M.KNOWN = {
	["screen-recording"] = known("plugins.permissions.screen_recording", "capture"),
	accessibility = known("plugins.permissions.accessibility", "text"),
} :: { [string]: Permission }

function M.note(): Message
	return ui.t("plugins.permissions.note")
end

M.state = ui.shared("appshots.state", nil :: any)

function M.granted(permission: string): boolean
	local p = M.KNOWN[permission]
	local now = M.state:get()
	return p ~= nil and type(now) == "table" and now[p.key] == "ready"
end

function M.request(permission: string)
	local p = M.KNOWN[permission]
	if p then
		pcall(ui.invoke, "appshots.request", { which = p.key })
	end
end

function M.refresh()
	pcall(ui.invoke, "appshots.refresh", nil)
end

return M
