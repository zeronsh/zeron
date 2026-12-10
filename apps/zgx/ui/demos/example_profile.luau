-- Settings: a profile. Who you are to your team, with your member card
-- beside the fields as the live preview of it: your photo, name and title,
-- your username and address, the card (it tilts and shines under the
-- pointer, your name on it changing as you type it) and the ways to share
-- it, the devices you're signed in on and their signing keys, signing out,
-- and an account deletion that makes you type your address. Where the
-- window is too narrow for two columns, the card stands over the fields.
-- The page is the app's own (screens/settings/profile `view`) on a fake
-- edge (styleguide/fixtures/settings): the switch sets whether you have a
-- card and whether you're signed in; a save, a photo, a sign-out and a
-- delete go to the fake edge and answer as it would.

local ds = require("@ds")
local kit = require("@demos/example_kit")

local shown = ui.state("ex_pr_state", "card")
-- The window's width (the demo's switch): settings' own, or one too narrow
-- for the list of pages, which goes, and for two columns.
local width = ui.state("ex_pr_width", "full")
local FULL, NARROW = 900, 560

return {
	id = "ex_profile",
	title = "Profile",
	about = "Settings → Account, the app's own screen on a fake edge: your photo, name and title as your team sees them, with your member card beside the fields as the live preview (your name on it as you type), the ways to share it under it, the devices you're signed in on, and an account deletion that makes you type your email. A save that says how it went; an account with no card yet; signed out.",
	demo = function()
		return kit.with_settings(function(fixture: any): Node
			ui.effect(function()
				fixture.profile(shown:get())
			end)
			return kit.stage {
				states = {
					{ value = "card", label = "With a card" },
					{ value = "no_card", label = "No card yet" },
					{ value = "signed_out", label = "Signed out" },
				},
				state = shown,
				also = ds.Segmented {
					value = width,
					options = { { value = "full", label = "Full width" }, { value = "narrow", label = "Narrow" } },
					label = "Window width",
				},
				w = function(): number
					return if width:get() == "narrow" then NARROW else FULL
				end,
				h = 640,
				kit.settings {
					page = "profile",
					kit.real(function(): Node
						return fixture.screens.profile.view()
					end),
				},
			}
		end)
	end,
}
