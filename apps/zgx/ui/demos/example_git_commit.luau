-- A change's journey, committing: the Git plugin's own Changes tab
-- (plugins-builtin/git) on a checkout played by demos/git_host.

local host = require("@demos/git_host")

local shown = ui.state("ex_gc_state", "changes")

return {
	id = "ex_git_commit",
	title = "Commit",
	about = "The Changes tab: the files changed in a chat's checkout, each with its diff, what to stage, and the commit under them. With changes, with nothing to commit, with files in conflict, while it pushes, and when a push is refused.",
	demo = function()
		return host.page {
			screen = "changes",
			state = shown,
			states = {
				{ value = "changes", label = "Changes" },
				{ value = "clean", label = "Nothing to commit" },
				{ value = "conflicts", label = "Conflicts" },
				{ value = "pushing", label = "Pushing" },
				{ value = "push_failed", label = "Push refused" },
			},
		}
	end,
}
