ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()

local PAGES: { [string]: string } = {
	git_commit = "@demos/example_git_commit",
	git_pr = "@demos/example_git_pr",
	git_review = "@demos/example_git_review",
	git_merge = "@demos/example_git_merge",
}
local which = ui.state("test_git_page", "git_review")

return ui.presence(which, function(name: string): Node
	return (require :: any)(PAGES[name]).demo()
end, { w_full = true, h_full = true })
