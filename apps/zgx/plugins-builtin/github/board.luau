--!strict
-- Pull requests: a page of the GitHub plugin's own, in the sidebar
-- ("pages.add"), as Zeron's pull request board (crates/ui/src/
-- pull_requests.rs), drawn from Zeron's design system as it is lent to
-- plugins (`@ds`): a project's repository on GitHub, its open pull
-- requests under three filters (Authored, Reviewing, All), searched as you
-- type, newest updates first, a page at a time; a row opens the pull
-- request in the page's own panel (Zeron's right pane: resized, expanded,
-- tabbed as a chat's), the viewer drawing it (viewer.luau). GitHub is asked
-- through gh on this Mac (pulls.luau).
--
-- The page is the design system's page (ds/page), as Settings' are: its
-- title, the repository it found under it, the project's picker and a way
-- to ask again on the title's line, the filters as the page's tabs, and
-- the pull requests as rows of one card
-- headed by its search (a quiet field, as the changes panel's filter):
-- each row its title, what it changes, its state and number, who opened
-- it (their GitHub picture by their name) and its status line (the board's
-- `row_status`), washed edge to edge under the pointer, the one open on
-- the selection wash. At a pane's width the gutters tighten and the
-- choices on the title's line go under it.
--
-- What it was looking at (the project, the filter) is kept between runs
-- (`zeron.store`), so a reload or a relaunch finds it as it was.

local motion = require("@ds/motion") :: any
local git = require("@ds/git")
local Badge = require("@ds/badge")
local ListRow = require("@ds/list_row").ListRow
local Button = require("@ds/button")
local IconButton = require("@ds/icon_button").IconButton
local Text = require("@ds/text") :: any
local Dropdown = require("@ds/dropdown")
local SearchField = require("@ds/search_field")
local FadeText = require("@ds/fade_text")
local EmptyState = require("@ds/empty_state")
local banner = require("@ds/banner")
local skeleton = require("@ds/skeleton")
local people = require("@ds/people")
local control = require("@ds/control")
-- The page every page in the page's card is (Settings' too), and its room.
local Page = require("@ds/page")

export type Item = {
	number: number,
	title: string,
	url: string,
	repository: string?,
	author: { login: string?, avatarUrl: string? }?,
	isDraft: boolean?,
	reviewDecision: string?,
	mergeability: string?,
	ci: { state: string? }?,
	additions: number?,
	deletions: number?,
}

local FILTER_KEYS = { "authored", "reviewing", "all" }

local T: any = nil

local function empty_words(filter: string): { string }
	return { T.s(`board.empty.{filter}_title`), T.s(`board.empty.{filter}_body`) }
end

local FRESH_SECONDS = 5 * 60

local CI: { [string]: string } = { failed = "ci_failing", pending = "ci_pending", passed = "ci_passed" }

local function status(item: Item): string
	local out = {}
	if item.isDraft then
		table.insert(out, T.s("board.status.draft"))
	end
	if item.reviewDecision == "changesRequested" then
		table.insert(out, T.s("board.status.changes"))
	end
	if item.mergeability == "conflicting" then
		table.insert(out, T.s("board.status.conflicts"))
	end
	if item.reviewDecision == "approved" then
		table.insert(out, T.s("board.status.approved"))
	end
	local ci = CI[(item.ci and item.ci.state) or ""]
	if ci then
		table.insert(out, T.s(`board.status.{ci}`))
	end
	return table.concat(out, " · ")
end

local function matches(item: Item, query: string): boolean
	local text = string.lower(`{item.title} {item.repository or ""} #{item.number} {status(item)} {(item.author and item.author.login) or ""}`)
	for word in string.gmatch(string.lower(query), "%S+") do
		if not string.find(text, word, 1, true) then
			return false
		end
	end
	return true
end

local function age(iso: string?): number?
	local y, mo, d, h, mi, se = string.match(iso or "", "^(%d+)-(%d+)-(%d+)T(%d+):(%d+):(%d+)")
	if not y then
		return nil
	end
	local t = os.time({ year = tonumber(y) :: number, month = tonumber(mo) :: number, day = tonumber(d) :: number, hour = tonumber(h) :: number, min = tonumber(mi) :: number, sec = tonumber(se) :: number })
	local utc_now = os.time(os.date("!*t") :: any)
	return utc_now - t
