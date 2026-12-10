-- Your agents: the real step (screens/onboarding/providers), in setup's
-- window, with the agents on this Mac as the engine would publish them
-- (account/agents' `now`), made up by the styleguide's fixture
-- (styleguide/fixtures/setup). Its calls change them as the engine would:
-- a sign-in waits on the browser, a switch flips, an install runs a
-- moment and lands.

local fixture = require("@styleguide/fixtures/setup")
local providers = require("@screens/onboarding/providers")

local shown = ui.state("ex_sa_shown", "found")
local path = ui.state("ex_sa_path", "signed_in")

local agent, account = fixture.agent, fixture.account

-- The agents a state starts from.
local function model(s: string): { any }
	local installed = s ~= "none" and s ~= "installing"
	local list = {
		agent("claude-code", "Claude Code", "claude", installed, {
			account("cc1", "mara@halcyon.dev", "Max", 0.35, 0.52),
		}),
		agent("codex", "Codex", "openai", installed, {
			account("cx1", "mara@halcyon.dev", "Pro", 0.2, 0.5),
		}),
		agent("cursor", "Cursor", "cursor", installed, {}),
		agent("grok", "Grok", "grok", false, {}),
	}
	if s == "signing" then
		list[3].login = "waiting"
	elseif s == "failed" then
		list[3].login = "failed"
	elseif s == "installing" then
		list[1].installing = true
	end
	return list
end

return {
	id = "ex_setup_agents",
	title = "Your agents",
	source = "screens/onboarding/providers.luau",
	about = "The real step, the last numbered one on either way through: the coding agents on this Mac in Settings → Providers' own cards (ds.ProviderCard), each with its version and switch, its accounts with plan and usage, and the way to connect another at its foot. A sign-in waiting or failed in that foot; still looking; none installed (install one, or skip); an install under way; and this Mac couldn't be checked. The words and the cards scroll together.",
	demo = function()
		return fixture.stage {
			states = {
				{ value = "looking", label = "Looking" },
				{ value = "found", label = "Found" },
				{ value = "signing", label = "Signing in" },
				{ value = "failed", label = "Sign-in failed" },
				{ value = "none", label = "None installed" },
				{ value = "installing", label = "Installing" },
				{ value = "unavailable", label = "Couldn't check" },
			},
			state = shown,
			also = fixture.path_switch(path),
			key = function(): string
				return `{shown:get()}/{path:get()}`
			end,
			scene = function(): fixture.Scene
				local s = shown:peek()
				return {
					step = "providers",
					path = path:peek() :: any,
					agents = model(s),
					agents_state = if s == "looking" or s == "unavailable" then s else "ready",
				}
			end,
			screen = function(): Node
				return providers {
					on_back = fixture.note("on_back: actions.back(), to the step before."),
					on_continue = fixture.note("on_continue: actions.next(), on to the ending."),
				}
			end,
		}
	end,
}
