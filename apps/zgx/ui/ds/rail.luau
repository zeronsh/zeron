export type Length = (() -> number) | State<number>

export type Props = {
	offset: State<number>,
	extent: Length,
	view: Length,
	track: Length?,
	horizontal: boolean?,
	hint: (() -> boolean)?,
	id: string?,
	settle: (() -> any)?,
}

local HIT = 10
local THUMB, THUMB_ACTIVE = 3, 5
local SIDE = 2
local END = 4
local MIN = 24
local LINGER, FADE = 1400, 260
local POLL = 50
local SETTLE = 600

local function read(v: Length): number
	return if type(v) == "function" then v() else v:get()
end

return ui.component(function(props: Props): Node
	local offset = props.offset
	local horizontal = props.horizontal == true
	local hovered = ui.use_state(false)
	local dragging = ui.use_state(false)
	local recent = ui.use_state(false)
	local grab = 0

	type Span = { fits: boolean, length: number, travel: number, limit: number }
	local span = ui.computed(function(): Span
		local view, extent = read(props.view), read(props.extent)
		local track = (if props.track then read(props.track) else view) - 2 * END
		local limit = extent - view
		if limit <= 0 or track <= 0 then
			return { fits = true, length = 0, travel = 0, limit = 0 }
		end
		local length = math.max(MIN, math.min(track, track * view / extent))
		return { fits = false, length = length, travel = math.max(0, track - length), limit = limit }
	end)
	local function geometry(): (number?, number, number, number)
		local sp = span:get()
		if sp.fits then
			return nil, 0, 0, 0
		end
		local at = math.clamp(offset:get(), 0, sp.limit)
		return END + sp.travel * at / sp.limit, sp.length, sp.travel, sp.limit
	end

	local settled = false
	local settling: (() -> ())? = nil
	local function settle()
		if settling then
			settling()
		end
		settled = false
		settling = ui.after(SETTLE, function()
			settling = nil
			settled = true
		end)
	end
	settle()
	local seen, moved_at = offset:peek(), 0
	local function poll()
		ui.after(math.max(0, math.min(POLL, moved_at + LINGER - ui.now())), function()
			local at = offset:peek()
			if at ~= seen then
				seen, moved_at = at, ui.now()
			end
			if ui.now() - moved_at >= LINGER then
				recent:set(false)
			else
				poll()
			end
		end)
	end
	ui.effect(function()
		if recent:get() then
			poll()
			return
		end
		local at = offset:get()
		if at == seen then
			return
		end
		seen, moved_at = at, ui.now()
		if not settled then
			return
		end
		recent:set(true)
	end)
	if props.settle then
		local again = props.settle
		local first = true
		ui.effect(function()
			again()
			if first then
				first = false
				return
			end
			seen = offset:peek()
			recent:set(false)
			settle()
		end)
	end
	ui.on_cleanup(function()
		if settling then
			settling()
		end
	end)

	local function active(): boolean
		return hovered:get() or dragging:get()
	end
	local function shown(): boolean
		return not span:get().fits and (recent:get() or active() or (props.hint ~= nil and props.hint()))
	end

	local function along(e: any): number
		return (if horizontal then e.local_x else e.local_y) - END
	end
	local function follow(e: any)
		local top, _, travel, limit = geometry()
		if top == nil or travel <= 0 then
			return
		end
		local to = math.clamp(along(e) - grab, 0, travel)
		offset:set(to / travel * limit)
	end

	return ui.div {
		id = props.id,
		absolute = true,
		top = if horizontal then nil else 0,
		left = if horizontal then 0 else nil,
		h = if horizontal
			then HIT
			elseif props.track then function(): number
				return read(props.track :: Length)
			end
			else nil,
		bottom = if props.track then nil else 0,
		right = 0,
		w = if horizontal then nil else HIT,
		aria_hidden = true,
		opacity = ui.tween(
			ui.computed(function(): number
				return if shown() then 1 else 0
			end),
			{ duration = FADE, ease = "outQuad" }
		),
		pointer_events = function(): any
			return if shown() then "auto" else "none"
		end,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_press = function(e)
			local top, length = geometry()
			if top == nil then
				return
			end
			local at = along(e)
			local thumb_top = top - END
			grab = if at >= thumb_top and at <= thumb_top + length then at - thumb_top else length / 2
			dragging:set(true)
			follow(e)
		end,
		on_pointer_move = function(e)
			if dragging:peek() then
				follow(e)
			end
		end,
		on_release = function()
			dragging:set(false)
		end,
		ui.div {
			absolute = true,
			right = if horizontal then nil else SIDE,
			bottom = if horizontal then SIDE else nil,
			top = if horizontal then nil else 0,
			left = if horizontal then 0 else nil,
			y = if horizontal
				then nil
				else function(): number
					local top = geometry()
					return top or END
				end,
			x = if horizontal
				then function(): number
					local top = geometry()
					return top or END
				end
				else nil,
			w = function(): number
				if horizontal then
					return span:get().length
				end
				return if active() then THUMB_ACTIVE else THUMB
			end,
			h = function(): number
				if horizontal then
					return if active() then THUMB_ACTIVE else THUMB
				end
				return span:get().length
			end,
			rounded = "$radius.full",
			bg = function(): string
				return if active() then "$scrollbar.thumb.active" else "$scrollbar.thumb"
			end,
			pointer_events = "none",
			aria_hidden = true,
		},
	}
end)