end

local function who(login: string?, avatar: string?): people.Who
	local name = login or "someone"
	local own = if type(avatar) == "string" and string.match(avatar, "^https://avatars%.githubusercontent%.com/") then avatar else nil
	local src = own or (if login and #login <= 39 and string.match(login, "^%w[%w%-]*$") then `https://github.com/{login}.png?size=96` else nil)
	return {
		id = name,
		name = name,
		src = if src
			then function(): string?
				return src
			end
			else nil,
	}
end

local function row_body(item: Item): Node
	local login = item.author and item.author.login
	local s = status(item)
	return ui.column {
		w_full = true,
		px = "$space.4",
		py = "$space.3",
		gap = "$space.1",
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			FadeText { item.title, style = "body_strong", grow = 1, min_w = 0, color = "$text.primary" },
			Badge.DiffStat { added = item.additions or 0, removed = item.deletions or 0 },
		},
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			ui.row {
				grow = 1,
				min_w = 0,
				gap = "$space.1",
				items = "center",
				ui.show(login ~= nil, people.face(who(login, item.author and item.author.avatarUrl), 16)),
				Text { if s ~= "" then `{login or ""} · {s}` else (login or ""), style = "caption", tone = "tertiary", truncate = true, grow = 1, min_w = 0 },
			},
			Badge.PullRequest { state = (if item.isDraft then "draft" else "open") :: any, number = item.number },
		},
	}
end

local Row = function(props: { item: Item, chosen: () -> boolean, on_click: () -> () }): Node
	local item = props.item
	return ListRow {
		class = "github-board-row",
		label = `#{item.number} {item.title}`,
		selected = props.chosen,
		on_click = props.on_click,
		row_body(item),
	}
end

