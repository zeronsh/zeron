--!strict

local M = {}

export type Item = { plugin: string, plugin_name: string, kind: string, id: string, label: string }

M.items = ui.shared("plugins.menus", {} :: { Item })

function M.entries(kind: string, context: { [string]: any }): { any }
	local out: { any } = {}
	local heading: string? = nil
	for _, item in M.items:peek() do
		if item.kind == kind then
			if heading ~= item.plugin then
				heading = item.plugin
				table.insert(out, { heading = item.plugin_name })
			end
			table.insert(out, {
				label = item.label,
				on_select = function()
					ui.invoke("plugins.menu", { plugin = item.plugin, id = item.id, context = context })
				end,
			})
		end
	end
	return out
end

function M.extend(entries: { any }, kind: string, context: { [string]: any }): { any }
	local extra = M.entries(kind, context)
	if #extra > 0 then
		table.insert(entries, { separator = true })
		for _, e in extra do
			table.insert(entries, e)
		end
	end
	return entries
end

return M
