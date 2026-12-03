--!strict

local M = {}

local function made(name: string, value: any): any
	if value == nil then
		return nil
	end
	local ok, token = pcall(ui.call_sync, name, value)
	return if ok then token else value
end

function M.file(path: string?): string?
	return made("zeron.file_token", path)
end

function M.block(value: any): string?
	return made("zeron.block_token", value)
end

return M
