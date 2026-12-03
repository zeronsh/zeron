local asked, switching = pcall(ui.call_sync, "window.switching", nil)
if asked and switching == true then
	return ui.column {}
end

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
require("@app/screens/language")

if ui.shared("window", "onboarding"):peek() == "main" then
	require("@app/screens/plugins")
	local shell = require("@app/screens/shell")
	return shell()
end

local onboarding = require("@app/screens/onboarding")
local state = require("@app/screens/onboarding/state")
local actions = require("@app/screens/onboarding/actions")

actions.appearance(state.appearance:peek())

return onboarding()
