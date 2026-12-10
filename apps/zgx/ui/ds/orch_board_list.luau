--!strict
-- The board as a list: the same places as folding sections (Needs you,
-- Running, Planned, Done), a row a card, each on the board card's own
-- surface (its fill and corners), a small gap between. A row's head line is
-- the card's status glyph, whose it is, its title, then its status' words
-- and clock, its threads, its one chip and, where it asks, the control that
-- opens the ask whole; a card that needs the person carries its own
-- question and the ask's buttons under that line. An ask that is no one
-- card's (ds/orch_board_model's `shared`: the engine's "12 PRs to review",
-- standing on every review card) is said once, as its own row at the head
-- of Needs you, never under the cards it stands on. Snoozed folds under
-- Needs you and Earlier under Done, as the board's drawers do. A click
-- opens the card (its detail); a secondary click, its menu.
--
-- Two ways in. Inside the board (its list view), `Sections` shares the
-- board's own rows. By itself (an orchestrator's side panel), `List` takes
-- the board's props (ds/orch_board_ctx) and is the whole of it, at any
-- width:
--
--   List.List {
--     items = fn, cards = fn, asks = fn, orchestrators = fn,
--     thread_of = fn(chat), progress_of = fn(chat),
--     filter = fn -> orchestrator id,       -- its cards alone
--     compact = true,                        -- a side panel's width
--     fold = { open = fn(key, default) -> boolean, set = fn(key, open) },
--                                            -- where sections are folded,
--                                            -- kept by the host (keys:
--                                            -- needs_you, snoozed, running,
--                                            -- planned, done, earlier)
--     on_open_card = fn(id),                 -- a card opened: the host
--                                            -- shows its detail
--     on_answer = fn(ask, choice), on_snooze = fn(ask_id, until_ms?), …
--   }

local Icon = require("@self/icon")
local IconButton = require("@self/icon_button").IconButton
local Button = require("@self/button")
local ContextMenu = require("@self/context_menu")
local Choices = require("@self/orch_choices")
local decide = require("@self/orch_decide")
local material = require("@self/material")
local Fold = require("@self/orch_fold")
local hue = require("@self/orch_hue")
local locale = require("@self/locale")
local Ctx = require("@self/orch_board_ctx")
local Actions = require("@self/orch_board_actions")
local Card = require("@self/orch_board_card")
local trace = require("@self/orch_perf_trace")
local reduce = require("@self/motion")
local Motion = require("@self/orch_board_motion")
local Asks = require("@self/orch_asks")
local control = require("@self/control")
local FadeText = require("@self/fade_text")
local Text = require("@self/text")

local M = {}

export type FoldState = { open: (key: string, default: boolean) -> boolean, set: (key: string, open: boolean) -> () }

-- The sections, in order, and what folds under two of them.
M.SECTIONS = { "needs_you", "running", "planned", "done" }
local UNDER: { [string]: string } = { needs_you = "snoozed", done = "earlier" }
-- Which sections a tab of the board shows.
local TAB: { [string]: { [string]: boolean } } = {
	needs_you = { needs_you = true },
	running = { running = true, planned = true },
	done = { done = true },
}
-- Open until folded: the sections; folded until opened: what's under them.
local OPEN: { [string]: boolean } = { needs_you = true, running = true, planned = true, done = true, snoozed = false, earlier = false }
-- A section's rows before "Show n more".
local CAP = 30
-- Under this width a row's status words give way to its clock.
local NARROW = 440
local HEAD: { [string]: string } = { needs_you = "asked", running = "working", planned = "next", done = "done" }

