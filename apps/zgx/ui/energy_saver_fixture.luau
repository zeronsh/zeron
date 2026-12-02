-- Headless energy policy probe: no system power setting is changed.
local energy = require("@app/screens/settings/energy")
local motion = require("@ds/motion")
local material = require("@ds/material")
return ui.column {
	ui.text { id = "saving", function() return tostring(energy.active:get()) end },
	ui.text { id = "ui-reduced", function() return tostring(motion.reduced()) end },
	ui.text { id = "transparent", function() return tostring(material.see_through()) end },
	ui.text { id = "normal-motion", function() return tostring(motion.reduce:get()) end },
	ui.text { id = "normal-glass", function() return tostring(material.frosted:get()) end },
}
