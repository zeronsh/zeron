local Icon = require("@self/icon")
local IconButtonModule = require("@self/icon_button")
local IconButton = IconButtonModule.IconButton
local Button = require("@self/button")
local FadeText = require("@self/fade_text")
local RollText = require("@self/roll_text")
local glass = require("@self/glass")
local motion = require("@self/motion")
local status = require("@self/status")
local material = require("@self/material")
local control = require("@self/control")
local cargo = require("@self/composer_cargo")
local locale = require("@self/locale")
local Grid = require("@self/grid")
local SelectionMenu = require("@self/selection_menu")

local M = {}

export type Queued = {
	id: string,
	text: string,
	cargo: { cargo.Item }?,
	editing: boolean?,
	locked: string?,
	waiting: string?,
	age: string?,
	removable: boolean?,
	reconfigures: boolean?,
}
export type Held = { text: string, action: string? }
export type TodoState = "done" | "doing" | "pending"
export type Todo = { id: string, text: string, state: TodoState }
export type TaskKind = "terminal" | "agent" | "process"
export type Task = {
	id: string,
	kind: TaskKind,
	name: string,
	detail: string?,
	since: number?,
	ended: string?,
	failed: boolean?,
	state: ("waiting" | "input" | "approval")?,
	stops: boolean?,
	ask: Ask?,
}
export type Answer = { id: string, label: string, primary: boolean? }
export type Ask = { id: string?, words: string?, code: string?, options: boolean?, answers: { Answer } }
export type Tray = "alerts" | "todos" | "agents" | "tasks" | "queue"
export type AlertTone = "info" | "warning" | "danger"
export type GridColumn = Grid.Column
export type Alert = {
	id: string,
	tone: AlertTone,
	title: string,
	detail: string?,
	action: string?,
	spinner: boolean?,
	dismissable: boolean?,
	body: string?,
	more: { Alert }?,
	grid: { name: number, columns: { GridColumn } }?,
	note: string?,
	disabled: boolean?,
	current: boolean?,
	cells: { string }?,
	trail: string?,
	quiet: boolean?,
}
export type Props = {
	queue: State<{ Queued }>?,
	can_steer: (boolean | () -> boolean)?,
	turn_running: (() -> boolean)?,
	on_queue_send: ((id: string) -> ())?,
	on_queue_edit: ((id: string) -> ())?,
	on_queue_remove: ((id: string) -> ())?,
	on_queue_reorder: ((from: number, to: number) -> ())?,
	on_queue_save: ((id: string) -> ())?,
	on_queue_cancel: ((id: string) -> ())?,
	-- The queue held (nothing in it goes until something changes): one line
	-- atop its rows, its words and its action's label, there with no rows
	-- too; the tab says Held. `on_held_action`: its button.
	held: State<Held?>?,
	on_held_action: (() -> ())?,
	todos: State<{ Todo }>?,
	live: (() -> boolean)?,
	on_dismiss_todos: (() -> ())?,
	tasks: State<{ Task }>?,
	on_stop_task: ((id: string) -> ())?,
	on_stop_all: (() -> ())?,
	on_open_task: ((id: string) -> ())?,
	on_answer_task: ((task: string, answer: string) -> ())?,
	open: State<Tray?>?,
	narrow: (() -> boolean)?,
	alerts: State<{ Alert }>?,
	on_alert_action: ((id: string) -> ())?,
	on_dismiss_alert: ((id: string) -> ())?,
	aside: (() -> number?)?,
	on_pill_width: ((w: number?) -> ())?,
}

local function n(token: string, fallback: number): number
	local v = ui.theme.get(token)
	return if type(v) == "number" then v else fallback
end

local FOLD_MS = 240
local FOLD: TweenOptions = { duration = FOLD_MS, ease = "out(3)" }
local PLAN_FOLD_PAST, PLAN_FOLD_TO = 6, 3

local function step_ring(size: number, doing: boolean): Node
	return ui.canvas {
		w = size,
		h = size,
		shrink = 0,
		draw = function(c, w, h)
			local r = w / 2 - 1
			if doing then
				c:stroke(ui.path():arc(w / 2, h / 2, r, 0, 360), "$accent", 1.5)
				c:fill(ui.path():arc(w / 2, h / 2, r * 0.4, 0, 360), "$accent")
			else
				c:stroke(ui.path():arc(w / 2, h / 2, r, 0, 360), "$border.strong", 1.5)
			end
		end,
	}
end

local SEEN = ui.state("composer_tray_heights", {} :: { [string]: number })

local FADE_DEPTH = 16

local function edge_fades(offset: State<number>, over: () -> number, depth: number): () -> { number }
	return function(): { number }
		local o = offset:get()
		return { math.min(o, depth), math.min(math.max(0, over() - o), depth) }
	end
end

local function folding(open: () -> boolean, cap: number, body: Node, key: string): Node
	local inner = ui.ref()
	local offset = ui.use_state(0)
	local function want(): number
		local h = inner.height or 0
		if h <= 0 then
			h = SEEN:get()[key] or 0
		end
		return math.min(h, cap)
	end
	local laid = ui.use_state(open())
	local leaving: (() -> ())? = nil
	ui.effect(function()
		if open() then
			if leaving then
				leaving()
				leaving = nil
			end
			laid:set(true)
		elseif laid:peek() then
			leaving = ui.after(FOLD_MS + 40, function()
				leaving = nil
				laid:set(false)
			end)
		end
	end)
	return ui.column {
		w_full = true,
		shrink = 0,
		overflow = "hidden",
		h = ui.tween(ui.computed(function(): number
			return if open() then want() else 1
		end), FOLD),
		opacity = ui.tween(ui.computed(function(): number
			return if open() then 1 else 0
		end), { duration = 180 }),
		ui.scroll {
			w_full = true,
			grow = 1,
			min_h = 1,
			hidden = function()
				return not laid:get()
			end,
			overscroll = "contain",
			offset = offset,
			fade = edge_fades(offset, function(): number
				return math.max(0, (inner.height or 0) - want())
			end, FADE_DEPTH),
			ui.column {
				ref = inner,
				w_full = true,
				shrink = 0,
				on_resize = function(size: { w: number, h: number })
					if math.abs((SEEN:peek()[key] or 0) - size.h) >= 1 then
						SEEN:set_key(key, size.h)
					end
				end,
				body,
			},
		},
	}
end

type Tab = {
	id: Tray,
	glyph: Node,
	title: string | () -> string,
	count: () -> string,
	summary: () -> string,
	trail: { Node }?,
	body: Node,
	present: () -> boolean,
	pill_glyph: Node,
	tone: (() -> AlertTone)?,
}

local tab_ink = ui.variants {
	base = { bg = "#00000000" },
	variants = {
		look = {
			thumb = { color = "$text.primary", hover = { bg = "#00000000" }, active = { bg = "#00000000" } },
			title = { color = "$text.primary", hover = { bg = "$hover" }, active = { bg = "$pressed" } },
			quiet = { color = "$text.secondary", hover = { bg = "$hover", color = "$text.primary" }, active = { bg = "$pressed", color = "$text.primary" } },
		},
	},
	defaults = { look = "quiet" },
}
local THUMB_SPRING: SpringOptions = { stiffness = 380, damping = 30 }
local PILL_H, PILL_PAD = 30, 3
local PILL_PAIR_GAP = 8
M.PILL_PAIR_GAP = PILL_PAIR_GAP
M.PILL_H, M.PILL_GAP = PILL_H, 6

