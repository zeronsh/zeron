local Find = require("@ds/markdown_find")

local req = ui.state("fn.req", {} :: { [string]: any })
local res = ui.state("fn.res", {} :: { [string]: any })

local function clone_plain(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local out: { [any]: any } = {}
	for k, item in v do
		out[k] = clone_plain(item)
	end
	return out
end

ui.command {
	id = "parse",
	title = "Parse",
	run = function()
		local r = req:peek()
		local list = Find.parse(r.text or "", r.opts)
		local total_count = 0
		if r.query and r.query ~= "" then
			for _, b in list do
				total_count += Find.count(b, r.query)
			end
		end
		local task_map = if (Find :: any).task_map then (Find :: any).task_map(list) else nil
		res:set({
			blocks = clone_plain(list),
			settled = Find.settled(list),
			count = total_count,
			task_map = if task_map then clone_plain(task_map) else nil,
		})
	end,
}

return ui.text { "Markdown footnotes parse fixture" }
