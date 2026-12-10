local motion = require("@self/motion")
local Icon = require("@self/icon")
local Mark = require("@self/mark")
local FadeText = require("@self/fade_text")
local Menu = require("@self/menu")
local control = require("@self/control")
local material = require("@self/material")
local field = require("@self/field")
local locale = require("@self/locale")
local Text = require("@self/text")
local sizes = require("@self/sizes")

export type Option = { value: any, label: string | Message, icon: Icon.Name?, mark: string?, description: (string | Message)?, disabled: boolean?, group: (string | Message)? }
export type Props = {
	value: State<any>,
	options: { Option } | () -> { Option },
	placeholder: (control.Live<string> | Message)?,
	label: (control.Live<string> | Message)?,
	hint: (control.Live<string> | Message)?,
	error: Props_error,
	size: control.Size?,
	disabled: Props_disabled,
	name: Label?,
	on_change: ((value: any) -> ())?,
	-- One of the three widths (`sizes.SELECT`). In a settings row, the row's
	-- `control_width` says it; `lg` where nothing does.
	width: sizes.SelectWidth?,
	-- A width that isn't one of those: what its layout gives it.
	w: number?,
	w_full: boolean?,
}

local OVER_MOST = 8
local VIEW = 312
local OVERHANG = 5
local GAP = 2

