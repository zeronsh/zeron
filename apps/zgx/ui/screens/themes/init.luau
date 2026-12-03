--!strict

local settings = require("@app/screens/shell/settings")
local page = require("@app/screens/themes/page")

settings.add {
	id = "themes",
	title = "Themes",
	icon = "palette",
	view = page.View,
	group = "Customize",
	before = "archived",
}

return {}
