local locale = require("@self/locale")
local motion = require("@self/motion")
local Button = require("@self/button")
local IconButton = require("@self/icon_button").IconButton
local Icon = require("@self/icon")
local TextField = require("@self/text_field")
local glass = require("@self/glass")
local material = require("@self/material")

local M = {}

-- (`hidden` is the aside's alone: a step's own way, Back on a second step.)
export type Action = { label: string | Message | () -> string, on_click: (() -> ())?, keep_open: boolean?, busy: (() -> boolean)?, disabled: (() -> boolean)?, hidden: (() -> boolean)? }
export type DialogProps = {
	open: State<boolean>,
	title: string | Message | () -> string,
	body: (string | Message | () -> string)?,
	tone: ("default" | "danger")?,
	icon: Icon.Name?,
	size: ("sm" | "md" | "lg")?,
	confirm: Action?,
	cancel: (string | Message | false)?,
	aside: Action?,
	confirm_text: string?,
	dismissable: boolean?,
	hold: (() -> boolean)?,
	build: (() -> Node)?,
	[number]: Child,
}

local IN = { duration = 200, ease = "out(3)" }
local RING = 3
local MARGIN, MIN_ROOM = 24, 96

local function window_height(): number
	local window = (ui :: any).window
	local size = if type(window) == "table" or type(window) == "userdata" then window.size else nil
	local ok, v = pcall(function(): any
		return if size ~= nil then size:get() else nil
	end)
	return if ok and type(v) == "table" and type(v.height) == "number" and v.height > 0 then v.height else 10000
end
local OUT = { duration = 130, ease = "in(2)" }

local function stage(props: { open: State<boolean>, label: Label, dismissable: boolean, hold: (() -> boolean)?, w: any, h: any, placement: any, ref: any?, panel: (phase: State<number>) -> Node }): Node
	local open = props.open
	local phase = ui.use_state(if open:peek() then 1 else 0)
	local shown = ui.use_state(open:peek())
	local moving: any = nil
	ui.effect(function()
		local want = open:get()
		if moving then
			moving:cancel()
			moving = nil
		end
		if want then
			shown:set(true)
			local opening: TableParams = { value = 1, duration = IN.duration, ease = IN.ease }
			moving = anime.animate(phase, motion.params(opening))
		elseif shown:peek() then
			local closing: TableParams = {
				value = 0,
				duration = OUT.duration,
				ease = OUT.ease,
				onComplete = function()
					shown:set(false)
				end,
			}
			moving = anime.animate(phase, motion.params(closing))
		end
	end)
	return ui.modal {
		open = function()
			return shown:get()
		end,
		on_close = function()
			if props.hold and props.hold() then
				return
			end
			open:set(false)
		end,
		label = props.label,
		w = props.w,
		h = props.h,
		placement = props.placement,
		p = 0,
		gap = 0,
		rounded = "$zeron.dialog.radius",
		bg = "#00000000",
		border = 0,
		shadow = "$zeron.dialog.stage",
		dismiss_on_backdrop = props.dismissable,
		build = function()
			return ui.column {
				ref = props.ref,
				w_full = true,
				h_full = props.h ~= nil,
				props.panel(phase),
			}
		end,
	}
end

local function panel(props: ContainerProps): ContainerProps
	glass.style(props, "menu")
	props.bg = function()
		return if material.menus_see_through() then "$zeron.dialog.tint" else "$zeron.dialog.solid"
	end
	props.rounded = "$zeron.dialog.radius"
	props.shadow = "$zeron.dialog.shadow"
	return props
end

