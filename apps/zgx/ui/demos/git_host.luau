-- Git's and GitHub's own screens (plugins-builtin/git, plugins-builtin/github)
-- for the gallery's Commit, Review and Merge pages, on a host that only plays
-- one: the plugins' real modules, handed a device and a GitHub made of the
-- data below. Nothing here runs git or gh or reaches the network; what a
-- button would do is answered and changes nothing outside this file (a
-- comment on a line stays on its pull request here, until the gallery
-- reloads). The data is the plugins'
-- tests' (src/plugins/examples_tests.rs: `git_world`, the viewer's pull
-- request). The gallery's window alone lends these modules
-- (plugins::lend_to_gallery; ui/zgx.json for `zgx test`), and this file isn't
-- laid out with the app (plugins/live.rs `not_the_app`).

local ds = require("@ds")
local kit = require("@demos/example_kit")
local Links = require("@ds/links")

local M = {}

-- -- answers -------------------------------------------------------------

-- A call's answer, a moment later, as the host's are. (`ui.sleep`: a timer
-- made in an effect would go with its next run, and the ask with it.)
local function answered(value: any): any
	local promise: any = {}
	function promise.after(self: any, ok: ((any) -> ())?, _failed: ((any) -> ())?): any
		ui.sleep(0):after(function()
			if ok then
				ok(value)
			end
		end)
		return self
	end
	function promise.cancel() end
	return promise
end

-- -- the checkout ----------------------------------------------------------

local function file(path: string, status: string, add: number, del: number, stage: string?, rev: string): any
	return { path = path, status = status, add = add, del = del, stage = stage, rev = rev }
end

local function status(over: { [string]: any }): any
	local s: { [string]: any } = {
		branch = "feature/graph",
		oid = string.rep("a", 40),
		upstream = "origin/feature/graph",
		ahead = 2,
		behind = 0,
		pushed = false,
		base = "origin/main",
		base_ahead = 3,
		base_behind = 0,
		conflicts = 0,
		changes = 4,
		tree = "t1",
		index = "i1",
		device = "devbox",
		remote = "origin",
		who = "Ada Lovelace",
	}
	for k, v in over do
		s[k] = v
	end
	return s
end

local WORKING = {
	file("src/graph.rs", "modified", 12, 3, "all", "r1"),
	file("src/lib.rs", "modified", 1, 1, "some", "r2"),
	file("docs/history.md", "added", 40, 0, "none", "r3"),
	file("src/old.rs", "deleted", 0, 20, "none", "r4"),
}

-- What each of the Commit page's states has in its checkout.
local CHECKOUTS: { [string]: { status: any, files: { any } } } = {
	changes = { status = status({}), files = WORKING },
	clean = { status = status({ changes = 0, ahead = 0, pushed = true, tree = "t2", index = "i2" }), files = {} },
	conflicts = {
		status = status({ state = "merge", conflicts = 2, changes = 3, tree = "t3", index = "i3" }),
		files = {
			file("src/graph.rs", "conflict", 8, 2, nil, "r5"),
			file("src/lib.rs", "conflict", 3, 3, nil, "r6"),
			file("docs/history.md", "modified", 4, 0, "all", "r7"),
		},
	},
	pushing = { status = status({}), files = WORKING },
	push_failed = { status = status({}), files = WORKING },
}

local DIFF = "diff --git a/src/graph.rs b/src/graph.rs\n--- a/src/graph.rs\n+++ b/src/graph.rs\n@@ -1,3 +1,4 @@\n fn lanes() {}\n-fn rows() {}\n+fn rows(n: usize) {}\n+fn lines() {}\n"

local DIFFS: { [string]: string } = {
	["src/lib.rs"] = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n pub mod graph;\n-pub mod old;\n+pub mod lanes;\n",
	["docs/history.md"] = "diff --git a/docs/history.md b/docs/history.md\n--- /dev/null\n+++ b/docs/history.md\n@@ -0,0 +1,3 @@\n+# History\n+\n+The commits, with their branch graph.\n",
	["src/old.rs"] = "diff --git a/src/old.rs b/src/old.rs\n--- a/src/old.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-fn old() {}\n-fn older() {}\n",
}

