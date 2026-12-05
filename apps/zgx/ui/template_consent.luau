ui.theme.strict("warn")
local ds = require("@ds")
local material = require("@ds/material")
ds.setup()

local consent = require("@screens/templates/consent")

local onboarding = require("@screens/onboarding/state")
local actions = require("@screens/onboarding/actions")
actions.apply_scheme(onboarding.appearance:peek())

return ui.column {
	w_full = true,
	h_full = true,
	relative = true,
	bg = function(): string
		return if material.frosted:get() then "$zeron.window" else "$background"
	end,
	consent.View(),
	ui.div { absolute = true, left = 0, right = 0, top = 0, h = "$space.7", window_drag = true },
}
