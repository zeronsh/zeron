local ds = require("@ds")
ds.setup()
local Visual = require("@ds/visual")

return ui.column {
	id = "reply",
	w_full = true,
	Visual { id = "v:waiting", title = "Latency", path = "/nowhere/v_waiting-visual.luau" },
}