-- Only the rows near the view are built (in whatever scrolls the list: a
-- page, a side panel): each row stands in a slot that hears from zgx
-- whether it is within MARGIN of the view (`on_visible`, its box grown by
-- `visible_margin`), as the transcript's runs do (ds/transcript). Away from
-- it, a slot holds the height its row was last laid out at (or a guess),
-- so the page keeps its length and nothing in view moves. When the list
-- first shows, the rows a view's height down are built at once (no frame
-- of empty slots); rows that come later (a section opened, Show more, a
-- card arriving) are built, and let go at their first layout if out of
-- reach.
local MARGIN = 240
-- A row's guessed height: its line, and an ask's question and buttons, or
-- Resume, under it, its surface's edges included (measured: 32, 82, 62). A
-- head line is LINE_H high, the same with an expand control in it or a chip.
local LINE_H = 30
local ROW_H, ASK_H, RESUME_H = LINE_H + 2, 82, 62
-- Between two rows (and the same in points, for the rows built at first).
local ROW_GAP = "$space.1"
local GAP = (ui.theme.get("space.1") :: number?) or 4
-- A section's head (its fold's line) and the gap above it.
local HEAD_H = 32 + ((ui.theme.get("space.2") :: number?) or 8)
-- Under the title, past the glyph: where a row's question and buttons start.
local INDENT = 29

-- A row's surface: the board card's fill and corners (ds/orch_board_card),
-- lit under the pointer and while its card is open.
local rest = material.pick("$zeron.settings.note", "$zeron.settings.card")
local function surface(props: any): Node
	local selected: (() -> boolean)? = props.selected
	local p: any = {
		w_full = true,
		min_w = 0,
		rounded = Card.RADIUS,
		bg = function(): string
			return if selected ~= nil and selected() then "$hover" else rest()
		end,
		hover = control.wash(),
		border = control.HAIRLINE,
		border_color = function(): string
			return if selected ~= nil and selected() then "$focus.ring" else "transparent"
		end,
	}
	for k, v in props do
		if k ~= "selected" then
			p[k] = v
		end
	end
	return ui.column(p)
end

-- The control that opens an ask whole, in a row's head line.
local function expand_button(ask: () -> any?, on_expand: (ask: any) -> ()): Node
	return ui.show(function(): boolean
		return ask() ~= nil
	end, IconButton {
		class = "orch-list-expand",
		icon = "expand-arrows",
		label = locale.t("ds.orch.decide.expand"),
		size = "sm",
		tone = "quiet",
		on_click = function()
			local a = ask()
			if a then
				on_expand(a)
			end
		end,
	})
end

-- Whether an ask's buttons have anything to show: its options, or a pick
-- on its way, taken or turned down. (With none, no empty line.)
local function has_choices(a: any?): boolean
	if not a then
		return false
	end
	return #decide.options(a) > 0 or decide.pending_of(a.id) ~= nil or decide.failed_of(a.id) ~= nil