local DialogBody = ui.component(function(args: { props: DialogProps, close: () -> (), phase: State<number> }): Node
	local props, close, phase = args.props, args.close, args.phase
	local danger = props.tone == "danger"
	local typed = ui.use_state("")
	local function ready(): boolean
		local confirm = props.confirm
		if confirm and confirm.disabled and confirm.disabled() then
			return false
		end
		return props.confirm_text == nil or typed:get() == props.confirm_text
	end
	local function go()
		if not ready() then
			return
		end
		local confirm = props.confirm
		if confirm and confirm.busy and confirm.busy() then
			return
		end
		if confirm and not confirm.keep_open then
			close()
		end
		if confirm and confirm.on_click then
			confirm.on_click()
		end
	end
	local children: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(children, c)
	end
	if props.build then
		table.insert(children, props.build())
	end
	local has_field = #children > 0 or props.confirm_text ~= nil
	local head_h = ui.use_state(64)
	local foot_h = ui.use_state(36)
	local content_h = ui.use_state(0)
	local function measured(state: State<number>): (size: { w: number, h: number }) -> ()
		return function(size: { w: number, h: number })
			if math.abs(state:peek() - size.h) > 0.5 then
				state:set(size.h)
			end
		end
	end
	local function room(): number
		local pad = (ui.theme.get("space.5") :: number?) or 20
		return math.max(MIN_ROOM, window_height() - 2 * MARGIN - 4 * pad - head_h:get() - foot_h:get())
	end
	local function content_height(): number?
		local h = content_h:get()
		return if h > 0 then math.min(h, room()) else nil
	end
	return ui.column(panel {
		w_full = true,
		min_h = 0,
		p = "$space.5",
		gap = "$space.5",
		opacity = function()
			return phase:get()
		end,
		scale = function()
			return 0.98 + 0.02 * phase:get()
		end,
		y = function()
			return 4 * (1 - phase:get())
		end,
		on_key = function(e)
			if e.key == "Enter" and not danger and props.confirm then
				go()
				return true
			end
			return false
		end,
		ui.column {
			on_resize = measured(head_h),
			gap = "$zeron.space.tight",
			shrink = 0,
			if props.icon
				then ui.div { pb = "$zeron.space.tight", color = "$text.secondary", Icon { name = props.icon, size = 20 } }
				else nil,
			ui.text { props.title, literal = true, heading = 2, text_size = "$font.size.lg", line_height = "$font.line.lg", weight = "$font.weight.semibold", color = "$text.primary", wrap = true },
			if props.body
				then ui.text { props.body, literal = true, text_size = "$font.size.md", line_height = 20, color = "$text.secondary", wrap = true }
				else nil,
		},
		if #children > 0
			then ui.scroll {
				w_full = true,
				h = content_height,
				m = ui.raw(-RING, "a focus ring's reach, given back"),
				fade = { 12, 12 },
				fade_overflow = true,
				ui.column {
					w_full = true,
					p = ui.raw(RING, "a focus ring's reach"),
					gap = "$space.3",
					on_resize = measured(content_h),
					table.unpack(children),
				},
			}
			else nil,
		if props.confirm_text
			then ui.column {
				gap = "$space.2",
				ui.rich {
					text_size = "$font.size.md",
					line_height = 20,
					color = "$text.secondary",
					ui.span { locale.t("ds.dialog.type_confirm.before") },
					ui.span { props.confirm_text, literal = true, font = "$font.mono", color = "$text.primary" },
					ui.span { locale.t("ds.dialog.type_confirm.after") },
				},
				TextField {
					value = typed,
					name = locale.t("ds.dialog.type_confirm.name", { word = props.confirm_text }),
					w_full = true,
					autofocus = true,
					on_key = function(e: any): boolean?
						if e.key == "Enter" and not (e.shift or e.cmd or e.alt or e.ctrl) then
							go()
							return true
						end
						return nil
					end,
				},
			}
			else nil,
		ui.row {
			on_resize = measured(foot_h),
			gap = "$space.2",
			justify = "end",
			items = "center",
			shrink = 0,
			if props.aside
				then ui.div {
					grow = 1,
					min_w = 0,
					hidden = props.aside.hidden,
					Button {
						props.aside.label,
						tone = "ghost",
						disabled = props.aside.disabled,
						on_click = function()
							local aside = props.aside :: Action
							if aside.disabled and aside.disabled() then
								return
							end
							if not aside.keep_open then
								close()
							end
							local run = aside.on_click
							if run then
								run()
							end
						end,
					},
				}
				else nil,
			if props.cancel ~= false
				then Button {
					(props.cancel or locale.t("common.cancel")) :: any,
					tone = "secondary",
					disabled = function(): boolean
						return props.hold ~= nil and props.hold()
					end,
					on_click = close,
				}
				else nil,
			if props.confirm
				then Button {
					props.confirm.label,
					tone = if danger then "danger" else "primary",
					busy = props.confirm.busy,
					disabled = function()
						return not ready()
					end,
					on_mount = if has_field or danger
						then nil
						else function(el: Element)
							ui.after(0, function()
								el:focus()
							end)
						end,
					on_click = go,
				}
				else nil,
		},
	})
end)

