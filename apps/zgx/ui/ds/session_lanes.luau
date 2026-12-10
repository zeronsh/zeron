--!strict

local Icon = require("@self/icon")
local material = require("@self/material")
local IconButton = require("@self/icon_button").IconButton
local Mark = require("@self/mark")
local control = require("@self/control")
local status = require("@self/status")
local locale = require("@self/locale")
local Text = require("@self/text")
local ListRow = require("@self/list_row").ListRow
local SectionTitle = require("@self/section_title")
local motion = require("@self/motion")
local FadeText = require("@self/fade_text")

export type Child = { id: string, title: string, status: string?, agent: string?, updated: number? }
export type Sub = { ref: string, title: string, status: string?, agent: string?, at: number? }
export type Props = {
	session: () -> string?,
	side: () -> { Child },
	subagents: () -> { Sub },
	on_new: () -> (),
	on_fork: () -> (),
	on_open_side: (child: Child) -> (),
	on_open_subagent: (sub: Sub) -> (),
	w: number?,
}

local FIRST, PAGE = 8, 10
local CARD_RADIUS = "$radius.xl"
local INSET = "$space.1"

local function row_radius(): any
	return control.nested(CARD_RADIUS, 1, INSET)
end

local function mark(kind: () -> string?): Node
	return ui.switch(function(): string
		local k = kind()
		return if k == "working" or k == "running" then "working" elseif k == "done" then "done" else "dot"
	end, {
		working = status.StatusIcon { kind = "working", size = 14 },
		done = status.StatusIcon { kind = "done", size = 14 },
		dot = ui.row { w = control.ICON.sm, h = control.ICON.sm, items = "center", justify = "center", ui.div { w = control.DOT.sm, h = control.DOT.sm, rounded = "$radius.full", bg = "$text.tertiary" } },
	})
end

local function lane(props: {
	label: () -> string,
	name: () -> string,
	kind: () -> string?,
	agent: () -> string?,
	at: () -> number?,
	fallback_icon: Icon.Name,
	on_click: () -> (),
}): Node
	return ListRow {
		label = props.label,
		h = "$zeron.sidebar.row",
		rounded = row_radius(),
		on_click = props.on_click,
		ui.row {
			w_full = true,
			h_full = true,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			mark(props.kind),
			ui.switch(function(): string
				return if props.agent() then "mark" else "icon"
			end, {
				mark = Mark {
					name = function(): any
						return props.agent() or "claude"
					end,
					size = 14,
					bare = true,
				},
				icon = ui.div { color = "$text.tertiary", Icon { name = props.fallback_icon, size = "sm" } },
			}),
			FadeText { props.name, style = "caption", grow = 1, min_w = 0, color = "$text.primary" },
			Text {
				function(): string
					local at = props.at()
					return if at then status.ago(status.since(at)) else ""
				end,
				style = "footnote",
				tone = "tertiary",
				shrink = 0,
				tabular = true,
			},
		},
	}
end

local function action(icon: Icon.Name, words: Message, on_click: () -> ()): Node
	return ListRow {
		label = words,
		h = "$zeron.sidebar.row",
		rounded = row_radius(),
		on_click = on_click,
		ui.row {
			w_full = true,
			h_full = true,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			color = "$text.secondary",
			Icon { name = icon, size = "sm" },
			Text { words, style = "caption", tone = "inherit" },
		},
	}
end

local function heading(words: Message, trail: Node?): Node
	return ui.row {
		w_full = true,
		h = control.ROW,
		px = "$space.2",
		items = "center",
		SectionTitle { words, grow = 1 },
		trail,
	}
end

