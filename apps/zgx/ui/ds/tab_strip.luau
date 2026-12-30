local motion = require("@self/motion")

local function id_of(key: string, what: string): string
	return `{(string.gsub(key, "_", "-"))}-{what}`
end

local M = {}

local function gap(): number
	return (ui.theme.get("zeron.space.hair") :: number?) or 2
end

local function left_in(list: { string }, width: (string) -> number, id: string): number
	local x = 0
	for _, k in list do
		if k == id then
			return x
		end
		x += width(k) + gap()
	end
	return x
end

function M.Wash(lit: () -> boolean): Node
	local on = ui.computed(function(): number
		return if lit() then 1 else 0
	end)
	return ui.div {
		absolute = true,
		left = 0,
		top = 0,
		right = 0,
		bottom = 0,
		rounded = "$radius.lg",
		bg = "$hover",
		pointer_events = "none",
		opacity = motion.tween(on, motion.hover()),
	}
end

function M.keys(id: string, list: () -> { string }, go: (id: string) -> (), ref_of: (id: string) -> any): (e: any) -> boolean
	return function(e: any): boolean
		if e.shift or e.ctrl or e.alt or e.meta then
			return false
		end
		local tabs = list()
		local at = table.find(tabs, id)
		if not at or #tabs == 0 then
			return false
		end
		local to = if e.key == "ArrowLeft"
			then math.max(1, at - 1)
			elseif e.key == "ArrowRight" then math.min(#tabs, at + 1)
			elseif e.key == "Home" then 1
			elseif e.key == "End" then #tabs
			else nil
		if not to then
			return false
		end
		local next_id = tabs[to]
		if next_id ~= id then
			go(next_id)
			local r = ref_of(next_id)
			local el = if r then r:peek() else nil
			if el then
				el:focus()
			end
		end
		return true
	end
end

export type HighlightProps = {
	key: string,
	order: () -> { string },
	width: (id: string) -> number,
	content: any,
	selected: () -> string?,
	h: number,
	rounded: string,
	hidden: (() -> boolean)?,
}

function M.Highlight(props: HighlightProps): Node
	local function chosen(): string
		return props.selected() or ""
	end
	local function measured(): boolean
		local _ = props.content.width
		local id = props.selected()
		if not id then
			return false
		end
		for _, k in props.order() do
			if props.width(k) <= 0 then
				return false
			end
			if k == id then
				return true
			end
		end
		return false
	end
	local pill = ui.presence(function(): string?
		return if measured() then "on" else nil
	end, function(): Node
		return ui.div {
			id = id_of(props.key, "chosen"),
			h = props.h,
			rounded = props.rounded,
			bg = "$zeron.selected.flat.bg",
			pointer_events = "none",
			x = motion.spring(ui.computed(function(): number
				return left_in(props.order(), props.width, chosen())
			end), motion.TAB_SLIDE_SPRING),
			w = motion.spring(ui.computed(function(): number
				return props.width(chosen())
			end), motion.TAB_SLIDE_SPRING),
			opacity = function(): number
				return if props.hidden and props.hidden() then 0 else 1
			end,
		}
	end)
	return ui.div { absolute = true, left = 0, top = 0, pointer_events = "none", pill }
end

export type Props = {
	key: string,
	items: () -> { string },
	width: (id: string) -> number,
	content: any,
	offset: State<number>,
	selected: () -> string?,
	face: (id: string) -> Node,
	commit: (id: string, index: number) -> (),
	on_away: ((away: boolean) -> ())?,
	h: number,
	rounded: string,
}

type Phase = "idle" | "lifted" | "away" | "settling"

function M.new(props: Props)
	local held = ui.use_state(nil :: string?)
	local phase = ui.use_state("idle" :: Phase)
	local at = ui.use_state(1)
	local from_at = 1
	local grab, pointer = 0, 0
	local dropped = false
	local settle: any = nil
	local frame, ghost = ui.ref(), ui.ref()
	local held_w = 0
	local function width(id: string): number
		return if id == held:peek() then held_w else props.width(id)
	end

	local order = ui.computed(function(): { string }
		local raw = props.items()
		local list = raw
		local n_raw = #raw
		if n_raw > 1 then
			local seen: { [string]: boolean } = {}
			local dirty = false
			for i = 1, n_raw do
				local k = raw[i]
				if k == nil or seen[k] then
					dirty = true
					break
				end
				seen[k] = true
			end
			if dirty then
				table.clear(seen)
				local deduped: { string } = {}
				for i = 1, n_raw do
					local k = raw[i]
					if k ~= nil and not seen[k] then
						seen[k] = true
						table.insert(deduped, k)
					end
				end
				list = deduped
			end
		end
		local id = held:get()
		if not id then
			return list
		end
		local away = phase:get() == "away"
		local out: { string } = {}
		for _, k in list do
			if k ~= id then
				table.insert(out, k)
			end
		end
		if #out == #list then
			return list
		end
		if away then
			return out
		end
		table.insert(out, math.clamp(at:get(), 1, #out + 1), id)
		return out
	end)

	local function view_w(): number
		return frame.width or 0
	end

	local edge_run: any = nil
	local edge_dir = 0
	local place: () -> ()
	local function stop_edge()
		if edge_run then
			edge_run:cancel()
			edge_run = nil
		end
		edge_dir = 0
	end
	local function edge_scroll()
		local view = view_w()
		local most = (props.content.width or 0) - view
		local dir = 0
		if phase:peek() == "lifted" and most > 0 then
			if pointer < motion.TAB_EDGE then
				dir = -1
			elseif pointer > view - motion.TAB_EDGE then
				dir = 1
			end
		end
		if dir == edge_dir then
			return
		end
		stop_edge()
		edge_dir = dir
		if dir == 0 then
			return
		end
		local to = if dir < 0 then 0 else most
		local far = math.abs(to - props.offset:peek())
		if far < 1 then
			return
		end
		edge_run = anime.animate(props.offset, {
			value = to,
			duration = far / motion.TAB_EDGE_SPEED * 1000,
			ease = "linear",
			onUpdate = function()
				place()
			end,
		})
	end

	function place()
		local id = held:peek()
		if not id or phase:peek() ~= "lifted" then
			return
		end
		local w = held_w
		local x = math.clamp(pointer - grab, 0, math.max(0, view_w() - w))
		anime.utils.set(ghost, { x = x })
		local from = x + props.offset:peek()
		local to = from + w
		local before, left, past = 0, 0, false
		for _, k in order:peek() do
			local kw = width(k)
			if k == id then
				past = true
			else
				local middle = left + kw / 2
				if (past and to > middle) or (not past and from >= middle) then
					before += 1
				end
			end
			left += kw + gap()
		end
		if at:peek() ~= before + 1 then
			at:set(before + 1)
		end
		edge_scroll()
	end

	local function set_phase(to: Phase)
		local was = phase:peek()
		if was == to then
			return
		end
		phase:set(to)
		if props.on_away and (was == "away") ~= (to == "away") then
			props.on_away(to == "away")
		end
	end
	local function present(id: string): boolean
		return table.find(props.items(), id) ~= nil
	end

	local function finish()
		stop_edge()
		settle = nil
		held:set(nil)
		set_phase("idle")
	end

	local function settle_in()
		local id = held:peek()
		if not id then
			return finish()
		end
		stop_edge()
		set_phase("settling")
		local x = left_in(order:peek(), width, id) - props.offset:peek()
		if motion.reduced_now() then
			anime.utils.set(ghost, { x = x })
			return finish()
		end
		settle = anime.animate(ghost, {
			x = x,
			ease = motion.tab_ease(),
			onComplete = function()
				finish()
			end,
		})
	end

	local self = {}
	self.order = order

	function self.busy(): boolean
		return held:peek() ~= nil
	end

	function self.press(e: any)
		grab = e.local_x
	end

	function self.begin(id: string)
		if settle then
			settle:cancel()
			settle = nil
		end
		local list = props.items()
		from_at = table.find(list, id) or 1
		dropped = false
		held_w = props.width(id)
		local x = left_in(list, props.width, id) - props.offset:peek()
		pointer = x + grab
		anime.utils.set(ghost, { x = x })
		at:set(from_at)
		held:set(id)
		set_phase("lifted")
	end

	function self.ended(_payload: any?, accepted: boolean?)
		local id = held:peek()
		if dropped or not id then
			return
		end
		if (phase:peek() == "away" and accepted) or not present(id) then
			return finish()
		end
		at:set(from_at)
		set_phase("lifted")
		settle_in()
	end

	local function lifted_look(id: string, shadow: string): Node
		return ui.div {
			rounded = props.rounded,
			bg = "$background",
			shadow = shadow,
			ui.row {
				w = held_w,
				h = props.h,
				rounded = props.rounded,
				bg = if props.selected() == id then "$zeron.selected.flat.bg" else "$hover",
				color = "$text.primary",
				props.face(id),
			},
		}
	end

	function self.preview(id: string): Node
		return ui.div {
			absolute = true,
			opacity = function(): number
				return if phase:get() == "away" then 1 else 0
			end,
			lifted_look(id, "$shadow.sm"),
		}
	end

	function self.opacity(id: string): number
		return if held:get() == id then 0 else 1
	end

	local function carried(payload: any): boolean
		local id = held:peek()
		return id ~= nil and type(payload) == "table" and payload[props.key] == id
	end

	local function track(e: any)
		local el = frame:peek()
		local r = if el then ui.window_rect(el) else nil
		if r then
			pointer = e.x - r.x
		end
	end

	function self.zone(p: { [any]: any }): { [any]: any }
		p.drop_when = carried
		p.on_drag_over = function(_payload: any, e: any)
			track(e)
			if phase:peek() == "away" then
				set_phase("lifted")
			end
			place()
		end
		p.on_drag_leave = function()
			if phase:peek() == "lifted" then
				stop_edge()
				set_phase("away")
			end
		end
		p.on_drop = function(payload: any, e: any)
			local id = held:peek()
			if not id or not carried(payload) then
				return
			end
			if not present(id) then
				dropped = true
				return finish()
			end
			track(e)
			if phase:peek() ~= "lifted" then
				set_phase("lifted")
			end
			place()
			dropped = true
			local to = at:peek()
			if to ~= from_at then
				props.commit(id, to)
			end
			settle_in()
		end
		return p
	end

	local lift = ui.computed(function(): number
		return if phase:get() == "lifted" then motion.TAB_LIFT else 1
	end)
	local layer = ui.div {
		id = id_of(props.key, "lifted"),
		ref = ghost,
		absolute = true,
		left = 0,
		top = 0,
		pointer_events = "none",
		opacity = function(): number
			local ph = phase:get()
			return if held:get() and (ph == "lifted" or ph == "settling") then 1 else 0
		end,
		scale = motion.tween(lift, motion.TAB_LIFT_TWEEN),
		ui.presence(function(): string
			return held:get() or ""
		end, function(id: string): Node
			if id == "" then
				return ui.div {}
			end
			return lifted_look(id, "$shadow.md")
		end),
	}

	function self.Frame(scroll: Node): Node
		return ui.row {
			ref = frame,
			relative = true,
			grow = 1,
			min_w = 0,
			h = props.h,
			items = "center",
			scroll,
			layer,
		}
	end

	function self.Highlight(): Node
		return M.Highlight {
			key = props.key,
			order = function(): { string }
				return order:get()
			end,
			width = width,
			content = props.content,
			selected = props.selected,
			h = props.h,
			rounded = props.rounded,
			hidden = function(): boolean
				local ph = phase:get()
				return held:get() ~= nil and held:get() == props.selected() and (ph == "lifted" or ph == "settling")
			end,
		}
	end

	return self
end

return M
