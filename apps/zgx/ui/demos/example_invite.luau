-- Invite your teammates: the real step (screens/onboarding/invite), in
-- setup's window, fed by the styleguide's made-up Zeron
-- (styleguide/fixtures/setup). Each state is the addresses typed and what
-- Zeron answers; a sending's own states (Sending…, one refused, nothing
-- sent) come from pressing Send, as in the app.

local fixture = require("@styleguide/fixtures/setup")
local invite = require("@screens/onboarding/invite")

local shown = ui.state("ex_inv_shown", "typing")

type Scene = fixture.Scene

local TWO = { "theo@halcyon.dev", "priya@halcyon.dev" }

local SCENES: { [string]: { seed: { string }?, invited: { string }?, zeron: fixture.Zeron? } } = {
	empty = {},
	typing = { seed = TWO },
	invalid = { seed = { "theo@halcyon.dev", "priya@halcyon.dev", "ines@halcyon" } },
	sent = { invited = TWO },
	refused = {
		seed = { "theo@halcyon.dev", "priya@halcyon.dev", "mara@halcyon.dev" },
		zeron = {
			invite = function(_org: string, emails: { string }): fixture.Reply
				local sent = table.clone(emails)
				local last = table.remove(sent)
				return { value = { sent = sent, failed = { { email = last, error = "exists" } } }, ms = 500 }
			end,
		},
	},
	nothing = { seed = TWO, zeron = { invite = { word = "offline", ms = 500 } } },
}

return {
	id = "ex_invite",
	title = "Invite your teammates",
	source = "screens/onboarding/invite.luau",
	about = "The real step, after naming the organization: addresses become chips as they're typed, one that can't be sent to says so under the field, and the way on sends them, Skip for now beside it until some have gone. Sent lists who got one. One refused and Nothing sent show on Send: the address Zeron wouldn't send to stays in the field, and the line under the title says why.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "empty", label = "Empty" },
				{ value = "typing", label = "Typing" },
				{ value = "invalid", label = "Invalid" },
				{ value = "sent", label = "Sent" },
				{ value = "refused", label = "One refused" },
				{ value = "nothing", label = "Nothing sent" },
			},
			state = shown,
			key = function(): string
				return shown:get()
			end,
			scene = function(): Scene
				local s = SCENES[shown:peek()] or SCENES.typing
				return {
					step = "invite",
					seed = s.seed,
					invited = s.invited,
					zeron = s.zeron,
					org = { name = "Halcyon Labs", admin = true },
				}
			end,
			screen = function(scene: Scene): Node
				return invite {
					opens_with = scene.seed,
					plain_addresses = true,
					on_back = fixture.note("on_back: actions.back(), to Your card (naming the organization is done for good)."),
					on_continue = fixture.note("on_continue: actions.next(), on to Connect GitHub."),
				}
			end,
		}
	end,
}
