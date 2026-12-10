-- Make it yours: the real step (screens/onboarding/appearance), in setup's
-- window. The step binds the app's own settings (the scheme, ds.material's
-- frosted, ds.look's accent); here the styleguide's fixture
-- (styleguide/fixtures/setup) hands it the page's own while it's built,
-- so a choice restyles this window only, as the app's restyles setup's,
-- never the gallery round it.

local fixture = require("@styleguide/fixtures/setup")
local appearance = require("@screens/onboarding/appearance")

local path = ui.state("ex_ap_path", "signed_in")

return {
	id = "ex_appearance",
	title = "Make it yours",
	source = "screens/onboarding/appearance.luau",
	about = "The real step, the first after sign-in on either way through: the colour scheme as three small windows, the window's material and the accent (ds.AppearancePicker), each taken by the window as it's picked, so the step is its own preview. Signed in, the way back is Sign out (back would be Sign in, which the account has passed); without an account, it's Back. Everything here is in Settings → Appearance too.",
	demo = function()
		return fixture.stage {
			also = fixture.path_switch(path),
			look = true,
			key = function(): string
				return path:get()
			end,
			scene = function(): fixture.Scene
				return { step = "appearance", path = path:peek() :: any }
			end,
			screen = function(): Node
				return appearance {
					on_back = fixture.note("on_back: actions.back(), to Sign in."),
					on_continue = fixture.note("on_continue: actions.next(), on to the next step."),
					-- The page's own choices, kept to its window.
					scheme = fixture.look.scheme,
					frosted = fixture.look.frosted,
					accent = fixture.look.accent,
				}
			end,
		}
	end,
}
