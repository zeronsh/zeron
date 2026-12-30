--!strict

local settings = require("@app/screens/shell/settings")
local page = require("@app/screens/templates/page")

settings.add {
	id = "templates",
	title = "Templates",
	icon = "gallery",
	view = page.View,
	group = "Customize",
	before = "archived",
}

return {}
