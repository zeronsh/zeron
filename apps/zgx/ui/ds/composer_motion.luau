local Layout = require("@ds/composer_layout")
local M = {}

-- How long after its width moves the pill still follows it at once.
local AFTER_WIDTH_MS = 400

local function mix(a: number, b: number, p: number): number
	return a + (b - a) * p
end

local function smoothstep(a: number, b: number, x: number): number
	local t = math.clamp((x - a) / (b - a), 0, 1)
	return t * t * (3 - 2 * t)
end

function M.frame(from: Layout.Geometry, to: Layout.Geometry, progress: number): Layout.Geometry
	local p = math.clamp(progress, 0, 1)
	if p == 1 then
		return to
	end
	local g = table.clone(to)
	g.height = mix(from.height, to.height, p)
	g.header_height = mix(from.header_height, to.header_height, p)
	local top = mix(from.text.top, to.text.top, p)
	local from_bottom = from.height - Layout.BORDER * 2 - from.text.top - from.text.height
	local to_bottom = to.height - Layout.BORDER * 2 - to.text.top - to.text.height
	local bottom = mix(from_bottom, to_bottom, p)
	local available = math.max(0, g.height - Layout.BORDER * 2 - top - bottom)

	local expanding_x = to.expanded and from.text.left > to.text.left + 0.01
	local contracting_x = not to.expanded and from.text.left < to.text.left - 0.01
	local left: number
	local right: number
	local control_x_p: number
	if expanding_x then
		local p2 = p * p
		local px = p2 * p2
		left = mix(from.text.left, to.text.left, px)
		right = mix(from.text.right, to.text.right, p)
		control_x_p = smoothstep(0.72, 1, p)
	elseif contracting_x then
		local inv = 1 - p
		local qx = 1 - inv * inv
		left = mix(from.text.left, to.text.left, qx)
		right = mix(from.text.right, to.text.right, qx)
		control_x_p = smoothstep(0, 0.35, p)
	else
		left = mix(from.text.left, to.text.left, p)
		right = mix(from.text.right, to.text.right, p)
		control_x_p = p
	end

	g.controls = {
		leading = {
			left = mix(from.controls.leading.left, to.controls.leading.left, control_x_p),
			bottom = mix(from.controls.leading.bottom, to.controls.leading.bottom, p),
			height = to.controls.leading.height,
		},
		trailing = {
			right = mix(from.controls.trailing.right, to.controls.trailing.right, control_x_p),
			bottom = mix(from.controls.trailing.bottom, to.controls.trailing.bottom, p),
			height = to.controls.trailing.height,
		},
		voice = {
			left = mix(from.controls.voice.left, to.controls.voice.left, p),
			right = mix(from.controls.voice.right, to.controls.voice.right, p),
			bottom = mix(from.controls.voice.bottom, to.controls.voice.bottom, p),
		},
	}

	local controls = math.max(g.controls.leading.bottom + g.controls.leading.height,
		g.controls.trailing.bottom + g.controls.trailing.height)
	local expand = to.expanded and bottom >= controls - 0.001
		and available >= math.min(to.line_height, to.text.height) - 0.001
	g.text = {
		left = left, right = right,
		width = if p == 0 then from.text.width else to.text.width,
		top = top, height = available,
	}
	g.expanded = expand
	g.mode = if expand then "expanded" else "compact"
	return g
end

local function same_shape(a: Layout.Geometry, b: Layout.Geometry): boolean
	if a.height ~= b.height or a.mode ~= b.mode or a.expanded ~= b.expanded
		or a.header_height ~= b.header_height then
		return false
	end
	for name, value in a.text :: { [string]: number } do
		if name ~= "width" and (b.text :: any)[name] ~= value then
			return false
		end
	end
	for key, anchors in a.controls :: { [string]: { [string]: number } } do
		for name, value in anchors do
			if (b.controls :: any)[key][name] ~= value then
				return false
			end
		end
	end
	return true
end

function M.same_destination(a: Layout.Geometry, b: Layout.Geometry): boolean
	return a.width == b.width and a.text.width == b.text.width and same_shape(a, b)
end

function M.editor_height(shown: Layout.Geometry, dest: Layout.Geometry, pending: Layout.Sample?, live_width: number?): number
	local h = math.max(shown.text.height, dest.text.height)
	local capped = dest.natural_height > dest.height + 0.01
	local expanded_need = dest.text.height
	local opening_to_expanded = not shown.expanded and dest.expanded
	local width = if live_width and live_width > 0 then live_width else dest.width
	local compact_w = if width > 0
		then math.max(0, width - Layout.BORDER * 2 - shown.compact_text.left - shown.compact_text.right)
		else shown.text.width

	if pending then
		local pending_h = math.min(Layout.TEXT_MAX_VIEWPORT, math.max(pending.wrapped_height, pending.line_height))
		if pending.wrapped_height > Layout.TEXT_MAX_VIEWPORT + 0.01 then
			capped = true
		end
		if not shown.expanded and not dest.expanded and (
			(compact_w > 0 and pending.unwrapped_width > compact_w)
			or pending.wrapped_height > pending.line_height + 0.01
		) then
			opening_to_expanded = true
			expanded_need = math.max(expanded_need, Layout.TEXT_MIN_VIEWPORT, pending_h)
		else
			expanded_need = math.max(expanded_need, pending_h)
		end
		h = math.max(h, expanded_need)
	end

	if opening_to_expanded and not capped and compact_w > 0 then
		local expanded_w = Layout.measurement(width).width
		if expanded_w > compact_w then
			local lh = math.max(1, if pending then pending.line_height else dest.line_height)
			local compact_fit = math.ceil(expanded_need * (expanded_w / compact_w) / lh) * lh + lh * 2
			h = math.max(h, compact_fit)
		end
	end

	return h
