local Button = require("@self/button")
local control = require("@self/control")
local Icon = require("@self/icon")
local Steps = require("@self/steps")
local Text = require("@self/text")
local FadeText = require("@self/fade_text")
local material = require("@self/material")
local look = require("@self/look")
local locale = require("@self/locale")

local M = {}

M.TITLEBAR = 40
local FOOTER = 72
local HEADER, HEADER_GAP = 20, 28
local LEAD = 12
M.TITLE_TOP = M.TITLEBAR + HEADER + HEADER_GAP + LEAD

export type FrameSteps = { count: () -> number, current: () -> number? }
export type FrameProps = { opaque: (() -> boolean)?, steps: FrameSteps?, [number]: Child }

local function frame_steps(s: FrameSteps): Node
	local shown = ui.computed(function(): number
		return if s.current() then 1 else 0
	end)
	return ui.row {
		absolute = true,
		left = 0,
		right = 0,
		top = M.TITLEBAR,
		h = HEADER,
		items = "center",
		justify = "center",
		pointer_events = "none",
		opacity = ui.tween(shown, { from = 0, to = 1, duration = 200 }),
		Steps {
			count = s.count,
			current = function()
				return s.current() or 0
			end,
		},
	}
end

function M.Frame(props: FrameProps): Node
	local kids: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(kids, c)
	end
	local opaque = props.opaque
	local frosted = ui.computed(function(): number
		local held = if opaque then opaque() else false
		return if material.see_through() and not held then 1 else 0
	end)
	return ui.column {
		id = "onboarding",
		w_full = true,
		h_full = true,
		relative = true,
		theme = function()
			return look.theme()
		end,
		bg = ui.tween(frosted, { from = "$zeron.window", to = "$background", duration = 320, ease = "outQuad" }),
		table.unpack(kids),
		ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			h = M.TITLEBAR,
			window_drag = true,
		},
		if props.steps then frame_steps(props.steps) else nil,
	}
end

export type Forward = {
	label: string | Message | () -> string,
	on_click: (() -> ())?,
	disabled: (boolean | () -> boolean)?,
	choices: ({ string } | () -> { string })?,
	choice: (() -> number)?,
	max_w: number?,
}

export type StepProps = {
	step: number?,
	count: number?,
	back: Node?,
	lead: Node?,
	aside: Node?,
	continue: Forward?,
	note: Node?,
	center: boolean?,
	middle: Node?,
	top: boolean?,
	[number]: Child,
}

local function footer(props: StepProps): Node
	local left = ui.row {
		gap = "$space.4",
		items = "center",
		props.back,
		props.lead,
		props.note,
	}
	local right = ui.row {
		gap = "$space.2",
		items = "center",
		props.aside,
		if props.continue then M.Forward(props.continue) else nil,
	}
	return ui.row {
		h = FOOTER,
		shrink = 0,
		px = "$space.6",
		items = "center",
		justify = "between",
		relative = true,
		left,
		if props.middle
			then ui.row {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				items = "center",
				justify = "center",
				pointer_events = "none",
				ui.div { pointer_events = "auto", props.middle },
			}
			else nil,
		right,
	}
end

function M.Step(props: StepProps): Node
	local kids: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(kids, c)
	end
	local step = props.step
	local header = ui.row {
		id = "steps",
		w_full = true,
		h = HEADER,
		shrink = 0,
		mb = ui.raw(HEADER_GAP, "the real frame's room under its header slot"),
		items = "center",
		justify = "center",
		if step
			then Steps {
				count = props.count or 3,
				current = function()
					return step
				end,
			}
			else nil,
	}
	local footer = footer(props)
	local screen: Node
	if props.top then
		screen = ui.scroll {
			w_full = true,
			grow = 1,
			min_h = 0,
			fade = { 16, 16 },
			fade_overflow = true,
			ui.column {
				w_full = true,
				items = "center",
				px = "$space.6",
				pb = "$space.4",
				table.unpack(kids),
			},
		}
	else
		screen = ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			items = "center",
			justify = if props.center then "center" else "start",
			pt = if props.center then nil else ui.raw(LEAD, "where every step's title starts"),
			px = "$space.6",
			table.unpack(kids),
		}
	end
	return ui.column {
		w_full = true,
		h_full = true,
		relative = true,
		ui.div { h = M.TITLEBAR, w_full = true, shrink = 0 },
		header,
		screen,
		footer,
	}
