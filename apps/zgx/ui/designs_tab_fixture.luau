-- The main window with Design Lab on, for tests/designs_tab.test.luau: the
-- orchestrators' sample world (ui/orchestrator_fixture.luau) and the plugin's
-- page listed, its boards opened as the plugin opens them.

local node = require("./orchestrator_fixture")
local route = require("@app/screens/shell/route")
local Panel = require("@app/screens/panel")

local pages = ui.shared("plugins.pages", {} :: { any })
local function on(listed: boolean)
	pages:set(if listed then { { plugin = "design-lab", plugin_name = "Design Lab", id = "workspace", title = "Designs", icon = "palette" } } else {})
end
on(true)

ui.command { id = "designs.off", title = "Design Lab off", run = function()
	on(false)
end }
ui.command { id = "designs.page", title = "Designs", run = function()
	route.plugin_page("design-lab", "workspace")
end }
ui.command { id = "designs.chat", title = "A chat", run = function()
	route.open_session("own-relay")
end }
for _, name in { "Tokens", "Aurora" } do
	ui.command { id = `designs.open_{name}`, title = `Open {name}`, run = function()
		Panel.open_plugin_tab(nil, {
			plugin = "design-lab",
			kind = "design",
			title = name,
			icon = "palette",
			page = { plugin = "design-lab", id = "workspace" },
			data = { key = name, did = name },
		})
	end }
end

return node