return function(zeron: any, pulls: any, _Viewer: any): (props: { page: any, panel: any? }) -> Node
	T = zeron
	local FILTERS = {}
	for _, f in FILTER_KEYS do
		table.insert(FILTERS, { value = f, label = zeron.s(`board.filters.{f}`) })
	end
	T = zeron
	return ui.component(function(props: { page: any, panel: any? }): Node
		local kept = zeron.store("board", { project = nil :: string?, filter = "authored" })
		local query = ui.use_state("")
		local repo = ui.use_state(nil :: string?)
		local items = ui.use_state({} :: { Item })
		local paging = ui.use_state({ next = nil :: string?, total = nil :: number? })
		local state = ui.use_state("idle")
		local failed = ui.use_state(nil :: string?)
		local open = ui.use_state(nil :: Item?)
		-- (Answers to an older ask are let go: the newest wins.)
		local asked = 0

		local function repositories(): { [string]: { value: string, label: string } }
			local function older(a: any, b: any): boolean
				local x, y = a.p.created or math.huge, b.p.created or math.huge
				if x ~= y then
					return x < y
				end
				return a.id < b.id
			end
			local by: { [string]: { any } } = {}
			for id, p in zeron.projects() do
				local key = p.repository or `project:{id}`
				by[key] = by[key] or {}
				table.insert(by[key], { id = id, p = p })
			end
			local out: { [string]: { value: string, label: string } } = {}
			for _, members in by do
				table.sort(members, older)
				local value = members[1].id
				for _, m in members do
					if m.p.here then
						value = m.id
						break
					end
				end
				local row = { value = value, label = members[1].p.name or members[1].id }
				for _, m in members do
					out[m.id] = row
				end
			end
			return out
		end
		local function speaking_for(id: string?): string?
			local row = if id then repositories()[id] else nil
			return if row then row.value else id
		end

		local chosen = { project = speaking_for((kept:peek() or {}).project), filter = (kept:peek() or {}).filter or "authored" }
		local project_value = ui.use_state(chosen.project :: string?)
		local filter_value = ui.use_state(chosen.filter)

		local function load(how: { refresh: boolean?, more: boolean?, quiet: boolean? }?)
			local h = how or {}
			local p, r = chosen.project, repo:peek()
			if not p or not r then
				return
			end
			asked += 1
			local mine = asked
			if not h.more and not h.quiet then
				state:set("loading")
			end
			pulls.list(r, {
				filter = chosen.filter,
				after = if h.more then paging:peek().next else nil,
				refresh = h.refresh == true,
				cached = not h.more and not h.refresh,
			}):after(function(page: any)
				if mine ~= asked then
					return
				end
				local list = if h.more then table.clone(items:peek()) else {}
				for _, item in page.items or {} do
					table.insert(list, item)
				end
				items:set(list)
				paging:set({ next = page.nextCursor, total = page.totalCount })
				failed:set(nil)
				state:set("ready")
				local old = age(page.fetchedAt)
				if not h.more and not h.refresh and old and old > FRESH_SECONDS then
					load({ refresh = true, quiet = true })
				end
			end, function(err: any)
				if mine ~= asked then
					return
				end
				if h.quiet and state:peek() == "ready" then
					return
				end
				failed:set(if type(err) == "table" and err.message then tostring(err.message) else tostring(err))
				state:set("failed")
			end)
		end

		local function find_repository()
			local p = chosen.project
			repo:set(nil)
			items:set({})
			open:set(nil)
			if not p then
				state:set("idle")
				return
			end
			state:set("loading")
			local folder = (zeron.context_of("project", p) or {}).path
			pulls.repository(folder):after(function(r: any)
				if chosen.project ~= p then
					return
				end
				if type(r) == "string" and r ~= "" then
					repo:set(r)
					load()
				else
					state:set("norepo")
				end
			end, function(_why: any)
				if chosen.project ~= p then
					return
				end
				state:set("norepo")
			end)
		end
		find_repository()
		ui.effect(function()
			local p = speaking_for(chosen.project)
			if p ~= chosen.project then
				chosen.project = p
				project_value:set(p)
				find_repository()
			end
		end)

		local function choose(p: string)
			if p == chosen.project then
				return
			end
			chosen.project = p
			kept:set({ project = p, filter = chosen.filter })
			find_repository()
		end
		local function set_filter(f: string)
			if f == chosen.filter then
				return
			end
			chosen.filter = f
			kept:set({ project = chosen.project, filter = f })
			load()
		end

		local function project_options(): { any }
			local sorted: { { value: string, label: string } } = {}
			local seen: { [string]: boolean } = {}
			for _, row in repositories() do
				if not seen[row.value] then
					seen[row.value] = true
					table.insert(sorted, row)
				end
			end
			table.sort(sorted, function(a, b)
				return string.lower(a.label) < string.lower(b.label)
			end)
			return sorted
		end

		-- The page's head, as every page's (ds/page): its title, the project's
		-- repository under it (or what to do first), and on the title's line
		-- the project's choice (what the whole page is about, as Providers'
		-- device is) and a way to ask again.
		local function description(): string
			local r = repo:get()
			return if r then zeron.s("board.on_github", { repo = r }) else zeron.s("board.hint")
		end
		local function actions(): Node
			return ui.row {
				gap = "$space.1",
				items = "center",
				Dropdown {
					value = project_value,
					items = project_options,
					label = zeron.s("board.project"),
					icon = "folder",
					tone = "ghost",
					placeholder = zeron.s("board.choose_project"),
					search = zeron.s("board.search_projects"),
					on_choose = function(id: string)
						choose(id)
					end,
				},
				IconButton {
					icon = "refresh",
					label = zeron.s("board.refresh"),
					tone = "quiet",
					disabled = function(): boolean
						return repo:get() == nil
					end,
					on_click = function()
						load({ refresh = true, quiet = state:peek() == "ready" })
					end,
				},
			}
		end

		-- The filters: the page's tabs.
		local function filters(): any
			local options = {}
			for _, f in FILTER_KEYS do
				table.insert(options, { value = f, label = zeron.s(`board.filters.{f}`) })
			end
			return {
				id = "github-board-filters",
				value = filter_value,
				options = options,
				label = zeron.s("board.filter"),
				on_change = function(f: any)
					set_filter(f)
				end,
			}
		end

		local function search(): Node
			return ui.div {
			w_full = true,
			shrink = 0,
			p = "$space.1",
			theme = { radius = { md = control.nest(git.RADIUS, git.EDGE, "$space.1") } },
			SearchField { value = query, placeholder = zeron.s("board.search"), name = zeron.s("board.search"), size = "sm", quiet = true, w_full = true },
		}
		end

		local function row(item: Item): Node
			return Row {
				item = item,
				chosen = function(): boolean
					local now = open:get()
					return now ~= nil and now.url == item.url
				end,
				on_click = function()
					open:set(item)
					if props.panel then
						props.panel.open_tab {
							kind = "github-pr",
							title = if item.title ~= "" then item.title else `#{item.number}`,
							icon = "pull-request",
							data = { url = item.url, number = item.number, project = chosen.project },
						}
					end
				end,
			}
		end

		local function rows(): Node
			return ui.presence(function(): string
				local q = query:get()
				local shown = 0
				for _, item in items:get() do
					if matches(item, q) then
						shown += 1
					end
				end
				return `{chosen.filter}:{q}:{shown}:{#items:get()}`
			end, function(_key: string): Node
				local q = query:peek()
				local list: { Node } = {}
				for _, item in items:peek() do
					if matches(item, q) then
						if #list > 0 then
							table.insert(list, git.rule())
						end
						table.insert(list, row(item))
					end
				end
				if #list == 0 then
					local said = if q ~= "" then { zeron.s("board.empty.nomatch_title", { q = q }), zeron.s("board.empty.nomatch_body") } else empty_words(chosen.filter)
					return ui.column {
						w_full = true,
						py = "$space.6",
						px = "$space.4",
						EmptyState { icon = if q ~= "" then "search" else "pull-request", title = said[1], body = said[2] },
					}
				end
				return ui.column { w_full = true, table.unpack(list) }
			end, { w_full = true })
		end

		local function list(): Node
			return ui.presence(function(): string
				return state:get()
			end, function(key: string): Node
				if key == "idle" then
					return EmptyState {
						icon = "pull-request",
						title = zeron.s("board.empty.choose_title"),
						body = zeron.s("board.empty.choose_body"),
						fill = true,
					}
				elseif key == "loading" then
					local skeletons: { Node } = {}
					for _ = 1, 4 do
						table.insert(skeletons, skeleton.Row { lead = 24, title = 220, line = 140, trail = 48 })
					end
					return git.card(nil, skeletons)
				elseif key == "norepo" then
					return EmptyState {
						icon = "git-branch",
						title = zeron.s("board.empty.norepo_title"),
						body = zeron.s("board.empty.norepo_body"),
						fill = true,
					}
				elseif key == "failed" then
					return banner.Callout {
						tone = "danger",
						title = zeron.s("board.failed_title"),
						body = failed:peek() or "",
						action = {
							label = zeron.s("board.try_again"),
							on_click = function()
								load({ refresh = true })
							end,
						},
					}
				end
				return ui.column {
					id = "github-board-list",
					w_full = true,
					gap = "$space.3",
					git.card(search(), { rows() }),
					ui.row {
						w_full = true,
						gap = "$space.3",
						items = "center",
						Text {
							function(): string
								local total = paging:get().total
								return if total then zeron.s("board.count", { shown = #items:get(), total = total }) else ""
							end,
							style = "caption",
							tone = "tertiary",
							grow = 1,
						},
						ui.show(
							function(): boolean
								return paging:get().next ~= nil
							end,
							Button {
								zeron.t("board.load_more"),
								tone = "ghost",
								size = "sm",
								on_click = function()
									load({ more = true })
								end,
							}
						),
					},
				}
			end, { w_full = true, grow = 1, enter = motion.timed({ opacity = { 0, 1 } }, "fast"), exit = motion.timed({ opacity = 0 }, "instant"), mode = "wait" })
		end

		local function board_page(): Node
			-- In the page's room as Settings' pages are in theirs: the same
			-- top, gutters (tighter in a pane) and header. Its column is the
			-- wide one: a board's rows carry status, checks and who at their
			-- ends.
			return Page.Frame {
				class = "github-board",
				selectable = true,
				Page.Page {
					title = zeron.t("board.title"),
					width = "wide",
					description = description,
					actions = actions(),
					tabs = filters(),
					list(),
				},
			}
		end

		local locale = ui.shared("zeron.locale", "en")
		return ui.presence(function(): string
			local l = locale:get()
			return if type(l) == "string" then l else "en"
		end, function(): Node
			return board_page()
		end, { w_full = true, h_full = true })
	end)
end