local HISTORY = {
	more = false,
	commits = {
		{ sha = string.rep("1", 40), parents = { string.rep("2", 40), string.rep("4", 40) }, author = "Ada Lovelace", email = "ada@example.com", at = 1790000000, refs = { "HEAD -> feature/graph", "origin/feature/graph" }, subject = "Merge main into feature/graph" },
		{ sha = string.rep("2", 40), parents = { string.rep("3", 40) }, author = "Ada Lovelace", email = "ada@example.com", at = 1789990000, refs = {}, subject = "Draw the lanes" },
		{ sha = string.rep("4", 40), parents = { string.rep("3", 40) }, author = "Grace Hopper", email = "grace@example.com", at = 1789980000, refs = { "origin/main" }, subject = "Fix the build" },
		{ sha = string.rep("3", 40), parents = {}, author = "Grace Hopper", email = "grace@example.com", at = 1789970000, refs = { "tag: v1.0" }, subject = "First" },
	},
}

local BRANCHES = {
	branches = {
		{ name = "feature/graph", remote = false, current = true, ahead = 2, behind = 0, at = 1790000000 },
		{ name = "main", remote = false, current = false, ahead = 0, behind = 1, at = 1789980000 },
		{ name = "origin/release", remote = true, local_name = "release", current = false, at = 1789000000 },
	},
}

-- The pull request's own diff: a file long enough to scroll.
local PR_DIFF = [==[diff --git a/src/graph.rs b/src/graph.rs
--- a/src/graph.rs
+++ b/src/graph.rs
@@ -1,66 +1,76 @@
 use std::collections::HashMap;
 
 /// A commit's place in the graph.
 #[derive(Clone, Copy, Debug, PartialEq)]
 pub struct Node {
     pub row: usize,
     pub lane: usize,
 }
 
 /// The lanes open at one row, each waiting for a commit.
 #[derive(Default)]
 pub struct Lanes {
     open: Vec<Option<String>>,
     seen: HashMap<String, Node>,
 }
 
 impl Lanes {
     pub fn new() -> Self {
         Self::default()
     }
 
     /// The lane waiting for `sha`, or the first free one.
     fn lane_for(&mut self, sha: &str) -> usize {
         if let Some(at) = self.waiting(sha) {
             return at;
         }
-        self.open.push(None);
-        self.open.len() - 1
+        match self.open.iter().position(Option::is_none) {
+            Some(free) => free,
+            None => {
+                self.open.push(None);
+                self.open.len() - 1
+            }
+        }
     }
 
     fn waiting(&self, sha: &str) -> Option<usize> {
         self.open.iter().position(|l| l.as_deref() == Some(sha))
     }
 
     /// Places a commit on `row`, its first parent carrying its lane on.
     pub fn place(&mut self, row: usize, sha: &str, parents: &[String]) -> Node {
         let lane = self.lane_for(sha);
-        self.open[lane] = parents.first().cloned();
+        let first = parents.first().cloned();
+        self.open[lane] = first;
+        for parent in parents.iter().skip(1) {
+            let next = self.lane_for(parent);
+            self.open[next] = Some(parent.clone());
+        }
         let node = Node { row, lane };
         self.seen.insert(sha.to_string(), node);
         node
     }
 
     /// Where a commit was placed.
     pub fn node(&self, sha: &str) -> Option<Node> {
         self.seen.get(sha).copied()
     }
 
     /// How many lanes are open now.
     pub fn width(&self) -> usize {
         self.open.iter().filter(|l| l.is_some()).count()
     }
 }
 
 #[cfg(test)]
 mod tests {
     use super::*;
 
     #[test]
     fn a_line_of_commits_stays_on_one_lane() {
         let mut lanes = Lanes::new();
         let parent = vec!["b".to_string()];
         assert_eq!(lanes.place(0, "a", &parent).lane, 0);
         assert_eq!(lanes.place(1, "b", &[]).lane, 0);
     }
 }
]==]

-- The device's Git service. What would change the checkout is answered
-- and changes nothing.
local function git_answer(method: string, args: any): any
	local a = args or {}
	local checkout = CHECKOUTS[string.match(a.cwd or "", "/([%w_]+)$") or ""] or CHECKOUTS.changes
	if method == "status" then
		return checkout.status
	elseif method == "changes" then
		local scope = a.scope or "working"
		if scope == "working" then
			return { scope = scope, a = string.rep("a", 40), b = checkout.status.tree, files = checkout.files }
		elseif scope == "branch" then
			return { scope = scope, a = string.rep("b", 40), b = checkout.status.tree, base = "origin/main", files = { file("src/graph.rs", "modified", 30, 3, nil, "r1") } }
		end
		return { scope = scope, a = string.rep("c", 40), b = checkout.status.tree, files = {} }
	elseif method == "diff" then
		return { text = DIFFS[a.path or ""] or DIFF }
	elseif method == "history" then
		return HISTORY
	elseif method == "branches" then
		return BRANCHES
	end
	return true
