-- A strip of tabs: the chosen tab's wash, one pill gliding to the tab that
-- takes it (the session tabs' and the panel's), and tabs that reorder by
-- dragging, as Safari's and Arc's do (the panel's).
--
-- Dragged, a tab rises a little (larger, its shadow deeper) and follows the
-- pointer along the strip, held to its line and kept inside it; the others
-- slide aside as its leading edge passes their middle, and let go it
-- settles into its place, which the strip keeps then (`commit`, once). It leaves the strip as
-- it's grabbed: one tab, the lifted one, and where it would land a gap its
-- width. Carried off the strip, the drag is the platform's again (its
-- preview follows the pointer) and the gap closes; brought back, it opens
-- where the tab is held; let go over nothing (or Escape), the tab flies back
-- into its gap. (The pointer is followed through the native drag's moves
-- over the strip: zgx gives Luau no way to start a native drag mid-gesture.)
--
--   TabStrip.Highlight {         the chosen tab's wash: first in the tabs'
--     key, order, width,         row, which is `relative`
--     content, selected,
--     h, rounded, hidden? }
--
--   local strip = TabStrip.new {
--     key = "panel_tab",          -- the payload's field naming a tab of it
--     items = () -> { string },   -- the tabs' ids in order (tracked)
--     width = (id) -> number,     -- a tab's width as laid out (a ref's)
--     content = ref,              -- the row the tabs are in (its width)
--     offset = State<number>,     -- the scroll's offset
--     selected = () -> string?,   -- the chosen tab
--     face = (id) -> Node,        -- what a tab shows, still (made afresh)
--     commit = (id, index) -> (), -- dropped on the strip: its new place
--     on_away = (away) -> (),     -- (optional) carried off the strip, or back
--     h = 28, rounded = "$radius.lg",
--   }
--   strip.order               the ids as the strip shows them: `ui.each` it
--   strip.Frame(scroll)       the scroll, with the lifted tab over it
--   strip.Highlight()         the chosen tab's wash (hidden while it's lifted)
--   strip.zone(props)         the strip's props, with its drop handlers
--   strip.press(e)            a tab's `on_press`: where it was grabbed
--   strip.begin(id)           a tab's `on_drag`, before its payload
--   strip.ended(_, accepted)  a tab's `on_drag_end`
--   strip.preview(id)         a tab's `drag_preview`: shown off the strip
--   strip.opacity(id)         a tab's: gone while it's carried (its gap)
--   strip.busy()              (untracked) a tab carried or settling
--
--   TabStrip.Wash(lit, rounded?)  a tab's hover wash, fading
--   TabStrip.keys(id, list, go, ref_of)   a tab's `on_key`: arrows, Home, End
--
-- The tab itself, as the session tabs and the panel's share it:
--
--   TabStrip.Chip { … }         a tile, a title and an end slot, with the
--                               strip's drag, its keys and a context menu
--   TabStrip.EndSlot { … }      × under the pointer, else what the tab says
--   TabStrip.Face(tile, title)  the same, still (lifted, or a drag's preview)
--   TabStrip.Band { … }         the scroll, its row, the wash and the tabs

local motion = require("@self/motion")
local control = require("@self/control")
local Icon = require("@self/icon")
local IconButton = require("@self/icon_button").IconButton
local FadeText = require("@self/fade_text")
local ContextMenu = require("@self/context_menu")

local function id_of(key: string, what: string): string
	return `{(string.gsub(key, "_", "-"))}-{what}`
end

local M = {}

local function gap(): number
	return (ui.theme.get("zeron.space.hair") :: number)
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

-- A tab's hover wash, under its content, fading in and out (`motion.hover`). (The tab is `relative`; this comes first in it.)
function M.Wash(lit: () -> boolean, rounded: any?): Node
	local on = ui.computed(function(): number
		return if lit() then 1 else 0
	end)
	return ui.div {
		absolute = true,
		left = 0,
		top = 0,
		right = 0,
		bottom = 0,
		rounded = rounded or "$radius.lg",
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
			end), motion.SPRINGS.control),
			w = motion.spring(ui.computed(function(): number
				return props.width(chosen())
			end), motion.SPRINGS.control),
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

-- A strip tab's measures: its height, its end slot, how long its title runs.
M.CHIP_H, M.SLOT, M.LABEL_MAX = control.SCALE.sm, 20, 160
-- A tab's words and tile, as far in from its ends as the tile is from its top.
local CHIP_INSET = ui.raw((M.CHIP_H - M.SLOT) / 2, "half of what a tab's height leaves round its tile")

export type EndSlotProps = {
	hovered: State<boolean>,
	close: {
		label: Label,
		-- (A function: read as the × is made.)
		tooltip: (string | false | () -> string)?,
		tooltip_side: ("top" | "bottom")?,
		on_click: () -> (),
	},
	-- What it says away from the pointer ("" or nil: nothing), and how.
	state: () -> string?,
	state_node: (which: string) -> Node,
	-- Its width and height, for a chip that isn't `CHIP_H` tall.
	size: number?,
}

