ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local CommandPalette = require("@ds/command_palette")

local runs = ui.state("deliberate_runs", {} :: { string })
local function ran(id: string)
	local list = table.clone(runs:peek())
	table.insert(list, id)
	runs:set(list)
end

local function items(): { CommandPalette.Item }
	return {
		{
			id = "reload",
			label = "Reload Zeron",
			section = "App",
			keywords = "reload restart relaunch refresh quit app",
			deliberate = true,
			run = function()
				ran("reload")
			end,
		},
		{
			id = "open",
			label = "Open settings",
			section = "Actions",
			run = function()
				ran("open")
			end,
		},
	}
end

local open = ui.state("test_palette_open", true)
local root: CommandPalette.Page = { id = "root", title = "Zeron", items = items }

return CommandPalette { open = open, root = root, recent = ui.state("test_palette_recent", {} :: { string }) }
