-- Your card: the real step (screens/onboarding/card), in setup's window,
-- fed by the styleguide's made-up Zeron (styleguide/fixtures/setup). The
-- card is a made-up member's, dealt as a claim deals it; the step draws
-- the rest itself (the glow of its sky, the address, the ways to share it
-- in the footer's middle), so this page is the step as it ships.
--
-- Share on X and Copy link are the app's: a click opens X's draft in the
-- browser or writes the link to the clipboard (the step calls the host
-- itself, out of the fixture's reach).

local ds = require("@ds")
local fixture = require("@styleguide/fixtures/setup")
local card = require("@screens/onboarding/card")

local shown = ui.state("ex_card_shown", "claimed")
local run = ui.state("ex_card_run", "first")

type Scene = fixture.Scene

return {
	id = "ex_card",
	title = "Your card",
	source = "screens/onboarding/card.luau",
	about = "The real step, right after the username is claimed: your member card dealt onto a glow of its own sky, its address under it, Share on X and Copy link in the footer's middle, and Continue alone at the right. Opened without a card (a relaunch here), it asks Zeron for yours and the room stays empty until it comes; if it can't be had, the step says so and Continue becomes Try again. Welcome back is someone who already had Zeron: the card is the first step, with nothing behind it.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "claimed", label = "Claimed" },
				{ value = "asking", label = "Asking" },
				{ value = "failed", label = "Couldn't load" },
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
				local s = shown:peek()
				return {
					step = "card",
					welcome = run:peek() == "welcome",
					-- Claimed: the card the claim answered, shown at once.
					card = if s == "claimed" then fixture.CARD else nil,
					zeron = if s == "asking"
						then { username = { wait = true } }
						elseif s == "failed" then { username = { value = "mara" }, card = { word = "offline" } }
						else nil,
				}
			end,
			screen = function(): Node
				return card {
					on_back = fixture.note("on_back: actions.back(), to Make it yours (past the username, yours for good)."),
					on_continue = fixture.note("on_continue: actions.next(), on to naming your organization."),
					open_url = function(url: string)
						fixture.note(`open_url: the draft on X, {url}`)()
					end,
					copy = function(text: string)
						fixture.note(`clipboard: {text}`)()
					end,
				}
			end,
		}
	end,
}
