-- Onboarding: a step of setup, in its frame.

local Frame = require("@ds/onboarding_frame")
local TextField = require("@ds/text_field")
local Surface = require("@ds/surface")
local kit = require("@demos/kit")

local team = ui.state("ob_team", "")

return {
	id = "onboarding_blocks",
	title = "Onboarding",
	about = "Setup's steps stand in a frame: a step (its dots, its way back and on) round a form (a title, a line, what it asks).",
	demo = function()
		return kit.page(
			kit.block(
				"A step of setup",
				Surface {
					kind = "sunken",
					w = 680,
					h = 500,
					relative = true,
					overflow = "hidden",
					Frame.Step {
						step = 2,
						count = 4,
						back = Frame.Back {},
						aside = Frame.Quiet { label = "Skip for now" },
						continue = { label = "Continue" },
						Frame.Form {
							title = "Name your team",
							body = "It's what your teammates see when they join.",
							TextField { value = team, name = "Team name", placeholder = "Your company or team", size = "lg", w_full = true },
						},
					},
				}
			)
		)
	end,
}
