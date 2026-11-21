-- Name your organization: the real step (screens/onboarding/org), in
-- setup's window, fed by the styleguide's made-up Zeron
-- (styleguide/fixtures/setup). Each state is a name typed and what Zeron
-- answers; making it (Creating…, refused) comes from pressing Continue, as
-- in the app.

local fixture = require("@styleguide/fixtures/setup")
local org = require("@screens/onboarding/org")

local shown = ui.state("ex_org_shown", "ready")

type Scene = fixture.Scene

local SCENES: { [string]: { seed: string?, zeron: fixture.Zeron? } } = {
	ready = { seed = "Halcyon Labs" },
	empty = {},
	asking = { zeron = { orgs = { wait = true } } },
	creating = { seed = "Halcyon Labs", zeron = { create_org = { wait = true } } },
	refused = { seed = "Halcyon Labs", zeron = { create_org = { word = "failed", ms = 500 } } },
	member = {
		zeron = { orgs = { value = { { id = "o1", organization_id = "org_northwind", name = "Northwind Robotics", role = "member" } } } },
	},
}

return {
	id = "ex_org_name",
	title = "Name your organization",
	source = "screens/onboarding/org.luau",
	about = "The real step, for someone signed in and in no organization: one field, the address the name makes under it, and the way on, which makes it and goes on to inviting to it. Asking is the step before Zeron has said whether the account is in one (the field stays hidden); In one already is an account Zeron says is a member somewhere: it works there and passes over this step, so the field never shows. Creating and Refused show on Continue.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "ready", label = "Ready" },
				{ value = "empty", label = "Empty" },
				{ value = "asking", label = "Asking" },
				{ value = "creating", label = "Creating" },
				{ value = "refused", label = "Refused" },
				{ value = "member", label = "In one already" },
			},
			state = shown,
			key = function(): string
				return shown:get()
			end,
			scene = function(): Scene
				local s = SCENES[shown:peek()] or SCENES.ready
				return { step = "org", seed = s.seed, zeron = s.zeron }
			end,
			screen = function(scene: Scene): Node
				return org {
					opens_with = scene.seed,
					on_back = fixture.note("on_back: actions.back(), to Your card."),
				}
			end,
		}
	end,
}