return ui.component(function(props: Props): Node
	local side_shown = ui.use_state(FIRST)
	local subs_shown = ui.use_state(FIRST)
	local finished_open = ui.use_state(false)
	ui.effect(function()
		props.session()
		side_shown:set(FIRST)
		subs_shown:set(FIRST)
		finished_open:set(false)
	end)

	local side = ui.computed(function(): { Child }
		local all = props.side()
		local out = {}
		for i = 1, math.min(#all, side_shown:get()) do
			table.insert(out, all[i])
		end
		return out
	end)
	local split = ui.computed(function(): { active: { Sub }, finished: { Sub } }
		local running, quiet, finished = {}, {}, {}
		for _, s in props.subagents() do
			if s.status == "running" then
				table.insert(running, s)
			elseif s.status == "done" or s.status == "failed" then
				table.insert(finished, 1, s)
			else
				table.insert(quiet, s)
			end
		end
		for _, s in quiet do
			table.insert(running, s)
		end
		return { active = running, finished = finished }
	end)
	local active = ui.computed(function(): { Sub }
		local all = split:get().active
		local out = {}
		for i = 1, math.min(#all, subs_shown:get()) do
			table.insert(out, all[i])
		end
		return out
	end)
	local finished = ui.computed(function(): { Sub }
		return if finished_open:get() then split:get().finished else {}
	end)

	local function side_row(_c: Child, _i: number, now: State<any>): Node
		return lane {
			label = function(): string
				return locale.s("ds.session_lanes.open_side", { title = now:get().title })
			end,
			name = function(): string
				return now:get().title
			end,
			kind = function(): string?
				return now:get().status
			end,
			agent = function(): string?
				return now:get().agent
			end,
			at = function(): number?
				return now:get().updated
			end,
			fallback_icon = "side-chat",
			on_click = function()
				props.on_open_side(now:peek())
			end,
		}
	end
	local function sub_row(_s: Sub, _i: number, now: State<any>): Node
		return lane {
			label = function(): string
				return locale.s("ds.session_lanes.open_subagent", { title = now:get().title })
			end,
			name = function(): string
				return now:get().title
			end,
			kind = function(): string?
				return now:get().status
			end,
			agent = function(): string?
				return now:get().agent
			end,
			at = function(): number?
				return now:get().at
			end,
			fallback_icon = "side-chat",
			on_click = function()
				props.on_open_subagent(now:peek())
			end,
		}
	end
	local function by_id(c: Child): string
		return c.id
	end
	local function by_ref(s: Sub): string
		return s.ref
	end

	local function show_more(shown: State<number>, total: () -> number): Node
		return ui.show(function(): boolean
			return total() > shown:get()
		end, ui.row {
			w_full = true,
			ui.button {
				label = function(): string
					return locale.s("ds.session_lanes.show_more", { n = math.min(total() - shown:get(), PAGE) })
				end,
				w_full = true,
				h = control.ROW,
				px = "$space.2",
				items = "center",
				rounded = row_radius(),
				bg = "transparent",
				hover = control.wash(),
				on_click = function()
					shown:set(shown:peek() + PAGE)
				end,
				Text {
					function(): string
						return locale.s("ds.session_lanes.show_more", { n = math.min(total() - shown:get(), PAGE) })
					end,
					style = "caption",
					tone = "tertiary",
				},
			},
		})
	end

	return ui.column {
		id = "session-lanes",
		w = props.w or 280,
		p = INSET,
		gap = "$zeron.list.gap",
		rounded = CARD_RADIUS,
		border = control.HAIRLINE,
		border_color = "$zeron.lanes.edge",
		bg = material.pick("$zeron.menu.tint", "$zeron.lanes.card"),
		heading(
			locale.t("ds.session_lanes.side_chats"),
			ui.show(function(): boolean
				return #props.side() > 0
			end, ui.row {
				gap = "$zeron.space.hair",
				IconButton { icon = "plus", label = locale.t("ds.session_lanes.new_side"), tooltip = locale.s("ds.session_lanes.new_side"), size = "sm", tone = "quiet", on_click = props.on_new },
				IconButton { icon = "git-branch", label = locale.t("ds.session_lanes.fork"), tooltip = locale.s("ds.session_lanes.fork"), size = "sm", tone = "quiet", on_click = props.on_fork },
			})
		),
		ui.show(function(): boolean
			return #props.side() == 0
		end, ui.column {
			w_full = true,
			gap = "$zeron.list.gap",
			action("plus", locale.t("ds.session_lanes.new_side"), props.on_new),
			action("git-branch", locale.t("ds.session_lanes.fork"), props.on_fork),
		}),
		ui.column { w_full = true, gap = "$zeron.list.gap", ui.each(side, side_row, { key = by_id, w_full = true }) },
		show_more(side_shown, function(): number
			return #props.side()
		end),
		ui.show(function(): boolean
			local s = split:get()
			return #s.active + #s.finished > 0
		end, ui.column {
			w_full = true,
			gap = "$zeron.list.gap",
			ui.div { w_full = true, h = control.HAIRLINE, my = "$space.1", bg = "$zeron.lanes.rule" },
			heading(locale.t("ds.session_lanes.subagents")),
			ui.column { w_full = true, gap = "$zeron.list.gap", ui.each(active, sub_row, { key = by_ref, w_full = true }) },
			show_more(subs_shown, function(): number
				return #split:get().active
			end),
			ui.show(function(): boolean
				return #split:get().finished > 0
			end, ui.button {
				label = function(): string
					local n = #split:get().finished
					return locale.s(if finished_open:get() then "ds.session_lanes.collapse_finished" else "ds.session_lanes.expand_finished", { n = n })
				end,
				expanded = function(): boolean
					return finished_open:get()
				end,
				w_full = true,
				h = control.ROW,
				px = "$space.2",
				gap = "$space.2",
				items = "center",
				rounded = row_radius(),
				bg = "transparent",
				hover = control.wash(),
				on_click = function()
					finished_open:set(not finished_open:peek())
				end,
				ui.div {
					color = "$text.tertiary",
					rotate = motion.spring(finished_open, motion.sprung({ from = 0, to = 90 }, "control")),
					Icon { name = "alt-arrow-right", size = "sm" },
				},
				Text {
					function(): string
						return locale.s("ds.session_lanes.finished", { n = #split:get().finished })
					end,
					style = "caption",
					tone = "secondary",
				},
			}),
			ui.column { w_full = true, gap = "$zeron.list.gap", ui.each(finished, sub_row, { key = by_ref, w_full = true }) },
		}),
	}
end)