-- A tab's end: its × under the pointer; else what `state` says.
function M.EndSlot(p: EndSlotProps): Node
	local size = p.size or M.SLOT
	return ui.row {
		w = size,
		h = size,
		shrink = 0,
		items = "center",
		justify = "center",
		ui.presence(function(): string
			return if p.hovered:get() then "close" else p.state() or ""
		end, function(which: string): Node
			if which == "" then
				return ui.div {}
			elseif which ~= "close" then
				return p.state_node(which)
			end
			local tip = p.close.tooltip
			return IconButton {
				label = p.close.label,
				tooltip = if type(tip) == "function" then tip() else tip,
				tooltip_side = p.close.tooltip_side,
				size = "sm",
				tone = "quiet",
				w = size,
				h = size,
				rounded = "$radius.sm",
				on_click = p.close.on_click,
				Icon { name = "close", size = "xs" },
			}
		end, { shrink = 0 }),
	}
end

-- What a tab shows, still: its tile and title, room kept for its end.
function M.Face(tile: Node, title: any): Node
	return ui.row {
		grow = 1,
		min_w = 0,
		h_full = true,
		pl = CHIP_INSET,
		pr = CHIP_INSET,
		gap = "$zeron.space.tight",
		items = "center",
		tile,
		FadeText { title, style = "caption_strong", max_w = M.LABEL_MAX, min_w = 0, grow = 1 },
	}
end

export type ChipProps = {
	id: string,
	ref: any,
	label: any,
	selected: () -> boolean,
	hovered: State<boolean>,
	-- Something held over it that it would take: washed as if hovered.
	held: State<boolean>?,
	-- The `TabStrip.new` it's in. None: a strip that carries its tabs itself,
	-- by `extra`'s drag handlers.
	strip: any?,
	key: string,
	tile: Node,
	title: () -> string,
	end_slot: Node,
	on_click: () -> (),
	on_aux_click: ((e: any) -> ())?,
	on_key: ((e: any) -> boolean)?,
	-- What its drag carries.
	payload: (() -> any)?,
	menu: { label: Label, items: () -> { any } },
	-- False: no wash or press of its own, for a strip that fills its tabs
	-- itself (`extra.bg`).
	wash: boolean?,
	-- How long its title runs, and its context menu's ring.
	label_max: number?,
	ring: any?,
	-- Merged into the tab last (a drop target's handlers, a plugin's class).
	extra: { [string]: any }?,
}

-- A tab of a strip: chosen, it stands on the strip's wash, which glides to
-- it; the others take the hover wash, their ink brightening. Pressed, any
-- darkens. Dragged, it lifts and follows the pointer (`TabStrip.new`).
function M.Chip(p: ChipProps): Node
	local strip, id = p.strip, p.key
	local washed = p.wash ~= false
	local row: { [any]: any } = {
		id = p.id,
		ref = p.ref,
		role = "tab",
		label = p.label,
		selected = p.selected,
		h = M.CHIP_H,
		shrink = 0,
		pl = CHIP_INSET,
		pr = CHIP_INSET,
		gap = "$zeron.space.tight",
		items = "center",
		rounded = "$radius.lg",
		cursor = "pointer",
		relative = true,
		active = if washed then { bg = "$pressed" } else nil,
		color = function(): string
			return if p.selected() or p.hovered:get() then "$text.primary" else "$text.secondary"
		end,
		on_hover = function(inside: boolean)
			p.hovered:set(inside)
		end,
		on_click = p.on_click,
		on_aux_click = p.on_aux_click,
		focus = if p.on_key then control.ring else nil,
		on_key = p.on_key,
		if washed
			then M.Wash(function(): boolean
				return (p.hovered:get() or (p.held ~= nil and p.held:get())) and not p.selected()
			end)
			else nil,
		p.tile,
		FadeText { p.title, style = "caption_strong", max_w = p.label_max or M.LABEL_MAX, min_w = 0 },
		p.end_slot,
	}
	if strip then
		row.on_press = function(e: any)
			strip.press(e)
		end
		row.on_drag = function(): any
			strip.begin(id)
			return (p.payload :: () -> any)()
		end
		row.drag_preview = function(): Node
			return strip.preview(id)
		end
		row.on_drag_end = function(payload: any, accepted: boolean)
			strip.ended(payload, accepted)
		end
		row.opacity = function(): number
			return strip.opacity(id)
		end
	end
	for k, v in p.extra or {} do
		row[k] = v
	end
	return ContextMenu {
		label = p.menu.label,
		ring = p.ring or "$radius.lg",
		shrink = 0,
		items = p.menu.items,
		ui.row(row),
	}
end

export type BandProps = {
	strip: any,
	-- The tabs' row (its width: what `TabStrip.new` reads as `content`).
	content: any,
	-- The scroll view's own props (its `offset`, its fades).
	scroll: { [any]: any },
	list: any,
	tab: (item: any, i: number) -> Node,
	key: (item: any) -> string,
	-- After the tabs, in the scroll.
	after: { Node }?,
}

-- A strip's scroll: the row of tabs, the chosen one's wash under them.
function M.Band(p: BandProps): Node
	local row: { [any]: any } = {
		ref = p.content,
		relative = true,
		gap = "$zeron.space.hair",
		items = "center",
		p.strip.Highlight(),
		ui.each(p.list, p.tab, {
			key = p.key,
			direction = "row",
			gap = "$zeron.space.hair",
			animate = motion.tab_slide(),
		}),
	}
	for _, node in p.after or {} do
		table.insert(row, node)
	end
	local scroll = table.clone(p.scroll)
	scroll.grow = 1
	scroll.min_w = 0
	scroll.h = M.CHIP_H
	table.insert(scroll, ui.row(row))
	return p.strip.Frame(ui.scroll_x(scroll))
end

return M