end

local SERVICE: any = {}
function SERVICE.call(_self: any, method: string, args: any, _opts: any): any
	return answered(git_answer(method, args))
end
function SERVICE.on(_self: any, _event: string, _fn: any): () -> ()
	return function() end
end

local function session_of(state: string): string
	return `styleguide-{state}`
end

local SESSIONS: { [string]: any } = {}
for state in CHECKOUTS do
	SESSIONS[session_of(state)] = { title = "Fix the build", status = "done", device = "box", cwd = `/work/atlas/{state}`, branch = "feature/graph", project = "atlas" }
end

-- -- the pull request --------------------------------------------------------

-- People on it. (A login GitHub couldn't have, with a dot: the viewer asks
-- GitHub for a real one's picture, and here nobody's is asked for.)
local ADA, GRACE = "ada.lovelace", "grace.hopper"

-- A moment ago, as GitHub writes one.
local function ago(seconds: number): string
	return os.date("!%Y-%m-%dT%H:%M:%SZ", os.time() - seconds) :: string
end

local CHECKS_PASSED = {
	{ name = "Tests", status = "COMPLETED", conclusion = "SUCCESS", detailsUrl = "" },
	{ name = "Lint", status = "COMPLETED", conclusion = "SUCCESS", detailsUrl = "" },
	{ name = "Build", status = "COMPLETED", conclusion = "SUCCESS", detailsUrl = "" },
}
local CHECKS_RUNNING = {
	{ name = "Tests", status = "IN_PROGRESS", conclusion = "", detailsUrl = "" },
	{ name = "Lint", status = "COMPLETED", conclusion = "SUCCESS", detailsUrl = "" },
	{ name = "Build", status = "COMPLETED", conclusion = "SUCCESS", detailsUrl = "" },
}
local CHECKS_FAILED = {
	{ name = "Tests", status = "COMPLETED", conclusion = "FAILURE", detailsUrl = "" },
	{ name = "Lint", status = "IN_PROGRESS", conclusion = "", detailsUrl = "" },
	{ name = "Build", status = "COMPLETED", conclusion = "SUCCESS", detailsUrl = "" },
}

local APPROVAL = { author = { login = GRACE }, body = "Reads well.", state = "APPROVED", submittedAt = ago(1800) }
local ASKED = { author = { login = GRACE }, body = "The lanes need a test.", state = "CHANGES_REQUESTED", submittedAt = ago(1800) }

local THREAD = {
	id = "T_1",
	path = "src/graph.rs",
	line = 2,
	originalLine = 2,
	diffSide = "RIGHT",
	isResolved = false,
	isOutdated = false,
	comments = {
		{ id = "C_1", author = { login = GRACE }, body = "Can `n` be zero here?", createdAt = ago(1700), url = "", viewerDidAuthor = false },
	},
}

-- Each state its own pull request (what the viewer keeps, it keeps by
-- number), as GitHub would say it.
local PULLS: { [string]: { [string]: any } } = {
	running = { number = 1264, rollup = "PENDING", checks = CHECKS_RUNNING, mergeStateStatus = "BLOCKED", reviewDecision = "REVIEW_REQUIRED" },
	failed = { number = 1265, rollup = "FAILURE", checks = CHECKS_FAILED, mergeStateStatus = "BLOCKED", reviewDecision = "REVIEW_REQUIRED" },
	changes = { number = 1266, rollup = "SUCCESS", checks = CHECKS_PASSED, mergeStateStatus = "BLOCKED", reviewDecision = "CHANGES_REQUESTED", reviews = { ASKED }, threads = { THREAD } },
	approved = { number = 1267, rollup = "SUCCESS", checks = CHECKS_PASSED, mergeStateStatus = "CLEAN", reviewDecision = "APPROVED", reviews = { APPROVAL } },
	ready = { number = 1268, rollup = "SUCCESS", checks = CHECKS_PASSED, mergeStateStatus = "CLEAN", reviewDecision = "APPROVED", reviews = { APPROVAL } },
	blocked = { number = 1269, rollup = "FAILURE", checks = CHECKS_FAILED, mergeStateStatus = "BLOCKED", reviewDecision = "APPROVED", reviews = { APPROVAL } },
	conflicts = { number = 1270, rollup = "SUCCESS", checks = CHECKS_PASSED, mergeable = "CONFLICTING", mergeStateStatus = "DIRTY", reviewDecision = "APPROVED", reviews = { APPROVAL } },
	behind = { number = 1271, rollup = "SUCCESS", checks = CHECKS_PASSED, mergeStateStatus = "BEHIND", reviewDecision = "APPROVED", reviews = { APPROVAL } },
	draft = { number = 1272, rollup = "PENDING", checks = CHECKS_RUNNING, isDraft = true, mergeStateStatus = "DRAFT" },
	merged = { number = 1273, rollup = "SUCCESS", checks = CHECKS_PASSED, state = "MERGED", merged = true, mergedAt = ago(600), mergedBy = { login = ADA }, mergeStateStatus = "UNKNOWN", reviewDecision = "APPROVED", reviews = { APPROVAL } },
	closed = { number = 1274, rollup = "SUCCESS", checks = CHECKS_PASSED, state = "CLOSED", closedAt = ago(600), mergeStateStatus = "UNKNOWN" },
}

