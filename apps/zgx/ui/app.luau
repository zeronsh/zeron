local asked, switching = pcall(ui.call_sync, "window.switching", nil)
if asked and switching == true then
	return ui.column {}
end

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()

ui.task(function()
	local sans = ui.load_font("assets/fonts/ZeronGeist.ttf"):await()
	local italic = ui.load_font("assets/fonts/ZeronGeist-Italic.ttf"):await()
	local mono = ui.load_font("assets/fonts/ZeronGeistMono.ttf"):await()
	if sans and italic and mono then
		ui.theme.tokens { zeron = { font = { sans = sans[1], mono = mono[1] } } }
	end
end)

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
