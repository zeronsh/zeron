-- A change's journey, merging: the merge block of GitHub's own pull request
-- viewer (plugins-builtin/github) on a pull request played by demos/git_host.

local host = require("@demos/git_host")

local shown = ui.state("ex_gm_state", "ready")

return {
	id = "ex_git_merge",
	title = "Merge",
	about = "The end of a pull request's Summary: whether it can go in and what's in the way, how it goes in, and what becomes of its branch. Ready, blocked, in conflict, behind its base, a draft, merged, and closed.",
	demo = function()
		return host.page {
			screen = "pull_request",
			-- (The merge block ends the Summary: tall enough to see it whole.)
			tall = { full = 1180, pane = 1400 },
			state = shown,
			states = {
				{ value = "ready", label = "Ready" },
				{ value = "blocked", label = "Blocked" },
				{ value = "conflicts", label = "Conflicts" },
				{ value = "behind", label = "Behind" },
				{ value = "draft", label = "Draft" },
				{ value = "merged", label = "Merged" },
				{ value = "closed", label = "Closed" },
			},
		}
	end,
}