local BY_NUMBER: { [number]: { [string]: any } } = {}
for _, pull in PULLS do
	BY_NUMBER[pull.number] = pull
end

local function url_of(number: number): string
	return `https://github.com/zeronsh/zgx/pull/{number}`
end

local function nodes(list: { any }?): any
	return { nodes = list or {} }
end

-- A pull request as GitHub's GraphQL gives one.
local function graphql_pr(p: { [string]: any }): any
	local threads: { any } = {}
	for _, t in p.threads or {} do
		local thread = table.clone(t)
		thread.comments = nodes(t.comments)
		table.insert(threads, thread)
	end
	return {
		id = `PR_{p.number}`,
		number = p.number,
		title = "Plugins: class targets",
		body = "## Why\n\nSelectors by class.\n\n- one\n- two",
		url = url_of(p.number),
		state = p.state or "OPEN",
		isDraft = p.isDraft == true,
		createdAt = ago(7200),
		reviewDecision = p.reviewDecision,
		additions = 120,
		deletions = 8,
		mergeable = p.mergeable or "MERGEABLE",
		mergeStateStatus = p.mergeStateStatus,
		merged = p.merged == true,
		mergedAt = p.mergedAt,
		mergedBy = p.mergedBy,
		closed = p.state == "CLOSED",
		closedAt = p.closedAt,
		isCrossRepository = false,
		viewerDidAuthor = true,
		allCommits = { totalCount = 3 },
		author = { login = ADA },
		baseRefName = "main",
		headRefName = "plugin/targets",
		headRefOid = string.rep("a", 40),
		baseRefOid = string.rep("b", 40),
		files = nodes({
			{ path = "src/graph.rs", additions = 13, deletions = 3, changeType = "MODIFIED" },
			{ path = "src/lib.rs", additions = 1, deletions = 1, changeType = "MODIFIED" },
		}),
		comments = nodes({}),
		reviews = nodes(p.reviews),
		reviewThreads = nodes(threads),
		commits = nodes({ { commit = { statusCheckRollup = { state = p.rollup, contexts = nodes(p.checks) } } } }),
	}
end

-- What gh would print for `args`. Only ever read from here.
local function gh_answer(args: { string }, stdin: string?): any
	local function printed(value: any): any
		return { status = 0, stdout = ui.json.encode(value), stderr = "" }
	end
	for _, arg in args do
		if string.find(arg, "v3.diff", 1, true) then
			return { status = 0, stdout = `HTTP/2.0 200 OK\r\nContent-Type: text/plain\r\n\r\n{PR_DIFF}{DIFFS["src/lib.rs"]}`, stderr = "" }
		end
	end
	if args[2] == "graphql" then
		local ok, body = pcall(ui.json.decode, stdin or "")
		local query = if ok and type(body) == "table" then tostring(body.query) else ""
		if string.find(query, "pullRequest(number", 1, true) then
			local pull = BY_NUMBER[body.variables and body.variables.number or 0] or PULLS.ready
			return printed({
				data = {
					viewer = { login = ADA },
					repository = {
						mergeCommitAllowed = true,
						squashMergeAllowed = true,
						rebaseMergeAllowed = true,
						deleteBranchOnMerge = false,
						viewerPermission = "WRITE",
						pullRequest = graphql_pr(pull),
					},
				},
			})
		elseif string.find(query, "mergePullRequest", 1, true) then
			return printed({ data = { mergePullRequest = { pullRequest = { merged = true } } } })
		end
		return printed({ data = { done = true } })
	end
	-- A comment on a line: kept on its pull request, so it stands there as
	-- GitHub reads it back.
	local number = tonumber(string.match(args[4] or "", "/pulls/(%d+)/comments$") or "")
	local pull = if args[3] == "POST" and number then BY_NUMBER[number] else nil
	if pull then
		local ok, said = pcall(ui.json.decode, stdin or "")
		if ok and type(said) == "table" then
			local threads = pull.threads or {}
			pull.threads = threads
			local n = #threads + 2
			table.insert(threads, {
				id = `T_{number}_{n}`,
				path = said.path,
				line = said.line,
				originalLine = said.line,
				diffSide = said.side,
				isResolved = false,
				isOutdated = false,
				comments = { { id = `C_{number}_{n}`, author = { login = ADA }, body = said.body, createdAt = ago(0), url = "", viewerDidAuthor = true } },
			})
		end
	end
	return printed({ id = 1, user = { login = ADA } })
