local Icon = require("@self/icon")
local SidebarIcon = require("@self/sidebar_icon")
local island = require("@self/island")
local IconButton = require("@self/icon_button").IconButton
local motion = require("@self/motion")
local locale = require("@self/locale")

export type Props = {
	read collapsed: State<boolean>,
	read on_toggle: (() -> ())?,
	read can_back: (() -> boolean)?,
	read can_forward: (() -> boolean)?,
	read on_back: (() -> ())?,
	read on_forward: (() -> ())?,
	read lights: boolean?,
	read island: (() -> boolean)?,
	read actions: Node?,
	read actions_island: (() -> boolean)?,
	read caption_over_art: boolean?,
	read actions_width: State<number>?,
}

local H, TOP_PAD = 38, 4
local MIDDLE = (H + TOP_PAD) / 2
local LIGHT, LIGHT_FIRST, LIGHT_PITCH = 14, 21, 23
local TOGGLE_IN, ROW_PAD = 88, 10
local LIGHTS_GAP, FULL_SCREEN_IN = 16, 12
-- How they slide over: as Zeron's do (`titlebar_tween`, 200 ms, ease out),
-- once the system's animation is over. The window draws no frames while
-- macOS animates it in or out (it shows a picture of the window meanwhile:
-- zgx's frames say "the window stopped presenting" for its 0.35 s going in,
-- and as long coming out), so a slide timed to it is never seen; nothing
-- moves until it's done, then they slide from where they stood.
local FULL_SCREEN_SLIDE = { duration = motion.STEPS.base, ease = "cubicBezier(0, 0, 0.58, 1)" }

local function window_state(name: string): State<any>?
	local window = (ui :: any).window
	return if window then window[name] else nil
end
local function read(state: State<any>?, tracked: boolean): any
	if state == nil then
		return nil
	end
	return if tracked then state:get() else state:peek()
end

local function on_macos(): boolean
	return locale.platform() == "macos"
end
local function on_windows(): boolean
	return locale.platform() == "windows"
end

local function full_screen(): boolean
	return read(window_state("full_screen"), true) == true
end

type Side = "left" | "right"
local function window_buttons(tracked: boolean?): (Side?, any)
	local area = read(window_state("titlebar_area"), tracked ~= false)
	local buttons = read(window_state("controls"), tracked ~= false)
	if not area or not buttons then
		return nil, nil
	end
	return if buttons.x >= area.x + area.width then "right" else "left", buttons
end

local function toggle_in(full: boolean, tracked: boolean?): number
	if not on_macos() then
		local side, buttons = window_buttons(tracked)
		if side == "right" then
			return ROW_PAD
		elseif side == "left" then
			return math.max(TOGGLE_IN, buttons.x + buttons.width)
		end
		return TOGGLE_IN
	end
	if full then
		return FULL_SCREEN_IN
	end
	local lights = read(window_state("controls"), tracked ~= false)
	return if lights then lights.x + lights.width + LIGHTS_GAP else TOGGLE_IN
end

local function controls_tail(start: number): number
	return if not on_macos() and start == ROW_PAD then ROW_PAD - island.metrics().inset else ROW_PAD
end
local function controls_w(start: number): number
	local m = island.metrics()
	return m.control + m.group + m.control + m.gap + m.control + controls_tail(start)
end

local function full_screen_now(): boolean
	return read(window_state("full_screen"), false) == true
end

local function follow(target: any, at: { [string]: (full: boolean) -> number }, settle: { duration: number, ease: string }?)
	local moving = window_state("full_screen_transition")
	local last: { [string]: number }? = nil
	local held = false
	local function go(to: { [string]: number }, timing: { duration: number, ease: string }?)
		local from = last :: { [string]: number }
		last = to
		if timing == nil or motion.reduced_now() then
			anime.utils.set(target, to :: any)
			return
		end
		local params: { [string]: any } = { duration = timing.duration, ease = timing.ease }
		for prop, v in to do
			params[prop] = { from[prop], v }
		end
		anime.animate(target, params :: any)
	end
	ui.effect(function()
		local full = full_screen()
		local now: { [string]: number } = {}
		for prop, f in at do
			now[prop] = f(full)
		end
		if last == nil then
			last = now
			return
		end
		if read(moving, true) ~= nil then
			held = true
			return
		end
		local changed = false
		for prop, v in now do
			if (last :: any)[prop] ~= v then
				changed = true
			end
		end
		if not changed then
			return
		end
		if held then
			ui.after(0.05, function()
				held = false
				go(now, motion.timed(FULL_SCREEN_SLIDE, "base"))
			end)
			return
		end
		go(now, settle)
	end)
