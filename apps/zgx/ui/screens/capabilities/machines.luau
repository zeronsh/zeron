--!strict
-- Capabilities' machines: the account's devices by name, and the filter at the
-- page's head ("all", or a device's id). A capability either follows the
-- account (every machine) or lives on named ones.

local sessions = require("@account/sessions")

local M = {}

M.ALL = "all"
M.filter = ui.persist("capabilities_machine", M.ALL)

-- The account's machines, this one first.
M.list = ui.computed(function(): { sessions.Device }
	local out: { sessions.Device } = {}
	for _, d in sessions.devices:get() or {} do
		if d.here then
			table.insert(out, 1, d)
		else
			table.insert(out, d)
		end
	end
	return out
end)

-- More than one: the filter shows.
function M.several(): boolean
	return #M.list:get() > 1
end

function M.here(): sessions.Device?
	for _, d in M.list:get() do
		if d.here then
			return d
		end
	end
	return nil
end

function M.name(id: string?): string
	for _, d in M.list:get() do
		if d.id == id then
			return d.name
		end
	end
	return ui.t("capabilities.where.this_machine"):get()
end

-- This machine's name (the one whose engine the app talks to).
function M.here_name(): string
	local d = M.here()
	return if d then d.name else ui.t("capabilities.where.this_machine"):get()
end

function M.every(): string
	return ui.t("capabilities.where.every"):get()
end

-- A capability that lives on one machine, in a row's Where: "MacBook Pro only".
function M.only(id: string?): string
	return ui.t("capabilities.where.only", { machine = if id then M.name(id) else M.here_name() }):get()
end

-- The filter's choice, or nil for every machine. A device that left the
-- account reads as every machine.
function M.chosen(): string?
	local id = M.filter:get()
	if id == M.ALL or not M.several() then
		return nil
	end
	for _, d in M.list:get() do
		if d.id == id then
			return id
		end
	end
	return nil
end

-- Whether a capability `on` these machines (nil: every machine) passes the
-- filter.
function M.passes(on: { string }?): boolean
	local id = M.chosen()
	if id == nil or on == nil then
		return true
	end
	return table.find(on, id) ~= nil
end

function M.options(): { { value: string, label: string } }
	local out = { { value = M.ALL, label = ui.t("capabilities.where.all_machines"):get() } }
	for _, d in M.list:get() do
		table.insert(out, { value = d.id, label = d.name })
	end
	return out
end

return M
