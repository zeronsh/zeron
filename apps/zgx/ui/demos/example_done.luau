-- All set: the real ending (screens/onboarding/done), signed in, in
-- setup's window, with the onboarding state it reads set by the
-- styleguide's fixture (styleguide/fixtures/setup). You're all set shows
-- the same screen at the end of the way through without an account.

local fixture = require("@styleguide/fixtures/setup")
local done = require("@screens/onboarding/done")

local shown = ui.state("ex_done_shown", "owner")

type Scene = fixture.Scene

local SCENES: { [string]: Scene } = {
	owner = { step = "done", org = { name = "Halcyon Labs", admin = true }, invited = { "theo@halcyon.dev", "priya@halcyon.dev" } },
	alone = { step = "done", org = { name = "Halcyon Labs", admin = true } },
	member = { step = "done", org = { name = "Northwind Robotics", admin = false } },
	no_org = { step = "done" },
}

return {
	id = "ex_done",
	title = "All set",
	source = "screens/onboarding/done.luau",
	about = "The real ending of setup, signed in: the organization is ready, what was set up in a few lines (the organization and your place in it, who was invited in this run, that chats sync), and the way into it. Not a numbered step, so no dots. Its states are what the run did: made the organization and invited, made it alone, joined one as a member, or ended in none.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "owner", label = "Made, invited" },
				{ value = "alone", label = "Made, no invites" },
				{ value = "member", label = "Member" },
				{ value = "no_org", label = "No organization" },
			},
			state = shown,
			key = function(): string
				return shown:get()
			end,
			scene = function(): Scene
				return SCENES[shown:peek()] or SCENES.owner
			end,
			screen = function(): Node
				return done { on_back = fixture.note("on_back: actions.back(), to Your agents.") }
			end,
		}
	end,
}