end

local function window_buttons_right(): number
	local side, buttons = window_buttons()
	return if side == "right" then buttons.width else 0
end

local CAPTION_GLYPH, CONTROL_INK = 10, 12

local function actions_right(): number
	local side, buttons = window_buttons()
	if side == "right" and buttons.height >= H and not on_windows() then
		return buttons.width + ROW_PAD
	end
	if side == "right" then
		local pitch = buttons.width / 3
		local ink_gap = pitch - CAPTION_GLYPH
		local into_caption = (pitch - CAPTION_GLYPH) / 2
		local into_control = (island.metrics().control - CONTROL_INK) / 2
		return buttons.width + ink_gap - into_caption - into_control
	end
	return ROW_PAD
end

local LIGHTS_LINE = 20
local function middle(tracked: boolean?): number
	local side, buttons = window_buttons(tracked)
	if side == "right" and buttons.height < H then
		return math.max(buttons.y + buttons.height / 2, island.thickness() / 2)
	end
	if on_macos() then
		return if side == "left" then buttons.y + buttons.height / 2 else LIGHTS_LINE
	end
	return MIDDLE
end

local function bar_height(tracked: boolean?): number
	return math.floor(middle(tracked) * 2 + 0.5)
end

local ARROW = 21
local function control(label: Label, glyph: Node, enabled: (() -> boolean)?, on_click: (() -> ())?): Node
	local function able(): boolean
		return enabled == nil or enabled()
	end
	local size = island.metrics().control
	return IconButton {
		label = label,
		w = size,
		h = size,
		tone = "bar",
		tooltip_side = "bottom",
		disabled = function(): boolean
			return not able()
		end,
		on_click = function()
			if able() and on_click then
				on_click()
			end
		end,
		glyph,
	}
end