end
-- The heights rows were laid out at, by card (and the list's density).
local HEIGHTS: { [string]: number } = {}
-- How far down a list builds its rows at once, past the window's height.
local function first_reach(): number
	local window = (ui :: any).window
	local ok, size = pcall(function(): any
		return window.size:peek()
	end)
	local h = if ok and type(size) == "table" and type(size.height) == "number" then size.height else 0
	if h < 200 then
		h = 1200
	end
	return h + MARGIN
end

type RowProps = { ctx: Ctx.Ctx, act: Actions.Actions, card: string, narrow: () -> boolean }

local Row = ui.component(function(props: RowProps): Node
	local ctx, act, id = props.ctx, props.act, props.card
	trace.hit("board.row")
	local entry = ui.computed(function(): Ctx.Entry?
		trace.hit("board.row_entry")
		return ctx.entry(id)
	end)
	local function e(): Ctx.Entry?
		return entry:get()
	end
	local selected = ui.computed(function(): boolean
		return ctx.selected() == id
	end)
	local tail = ui.computed(function(): string
		local x = e()
		return if x then Card.tail(ctx, x) else ""
	end)
	-- (Where the list is narrow the title keeps the room: its status' words
	-- give way to its clock where it has one, the glyph still saying which.)
	local words = ui.computed(function(): string
		local x = e()
		if not x or (props.narrow() and tail:get() ~= "") then
			return ""
		end
		return Card.words(x)
	end)
	-- Its own ask (not one shared with other cards: that has its own row).
	local ask = ui.computed(function(): any?
		local x = e()
		return if x and x.place == "needs_you" then x.own else nil
	end)
	-- How it comes in (ds/orch_board_motion): from where its card stood, as
	-- the board turns into the list; from its last row, as it moves.
	local m = ctx.motion
	local placed = entry:peek()
	local built = m.build(id, placed ~= nil and Motion.IN_DRAWER[placed.place] == true)
	local start = m.start(built)
	local mounted_el: any = nil
	ui.on_cleanup(function()
		if mounted_el then
			m.detach(id, mounted_el)
		end
	end)
	local line = ui.button {
		class = "orch-list-row",
		id = `orch-row-{id}`,
		label = function(): string
			local x = e()
			return if x then x.item.title or "" else ""
		end,
		selected = function(): boolean
			return selected:get()
		end,
		w_full = true,
		h = LINE_H,
		px = "$space.2",
		py = 0,
		gap = "$space.2",
		items = "center",
		rounded = Card.RADIUS,
		bg = "transparent",
		hover = {},
		focus = control.ring,
		active = { bg = "$pressed" },
		on_click = function()
			ctx.open(id)
		end,
		Card.Glyph {
			status = function(): string
				local x = e()
				return if x then x.status else "next"
			end,
			size = 13,
		},
		if ctx.owners
			then ui.div {
				class = "orch-list-owner",
				role = "img",
				label = function(): string
					return Card.owner_name(ctx, e())
				end,
				shrink = 0,
				hue.Dot {
					hue = function(): number?
						local x = e()
						local o = x and ctx.owner(x.item.orchestrator_id)
						return o and o.hue
					end,
					size = 7,
				},
			}
			else nil,
		FadeText {
			function(): string
				local x = e()
				return if x then x.item.title or "" else ""
			end,
			class = "orch-list-title",
			grow = 1,
			basis = 0,
			min_w = 64,
			style = "caption",
			color = "$text.primary",
		},
		ui.show(function(): boolean
			return words:get() ~= ""
		end, FadeText {
			function(): string
				return words:get()
			end,
			class = "orch-list-status",
			shrink = 4,
			min_w = 0,
			max_w = 220,
			style = "footnote",
			color = "$text.secondary",
		}),
		ui.show(function(): boolean
			return tail:get() ~= ""
		end, FadeText {
			function(): string
				return tail:get()
			end,
			class = "orch-list-clock",
			shrink = 0,
			max_w = 160,
			tabular = true,
			style = "footnote",
			color = "$text.tertiary",
		}),
		Card.Threads {
			count = function(): number
				local x = e()
				return if x then #(x.item.threads or {}) else 0
			end,
		},
		if ctx.compact
			then nil
			else Card.Chip {
				chip = function(): any
					local x = e()
					return x and x.card and x.card.chip
				end,
			},
		Card.Unseen {
			shown = function(): boolean
				local x = e()
				return x ~= nil and x.card ~= nil and x.card.unseen == true and x.place == "done"
			end,
		},
		if act.can("expand_ask")
			then expand_button(function(): any?
				return ask:get()
			end, act.expand)
			else nil,
	}
	-- Its question and the ask's own buttons, under its line.
	local asked = ui.show(function(): boolean
		return ask:get() ~= nil
	end, function(): Node
		return ui.column {
			class = "orch-list-ask",
			w_full = true,
			min_w = 0,
			pl = ui.raw(INDENT, "under the title, past the glyph"),
			pr = "$space.2",
			pb = "$space.2",
			gap = "$space.1",
			Text {
				function(): string
					local a = ask:get()
					return if a then Card.plain(a.question or "") else ""
				end,
				class = "orch-list-question",
				w_full = true,
				min_w = 0,
				wrap = true,
				lines = 2,
				truncate = true,
				style = "caption",
				color = "$text.secondary",
			},
			-- (Its expand control is in the head line.)
			ui.show(function(): boolean
				return has_choices(ask:get())
			end, Choices {
				ask = function(): any
					return ask:get()
				end,
				on_answer = function(a: any, choice: any): any
					return act.answer(a, choice)
				end,
				size = "xs",
				class = "orch-list-choices",
			}),
		}
	end)
	-- A paused one's Resume; a Stopped one's Continue (its thread sent on).
	local function foot(status: string, cls: string, key: string, run: (x: Ctx.Entry) -> ()): Node
		return ui.show(function(): boolean
			local x = e()
			return x ~= nil and x.status == status and act.can("resume")
		end, function(): Node
			return ui.row {
				w_full = true,
				pl = ui.raw(INDENT, "under the title, past the glyph"),
				pb = "$space.2",
				Button {
					class = cls,
					size = "xs",
					tone = "secondary",
					on_click = function()
						local x = entry:peek()
						if x then
							run(x)
						end
					end,
					Icon { name = "action-play", size = "xs" },
					locale.t(key),
				},
			}
		end)
	end
	local resume = foot("paused", "orch-list-resume", "orch.board.resume", act.resume)
	local continue_on = foot("stopped", "orch-list-continue", "orch.board.continue", act.continue_on)
	local whole = (ContextMenu {
		label = locale.t("orch.board.card_actions"),
		ring = Card.RADIUS,
		w_full = true,
		shrink = 0,
		items = function(): { any }?
			local x = entry:peek()
			trace.hit("board.menu")
			return if x then act.menu(x) else nil
		end,
		surface {
			class = "orch-list-item",
			id = `orch-item-{id}`,
			selected = function(): boolean
				return selected:get()
			end,
			line,
			asked,
			resume,
			continue_on,
		},
	}) :: Node
	return ui.div {
		w_full = true,
		min_w = 0,
		z = if built.how ~= nil then 1 else nil,
		ui.div {
			class = "orch-row-motion",
			w_full = true,
			min_w = 0,
			opacity = start,
			on_mount = function(el: any)
				mounted_el = el
				m.attach(id, el)
			end,
			on_resize = function(_size: any, el: any)
				m.placed(id, el)
			end,
			whole,
		},
	}
end)

-- Needs you's rows that are no card, at its head (the list's section, the
-- board's column). With the host's `needs` (ds/orch_board_ctx): the one
-- list's, the same rows Needs you shows (an ask of no Needs-you card, a
-- shared one among them, a chat awaiting input), with Needs you's own
-- answers, dismiss, expand and way into the thread (ds/orch_asks). Without
-- it: the shared asks alone (`SharedRows`).
function M.NeedRows(ctx: Ctx.Ctx, act: Actions.Actions): Node
	local props = ctx.props
	if not props.needs then
		return M.SharedRows(ctx, act)
	end
	local rows = ui.computed(function(): { any }
		return ctx.loose_needs()
	end)
	local rest = material.pick("$zeron.settings.note", "$zeron.settings.card")
	return ui.show(function(): boolean
		return #rows:get() > 0
	end, ui.column {
		id = "orch-needs-loose",
		class = "orch-needs-loose",
		w_full = true,
		min_w = 0,
		px = "$space.3",
		rounded = Card.RADIUS,
		bg = rest,
		Asks {
			needs = function(): { any }
				return rows:get()
			end,
			-- (Recent answers are Needs you's alone.)
			recent = function(): { any }
				return {}
			end,
			name_of = function(chat: string?): string?
				if props.name_of then
					return props.name_of(chat)
				end
				local t = ctx.thread(chat)
				return t and t.title
			end,
			on_answer = function(ask: any, choice: any): any
				return if props.on_answer then props.on_answer(ask, choice) else nil
			end,
			on_dismiss = function(ask: any)
				if props.on_dismiss_ask then
					props.on_dismiss_ask(ask)
				end
			end,
			on_open = function(chat: string, message: string?)
				if props.on_open_thread then
					props.on_open_thread(chat, message)
				end
			end,
			on_expand = props.on_expand_ask,
			limit = 4,
		},
	})
end

-- Needs you's shared asks (ds/orch_board_model's `shared`), each once, at
-- its head (the list's section, the board's column): what stands on many
-- cards said apart from them. Its head line opens it whole; its buttons, if
-- it has any, under it. (Each counts one in Needs you's figures.)
function M.SharedRows(ctx: Ctx.Ctx, act: Actions.Actions): Node
	local shared_key = ui.computed(function(): string
		local ids: { string } = {}
		for _, a in ctx.board().shared do
			table.insert(ids, a.id)
		end
		return table.concat(ids, "\n")
	end)
	local shared_ids = ui.computed(function(): { string }
		local k = shared_key:get()
		return if k == "" then {} else string.split(k, "\n")
	end)
	local function shared_of(ask_id: string): any?
		for _, a in ctx.board().shared do
			if a.id == ask_id then
				return a
			end
		end
		return nil
	end
	local function shared_row(ask_id: string): Node
		local ask = ui.computed(function(): any?
			return shared_of(ask_id)
		end)
		local function a(): any?
			return ask:get()
		end
		local can_expand = act.can("expand_ask")
		local line = ui.button {
			class = "orch-list-shared-line",
			label = function(): string
				local x = a()
				return if x then Card.plain(x.question or "") else ""
			end,
			w_full = true,
			h = LINE_H,
			px = "$space.2",
			py = 0,
			gap = "$space.2",
			items = "center",
			rounded = Card.RADIUS,
			bg = "transparent",
			hover = {},
			focus = control.ring,
			active = { bg = "$pressed" },
			on_click = function()
				local x = ask:peek()
				if x and can_expand then
					act.expand(x)
				end
			end,
			Card.Glyph {
				status = function(): string
					local x = a()
					return if x and x.origin == "review" then "review" else "asked"
				end,
				size = 13,
			},
			if ctx.owners
				then ui.div {
					class = "orch-list-owner",
					role = "img",
					shrink = 0,
					hue.Dot {
						hue = function(): number?
							local x = a()
							local o = x and ctx.owner(x.orchestrator_id)
							return o and o.hue
						end,
						size = 7,
					},
				}
				else nil,
			FadeText {
				function(): string
					local x = a()
					return if x then Card.plain(x.question or "") else ""
				end,
				class = "orch-list-title",
				grow = 1,
				basis = 0,
				min_w = 64,
				style = "caption",
				color = "$text.primary",
			},
			if can_expand then expand_button(a, act.expand) else nil,
		}
		return surface {
			class = "orch-list-shared",
			id = `orch-list-ask-{ask_id}`,
			line,
			ui.show(function(): boolean
				return has_choices(a())
			end, function(): Node
				return ui.column {
					w_full = true,
					min_w = 0,
					pl = ui.raw(INDENT, "under the title, past the glyph"),
					pr = "$space.2",
					pb = "$space.2",
					Choices {
						ask = function(): any
							return a()
						end,
						on_answer = function(x: any, choice: any): any
							return act.answer(x, choice)
						end,
						size = "xs",
						class = "orch-list-choices",
					},
				}
			end),
		}
	end
	local function shared_rows(): Node
		return ui.show(function(): boolean
			return shared_key:get() ~= ""
		end, function(): Node
			return ui.each(shared_ids, shared_row, {
				key = function(ask_id: string): string
					return ask_id
				end,
				class = "orch-list-shared-rows",
				direction = "column",
				gap = ROW_GAP,
				w_full = true,
				-- (Apart from the cards under it by a row's gap.)
				pb = ROW_GAP,
			})
		end)
	end
	return shared_rows()
end

export type SectionsProps = {
	ctx: Ctx.Ctx,
	act: Actions.Actions,
	-- The board's tab (a state): the sections it shows.
	tab: any?,
	fold: FoldState?,
}

M.Sections = ui.component(function(props: SectionsProps): Node
	local ctx, act = props.ctx, props.act
	local own_fold = ui.use_state({} :: { [string]: boolean })
	local shown = ui.use_state({} :: { [string]: number })
	local function is_open(key: string): boolean
		if props.fold then
			return props.fold.open(key, OPEN[key])
		end
		local v = own_fold:get()[key]
		if v == nil then
			return OPEN[key]
		end
		return v
	end
	local function set_open(key: string, open: boolean)
		if props.fold then
			props.fold.set(key, open)
		else
			own_fold:set_key(key, open)
		end
	end
	local function count(place: string): number
		return #ctx.ids(place)
	end
	local function cap_of(place: string): number
		return shown:get()[place] or CAP
	end
	-- Narrow: a side panel at its slimmest (by the list's own width).
	local root = ui.ref()
	local is_narrow = ui.computed(function(): boolean
		local w = root.width
		return w ~= nil and w > 0 and w < NARROW
	end)
	local function narrow(): boolean
		return is_narrow:get()
	end

	-- Rows built as the list first shows (before its first layout, when the
	-- slots first hear where they are): as many as a view's height (and
	-- MARGIN) takes, in order.
	local laid_out = false
	local reach = first_reach()
	-- (Needs you's shared asks stand first: their rows count too.)
	reach -= #ctx.board().shared * (ROW_H + GAP)
	local function guess(id: string): number
		local e = ctx.entry(id)
		if not e then
			return ROW_H
		end
		if e.place == "needs_you" and e.own then
			return ASK_H
		elseif (e.status == "paused" or e.status == "stopped") and act.can("resume") then
			return RESUME_H
		end
		return ROW_H
	end

	-- A row's slot: its row while near the view, else its height.
	-- (Step 3's board-to-list morph pairs a card with its row: only rows
	-- built, those in view, take part; a held slot has no box to pair.)
	local function slot(id: string): Node
		local key = `{id}:{if ctx.compact then "c" else "r"}`
		-- (A row's builder is untracked: reading its entry here follows nothing.)
		local h = HEIGHTS[key] or guess(id)
		local first = true
		if not laid_out then
			first = reach > 0
			reach -= h + GAP
		end
		local near = ui.use_state(first)
		local held = ui.use_state(h)
		return ui.div {
			class = "orch-list-slot",
			w_full = true,
			min_w = 0,
			visible_margin = MARGIN,
			on_visible = function(visible: boolean)
				laid_out = true
				if near:peek() ~= visible then
					near:set(visible)
				end
			end,
			on_resize = function(size: { w: number, h: number })
				if near:peek() and size.h > 0 then
					HEIGHTS[key] = size.h
					if math.abs(held:peek() - size.h) >= 0.5 then
						held:set(size.h)
					end
				end
			end,
			ui.switch(function(): string
				return if near:get() then "row" else "held"
			end, {
				row = function(): Node
					return Row { ctx = ctx, act = act, card = id, narrow = narrow }
				end,
				held = function(): Node
					return ui.div {
						class = "orch-list-held",
						w_full = true,
						h = function(): number
							return held:get()
						end,
					}
				end,
			}),
		}
	end

	local function rows(place: string): Node
		-- (Built at first: its section's head above it, and the gap before
		-- it, take a row's worth of the reach too.)
		if not laid_out then
			reach -= HEAD_H
		end
		local ids = ui.computed(function(): { string }
			trace.hit("board.ids")
			local all = ctx.ids(place)
			local cap = cap_of(place)
			if #all <= cap then
				return all
			end
			local out: { string } = {}
			for i = 1, cap do
				table.insert(out, all[i])
			end
			return out
		end)
		local more = ui.computed(function(): number
			return math.max(0, count(place) - cap_of(place))
		end)
		return ui.column {
			w_full = true,
			min_w = 0,
			ui.each(ids, function(id: string): Node
				return slot(id)
			end, {
				key = function(id: string): string
					return id
				end,
				animate = reduce.layout({ duration = Motion.TRAVEL, ease = Motion.EASE }),
				class = "orch-list-rows",
				direction = "column",
				gap = ROW_GAP,
				w_full = true,
			}),
			ui.show(function(): boolean
				return more:get() > 0
			end, function(): Node
				return ui.button {
					class = "orch-show-more",
					w_full = true,
					h = 26,
					px = "$space.2",
					focus_on_press = false,
					items = "center",
					rounded = "$radius.md",
					bg = "transparent",
					hover = control.wash(),
					focus = control.ring,
					active = { bg = "$pressed" },
					color = "$text.tertiary",
					on_click = function()
						shown:set_key(place, cap_of(place) + CAP)
					end,
					Text {
						function(): string
							return locale.s("orch.board.show_more", { n = more:get() })
						end,
						style = "label",
						tone = "inherit",
					},
				}
			end),
		}
	end

	-- What folds under a section (Snoozed, Earlier): its own quiet head.
	local function under(place: string): Node
		return ui.show(function(): boolean
			return count(place) > 0
		end, ui.column {
			w_full = true,
			pl = "$space.3",
			Fold {
				id = `orch-list-{place}`,
				title = locale.t(`orch.board.place.{place}`),
				count = function(): number
					return count(place)
				end,
				open = function(): boolean
					return is_open(place)
				end,
				on_toggle = function(open: boolean)
					set_open(place, open)
				end,
				ui.show(function(): boolean
					return is_open(place)
				end, function(): Node
					return rows(place)
				end),
			},
		})
	end

	local function section(place: string): Node
		local sub = UNDER[place]
		return ui.column {
			class = "orch-list-section",
			w_full = true,
			min_w = 0,
			hidden = function(): boolean
				local t = if props.tab then props.tab:get() else "all"
				if t ~= "all" and not (TAB[t] and TAB[t][place]) then
					return true
				end
				-- (Planned, with nothing planned: no section.)
				return place == "planned" and count(place) == 0
			end,
			Fold {
				id = `orch-list-{place}`,
				title = locale.t(`orch.board.place.{place}`),
				-- (Needs you's: the one list's count, ds/orch_board_ctx; else
				-- its shared asks' rows too.)
				count = function(): number
					if place ~= "needs_you" then
						return count(place)
					end
					local fig = ctx.needs_figure()
					return if fig then fig.shown else count(place) + #ctx.board().shared
				end,
				icon = Card.Glyph {
					status = function(): string
						return HEAD[place]
					end,
					size = 14,
				},
				-- (Done's: archive every closed card, Earlier's too.)
				aside = if place == "done" then Actions.archive_button(act) else nil,
				open = function(): boolean
					return is_open(place)
				end,
				on_toggle = function(open: boolean)
					set_open(place, open)
				end,
				ui.column {
					w_full = true,
					min_w = 0,
					ui.show(function(): boolean
						return is_open(place)
					end, function(): Node
						if place == "needs_you" then
							return ui.column { w_full = true, min_w = 0, M.NeedRows(ctx, act), rows(place) }
						end
						return rows(place)
					end),
					ui.show(function(): boolean
						return count(place) == 0
							and (sub == nil or count(sub) == 0)
							and (place ~= "needs_you" or #ctx.loose_needs() == 0)
					end, ui.row {
						class = "orch-list-empty",
						w_full = true,
						h = 30,
						px = "$space.2",
						items = "center",
						Text {
							locale.t(`orch.board.none.{place}`),
							style = "caption",
							color = "$text.tertiary",
						},
					}),
					if sub then under(sub) else nil,
				},
			},
		}
	end

	return ui.column {
		ref = root,
		id = "orch-list",
		class = "orch-list",
		w_full = true,
		min_w = 0,
		gap = "$space.2",
		section("needs_you"),
		section("running"),
		section("planned"),
		section("done"),
	}
end)

export type Props = Ctx.Props

-- The list by itself: the whole of it, from a host's rows.
M.List = ui.component(function(props: Props): Node
	local ctx = Ctx.make(props)
	local act = Actions.make(ctx)
	-- Its own menu (ds/orch_board_actions `board_menu`): a "…" at the end
	-- of the first section's head, never a row of its own, and a secondary
	-- click around its rows.
	local more_open = ui.use_state(false)
	local more: Node? = nil
	if act.board_menu() ~= nil then
		more = ui.row {
			class = "orch-list-head",
			absolute = true,
			top = 0,
			inset_end = 0,
			h = control.SCALE.md,
			items = "center",
			ContextMenu {
				open = more_open,
				label = locale.t("orch.board.menu"),
				shrink = 0,
				items = function(): { any }?
					return act.board_menu()
				end,
				IconButton {
					id = "orch-list-more",
					icon = "more-horizontal",
					label = locale.t("orch.board.menu"),
					size = "sm",
					tone = "quiet",
					lit = function(): boolean
						return more_open:get()
					end,
					on_click = function()
						more_open:set(true)
					end,
				},
			},
		}
	end
	return ui.column {
		id = props.id or "orch-board-list",
		class = "orch-board-list",
		w_full = true,
		min_w = 0,
		-- (Its "…" placed over its first head.)
		relative = true,
		ContextMenu {
			label = locale.t("orch.board.menu"),
			w_full = true,
			min_w = 0,
			items = function(): { any }?
				return act.board_menu()
			end,
			M.Sections { ctx = ctx, act = act, tab = props.tab, fold = props.fold },
		},
		more,
		ctx.motion.host(),
	}
end)

return M