local function deck(tabs: { Tab }, open: State<Tray?>, geometry: { [string]: number }, narrow: () -> boolean, aside: (() -> number?)?, on_pill_width: ((w: number?) -> ())?): (Node, Node)
	local inset, tab_h, gap = geometry.inset, geometry.tab, geometry.tab_gap
	local function present(): { Tab }
		local out: { Tab } = {}
		for _, t in tabs do
			if t.present() then
				table.insert(out, t)
			end
		end
		return out
	end
	local function any(): boolean
		return #present() > 0
	end
	local function many(): boolean
		return #present() > 1
	end
	local last = ui.use_state(nil :: Tray?)
	ui.effect(function()
		local o = open:get()
		if o then
			last:set(o)
		end
	end)
	local function current(): Tray?
		local list = present()
		local want = open:get() or last:get()
		for _, t in list do
			if t.id == want then
				return t.id
			end
		end
		return if list[1] then list[1].id else nil
	end
	local function is_open(): boolean
		return open:get() ~= nil and any()
	end
	local laid = ui.use_state(is_open())
	local leaving: (() -> ())? = nil
	ui.effect(function()
		if is_open() then
			if leaving then
				leaving()
				leaving = nil
			end
			laid:set(true)
		elseif laid:peek() then
			leaving = ui.after(FOLD_MS + 40, function()
				leaving = nil
				laid:set(false)
			end)
		end
	end)

	local refs: { [Tray]: any } = {}
	local tab_nodes: { Node } = {}
	for _, t in tabs do
		local id = t.id
		local ref = ui.ref()
		refs[id] = ref
		local function chosen(): boolean
			return open:get() == id and many()
		end
		local function title_key(): string
			local k = t.title
			return if type(k) == "function" then k() else k
		end
		table.insert(
			tab_nodes,
			ui.show(
				t.present,
				ui.button {
					ref = ref,
					h = tab_h,
					shrink = 0,
					pl = "$space.2",
					pr = ui.raw(10, "a step past the count, so it sits off the capsule's curve"),
					gap = "$zeron.space.tight",
					items = "center",
					rounded = ui.raw(tab_h / 2, "a capsule: the frame's corner less its edge and the header's inset"),
					cursor = "pointer",
					role = "tab",
					selected = chosen,
					expanded = function(): boolean
						return open:get() == id
					end,
					label = function()
						return locale.s(if open:get() == id then "ds.composer_dock.fold" else "ds.composer_dock.open", { title = locale.s(title_key()) })
					end,
					focus = control.ring,
					variants = tab_ink {
						look = function(): string
							return if chosen() then "thumb" elseif not many() then "title" else "quiet"
						end,
					},
					on_click = function()
						open:set(if open:peek() == id then nil else id)
					end,
					ui.div {
						w = 18,
						h = 18,
						shrink = 0,
						items = "center",
						justify = "center",
						color = function(): string
							return if open:get() == id or not many() then "$text.secondary" else "$text.tertiary"
						end,
						t.glyph,
					},
					ui.show(function(): boolean
						return not (narrow() and many())
					end, ui.text {
						function(): string
							return locale.s(title_key())
						end,
						shrink = 0,
						text_size = "$font.size.md",
						weight = "$font.weight.medium",
					}),
					RollText {
						t.count,
						shrink = 0,
						tabular = true,
						text_size = "$font.size.md",
						color = if t.tone
							then function(): string
								return `$zeron.tone.{(t.tone :: () -> AlertTone)()}.ink`
							end
							else "$text.tertiary",
					},
				}
			)
		)
	end
	local function thumb_box(): (number, number)
		local cur = open:get()
		local x = 0
		for _, t in present() do
			local w = refs[t.id].width or 0
			if t.id == cur then
				return x, w
			end
			x += w + gap
		end
		return 0, 0
	end
	local thumb = ui.div {
		absolute = true,
		left = 0,
		top = 0,
		h = tab_h,
		rounded = ui.raw(tab_h / 2, "the tab's capsule"),
		bg = "$zeron.composer.deck.thumb",
		pointer_events = "none",
		opacity = ui.tween(ui.computed(function(): number
			return if is_open() and many() then 1 else 0
		end), { duration = 160 }),
		x = motion.spring(ui.computed(function(): number
			local x = thumb_box()
			return x
		end), THUMB_SPRING),
		w = motion.spring(ui.computed(function(): number
			local _, w = thumb_box()
			return w
		end), THUMB_SPRING),
	}
	local strip: { [any]: any } = {
		relative = true,
		h = tab_h,
		shrink = 1,
		min_w = 0,
		gap = "$zeron.space.hair",
		items = "center",
		role = "tablist",
		thumb,
	}
	for _, node in tab_nodes do
		table.insert(strip, node)
	end

	local spacer = ui.div {
		grow = 1,
		h_full = true,
		cursor = "pointer",
		on_click = function()
			open:set(nil)
		end,
	}
	local trail: { Child } = {}
	for _, t in tabs do
		if t.trail and #t.trail > 0 then
			local id = t.id
			table.insert(trail, ui.show(function(): boolean
				return current() == id
			end, ui.row { shrink = 0, items = "center", gap = "$space.1", table.unpack(t.trail) }))
		end
	end
	local chevron = ui.div {
		w = 28,
		h = 28,
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = ui.raw(14, "round, as the pill's controls"),
		color = "$text.tertiary",
		cursor = "pointer",
		role = "button",
		focusable = true,
		label = locale.t("ds.composer_dock.fold_all"),
		hover = { bg = "$hover", color = "$text.secondary" },
		active = { bg = "$pressed", color = "$text.secondary" },
		focus = control.ring,
		on_click = function()
			open:set(nil)
		end,
		Icon { name = "alt-arrow-down", size = 14 },
	}
	local head_row: { [any]: any } = {
		h = tab_h,
		shrink = 0,
		gap = "$space.2",
		items = "center",
		ui.row(strip),
		spacer,
	}
	for _, c in trail do
		table.insert(head_row, c)
	end
	table.insert(head_row, chevron)

	local bodies: { [string]: Node } = {}
	for _, t in tabs do
		bodies[t.id] = ui.column {
			w_full = true,
			px = ui.raw(inset, "the header's inset: rows' glyphs under the tabs'"),
			pb = ui.raw(inset - 4, "the header's inset, less the rows' own"),
			t.body,
		}
	end
	bodies.none = ui.div {}
	local body = folding(is_open, geometry.body, ui.switch(function(): string
		return current() or "none"
	end, bodies), "deck")

	local top = ui.column {
		w_full = true,
		shrink = 0,
		hidden = function(): boolean
			return not laid:get()
		end,
		overflow = "hidden",
		ui.column {
			w_full = true,
			shrink = 0,
			overflow = "hidden",
			h = ui.tween(ui.computed(function(): number
				return if is_open() then tab_h + inset * 2 else 0
			end), FOLD),
			opacity = ui.tween(ui.computed(function(): number
				return if is_open() then 1 else 0
			end), { duration = 180 }),
			ui.column {
				w_full = true,
				p = ui.raw(inset, "the header's inset: its capsules concentric with the frame"),
				ui.row(head_row),
			},
		},
		body,
		ui.div {
			h = 1,
			w_full = true,
			shrink = 0,
			bg = "$border.subtle",
			aria_hidden = true,
			opacity = ui.tween(ui.computed(function(): number
				return if is_open() then 1 else 0
			end), { duration = 180 }),
		},
	}

	local pill_w = ui.use_state(0)
	local function pill(): Node
		local p = glass.style({
			h = PILL_H,
			p = ui.raw(PILL_PAD - 1, "the capsules' inset in the pill, less its border"),
			gap = "$zeron.space.hair",
			items = "center",
			shrink = 0,
			rounded = ui.raw(PILL_H / 2, "a capsule, as the Scroll to end pill"),
			role = "toolbar",
			label = locale.t("ds.composer_dock.waiting"),
		}, "menu")
		p.shadow = "$shadow.md"
		local inner = PILL_H - PILL_PAD * 2
		for _, t in tabs do
			local id = t.id
			local function title_key(): string
				local k = t.title
				return if type(k) == "function" then k() else k
			end
			local tone = t.tone
			table.insert(p, ui.show(t.present, ui.button {
				relative = true,
				h = inner,
				pl = "$space.2",
				pr = "$space.2",
				gap = "$zeron.space.tight",
				items = "center",
				shrink = 0,
				rounded = ui.raw(inner / 2, "concentric with the pill: its corner less the inset"),
				bg = "#00000000",
				color = "$text.secondary",
				cursor = "pointer",
				hover = { bg = "$hover", color = "$text.primary" },
				active = { bg = "$pressed", color = "$text.primary" },
				focus = control.ring,
				label = function()
					return locale.s("ds.composer_dock.open", { title = locale.s(title_key()) })
				end,
				on_click = function()
					open:set(id)
				end,
				if tone
					then ui.div {
						absolute = true,
						left = 0,
						right = 0,
						top = 0,
						bottom = 0,
						rounded = ui.raw(inner / 2, "the capsule's"),
						pointer_events = "none",
						bg = function(): string
							return `$zeron.tone.{tone()}.wash`
						end,
					}
					else nil,
				ui.div { w = 16, h = 16, shrink = 0, items = "center", justify = "center", t.pill_glyph },
				ui.show(function(): boolean
					return not many()
				end, ui.text {
					function(): string
						return locale.s(title_key())
					end,
					shrink = 0,
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
					color = "$text.primary",
				}),
				RollText {
					t.count,
					shrink = 0,
					tabular = true,
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
					color = if tone
						then function(): string
							return `$zeron.tone.{tone()}.ink`
						end
						else nil,
				},
			}))
		end
		table.insert(p, ui.button {
			w = inner,
			h = inner,
			shrink = 0,
			items = "center",
			justify = "center",
			rounded = ui.raw(inner / 2, "round, as the capsules beside it"),
			bg = "#00000000",
			color = "$text.tertiary",
			cursor = "pointer",
			hover = { bg = "$hover", color = "$text.primary" },
			active = { bg = "$pressed", color = "$text.primary" },
			focus = control.ring,
			label = locale.t("ds.composer_dock.open_all"),
			on_click = function()
				open:set(current())
			end,
			Icon { name = "alt-arrow-up", size = 14 },
		})
		p.on_resize = function(size: { w: number, h: number })
			if math.abs(pill_w:peek() - size.w) >= 1 then
				pill_w:set(size.w)
			end
		end
		return ui.row(p)
	end
	local floating = ui.div {
		shrink = 0,
		x = motion.spring(ui.computed(function(): number
			local other = if aside then aside() else nil
			if not other or other <= 0 then
				return 0
			end
			return (other + PILL_PAIR_GAP) / 2
		end), THUMB_SPRING),
		ui.presence(function(): string?
			return if any() and not is_open() then "pill" else nil
		end, pill, {
			enter = { opacity = { 0, 1 }, y = { 8, 0 }, duration = 180, ease = "outQuad" },
			exit = { opacity = 0, y = 8, duration = 120 },
		}),
	}
	if on_pill_width then
		local report = on_pill_width
		ui.effect(function()
			local w = pill_w:get()
			report(if any() and not is_open() and w > 0 then w else nil)
		end)
		ui.on_cleanup(function()
			report(nil)
		end)
	end
	return top, floating
