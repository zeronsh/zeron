-- The gallery's git journey: the Git and GitHub plugins' own screens on the
-- host demos/git_host plays, each page in each of its states, at the
-- window's width and a side pane's. On ui/git_pages_fixture.luau.

local function settle(app: any)
	app:frames(40)
end

local PAGES = {
	{ demo = "git_commit", state = "ex_gc_state", shows = "#git-tab", states = { "changes", "clean", "conflicts", "pushing", "push_failed" } },
	{ demo = "git_review", state = "ex_gr_state", shows = ".github-pr", states = { "running", "failed", "changes", "approved" } },
	{ demo = "git_merge", state = "ex_gm_state", shows = "#github-pr-merge", states = { "ready", "blocked", "conflicts", "behind", "draft", "merged", "closed" } },
}

test("every git page shows its plugin's screen in every state at both widths", function()
	local app = mount("git_pages_fixture.luau")
	app:resize(1100, 820)
	for _, page in PAGES do
		app:set_state("test_git_page", page.demo)
		settle(app)
		for _, width in { "full", "pane" } do
			app:set_state("ex_git_width", width)
			for _, state in page.states do
				app:set_state(page.state, state)
				settle(app)
				local said = `{page.demo} {width} {state}`
				expect(`{said}: {app:error() or "ok"}`).to_be(`{said}: ok`)
				expect(`{said}: real {app:has("#real-screen")}`).to_be(`{said}: real true`)
				expect(`{said}: shown {app:has(page.shows)}`).to_be(`{said}: shown true`)
			end
		end
	end
end)

test("Changes lists the checkout's files and says what's in the way", function()
	local app = mount("git_pages_fixture.luau")
	app:resize(1100, 820)
	app:set_state("test_git_page", "git_commit")
	app:set_state("ex_git_width", "full")
	app:set_state("ex_gc_state", "changes")
	settle(app)
	expect(app:has('role:checkbox "src/graph.rs"')).to_be(true)
	expect(app:has('role:checkbox "docs/history.md"')).to_be(true)
	app:set_state("ex_gc_state", "clean")
	settle(app)
	expect(app:has('role:checkbox "src/graph.rs"')).to_be(false)
	app:set_state("ex_gc_state", "conflicts")
	settle(app)
	expect(app:has('role:checkbox "docs/history.md"')).to_be(true)
	-- (A file in conflict has no box: it can't be staged.)
	expect(app:has('role:checkbox "src/graph.rs"')).to_be(false)
end)

test("a button on a git page changes nothing", function()
	local app = mount("git_pages_fixture.luau")
	app:resize(1100, 820)
	app:set_state("test_git_page", "git_commit")
	app:set_state("ex_git_width", "full")
	app:set_state("ex_gc_state", "changes")
	settle(app)
	app:click("#git-push")
	settle(app)
	expect(app:error()).to_be_nil()
	expect(app:has('role:checkbox "src/graph.rs"')).to_be(true)
end)

test("the review's tabs are the viewer's own", function()
	local app = mount("git_pages_fixture.luau")
	app:resize(1100, 820)
	app:set_state("test_git_page", "git_review")
	app:set_state("ex_git_width", "full")
	app:set_state("ex_gr_state", "changes")
	settle(app)
	expect(app:has('~"Plugins: class targets"')).to_be(true)
	expect(app:has("#github-pr-tabs")).to_be(true)
end)
