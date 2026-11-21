-- Settings: providers. The coding agents on a device and the accounts
-- they sign in with. The page is the app's own (screens/settings/providers
-- `view`) on a fake engine (styleguide/fixtures/settings): what is on it is
-- what ships, and follows every change to it. The switch over it sets what
-- the engine says (the agents listed, a sign-in under way or failed, the
-- device being looked at, the device not answering); the rest is the real
-- screen's to do: the cards, the plan windows, the way to add an account,
-- the agent's settings from its card, Codex's resets, the agents still to
-- install and the registry's a page away.

local kit = require("@demos/example_kit")

local shown = ui.state("ex_pv_state", "ready")

return {
	id = "ex_providers",
	title = "Providers",
	about = "Settings → Providers, the app's own screen on a fake engine: the agents on a device, each with the accounts it signs in with, how much of each plan is used, and the way to add or switch one; a sign-in under way and one that failed, in place; Codex's banked resets offered where a limit is hit; each agent's settings from its card; the agents still to install. And what shows while the device is checked, and when it can't be.",
	demo = function()
		return kit.with_settings(function(fixture: any): Node
			ui.effect(function()
				fixture.providers(shown:get())
			end)
			return kit.stage {
				states = {
					{ value = "ready", label = "Ready" },
					{ value = "signing_in", label = "Signing in" },
					{ value = "failed", label = "Sign-in failed" },
					{ value = "looking", label = "Looking" },
					{ value = "unavailable", label = "Unavailable" },
				},
				state = shown,
				w = 900,
				h = 640,
				kit.settings {
					page = "providers",
					kit.real(function(): Node
						return fixture.screens.providers.view()
					end),
				},
			}
		end)
	end,
}
