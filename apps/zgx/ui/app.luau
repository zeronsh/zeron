-- Zeron in zgx: the windows' entry. The design lint first (before anything
-- builds), then the design system's themes, then the window's screen: the
-- host says which (`window`): setup ("onboarding", the default), or the
-- main window ("main": the shell, screens/shell). Each screen is required
-- as `@app/screens/…`, so a trusted plugin can replace it whole.

-- While the window changes hands (a template switch's first load, which
-- only takes what ran before away: as the host says, `window.switching`),
-- nothing.
local asked, switching = pcall(ui.call_sync, "window.switching", nil)
if asked and switching == true then
	return ui.column {}
end

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()

-- Keep each text style's nominal weight while drawing the default Geist
-- families with lighter outlines. The bundled static faces cover startup.
ui.task(function()
	local sans = ui.load_font("assets/fonts/ZeronGeist.ttf"):await()
	local italic = ui.load_font("assets/fonts/ZeronGeist-Italic.ttf"):await()
	local mono = ui.load_font("assets/fonts/ZeronGeistMono.ttf"):await()
	if sans and italic and mono then
		ui.theme.tokens { zeron = { font = { sans = sans[1], mono = mono[1] } } }
	end
end)

-- The language chosen (Settings → General), before any screen builds.
require("@app/screens/language")

if ui.shared("window", "onboarding"):peek() == "main" then
	-- Plugins: their page in Settings, and what they're shown of Zeron.
	require("@app/screens/plugins")
	local shell = require("@app/screens/shell")
	return shell()
end

local onboarding = require("@app/screens/onboarding")
local state = require("@app/screens/onboarding/state")
local actions = require("@app/screens/onboarding/actions")

-- The look chosen in an earlier run.
actions.appearance(state.appearance:peek())

return onboarding()
