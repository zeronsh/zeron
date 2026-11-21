-- Connect GitHub: the real step (screens/onboarding/github), in setup's
-- window, with GitHub as the engine would report it (account/github's
-- `now`), made up by the styleguide's fixture (styleguide/fixtures/setup).
-- Its calls move it as the engine would: Connect asks for a code, Cancel
-- and Disconnect go back to the start. The failures are the host's own
-- words (src/github.rs).

local fixture = require("@styleguide/fixtures/setup")
local github = require("@screens/onboarding/github")

local shown = ui.state("ex_gh_shown", "idle")

local REPOS = { "halcyon-labs/atlas", "halcyon-labs/web", "mara-okafor/dotfiles" }

local NOW: { [string]: any } = {
	checking = { phase = "checking", repos = {} },
	idle = { phase = "idle", repos = {} },
	starting = { phase = "starting", repos = {} },
	waiting = { phase = "waiting", code = "8F2C-71DA", repos = {} },
	failed = { phase = "failed", failure = "The code expired before it was approved.", repos = {} },
	unavailable = { phase = "unavailable", failure = "Cloud isn't available for this account yet. Skip for now.", repos = {} },
	connected = { phase = "connected", account = "mara-okafor", repos = REPOS },
}

return {
	id = "ex_github",
	title = "Connect GitHub",
	source = "screens/onboarding/github.luau",
	about = "The real step, signed in only: GitHub for Cloud agents, optional, Skip for now beside the way on until it's connected. Settings → Cloud's own block (ds.GitHubBlock) in each phase the engine reports: checking where the account stands, not connected, contacting GitHub, the code to enter there, a code that expired, Cloud not offered to the account, and connected with the repositories Cloud can open.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "checking", label = "Checking" },
				{ value = "idle", label = "Not connected" },
				{ value = "starting", label = "Contacting" },
				{ value = "waiting", label = "Code" },
				{ value = "failed", label = "Expired" },
				{ value = "unavailable", label = "No Cloud" },
				{ value = "connected", label = "Connected" },
			},
			state = shown,
			key = function(): string
				return shown:get()
			end,
			scene = function(): fixture.Scene
				return { step = "github", github = NOW[shown:peek()] or NOW.idle }
			end,
			screen = function(): Node
				return github {
					on_back = fixture.note("on_back: actions.back(), to Invite your teammates."),
					on_continue = fixture.note("on_continue: actions.next(), on to Your agents."),
				}
			end,
		}
	end,
}
