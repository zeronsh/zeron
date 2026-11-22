local locale = require("@self/locale")
local Icon = require("@self/icon")
local control = require("@self/control")
local field = require("@self/field")

export type Props = {
	value: State<string>,
	label: Label?,
	placeholder: (Reactive<string> | Message)?,
	hint: (control.Live<string> | Message)?,
	error: Props_error,
	count: field.Count?,
	size: control.Size?,
	icon: Icon.Name?,
	clearable: boolean?,
	password: boolean?,
	trailing: Node?,
	disabled: Props_disabled,
	name: Label?,
	input_ref: Ref?,
	inputmode: ("text" | "decimal" | "numeric" | "tel" | "search" | "email" | "url" | "none")?,
	select_on_focus: boolean?,
	autofocus: boolean?,
	on_commit: ((text: string) -> ())?,
	on_key: ((e: any) -> boolean?)?,
	on_focus_change: ((focused: boolean) -> ())?,
	role: string?,
	expanded: (() -> boolean)?,
	active_descendant: (() -> string?)?,
	joined: (() -> boolean)?,
	escape_clears: boolean?,
	w: number?,
	w_full: boolean?,
	grow: number?,
	max_w: number?,
	rounded: any?,
	quiet: boolean?,
	-- Held in its hover or focused face, for the styleguide (ds/pin).
	pin: ("hover" | "focus")?,
	-- Its own room before the icon, in points, where the field's glyph
	-- must land on an edge (a card's rows' words): its size's by default.
	pl: number?,
	-- Held in its hover or focused face, for the styleguide's state grids
	-- (ds/pin): the frame drawn as the pointer or the keys would leave it.
	pin: ("hover" | "focus")?,
}

-- A small square button inside a field (clear, reveal): no fill until the
-- pointer is on it, as quiet as the placeholder until then.
local INNER: { [control.Size]: number } = { sm = 20, md = control.SCALE.xs, lg = control.SCALE.xs }
local function side_room(size: control.Size): number
	return (control.H[size] - INNER[size]) / 2
end

local function inner(icon: () -> Icon.Name, label: Label, size: control.Size, corner: any, on_click: () -> ()): Node
	local box = INNER[size]
	return ui.button {
		label = label,
		w = box,
		h = box,
		px = 0,
		py = 0,
		shrink = 0,
		rounded = control.nested(corner, side_room(size)),
		bg = "transparent",
		color = "$text.tertiary",
		cursor = "pointer",
		hover = control.wash("$text.secondary"),
		active = { bg = "$pressed", color = "$text.primary" },
		focus = control.ring,
		on_click = on_click,
		dim = false,
		justify = "center",
		Icon { name = icon, size = control.ICON[size] - 2 },
	}
end