return ui.component(function(props: Props): Node
	-- In a settings row, the column's own: compact and filled, as a Segmented
	-- or a Dropdown beside it.
	local in_row = ui.use_context("in_settings_row", false) == true
	local size: control.Size = props.size or (if in_row then "sm" else "md")
	local value = props.value
	local open = ui.use_state(false)
	local hovered = ui.use_state(false)
	local lit = ui.use_state(0)
	local box = ui.ref()
	local offset = ui.use_state(0)
	local given: { Option } | () -> { Option } = props.options
	local function options(): { Option }
		return control.value(given) :: { Option }
	end
	local function chosen(): Option?
		local v = value:get()
		for _, o in options() do
			if o.value == v then
				return o
			end
		end
		return nil
	end
	local shape = ui.computed(function(): { icons: boolean, tall: boolean, over: boolean }
		local list = options()
		local icons, tall, grouped = false, false, false
		for _, o in list do
			icons = icons or o.icon ~= nil or o.mark ~= nil
			tall = tall or o.description ~= nil
			grouped = grouped or o.group ~= nil
		end
		return { icons = icons, tall = tall, over = not tall and not grouped and #list <= OVER_MOST }
	end)
	local function invalid(): boolean
		local e = control.read(props.error)
		return if e and e ~= "" then true else false
	end

	local trigger = ui.button(Menu.trigger {
		ref = box,
		label = props.label or props.name,
		disabled = props.disabled,
		dim = control.dim(props.disabled),
		h = control.H[size],
		px = control.PAD[size],
		pr = "$space.2",
		gap = "$space.2",
		w_full = true,
		rounded = control.RADIUS[size],
		border = control.HAIRLINE,
		cursor = function(): any
			return if control.value(props.disabled) then "default" else "pointer"
		end,
		expanded = function()
			return open:get()
		end,
		bg = function()
			if in_row then
				return if hovered:get() or open:get() then "$zeron.secondary.hover" else "$zeron.secondary.bg"
			end
			return if material.see_through() then (if hovered:get() or open:get() then "$zeron.field.glass_hover" else "$zeron.field.glass") elseif hovered:get() or open:get() then "$zeron.field.hover" else "$zeron.field.bg"
		end,
		border_color = function()
			if invalid() then
				return "$zeron.field.edge_error"
			elseif in_row then
				return "transparent"
			elseif open:get() then
				return "$zeron.field.edge_focus"
			elseif hovered:get() then
				return "$zeron.field.edge_hover"
			end
			return "$zeron.field.edge"
		end,
		hover = {},
		active = {},
		focus = {
			outline = "$zeron.focus.width",
			outline_offset = "$zeron.focus.offset",
			outline_color = "$zeron.focus.ring",
		},
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_click = function()
			open:toggle()
		end,
		on_key = function(e)
			if not open:peek() and (e.key == "ArrowDown" or e.key == "ArrowUp") then
				open:set(true)
				return true
			end
			return false
		end,
		-- (Only while there's a mark: an empty slot would take the row's gap
		-- and push the name in.)
		ui.show(function(): boolean
				local o = chosen()
				return o ~= nil and o.mark ~= nil
			end, ui.presence(function(): string
				local o = chosen()
				return if o and o.mark then o.mark else ""
			end, function(mark: string): Node
				if mark == "" then
					return ui.div {}
				end
				return ui.div { shrink = 0, y = control.NUDGE, color = "$text.secondary", Mark { name = mark, size = control.ICON[size], bare = true } }
			end)),
		ui.show(function(): boolean
				local o = chosen()
				return o ~= nil and o.icon ~= nil
			end, ui.div {
				shrink = 0,
				y = control.NUDGE,
				color = "$text.secondary",
				Icon {
					name = function(): Icon.Name
						local o = chosen()
						return (o and o.icon) or "widget"
					end,
					size = control.ICON[size],
				},
			}),
		FadeText {
			function()
				local o = chosen()
				return if o then (control.text(o.label) or "") else (control.text(props.placeholder) or locale.s("ds.select.placeholder"))
			end,
			grow = 1,
			text_size = control.TEXT[size],
			color = function()
				return if chosen() then "$text.primary" else "$zeron.field.placeholder"
			end,
		},
		ui.div {
			shrink = 0,
			color = function()
				return if open:get() then "$text.secondary" else "$text.tertiary"
			end,
			rotate = motion.spring(open, motion.sprung({ from = 0, to = 180 }, "control")),
			Icon { name = "alt-arrow-down", size = "sm" },
		},
	})

	-- A glyph's box at the button's icon size, so the name after it starts
	-- where the button's does.
	local function glyph(name: Icon.Name?, ink: (string | () -> any)?, mark: string?): Node
		local side = control.ICON[size]
		return ui.div {
			w = side,
			h = side,
			shrink = 0,
			y = control.NUDGE,
			items = "center",
			justify = "center",
			color = ink or "$text.secondary",
			if mark then Mark { name = mark, size = side, bare = true } elseif name then Icon { name = name, size = side } else nil,
		}
	end

	local function row(i: number, o: Option, rows: { any }, has_icons: boolean, tall: boolean): Node
		local enabled = not o.disabled
		local ink: any = if enabled then "$text.primary" else "$text.primary"
		local function on(): boolean
			return value:get() == o.value
		end
		local name = FadeText { o.label, grow = 1, text_size = control.TEXT[size], color = ink }
		local p = Menu.lights(Menu.look({
			id = `select-option-{i}`,
			label = o.label,
			disabled = o.disabled,
			on_click = function()
				value:set(o.value)
				if props.on_change then
					props.on_change(o.value)
				end
			end,
			if has_icons then glyph(o.icon, if enabled then nil else "$text.secondary", o.mark) else nil,
			if o.description
				then ui.column {
					grow = 1,
					min_w = 0,
					gap = "$zeron.space.hair",
					name,
					Text { o.description, style = "caption", tone = "tertiary", wrap = true },
				}
				else name,
			ui.row { h = "$font.line.md", shrink = 0, items = "center", Menu.check(on) },
		}, tall), i, lit, rows)
		-- Its height and inset the button's, past the button's edge, so its
		-- name lands on the button's and its check on the chevron; the menus'
		-- row at every size (ds/control).
		if not tall then
			p.h = control.ROW
		end
		if not enabled then
			p.opacity = "$zeron.disabled"
		end
		p.px = nil
		p.pl = ui.raw(control.PAD_PT[size] + 1, "a field's inset, past its 1 edge")
		p.pr = ui.raw(9, "the button's 8 end inset, past its 1 edge")
		return ui.menu_item(p)
	end

	local function over_id(): string?
		if not shape:get().over then
			return nil
		end
		local v = value:peek()
		local first: number? = nil
		for i, o in options() do
			if o.value == v then
				return `select-option-{i}`
			end
			first = first or (if o.disabled then nil else i)
		end
		return if first then `select-option-{first}` else nil
	end

	local menu = ui.menu(Menu.panel {
		open = open,
		anchor = trigger,
		label = props.label or props.name,
		w = function(): number
			local wide = box.width or 0
			local now = shape:get()
			if now.over then
				return wide + OVERHANG * 2
			end
			return math.max(wide, if now.tall then ui.theme.get("zeron.menu.width") :: number else 0)
		end,
		placement = { side = "bottom", align = "start", offset = 4 },
		open_over = over_id,
		on_mount = function(el: Element)
			anime.animate(el, motion.timed({ opacity = { 0, 1 } }, "fast", "enter") :: ElementParams)
		end,
		build = function()
			local now = shape:peek()
			local over, tall = now.over, now.tall
			local list_now = options()
			local rows: { any } = {}
			local items: { Node } = {}
			local heading: string? = nil
			for i, o in list_now do
				local group = control.text(o.group)
				if group and group ~= heading then
					heading = group
					table.insert(items, Menu.Heading { o.group, first = #items == 0 })
				end
				table.insert(items, row(i, o, rows, now.icons, tall))
			end
			local list = ui.column {
				w_full = true,
				p = "$space.1",
				gap = "$zeron.list.gap",
				on_mount = function()
					if over then
						return
					end
					ui.after(0, function()
						for i, o in list_now do
							if rows[i] and (o.value == value:peek() or (value:peek() == nil and not o.disabled)) then
								rows[i]:focus()
								-- In the middle of the view, what is round it showing.
								local step = (ui.theme.get("zeron.menu.row") :: number) + GAP
								offset:set(math.max(0, (i - 1) * step - (VIEW - step) / 2))
								return
							end
						end
					end)
				end,
				table.unpack(items),
			}
			if over or tall then
				return list
			end
			return ui.scroll { w_full = true, max_h = VIEW, offset = offset, fade = { control.SCROLL_FADE, control.SCROLL_FADE }, fade_overflow = true, list }
		end,
	})

	return field.wrap {
		label = props.label,
		hint = props.hint,
		error = props.error,
		size = size,
		box = menu,
		disabled = props.disabled,
		w = if props.w_full then nil else (props.w or sizes.SELECT[props.width or ui.use_context("select_width", "lg")]),
		w_full = props.w_full,
	}
end)