end

-- -- the plugins, on this host -----------------------------------------------

-- What a plugin would send out of itself, sent nowhere.
local function silence(zeron: any)
	local function nothing() end
	zeron.toast = nothing
	zeron.open = nothing
	zeron.open_url = nothing
	zeron.compose = nothing
	zeron.compose_comment = nothing
	zeron.notify = function(): any
		return answered("off")
	end
end

local function git_view(): any
	local zeron = require("@plugins_builtin/git/zeron")("git")
	silence(zeron)
	zeron.service = function(_device: string?): any
		return SERVICE
	end
	zeron.sessions = function(): { [string]: any }
		return SESSIONS
	end
	local Repo = require("@plugins_builtin/git/repo")(zeron)
	local words = require("@plugins_builtin/git/words")(zeron)
	return { Repo = Repo, View = require("@plugins_builtin/git/view")(zeron, Repo, words) }
end

local function github_view(): any
	local zeron = require("@plugins_builtin/github/zeron")("github")
	silence(zeron)
	zeron.run = function(_program: string, args: { string }?, opts: any): any
		return answered(gh_answer(args or {}, opts and opts.stdin))
	end
	zeron.db = {
		exec = function(): any
			return answered({ changes = 0 })
		end,
		query = function(): any
			return answered({})
		end,
	}
	local pulls = require("@plugins_builtin/github/pulls")(zeron)
	-- (The viewer sets the links of the VM it's in: here, the gallery's.)
	local opener, system, can_copy = Links.opener, Links.system, Links.can_copy
	local Viewer = require("@plugins_builtin/github/viewer")(zeron, pulls)
	Links.opener, Links.system, Links.can_copy = opener, system, can_copy
	return Viewer
end

-- The modules, loaded from a timer, a step a tick: a module's effects
-- belong to whatever was building as it was first required, and all of
-- them at once run past a script's time budget.
local WARM: { () -> any } = {
	function(): any
		return require("@plugins_builtin/git/zeron")
	end,
	function(): any
		return require("@plugins_builtin/git/repo")
	end,
	function(): any
		return require("@plugins_builtin/git/words")
	end,
	function(): any
		return require("@plugins_builtin/git/graph")
	end,
	function(): any
		return require("@plugins_builtin/git/changes")
	end,
	function(): any
		return require("@plugins_builtin/git/history")
	end,
	function(): any
		return require("@plugins_builtin/git/view")
	end,
	function(): any
		return require("@plugins_builtin/github/zeron")
	end,
	function(): any
		return require("@plugins_builtin/github/gh")
	end,
	function(): any
		return require("@plugins_builtin/github/pulls")
	end,
	function(): any
		return require("@plugins_builtin/github/html")
	end,
	function(): any
		return require("@plugins_builtin/github/viewer")
	end,
}

local plugins: any = nil
local failure: string? = nil
local loading = false
local loaded = ui.state("sg_git_host_loaded", 0)