end

export type ScrollStepProps = Merge<StepProps, { form: FormProps, place: string? }>

local LOAD = tostring({})
local kept_titles = ui.state("onboarding_frame_kept_titles", {} :: { [string]: any })
local RELOAD_WITHIN = 2000

local FOOT = 12
local TOP_FADE, FOOT_FADE = 32, 40
local TITLE_OUT, DRIFT = 32, 6
local SMALL_FROM, SMALL_IN = 28, 16

local ScrollStep = ui.component(function(props: ScrollStepProps): Node
	local kids: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(kids, c)
	end
	local step = props.step
	local key = if props.place then `{props.place}:{step or 0}` else nil
	local was = if key then kept_titles:peek()[key] else nil
	local reloaded = was ~= nil and was.load ~= LOAD and ui.now() - was.left < RELOAD_WITHIN
	local room = ui.use_state(if reloaded then was.room else 0)
	local tall = ui.use_state(if reloaded then was.tall else 0)
	local lifted = ui.computed(function(): boolean
		return tall:get() > room:get() + 0.5
	end)
	local settled = ui.use_state(false)
	if key then
		ui.on_cleanup(function()
			local all = table.clone(kept_titles:peek())
			all[key :: string] = { room = room:peek(), tall = tall:peek(), settled = settled:peek(), load = LOAD, left = ui.now() }
			kept_titles:set(all)
		end)
	end
	local function lifted_now(): boolean
		return lifted:get() and settled:get()
	end
	local els: { [string]: Element? } = {}
	local armed = false
	local runs: { any }? = nil
	local placed = false
	local function at_top()
		if not (reloaded and runs) or placed then
			return
		end
		placed = true
		for _, a in runs :: { any } do
			a:seek(0.01)
		end
		settled:set(was.settled == true)
	end
	local function mounted(key: string): (el: Element) -> ()
		return function(el: Element)
			els[key] = el
			local big_el, small_el, out_el, in_el = els.big, els.small, els.out, els["in"]
			if armed or not (els.scroll and big_el and small_el and out_el and in_el) then
				return
			end
			armed = true
			local function over(run: Element): ScrollObserver
				return anime.onScroll { target = run, enter = "start start", leave = "start end", sync = true }
			end
			local big = anime.animate(big_el, {
				y = { from = 0, to = -(TITLE_OUT + DRIFT), ease = "linear" },
				opacity = { from = 1, to = 0, ease = "inOutSine" },
				scale = { from = 1, to = 0.98, ease = "linear" },
				duration = 1000,
				autoplay = over(out_el),
			})
			local small = anime.animate(small_el, {
				opacity = { 0, 1 },
				y = { 4, 0 },
				duration = 1000,
				ease = "inOutSine",
				autoplay = over(in_el),
			})
			runs = { big, small }
			ui.after(60, function()
				for _, a in { big, small } do
					a:seek(0.01)
				end
				ui.after(0, function()
					settled:set(true)
				end)
			end)
		end
	end
	local form: { [any]: any } = table.clone(props.form :: any)
	form.title_hidden = lifted_now
	for _, k in kids do
		table.insert(form, k)
	end
	local measure = props.form.measure
		or ui.theme.get(if props.form.wide then "zeron.form.list" else "zeron.form.measure") :: number?
	local top = ui.column {
		w_full = true,
		shrink = 0,
		ui.row {
			id = "steps",
			w_full = true,
			h = HEADER,
			shrink = 0,
			items = "center",
			justify = "center",
			if step
				then Steps {
					count = props.count or 3,
					current = function()
						return step
					end,
				}
				else nil,
		},
		ui.row {
			w_full = true,
			h = ui.raw(HEADER_GAP, "the real frame's room under its header slot"),
			shrink = 0,
			px = "$space.6",
			items = "center",
			justify = "center",
			ui.div {
				id = "scroll_title",
				on_mount = mounted("small"),
				on_resize = function()
					at_top()
				end,
				opacity = 0,
				invisible = function(): boolean
					return not settled:get()
				end,
				aria_hidden = true,
				min_w = 0,
				ui.text {
					props.form.title,
					text_size = "$font.size.md",
					line_height = "$font.line.md",
					weight = "$font.weight.medium",
					color = "$text.primary",
				},
			},
		},
	}
	local screen = ui.scroll {
		id = "scroll_step",
		on_mount = mounted("scroll"),
		on_resize = function(size: { w: number, h: number })
			if math.abs(room:peek() - size.h) >= 0.5 then
				room:set(size.h)
			end
			at_top()
		end,
		w_full = true,
		grow = 1,
		min_h = 0,
		fade = { TOP_FADE, FOOT_FADE },
		fade_overflow = true,
		ui.column {
			w_full = true,
			min_h = function(): number
				return room:get()
			end,
			relative = true,
			items = "center",
			justify = "start",
			px = "$space.6",
			ui.column {
				w_full = true,
				items = "center",
				on_resize = function(size: { w: number, h: number })
					if math.abs(tall:peek() - size.h) >= 0.5 then
						tall:set(size.h)
					end
				end,
				ui.div { on_mount = mounted("out"), absolute = true, top = 0, left = 0, w = 1, h = TITLE_OUT, aria_hidden = true },
				ui.div { on_mount = mounted("in"), absolute = true, top = SMALL_FROM, left = 0, w = 1, h = SMALL_IN, aria_hidden = true },
				ui.div { w = 1, h = LEAD, shrink = 0 },
				M.Form(form :: any),
				ui.div { w = 1, h = FOOT, shrink = 0 },
			},
		},
	}
	local big = ui.row {
		absolute = true,
		top = ui.raw(HEADER + HEADER_GAP + LEAD, "the dots, their room and the lead: where the title rests"),
		left = 0,
		right = 0,
		px = "$space.6",
		justify = "center",
		pointer_events = "none",
		aria_hidden = true,
		invisible = function(): boolean
			return not lifted_now()
		end,
		ui.column {
			w_full = true,
			max_w = measure,
			items = "center",
			ui.div {
				on_mount = mounted("big"),
				Text { props.form.title, style = "title", align = "center", wrap = true },
			},
		},
	}
	return ui.column {
		w_full = true,
		h_full = true,
		ui.div { h = M.TITLEBAR, w_full = true, shrink = 0 },
		ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			relative = true,
			top,
			screen,
			big,
		},
		footer(props),
	}
