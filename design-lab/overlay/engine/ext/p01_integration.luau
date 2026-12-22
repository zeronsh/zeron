--!strict
-- Lane 01 service extension: local diagnostics for the parity build.
-- parity_status {} -> { extensions = { ids }, errors = { text }, tools = n, at = os.time() }
return {
	id = "01-integration",
	install = function(env: any)
		env.serve("parity_status", function(_args: any): any
			local ok, hub = pcall(function() return require("../parity_ext") end)
			local ids, errors = {}, {}
			local okIndex, index = pcall(function() return require("../parity_ext_index") end)
			if okIndex and type(index) == "table" then
				for i, ext in index do
					table.insert(ids, if type(ext) == "table" and type(ext.id) == "string" then ext.id else `ext{i}`)
				end
			else
				table.insert(errors, `index: {tostring(index)}`)
			end
			if ok and type(hub) == "table" then
				for _, e in hub.errors or {} do
					table.insert(errors, e)
				end
			end
			return { extensions = ids, errors = errors, at = os.time() }
		end)
	end,
}