local function load_plugins()
	if plugins ~= nil or loading then
		return
	end
	loading = true
	failure = nil
	local step = 1
	local tries = 0
	local made: any = {}
	local function finish(why: string?)
		if why then
			failure = why
		else
			plugins = made
		end
		loading = false
		loaded:set(loaded:peek() + 1)
	end
	local function next_step()
		-- (`ui.sleep`: a timer made in the page's build would go with the
		-- page if it's left at once, and nothing would load after it.)
		ui.sleep(0):after(function()
			local ok, why = pcall(function()
				if step <= #WARM then
					WARM[step]()
				elseif step == #WARM + 1 then
					made.git = git_view()
				else
					made.Viewer = github_view()
				end
			end)
			if not ok then
				-- (A step that ran out of time once gets another tick.)
				local msg = tostring(why)
				if string.find(msg, "time budget", 1, true) and tries < 2 then
					tries += 1
					next_step()
					return
				end
				finish(msg)
				return
			end
			tries = 0
			if step == #WARM + 2 then
				finish(nil)
				return
			end
			step += 1
			next_step()
		end)
	end
	next_step()
end

-- -- the screens -------------------------------------------------------------

-- The Changes tab of a checkout in `state`. Pushing and a push refused are
-- what the tab's own model says while they last.
local function changes(state: string): Node
	local id = session_of(state)
	local m = plugins.git.Repo.get(id)
	ui.after(0, function()
		if state == "pushing" then
			m.acting:set("push")
		elseif state == "push_failed" then
			m.act_problem:set({ what = "push", problem = { reason = "failed", code = "rejected", words = "" } })
		end
	end)
	return plugins.git.View {
		tab = { kind = "git-changes", title = "Changes", data = { session = id } },
		view = "changes",
		panel = { id = "styleguide", open_tab = function() end },
	}
end

-- While a viewer shows, a link in it opens nothing. (Counted: switching
-- state builds the next viewer before the last one goes.)
local holding = 0
local kept_links: { opener: any, system: boolean, can_copy: boolean }? = nil
local function hold_links()
	if holding == 0 then
		kept_links = { opener = Links.opener, system = Links.system, can_copy = Links.can_copy }
		Links.opener = function(_url: string): boolean
			return true
		end
		Links.system, Links.can_copy = false, false
	end
	holding += 1
	ui.on_cleanup(function()
		holding -= 1
		if holding == 0 and kept_links then
			Links.opener, Links.system, Links.can_copy = kept_links.opener, kept_links.system, kept_links.can_copy
			kept_links = nil
		end
	end)
end

-- GitHub's viewer on the pull request of `state`.
local PullRequest = ui.component(function(props: { state: string }): Node
	hold_links()
	local number = (PULLS[props.state] or PULLS.ready).number
	return plugins.Viewer {
		tab = { kind = "github-pr", title = `#{number}`, data = { url = url_of(number), number = number, session = "styleguide" } },
	}
end)

-- -- a page ------------------------------------------------------------------

local width = ui.state("ex_git_width", "full")
local WIDTHS = {
	{ value = "full", label = "Window" },
	{ value = "pane", label = "Side pane" },
}

export type Page = {
	states: { { value: string, label: string } },
	state: State<string>,
	-- Which screen it shows.
	screen: "changes" | "pull_request",
	-- The window's height at each width, for a page whose subject is at
	-- the end of what scrolls (640 otherwise).
	tall: { full: number, pane: number }?,
}

-- A page of real screens in the window they ship in: its states on a
-- switch, at the window's width or a side pane's (Zeron's narrowest, 360).
function M.page(props: Page): Node
	load_plugins()
	return ui.presence(function(): string
		loaded:get()
		return if plugins ~= nil then "ready" elseif failure ~= nil then "failed" else "loading"
	end, function(phase: string): Node
		if phase == "failed" then
			return ds.Callout { tone = "danger", title = "This screen didn't load", body = failure or "" }
		elseif phase == "loading" then
			return ui.column { w_full = true }
		end
		return kit.stage {
			states = props.states,
			state = props.state,
			also = ds.Segmented { value = width, options = WIDTHS :: any, label = "Width" },
			w = function(): number
				return if width:get() == "pane" then 360 else 960
			end,
			h = function(): number
				local tall = props.tall
				return if not tall then 640 elseif width:get() == "pane" then tall.pane else tall.full
			end,
			ui.column {
				w_full = true,
				h_full = true,
				ui.div { h = ds.Onboarding.TITLEBAR, w_full = true, shrink = 0 },
				ui.presence(props.state, function(state: string): Node
					return kit.real(function(): Node
						if props.screen == "changes" then
							return changes(state)
						end
						return PullRequest { state = state }
					end, true)
				end, { w_full = true, grow = 1, min_h = 0 }),
			},
		}
	end, { w_full = true })
end

return M
