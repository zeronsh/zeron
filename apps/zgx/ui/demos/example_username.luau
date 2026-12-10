-- Claim your username: the real step (screens/onboarding/username), in
-- setup's window, fed by the styleguide's made-up Zeron
-- (styleguide/fixtures/setup). Each state is a name typed and what Zeron
-- answers for it; the step draws the rest itself, so this page is the step
-- as it ships. A claim's own states (saving, refused) come from pressing
-- Continue, as in the app.

local fixture = require("@styleguide/fixtures/setup")
local username = require("@screens/onboarding/username")
local ds = require("@ds")

local shown = ui.state("ex_un_state", "free")
local run = ui.state("ex_un_run", "first")

type Scene = fixture.Scene

local SCENES: { [string]: { seed: string?, zeron: fixture.Zeron? } } = {
	free = { seed = "mara" },
	asking = { zeron = { username = { wait = true } } },
	empty = {},
	checking = { seed = "mara_okafor", zeron = { check = { wait = true } } },
	taken = { seed = "theo" },
	reserved = { seed = "admin" },
	invalid = { seed = "mara okafor" },
	short = { seed = "ma" },
	unknown = { seed = "mara", zeron = { check = { word = "offline" } } },
	refused = { seed = "mara", zeron = { claim = { word = "rate_limited", ms = 500 } } },
}

return {
	id = "ex_username",
	title = "Claim your username",
	source = "screens/onboarding/username.luau",
	about = "The real step, right after sign-in for an account with no username: one field, the address it makes, and a beat after the typing stops what Zeron says of it. Each state is a name typed and Zeron's answer; Asking is the step before Zeron has said whether the account has one (the field stays hidden). Claim refused shows on Continue. Welcome back is someone who already had Zeron: no Back, Not now beside the way on.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "free", label = "Free" },
				{ value = "asking", label = "Asking" },
				{ value = "empty", label = "Empty" },
				{ value = "checking", label = "Checking" },
				{ value = "taken", label = "Taken" },
				{ value = "reserved", label = "Reserved" },
				{ value = "invalid", label = "Invalid" },
				{ value = "short", label = "Short" },
				{ value = "unknown", label = "Unreachable" },
				{ value = "refused", label = "Claim refused" },
			},
			state = shown,
			also = ui.row {
				gap = "$space.2",
				items = "center",
				ds.Text { "Run", style = "caption", tone = "tertiary" },
				ds.Segmented {
					value = run,
					label = "Run",
					options = { { value = "first", label = "First run" }, { value = "welcome", label = "Welcome back" } },
				},
			},
			key = function(): string
				return `{shown:get()}/{run:get()}`
			end,
			scene = function(): Scene
				local s = SCENES[shown:peek()] or SCENES.free
				return { step = "username", welcome = run:peek() == "welcome", seed = s.seed, zeron = s.zeron }
			end,
			screen = function(scene: Scene): Node
				return username {
					opens_with = scene.seed,
					on_back = fixture.note("on_back: actions.back(), to Make it yours."),
					on_not_now = fixture.note("on_not_now: actions.finish(), into Zeron for now."),
					on_claimed = fixture.note("on_claimed: actions.claimed_username(card), on to Your card."),
					on_has_one = fixture.note("on_has_one: actions.has_username(), past this step."),
					on_signed_out = fixture.note("on_signed_out: actions.signed_out(), back to Sign in."),
				}
			end,
		}
	end,
}
