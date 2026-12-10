-- The styleguide's contents column, as Zeron's lists are: a find field,
-- then the parts under their headings, each its chapters (a number, a title,
-- how many pages; folding as the sidebar's groups fold), each chapter its
-- pages, the open one on the flat selected wash. A page row is a
-- button named by the page's title (what tests/design_lint.rs walks); a
-- chapter's row isn't one.
--
--   nav.view { pages = PAGES, shown = on_page, go = router.navigate }
local ds = require("@ds")
local SessionRow = require("@ds/session_row")
local PARTS = require("@styleguide/chapters")

type Page = { id: string, title: string, about: string }
export type Props = {
	pages: { [string]: Page },
	-- Whether the page `id` is the one shown (tracked).
	shown: (id: string) -> boolean,
	go: (id: string) -> (),
}

local M = {}

-- What the find field holds, and the chapters folded away (kept across
-- launches; every chapter open by default).
M.query = ui.state("styleguide_query", "")
M.folded = ui.persist("styleguide_folded", {} :: { [string]: boolean })

local function words(s: string): string
	return string.lower(s)
end

-- Whether a page answers the find field's words.
local function matches(p: Page, q: string): boolean
	if q == "" then
		return true
	end
	return string.find(words(p.title), q, 1, true) ~= nil or string.find(words(p.id), q, 1, true) ~= nil
end

local function count(chapter: any): number
	return #chapter.pages
end

-- Folds or opens a chapter (the tree's own fold plays: ds/session_row `Fold`).
function M.set_folded(id: string, folded: boolean)
	if (M.folded:peek()[id] == true) == folded then
		return
	end
	local f = table.clone(M.folded:peek())
	f[id] = if folded then true else nil
	M.folded:set(f)
end

-- Each chapter's tile, as a project's in Zeron's sidebar.
local ICON: { [string]: string } = {
	system = "checklist",
	foundations = "palette",
	primitives = "widget",
	patterns = "list",
	features = "magic-stick",
	screens = "monitor",
	orchestration = "users-group-rounded",
	unsorted = "folder",
}

-- While finding, what's open: every chapter with a page that answers.
local function searching(): boolean
	return M.query:get() ~= ""
end

-- The parts as the contents show them: the chapters' pages, then any page
-- no chapter names yet, so a new page shows at once (in "Unsorted": the
-- test fails until it has its chapter).
local function parts(pages: { [string]: Page }): { any }
	local named: { [string]: boolean } = {}
	for _, id in M.ids() do
		named[id] = true
	end
	local loose: { string } = {}
	for id in pages do
		if not named[id] then
			table.insert(loose, id)
		end
	end
	if #loose == 0 then
		return PARTS
	end
	table.sort(loose)
	local out = table.clone(PARTS) :: { any }
	table.insert(out, {
		title = "Unsorted",
		chapters = { { id = "unsorted", number = "··", title = "Not in a chapter", pages = loose } },
	})
	return out
end

-- The contents, as Zeron's sidebar lists its groups (ds/session_row): each
-- part under a section's title, each chapter a group's header (its tile, its
-- name, folded how many it holds), its pages rows on the group's tree; a
-- chapter folds as a group does.
local function rows(props: Props): { Node }
	local SLOT, GAP = SessionRow.SLOT, 0
	local TRUNK = SessionRow.SLOT / 2
	local out: { Node } = {}
	for _, part in parts(props.pages) do
		table.insert(out, SessionRow.Section { title = part.title })
		for _, chapter in part.chapters do
			local function open(): boolean
				return searching() or not M.folded:get()[chapter.id]
			end
			-- The chapter's pages, in order.
			local entries: { Page } = {}
			for _, id in chapter.pages do
				local p = props.pages[id]
				if p then
					table.insert(entries, p)
				end
			end
			-- Whether a page shows: always, or while finding, if it answers.
			local function shown(p: Page): boolean
				return not searching() or matches(p, words(M.query:get()))
			end
			local function last_shown(): number
				for i = #entries, 1, -1 do
					if shown(entries[i]) then
						return i
					end
				end
				return 0
			end
			local function height(): number
				local h = 0
				for _, p in entries do
					if shown(p) then
						h += SLOT
					end
				end
				return h
			end
			table.insert(
				out,
				SessionRow.Header {
					id = `chapter-{chapter.id}`,
					name = function(): string
						return chapter.title
					end,
					icon = (ICON[chapter.id] or "folder") :: any,
					count = function(): number
						return count(chapter)
					end,
					open = open,
					on_toggle = function()
						M.set_folded(chapter.id, not M.folded:peek()[chapter.id])
					end,
				}
			)
			local body: { Node } = {}
			for i, p in entries do
				local tree = function(): SessionRow.Tree?
					return {
						trunk = function(): number
							return TRUNK
						end,
						last = function(): boolean
							return i >= last_shown()
						end,
					}
				end
				table.insert(body, ui.show(function(): boolean
					return shown(p)
				end, ui.div {
					id = `page-{p.id}`,
					w_full = true,
					SessionRow.Row {
						cur = function(): any
							return { id = p.id, title = p.title }
						end,
						harness = function(): boolean
							return false
						end,
						selected = function(): boolean
							return props.shown(p.id)
						end,
						on_click = function()
							props.go(p.id)
						end,
						tree = tree,
						gap = GAP,
					},
				}))
			end
			table.insert(
				out,
				SessionRow.Fold {
					open = open,
					h = height,
					-- (Out of the flow, at the fold's top: the fold clips it as it
					-- eases, its pages never squeezed to nothing.)
					body = ui.column { absolute = true, left = 0, right = 0, top = 0, gap = GAP, table.unpack(body) },
				}
			)
		end
	end
	return out
end

-- The contents as one node: a component, as the rows keep state of their own
-- (the pointer over them, their folds).
local Contents = ui.component(function(props: Props): Node
	return ui.column { w_full = true, table.unpack(rows(props)) }
end)
function M.rows(props: Props): { Node }
	return { Contents(props) }
end

-- Finding (⌘K, or the row): the row stands aside for the field, focused;
-- Escape, or leaving it empty, puts the row back.
M.finding = ui.state("styleguide_finding", false)
function M.start_finding()
	M.finding:set(true)
end
local function stop_finding()
	M.query:set("")
	M.finding:set(false)
end

-- The top of the contents, as Zeron's sidebar's: a row that finds (its
-- glyph, its words, its keys at its end), the field in its place while
-- finding. Enter opens the first page found.
function M.find(props: Props): Node
	local function first()
		local q = words(M.query:peek())
		for _, part in PARTS do
			for _, chapter in part.chapters do
				for _, id in chapter.pages do
					local p = props.pages[id]
					if p and q ~= "" and matches(p, q) then
						props.go(id)
						return
					end
				end
			end
		end
	end
	return ui.presence(function(): boolean
		return M.finding:get()
	end, function(on: boolean): Node
		if on then
			return ds.SearchField {
				value = M.query,
				placeholder = "Find a page",
				name = "Find a page",
				size = "sm",
				quiet = true,
				w_full = true,
				autofocus = true,
				on_commit = first,
				on_key = function(e): boolean?
					if e.key == "Escape" then
						stop_finding()
						return true
					end
					return nil
				end,
			}
		end
		return SessionRow.Frame {
			id = "styleguide-find",
			name = "Find a page",
			lead = ds.Icon { name = "search", size = 16 },
			words = SessionRow.line(SessionRow.label("Find a page"), ds.Kbd { keys = "cmd+k", tone = "quiet" }),
			on_click = M.start_finding,
		}
	end, { w_full = true })
end

-- Opens the chapter the page `id` is in, if it's folded: the page shown is
-- always in sight in the contents.
function M.reveal(id: string)
	for _, part in PARTS do
		for _, chapter in part.chapters do
			if table.find(chapter.pages, id) and M.folded:peek()[chapter.id] then
				M.set_folded(chapter.id, false)
				return
			end
		end
	end
end

-- The chapter a page is in (its title), or nil.
function M.chapter_of(id: string): string?
	for _, part in PARTS do
		for _, chapter in part.chapters do
			if table.find(chapter.pages, id) then
				return chapter.title
			end
		end
	end
	return nil
end

-- Every page id the chapters name, in order (for the test).
function M.ids(): { string }
	local out: { string } = {}
	for _, part in PARTS do
		for _, chapter in part.chapters do
			for _, id in chapter.pages do
				table.insert(out, id)
			end
		end
	end
	return out
end

return M