end

local function thumbs(items: { cargo.Item }, narrow: () -> boolean): Node?
	if #items == 0 then
		return nil
	end
	local shown: { Node } = {}
	local most = if narrow() then 1 else 2
	for i, it in items do
		if i > most then
			break
		end
		table.insert(
			shown,
			ui.overlay {
				w = 40,
				h = 28,
				shrink = 0,
				rounded = "$zeron.composer.tray.thumb_radius",
				overflow = "hidden",
				border = 1,
				border_color = "$zeron.composer.chip.edge",
				border_over = true,
				bg = "$hover",
				items = "center",
				justify = "center",
				label = it.name,
				tooltip = it.name,
				if it.kind == "image" and it.src
					then ui.image {
						src = it.src,
						fit = "cover",
						w_full = true,
						h_full = true,
						fallback = ui.div { color = "$text.secondary", Icon { name = "paperclip", size = 14 } },
					}
					else ui.div { color = "$text.secondary", Icon { name = if it.kind == "annotation" then "cursor" else "paperclip", size = 14 } },
			}
		)
	end
	local rest = #items - most
	if rest > 0 then
		local names: { string } = {}
		for i = most + 1, #items do
			table.insert(names, items[i].name)
		end
		table.insert(shown, ui.text {
			`+{rest}`,
			shrink = 0,
			tabular = true,
			text_size = "$font.size.xs",
			weight = "$font.weight.medium",
			color = "$text.tertiary",
			tooltip = locale.s("ds.composer_dock.rest", { n = rest, names = table.concat(names, " · ") }),
		})
	end
	return ui.row { gap = "$space.1", items = "center", shrink = 0, table.unpack(shown) }
end