M.Dialog = ui.component(function(props: DialogProps): Node
	local open = props.open
	local function close()
		open:set(false)
	end
	return stage {
		open = open,
		label = props.title,
		dismissable = props.dismissable ~= false,
		hold = props.hold,
		w = `$zeron.dialog.{props.size or "sm"}`,
		panel = function(phase: State<number>): Node
			return DialogBody { props = props, close = close, phase = phase }
		end,
	}
end)

export type SheetProps = {
	open: State<boolean>,
	title: string | Message | () -> string,
	description: (string | Message | () -> string)?,
	side: ("end" | "bottom")?,
	size: number?,
	foot: Node?,
	-- Under its title, over its body (a sheet in groups: its jump tabs).
	head: Node?,
	-- Its body's scroll, for a page that moves it (a jump to a group).
	offset: State<number>?,
	[number]: Child,
}

local EDGE = 8

M.Sheet = ui.component(function(props: SheetProps): Node
	local open = props.open
	local bottom = props.side == "bottom"
	local children: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(children, c)
	end
	local width = props.size or (ui.theme.get("zeron.dialog.sheet") :: number)
	local box = ui.ref()
	local foot = ui.use_state(nil :: number?)
	if not bottom then
		ui.effect(function()
			foot:get()
			if box:get() and (box.height or 0) > 0 then
				ui.after(32, function()
					local el = box:peek()
					if el then
						local next_foot = (el.y or 0) + (box.height or 0)
						local prev = foot:peek()
						if prev == nil or math.abs(prev - next_foot) >= 0.5 then
							foot:set(next_foot)
						end
					end
				end)
			end
		end)
	end
	local function height(): number?
		if bottom then
			return props.size or 360
		end
		local at = foot:get()
		return if at then at - EDGE else nil
	end
	local function travel(): number
		return if bottom then (height() or 0) + EDGE else width + EDGE
	end
	return stage {
		open = open,
		label = props.title,
		dismissable = true,
		w = if bottom then "$zeron.dialog.lg" else width,
		h = height,
		ref = box,
		placement = { x = if bottom then "center" else "end", y = "end", inset = EDGE },
		panel = function(phase: State<number>): Node
			return ui.column {
				w_full = true,
				h_full = true,
				x = function()
					return if bottom then 0 else travel() * (1 - phase:get())
				end,
				y = function()
					return if bottom then travel() * (1 - phase:get()) else 0
				end,
				ui.column(panel {
				w_full = true,
				h_full = true,
				p = 0,
				gap = 0,
				overflow = "hidden",
				ui.row {
					px = "$space.5",
					pt = "$space.5",
					pb = "$space.4",
					gap = "$space.3",
					items = "start",
					shrink = 0,
					ui.column {
						grow = 1,
						min_w = 0,
						gap = "$zeron.space.tight",
						ui.text { props.title, literal = true, heading = 2, text_size = "$font.size.lg", line_height = "$font.line.lg", weight = "$font.weight.semibold", color = "$text.primary" },
						if props.description
							then ui.text { props.description, literal = true, text_size = "$font.size.md", line_height = 20, color = "$text.secondary", wrap = true }
							else nil,
					},
					if props.foot
						then nil
						else ui.div {
							mt = ui.raw(-2, "centres the × on the title's line"),
							mr = ui.raw(-4, "the ×'s glyph on the sheet's padding edge"),
							IconButton {
								icon = "close",
								label = locale.t("common.close"),
								tooltip = false,
								on_click = function()
									open:set(false)
								end,
							},
						},
				},
				if props.head then ui.div { w_full = true, shrink = 0, px = "$space.5", props.head } else nil,
				ui.scroll {
					grow = 1,
					min_h = 0,
					w_full = true,
					offset = props.offset,
					fade = { 12, 12 },
					fade_overflow = true,
					ui.column { w_full = true, px = "$space.5", pb = "$space.5", gap = "$space.4", table.unpack(children) },
				},
				if props.foot
					then ui.row {
						shrink = 0,
						px = "$space.5",
						py = "$space.4",
						gap = "$space.2",
						justify = "end",
						items = "center",
						border_sides = { 1, 0, 0, 0 },
						border_color = "$border.subtle",
						props.foot,
					}
					else nil,
				}),
			}
		end,
	}
end)

return M