end)

function M.ScrollStep(props: ScrollStepProps): Node
	return ScrollStep(props)
end

function M.Forward(props: Forward): Node
	local given, choice = props.choices, props.choice
	if given and choice then
		local function choices(): { string }
			return if type(given) == "function" then given() else given
		end
		local places = ui.computed(function(): { number }
			local out: { number } = {}
			for i = 1, #choices() do
				table.insert(out, i)
			end
			return out
		end)
		local stack = ui.each(places, function(i: number): Node
			return ui.div {
				col_start = 1,
				row_start = 1,
				min_w = 0,
				opacity = function()
					return if choice() == i then 1 else 0
				end,
				aria_hidden = true,
				FadeText {
					function(): string
						return control.text(choices()[i]) or ""
					end,
					text_size = "$font.size.md",
					line_height = "$font.line.md",
					weight = "$font.weight.medium",
				},
			}
		end, {
			key = function(i: number): number
				return i
			end,
			grid = true,
			cols = 1,
			content = "center",
			min_w = 0,
			shrink = 1,
		})
		return Button {
			label = function()
				return control.text(choices()[choice()]) or ""
			end,
			tone = "secondary",
			shape = "pill",
			px = "$space.4",
			max_w = props.max_w,
			disabled = props.disabled,
			on_click = props.on_click,
			stack,
			Icon { name = "arrow-right", size = 16 },
		}
	end
	return Button {
		props.label,
		tone = "secondary",
		shape = "pill",
		px = "$space.4",
		disabled = props.disabled,
		on_click = props.on_click,
		Icon { name = "arrow-right", size = 16 },
	}
