local ds = require("@ds")
ds.setup()
local route = require("@app/screens/shell/route")
route.open_session("unresolved")

local Panel = require("@app/screens/panel")
ui.command { id = "test.new_chat", title = "New Chat", run = function()
	route.new_chat("none")
end }

return Panel.Panel { no_project = true, w_full = true, h_full = true }