local function queue_row(q: Queued, i: () -> number, last: () -> boolean, row: State<Queued>, props: Props, narrow: () -> boolean, height: number): Node
	local hovered = ui.use_state(false)
	local function now(): Queued
		return row:get()
	end
	local function steer(): boolean
		local s = props.can_steer
		return if type(s) == "function" then s() else s == true
	end
	local function action(): string
		if now().cargo and #(now().cargo :: { cargo.Item }) > 0 then
			return "send_now"
		end
		if now().reconfigures then
			return if props.turn_running and props.turn_running() then "send_now" else "send_next"
		end
		if steer() then
			return "steer"
		end
		return if props.turn_running and props.turn_running() then "send_now" else "send_next"
	end
	local function words(): string
		return locale.s(`ds.composer_dock.{action()}`)
	end
	local function hint(): string
		local what = locale.s(`ds.composer_dock.{action()}_hint`)
		return if last() then locale.s("ds.composer_dock.hint_last", { what = what, key = ui.shortcut_text("cmd+enter") }) else what
	end
	local function locked(): boolean
		return now().locked ~= nil
	end
	local function editing(): boolean
		return now().editing == true
	end
	local function waits(): boolean
		return now().waiting ~= nil
	end
	local function send()
		if props.on_queue_send then
			props.on_queue_send(q.id)
		end
	end
	local function quiet_when(): number
		return if hovered:get() then 1 else 0
	end
	local editing_side = ui.row {
		gap = "$zeron.space.hair",
		shrink = 0,
		items = "center",
		IconButton {
			icon = "check",
			label = locale.t("ds.composer_dock.save_to_queue"),
			tooltip = locale.s("ds.composer_dock.save_to_queue"),
			size = "sm",
			on_click = function()
				if props.on_queue_save then
					props.on_queue_save(q.id)
				end
			end,
		},
		IconButton {
			icon = "close",
			label = locale.t("ds.composer_dock.cancel"),
			tooltip = locale.s("ds.composer_dock.cancel"),
			size = "sm",
			tone = "quiet",
			on_click = function()
				if props.on_queue_cancel then
					props.on_queue_cancel(q.id)
				end
			end,
		},
	}
	local function side(): Node
		local compact: IconButtonModule.Props = {
			icon = function(): Icon.Name
				return if action() == "steer" then "arrow-right" else "arrow-up"
			end,
			label = function(): string
				return now().waiting or words()
			end,
			tooltip = hint(),
			size = "sm",
			disabled = function(): boolean
				return locked() or waits()
			end,
			on_click = send,
		}
		local primary: Node = ui.show(narrow, IconButton(compact), Button {
			size = "sm",
			tone = "secondary",
			h = 24,
			label = function(): string
				return now().waiting or words()
			end,
			tooltip = hint(),
			disabled = function(): boolean
				return locked() or waits()
			end,
			on_click = send,
			ui.text {
				function(): string
					return now().waiting or words()
				end,
				text_size = "$font.size.xs",
			},
		})
		return ui.row {
			gap = "$zeron.space.hair",
			shrink = 0,
			items = "center",
			ui.row {
				gap = "$zeron.space.hair",
				items = "center",
				opacity = ui.tween(ui.computed(quiet_when), { duration = 120 }),
				IconButton {
					icon = "pen",
					label = locale.t("ds.composer_dock.edit"),
					tooltip = locale.s("ds.composer_dock.edit"),
					size = "sm",
					tone = "quiet",
					disabled = function(): boolean
						return locked() or waits()
					end,
					on_click = function()
						if props.on_queue_edit then
							props.on_queue_edit(q.id)
						end
					end,
				},
				ui.show(function(): boolean
					return now().removable ~= false
				end, IconButton {
					icon = "trash-bin-minimalistic",
					label = locale.t("ds.composer_dock.remove"),
					tooltip = locale.s("ds.composer_dock.remove"),
					size = "sm",
					tone = "quiet",
					disabled = locked,
					on_click = function()
						if props.on_queue_remove then
							props.on_queue_remove(q.id)
						end
					end,
				}),
			},
			primary,
		}
	end
	return ui.row {
		h = height,
		pl = "$space.1",
		pr = "$space.1",
		gap = "$space.2",
		items = "center",
		rounded = "$zeron.composer.tray.row_radius",
		role = "listitem",
		label = function()
			return `{i()}. {now().text}`
		end,
		opacity = function(): number
			return if locked() then 0.55 else 1
		end,
		bg = function()
			return if editing() then "$zeron.selected.flat.bg" else "#00000000"
		end,
		hover = { bg = "$hover" },
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		ui.div {
			w = 14,
			h = 22,
			shrink = 0,
			items = "center",
			justify = "center",
			color = "$text.tertiary",
			cursor = "grab",
			Icon { name = "drag-handle", size = 14 },
		},
		ui.text {
			function()
				return tostring(i())
			end,
			w = 12,
			shrink = 0,
			tabular = true,
			align = "right",
			text_size = "$font.size.xs",
			color = "$text.tertiary",
		},
		ui.show(function()
			return not narrow() or (q.cargo ~= nil and #(q.cargo :: { cargo.Item }) > 0)
		end, thumbs(q.cargo or {}, narrow) or ui.div {}),
		FadeText {
			function()
				if editing() then
					return locale.s("ds.composer_dock.editing")
				end
				local l = now().locked
				return if l then l else (string.gsub(now().text, "%s+", " "))
			end,
			grow = 1,
			text_size = "$font.size.md",
			color = function()
				return if editing() or locked() then "$text.tertiary" else "$text.primary"
			end,
		},
		ui.show(function(): boolean
			return now().age ~= nil
		end, ui.text {
			function(): string
				return now().age or ""
			end,
			shrink = 0,
			text_size = "$font.size.xs",
			color = "$text.tertiary",
		}),
		ui.show(editing, editing_side, side()),
	}
end

local function todo_row(t: Todo, row: State<Todo>, live: () -> boolean): Node
	local function state(): TodoState
		return row:get().state
	end
	local glyph = ui.div {
		w = 14,
		h = 14,
		shrink = 0,
		items = "center",
		justify = "center",
		ui.show(function()
			return state() == "done"
		end, ui.div { color = "$success", Icon { name = "check-circle", size = 14 } }),
		ui.show(function()
			return state() == "doing" and live()
		end, status.StatusIcon { kind = "working", size = 14 }),
		ui.show(function()
			return state() == "doing" and not live()
		end, step_ring(12, true)),
		ui.show(function()
			return state() == "pending"
		end, step_ring(10, false)),
	}
	return ui.row {
		min_h = 26,
		px = "$space.2",
		py = "$space.1",
		gap = "$space.2",
		items = "start",
		role = "listitem",
		ui.div { h = 18, shrink = 0, items = "center", glyph },
		ui.text {
			t.text,
			literal = true,
			wrap = true,
			grow = 1,
			min_w = 0,
			text_size = "$font.size.md",
			line_height = "$font.line.md",
			weight = function()
				return if state() == "doing" then "$font.weight.medium" else "$font.weight.regular"
			end,
			color = function()
				local s = state()
				return if s == "done" then "$text.tertiary" elseif s == "doing" then "$text.primary" else "$text.secondary"
			end,
		},
	}
end

local function fold_row(count: () -> number, later: boolean, on_click: () -> ()): Node
	return ui.row {
		h = 24,
		px = "$space.2",
		gap = "$space.2",
		items = "center",
		cursor = "pointer",
		rounded = "$zeron.composer.tray.row_radius",
		hover = { bg = "$hover" },
		role = "button",
		label = function()
			return locale.s("ds.composer_dock.show_steps", { n = count(), later = tostring(later) })
		end,
		on_click = on_click,
		ui.div { w = 14, shrink = 0, items = "center", justify = "center", color = "$text.tertiary", Icon { name = if later then "alt-arrow-down" else "alt-arrow-up", size = 12 } },
		ui.text {
			function()
				return locale.s("ds.composer_dock.steps", { n = count(), later = tostring(later) })
			end,
			text_size = "$font.size.xs",
			color = "$text.tertiary",
		},
	}
end

local function one_line(text: string): string
	return (string.gsub(string.gsub(text, "%s*[\r\n]+%s*", " "), "^%s+", ""))
end

local ASK_HOLD = 4000
local function ask_card(t: Task, asked: () -> Ask?, props: Props): Node
	local held = ui.use_state(nil :: string?)
	local letting_go: (() -> ())? = nil
	ui.on_cleanup(function()
		if letting_go then
			letting_go()
		end
	end)
	local function pick(id: string)
		if not props.on_answer_task or held:peek() then
			return
		end
		if id ~= "open" then
			held:set(id)
			letting_go = ui.after(ASK_HOLD, function()
				letting_go = nil
				held:set(nil)
			end)
		end
		props.on_answer_task(t.id, id)
	end
	local function ask(): Ask
		return asked() or { answers = {} }
	end
	local first = ask()
	local answers = ui.computed(function(): { Answer }
		return ask().answers
	end)
	local function answer(x: Answer, choice: boolean): Node
		return Button {
			x.label,
			size = "sm",
			shape = "pill",
			tone = if x.primary then "primary" elseif choice and x.id ~= "open" then "secondary" else "ghost",
			h = 24,
			px = "$zeron.space.snug",
			max_w = "100%",
			text_size = "$font.size.xs",
			disabled = function(): boolean
				return held:get() ~= nil
			end,
			busy = function(): boolean
				return held:get() == x.id
			end,
			on_click = function()
				pick(x.id)
			end,
		}
	end
	return ui.column {
		hook = false,
		w_full = true,
		pl = ui.raw(34, "under the row's words: its inset, the glyph and the gap"),
		pr = "$space.2",
		pb = "$space.2",
		gap = "$space.2",
		if first.code
			then ui.column {
				w_full = true,
				px = "$zeron.space.snug",
				py = "$zeron.space.tight",
				rounded = "$zeron.composer.tray.row_radius",
				bg = "$zeron.code.wash",
				border = 1,
				border_color = "$zeron.prose.code.edge",
				SelectionMenu {
					w_full = true,
					ui.text {
						function(): string
							return ask().code or ""
						end,
						literal = true,
						wrap = true,
						font = "$font.mono",
						text_size = "$font.size.sm",
						line_height = "$font.line.sm",
						color = "$text.primary",
					},
				},
			}
			else nil,
		if first.words
			then ui.text {
				function(): string
					return ask().words or ""
				end,
				literal = true,
				wrap = true,
				text_size = "$font.size.sm",
				line_height = "$font.line.sm",
				color = if first.code then "$text.tertiary" else "$text.primary",
			}
			else nil,
		ui.row {
			w_full = true,
			gap = "$space.1",
			wrap = first.options == true,
			items = "center",
			justify = if first.options then nil else "end",
			ui.each(answers, function(x: Answer): Node
				return answer(x, first.options == true)
			end, {
				key = function(x: Answer): string
					return x.id
				end,
				row = true,
				gap = "$space.1",
				wrap = first.options == true,
			}),
		},
	}
end

local function task_row(t: Task, row: State<Task>, now: State<number>, props: Props, height: number): Node
	local function ended(): boolean
		return row:get().ended ~= nil
	end
	local agent = t.kind == "agent"
	local glyph: Icon.Name = if t.kind == "terminal" then "terminal" elseif agent then "side-chat" else "action-play"
	local opens = agent and props.on_open_task ~= nil
	local function open()
		if props.on_open_task then
			props.on_open_task(t.id)
		end
	end
	local p: { [any]: any } = {
		h = height,
		pl = "$space.2",
		pr = "$space.1",
		gap = "$space.2",
		items = "center",
		rounded = "$zeron.composer.tray.row_radius",
		role = if opens then "button" else "listitem",
		hover = { bg = "$hover" },
	}
	if opens then
		p.label = locale.t("ds.composer_dock.open_agent", { name = t.name })
		p.cursor = "pointer"
		p.focus = control.ring
		p.active = { bg = "$pressed" }
		p.on_click = open
	end
	local parts: { Child } = {
		ui.div {
			w = 18,
			h = 18,
			shrink = 0,
			items = "center",
			justify = "center",
			color = function()
				return if ended() then "$text.tertiary" else "$text.secondary"
			end,
			if agent
				then ui.switch(function(): string
					local r = row:get()
					return if not r.ended then r.state or "working" elseif r.failed then "failed" else "done"
				end, {
					working = status.StatusIcon { kind = "working", size = 14 },
					waiting = status.StatusIcon { kind = "waiting", size = 14 },
					input = status.StatusIcon { kind = "input", size = 14 },
					approval = status.StatusIcon { kind = "approval", size = 14 },
					done = status.StatusIcon { kind = "done", size = 14 },
					failed = status.StatusIcon { kind = "failed", size = 14 },
				})
				else Icon { name = glyph, size = 14 },
		},
		FadeText {
			t.name,
			literal = true,
			shrink = 1,
			min_w = 48,
			font = if agent then nil else "$font.mono",
			text_size = if agent then "$font.size.md" else "$font.size.sm",
			color = function()
				return if ended() then "$text.tertiary" else "$text.primary"
			end,
		},
		if t.detail
			then FadeText { one_line(t.detail), literal = true, grow = 1, basis = 0, text_size = "$font.size.sm", color = "$text.tertiary" }
			else ui.div { grow = 1 },
		ui.text {
			function(): string
				local e = row:get().ended
				if e then
					return e
				end
				local since = row:get().since
				return if since then status.elapsed(now:get() - since) else ""
			end,
			shrink = 0,
			tabular = true,
			text_size = "$font.size.xs",
			color = "$text.tertiary",
		},
	}
	if not agent or t.stops then
		table.insert(
			parts,
			ui.show(
				function()
					local r = row:get()
					return r.ended == nil and (not agent or r.stops == true)
				end,
				IconButton {
					icon = "stop",
					label = locale.t("ds.composer_dock.stop_named", { name = t.name }),
					tooltip = locale.s("ds.composer_dock.stop"),
					size = "sm",
					tone = "quiet",
					on_click = function()
						if props.on_stop_task then
							props.on_stop_task(t.id)
						end
					end,
				},
				if agent then ui.div { w = 6, shrink = 0 } else nil
			)
		)
	else
		table.insert(parts, ui.div { w = 6, shrink = 0 })
	end
	for _, c in parts do
		table.insert(p, c)
	end
	if not agent then
		return ui.row(p)
	end
	local function asked(): Ask?
		local r = row:get()
		return if r.ended then nil else r.ask
	end
	local shown_ask = ui.computed(function(): string?
		local a = asked()
		return if a then a.id or "" else nil
	end)
	return ui.column {
		w_full = true,
		ui.row(p),
		ui.presence(function(): string?
			return shown_ask:get()
		end, function(): Node
			return ask_card(t, asked, props)
		end, {
			w_full = true,
			enter = motion.transition { opacity = { 0, 1 }, y = { -4, 0 }, duration = 200, ease = "outCubic" },
		}),
	}
end

local function loud_in(list: { Alert }): boolean
	for _, x in list do
		if not x.quiet then
			return true
		end
	end
	return false
end

local function alert_row(a: Alert, row: State<Alert>, props: Props, height: number, width: State<number>, grid: { name: number, columns: { GridColumn } }?): Node
	local choice = grid ~= nil
	local function ink(): string
		return `$zeron.tone.{row:get().tone}.ink`
	end
	local function off(): boolean
		return row:get().disabled == true
	end
	local function has_glyph(): boolean
		if props.alerts ~= nil and #props.alerts:get() == 1 then
			return not choice and row:get().spinner == true
		end
		return true
	end
	local parts: { [any]: any } = {
		label = if choice then function(): string
			return row:get().title
		end else nil,
		disabled = if choice then off else nil,
		opacity = if choice then function(): any
			return if off() and row:get().current ~= true then "$zeron.disabled" else 1
		end else nil,
		min_h = height,
		pl = "$space.2",
		pr = "$space.1",
		gap = "$space.2",
		items = "center",
		rounded = "$zeron.composer.tray.row_radius",
		role = "listitem",
		hover = { bg = "$hover" },
		ui.div {
			w = 18,
			h = 18,
			shrink = 0,
			items = "center",
			justify = "center",
			color = ink,
			hidden = function(): boolean
				return not has_glyph()
			end,
			if choice then nil else ui.show(function(): boolean
				return row:get().spinner == true
			end, status.StatusIcon { kind = "working", size = 14 }, Icon {
				name = function(): Icon.Name
					return if row:get().tone == "info" then "info-circle" else "danger-triangle"
				end,
				size = 14,
			}),
		},
	}
	local function title(): string
		return row:get().title
	end
	if grid then
		table.insert(parts, Grid.name(grid, title))
		for _, cell in Grid.cells(grid, width, function(): { string }?
			return row:get().cells
		end) do
			table.insert(parts, cell)
		end
		table.insert(parts, Grid.gap())
		table.insert(parts, Grid.trail(function(): string?
			return row:get().trail
		end, function(): boolean
			return row:get().current == true
		end))
	else
		table.insert(parts, FadeText {
			title,
			literal = true,
			shrink = 1,
			min_w = 48,
			text_size = "$font.size.md",
			color = "$text.primary",
		})
		table.insert(parts, FadeText {
			function(): string
				return row:get().detail or ""
			end,
			literal = true,
			grow = 1,
			basis = 0,
			text_size = "$font.size.sm",
			color = "$text.tertiary",
		})
	end
	if props.on_alert_action then
		table.insert(parts, ui.show(function(): boolean
			return row:get().action ~= nil
		end, Button {
			ui.text {
				function(): string
					return row:get().action or ""
				end,
			},
			size = "sm",
			tone = "ghost",
			h = 24,
			px = "$space.2",
			text_size = "$font.size.xs",
			color = ink,
			on_click = function()
				(props.on_alert_action :: (string) -> ())(a.id)
			end,
		}))
	end
	if props.on_dismiss_alert and not choice then
		table.insert(parts, ui.show(function(): boolean
			return row:get().dismissable ~= false
		end, IconButton {
			icon = "close",
			label = function(): string
				return locale.s("ds.composer_dock.dismiss_alert", { title = row:get().title })
			end,
			tooltip = locale.s("ds.composer_dock.dismiss"),
			size = "sm",
			tone = "quiet",
			on_click = function()
				(props.on_dismiss_alert :: (string) -> ())(a.id)
			end,
		}, ui.div { w = 6, shrink = 0 }))
	else
		table.insert(parts, ui.div { w = 6, shrink = 0 })
	end
	if choice then
		return ui.row(parts)
	end
	local function words(text: () -> string?): Node
		return ui.show(function(): boolean
			return text() ~= nil
		end, ui.text {
			function(): string
				return text() or ""
			end,
			literal = true,
			wrap = true,
			pl = function(): any
				return if has_glyph() then ui.raw(34, "under the row's words: its inset, the glyph and the gap") else "$space.2"
			end,
			pr = "$space.2",
			pb = "$space.1",
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			color = "$text.secondary",
		})
	end
	local more = ui.computed(function(): { Alert }
		return row:get().more or {}
	end)
	return ui.column {
		w_full = true,
		ui.row(parts),
		words(function(): string?
			return row:get().body
		end),
		ui.each(more, function(x: Alert, _i: number, now: State<Alert>): Node
			return alert_row(x, now, props, height, width, row:peek().grid or { name = 0, columns = {} })
		end, {
			key = function(x: Alert): string
				return x.id
			end,
			w_full = true,
		}),
		words(function(): string?
			return row:get().note
		end),
	}
end

local function finished_row(count: () -> number, open: () -> boolean, on_click: () -> ()): Node
	return ui.row {
		h = 28,
		px = "$space.2",
		gap = "$space.2",
		items = "center",
		cursor = "pointer",
		rounded = "$zeron.composer.tray.row_radius",
		hover = { bg = "$hover" },
		active = { bg = "$pressed" },
		focus = control.ring,
		role = "button",
		expanded = open,
		label = function()
			return locale.s(if open() then "ds.composer_dock.hide_finished" else "ds.composer_dock.show_finished", { n = count() })
		end,
		on_click = on_click,
		ui.div { w = 18, shrink = 0, items = "center", justify = "center", color = "$text.tertiary", Icon { name = "check-circle", size = 14 } },
		ui.text {
			function()
				return locale.s("ds.composer_dock.n_finished", { n = count() })
			end,
			text_size = "$font.size.sm",
			color = "$text.tertiary",
		},
		ui.div { grow = 1 },
		ui.div {
			shrink = 0,
			color = "$text.tertiary",
			Icon {
				name = function(): Icon.Name
					return if open() then "alt-arrow-up" else "alt-arrow-down"
				end,
				size = 12,
			},
		},
	}
end

local function build(props: Props): ({ Tab }, State<Tray?>, { [string]: number }, () -> boolean)
	local geometry = {
		inset = n("zeron.composer.deck.inset", 10),
		tab = n("zeron.composer.deck.tab", 30),
		tab_gap = n("zeron.space.hair", 2),
		row = n("zeron.composer.tray.row", 32),
		body = n("zeron.composer.tray.body", 216),
	}
	local open: State<Tray?> = props.open or ui.use_state(nil :: Tray?)
	local narrow = props.narrow or function()
		return false
	end
	local live = props.live or function()
		return false
	end
	local function held(): Held?
		return if props.held then props.held:get() else nil
	end
	local function has_queue(): boolean
		return (props.queue ~= nil and #props.queue:get() > 0) or held() ~= nil
	end
	local function has_todos(): boolean
		return props.todos ~= nil and #props.todos:get() > 0
	end
	local present_fns: { { id: Tray, present: () -> boolean } } = {}
	local function has(id: Tray): boolean
		for _, f in present_fns do
			if f.id == id then
				return f.present()
			end
		end
		return props.tasks ~= nil
	end
	local function all_done(): boolean
		if not props.todos then
			return false
		end
		for _, t in props.todos:get() do
			if t.state ~= "done" then
				return false
			end
		end
		return true
	end
	ui.effect(function()
		local now = open:get()
		if now == "queue" and not has_queue() then
			open:set(nil)
		elseif now == "todos" and (not has_todos() or (all_done() and not live())) then
			open:set(nil)
		elseif (now == "tasks" or now == "agents") and not has(now) then
			open:set(nil)
		elseif now == "alerts" and (props.alerts == nil or not loud_in(props.alerts:get())) then
			open:set(nil)
		end
	end)

	local tabs: { Tab } = {}

	if props.alerts then
		local alerts = props.alerts
		local alerts_w = ui.use_state(0)
		local function loud(): number
			local n = 0
			for _, x in alerts:get() do
				if not x.quiet then
					n += 1
				end
			end
			return n
		end
		local function worst(): AlertTone
			local w: AlertTone = "info"
			for _, x in alerts:get() do
				if x.tone == "danger" then
					return "danger"
				elseif x.tone == "warning" then
					w = "warning"
				end
			end
			return w
		end
		local function glyph(size: number): Node
			return ui.div {
				color = function(): string
					return `$zeron.tone.{worst()}.ink`
				end,
				-- (Only progress and news, nothing wrong: the rows' own info
				-- glyph, not a warning's.)
				Icon {
					name = function(): string
						return if worst() == "info" then "info-circle" else "danger-triangle"
					end :: any,
					size = size,
				},
			}
		end
		local body = ui.column {
			w_full = true,
			pb = "$space.1",
			role = "list",
			label = locale.t("ds.composer_dock.alerts"),
			on_resize = Grid.measure(alerts_w),
			ui.each(alerts, function(x: Alert): Node
				local row = ui.computed(function(): Alert
					for _, y in alerts:get() do
						if y.id == x.id then
							return y
						end
					end
					return x
				end)
				return alert_row(x, row, props, geometry.row, alerts_w)
			end, {
				key = function(x: Alert): string
					return x.id
				end,
				animate = { duration = 220, ease = "outCubic" },
				enter = { opacity = { 0, 1 }, y = { -4, 0 }, duration = 200, ease = "outCubic" },
				exit = { opacity = 0, duration = 120 },
			}),
		}
		table.insert(tabs, {
			id = "alerts",
			glyph = glyph(16),
			pill_glyph = glyph(14),
			title = "ds.composer_dock.alerts",
			count = function()
				return tostring(loud())
			end,
			summary = function(): string
				for _, x in alerts:get() do
					if not x.quiet then
						return x.title
					end
				end
				return ""
			end,
			body = body,
			present = function(): boolean
				return loud() > 0
			end,
			tone = worst,
		})
	end

	if props.todos then
		local todos = props.todos
		local show_all = ui.use_state(false)
		local function counts(): (number, number, number?)
			local done, total, current = 0, 0, nil
			for i, t in todos:get() do
				total += 1
				if t.state == "done" then
					done += 1
				elseif t.state == "doing" and current == nil then
					current = i
				end
			end
			return done, total, current
		end
		type Shown = { kind: "step", todo: Todo } | { kind: "fold", count: number, later: boolean }
		local shown = ui.computed(function(): { Shown }
			local list = todos:get()
			local out: { Shown } = {}
			if show_all:get() or #list <= PLAN_FOLD_PAST then
				for _, t in list do
					table.insert(out, { kind = "step", todo = t } :: Shown)
				end
				return out
			end
			local _, total, current = counts()
			local from: number
			if current then
				from = math.clamp(current - 1, 1, total - PLAN_FOLD_TO + 1)
			else
				local pending: number? = nil
				for i, t in list do
					if t.state == "pending" then
						pending = i
						break
					end
				end
				from = if pending then math.clamp(pending - 1, 1, total - PLAN_FOLD_TO + 1) else total - PLAN_FOLD_TO + 1
			end
			local to = from + PLAN_FOLD_TO - 1
			if from > 1 then
				table.insert(out, { kind = "fold", count = from - 1, later = false } :: Shown)
			end
			for i = from, to do
				table.insert(out, { kind = "step", todo = list[i] } :: Shown)
			end
			if to < total then
				table.insert(out, { kind = "fold", count = total - to, later = true } :: Shown)
			end
			return out
		end)
		local function summary(): string
			local list = todos:get()
			for _, t in list do
				if t.state == "doing" then
					return t.text
				end
			end
			for _, t in list do
				if t.state == "pending" then
					return t.text
				end
			end
			return locale.s("ds.composer_dock.all_done")
		end
		local trail: { Node } = {}
		if props.on_dismiss_todos then
			table.insert(trail, ui.show(function()
				return not live()
			end, IconButton {
				icon = "close",
				label = locale.t("ds.composer_dock.dismiss_todos"),
				tooltip = locale.s("ds.composer_dock.dismiss"),
				size = "sm",
				tone = "quiet",
				on_click = function()
					(props.on_dismiss_todos :: () -> ())()
				end,
			}))
		end
		local glyph = ui.div {
			ui.show(all_done, ui.div { color = "$success", Icon { name = "check-circle", size = 16 } }, Icon { name = "checklist", size = 16 }),
		}
		local body = ui.column {
			w_full = true,
			pb = "$space.1",
			ui.each(shown, function(s: Shown): Node
				if s.kind == "fold" then
					local count = s.count
					return fold_row(function()
						return count
					end, s.later, function()
						show_all:set(true)
					end)
				end
				local t = s.todo
				local row = ui.computed(function(): Todo
					for _, x in todos:get() do
						if x.id == t.id then
							return x
						end
					end
					return t
				end)
				return todo_row(t, row, live)
			end, {
				key = function(s: Shown): string
					return if s.kind == "fold" then (if s.later then "\0later" else "\0earlier") else s.todo.id
				end,
				animate = { duration = 220, ease = "outCubic" },
				enter = { opacity = { 0, 1 }, y = { -4, 0 }, duration = 200, ease = "outCubic" },
				exit = { opacity = 0, duration = 120 },
			}),
		}
		table.insert(tabs, {
			id = "todos",
			glyph = glyph,
			pill_glyph = ui.div {
				ui.show(all_done, ui.div { color = "$success", Icon { name = "check-circle", size = 14 } }, Icon { name = "checklist", size = 14 }),
			},
			title = "ds.composer_dock.todo",
			count = function()
				local done, total = counts()
				return `{done}/{total}`
			end,
			summary = summary,
			trail = trail,
			body = body,
			present = has_todos,
		})
	end

	if props.tasks then
		local tasks = props.tasks
		local now = ui.use_state(os.time())
		local any_running = ui.computed(function(): boolean
			for _, t in tasks:get() do
				if not t.ended then
					return true
				end
			end
			return false
		end)
		ui.effect(function()
			if not any_running:get() then
				return
			end
			now:set(os.time())
			ui.every(1000, function()
				now:set(os.time())
			end)
		end)
		local function running_tab(id: Tray, agents: boolean)
			local function mine(t: Task): boolean
				return (t.kind == "agent") == agents
			end
			local function list(): { Task }
				local out: { Task } = {}
				for _, t in tasks:get() do
					if mine(t) then
						table.insert(out, t)
					end
				end
				return out
			end
			local function running(): { Task }
				local out: { Task } = {}
				for _, t in list() do
					if not t.ended then
						table.insert(out, t)
					end
				end
				return out
			end
			local show_finished = ui.use_state(false)
			local function finished_count(): number
				if not agents then
					return 0
				end
				local n = 0
				for _, t in list() do
					if t.ended then
						n += 1
					end
				end
				return n
			end
			local function present(): boolean
				local l = list()
				for _, t in l do
					if not t.ended then
						return true
					end
				end
				return #l > 0 and open:get() == id
			end
			table.insert(present_fns, { id = id, present = present })
			local function summary(): string
				local r = running()
				local first = r[1]
				if not first then
					return locale.s("ds.composer_dock.nothing_running")
				end
				local s = first.name
				if first.since and not agents then
					s ..= ` · {status.elapsed(now:get() - first.since)}`
				end
				if #r > 1 then
					s ..= ` · {locale.s("ds.composer_dock.more_running", { n = #r - 1 })}`
				end
				return s
			end
			local trail: { Node } = {}
			if not agents and props.on_stop_all then
				table.insert(trail, ui.show(function()
					return #running() > 0
				end, Button {
					locale.t("ds.composer_dock.stop_all"),
					size = "sm",
					tone = "ghost",
					h = 24,
					px = "$space.2",
					text_size = "$font.size.xs",
					on_click = function()
						(props.on_stop_all :: () -> ())()
					end,
				}))
			end
			type Listed = { kind: "task", task: Task } | { kind: "finished" }
			local shown = ui.computed(function(): { Listed }
				local out: { Listed } = {}
				local done: { Task } = {}
				for _, t in list() do
					if agents and t.ended then
						table.insert(done, t)
					else
						table.insert(out, { kind = "task", task = t } :: Listed)
					end
				end
				if #done > 0 then
					local alone = #out == 0
					if not alone then
						table.insert(out, { kind = "finished" } :: Listed)
					end
					if alone or show_finished:get() then
						for _, t in done do
							table.insert(out, { kind = "task", task = t } :: Listed)
						end
					end
				end
				return out
			end)
			local body = ui.column {
				w_full = true,
				pb = "$space.1",
				ui.each(shown, function(item: Listed): Node
					if item.kind == "finished" then
						return finished_row(finished_count, function(): boolean
							return show_finished:get()
						end, function()
							show_finished:set(not show_finished:peek())
						end)
					end
					local t = item.task
					local row = ui.computed(function(): Task
						for _, x in tasks:get() do
							if x.id == t.id then
								return x
							end
						end
						return t
					end)
					return task_row(t, row, now, props, geometry.row)
				end, {
					key = function(item: Listed): string
						return if item.kind == "finished" then "\0finished" else item.task.id
					end,
					animate = { duration = 220, ease = "outCubic" },
					enter = { opacity = { 0, 1 }, y = { -4, 0 }, duration = 200, ease = "outCubic" },
					exit = { opacity = 0, duration = 120 },
				}),
			}
			local glyph_name: Icon.Name = if agents then "side-chat" else "terminal"
			local function asking(): string
				if agents then
					for _, t in running() do
						if t.state == "approval" or t.state == "input" then
							return t.state
						end
					end
				end
				return "none"
			end
			local function mark(size: number, head: boolean): Node
				return ui.switch(function(): string
					return if head and open:get() == id then "none" else asking()
				end, {
					none = Icon { name = glyph_name, size = size },
					approval = status.StatusIcon { kind = "approval", size = size },
					input = status.StatusIcon { kind = "input", size = size },
				})
			end
			local name_key = if agents then "ds.composer_dock.subagents" else "ds.composer_dock.running"
			table.insert(tabs, {
				id = id,
				glyph = mark(16, true),
				pill_glyph = mark(14, false),
				title = function(): string
					return if #running() > 0 or agents then name_key else "ds.composer_dock.finished"
				end,
				count = function()
					local n = #running()
					return tostring(if n > 0 then n else (if agents then finished_count() else #list()))
				end,
				summary = summary,
				trail = trail,
				body = body,
				present = present,
			})
		end
		running_tab("agents", true)
		running_tab("tasks", false)
	end

	if props.queue then
		local queue = props.queue
		local function summary(): string
			local h = held()
			if h then
				return h.text
			end
			local first = queue:get()[1]
			return if first then (string.gsub(first.text, "%s+", " ")) else ""
		end
		-- Held: why, and what lets it go, one line atop the rows.
		local held_line = ui.show(function(): boolean
			return held() ~= nil
		end, ui.row {
			class = "composer-held",
			h = geometry.row,
			pl = "$space.1",
			pr = "$space.1",
			gap = "$space.2",
			items = "center",
			ui.div {
				w = 14,
				shrink = 0,
				items = "center",
				justify = "center",
				color = "$zeron.tone.warning.ink",
				Icon { name = "action-pause", size = 14 },
			},
			ui.text {
				function(): string
					local h = held()
					return if h then h.text else ""
				end,
				class = "composer-held-text",
				grow = 1,
				min_w = 0,
				truncate = true,
				text_size = "$font.size.md",
				color = "$text.secondary",
			},
			ui.show(function(): boolean
				local h = held()
				return h ~= nil and h.action ~= nil and props.on_held_action ~= nil
			end, Button {
				id = "composer-held-action",
				size = "sm",
				tone = "secondary",
				h = 24,
				shrink = 0,
				on_click = function()
					if props.on_held_action then
						props.on_held_action()
					end
				end,
				ui.text {
					function(): string
						local h = held()
						return if h then h.action or "" else ""
					end,
					text_size = "$font.size.xs",
				},
			}),
		})
		local body = ui.column {
			w_full = true,
			pb = "$space.1",
			held_line,
			ui.column {
			w_full = true,
			role = "list",
			label = locale.t("ds.composer_dock.queued_messages"),
			ui.each(queue, function(q: Queued): Node
				local row = ui.computed(function(): Queued
					for _, x in queue:get() do
						if x.id == q.id then
							return x
						end
					end
					return q
				end)
				local function index(): number
					for i, x in queue:get() do
						if x.id == q.id then
							return i
						end
					end
					return 0
				end
				local function last(): boolean
					local list = queue:get()
					return list[#list] ~= nil and list[#list].id == q.id
				end
				return queue_row(q, index, last, row, props, narrow, geometry.row)
			end, {
				key = function(q: Queued): string
					return q.id
				end,
				gap = "$zeron.space.hair",
				animate = { duration = 220, ease = "outCubic" },
				enter = { opacity = { 0, 1 }, y = { 6, 0 }, duration = 220, ease = "outCubic" },
				exit = { opacity = 0, duration = 140 },
				reorder = props.on_queue_reorder,
				item_label = function(q: Queued): string
					return q.text
				end,
			}),
			},
		}
		local function glyph_name(): Icon.Name
			return if held() then "action-pause" else "list"
		end
		table.insert(tabs, {
			id = "queue",
			glyph = Icon { name = glyph_name, size = 16 },
			pill_glyph = Icon { name = glyph_name, size = 14 },
			title = function(): string
				return if held() then "ds.composer_dock.held" else "ds.composer_dock.queued"
			end,
			-- (Held with nothing in it: no count, its name alone.)
			count = function()
				local n = #queue:get()
				return if n == 0 and held() then "" else tostring(n)
			end,
			summary = summary,
			body = body,
			present = has_queue,
		})
	end

	return tabs, open, geometry, narrow
end

function M.parts(props: Props): (Node, Node)
	local tabs, open, geometry, narrow = build(props)
	return deck(tabs, open, geometry, narrow, props.aside, props.on_pill_width)
end

M.Dock = ui.component(function(props: Props): Node
	local top, pill = M.parts(props)
	return ui.column {
		w_full = true,
		shrink = 0,
		gap = M.PILL_GAP,
		items = "start",
		pill,
		top,
	}
end)

return M