end

function M.editor_width(shown: Layout.Geometry, dest: Layout.Geometry, live_width: number?): number?
	if math.abs(shown.text.left - dest.text.left) <= 0.01
		and math.abs(shown.text.right - dest.text.right) <= 0.01 then
		return nil
	end
	local width = if live_width and live_width > 0 then live_width else dest.width
	if width > 0 then
		return math.max(0, width - Layout.BORDER * 2 - dest.text.left - dest.text.right)
	end
	if dest.text.width > 0 then
		return dest.text.width
	end
	return nil
end

function M.clip_height(shown: Layout.Geometry, dest: Layout.Geometry): number
	if not shown.expanded and dest.expanded then
		local inner_h = shown.height - Layout.BORDER * 2
		local leading_right = shown.controls.leading.left + shown.controls.leading.height
		if shown.text.left >= leading_right - 0.01 then
			local two_lines = math.min(dest.text.height, shown.line_height * 2)
			local room = math.min(two_lines, math.max(0, inner_h - shown.text.top))
			return math.max(shown.text.height, room)
		end
		local leading_top = inner_h - shown.controls.leading.bottom - shown.controls.leading.height
		local above_leading = math.max(0, leading_top - shown.text.top)
		return math.min(shown.text.height, above_leading)
	end
	return shown.text.height
end

local function is_single_line_growth(shown: Layout.Geometry, next: Layout.Geometry): boolean
	if not shown.expanded or not next.expanded then
		return false
	end
	if shown.header_height ~= next.header_height then
		return false
	end
	local delta = next.text.height - shown.text.height
	return delta > 0 and delta <= math.max(1, next.line_height) * 1.5 + 0.01
end

function M.use(target: ReadOnlyState<Layout.Geometry>, snap: State<number>?, settlement: ReadOnlyState<{ revision: number, status: string }>?, width: ReadOnlyState<number>?, written: ReadOnlyState<any>?)
	local motion = require("@self/motion")
	local initial = target:peek()
	local origin = ui.use_state(initial)
	local destination = ui.use_state(initial)
	local progress = ui.use_state(1)
	local active = ui.use_state(false)
	local frame = ui.computed(function(): Layout.Geometry
		return M.frame(origin:get(), destination:get(), progress:get())
	end)
	local run: any = nil
	local alive, generation = true, 0
	local snap_seen = if snap then snap:peek() else nil
	local settling = ui.use_state(false)
	local cancel_ack: (() -> ())? = nil
	-- Its width just moved (a column gliding beside it, the window resized):
	-- its lines rewrap at once, so its height follows them. What's written,
	-- or sent, just before still eases it.
	local width_seen = if width then width:peek() else 0
	local written_seen = if written then written:peek() else nil
	local width_until, written_until = 0, 0
	local function width_moving(): boolean
		if width then
			local w = width:peek()
			-- (Its first measure is no move.)
			if w ~= width_seen then
				if width_seen > 0 then
					width_until = ui.now() + AFTER_WIDTH_MS
				end
				width_seen = w
			end
		end
		if written then
			local now = written:peek()
			if now ~= written_seen then
				written_seen = now
				written_until = ui.now() + AFTER_WIDTH_MS
			end
		end
		return ui.now() < width_until and ui.now() >= written_until
	end
	if width then
		ui.effect(function()
			width:get()
			if written then
				written:get()
			end
			width_moving()
		end)
	end
	local function cancel()
		generation += 1
		if run then
			run:cancel()
			run = nil
		end
		active:set(false)
	end
	local function settle(next: Layout.Geometry)
		cancel()
		ui.batch(function()
			origin:set(next)
			destination:set(next)
			progress:set(1)
		end)
	end
	ui.effect(function()
		local next = target:get()
		local reduced = motion.reduced()
		if cancel_ack then cancel_ack(); cancel_ack = nil end
		if snap then
			local n = snap:get()
			if n ~= snap_seen then
				snap_seen = n
				settling:set(true)
			end
		end
		if reduced then
			settle(next)
			settling:set(false)
			return
		end
		if settling:peek() then
			local measured = if settlement then settlement:get() else { revision = 0, status = "ready" }
			settle(next)
			if measured.status == "ready" then
				local context, revision = snap_seen, measured.revision
				cancel_ack = ui.after(0, function()
					local current = if settlement then settlement:peek() else measured
					if alive and context == snap_seen and current.status == "ready"
						and current.revision == revision and M.same_destination(target:peek(), next) then
						settling:set(false)
					end
				end)
			end
			return
		end
		if M.same_destination(destination:peek(), next) then
			destination:set(next)
			return
		end
		local shown = frame:peek()
		-- Layout already applies width; an otherwise unchanged frame needs no run.
		if width_moving() or same_shape(shown, next) or is_single_line_growth(shown, next) then
			settle(next)
			return
		end
		cancel()
		local own = generation
		ui.batch(function()
			origin:set(shown)
			destination:set(next)
			progress:set(0)
			active:set(true)
		end)
		run = anime.animate(progress, motion.timed({
			value = 1,
			onComplete = function()
				if alive and generation == own then
					run = nil
					active:set(false)
				end
			end,
		}, "slow", "enter") :: TableParams)
	end)
	ui.on_cleanup(function()
		alive = false
		if cancel_ack then cancel_ack() end
		cancel()
	end)
	return { frame = frame, origin = origin, destination = destination, progress = progress, active = active, settling = settling }
end

return M
