--!strict
-- Service extension point for the Pen parity lanes (reports/CONTRACT-01.md).
-- A lane ships engine/ext/pNN_<name>.luau returning
--   { id = "16-code", install = function(env) ... end }
-- where env = { zeron, serve, emit, held, exclusive, tell_changed }.
-- `serve(name, fn)` registers a service call exactly like service.luau's own.
-- The build writes engine/parity_ext_index.luau listing the modules in order.
local M = {}
M.errors = {} :: { string }

function M.install(list: { any }?, env: any): number
	local index = list
	if index == nil then
		local ok, res = pcall(function() return require("./parity_ext_index") end)
		if not ok then
			table.insert(M.errors, `index: {tostring(res)}`)
			print(`Design Lab service extensions: {tostring(res)}`)
			return 0
		end
		index = res
	end
	local n = 0
	for i, ext in index :: { any } do
		if type(ext) == "table" and type(ext.install) == "function" then
			local ok, err = pcall(ext.install, env)
			if ok then
				n += 1
			else
				local msg = `Design Lab service extension {ext.id or i}: {tostring(err)}`
				table.insert(M.errors, msg)
				print(msg)
			end
		end
	end
	return n
end

return M
