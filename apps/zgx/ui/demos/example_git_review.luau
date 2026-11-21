-- A change's journey, the review: GitHub's own pull request viewer
-- (plugins-builtin/github) on a pull request played by demos/git_host.

local host = require("@demos/git_host")

local shown = ui.state("ex_gr_state", "running")

return {
	id = "ex_git_review",
	title = "Review",
	about = "A pull request in a chat's panel: its header, then Summary, Code and Activity. With its checks running, a check failed, changes requested, and approved.",
	demo = function()
		return host.page {
			screen = "pull_request",
			state = shown,
			states = {
				{ value = "running", label = "Checks running" },
				{ value = "failed", label = "A check failed" },
				{ value = "changes", label = "Changes requested" },
				{ value = "approved", label = "Approved" },
			},
		}
	end,
}