end

export type WayIn = Forward & { id: string?, size: ("md" | "lg")? }

local FOCUS = table.clone(control.ring)
FOCUS.border = nil

local WayInPill = ui.component(function(props: WayIn): Node
	local size: control.Size = props.size or "md"
	local pressed = ui.use_state(0)
	return Button {
		props.label,
		id = props.id,
		tone = "secondary",
		size = size,
		shape = "pill",
		px = if size == "lg" then "$space.5" else "$space.4",
		bg = "$zeron.scene.pill.tint",
		color = "$zeron.scene.pill.ink",
		hover = { bg = "$zeron.scene.pill.hover" },
		active = { bg = "$zeron.scene.pill.active" },
		border = 1,
		border_color = "$zeron.scene.pill.edge",
		focus = FOCUS,
		scale = ui.spring(pressed, { from = 1, to = 0.98, stiffness = 520, damping = 30 }),
		disabled = props.disabled,
		on_click = props.on_click,
		on_press = function()
			pressed:set(1)
			ui.after(140, function()
				pressed:set(0)
			end)
		end,
		Icon { name = "arrow-right", size = control.ICON[size] },
	}
end)

function M.WayIn(props: WayIn): Node
	return WayInPill(props)
end

export type Quiet = {
	label: string | Message | () -> string,
	on_click: (() -> ())?,
	disabled: (boolean | () -> boolean)?,
}

function M.Quiet(props: Quiet): Node
	return Button {
		props.label,
		tone = "ghost",
		shape = "pill",
		px = "$space.4",
		disabled = props.disabled,
		on_click = props.on_click,
	}
end

function M.Back(props: { on_click: (() -> ())? }): Node
	return Button {
		Icon { name = "arrow-left", size = 16 },
		locale.t("common.back"),
		tone = "ghost",
		shape = "pill",
		px = "$space.4",
		on_click = props.on_click,
	}
end

M.LIST_MEASURE = 560

function M.Fact(props: { label: string | Message, value: string | Message | () -> string }): Node
	return ui.row {
		w_full = true,
		px = "$space.4",
		py = "$space.3",
		gap = "$space.4",
		items = "center",
		justify = "between",
		ui.text { props.label, shrink = 0, text_size = "$font.size.md", line_height = "$font.line.md", color = "$text.secondary" },
		FadeText { props.value, text_size = "$font.size.md", line_height = "$font.line.md", color = "$text.primary" },
	}
end

export type FormProps = {
	title: string | Message | () -> string,
	body: (string | Message | () -> string)?,
	tone: (string | () -> string)?,
	wide: boolean?,
	measure: number?,
	title_hidden: (() -> boolean)?,
	[number]: Child,
}

function M.Form(props: FormProps): Node
	local kids: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(kids, c)
	end
	return ui.column {
		w_full = true,
		max_w = props.measure or ui.theme.get(if props.wide then "zeron.form.list" else "zeron.form.measure") :: number?,
		gap = "$space.6",
		ui.column {
			w_full = true,
			items = "center",
			gap = "$space.2",
			Text { props.title, style = "title", align = "center", wrap = true, heading = 1, invisible = props.title_hidden },
			if props.body
				then ui.text {
					props.body,
					align = "center",
					wrap = true,
					text_size = "$font.size.md",
					line_height = "$font.line.md",
					color = props.tone or "$text.secondary",
				}
				else nil,
		},
		ui.column { w_full = true, gap = "$space.4", table.unpack(kids) },
	}
end

return M
