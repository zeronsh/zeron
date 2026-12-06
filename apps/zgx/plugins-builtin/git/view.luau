--!strict

local IconButton = require("@ds/icon_button").IconButton
local control = require("@ds/control")
local git = require("@ds/git")
local toolbar = require("@ds/toolbar")
local Menu = require("@ds/menu")
local Dropdown = require("@ds/dropdown")
local Dialog = require("@ds/dialog").Dialog
local TextField = require("@ds/text_field")
local EmptyState = require("@ds/empty_state")
local progress = require("@ds/progress")
local Text = require("@ds/text") :: any

local SCOPES = { "working", "branch", "turn" }
local SCOPE_ICON: { [string]: string } = { working = "pen", branch = "git-branch", turn = "chat-round-line" }

local WIDE = 760

return function(zeron: any, Repo: any, words: any)
	local ChangesView = require("./changes")(zeron, Repo, words)
	local HistoryView, CommitView = require("./history")(zeron, Repo, words)

	local function branch_switcher(m: any): Node
		local value = ui.use_state(nil :: string?)
		local naming = ui.use_state(false)
		local name = ui.use_state("")
		ui.effect(function()
			local s = m.status:get()
			local now = if s then s.branch or (s.oid and string.sub(s.oid, 1, 7)) else nil
			if value:peek() ~= now then
				value:set(now)
			end
		end)
		local items = ui.computed(function(): { any }
			local out: { any } = {}
			local s = m.status:get()
			local current = s and s.branch
			local list = m.branches:get()
			if not list then
				if current then
					table.insert(out, { value = current, label = current, icon = "git-branch" })
				end
				return out
			end
			for _, b in list do
				local value_of = if b.remote then b.local_name or b.name else b.name
				local tag: string? = nil
				if b.current then
					tag = zeron.s("branches.current")
				elseif b.remote then
					tag = string.match(b.name, "^([^/]+)/") or "origin"
				else
					local parts: { string } = {}
					if (b.ahead or 0) > 0 then
						table.insert(parts, `↑{b.ahead}`)
					end
					if (b.behind or 0) > 0 then
						table.insert(parts, `↓{b.behind}`)
					end
					tag = if #parts > 0 then table.concat(parts, " ") else nil
				end
				table.insert(out, {
					value = value_of,
					label = value_of,
					icon = if b.remote then "cloud" else "git-branch",
					tag = tag,
				})
			end
			return out
		end)
		local function create()
			local wanted = string.gsub(string.gsub(name:peek(), "^%s+", ""), "%s+$", "")
			if wanted == "" then
				return
			end
			naming:set(false)
			m.act("switch", "switch", { branch = wanted, create = true }, function()
				name:set("")
				m.branches:set(nil)
			end)
		end
		return ui.row {
			id = "git-branch",
			shrink = 1,
			min_w = 0,
			Dropdown {
				value = value,
				items = items,
				tone = "chip",
				icon = "git-branch",
				placeholder = zeron.t("branches.none"),
				search = zeron.t("branches.search"),
				label = zeron.s("branches.label"),
				width = "$zeron.menu.panel_width",
				-- (Under its trigger's end, as the band's other menus open:
				-- inside the panel, never off its edge.)
				placement = { side = "bottom", align = "end", offset = 4 },
				on_open = function()
					m.load_branches()
				end,
				on_choose = function(chosen: string)
					local s = m.status:peek()
					if s and chosen == s.branch then
						return
					end
					m.act("switch", "switch", { branch = chosen }, function()
						m.branches:set(nil)
					end)
				end,
				actions = {
					{
						label = zeron.t("branches.new"),
						icon = "plus",
						on_click = function()
							naming:set(true)
						end,
					},
				},
				empty = function(query: string): any
					return { title = zeron.s("branches.no_match", { query = query }) }
				end,
			},
			Dialog {
				open = naming,
				title = zeron.t("branches.new_title"),
				body = function(): string
					local s = m.status:get()
					return zeron.s("branches.new_body", { from = (s and s.branch) or "HEAD" })
				end,
				confirm = { label = zeron.s("branches.create"), on_click = create },
				TextField {
					value = name,
					name = zeron.s("branches.name"),
					placeholder = zeron.t("branches.name_placeholder"),
					autofocus = true,
					on_commit = function()
						create()
					end,
				},
			},
		}
	end

	local taken: { [string]: boolean } = {}

	local function scope_chip(m: any): Node
		local value = ui.use_state(m.scope:peek() :: string?)
		ui.effect(function()
			local s = m.scope:get()
			if value:peek() ~= s then
				value:set(s)
			end
		end)
		local items: { any } = {}
		for _, s in SCOPES do
			table.insert(items, { value = s, label = zeron.s(`scope.{s}`), icon = SCOPE_ICON[s], description = zeron.s(`scope.{s}_about`) })
		end
		return ui.row {
			id = "git-scope",
			shrink = 0,
			Dropdown {
				value = value,
				items = items,
				search = false,
				tone = "chip",
				icon = function(): any
					return SCOPE_ICON[m.scope:get()] or "pen"
				end,
				label = zeron.s("scope.label"),
				width = "$zeron.menu.panel_width",
				placement = { side = "bottom", align = "start", offset = 4 },
				on_choose = function(chosen: string)
					m.set_scope(chosen, nil)
				end,
			},
		}
	end

	local function base_chip(m: any, wrapped: State<boolean>): Node
		local value = ui.use_state(nil :: string?)
		ui.effect(function()
			local c = m.changes:get()
			local s = m.status:get()
			local now = m.base:get() or (c and c.base) or (s and s.base)
			if value:peek() ~= now then
				value:set(now)
			end
		end)
		local items = ui.computed(function(): { any }
			local out: { any } = {}
			local list = m.branches:get()
			local current = value:get()
			if not list then
				if current then
					table.insert(out, { value = current, label = current, icon = "git-branch" })
				end
				return out
			end
			for _, b in list do
				if not b.current then
					table.insert(out, { value = b.name, label = b.name, icon = if b.remote then "cloud" else "git-branch" })
				end
			end
			return out
		end)
		return ui.show(function(): boolean
			return m.scope:get() == "branch"
		end, ui.row {
			id = "git-base",
			shrink = 0,
			h = control.SCALE.xs,
			-- Wrapped under the scope: "against" starts where the scope
			-- chip's words do (text on text, not box on box). On one line:
			-- the same gap from the chip's edge to the word as from the word
			-- to the next chip's edge.
			pl = function(): any
				if not wrapped:get() then
					return 0
				end
				-- (The chip's words start past its padding, its 12-point
				-- glyph and the gap after it.)
				local tight = (ui.theme.get("zeron.space.tight") :: number)
				return ui.raw(tight * 2 + 12, "where a chip's words start: its padding, glyph and gap")
			end,
			items = "center",
			gap = "$space.1",
			Text {
				zeron.t("scope.against"),
				style = "caption",
				tone = "secondary",
				class = "git-against",
				shrink = 0,
				mb = "$zeron.space.hair",
			},
			Dropdown {
				value = value,
				items = items,
				tone = "chip",
				icon = "git-branch",
				placeholder = zeron.t("scope.base_choose"),
				search = zeron.t("branches.search"),
				label = zeron.s("scope.base_label"),
				width = "$zeron.menu.panel_width",
				placement = { side = "bottom", align = "start", offset = 4 },
				on_open = function()
					m.load_branches()
				end,
				on_choose = function(chosen: string)
					m.set_scope("branch", chosen)
				end,
			},
		})
	end

	local function more_menu(m: any): Node
		local open = ui.use_state(false)
		local trigger = IconButton {
			id = "git-more",
			icon = "more-horizontal",
			label = zeron.s("more.label"),
			tone = "quiet",
			tooltip_side = "bottom",
			lit = open,
			on_click = function()
				open:set(true)
			end,
		}
		-- (A menu's panel, ds/menu's own: its glass, width and edge to edge.)
		return ui.menu(Menu.panel({
			open = open,
			anchor = trigger,
			label = zeron.s("more.label"),
			placement = { side = "bottom", align = "end", offset = 4 },
			w = ui.theme.get("zeron.menu.width") :: number?,
			build = function(): Node
				local busy = m.acting:peek() ~= nil
				local s = m.status:peek()
				local function row(icon: string, label: string, run: () -> (), danger: boolean?, disabled: boolean?): Node
					return Menu.Row {
						icon = icon :: any,
						label = label,
						danger = danger,
						role = "menuitem",
						disabled = disabled or busy,
						on_click = function()
							open:set(false)
							run()
						end,
					}
				end
				return Menu.Group {
					row("refresh", zeron.s("more.fetch"), function()
						m.act("fetch", "fetch")
					end),
					row("arrow-down", zeron.s("more.pull"), function()
						m.act("pull", "pull")
					end, false, not (s and s.upstream)),
					row("trash-bin-minimalistic", zeron.s("more.discard_all"), function()
						m.set_scope("working", nil)
						m.discard_ask:set(os.clock())
					end, true, not s or (s.changes or 0) == 0),
				}
			end,
		}, "menu"))
	end

	return ui.component(function(props: { tab: any, view: string, panel: any? }): Node
		local data = props.tab.data or {}
		local here = zeron.context("session")
		local id = data.session or (here and here.id)
		if type(id) ~= "string" or id == "" then
			return EmptyState { icon = "git-branch", title = zeron.s("tab.no_session_title"), body = zeron.s("tab.no_session_body"), fill = true }
		end
		local m = Repo.get(id)
		local shows = ui.use_state(false)
		m.watch(shows)
		local view = props.view
		local asked = `{id}|{data.opened or ""}|{data.scope or ""}`
		if not taken[asked] then
			taken[asked] = true
			if data.scope == "working" or data.scope == "branch" or data.scope == "turn" then
				m.set_scope(data.scope, nil)
			end
		end
		local width = ui.use_state("")
		local scope_wrapped = ui.use_state(false)

		-- (A band as the panel's others are: the browser's bar, the file's
		-- head; 40 points, its controls the panel's 24, its first under the
		-- strip's first tab, its last under the strip's end.)
		local head = toolbar.Toolbar {
			look = "bar",
			roving = false,
			-- (40 points, as the panel's other bands; taller only when what
			-- Changes is of and its base must take two lines.)
			min_h = "$zeron.files.head",
			-- (Edge to edge, for its hairline: the tab's side room is its inset.)
			inset_start = "$space.2",
			-- (Its last control ends where the card's under it do: the
			-- card's edge and its head's trailing inset.)
			inset_end = ui.raw(git.end_inset() + (ui.theme.get("space.2") :: number), "the tab's side room, the card's edge and its head's trailing inset"),
			-- (Its ends on the first line: the base, wrapped, under it.)
			items = "start",
			box = { id = "git-head", py = "$space.2" },
			-- At the band's start, what Changes is of and, at the Branch
			-- scope, what it's against, on one line; the base goes under it
			-- only when the band has no room for both.
			if view == "changes"
				then ui.row {
					id = "git-scope-group",
					grow = 1,
					min_w = 0,
					flex_wrap = true,
					gap = "$space.1",
					items = "center",
					on_resize = function(size)
						local now = size.h > 30
						if scope_wrapped:peek() ~= now then
							scope_wrapped:set(now)
						end
					end,
					scope_chip(m),
					base_chip(m, scope_wrapped),
				}
				else ui.div { grow = 1 },
			-- At its end, as the browser's page controls are: the branch,
			-- the rest.
			toolbar.Group {
				gap = "$space.1",
				box = { id = "git-head-controls" },
				branch_switcher(m),
				more_menu(m),
			},
		}

		local function phase(): string
			local p = m.problem:get()
			if p and not m.status:get() then
				return `problem:{p.reason}:{p.code or ""}`
			end
			if not m.status:get() or width:get() == "" then
				return "asking"
			end
			return `ready:{view}:{width:get()}`
		end
		local content = ui.presence(phase, function(key: string): Node
			if key == "asking" then
				return ui.column {
					w_full = true,
					grow = 1,
					items = "center",
					justify = "center",
					gap = "$space.3",
					progress.ProgressRing { size = 20, tone = "neutral", label = zeron.s("loading") },
					Text { zeron.t("tab.asking"), style = "caption", tone = "tertiary" },
				}
			end
			local problem = string.match(key, "^problem:")
			if problem then
				local p = m.problem:peek()
				local said = words(p, m.status:peek())
				return EmptyState {
					icon = if p.code == "not_a_repo" or p.code == "no_checkout"
						then "folder"
						elseif p.reason == "offline" or p.reason == "timeout" then "wifi-off"
						else "plug-circle",
					title = said.title,
					body = said.body,
					action = if said.retry
						then {
							label = zeron.s("try_again"),
							on_click = function()
								m.refresh(true)
							end,
						}
						else nil,
					fill = true,
				}
			end
			local which, layout = string.match(key, "^ready:([^:]+):(.+)$")
			local wide = layout == "wide"
			if which == "history" then
				return HistoryView { model = m, wide = wide, panel = props.panel }
			elseif which == "commit" then
				local c = data.commit
				if type(c) ~= "table" or type(c.sha) ~= "string" then
					return EmptyState { icon = "git-commit", title = zeron.s("history.pick_title"), body = zeron.s("history.pick_body"), size = "sm", fill = true }
				end
				return CommitView { model = m, c = c, wide = wide, panel = props.panel }
			end
			return ChangesView { model = m, wide = wide }
		end, { w_full = true, grow = 1, min_h = 0 })

		return ui.column {
			id = "git-tab",
			class = "git-tab",
			w_full = true,
			h_full = true,
			on_visible = function(now: boolean)
				if shows:peek() ~= now then
					shows:set(now)
				end
			end,
			-- (A commit's tab, with no band: room over its title instead.)
			pt = if view == "commit" then "$space.3" else nil,
			pb = "$space.2",
			gap = "$space.2",
			on_resize = function(size)
				if size.w <= 0 then
					return
				end
				local now = if size.w >= WIDE then "wide" else "narrow"
				if width:peek() ~= now then
					width:set(now)
				end
			end,
			ui.show(function(): boolean
				return view ~= "commit" and m.status:get() ~= nil
			end, head),
			-- (Its sides the tab strip's and the browser bar's: the first
			-- control under the first tab, the last under the strip's end.)
			ui.column { w_full = true, grow = 1, min_h = 0, px = "$space.2", content },
		}
	end)
end