local TitleBar = ui.component(function(props: Props): Node
	local m = island.metrics()
	local CONTROL, GROUP_GAP, CONTROL_GAP = m.control, m.group, m.gap
	local ISLAND_LEFT = m.inset
	local function island_w(full: boolean, tracked: boolean?): number
		local start = toggle_in(full, tracked)
		return start + controls_w(start) - ISLAND_LEFT
	end
	local ISLAND_TO = island.thickness()
	local ISLAND_FROM = ISLAND_TO - m.pad
	local collapsed = props.collapsed
	local function shown(): boolean
		return if props.island then props.island() else collapsed:get()
	end
	local here = ui.computed(function(): number
		return if shown() then 1 else 0
	end)
	local island_h = motion.tween(ui.computed(function(): number
		return if shown() then ISLAND_TO else ISLAND_FROM
	end), motion.sidebar)
	local lights: { Node } = {}
	if props.lights then
		for i, hue in { "red", "amber", "green" } do
			table.insert(
				lights,
				ui.div {
					absolute = true,
					left = LIGHT_FIRST + (i - 1) * LIGHT_PITCH - LIGHT / 2,
					top = MIDDLE - LIGHT / 2,
					w = LIGHT,
					h = LIGHT,
					rounded = "$radius.full",
					bg = `$zeron.lights.{hue}`,
				}
			)
		end
	end
	local bar: { [any]: any } = {
		w_full = true,
		h = 0,
		overflow = "visible",
		relative = true,
		pointer_events = "none",
	}
	local island_ref = ui.ref()
	local left_island: ContainerProps = {
		id = "titlebar-island",
		ref = island_ref,
		absolute = true,
		left = ISLAND_LEFT,
		w = island_w(full_screen_now(), false),
		top = motion.tween(ui.computed(function(): number
			return middle() - (if shown() then ISLAND_TO else ISLAND_FROM) / 2
		end), motion.sidebar),
		h = island_h,
		opacity = ui.tween(here, motion.step("slow", "enter")),
	}
	island.glass(left_island)
	table.insert(bar, ui.div(left_island))
	for _, light in lights do
		table.insert(bar, light)
	end
	local row_ref = ui.ref()
	follow(row_ref, {
		left = function(full: boolean): number
			return toggle_in(full)
		end,
		top = function(): number
			return middle() - CONTROL / 2
		end,
	})
	follow(island_ref, {
		w = function(full: boolean): number
			return island_w(full)
		end,
	})
	table.insert(
		bar,
		ui.row {
			ref = row_ref,
			absolute = true,
			left = toggle_in(full_screen_now(), false),
			top = middle(false) - CONTROL / 2,
			items = "center",
			pointer_events = "auto",
			window_drag = true,
			control(
				locale.t("ds.title_bar.toggle_sidebar"),
				SidebarIcon {
					open = ui.computed(function(): boolean
						return not collapsed:get()
					end) :: any,
					size = 16,
					ink = "$zeron.bar.ink",
				},
				nil,
				function()
					if props.on_toggle then
						props.on_toggle()
					else
						collapsed:set(not collapsed:peek())
					end
				end
			),
			ui.div { w = GROUP_GAP, shrink = 0 },
			control(locale.t("common.back"), Icon { name = "arrow-left", size = ARROW, glyph_stroke = true }, props.can_back, props.on_back),
			ui.div { w = CONTROL_GAP, shrink = 0 },
			control(locale.t("ds.title_bar.forward"), Icon { name = "arrow-right", size = ARROW, glyph_stroke = true }, props.can_forward, props.on_forward),
		}
	)
	if props.actions then
		local row_ref = ui.ref()
		local kept_w = props.actions_width or ui.use_state(0)
		local function row_w(): number
			return row_ref.width or kept_w:get()
		end
		local function holds(): boolean
			return row_w() > 1
		end
		local function caption(): any
			local at, buttons = window_buttons()
			return if at == "right" then buttons else nil
		end
		local on_art = ui.computed(function(): number
			return if props.actions_island and props.actions_island() and (holds() or (props.caption_over_art == true and caption() ~= nil)) then 1 else 0
		end)
		local side = ROW_PAD - m.inset
		local function hung(): any
			return if caption() ~= nil then 0 else "$zeron.island.radius"
		end
		local actions_island: ContainerProps = {
			id = "titlebar-actions-island",
			absolute = true,
			right = function(): number
				return if caption() ~= nil then 0 else m.inset
			end,
			w = function(): number
				if caption() ~= nil then
					return if holds() then actions_right() + row_w() + side else caption().width
				end
				return row_w() + side * 2
			end,
			top = motion.tween(ui.computed(function(): number
				local buttons = caption()
				if buttons then
					return buttons.y
				end
				return middle() - (if on_art:get() == 1 then ISLAND_TO else ISLAND_FROM) / 2
			end), motion.step("slow", "enter")),
			h = motion.tween(ui.computed(function(): number
				local buttons = caption()
				if buttons then
					return buttons.height
				end
				return if on_art:get() == 1 then ISLAND_TO else ISLAND_FROM
			end), motion.step("slow", "enter")),
			opacity = ui.tween(on_art, motion.step("slow", "enter")),
		}
		island.glass(actions_island)
		actions_island.rounded_tl = hung
		actions_island.rounded_tr = hung
		actions_island.rounded_br = hung
		actions_island.rounded_bl = "$zeron.island.radius"
		table.insert(bar, ui.div(actions_island))
		table.insert(
			bar,
			ui.row {
				ref = row_ref,
				on_resize = function(size)
					if math.abs(kept_w:peek() - size.w) >= 0.5 then
						kept_w:set(size.w)
					end
				end,
				absolute = true,
				right = actions_right,
				top = function(): number
					return middle() - CONTROL / 2
				end,
				h = CONTROL,
				items = "center",
				gap = "$zeron.island.gap",
				pointer_events = "auto",
				window_drag = true,
				props.actions,
			}
		)
	end
	return ui.div(bar)
end)

local function controls_end(full: boolean?, tracked: boolean?): number
	local at = if full == nil then (if tracked == false then full_screen_now() else full_screen()) else full
	local start = toggle_in(at, tracked ~= false)
	return start + controls_w(start)
end
local function last_control_end(): number
	local start = toggle_in(full_screen(), true)
	return start + controls_w(start) - controls_tail(start)
end

local M = setmetatable({
	control = control,
	controls_end = controls_end,
	last_control_end = last_control_end,
	window_buttons_right = window_buttons_right,
	actions_right = actions_right,
	middle = middle,
	bar_height = bar_height,
	follow = follow,
	full_screen_now = full_screen_now,
}, {
	__call = function(_, props: Props): Node
		return TitleBar(props)
	end,
})
return M
