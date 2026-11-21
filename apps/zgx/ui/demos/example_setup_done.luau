-- You're all set: the real ending (screens/onboarding/done) at the end of
-- the way through without an account, in setup's window, its state set by
-- the styleguide's fixture (styleguide/fixtures/setup). All set shows the
-- same screen signed in. The device summary this page used to draw (the
-- look, sync, GitHub and the agents a line each, Add a project) isn't in
-- the app.

local fixture = require("@styleguide/fixtures/setup")
local done = require("@screens/onboarding/done")

type Scene = fixture.Scene

return {
	id = "ex_setup_done",
	title = "You're all set",
	source = "screens/onboarding/done.luau",
	about = "The real ending of setup without an account (signed out at Sign in): the chats stay on this Mac, and the way into Zeron. The same screen as All set, which shows it signed in; there is one ending in the app.",
	demo = function()
		return fixture.stage {
			key = function(): string
				return "skipped"
			end,
			scene = function(): Scene
				return { step = "done", path = "skipped" }
			end,
			screen = function(): Node
				return done { on_back = fixture.note("on_back: actions.back(), to Your agents.") }
			end,
		}
	end,
}
