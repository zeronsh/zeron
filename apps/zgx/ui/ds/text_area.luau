local locale = require("@self/locale")
local control = require("@self/control")
local field = require("@self/field")
local Icon = require("@self/icon")
local motion = require("@self/motion")
local Dictation = require("@self/dictation")

export type Props = {
	value: State<string>,
	label: Label?,
	placeholder: (string | Message)?,
	hint: Label?,
	error: Props_error,
	count: field.Count?,
	subject: { soft: number, max: number?, body: number? }?,
	rows: number?,
	max_rows: number?,
	size: control.Size?,
	-- Out of reach (a value, a state or a function, followed).
	disabled: Props_disabled,
	name: (string | Message)?,
	autofocus: boolean?,
	on_submit: ((text: string) -> ())?,
	on_key: ((e: any) -> boolean?)?,
	highlight: any?,
	mono: boolean?,
	-- `"$font.mono"` is `mono` (a caller writing the font it wants).
	font: string?,
	-- Held in its hover or focused face, for the styleguide (TextField's).
	pin: ("hover" | "focus")?,
	dictation: boolean?,
	w: number?,
	w_full: boolean?,
	grow: number?,
}

local GAP = 4

local function mic_box(size: control.Size): number
	return if size == "sm" then 20 else 24
end

local function mic_room(size: control.Size): number
	return (control.H[size] - mic_box(size)) / 2
end

local function Mic(spoken: Dictation.Binding, size: control.Size, near: () -> boolean): Node
	local box = mic_box(size)
	local room = mic_room(size)
	local focused = ui.use_state(false)
	local hovered = ui.use_state(false)
	local function shown(): boolean
		return spoken.enabled() and (near() or focused:get() or spoken.dictating:get())
	end
	local p = spoken.press
	return ui.button {
		id = "field-microphone",
		label = function(): string
			return locale.s(if spoken.dictating:get() then "ds.composer.stop_dictating" else "ds.composer.dictate")
		end,
		absolute = true,
		right = ui.raw(room - 1, "even with the field's corner, as TextField's button"),
		bottom = ui.raw(room - 1, "even with the field's corner, as TextField's button"),
		w = box,
		h = box,
		px = 0,
		py = 0,
		justify = "center",
		items = "center",
		rounded = ui.raw(
			control.nest(control.RADIUS[size], room),
			"concentric with the field: its corner less the room round the button"
		),
		bg = function(): string
			if spoken.dictating:get() then
				return "$accent"
			end
			return if hovered:get() then "$hover" else "#00000000"
		end,
		color = function(): string
			if spoken.dictating:get() then
				return "$accent.text"
			end
			return if hovered:get() then "$text.secondary" else "$text.tertiary"
		end,
		cursor = "pointer",
		focus = control.ring,
		dim = false,
		opacity = motion.tween(
			ui.computed(function(): number
				return if shown() then 1 else 0
			end),
			motion.hover()
		),
		pointer_events = function(): string
			return if shown() then "auto" else "none"
		end,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_focus = function()
			focused:set(true)
		end,
		on_blur = function()
			focused:set(false)
		end,
		on_press = p.on_press,
		on_release = p.on_release,
		on_click = p.on_click,
		on_key = p.on_key,
		on_key_up = p.on_key_up,
		ui.show(
			spoken.dictating,
			ui.div {
				w = ui.raw(box / 3, "the stop glyph, a third of its button as in the composer"),
				h = ui.raw(box / 3, "the stop glyph, a third of its button as in the composer"),
				rounded = ui.raw(2, "the stop glyph's corner"),
				bg = "$accent.text",
			},
			Icon { name = "microphone", size = control.ICON[size] - 2 }
		),
	}
end

local function first_line(s: string): string
	return string.match(s, "^[^\n]*") or ""
end

return ui.component(function(props: Props): Node
	local size: control.Size = props.size or "md"
	local value = props.value
	local focused = ui.use_state(props.pin == "focus")
	local hovered = ui.use_state(props.pin == "hover")
	local measure = ui.ref()
	local font = if props.mono or props.font == "$font.mono" then "$font.mono" else nil
	local spoken: Dictation.Binding? = nil
	if props.dictation ~= false and (props.dictation or font == nil) then
		spoken = Dictation.bind(value, function(): boolean
			return control.value(props.disabled) == true
		end)
	end
	local input_ref = if spoken then spoken.editor else ui.ref()
	local function room(): number
		if spoken == nil or not spoken.enabled() then
			return 0
		end
		return mic_box(size) + mic_room(size) - 1 + GAP - control.PAD_PT[size]
	end
	-- (The tokens' points, for the height's sum: a line, and the padding
	-- above and below the text inside the frame.)
	local line = ui.theme.get("zeron.field.line") :: number
	local PAD_Y = ui.theme.get("zeron.space.tight") :: number
	local rows, max_rows = props.rows or 3, props.max_rows or 10

	local height = ui.computed(function(): number
		local h = measure.height or line
		return math.clamp(h, line * rows, line * max_rows) + PAD_Y * 2 + 2
	end)

	local count: field.Count? = props.count
	local subject = props.subject
	local body_limit = if subject then subject.body or 72 else 0
	local function long_line(): (number?, number)
		local n = 0
		for line in string.gmatch(value:get() .. "\n", "([^\n]*)\n") do
			n += 1
			local len = utf8.len(line) or #line
			if n > 1 and len > body_limit then
				return n, len
			end
		end
		return nil, 0
	end
	if subject and not count then
		local subject_count: field.Count = {
			of = function()
				return utf8.len(first_line(value:get())) or 0
			end,
			soft = subject.soft,
			max = subject.max,
			say = function(n: number): (string?, boolean?)
				local at, len = long_line()
				if at and n <= subject.soft then
					return locale.s("ds.text_area.line_over", { line = tostring(at), length = tostring(len), limit = tostring(body_limit) }), true
				end
				return nil, nil
			end,
		}
		count = subject_count
	end
	-- Past a line's limit: the characters beyond it in the warning's ink
	-- (past a subject's hard one, the danger's).
	local highlight = props.highlight
	if subject and not highlight then
		highlight = function(text: string, state: number)
			local is_subject = state == 0
			local soft = if is_subject then subject.soft else body_limit
			local spans = {}
			local n = utf8.len(text) or #text
			if n > soft then
				local soft_at = utf8.offset(text, soft + 1) or (#text + 1)
				local hard = if is_subject then subject.max else nil
				local hard_at = if hard and n > hard then utf8.offset(text, hard + 1) else nil
				local warn = "$zeron.tone.warning.ink"
				local over = "$zeron.tone.danger.ink"
				table.insert(spans, { soft_at, (hard_at or (#text + 1)) - 1, warn })
				if hard_at then
					table.insert(spans, { hard_at, #text, over })
				end
			end
			return spans, 1
		end
	end

	local input = field.input({
		ref = input_ref,
		value = value,
		label = props.label or props.name or props.placeholder or "",
		placeholder = props.placeholder,
		error = props.error,
		wrap = true,
		highlight = highlight,
		font = font,
		line_height = line,
		on_mount = if props.autofocus
			then function(el)
				el:focus()
			end
			else nil,
		on_focus = if spoken then spoken.on_focus else nil,
		on_blur = if spoken then spoken.on_blur else nil,
		on_change = if spoken then spoken.on_change else nil,
		on_caret = if spoken
			then function()
				spoken.on_caret()
			end
			else nil,
		on_key_up = if spoken then spoken.on_key_up else nil,
		on_key = function(e)
			if spoken then
				if spoken.on_key(e) then
					return true
				end
				if e.key == "Escape" and spoken.dictating:peek() then
					spoken.cancel()
					return true
				end
			end
			if props.on_key and props.on_key(e) then
				return true
			end
			if e.key == "Enter" and e.cmd and props.on_submit then
				props.on_submit(value:peek())
				return true
			end
			return false
		end,
	}, size, focused)
	if spoken then
		input.pe = function()
			return ui.raw(room(), "clear of the microphone in the corner")
		end
	end
	local area = ui.textarea(input)

	local box = field.frame {
		size = size,
		focused = focused,
		hovered = hovered,
		error = props.error,
		-- (motion.tween: with motion reduced, it lands at once.)
		h = motion.tween(height, motion.step("base", "enter")),
		py = "$zeron.space.tight",
		items = "stretch",
		relative = true,
		overflow = "hidden",
		w_full = true,
		-- (Enter is this field's newline: it goes no further, to a dialog's
		-- confirm.)
		on_key = function(e): boolean
			return e.key == "Enter" and not e.cmd
		end,
		on_click = function()
			local el = input_ref:peek()
			if el then
				el:focus()
			end
		end,
		area,
		ui.text {
			ref = measure,
			absolute = true,
			left = control.PAD_PT[size],
			right = function(): number
				return control.PAD_PT[size] + room()
			end,
			top = 0,
			opacity = 0,
			pointer_events = "none",
			aria_hidden = true,
			wrap = true,
			font = font,
			text_size = control.TEXT[size],
			line_height = line,
			function()
				return value:get() .. "\u{200B}"
			end,
		},
		if spoken
			then ui.show(
				spoken.enabled,
				Mic(spoken, size, function(): boolean
					return focused:get() or hovered:get()
				end)
			)
			else nil,
	}
	return field.wrap {
		label = props.label,
		hint = props.hint,
		error = props.error,
		count = count,
		size = size,
		box = box,
		disabled = props.disabled,
		w = if props.w_full then nil else (props.w or 320),
		w_full = props.w_full,
		grow = props.grow,
	}
end)