return ui.component(function(props: Props): Node
	local size: control.Size = props.size or "md"
	local value = props.value
	local focused = ui.use_state(props.pin == "focus")
	if props.on_focus_change then
		local heard = focused:peek()
		ui.effect(function()
			local now = focused:get()
			if now ~= heard then
				heard = now
				props.on_focus_change(now)
			end
		end)
	end
	local hovered = ui.use_state(props.pin == "hover")
	local revealed = ui.use_state(false)
	local input_ref = props.input_ref or ui.ref()

	local function focus_input()
		local el = input_ref:peek()
		if el then
			el:focus()
		end
	end

	local function input(secure: boolean): Node
		local node = ui.input(field.input({
			ref = input_ref,
			value = value,
			label = props.label or props.name or (if type(props.placeholder) == "string" or type(props.placeholder) == "function" or control.is_message(props.placeholder) then props.placeholder else nil) or "",
			placeholder = if secure then nil else props.placeholder,
			secure = secure,
			error = props.error,
			inputmode = props.inputmode,
			select_on_focus = props.select_on_focus,
			on_commit = props.on_commit,
			role = props.role,
			expanded = props.expanded,
			active_descendant = props.active_descendant,
			on_mount = if props.autofocus
				then function(el)
					el:focus()
				end
				else nil,
			on_key = function(e)
				if props.on_key and props.on_key(e) then
					return true
				end
				if e.key == "Escape" and props.escape_clears and value:peek() ~= "" then
					value:set("")
					return true
				end
				return false
			end,
		}, size, focused))
		if not secure or props.placeholder == nil then
			return node
		end
		return ui.row {
			grow = 1,
			min_w = 0,
			h_full = true,
			relative = true,
			node,
			ui.show(function(): boolean
				return value:get() == ""
			end, ui.row {
				absolute = true,
				left = 0,
				top = 0,
				bottom = 0,
				items = "center",
				pointer_events = "none",
				aria_hidden = true,
				ui.text {
					function(): string
						local ph: any = props.placeholder
						if type(ph) == "function" then
							return ph()
						elseif type(ph) == "table" and ph.get then
							return ph:get()
						end
						return control.text(ph) or ""
					end,
					text_size = control.TEXT[size],
					color = "$zeron.field.placeholder",
				},
			}),
		}
	end

	local children: { any } = {}
	if props.icon then
		table.insert(
			children,
			ui.div {
				shrink = 0,
				y = control.NUDGE,
				-- (Decoration: the field is named by its label.)
				aria_hidden = true,
				color = function()
					return if focused:get() then "$text.secondary" else "$text.tertiary"
				end,
				Icon { name = props.icon, size = control.ICON[size] },
			}
		)
	end
	if props.password then
		table.insert(
			children,
			ui.show(function()
				return revealed:get()
			end, input(false), input(true))
		)
	else
		table.insert(children, input(false))
	end
	if props.clearable then
		table.insert(
			children,
			ui.show(function()
				return value:get() ~= "" and not control.value(props.disabled)
			end, inner(function()
				return "close"
			end, locale.t("common.clear"), size, props.rounded or control.RADIUS[size], function()
				value:set("")
				focus_input()
			end))
		)
	end
	if props.password then
		table.insert(
			children,
			inner(function()
				return if revealed:get() then "eye-closed" else "eye"
			end, locale.t("ds.text_field.show_password"), size, props.rounded or control.RADIUS[size], function()
				local was = focused:peek()
				revealed:toggle()
				if was then
					focus_input()
				end
			end)
		)
	end
	if props.trailing then
		table.insert(children, ui.div { shrink = 0, color = "$text.tertiary", props.trailing })
	end

	local frame: { [any]: any } = {
		size = size,
		focused = focused,
		hovered = hovered,
		error = props.error,
		rounded = props.rounded,
		joined = props.joined,
		border = if props.quiet then 0 else nil,
		bg = if props.quiet then "transparent" else nil,
		-- (Quiet: no frame, the ring all the same, as every field's.)
		outline = if props.quiet
			then function(): any
				return if focused:get() then "$zeron.focus.width" else 0
			end
			else nil,
		outline_color = if props.quiet then "$zeron.focus.ring" else nil,
		pl = if props.pl then ui.raw(props.pl, "the room its holder asked for before the icon") else nil,
		pr = if props.clearable or props.password or props.trailing then ui.raw(side_room(size) - (if props.quiet then 0 else 1), "even with the button's top and foot") else nil,
		on_click = focus_input,
		w_full = true,
		table.unpack(children),
	}
	local box = field.frame(frame)
	return field.wrap {
		label = props.label,
		hint = props.hint,
		error = props.error,
		count = props.count,
		size = size,
		box = box,
		disabled = props.disabled,
		w = if props.w_full or props.grow then nil else (props.w or 280),
		w_full = props.w_full,
		grow = props.grow,
		-- Growing, it gives way too: an input alone is 280 wide, and a row
		-- wouldn't take that back.
		min_w = if props.grow then 0 else nil,
		max_w = props.max_w,
	}
end)
