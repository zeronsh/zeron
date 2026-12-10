-- Zeron's composer, from the design system's parts: a pill holding the
-- draft, + on the left to attach, the microphone and Send on the right;
-- under it a footer of chips the same size: the access mode (with plan
-- mode's switch in its panel) and where it works (a folder or worktree,
-- the project › the branch, its panel choosing the device and checkout too)
-- on the left; on the right the model, and a ring for how much of its
-- context is used (hovered, a card of the numbers). Over a wallpaper (a new
-- chat's art) the pill's glass continues under the footer as a tray, so
-- the chips sit on the composer rather than on the art. The
-- footer keeps to one line: short of room, it folds a step at a time:
-- "Plan" goes, then the access mode's name (leaving its icon, in the accent
-- while plan mode is on), then the branch's, leaving its icon at the left. Its geometry is Zeron's
-- (crates/ui/src/composer.rs): 26-point corners, 28-point round controls,
-- one 49-point line while the draft fits beside the controls.
--
-- Past that (or always, with `expanded`, as a new chat's is) it opens out:
-- the text on top, growing with it from 76 to 260 points and scrolling past
-- that, the controls in a row beneath. The pill grows from its bottom edge
-- (it sits at the foot of a column), the controls stay put, and only the
-- text moves.
--
-- Everything else is in the pill or behind it. In it, over the draft: the
-- cargo (ds/composer_cargo: what the message carries, as chips), or what
-- the agent asks (ds/composer_ask: a question's options, an approval), the
-- draft then being the answer. Over it, the deck (ds/composer_dock: the
-- alerts, the queue, subagents, what is running, the plan): folded, a pill
-- floating over it; opened, its own top. A notice (offline, a failed send,
-- a draft restored) is the first of the alerts, there till it's over.
-- Mentions (ds/composer_mentions) open over the composer. Dictating, a track
-- unrolls from the microphone over the controls: a dot, "Listening", the
-- voice, a clock.
--
-- `Composer { value = draft, model = model, models = { … }, on_send = … }`.

local Button = require("@self/button")
local Icon = require("@self/icon")
local control = require("@self/control")
local toolbar = require("@self/toolbar")
local FadeText = require("@self/fade_text")
local Tile = require("@self/tile")
local Dropdown = require("@self/dropdown")
local ModelPicker = require("@self/model_picker")
local Switch = require("@self/switch")
local Menu = require("@self/menu")
local SafeTriangle = require("@self/safe_triangle")
local IconButton = require("@self/icon_button").IconButton
local status = require("@self/status")
local markdown = require("@self/markdown_edit")
local material = require("@self/material")
local DropOverlay = require("@self/drop_overlay")
local cargo = require("@self/composer_cargo")
local Lightbox = require("@self/lightbox")
local dock = require("@self/composer_dock")
local ask = require("@self/composer_ask")
local mentions = require("@self/composer_mentions")
local locale = require("@self/locale")
local Tooltip = require("@self/tooltip")
local VoiceWave = require("@self/voice_wave").VoiceWave
local context_usage = require("@self/context_usage")
local TextMetrics = require("@self/composer_metrics")
local Draft = require("@self/draft_text")
local Layout = require("@self/composer_layout")
local ComposerMotion = require("@self/composer_motion")
local EditorMenu = require("@self/editor_menu")
local ComposerAtoms = require("@self/composer_atoms")
local Text = require("@self/text")
local motion = require("@self/motion")

-- The place's leading glyph, the square in a Stop button, and dictation's
-- wave.
local PLACE_LEAD = 12
local STOP = { side = 10, corner = 3 }
local VOICE_WAVE = { h = 16, min_w = 24 }

local function stop_glyph(ink: string): Node
	return ui.div { w = STOP.side, h = STOP.side, rounded = ui.raw(STOP.corner, "the stop glyph's corner"), bg = ink }
end

type ViewGeometry = {
	height: number, header_height: number, tray_inset: number,
	text: { left: number, right: number, top: number, height: number },
	controls: Layout.Controls,
}

export type Usage = context_usage.Usage

export type Device = {
	value: string,
	label: string,
	cloud: boolean?,
	you: boolean?,
	offline: boolean?,
	description: string?,
	disabled: boolean?,
}
export type Notice = {
	tone: ("neutral" | "info" | "success" | "warning" | "danger")?,
	text: string,
	spinner: boolean?,
	action: string?,
	dismissable: boolean?,
	quiet: boolean?,
}
export type Answer = { values: { string }, text: string }
export type FixedMachine = {
	value: State<string?>,
	items: () -> { Dropdown.Item },
	on_choose: (size: string) -> (),
	note: (() -> string?)?,
}
export type Fixed = {
	device: string?,
	-- On Cloud, its machine's size after the device ({ "Large" }; restarting
	-- on it, { "Large", "restarting" }): each its own words, after the
	-- size's glyph.
	size: { string }?,
	name: string?,
	worktree: boolean,
	project: string?,
	hue: string?,
	src: string?,
	emoji: string?,
	cloud: boolean?,
	reach: string?,
	restarting: boolean?,
}
export type Sizes = { rest: number, target: number, presented: number, active: boolean, ready: boolean, settling: boolean, context: number }
export type Props = {
	on_sizes: ((sizes: Sizes) -> ())?,
	-- How much room the page has for the command tray over the composer, and
	-- how tall it stands as it opens and folds (a page moving it to fit).
	tray_room: (() -> number?)?,
	-- How far the composer's foot stands from the page's top (`over`) and
	-- foot (`under`): what its footer's menus choose a side by.
	menu_room: (() -> { over: number, under: number }?)?,
	on_tray: ((height: number) -> ())?,
	value: State<string>,
	placeholder: (string | Message)?,
	send_with: (() -> string)?,
	keep: string?,
	expanded: (boolean | () -> boolean)?,
	on_field_focus: ((focused: boolean) -> ())?,
	snap: State<number>?,
	running: State<boolean>?,
	access: State<string?>?,
	access_auto: (() -> boolean)?,
	plan: State<boolean>?,
	model: State<string?>,
	effort: State<string?>,
	fast: State<boolean>?,
	options: State<{ [string]: string }>?,
	harnesses: { ModelPicker.Harness } | State<{ ModelPicker.Harness }> | () -> { ModelPicker.Harness },
	models: { ModelPicker.Model } | State<{ ModelPicker.Model }> | () -> { ModelPicker.Model },
	models_loading: (() -> boolean)?,
	model_label: (() -> string?)?,
	default_model: (() -> string?)?,
	accounts: ((harness: string, model: string, provider: string?) -> { ModelPicker.Account }?)?,
	account_group: ((harness: string, provider: string?) -> ModelPicker.AccountGroup?)?,
	on_account: ((harness: string, id: string) -> ())?,
	on_accounts_open: (() -> ())?,
	on_models_open: (() -> ())?,
	on_models_retry: ((harness: string) -> ())?,
	on_models_sign_in: ((harness: string) -> ())?,
	context: (number | () -> number)?,
	usage: (() -> Usage?)?,
	over_art: (() -> boolean)?,
	device: State<string?>?,
	devices: ({ Device } | State<{ Device }> | () -> { Device })?,
	checkout: State<string?>?,
	-- On Cloud, the size of machine it starts on (an id of `machines`), in
	-- Work in's Machine row where the checkout's would be, and named on the
	-- chip after Cloud. With no sizes, no row.
	machine: State<string?>?,
	machines: ({ Dropdown.Item } | State<{ Dropdown.Item }> | () -> { Dropdown.Item })?,
	branch: State<string?>?,
	branches: ({ Dropdown.Item } | State<{ Dropdown.Item }> | () -> { Dropdown.Item })?,
	branches_empty: ((query: string) -> Dropdown.Empty)?,
	branch_fixed: (() -> Fixed?)?,
	-- An existing chat on Cloud: its chip opens the Machine menu (the new
	-- chat's sizes, as its Work in lists them), the size it's on chosen,
	-- `on_choose` told a pick, and `note` said under the sizes (what a pick
	-- does to the machine). Only while `branch_fixed` says `cloud`.
	fixed_machine: FixedMachine?,
	on_reach: ((reach: string) -> ())?,
	reach: State<string?>?,
	reach_default: (() -> string?)?,
	on_send: ((text: string) -> ())?,
	on_stop: (() -> ())?,
	on_escape: (() -> boolean)?,
	on_attach: (() -> ())?,
	menus_below: (boolean | () -> boolean)?,
	project: State<string?>?,
	projects: ({ Project } | State<{ Project }> | () -> { Project })?,
	on_new_project: (() -> ())?,

	cargo: State<{ cargo.Item }>?,
	on_remove_cargo: ((id: string) -> ())?,
	on_retry_cargo: ((id: string) -> ())?,
	on_open_cargo: ((id: string) -> ())?,
	atoms: State<{ ComposerAtoms.AtomEntry }>?,
	cargo_chip: ((item: cargo.Item) -> ComposerAtoms.ChipSpec?)?,
	on_paste_text: ((text: string) -> boolean)?,
	on_paste_image: (() -> boolean)?,
	on_files: ((files: { any }) -> ())?,
	dropping: State<boolean>?,

	queue: State<{ dock.Queued }>?,
	can_steer: (boolean | () -> boolean)?,
	turn_running: (() -> boolean)?,
	on_queue_send: ((id: string) -> ())?,
	on_queue_edit: ((id: string) -> ())?,
	on_queue_remove: ((id: string) -> ())?,
	on_queue_reorder: ((from: number, to: number) -> ())?,
	on_queue_save: ((id: string) -> ())?,
	on_queue_cancel: ((id: string) -> ())?,
	-- The queue held (a paused card's thread): its line and action.
	held: State<dock.Held?>?,
	on_held_action: (() -> ())?,
	todos: State<{ dock.Todo }>?,
	on_dismiss_todos: (() -> ())?,
	tasks: State<{ dock.Task }>?,
	on_stop_task: ((id: string) -> ())?,
	on_stop_all: (() -> ())?,
	on_open_task: ((id: string) -> ())?,
	on_answer_task: ((task: string, answer: string) -> ())?,
	tray: State<dock.Tray?>?,
	alerts: State<{ dock.Alert }>?,
	on_alert_action: ((id: string) -> ())?,
	on_dismiss_alert: ((id: string) -> ())?,
	aside: (() -> number?)?,
	on_pill_width: ((w: number?) -> ())?,
	-- How much wider (narrower, below zero) it lands than it is now, while a
	-- column glides beside it: its footer folds once, for where it lands
	-- (narrowing, at once; widening, as it lands), not at each width on the
	-- way.
	landing: (() -> number)?,

	question: State<ask.Question?>?,
	chosen: State<{ [string]: boolean }>?,
	on_pick: ((value: string) -> ())?,
	on_answer: ((answer: Answer) -> ())?,
	on_back: (() -> ())?,
	on_close_question: (() -> ())?,
	approval: State<ask.Approval?>?,
	on_approve: ((scope: "once" | "always") -> ())?,
	on_deny: (() -> ())?,
	can_always: (boolean | () -> boolean)?,

	notice: State<Notice?>?,
	on_notice_action: (() -> ())?,
	on_dismiss_notice: (() -> ())?,
	dictating: State<boolean>?,
	on_dictate: (() -> ())?,
	on_cancel_dictation: (() -> ())?,
	dictation: any?,
	disabled: (boolean | () -> boolean)?,
	mentions: any?,
	narrow: (() -> boolean)?,
	focus: State<number>?,
	toolbar_id: string?,
	drop_overlay: boolean?,
	open_model: State<number>?,
	model_open: State<boolean>?,
	mention_enabled: ((trigger: string) -> boolean)?,
	on_mention: ((item: any, trigger: string, token: string) -> ())?,
	mention_empty: { [string]: string }?,
	draft_key: (() -> any)?,
	mention_sections: { [string]: { { id: string, label: any } } }?,
	-- Why a trigger's list couldn't be had (ds/composer_mentions' `failed`).
	mention_failed: ((trigger: string) -> string?)?,
	-- Whether a trigger's search has yet to answer (ds/composer_mentions).
	mention_searching: ((trigger: string) -> boolean)?,
}

local BRANCH_MIN = 156
local BRANCH_KEEP, PLACE_CHROME = 72, 50
local PROJECT_MIN, PROJECT_MAX, BRANCH_MAX, BRANCH_FLOOR = 44, 140, 180, 36
local DEVICE_MAX, DEVICE_KEEP, DEVICE_MIN = 120, 72, 36
-- What a chevron between two of them takes, with its gap.
local PLACE_CHEVRON = control.ICON.sm
-- A Cloud chat's machine size's glyph slot, beside its words.
local SIZE_GLYPH = control.SCALE.xs
-- The footer's chips: one height, one corner (the menus' row corner),
-- each lead (a glyph's 12) 6 in all round, and as far from its words.
local CHIP_H, CHIP_RADIUS = 24, "$radius.lg"
-- A footer menu's step from its chip, and what it keeps from the window's foot.
local MENU_GAP, MENU_EDGE = 6, 8
-- Its words lifted a point, as the footer's other chips' are (ds/dropdown's
-- chip): centred by their capitals, lowercase reads low beside a glyph. (A
-- margin under them of twice that: their box stays centred, a point up.)
local LIFT = "$zeron.space.hair"
type Folded = { level: number, access_at: { [string]: number }, where_icon: number?, model_at: { [string]: number }? }
local FOOTER_SIDES, FOOTER_GAP = 20, 4
local function head_gap(): number
	local v = ui.theme.get("zeron.composer.chip.below")
	return if type(v) == "number" then v else 12
end
local NARROW = 480
local VOICE_LIMIT, VOICE_WARN = 60, 10

local function read<T>(v: T | () -> T): T
	return if type(v) == "function" then (v :: () -> T)() else v :: T
end

local function worded(t: { [string]: any }, words: { [string]: string }): any
	local out = table.clone(t)
	for field, key in words do
		out[field] = locale.s(key)
	end
	return out
end

local function ACCESS(auto: boolean, chosen: string?): { Dropdown.Item }
	local items = {
		worded({ value = "supervised", icon = "access-supervised" }, {
			label = "ds.composer.access.supervised",
			description = "ds.composer.access.supervised_hint",
		}),
		worded({ value = "edits", icon = "access-edits" }, {
			label = "ds.composer.access.edits",
			description = "ds.composer.access.edits_hint",
		}),
	}
	if auto or chosen == "auto" then
		table.insert(items, worded({ value = "auto", icon = "shield-check", disabled = not auto }, {
			label = if auto then "ds.composer.access.auto" else "ds.composer.access.auto_unavailable",
			description = if auto then "ds.composer.access.auto_hint" else "ds.composer.access.auto_unavailable_hint",
		}))
	end
	table.insert(items, worded({ value = "full", icon = "access-full" }, {
		label = "ds.composer.access.full",
		description = "ds.composer.access.full_hint",
	}))
	return items
end

local function plan_row(plan: State<boolean>): Node
	local row: ContainerProps = {
		on_click = function()
			plan:toggle()
		end,
		Menu.glyph("map-arrow-right"),
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.hair",
			Text {
				locale.t("ds.composer.plan.mode"),
				style = "body_strong",
			},
			Text {
				locale.t("ds.composer.plan.hint"),
				style = "caption",
				tone = "tertiary",
				wrap = true,
			},
		},
		ui.div { self = "center", Switch { value = plan, size = "sm", label = locale.t("ds.composer.plan.mode") :: any } },
	}
	Menu.look(row, true)
	return ui.row(row)
end

type Choice = Dropdown.Item

local function CHECKOUTS(): { Choice }
	return {
	worded({ value = "local", icon = "folder" }, { label = "ds.composer.checkout.local" }),
	worded({ value = "worktree", icon = "worktree" }, { label = "ds.composer.checkout.worktree" }),
	}
end

local function REACHES(): { Choice }
	return {
	worded({ value = "devices", icon = "monitor" }, {
		label = "ds.composer.reach.devices",
		description = "ds.composer.reach.devices_hint",
	}),
	worded({ value = "isolated", icon = "shield-check" }, {
		label = "ds.composer.reach.isolated",
		description = "ds.composer.reach.isolated_hint",
	}),
	}
end

local function menu_row(props: ContainerProps): Node
	local row = table.clone(props)
	Menu.look(row)
	return ui.row(row)
end

local glyph = Menu.glyph

local function list_of(given: any): any
	if type(given) == "function" then
		local call: () -> any = given
		return call()
	elseif type(given) == "userdata" then
		local state: State<any> = given
		return state:get()
	end
	return given or {}
end

local function choice_mark(current: () -> Choice, ink: string?): Node
	return ui.presence(function(): string
		local c = current()
		return if c.hue or c.src or c.emoji then "tile" else "icon"
	end, function(kind: string): Node
		if kind == "tile" then
			return Tile {
				label = function(): string?
					return current().label
				end,
				hue = function(): string?
					return current().hue
				end,
				src = function(): string?
					return current().src
				end,
				emoji = function(): string?
					return current().emoji
				end,
				project = function(): string?
					return (current() :: any).project
				end,
				size = 18,
			}
		end
		return glyph(function(): Icon.Name
			return current().icon or "monitor"
		end, ink)
	end)
end

local function fixed_row(label: Message, current: () -> Choice): Node
	return ui.menu_item(Menu.look {
		label = label,
		disabled = true,
		cursor = "default",
		hover = {},
		active = {},
		choice_mark(current, "$text.disabled"),
		FadeText {
			function()
				return current().label
			end,
			style = "body",
			color = "$text.disabled",
			grow = 1,
		},
	})
end

local function submenu(
	corridor: Menu.Corridor,
	label: Message,
	value: State<string?>,
	choices: { Choice } | () -> { Choice },
	fallback: number | () -> number,
	search: string?,
	actions: { Dropdown.Action }?,
	unlisted: ({ Choice } | () -> { Choice })?,
	more: Submenu?,
	on_choose: ((v: string) -> ())?
): Node
	local current_state = ui.computed(function(): Choice
		local v = value:get()
		local listed = list_of(choices) :: { Choice }
		for _, c in listed do
			if c.value == v then
				return c
			end
		end
		if unlisted then
			for _, c in list_of(unlisted) :: { Choice } do
				if c.value == v then
					return c
				end
			end
		end
		local at: number = if type(fallback) == "function" then fallback() else fallback
		return listed[at] or listed[1] or { value = "", label = "" }
	end)
	local function current(): Choice
		return current_state:get()
	end
	return Dropdown {
		corridor = corridor,
		on_choose = on_choose,
		value = value,
		items = choices,
		actions = actions,
		label = label :: any,
		search = search or false,
		-- (Two short names: the menus' own width.)
		width = if more and more.width then more.width elseif choices == CHECKOUTS then nil else 260,
		head = if more and more.head then more.head() else nil,
		trailing_item = if more then more.trailing else nil,
		submenu = true,
		placement = { side = "right", align = "start", offset = 7 },
		trigger = function(menu: Dropdown.Menu): Node
			return ui.menu_item(Menu.look {
				ref = menu.ref,
				label = label,
				bg = function()
					return if menu.open:get() then "$hover" else "transparent"
				end,
				on_mount = menu.on_mount,
				-- A press opens it, as hovering does; one already open stays
				-- open (a hover opened it just before), as a system menu's
				-- row, and the keys go into it.
				on_click = function()
					if menu.on_click then
						menu.on_click()
					elseif not menu.open:peek() then
						menu.toggle()
					end
					menu.enter()
				end,
				-- The arrow toward it opens it, or goes into it.
				on_key = function(e: KeyEvent): boolean
					if menu.open:peek() then
						local from, to = menu.ref:peek(), menu.panel()
						if from and to and SafeTriangle.into(from, to) == e.key then
							menu.enter()
							return true
						end
					elseif e.key == "ArrowRight" then
						menu.toggle()
						return true
					end
					return false
				end,
				on_hover = menu.on_hover,
				on_pointer_move = menu.on_pointer_move,
				choice_mark(current),
				FadeText {
					function()
						local c = current()
						return if more and more.name_of then more.name_of(c) else c.label
					end,
					style = "body",
					color = "$text.primary",
					grow = 1,
				},
				ui.show(function()
					return current().warn == true
				end, ui.div {
					self = "center",
					shrink = 0,
					color = "$warning",
					Icon { name = "wifi-off", size = "xs" },
				}),
				Menu.chevron(),
			})
		end,
	}
end

export type Project = {
	value: string,
	label: string,
	hue: string?,
	src: string?,
	emoji: string?,
	warn: boolean?,
	disabled: boolean?,
	description: string?,
	plain: boolean?,
}
local NO_PROJECT = "none"

type Submenu = {
	width: number?,
	head: (() -> Node)?,
	trailing: ((item: Dropdown.Item, lit: () -> boolean) -> Node?)?,
	name_of: ((choice: Dropdown.Item) -> string)?,
}

local MACHINE_W = 360
local MACHINE_COLUMNS = { { key = "vcpu", w = 30 }, { key = "memory", w = 44 }, { key = "disk", w = 48 }, { key = "rate", w = 40 } }
local function machine_cells(words: (key: string) -> string, tone: string): Node
	local cells: { Node } = {}
	for _, column in MACHINE_COLUMNS do
		table.insert(cells, ui.text {
			words(column.key),
			w = column.w,
			shrink = 0,
			align = "right",
			tabular = true,
			text_size = "$font.size.xs",
			color = tone,
		})
	end
	return ui.row { shrink = 0, self = "center", gap = "$space.2", items = "center", table.unpack(cells) }
end
local function machine_head(): Node
	local cells: { Node } = {}
	for _, column in MACHINE_COLUMNS do
		table.insert(cells, ui.text {
			locale.s(`ds.composer.machine.column_{column.key}`),
			w = column.w,
			shrink = 0,
			align = "right",
			text_size = "$font.size.xs",
			weight = "$font.weight.medium",
			color = "$text.tertiary",
		})
	end
	return ui.row {
		w_full = true,
		h = "$zeron.menu.heading",
		px = "$space.2",
		justify = "end",
		items = "center",
		aria_hidden = true,
		ui.row { shrink = 0, gap = "$space.2", items = "center", table.unpack(cells) },
	}
end
local MACHINE_MORE: Submenu = {
	width = MACHINE_W,
	head = machine_head,
	trailing = function(item: Dropdown.Item): Node?
		local cells = (item :: any).cells
		if not cells then
			return nil
		end
		return machine_cells(function(key: string): string
			return cells[key]
		end, "$text.secondary")
	end,
	name_of = function(choice: Dropdown.Item): string
		return if choice.label == "" then "" else locale.s("ds.composer.machine.chosen", { size = choice.label })
	end,
}

local function on_cloud(device: State<string?>?, devices: any): boolean
	if not device or not devices then
		return false
	end
	local chosen = device:get()
	for _, d in list_of(devices) :: { Device } do
		if d.value == chosen then
			return d.cloud == true
		end
	end
	return false
end

local function work_in(
	corridor: Menu.Corridor,
	project: State<string?>?,
	projects: ({ Project } | State<{ Project }> | () -> { Project })?,
	on_new_project: (() -> ())?,
	checkout: State<string?>?,
	device: State<string?>?,
	devices: ({ Device } | State<{ Device }> | () -> { Device })?,
	machine: State<string?>?,
	machines: ({ Choice } | State<{ Choice }> | () -> { Choice })?,
	reach: State<string?>?,
	reach_default: (() -> string?)?
): Node
	local rows: { Node } = {
		Menu.Heading { locale.t("ds.composer.work_in") },
	}
	if device and devices then
		local choices_state = ui.computed(function(): { Choice }
			local out: { Choice } = {}
			for _, d in list_of(devices) :: { Device } do
				local icon: Icon.Name = if d.cloud then "cloud" else "monitor"
				table.insert(out, {
					value = d.value,
					label = d.label,
					icon = icon,
					tag = if d.you then locale.s("ds.composer.device.you") else nil,
					warn = d.offline,
					description = d.description,
					disabled = d.disabled,
				})
			end
			return out
		end)
		local function choices(): { Choice }
			return choices_state:get()
		end
		table.insert(
			rows,
			ui.show(function(): boolean
				return #(list_of(devices) :: { Device }) > 0
			end, submenu(corridor, locale.t("ds.composer.device.label"), device, choices, 1, locale.s("ds.composer.device.search")))
		)
	end
	if project and projects then
		local choices_state = ui.computed(function(): { Choice }
			local out: { Choice } = {}
			for _, p in list_of(projects) :: { Project } do
				local icon: Icon.Name? = if p.hue or p.src or p.emoji then nil else "folder"
				table.insert(out, {
					value = p.value,
					label = p.label,
					hue = p.hue,
					src = p.src,
					emoji = p.emoji,
					icon = icon,
					warn = p.warn,
					disabled = p.disabled,
					description = p.description,
				})
			end
			return out
		end)
		local function choices(): { Choice }
			return choices_state:get()
		end
		local p = project
		table.insert(
			rows,
			submenu(corridor, locale.t("ds.composer.project.label"), project, choices, 1, locale.s("ds.composer.project.search"), {
				worded({
					icon = "close",
					on_click = function()
						p:set(NO_PROJECT)
					end,
					shown = function(): boolean
						return not on_cloud(device, devices)
					end,
				}, { label = "ds.composer.project.none_action" }),
				worded({ icon = "plus", on_click = on_new_project }, { label = "ds.composer.project.new" }),
			}, function(): { Choice }
				return { worded({ value = NO_PROJECT, icon = "folder" }, { label = "ds.composer.project.none" }) }
			end)
		)
	end
	if checkout then
		local function plain(): boolean
			if not project or not projects then
				return false
			end
			local v = project:get()
			for _, pr in list_of(projects) :: { Project } do
				if pr.value == v then
					return pr.plain == true
				end
			end
			return false
		end
		table.insert(
			rows,
			ui.show(function(): boolean
				return (project == nil or project:get() ~= NO_PROJECT) and not plain() and not on_cloud(device, devices)
			end, submenu(corridor, locale.t("ds.composer.checkout.label"), checkout, CHECKOUTS, 2))
		)
	end
	if machine and machines then
		-- On Cloud, in the checkout's place: the size of its machine, each
		-- with its specs and credit rate.
		table.insert(
			rows,
			ui.show(function(): boolean
				return on_cloud(device, devices) and #(list_of(machines) :: { Choice }) > 0
			end, submenu(corridor, locale.t("ds.composer.machine.label"), machine, machines :: any, 1, nil, nil, nil, MACHINE_MORE))
		)
	end
	if reach and reach_default then
		table.insert(
			rows,
			ui.show(function(): boolean
				return on_cloud(device, devices) and reach_default() ~= nil
			end, submenu(corridor, locale.t("ds.composer.reach.label"), reach, REACHES, function(): number
				return if reach_default() == "isolated" then 2 else 1
			end))
		)
	end
	return ui.column { w_full = true, gap = "$zeron.list.gap", table.unpack(rows) }
end

local function fixed_work_in(corridor: Menu.Corridor, fixed: () -> Fixed?, on_reach: ((reach: string) -> ())?): Node
	local f_state = ui.computed(function(): Fixed
		return fixed() or { worktree = false }
	end)
	local function f(): Fixed
		return f_state:get()
	end
	local rows: { Node } = {
		Menu.Heading { locale.t("ds.composer.work_in") },
		ui.show(function(): boolean
			return f().device ~= nil
		end, fixed_row(locale.t("ds.composer.device.label"), function(): Choice
			local it = f()
			return { value = it.device or "", label = it.device or "", icon = if it.cloud then "cloud" else "monitor" }
		end)),
		fixed_row(locale.t("ds.composer.project.label"), function(): Choice
			local it = f()
			if it.project then
				return { value = it.project, label = it.project, hue = it.hue, src = it.src, emoji = it.emoji }
			end
			return worded({ value = NO_PROJECT, icon = "folder" }, { label = "ds.composer.project.none" })
		end),
		ui.show(function(): boolean
			local it = f()
			return it.project ~= nil and not it.cloud
		end, fixed_row(locale.t("ds.composer.checkout.label"), function(): Choice
			return CHECKOUTS()[if f().worktree then 2 else 1]
		end)),
	}
	if on_reach then
		local reach = ui.use_state(nil :: string?)
		ui.effect(function()
			local now = f().reach
			if reach:peek() ~= now then
				reach:set(now)
			end
		end)
		table.insert(
			rows,
			ui.show(function(): boolean
				return f().cloud == true and f().reach ~= nil
			end, submenu(corridor, locale.t("ds.composer.reach.label"), reach, REACHES, 1, nil, nil, nil, nil, on_reach))
		)
	end
	return ui.column { w_full = true, gap = "$zeron.list.gap", table.unpack(rows) }
end

local function ring(used: number | () -> number, usage: (() -> Usage?)?, side: () -> string): Node
	local function fraction(): number
		if usage then
			return context_usage.fraction(usage()) or 0
		end
		return math.clamp(if type(used) == "function" then used() else used, 0, 1)
	end
	local function build(at: string?): Node
		return ui.row {
			id = "composer-context",
			h = CHIP_H,
			px = "$zeron.space.tight",
			items = "center",
			rounded = CHIP_RADIUS,
			hover = control.wash(),
			focusable = usage ~= nil,
			label = locale.t("ds.composer.context_used"),
			tooltip = if usage then context_usage.Card { usage = usage } else nil,
			tooltip_placement = if at then { side = at, align = "end", offset = 8 } else nil,
			tooltip_delay = 150,
			context_usage.Ring { fraction = fraction },
		}
	end
	if not usage then
		return build(nil)
	end
	return ui.presence(side, build)
end

type Place = {
	device: (() -> string?)?,
	size: (() -> { string })?,
	project: () -> Project?,
	in_project: () -> boolean,
	branch: () -> string,
	glyph: () -> Icon.Name?,
	folded: () -> boolean,
	on_measures: ((name: number, branch: number, device: number) -> ())?,
}
local function place_line(p: Place): { Child }
	local function has_project(): boolean
		return p.project() ~= nil
	end
	local function name(): string
		local pr = p.project()
		return if pr then pr.label else locale.s("ds.composer.project.none")
	end
	local function unfolded(): boolean
		return not p.folded()
	end
	local natural, branch_natural, device_natural, size_natural = ui.ref(), ui.ref(), ui.ref(), ui.ref()
	local function device_name(): string
		return if p.device then p.device() or "" else ""
	end
	local function size_words(): { string }
		return if p.size then p.size() else {}
	end
	local function has_size(): boolean
		return #size_words() > 0
	end
	-- (The size's own width: its words, its glyph and the room around them.)
	local function size_width(): number
		return if has_size() then (size_natural.width or 0) + SIZE_GLYPH else 0
	end
	local function has_device(): boolean
		return device_name() ~= ""
	end
	local function branch_min(): number
		return math.min(BRANCH_FLOOR, math.ceil(branch_natural.width or BRANCH_FLOOR))
	end
	if p.on_measures then
		local on_measures = p.on_measures
		ui.effect(function()
			local name_w, branch_w = natural.width, branch_natural.width
			if name_w and branch_w then
				on_measures(
					if has_project() or not p.in_project() then name_w else 0,
					if p.in_project() then branch_w else 0,
					if has_device() then (device_natural.width or 0) + size_width() + PLACE_CHEVRON else 0
				)
			end
		end)
	end
	local function lead(): string
		return if p.in_project() then p.glyph() or "folder" else "folder"
	end
	return {
		ui.text {
			name,
			literal = true,
			ref = natural,
			absolute = true,
			left = 0,
			top = 0,
			opacity = 0,
			pointer_events = "none",
			aria_hidden = true,
		},
		ui.text {
			p.branch,
			literal = true,
			ref = branch_natural,
			absolute = true,
			left = 0,
			top = 0,
			opacity = 0,
			pointer_events = "none",
			aria_hidden = true,
		},
		ui.text {
			device_name,
			literal = true,
			ref = device_natural,
			absolute = true,
			left = 0,
			top = 0,
			opacity = 0,
			pointer_events = "none",
			aria_hidden = true,
		},
		-- (Measured only, never shown: the size's words together.)
		ui.text {
			function(): string
				return table.concat(size_words(), " ")
			end,
			ref = size_natural,
			absolute = true,
			left = 0,
			top = 0,
			opacity = 0,
			pointer_events = "none",
			aria_hidden = true,
		},
		ui.presence(lead, function(kind: string): Node
			-- (Its kind named, for tests: "place-lead-worktree".)
			return ui.div { class = `place-lead-{kind}`, Icon { name = kind :: Icon.Name, size = "xs" } }
		end, { shrink = 0, w = PLACE_LEAD, h = PLACE_LEAD, items = "center", justify = "center", id = "composer-place-lead" }),
		ui.show(function(): boolean
			return unfolded() and has_device()
		end, ui.row {
			shrink = 1,
			min_w = function(): number
				return PLACE_CHEVRON + math.min(DEVICE_MIN, math.ceil(device_natural.width or DEVICE_MIN))
			end :: any,
			gap = "$space.1",
			items = "center",
			FadeText {
				device_name,
				roll = true,
				id = "composer-place-device",
				mb = LIFT,
				max_w = DEVICE_MAX,
				shrink = 1,
				fade = 16,
			},
			-- On Cloud, its machine's size: the cpu glyph, then its words,
			-- spaced.
			ui.show(has_size, ui.row {
				id = "composer-place-size",
				shrink = 0,
				ml = "$space.1",
				gap = "$space.1",
				items = "center",
				ui.div { shrink = 0, aria_hidden = true, Icon { name = "cpu", size = 12 } },
				ui.each(ui.computed(size_words), function(t: string): Node
					return ui.text { t, class = "composer-place-size-word", mb = LIFT, shrink = 0 }
				end),
			}),
			ui.div {
				shrink = 0,
				color = "$text.disabled",
				aria_hidden = true,
				Icon { name = "alt-arrow-right-bold", size = "micro" },
			},
		}),
		ui.show(function(): boolean
			return unfolded() and (has_project() or not p.in_project())
		end, FadeText {
			name,
			roll = true,
			id = "composer-place-project",
			mb = LIFT,
			min_w = function(): number
				return math.min(PROJECT_MIN, math.ceil(natural.width or PROJECT_MIN))
			end :: any,
			max_w = PROJECT_MAX,
			shrink = 1,
			fade = 16,
		}),
		ui.show(function(): boolean
			return unfolded() and p.in_project()
		end, ui.row {
			shrink = 1000,
			min_w = function(): number
				return (if has_project() then 14 else 0) + branch_min()
			end :: any,
			overflow = "hidden",
			gap = "$space.1",
			items = "center",
			ui.show(has_project, ui.div {
				shrink = 0,
				color = "$text.disabled",
				aria_hidden = true,
				-- (A heavier stroke: at 10 pt the plain one read as a typed "›".)
				Icon { name = "alt-arrow-right-bold", size = "micro" },
			}),
			FadeText {
				p.branch,
				roll = true,
				id = "composer-place-branch",
				mb = LIFT,
				min_w = branch_min :: any,
				max_w = BRANCH_MAX,
				shrink = 1,
				fade = 16,
			},
		}),
	}
end

local VOICE = ui.shader([[
fn fill(input: FillInput) -> vec4<f32> {
 let ink = input.params[0];
 let n = floor(input.size.x / 4.0);
 let x = input.p.x / input.size.x * n;
 let i = floor(x);
 let fx = fract(x);
 if (fx < 0.2 || fx > 0.8) { return vec4(0.0); }
 let t = input.time;
 let a1 = 0.5 + 0.5 * sin(i * 1.71 + t * 7.3);
 let a2 = 0.5 + 0.5 * sin(i * 0.37 - t * 2.9 + 1.3);
 let env = 0.55 + 0.45 * sin(t * 1.9 + i * 0.11);
 let h = 0.12 + 0.88 * a1 * a2 * env;
 let y = abs(input.p.y / input.size.y - 0.5) * 2.0;
 let a = clamp((h - y) * input.size.y * 0.5 * input.scale, 0.0, 1.0);
 return vec4(ink.rgb, ink.a * a);
}
]], { fps = 30 })

local lightboxes = 0

return ui.component(function(props: Props): Node
	local TRAY_GAP, TRAY_TUCK = "zeron.space.tight", 40
	local function tray_gap(): number
		local _ = ui.theme.current:get()
		return (ui.theme.get(TRAY_GAP) :: number?) or 6
	end
	local function tray_h(): number
		return CHIP_H + tray_gap() * 2 + TRAY_TUCK
	end
	local value = props.value
	local running = props.running
	local spoken = props.dictation
	if spoken then
		props.dictating, props.on_cancel_dictation = spoken.dictating, spoken.cancel
	end
	local field = if spoken then spoken.editor else ui.ref()
	local pill = ui.ref()

	local function kept<T>(key: string, initial: T): State<T>
		return if props.keep then ui.state(`composer:{props.keep}:{key}`, initial) else ui.use_state(initial)
	end
	local pill_w = kept("pill_w", 0)
	local metrics = TextMetrics.use {
		value = value,
		keep = props.keep,
		editor = field,
		width = function(peek: boolean?): number
			return Layout.measurement(if peek then pill_w:peek() else pill_w:get()).width
		end,
		estimate = function(line_height: number): Layout.Sample?
			local line = ui.theme.get("zeron.composer.line")
			if type(line) == "number" and math.abs(line - line_height) > 0.01 then
				return nil
			end
			local capped = Layout.capped_lines(line_height)
			return Layout.estimate_lines(1 + #value:find("\n", { limit = capped - 1 }), line_height)
		end,
	}
	local head_h_seen = kept("head_h", 0)
	local trailing_seen = kept("trailing_w", 0)
	local footer_w = kept("footer_w", 0)
	local right_w = kept("right_w", 0)
	local model_w = kept("model_w", 0)
	local access_w = kept("access_w", 0)
	local where_w = kept("where_w", 0)
	local name_w = kept("name_w", 0)
	local branch_w = kept("branch_w", 0)
	local device_w = kept("device_w", 0)
	local place_known = kept("place_known", false)
	local folded = kept("fold", { level = 0, access_at = {} } :: Folded)
	local function measure(into: State<number>, axis: "w" | "h"): (size: Size, _el: Element) -> ()
		return function(size: Size, _el: Element)
			local v = if axis == "w" then size.w else size.h
			if math.abs(into:peek() - v) >= 0.5 then
				into:set(v)
			end
		end
	end

	local function place_measures(name: number, branch: number, device: number)
		if math.abs(name_w:peek() - name) >= 0.5 then
			name_w:set(name)
		end
		if math.abs(device_w:peek() - device) >= 0.5 then
			device_w:set(device)
		end
		if math.abs(branch_w:peek() - branch) >= 0.5 then
			branch_w:set(branch)
		end
		if not place_known:peek() then
			place_known:set(true)
		end
	end

	local function has_text(): boolean
		return Draft.has_text(value)
	end
	local function disabled(): boolean
		return read(props.disabled) == true
	end
	local function access_blocked(): boolean
		return props.access ~= nil
			and props.access_auto ~= nil
			and props.access:get() == "auto"
			and not props.access_auto()
	end
	local function dictating(): boolean
		return props.dictating ~= nil and props.dictating:get()
	end
	local function question(): ask.Question?
		return if props.question then props.question:get() else nil
	end
	local function approval(): ask.Approval?
		return if props.approval then props.approval:get() else nil
	end
	local function asking(): boolean
		return question() ~= nil or approval() ~= nil
	end
	local function has_cargo(): boolean
		return props.cargo ~= nil and #props.cargo:get() > 0
	end
	local function picked(): number
		local n = 0
		if props.chosen then
			for _, on in props.chosen:get() do
				if on then
					n += 1
				end
			end
		end
		return n
	end
	local function can_answer(): boolean
		return picked() > 0 or has_text()
	end
	local function answer()
		local q = question()
		if not q or not can_answer() then
			return
		end
		local values: { string } = {}
		if props.chosen then
			for _, o in q.options do
				if props.chosen:peek()[o.value] then
					table.insert(values, o.value)
				end
			end
		end
		if props.on_answer then
			props.on_answer({ values = values, text = value:peek() })
		end
		value:set("")
	end
	local function send()
		if spoken and spoken.before_send() then
			return
		end
		local text = value:peek()
		if asking() then
			answer()
			return
		end
		if not string.find(text, "%S") and not has_cargo() then
			return
		end
		if access_blocked() then
			return
		end
		if props.on_send then
			props.on_send(text)
		end
		value:set("")
	end
	if spoken then
		spoken.send = send
	end
	local function stopping(): boolean
		return running ~= nil and running:get() and not has_text() and not has_cargo() and not asking() and not dictating()
	end

	-- Mentions, a tray over the composer's frame (the deck and the pill).
	local frame_ref = ui.ref()
	local m = mentions.use {
		over = frame_ref,
		room = props.tray_room,
		field = field,
		value = value,
		atoms = props.atoms,
		sources = props.mentions or {},
		enabled = props.mention_enabled,
		empty = props.mention_empty,
		failed = props.mention_failed,
		searching = props.mention_searching,
		on_choose = props.on_mention,
		key = props.draft_key,
		sections = props.mention_sections,
		in_view = function(): boolean
			return (pill_w:get() or 0) > 0
		end,
	}
	if props.atoms then
		local atoms_state = props.atoms
		ComposerAtoms.bind_editor(atoms_state, field)
		ui.effect(function()
			local _ = ui.theme.current:get()
			local cur = ComposerAtoms.live(atoms_state)
			if #cur > 0 then
				atoms_state:set(ComposerAtoms.restyle(cur))
			end
		end)
	end
	if props.on_tray then
		local on_tray = props.on_tray
		ui.effect(function()
			on_tray(m.tray_h:get())
		end)
		ui.on_cleanup(function()
			on_tray(0)
		end)
	end
	-- Asked to: the keys, the caret at the end.
	if props.focus then
		local focus = props.focus
		ui.effect(function()
			if focus:get() <= 0 then
				return
			end
			local el = field:peek()
			if el then
				el:focus()
				local n = #value:peek()
				el:set_selection_bytes(n, n)
			end
		end)
	end

	local narrow = props.narrow or function(): boolean
		local w = pill_w:get()
		return (if w > 0 then w else 1000) < NARROW
	end

	local previous_text_expanded = ui.use_state(read(props.expanded) == true)
	-- The pill's most while a tray is open: as tall as leaves the tray its
	-- least, the draft scrolling in what's left. (Whole points: it reads
	-- laid-out heights, which move together as the pill eases.)
	local function pill_most(): number?
		if not props.tray_room or not m.open() then
			return nil
		end
		local room, pill_h = props.tray_room(), pill.height
		if not room or not pill_h then
			return nil
		end
		return math.floor(pill_h + room - m.tray_least() + 0.5)
	end
	local function layout_input(): Layout.Input
		local _ = ui.theme.current:get()
		return {
			most_height = pill_most(),
			width = pill_w:get(),
			sample = metrics.sample:get(),
			trailing_width = trailing_seen:get(),
			control_corner = control.nest("$zeron.composer.radius", Layout.BORDER),
			header_height = head_h_seen:get(),
			header_gap = head_gap(),
			expanded = read(props.expanded) == true,
			cargo = has_cargo(),
			asking = asking(),
			dictating = dictating(),
			multiline = Draft.multiline(value),
		}
	end
	local target_geometry = ui.use_state(Layout.calculate(layout_input(), previous_text_expanded:peek()))
	ui.effect(function()
		local next = Layout.calculate(layout_input(), previous_text_expanded:peek())
		ui.batch(function()
			previous_text_expanded:set(next.next_text_expanded)
			if not Layout.same_target(target_geometry:peek(), next) then
				target_geometry:set(next)
			end
		end)
	end)
	ui.effect(function()
		local w = pill.width
		if w ~= nil and math.abs(pill_w:peek() - w) >= 0.5 then
			pill_w:set(w)
		end
	end)
	local settlement = ui.computed(function()
		local metrics_now = metrics.result:get()
		local actual = pill.height
		return { revision = metrics_now.revision,
			status = if metrics_now.status == "ready" and actual ~= nil
				and math.abs(actual - target_geometry:get().height) < 0.5 then "ready" else "pending" }
	end)
	local transition = ComposerMotion.use(target_geometry, props.snap, settlement, pill_w, value)
	local frame_geometry = transition.frame
	local editor_height = ui.computed(function(): number
		return ComposerMotion.editor_height(
			frame_geometry:get(),
			transition.destination:get(),
			metrics.pending:get(),
			pill_w:peek()
		)
	end)
	local editor_width = ui.computed(function(): Length
		local g = frame_geometry:get()
		local dest = transition.destination:get()
		local live = if math.abs(g.text.left - dest.text.left) > 0.01
			or math.abs(g.text.right - dest.text.right) > 0.01
			then pill_w:get()
			else nil
		return ComposerMotion.editor_width(g, dest, live) or "100%"
	end)
	local view_geometry = ui.computed(function(): ViewGeometry
		local g = frame_geometry:get()
		local clip_h = ComposerMotion.clip_height(g, transition.destination:get())
		return { height = g.height, header_height = g.header_height,
			text = { left = g.text.left, right = g.text.right, top = g.text.top, height = clip_h },
			controls = g.controls, tray_inset = g.tray_inset }
	end)
	local function presented(select: (ViewGeometry) -> number): () -> number
		return function(): number
			return select(view_geometry:get())
		end
	end

	local attach = ui.show(dictating, Button {
		tone = "secondary",
		shape = "pill",
		size = "sm",
		icon = true,
		label = locale.t("ds.composer.cancel_dictation"),
		on_click = props.on_cancel_dictation,
		Icon { name = "close", size = "md" },
	}, Button {
		tone = "secondary",
		shape = "pill",
		size = "sm",
		icon = true,
		label = locale.t("ds.composer.attach"),
		disabled = disabled,
		on_click = props.on_attach,
		Icon { name = "plus", size = "lg" },
	})
	local function side(): string
		local below = props.menus_below
		local on = if type(below) == "function" then below() else below == true
		return if on then "bottom" else "top"
	end
	-- Each menu's side, from where it would rather open (`side`) and what it
	-- really holds: the room on either side of the footer against the least
	-- it reads at (as it last stood; before it's been open, about that). Held
	-- while it's open: nothing moves it across its chip.
	local MENU_HEIGHTS = { model = 330, access = 320, place = 260 }
	local stood: { [string]: number } = {}
	local function menu_height(name: string): (height: number) -> ()
		return function(height: number)
			stood[name] = height
		end
	end
	local function menu_side(name: string, showing: State<boolean>): () -> string
		local held: string? = nil
		return function(): string
			if held and showing:get() then
				return held
			end
			local prefer = side()
			local room = if props.menu_room then props.menu_room() else nil
			if not room then
				held = prefer
				return prefer
			end
			local below = room.under - MENU_GAP - MENU_EDGE
			local above = room.over - CHIP_H - MENU_GAP - MENU_EDGE
			held = Menu.side(prefer, below, above, stood[name] or (MENU_HEIGHTS :: any)[name])
			return held :: string
		end
	end
	-- The footer folds a step at a time as it runs short of room, the
	-- fullest that fits: 0, all of it; 1, the model without its effort; 2,
	-- the access mode without "Plan" too; 3, the access mode's icon alone; 4,
	-- where it works as its icon too; 5, the model's icon alone. Until 4 where
	-- it works keeps the project's name and BRANCH_KEEP of the branch's
	-- (`where_min`, fading past it).
	--
	-- Its measures: the footer's width, the right group's, and each chip's.
	-- A chip's width at each of its folds is kept from when it was last at
	-- that fold; a fold not yet measured is tried, and measured.
	--
	-- Kept (`folded`), so one made again (a reload) starts at the fold it
	-- was at, its measures known, rather than unfolded until its chips are
	-- measured again.
	-- What where-it-works keeps before the access mode folds: the project's
	-- name (to its most) and some of the branch (none without a project).
	-- Folded to the access mode's icon (2), it may go further: the branch
	-- to its sliver, the name to its least.
	-- What a footer's fold makes of the chips on the left, and of the model.
	local function left_fold(lv: number): number
		return math.clamp(lv - 1, 0, 3)
	end
	local function model_fold(lv: number): number
		return if lv == 0 then 0 elseif lv >= 5 then 2 else 1
	end
	local function where_min(lv: number): number
		if not place_known:get() then
			return BRANCH_MIN
		end
		local n, b, d = name_w:get(), branch_w:get(), device_w:get()
		if lv >= 2 then
			return PLACE_CHROME + math.min(n, PROJECT_MIN) + math.min(b, BRANCH_FLOOR) + math.min(d, DEVICE_MIN + PLACE_CHEVRON)
		end
		return PLACE_CHROME + math.min(n, PROJECT_MAX) + math.min(b, BRANCH_KEEP) + math.min(d, DEVICE_KEEP + PLACE_CHEVRON)
	end
	local was = folded:peek()
	local access_at: { [number]: number } = {}
	for k, v in was.access_at do
		access_at[tonumber(k) :: number] = v
	end
	local where_icon: number? = was.where_icon
	local model_at: { [number]: number } = {}
	for k, v in was.model_at or {} do
		model_at[tonumber(k) :: number] = v
	end
	local model_says: string? = nil
	local access_mode: string? = nil
	local level = was.level
	local tried = ui.use_state(0)
	local retry = false
	local burst_steps = 0
	local burst_f = 0
	local reset_pending = false
	local fold = ui.computed(function(): number
		tried:get()
		local f, r, m = footer_w:get(), right_w:get(), model_w:get()
		if f <= 0 or r <= 0 or m <= 0 or r < m - 0.5 then
			return level
		end
		local a = if props.access then access_w:get() else 0
		local w = if props.branch then where_w:get() else 0
		if (props.access and a <= 0) or (props.branch and w <= 0) then
			return level
		end
		local says = `{props.model:get()}/{props.effort:get()}`
		if says ~= model_says then
			if model_says ~= nil then
				table.clear(model_at)
			end
			model_says = says
		end
		-- (Another access mode, or plan mode turned: the access chip's
		-- folds measure again too.)
		local access_says = if props.access then `{props.access:get()}/{if props.plan then tostring(props.plan:get()) else ""}` else ""
		if access_says ~= access_mode then
			if access_mode ~= nil then
				table.clear(access_at)
			end
			access_mode = access_says
		end
		access_at[math.min(left_fold(level), 2)] = a
		if left_fold(level) >= 3 then
			where_icon = math.max(where_icon or 0, w)
		end
		model_at[model_fold(level)] = m
		local chips = (if props.branch then 1 else 0) + (if props.access then 1 else 0)
		local room = f - FOOTER_SIDES - FOOTER_GAP * math.max(chips, 1) - math.max(0, r - m)
		-- Narrowing to land, the room it lands with; widening, as it is.
		local ahead = if props.landing then props.landing() else 0
		if ahead < 0 then
			room += ahead
		end
		-- What fold `lv` takes; nil, not yet measured.
		local function needs(lv: number): number?
			local left = left_fold(lv)
			local access_w = access_at[math.min(left, 2)]
			local where_w = if not props.branch then 0 elseif left >= 3 then where_icon else where_min(left)
			local chip_w = model_at[model_fold(lv)]
			if access_w == nil or where_w == nil or chip_w == nil then
				return nil
			end
			return access_w + where_w + chip_w
		end
		local next = 5
		for lv = 0, 4 do
			local need = needs(lv)
			if need == nil or need + (if lv < level then 8 else 0) <= room then
				next = lv
				break
			end
		end
		if math.abs(f - burst_f) > 1 then
			burst_steps = 0
			burst_f = f
		end
		if next ~= level then
			burst_steps += 1
			if burst_steps >= 4 and next < level then
				next = level
			end
		end
		-- (Widening, it unfolds as it lands, once.)
		if ahead > 0 and next < level then
			next = level
		end
		if next ~= level and needs(next) == nil then
			retry = true
		end
		level = next
		return level
	end)
	ui.effect(function()
		local now = fold:get()
		if burst_steps > 0 and not reset_pending then
			reset_pending = true
			ui.after(0, function()
				burst_steps = 0
				reset_pending = false
			end)
		end
		if retry then
			retry = false
			ui.after(16, function()
				tried:set(tried:peek() + 1)
			end)
		end
		local prev = folded:peek()
		local same = prev.level == now and prev.where_icon == where_icon
		if same then
			for k, v in access_at do
				if prev.access_at[tostring(k)] ~= v then
					same = false
					break
				end
			end
		end
		if same then
			for k in prev.access_at do
				if access_at[tonumber(k) :: number] == nil then
					same = false
					break
				end
			end
		end
		if same then
			local pm = prev.model_at or {}
			for k, v in model_at do
				if pm[tostring(k)] ~= v then
					same = false
					break
				end
			end
			if same then
				for k in pm do
					if model_at[tonumber(k) :: number] == nil then
						same = false
						break
					end
				end
			end
		end
		if same then
			return
		end
		local at: { [string]: number } = {}
		for k, v in access_at do
			at[tostring(k)] = v
		end
		local chip_at: { [string]: number } = {}
		for k, v in model_at do
			chip_at[tostring(k)] = v
		end
		folded:set { level = now, access_at = at, where_icon = where_icon, model_at = chip_at }
	end)

	local model_showing = props.model_open or ui.use_state(false)
	local model = ui.presence(menu_side("model", model_showing), function(at: string): Node
		return ModelPicker {
			model = props.model,
			effort = props.effort,
			fast = props.fast,
			options = props.options,
			harnesses = props.harnesses :: any,
			models = props.models :: any,
			loading = props.models_loading,
			model_label = props.model_label,
			default_model = props.default_model,
			accounts = props.accounts,
			account_group = props.account_group,
			on_account = props.on_account,
			on_accounts_open = props.on_accounts_open,
			on_open = props.on_models_open,
			on_retry = props.on_models_retry,
			on_sign_in = props.on_models_sign_in,
			placement = { side = at, align = "end", offset = MENU_GAP },
			fit = true,
			on_height = menu_height("model"),
			open_with = props.open_model,
			showing = model_showing,
			fold = function(): number
				return model_fold(fold:get())
			end,
		}
	end)

	local access: Node? = nil
	if props.access then
		local plan = props.plan
		local showing = ui.use_state(false)
		access = ui.presence(menu_side("access", showing), function(at: string): Node
			return Dropdown {
			fold = function()
				return math.min(left_fold(fold:get()), 2)
			end,
			accent = if plan
				then function()
					return plan:get()
				end
				else nil,
			value = props.access,
			items = function(): { Dropdown.Item }
				local chosen = props.access and props.access:get()
				return ACCESS(props.access_auto ~= nil and props.access_auto(), chosen)
			end,
			tone = "chip",
			label = locale.t("ds.composer.access.label") :: any,
			search = false,
			width = 280,
			detail = if plan
				then function()
					return if plan:get() then locale.s("ds.composer.plan.short") else ""
				end
				else nil,
			extra = if plan then plan_row(plan) else nil,
			placement = { side = at, align = "start", offset = MENU_GAP },
			fit = true,
			on_height = menu_height("access"),
			showing = showing,
			}
		end)
	end
	local mic = ui.show(dictating, Button {
		tone = "accent",
		shape = "pill",
		size = "sm",
		icon = true,
		label = locale.t("ds.composer.stop_dictating"),
		on_click = props.on_dictate,
		stop_glyph("$accent.text"),
	}, Button {
		tone = "ghost",
		shape = "pill",
		size = "sm",
		icon = true,
		label = locale.t("ds.composer.dictate"),
		disabled = disabled,
		on_click = props.on_dictate,
		Icon { name = "microphone", size = "lg" },
	})
	local function send_control(): Node
		return Button {
			shape = "pill",
			size = "sm",
			icon = true,
			label = function()
				return locale.s(if running and running:get() then "ds.composer.queue_message" else "ds.composer.send_message")
			end,
			disabled = function()
				return disabled() or access_blocked() or not (has_text() or has_cargo() or dictating())
			end,
			on_press = if spoken then spoken.on_send_press else nil,
			on_click = send,
			Icon { name = "arrow-up", size = "sm" },
		}
	end
	local send_button = ui.show(
		access_blocked,
		ui.div {
			relative = true,
			send_control(),
			ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				tooltip = Tooltip { locale.t("ds.composer.send_auto_unavailable") },
			},
		},
		send_control()
	)
	local stop_button = Button {
		shape = "pill",
		size = "sm",
		icon = true,
		label = locale.t("ds.composer.stop"),
		on_click = props.on_stop,
		stop_glyph("$zeron.primary.text"),
	}
	local function ask_controls(): Node
		return ui.row {
			gap = "$space.2",
			items = "center",
			ui.show(function()
				local q = question()
				return q ~= nil and (q.page or 1) > 1
			end, Button { locale.t("ds.composer.back"), size = "sm", tone = "ghost", on_click = props.on_back }),
			ui.show(function()
				return question() ~= nil
			end, Button {
				size = "sm",
				shape = "pill",
				label = function()
					local q = question()
					return locale.s(if q and q.pages and (q.page or 1) < q.pages then "ds.composer.next" else "ds.composer.submit")
				end,
				disabled = function()
					return not can_answer()
				end,
				on_click = answer,
				ui.text {
					function()
						local q = question()
						return locale.s(if q and q.pages and (q.page or 1) < q.pages then "ds.composer.next" else "ds.composer.submit")
					end,
				},
			}),
			ui.show(function()
				return approval() ~= nil
			end, ui.row {
				hook = false,
				gap = "$space.2",
				items = "center",
				Button { locale.t("ds.composer.deny"), size = "sm", tone = "ghost", on_click = props.on_deny },
				ui.show(
					function(): boolean
						local always = props.can_always
						if type(always) == "function" then
							return always()
						end
						return always ~= false
					end,
					Button {
						locale.t("ds.composer.always_allow"),
						size = "sm",
						tone = "secondary",
						on_click = function()
							if props.on_approve then
								props.on_approve("always")
							end
						end,
					}
				),
				Button {
					locale.t("ds.composer.allow"),
					size = "sm",
					shape = "pill",
					on_click = function()
						if props.on_approve then
							props.on_approve("once")
						end
					end,
				},
			}),
		}
	end

	local voice_seconds = ui.use_state(0)
	if props.dictating then
		local since = 0
		local stop: (() -> ())? = nil
		ui.effect(function()
			if props.dictating:get() then
				since = os.time()
				voice_seconds:set(0)
				if stop then
					stop()
				end
				stop = ui.every(500, function()
					voice_seconds:set(os.time() - since)
				end)
			elseif stop then
				stop()
				stop = nil
			end
		end)
	end
	local function clock(): string
		local s = voice_seconds:get()
		return `{s // 60}:{string.format("%02d", s % 60)}`
	end
	local function voice_track(): Node
		local track_w = ui.ref()
		return ui.div {
			absolute = true,
			left = presented(function(g) return g.controls.voice.left end),
			right = presented(function(g) return g.controls.voice.right end),
			bottom = presented(function(g) return g.controls.voice.bottom end),
			h = "$zeron.composer.voice.h",
			ref = track_w,
			overflow = "hidden",
			rounded = "$radius.full",
			pointer_events = "none",
			ui.presence(function(): string?
				return if dictating() then `on:{ui.theme.current:get()}` else nil
			end, function(_k: string): Node
				return ui.row {
					absolute = true,
					right = 0,
					top = 0,
					bottom = 0,
					w = function(): number
						return track_w.width or 0
					end,
					pl = "$space.3",
					pr = "$space.3",
					gap = "$space.2",
					items = "center",
					rounded = "$radius.full",
					bg = "$zeron.composer.voice.bg",
					ui.div {
						w = control.DOT.lg,
						h = control.DOT.lg,
						shrink = 0,
						rounded = "$radius.full",
						bg = "$zeron.composer.voice.ink",
						opacity = if motion.reduced_now() then nil else ui.loop { from = 0.35, to = 1, duration = motion.AMBIENT.shimmer, fps = 30 },
					},
					if spoken and spoken.levels and spoken.phase then VoiceWave { levels = spoken.levels, phase = spoken.phase } else ui.div {
						grow = 1,
						h = VOICE_WAVE.h,
						min_w = VOICE_WAVE.min_w,
						bg_shader = VOICE,
						shader_clock = true,
						shader_params = { ui.theme.get("zeron.composer.voice.ink"), { 0, 0, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } },
					},
					Text {
						clock,
						style = "mono_small",
						shrink = 0,
						tabular = true,
						color = function()
							return if VOICE_LIMIT - voice_seconds:get() <= VOICE_WARN then "$warning" else "$text.secondary"
						end,
					},
				}
			end, {
				enter = motion.timed({ opacity = { 0, 1 }, x = { 40, 0 } }, "page", "enter"),
				exit = motion.timed({ opacity = 0, x = 40 }, "base", "enter"),
			}),
		}
	end

	local dropping = props.dropping or ui.use_state(false)

	local cargo_lightbox = props.cargo ~= nil and not props.on_open_cargo
	local cargo_strip: Node? = nil
	if props.cargo then
		local items = props.cargo :: State<{ cargo.Item }>
		local group: string? = nil
		local open_image: ((string) -> ())? = nil
		if cargo_lightbox then
			lightboxes += 1
			local g = `composer{lightboxes}`
			group = g
			open_image = function(id: string)
				local images: { Lightbox.Item } = {}
				local at = nil
				for _, c in items:peek() do
					if (c.kind == "image" or c.kind == "appshot") and c.src and c.src ~= "" then
						table.insert(images, { src = c.src, name = c.name, path = (c :: any).path, key = c.id })
						if c.id == id then
							at = #images
						end
					end
				end
				if at then
					Lightbox.open(images, at, g)
				end
			end
		end
		cargo_strip = ui.show(
			function(): boolean
				return not asking()
			end,
			cargo.Strip {
				items = items,
				on_remove = props.on_remove_cargo,
				on_retry = props.on_retry_cargo,
				on_open = props.on_open_cargo or open_image,
				drag_item = if props.atoms and props.cargo_chip
					then function(item: cargo.Item): any?
						local spec = (props.cargo_chip :: (cargo.Item) -> ComposerAtoms.ChipSpec?)(item)
						if not spec then
							return nil
						end
						return { kind = "cargo_chip", spec = spec }
					end
					else nil,
				drag_preview = if props.atoms and props.cargo_chip
					then function(payload: any): Node
						return ComposerAtoms.chip_preview(if type(payload) == "table" and payload.spec then payload.spec.data else nil)
					end
					else nil,
				source = if group
					then function(item: cargo.Item): { [string]: any }?
						local radius = ui.theme.get("zeron.composer.chip.radius")
						return Lightbox.source(group, item.id, if type(radius) == "number" then radius else 0)
					end
					else nil,
			}
		)
	end

	local head: Node = ui.column {
		on_resize = function(size: Size)
			local v = if has_cargo() or asking() then size.h else 0
			if math.abs(head_h_seen:peek() - v) >= 0.5 then
				head_h_seen:set(v)
			end
		end,
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		w_full = true,
		ui.presence(function(): string?
			local q = question()
			if q then
				return `question:{q.text}:{q.page or 1}:{if q.multi then 1 else 0}`
			elseif approval() then
				return "approval"
			end
			return nil
		end, function(key: string): Node
			local kind = string.match(key, "^(%a+)")
			if kind == "question" then
				local q = question() :: ask.Question
				return ask.Question {
					question = q,
					chosen = props.chosen or ui.use_state({} :: { [string]: boolean }),
					on_pick = props.on_pick,
					on_close = props.on_close_question,
					closes_on_escape = function()
						return (q.page or 1) <= 1 and not can_answer()
					end,
				}
			end
			return ask.Approval { approval = approval() :: ask.Approval }
		end, {
			w_full = true,
			enter = motion.timed({ opacity = { 0, 1 } }, "base", "enter"),
			exit = motion.timed({ opacity = 0 }, "fast"),
		}),
		cargo_strip,
	}

	local function placeholder(): string
		if question() then
			return locale.s(if picked() > 0 then "ds.composer.placeholder.answer_picked" else "ds.composer.placeholder.answer")
		elseif approval() then
			return locale.s("ds.composer.placeholder.instead")
		end
		local own = props.placeholder :: any
		if own == nil then
			return locale.s("ds.composer.placeholder.default")
		end
		return if type(own) == "string" then own else own:get()
	end

	local function to_draft()
		local el = field:peek()
		if el then
			el:focus()
			local n = #value:peek()
			el:set_selection_bytes(n, n)
		end
	end

	local hovered_atom: any = nil
	local drag_restore_sel: { number }? = nil
	local drop_restore_sel: { number }? = nil
	local function accepts_chip_drop(payload: any): boolean
		return props.atoms ~= nil
			and type(payload) == "table"
			and (payload.kind == "composer_atom" or payload.kind == "cargo_chip")
	end
	local function on_chip_drag_over(_payload: any, p: any)
		local el = field:peek()
		if not el then
			return
		end
		if drop_restore_sel == nil then
			local a, b = el:selection_bytes()
			if a ~= nil and b ~= nil then
				drop_restore_sel = { a, b }
			end
		end
		local at = ui.editor.offset_at(el, p.x, p.y)
		if at ~= nil then
			local atoms_state = props.atoms
			if atoms_state then
				at = ComposerAtoms.snap_byte(value:peek(), atoms_state:peek(), at)
			end
			el:focus()
			el:set_selection_bytes(at, at)
		end
	end
	local function on_chip_drag_leave()
		local sel = drop_restore_sel
		drop_restore_sel = nil
		local el = field:peek()
		if sel and el then
			el:set_selection_bytes(sel[1], sel[2])
		end
	end
	local function on_chip_drop(payload: any, p: any)
		drop_restore_sel = nil
		drag_restore_sel = nil
		local atoms_state = props.atoms
		if not atoms_state or type(payload) ~= "table" then
			return
		end
		local el = field:peek()
		local at = if el and p then ui.editor.offset_at(el, p.x, p.y) else nil
		if at == nil then
			at = #value:peek()
		end
		if payload.kind == "composer_atom" and type(payload.id) == "string" then
			ComposerAtoms.move_atom(el, value, atoms_state, payload.id, at)
		elseif payload.kind == "cargo_chip" and type(payload.spec) == "table" then
			local after = ComposerAtoms.insert_at(el, value, atoms_state, at, at, payload.spec, true)
			if el then
				el:focus()
				el:set_selection_bytes(after, after)
			end
		end
	end

	local surface = ui.div {
		ref = pill,
		on_resize = measure(pill_w, "w"),
		relative = true,
		w_full = true,
		h = presented(function(g) return g.height end),
		overflow = "hidden",
		rounded = "$zeron.composer.radius",
		border = Layout.BORDER,
		border_color = "transparent",
		-- (Neither `on_files` nor its overlay: files are what's around it to
		-- take, the drop going on up to it.)
		on_file_hover = if props.on_files or props.drop_overlay ~= false
			then function(inside: boolean)
				dropping:set(inside)
			end
			else nil,
		on_file_drop = if props.on_files or props.drop_overlay ~= false
			then function(files: { any })
				dropping:set(false)
				if props.on_files then
					props.on_files(files)
				end
			end
			else nil,
		drop_when = if props.atoms then accepts_chip_drop else nil,
		on_drag_over = if props.atoms then on_chip_drag_over else nil,
		on_drag_leave = if props.atoms then on_chip_drag_leave else nil,
		on_drop = if props.atoms then on_chip_drop else nil,
		ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			cursor = "text",
			focus_on_press = false,
			on_press = to_draft,
		},
		ui.div {
			absolute = true, left = 0, right = 0, top = 0,
			h = presented(function(g) return g.header_height end),
			overflow = "hidden",
			head,
		},
		ui.div {
			absolute = true,
			left = presented(function(g) return g.text.left end),
			right = presented(function(g) return g.text.right end),
			top = presented(function(g) return g.text.top end),
			h = presented(function(g) return g.text.height end),
			overflow = "hidden",
			ui.textarea(EditorMenu.on({
				ref = field,
				value = value,
				atoms = props.atoms,
				atom_style = if props.atoms
					then { bg = "$zeron.chip.bg", color = "$text.primary", padding = { 2, 7, 2.4 }, radius = 5 }
					else nil,
				on_atom_hover = if props.atoms
					then function(atom: any)
						hovered_atom = atom
					end
					else nil,
				on_atom_press = if props.atoms
					then function(atom: any)
						if atom then
							hovered_atom = atom
						end
						return true
					end
					else nil,
				on_drag = if props.atoms
					then function()
						if not hovered_atom then
							return nil
						end
						local el = field:peek()
						if el then
							local a, b = el:selection_bytes()
							if a ~= nil and b ~= nil then
								drag_restore_sel = { a, b }
							end
						end
						return {
							kind = "composer_atom",
							id = hovered_atom.id,
							data = hovered_atom.data,
							style = hovered_atom.style,
						}
					end
					else nil,
				drag_preview = if props.atoms
					then function(payload: any): Node
						return ComposerAtoms.chip_preview(if type(payload) == "table" then payload.data else nil)
					end
					else nil,
				drag_preview_anchor = if props.atoms then { 0.5, 0.5 } else nil,
				drag_preview_offset = if props.atoms then { 0, -4 } else nil,
				on_drag_end = if props.atoms
					then function(_payload: any, accepted: boolean?)
						local sel = drag_restore_sel
						drag_restore_sel = nil
						if not accepted and sel then
							local el = field:peek()
							if el then
								el:set_selection_bytes(sel[1], sel[2])
							end
						end
					end
					else nil,
				drop_when = if props.atoms then accepts_chip_drop else nil,
				on_drag_over = if props.atoms then on_chip_drag_over else nil,
				on_drag_leave = if props.atoms then on_chip_drag_leave else nil,
				on_drop = if props.atoms then on_chip_drop else nil,
				label = locale.t("ds.composer.message"),
				placeholder = placeholder,
				placeholder_color = "$text.tertiary",
				read_only = disabled,
				absolute = true,
				left = 0,
				top = 0,
				w = function(): Length
					return editor_width:get()
				end,
				h = function(): number
					return editor_height:get()
				end,
				px = 0,
				py = 0,
				border = 0,
				rounded = 0,
				bg = "transparent",
				focus = { border = 0, outline = 0 },
				wrap = true,
				text_size = "$zeron.composer.text",
				line_height = "$zeron.composer.line",
				color = "$text.primary",
				caret_color = "$zeron.composer.caret",
				caret_width = ui.theme.get("zeron.composer.caret_width"),
				highlight = mentions.highlight,
				active_descendant = m.descendant,
				on_caret = if spoken
					then function(line, column, anchor, focus)
						m.on_caret(line, column, anchor, focus)
						spoken.on_caret()
					end
					else m.on_caret,
				on_change = if spoken then spoken.on_change else nil,
				on_focus = function()
					m.on_focus(true)
					if spoken and spoken.on_focus then
						spoken.on_focus()
					end
					if props.on_field_focus then
						props.on_field_focus(true)
					end
				end,
				on_blur = function()
					m.on_focus(false)
					if spoken and spoken.on_blur then
						spoken.on_blur()
					end
					if props.on_field_focus then
						props.on_field_focus(false)
					end
				end,
				on_key_up = if spoken then spoken.on_key_up else nil,
				on_paste = function(e)
					if e.files and #e.files > 0 and props.on_files then
						props.on_files(e.files)
						return true
					end
					if e.text and props.on_paste_text then
						return props.on_paste_text(e.text)
					end
					if e.text == nil and props.on_paste_image then
						return props.on_paste_image()
					end
					return false
				end,
				on_key = function(e)
					if spoken and spoken.on_key and spoken.on_key(e) then
						return true
					end
					if dictating() and e.key == "Escape" then
						if props.on_cancel_dictation then
							props.on_cancel_dictation()
						end
						return true
					end
					if m.keys(e) then
						return true
					end
					local q = question()
					if q then
						local d = string.match(e.key, "^(%d)$")
						if d and not has_text() and not e.cmd and not e.ctrl and not e.alt then
							local o = q.options[tonumber(d) :: number]
							if o and props.on_pick then
								props.on_pick(o.value)
							end
							return true
						end
						if e.key == "Escape" then
							if (q.page or 1) > 1 and props.on_back then
								props.on_back()
							elseif not can_answer() and props.on_close_question then
								props.on_close_question()
							end
							return true
						end
					end
					if e.key == "Escape" and not e.shift and not e.cmd and not e.alt then
						if props.on_escape and props.on_escape() then
							return true
						end
						local el = field:peek()
						if el then
							el:blur()
							-- (A blur asked for is told to no one: said here.)
							if props.on_field_focus then
								props.on_field_focus(false)
							end
							return true
						end
						return false
					end
					local enter_breaks = props.send_with ~= nil and props.send_with() == "mod_enter" and not e.cmd
					if e.key == "Enter" and not e.shift and not enter_breaks then
						if e.cmd and not has_text() and not has_cargo() and props.queue and props.on_queue_send then
							local list = props.queue:peek()
							local newest = list[#list]
							if newest then
								props.on_queue_send(newest.id)
								return true
							end
						end
						if stopping() then
							return true
						end
						send()
						return true
					end
					if e.key == "Enter" and (e.shift or enter_breaks) then
						local el = field:peek()
						if el then
							local a, b = el:selection_bytes()
							local from, to, text = nil, nil, nil
							if a and b then
								from, to, text = markdown.newline(value:peek(), a, b)
							end
							if from and to and text then
								el:set_selection_bytes(from, to)
								el:replace_selection(text)
								return true
							end
						end
					end
					return false
				end,
			}, { takes_paste = props.on_paste_image ~= nil or props.on_files ~= nil })),
		},
		ui.div {
			absolute = true,
			left = presented(function(g) return g.controls.leading.left end),
			bottom = presented(function(g) return g.controls.leading.bottom end),
			ui.show(function()
				return not asking()
			end, attach),
		},
		voice_track(),
		ui.row {
			on_resize = measure(trailing_seen, "w"),
			absolute = true,
			right = presented(function(g) return g.controls.trailing.right end),
			bottom = presented(function(g) return g.controls.trailing.bottom end),
			h = presented(function(g) return g.controls.trailing.height end),
			items = "center",
			gap = "$space.2",
			ui.show(asking, ask_controls()),
			ui.show(function()
				return not asking()
			end, ui.row {
				items = "center",
				gap = "$space.2",
				if spoken then spoken.mic() else mic,
				ui.show(stopping, stop_button),
				ui.show(function()
					return not stopping()
				end, send_button),
			}),
		},
		if props.drop_overlay ~= false
			then DropOverlay {
				shown = function(): boolean
					return dropping:get()
				end,
			}
			else nil,
	}

	local footer: Node? = nil
	local footer_on_tray: (() -> boolean)? = nil
	do
		local left: { Child } = {}
		local over_art = props.over_art
		local function on_tray(): boolean
			return over_art ~= nil and over_art()
		end
		footer_on_tray = on_tray
		if access then
			table.insert(left, ui.div { on_resize = measure(access_w, "w"), shrink = 0, hook = false, access })
		end
		if props.branch then
			local checkout = props.checkout
			local picker_corridor = if checkout or props.device or props.project then Menu.corridor() else nil
			local function head_node(): Node?
				return if picker_corridor
					then work_in(
						picker_corridor,
						props.project,
						props.projects :: any,
						props.on_new_project,
						checkout,
						props.device,
						props.devices :: any,
						props.machine,
						props.machines :: any,
						props.reach,
						props.reach_default
					)
					else nil
			end
			local project = props.project
			local function in_project(): boolean
				return project == nil or project:get() ~= NO_PROJECT
			end
			local chosen_project_state = ui.computed(function(): Project?
				if not project or not props.projects or not in_project() then
					return nil
				end
				local v = project:get()
				for _, pr in list_of(props.projects) :: { Project } do
					if pr.value == v then
						return pr
					end
				end
				return nil
			end)
			local function chosen_project(): Project?
				return chosen_project_state:get()
			end
			local branch_state = props.branch :: State<string?>
			local branch_name_state = ui.computed(function(): string
				local v = branch_state:get()
				for _, item in list_of(props.branches) :: { Dropdown.Item } do
					if item.value == v then
						return item.label
					end
				end
				return v or locale.s("ds.composer.branch.no_ref")
			end)
			local function branch_name(): string
				return branch_name_state:get()
			end
			local function runs_in(): Icon.Name?
				if on_cloud(props.device, props.devices) then
					return "cloud"
				end
				local chosen = chosen_project()
				if chosen and chosen.plain then
					return nil
				end
				return if checkout and checkout:get() == "local" then nil else "worktree"
			end
			local function folded(): boolean
				return left_fold(fold:get()) >= 3
			end
			local chosen_device_state = ui.computed(function(): string?
				if not props.device or not props.devices then
					return nil
				end
				local v = props.device:get()
				for _, d in list_of(props.devices) :: { Device } do
					if d.value == v then
						return d.label
					end
				end
				return nil
			end)
			local function chosen_device(): string?
				return chosen_device_state:get()
			end
			local function chosen_size(): { string }
				if not props.device or not props.devices or not props.machine or not props.machines then
					return {}
				end
				local v = props.device:get()
				for _, d in list_of(props.devices) :: { Device } do
					if d.value == v and d.cloud then
						local m = props.machine:get()
						for _, item in list_of(props.machines) :: { Dropdown.Item } do
							if item.value == m then
								return { item.label }
							end
						end
					end
				end
				return {}
			end
			local function chip(menu: Dropdown.Menu, label: Message | () -> string, place: Place): Node
				return ui.button {
					ref = menu.ref,
					label = label :: any,
					h = CHIP_H,
					px = "$zeron.space.tight",
					gap = "$zeron.space.tight",
					items = "center",
					min_w = 0,
					rounded = CHIP_RADIUS,
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
					bg = function(): string
						return if menu.open:get() then "$hover" else "transparent"
					end,
					color = "$text.tertiary",
					hover = control.wash("$text.secondary"),
					active = { bg = "$pressed", color = "$text.secondary" },
					on_click = menu.toggle,
					table.unpack(place_line(place)),
				}
			end
			local place_showing = ui.use_state(false)
			local place_side = menu_side("place", place_showing)
			local picker = ui.presence(place_side, function(at: string): Node
				return Dropdown {
				value = props.branch,
				label = locale.t("ds.composer.branch.label") :: any,
				search = locale.s("ds.composer.branch.search"),
				items = (props.branches or {}) :: any,
				empty = props.branches_empty,
				list_when = in_project,
				width = 280,
				corridor = picker_corridor,
				head = head_node(),
				placement = { side = at, align = "start", offset = MENU_GAP },
				fit = true,
				on_height = menu_height("place"),
				showing = place_showing,
				trigger = function(menu: Dropdown.Menu): Node
					return chip(menu, locale.t("ds.composer.branch.label"), {
						device = chosen_device,
						size = chosen_size,
						project = chosen_project,
						in_project = in_project,
						branch = branch_name,
						glyph = runs_in,
						folded = folded,
						on_measures = place_measures,
					})
				end,
				}
			end, { min_w = 0 })
			-- An existing chat's: where it works, said; its panel says so too
			-- (nothing there to change, as a chat can't move), but for what a
			-- Cloud chat's machine reaches.
			local fixed_raw = props.branch_fixed
			local fixed_state = if fixed_raw then ui.computed(fixed_raw) else nil
			local fixed: (() -> Fixed?)? = if fixed_state
				then function(): Fixed?
					return fixed_state:get()
				end
				else nil
			-- The fixed chip's line (built for each chip: a node lives in one
			-- place).
			local function fixed_place(f_of: () -> Fixed?): Place
				return {
					device = function(): string?
						local f = f_of()
						return if f then f.device else nil
					end,
					size = function(): { string }
						local f = f_of()
						return if f and f.size then f.size else {}
					end,
					project = function(): Project?
						local f = f_of()
						if f and f.project then
							return { value = f.project, label = f.project, hue = f.hue, src = f.src, emoji = f.emoji }
						end
						return nil
					end,
					in_project = function(): boolean
						return true
					end,
					branch = function(): string
						local f = f_of()
						return if f and f.name then f.name else locale.s("ds.composer.branch.no_ref")
					end,
					-- Where it runs off the branch: Cloud's machine (restarting
					-- on a size picked, a restart's), a worktree, or the
					-- project's own folder.
					glyph = function(): Icon.Name?
						local f = f_of()
						if f and f.cloud then
							return if f.restarting then "restart" else "cloud"
						end
						return if f and f.worktree then "worktree" else nil
					end,
					folded = folded,
					on_measures = place_measures,
				}
			end
			local function where_menu(f_of: () -> Fixed?): Node
				local where_corridor = Menu.corridor()
				return ui.presence(place_side, function(at: string): Node
					return Dropdown {
						value = ui.use_state(nil :: string?),
						label = locale.t("ds.composer.branch.label") :: any,
						items = {},
						search = false,
						list_when = function(): boolean
							return false
						end,
						width = 280,
						corridor = where_corridor,
						head = fixed_work_in(where_corridor, f_of, props.on_reach),
						placement = { side = at, align = "start", offset = MENU_GAP },
						fit = true,
						on_height = menu_height("place"),
						showing = place_showing,
						trigger = function(menu: Dropdown.Menu): Node
							return chip(menu, function(): string
								local f = f_of()
								return locale.s(
									"ds.composer.branch.fixed",
									{ name = if f and f.name then f.name else "" }
								)
							end, fixed_place(f_of))
						end,
					}
				end, { min_w = 0 })
			end
			local fm = props.fixed_machine
			local static: Node? = nil
			if fixed and fm then
				local fixed_fn = fixed :: () -> Fixed?
				local function on_cloud_fixed(): boolean
					local f = fixed_fn()
					return f ~= nil and f.cloud == true and #fm.items() > 0
				end
				local note = fm.note
				local machine_corridor = Menu.corridor()
				-- (The machine's menu stands where the place's would: its side,
				-- its height and its open state are the place's.)
				static = ui.show(
					on_cloud_fixed,
					ui.presence(place_side, function(at: string): Node
						return Dropdown {
							value = fm.value,
							items = fm.items :: any,
							on_choose = fm.on_choose,
							label = locale.t("ds.composer.machine.label") :: any,
							search = false,
							width = MACHINE_W,
							corridor = machine_corridor,
							head = ui.column {
								w_full = true,
								fixed_work_in(machine_corridor, fixed_fn, props.on_reach),
								machine_head(),
							},
							trailing_item = MACHINE_MORE.trailing,
							extra = if note
								then ui.row {
									w_full = true,
									px = "$space.2",
									py = "$space.1",
									Text {
										function(): string
											return (note :: () -> string?)() or ""
										end,
										style = "footnote",
										tone = "tertiary",
										wrap = true,
									},
								}
								else nil,
							extra_when = if note
								then function(): boolean
									return (note :: () -> string?)() ~= nil
								end
								else nil,
							placement = { side = at, align = "start", offset = MENU_GAP },
							fit = true,
							on_height = menu_height("place"),
							showing = place_showing,
							trigger = function(menu: Dropdown.Menu): Node
								return chip(menu, locale.t("ds.composer.machine.change"), fixed_place(fixed_fn))
							end,
						}
					end, { min_w = 0 }),
					where_menu(fixed_fn)
				)
			elseif fixed then
				static = where_menu(fixed)
			end
			table.insert(
				left,
				ui.row {
					on_resize = measure(where_w, "w"),
					min_w = 0,
					if static
						then ui.show(function(): boolean
							return (fixed :: any)() ~= nil
						end, static, picker)
						else picker,
				}
			)
		end
		-- (Not a roving toolbar: the model, the ring and Send are a Tab stop each.)
		footer = toolbar.Toolbar {
			roving = false,
			h = control.SCALE.xs,
			box = {
				id = props.toolbar_id,
				on_resize = measure(footer_w, "w"),
				relative = true,
				-- On the tray: a tight step under the pill and above the tray's
				-- foot (the pill's full control inset read too airy there), and
				-- the pill's controls' inset from its sides, lined up with + and
				-- Send.
				mt = function(): any
					return if on_tray() then `${TRAY_GAP}` else "$space.2"
				end :: any,
				mb = function(): any
					return if on_tray() then `${TRAY_GAP}` else 0
				end :: any,
				px = function(): any
					return if on_tray() then ui.raw(view_geometry:get().tray_inset, "the pill's controls' inset") else "$zeron.space.snug"
				end :: any,
			},
			-- Its blank room, between and beside its controls: the draft's,
			-- as the pill's is.
			ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				focus_on_press = false,
				on_press = to_draft,
			},
			ui.row {
				hook = "chat.composer.toolbar.start",
				pointer_events = "none",
				gap = "$space.1",
				items = "center",
				min_w = 0,
				grow = 1,
				overflow = "hidden",
				table.unpack(left),
			},
			ui.row {
				hook = "chat.composer.toolbar.end",
				pointer_events = "none",
				on_resize = measure(right_w, "w"),
				items = "center",
				shrink = 0,
				ui.row { on_resize = measure(model_w, "w"), items = "center", shrink = 0, model },
				if props.usage
					then ui.show(function(): boolean
						local u = (props.usage :: () -> Usage?)()
						return u ~= nil and u.window ~= nil and u.window > 0
					end, ring(0, props.usage, side))
					elseif props.context then ring(props.context, nil, side)
					else nil,
			},
		}
	end

	local trays: Node? = nil
	local tray_pill: Node? = nil
	local NOTICE = "\0notice"
	local alerts: any = props.alerts
	if props.notice then
		local notice = props.notice
		alerts = ui.computed(function(): { dock.Alert }
			local out: { dock.Alert } = {}
			local n = notice:get()
			if n then
				local tone: dock.AlertTone = if n.tone == "danger" then "danger" elseif n.tone == "warning" then "warning" else "info"
				table.insert(out, {
					id = NOTICE,
					tone = tone,
					title = n.text,
					action = n.action,
					spinner = n.spinner,
					dismissable = n.dismissable == true,
					quiet = n.quiet == true,
				})
			end
			if props.alerts then
				for _, x in props.alerts:get() do
					table.insert(out, x)
				end
			end
			return out
		end)
	end
	if props.queue or props.todos or props.tasks or alerts then
		trays, tray_pill = dock.parts {
			queue = props.queue,
			can_steer = props.can_steer,
			turn_running = props.turn_running,
			on_queue_send = props.on_queue_send,
			on_queue_edit = props.on_queue_edit,
			on_queue_remove = props.on_queue_remove,
			on_queue_reorder = props.on_queue_reorder,
			on_queue_save = props.on_queue_save,
			on_queue_cancel = props.on_queue_cancel,
			held = props.held,
			on_held_action = props.on_held_action,
			todos = props.todos,
			live = function()
				return running ~= nil and running:get()
			end,
			on_dismiss_todos = props.on_dismiss_todos,
			tasks = props.tasks,
			on_stop_task = props.on_stop_task,
			on_stop_all = props.on_stop_all,
			on_open_task = props.on_open_task,
			on_answer_task = props.on_answer_task,
			open = props.tray,
			narrow = narrow,
			aside = props.aside,
			alerts = alerts,
			on_alert_action = function(id: string)
				if id == NOTICE then
					if props.on_notice_action then
						props.on_notice_action()
					end
				elseif props.on_alert_action then
					props.on_alert_action(id)
				end
			end,
			on_dismiss_alert = function(id: string)
				if id == NOTICE then
					if props.on_dismiss_notice then
						props.on_dismiss_notice()
					end
				elseif props.on_dismiss_alert then
					props.on_dismiss_alert(id)
				end
			end,
			on_pill_width = props.on_pill_width,
		}
	end

	local footer_size, deck_size, outer_size = ui.ref(), ui.ref(), ui.ref()
	local body = ui.column {
		w_full = true,
		relative = true,
		opacity = function(): number
			return if disabled() then (ui.theme.get("zeron.disabled") :: number) else 1
		end,
		ui.presence(function(): string?
			return if footer_on_tray and footer_on_tray() then "tray" else nil
		end, function(): Node
			return ui.div {
				class = "composer-tray",
				absolute = true,
				left = 0,
				right = 0,
				bottom = 0,
				h = tray_h,
				pointer_events = "none",
				rounded = "$zeron.composer.tray.radius",
				rounded_tl = 0,
				rounded_tr = 0,
				bg = material.pick("$zeron.composer.tint", "$zeron.composer.solid"),
				-- (Zeron's MENU_BLUR, the menus' token.)
				backdrop_blur = material.frosted_blur(),
			}
		end, {
			absolute = true,
			left = 0,
			right = 0,
			bottom = 0,
			h = tray_h,
			pointer_events = "none",
			enter = motion.timed({ opacity = { 0, 1 } }, "slow", "enter"),
			exit = motion.timed({ opacity = 0 }, "base"),
		}),
		ui.column {
			ref = frame_ref,
			w_full = true,
			shrink = 0,
			relative = true,
			ui.div {
				absolute = true,
				left = 0,
				right = 0,
				-- (Up round the command tray as it opens, the pill staying put.)
				top = motion.tween(ui.computed(function(): number
					return -m.tray_h:get()
				end), { duration = motion.STEPS.slow, ease = motion.CURVES.enter }),
				bottom = 0,
				pointer_events = "none",
				rounded = "$zeron.composer.radius",
				border = control.HAIRLINE,
				border_color = "$zeron.composer.edge",
				bg = material.pick("$zeron.composer.tint", "$zeron.composer.solid"),
				backdrop_blur = material.frosted_blur(),
				shadow = material.pick("$zeron.composer.rest", "$zeron.composer.shadow"),
			},
			m.tray(),
			ui.column { ref = deck_size, w_full = true, shrink = 0, trays },
			surface,
		},
		ui.column { ref = footer_size, w_full = true, shrink = 0, footer },
		if tray_pill
			then ui.row {
				absolute = true,
				left = 0,
				right = 0,
				justify = "center",
				top = -(dock.PILL_H + dock.PILL_GAP),
				h = dock.PILL_H,
				pointer_events = "none",
				-- (The command tray stands where it floats.)
				hidden = m.open,
				tray_pill,
			}
			else nil,
	}

	if props.on_sizes then
		local on_sizes = props.on_sizes
		local rest = ui.computed(function(): number
			local _ = ui.theme.current:get()
			return Layout.calculate({
				width = pill_w:peek(), sample = nil, trailing_width = trailing_seen:get(),
				control_corner = control.nest("$zeron.composer.radius", Layout.BORDER),
				header_height = 0, header_gap = 0, expanded = read(props.expanded) == true,
				cargo = false, asking = false, dictating = false, multiline = false,
			}, false).height
		end)
		local ready = ui.computed(function(): boolean
			return settlement:get().status == "ready"
		end)
		local target_h = ui.computed(function(): number
			return target_geometry:get().height
		end)
		local last: Sizes? = nil
		ui.effect(function()
			local footer_h, deck_h, actual = footer_size.height, deck_size.height, outer_size.height
			local context = if props.snap then props.snap:get() else 0
			if footer_h == nil or deck_h == nil or not actual or actual <= 0 then
				return
			end
			local sizes: Sizes = { rest = rest:get() + footer_h + deck_h, target = target_h:get() + footer_h + deck_h,
				presented = actual, active = transition.active:get(), ready = ready:get(),
				settling = transition.settling:get(), context = context }
			local was = last
			if was and was.rest == sizes.rest and was.target == sizes.target and was.presented == sizes.presented
				and was.active == sizes.active and was.ready == sizes.ready and was.settling == sizes.settling
				and was.context == sizes.context then
				return
			end
			last = sizes
			on_sizes(sizes)
		end)
	end

	return ui.column {
		ref = outer_size,
		w_full = true,
		gap = 0,
		body,
		if cargo_lightbox then Lightbox.Host() else nil,
	}
end)
