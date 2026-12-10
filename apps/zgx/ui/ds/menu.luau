local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local Kbd = require("@self/kbd")
local glass = require("@self/glass")
local control = require("@self/control")
local Text = require("@self/text")
local SectionTitle = require("@self/section_title")
local Skeleton = require("@self/skeleton")
local icon_sizes = require("@self/icon_sizes")
local InlineError = require("@self/inline_error")

local M = {}

export type RowProps = {
	icon: (Icon.Name | () -> Icon.Name)?,
	lead: Node?,
	bare: boolean?,
	label: (string | Message | () -> string)?,
	description: (string | Message)?,
	shortcut: string?,
	checked: (State<boolean> | () -> boolean)?,
	-- With `checked`: one choice of a group (a sort), not a toggle.
	radio: boolean?,
	submenu: boolean?,
	danger: boolean?,
	disabled: boolean?,
	lit: (() -> boolean)?,
	trail: { Node }?,
	[any]: any,
}

local OWN = {
	icon = true,
	lead = true,
	bare = true,
	label = true,
	description = true,
	shortcut = true,
	checked = true,
	radio = true,
	submenu = true,
	danger = true,
	disabled = true,
	lit = true,
	trail = true,
}

-- The box a row's glyph sits in (a tile's size): every name starts at the
-- same place, with a glyph or without.
function M.glyph(name: Icon.Name | () -> Icon.Name, ink: (string | () -> any)?): Node
	return ui.div {
		w = "$zeron.menu.glyph.box",
		h = "$zeron.menu.glyph.box",
		shrink = 0,
		items = "center",
		justify = "center",
		color = ink or "$text.secondary",
		Icon { name = name, size = (ui.theme.get("zeron.menu.glyph.size") :: number) },
	}
end

local function empty_glyph(): Node
	return ui.div { w = "$zeron.menu.glyph.box", h = "$zeron.menu.glyph.box", shrink = 0 }
end

M.glyph_space = empty_glyph

function M.check(on: State<boolean> | () -> boolean): Node
	return ui.div {
		w = icon_sizes.sm,
		shrink = 0,
		items = "center",
		color = "$text.secondary",
		ui.show(on, Icon { name = "check", size = "sm" }),
	}
end

function M.chevron(): Node
	return ui.div { shrink = 0, color = "$text.tertiary", Icon { name = "alt-arrow-right", size = "sm" } }
end

function M.row_radius(): string
	return "$zeron.menu.row_radius"
end

function M.look(props: { [any]: any }, tall: boolean?): { [any]: any }
	props.w_full = true
	props.px = "$space.2"
	props.gap = "$space.2"
	props.rounded = M.row_radius()
	if tall then
		props.py = "$space.2"
		props.items = props.items or "start"
	else
		props.h = props.h or "$zeron.menu.row"
		props.items = props.items or "center"
	end
	if props.cursor == nil then
		props.cursor = "pointer"
	end
	if props.hover == nil then
		props.hover = { bg = "$hover" }
	end
	if props.active == nil then
		props.active = { bg = "$pressed" }
	end
	return props
end

function M.lights(props: { [any]: any }, i: number, lit: State<number>, els: { any }): { [any]: any }
	local enabled = not props.disabled
	props.bg = function()
		return if lit:get() == i then "$hover" else "transparent"
	end
	props.hover = {}
	props.active = if enabled then { bg = "$pressed" } else {}
	props.focus = { outline = 0, border = 0 }
	props.cursor = if enabled then "pointer" else "default"
	props.on_mount = function(el: Element)
		els[i] = el
	end
	props.on_focus = function()
		lit:set(i)
	end
	props.on_blur = function()
		if lit:peek() == i then
			lit:set(0)
		end
	end
	props.on_hover = function(inside: boolean)
		if inside and enabled and els[i] then
			els[i]:focus()
			lit:set(i)
		end
	end
	return props
end

function M.Row(props: RowProps): Node
	local p: { [any]: any } = {}
	for k, v in props do
		if not OWN[k] and type(k) ~= "number" then
			p[k] = v
		end
	end
	local enabled = not props.disabled
	local ink: any = if props.danger then "$danger" else "$text.primary"
	local glyph_ink: any = if props.danger then "$danger" else nil
	local tall = props.description ~= nil
	M.look(p, tall)
	if not enabled then
		p.cursor = "default"
		p.hover = {}
		p.active = {}
		-- The row dims (ds/control), its inks kept.
		glyph_ink = glyph_ink or "$text.secondary"
		p.opacity = "$zeron.disabled"
	end
	local hover: Styles? = p.hover
	if props.danger and enabled and hover and hover.bg == "$hover" then
		p.hover = { bg = "$zeron.menu.danger" }
		p.active = { bg = "$zeron.menu.danger" }
	end
	local lit = props.lit
	if lit then
		local wash = if props.danger then "$zeron.menu.danger" else "$hover"
		local rest: (Color | () -> Color)? = p.bg
		p.bg = function(): Color
			if lit() then
				return wash
			end
			if type(rest) == "function" then
				return rest()
			end
			return rest or "transparent"
		end
		p.hover = {}
	end
	p.label = p.label or (if type(props.label) == "string" or typeof(props.label) == "MessageUd" then props.label else nil)
	if props.checked then
		p.role = p.role or (if props.radio then "menuitemradio" else "menuitemcheckbox")
		p.checked = props.checked
	else
		p.role = p.role or "menuitem"
	end
	p.disabled = props.disabled

	if props.lead then
		table.insert(p, props.lead)
	elseif props.icon then
		table.insert(p, M.glyph(props.icon, glyph_ink))
	elseif not props.bare then
		table.insert(p, empty_glyph())
	end
	local own = 0
	for i, c in ipairs(props :: any) do
		own = i
		table.insert(p, c)
	end
	if own == 0 and props.label then
		local name = FadeText { props.label, style = "body", color = ink, grow = 1 }
		if props.description then
			table.insert(
				p,
				ui.column {
					grow = 1,
					min_w = 0,
					gap = "$zeron.space.hair",
					name,
					Text {
						props.description,
						literal = true,
						style = "caption",
						tone = "tertiary",
						wrap = true,
					},
				}
			)
		else
			table.insert(p, name)
		end
	end
	for _, t in props.trail or {} do
		table.insert(p, t)
	end
	if props.shortcut then
		table.insert(p, Kbd {
			keys = props.shortcut,
			tone = "quiet",
		})
	end
	if props.checked then
		table.insert(p, M.check(props.checked))
	end
	if props.submenu then
		table.insert(p, M.chevron())
	end
	return ui.row(p)
end

function M.Heading(props: { [any]: any }): Node
	local first = props.first == true
	return ui.row {
		w_full = true,
		-- (A first one has no room over it: its line and this make the height
		-- `line_height`, below, counts on.)
		h = if first then nil else "$zeron.menu.heading",
		pb = if first then "$zeron.space.tight" else nil,
		px = "$space.2",
		items = if first then "end" else "center",
		shrink = 0,
		aria_hidden = true,
		SectionTitle { props[1] },
	}
end

function M.Rule(_props: { [any]: any }?): Node
	return ui.div { h = control.HAIRLINE, w_full = true, shrink = 0, bg = "$border.subtle", aria_hidden = true }
end

function M.Group(props: { heading: (string | Message)?, [any]: any }): Node
	local p = table.clone(props) :: any
	local heading = p.heading
	p.heading = nil
	p.w_full = true
	p.p = p.p or "$space.1"
	p.gap = p.gap or "$zeron.list.gap"
	p.shrink = 0
	if heading then
		p.role = p.role or "group"
		p.label = p.label or heading
		table.insert(p, 1, M.Heading { heading, first = true })
	end
	return ui.column(p)
end

function M.List(props: { lines: Node, h: any, before: { Node }?, [any]: any }): Node
	local scroll: { [any]: any } = {
		w_full = true,
		overscroll = "contain",
		fade = { control.SCROLL_FADE, control.SCROLL_FADE },
		fade_overflow = true,
	}
	for k, v in props do
		if k ~= "lines" and k ~= "before" and k ~= "id" and type(k) ~= "number" then
			scroll[k] = v
		end
	end
	table.insert(scroll, props.lines)
	local col: { [any]: any } = { id = props.id, w_full = true, shrink = 0, p = "$space.1", gap = 0 }
	for _, n in props.before or {} do
		table.insert(col, n)
	end
	table.insert(col, ui.scroll(scroll))
	return ui.column(col)
end

-- A list's line in place of its rows, at a row's height and inset: what it
-- has nothing of, or (`failed`) why it couldn't be had.
function M.Note(props: { [number]: any, id: string?, failed: boolean? }): Node
	return ui.row {
		id = props.id,
		w_full = true,
		h = "$zeron.menu.row",
		px = "$space.2",
		items = "center",
		if props.failed then InlineError { props[1] } else Text { props[1], style = "caption", tone = "tertiary" },
	}
end

-- A list on its way: three rows' silhouettes, at a row's height and inset
-- with no wash, a small mark in the glyphs' column and a short bar on the
-- names' edge, so the rows land where they stood. `label` says so to
-- assistive technology.
local LOADING_WORDS = { 112, 148, 84 }
function M.Loading(props: { label: any? }): Node
	local col: { [any]: any } = {
		w_full = true,
		gap = "$zeron.list.gap",
		role = if props.label then "status" else nil,
		label = props.label,
	}
	for _, words in LOADING_WORDS do
		table.insert(
			col,
			ui.row(M.look {
				cursor = "default",
				aria_hidden = true,
				ui.div {
					w = "$zeron.menu.glyph.box",
					h = "$zeron.menu.glyph.box",
					shrink = 0,
					items = "center",
					justify = "center",
					Skeleton.Bar { w = icon_sizes.xs, h = icon_sizes.xs },
				},
				ui.row { grow = 1, min_w = 0, overflow = "hidden", items = "center", Skeleton.Bar { w = words, h = Skeleton.LINE } },
			})
		)
	end
	return ui.column(col)
end

-- How far a menu's shadow reaches over it: a native panel holds that room
-- too, and the system won't put it under the menu bar.
function M.shadow_above(): number
	local v: any = ui.theme.get("zeron.menu.shadow")
	local s = if type(v) == "table" and type(v[1]) == "table" then v[1] else v
	if type(s) ~= "table" or type(s.blur) ~= "number" then
		return 64
	end
	return math.max(0, s.blur * 1.5 + (s.spread or 0) - (s.y or 0))
end

-- A list's height in a panel with `room` (nil: any): as tall as it wants,
-- less what the panel's other rows leave it. `content` and `list`: refs on
-- the panel's content and on the list.
function M.fitted(want: () -> number, content: any, list: any, room: () -> number?, least: number): () -> number
	return function(): number
		local v = want()
		local most, all, own = room(), content.height, list.height
		if not most or not all or not own then
			return v
		end
		return math.min(v, math.max(least, most - (all - own)))
	end
end

-- The rows a list keeps however short of room it is, while it has them.
M.LEAST_ROWS = 4

-- Which side of its trigger a panel opens on: the one asked for while all
-- of it fits there, else the one with more room, so a list is never left a
-- sliver with the page free on the trigger's other side.
function M.side(prefer: string, below: number, above: number, need: number): string
	local there, other = below, above
	if prefer == "top" then
		there, other = above, below
	end
	if there >= need or there >= other then
		return prefer
	end
	return if prefer == "top" then "bottom" else "top"
end

-- A line's height there: a row's `row`, a heading's the theme's (a first
-- one's without the room over it).
local function line_height(line: string, i: number, row: number): number
	if line == "heading" then
		local heading = (ui.theme.get("zeron.menu.heading") :: number)
		local inset = (ui.theme.get("space.1") :: number)
		return if i == 1 then heading - inset else heading
	end
	return row
end
local function list_gap(): number
	return (ui.theme.get("zeron.list.gap") :: number)
end

function M.list_height(lines: { string }, rows: number, row: number): number
	local h, n, any = 0, 0, false
	local gap = list_gap()
	for i, line in lines do
		if line == "row" then
			n += 1
			if n > rows then
				break
			end
		end
		if any then
			h += gap
		end
		any = true
		h += line_height(line, i, row)
	end
	return h
end

-- Scroll a list (its scroll's `offset`) as little as brings its line `at`
-- into view whole, with the heading over it if one is (going up, a
-- section's first row shows under its name). `lines`, `rows` and `row` as
-- `M.list_height` takes them: the view is the height it gives. A list the
-- keys move a highlight through calls it as they move it (not as the
-- pointer does: a row it's over is in view, and the wheel is its own).
function M.reveal(offset: State<number>, lines: { string }, at: number, rows: number, row: number, standing: number?)
	if not lines[at] then
		return
	end
	local from = if at > 1 and lines[at - 1] == "heading" then at - 1 else at
	local gap = list_gap()
	local y, top = 0, 0
	for i = 1, at do
		if i > 1 then
			y += gap
		end
		if i == from then
			top = y
		end
		y += line_height(lines[i], i, row)
	end
	-- (`standing`: how tall the list really stands, where its room cut it.)
	local view = M.list_height(lines, rows, row)
	if standing and standing > 0 then
		view = math.min(view, standing)
	end
	-- (A heading and its row taller than the view: the row.)
	top = math.max(top, y - view)
	local o = offset:peek()
	if top < o then
		offset:set(top)
	elseif y > o + view then
		offset:set(y - view)
	end
end

function M.Panel(props: ContainerProps): Node
	local p = table.clone(props)
	p.p = p.p or 0
	p.gap = p.gap or 0
	glass.style(p, "menu")
	return ui.column(p)
end

-- The panel's props for zgx's own popovers (`ui.popover`, `ui.submenu`):
-- the glass and the edge-to-edge layout, added to `props`.
-- A menu's trigger: a press focuses it first (a menu's own press doesn't),
-- so it's where focus comes back as the menu closes.
function M.trigger(props: { [any]: any }): any
	local ref: any = props.ref or ui.ref()
	props.ref = ref
	local given: any = props.on_press
	props.on_press = function(...)
		local el = ref:peek()
		if el then
			el:focus()
		end
		if given ~= nil then
			(given :: any)(...)
		end
	end
	return props
end

-- A row's glyph on a quiet well, in the rows' glyph column: a file's icon,
-- wherever a list of them is searched.
function M.well(child: Child): Node
	return ui.div {
		w = "$zeron.menu.glyph.box",
		h = "$zeron.menu.glyph.box",
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = "$radius.md",
		bg = "$zeron.chip.well",
		color = "$text.secondary",
		child,
	}
end

function M.panel(props: { [any]: any }): { [any]: any }
	props.p = props.p or 0
	props.gap = props.gap or 0
	return glass.style(props, "menu")
end

local CORRIDOR_GRACE = 300
local CORRIDOR_CLOSE = 150
local CORRIDOR_SLACK = 12
local CORRIDOR_APEX = 10
local CORRIDOR_NUDGE = 2

export type Point = { x: number, y: number }

export type CorridorItem = {
	open: State<boolean>,
	show: () -> (),
	close: () -> (),
	-- Whether it holds itself open (the keys in its search): the pointer
	-- leaving doesn't close it then, though another row still takes over.
	holding: (() -> boolean)?,
	trigger: Element?,
	panel: Element?,
}

export type Corridor = {
	register: (self: Corridor, open: State<boolean>, show: () -> (), close: () -> (), holding: (() -> boolean)?) -> CorridorItem,
	unregister: (self: Corridor, item: CorridorItem) -> (),
	mount_trigger: (self: Corridor, item: CorridorItem, el: Element) -> (),
	mount_panel: (self: Corridor, item: CorridorItem, el: Element?) -> (),
	enter_trigger: (self: Corridor, item: CorridorItem) -> (),
	move_trigger: (self: Corridor, item: CorridorItem, p: Point) -> (),
	leave_trigger: (self: Corridor, item: CorridorItem) -> (),
	click_trigger: (self: Corridor, item: CorridorItem) -> (),
	enter_panel: (self: Corridor, item: CorridorItem) -> (),
	leave_panel: (self: Corridor, item: CorridorItem) -> (),
	move_parent: (self: Corridor, p: Point) -> (),
	leave_parent: (self: Corridor) -> (),
	opened: (self: Corridor, item: CorridorItem) -> (),
	closed: (self: Corridor, item: CorridorItem) -> (),
	close_all: (self: Corridor) -> (),
	cleanup: (self: Corridor) -> (),
}

function M.toward(o: Point, p: Point, b: Element, left: boolean): boolean
	local bx, by, bw, bh = b.x, b.y, b.width, b.height
	if not (bx and by and bw and bh) then
		return false
	end
	local edge = if left then bx + bw else bx
	local dir = if left then -1 else 1
	local distance = (edge - o.x) * dir
	local advance = (p.x - o.x) * dir
	if distance <= 0 or advance <= 0 or advance > distance + CORRIDOR_SLACK then
		return false
	end
	local f = math.min(advance / distance, 1)
	local y0 = o.y - CORRIDOR_APEX
	local y1 = o.y + CORRIDOR_APEX
	local top = y0 + (by - CORRIDOR_SLACK - y0) * f
	local bottom = y1 + (by + bh + CORRIDOR_SLACK - y1) * f
	return p.y >= top and p.y <= bottom
end

function M.corridor(): Corridor
	local items: { CorridorItem } = {}
	local active: CorridorItem? = nil
	local origin: Point? = nil
	local over_trigger: CorridorItem? = nil
	local over_panel: CorridorItem? = nil
	local pending_switch: CorridorItem? = nil
	local pending_at: Point? = nil
	local cancel_grace: (() -> ())? = nil
	local cancel_close: (() -> ())? = nil

	local function stop_grace()
		if cancel_grace then
			cancel_grace()
			cancel_grace = nil
		end
		pending_switch = nil
		pending_at = nil
	end

	local function stop_close()
		if cancel_close then
			cancel_close()
			cancel_close = nil
		end
	end

	local function live_active(): CorridorItem?
		if active and not active.open:peek() then
			active = nil
			origin = nil
			stop_grace()
			stop_close()
		end
		return active
	end

	local function is_left(item: CorridorItem): boolean
		local trig = item.trigger
		local panel = item.panel
		return trig ~= nil
			and panel ~= nil
			and panel.x ~= nil
			and trig.x ~= nil
			and (panel.x :: number) < (trig.x :: number)
	end

	local function activate(item: CorridorItem)
		stop_grace()
		stop_close()
		for _, other in items do
			if other ~= item and other.open:peek() then
				other.close()
			end
		end
		if active ~= item then
			origin = nil
		end
		active = item
		if not item.open:peek() then
			item.show()
		end
	end

	local function held(item: CorridorItem): boolean
		return item.holding ~= nil and item.holding()
	end

	local function schedule_close()
		if cancel_close or cancel_grace then
			return
		end
		local cur = live_active()
		if not cur or over_trigger == cur or over_panel == cur or held(cur) then
			return
		end
		cancel_close = ui.after(CORRIDOR_CLOSE, function()
			cancel_close = nil
			local now = live_active()
			if now and over_trigger ~= now and over_panel ~= now and not cancel_grace and not held(now) then
				now.close()
				if active == now then
					active = nil
					origin = nil
				end
			end
		end)
	end

	local function arm_grace(target: CorridorItem?, p: Point)
		stop_close()
		if cancel_grace then
			cancel_grace()
			cancel_grace = nil
		end
		pending_switch = target
		pending_at = p
		cancel_grace = ui.after(CORRIDOR_GRACE, function()
			cancel_grace = nil
			local waiting = pending_switch
			pending_switch = nil
			pending_at = nil
			if waiting and over_trigger == waiting then
				activate(waiting)
				return
			end
			local now = live_active()
			if now and over_trigger ~= now and over_panel ~= now then
				if over_trigger then
					activate(over_trigger)
				elseif not held(now) then
					now.close()
					if active == now then
						active = nil
						origin = nil
					end
				end
			end
		end)
	end

	local self = {} :: Corridor

	function self:register(open: State<boolean>, show: () -> (), close: () -> (), holding: (() -> boolean)?): CorridorItem
		local item: CorridorItem = {
			open = open,
			show = show,
			close = close,
			holding = holding,
			trigger = nil,
			panel = nil,
		}
		table.insert(items, item)
		return item
	end

	function self:unregister(item: CorridorItem)
		for i, existing in items do
			if existing == item then
				table.remove(items, i)
				break
			end
		end
		if over_trigger == item then
			over_trigger = nil
		end
		if over_panel == item then
			over_panel = nil
		end
		if pending_switch == item then
			stop_grace()
		end
		if active == item then
			stop_grace()
			stop_close()
			active = nil
			origin = nil
		end
	end

	function self:mount_trigger(item: CorridorItem, el: Element)
		item.trigger = el
	end

	function self:mount_panel(item: CorridorItem, el: Element?)
		item.panel = el
	end

	function self:enter_trigger(item: CorridorItem)
		over_trigger = item
		local cur = live_active()
		if not cur or cur == item then
			stop_grace()
			stop_close()
			activate(item)
			return
		end
		if origin and cur.panel then
			return
		end
		activate(item)
	end

	function self:move_trigger(item: CorridorItem, p: Point)
		over_trigger = item
		local cur = live_active()
		if not cur then
			activate(item)
			origin = p
			return
		end
		if cur == item then
			origin = p
			stop_grace()
			stop_close()
			return
		end
		local panel = cur.panel
		if origin and panel then
			local left = is_left(cur)
			if M.toward(origin, p, panel, left) then
				local dir = if left then -1 else 1
				local was = pending_at
				local forward = if was then (p.x - was.x) * dir else CORRIDOR_NUDGE
				if pending_switch == item and forward <= -CORRIDOR_NUDGE then
					activate(item)
					origin = p
					return
				end
				if pending_switch ~= item or forward >= CORRIDOR_NUDGE or not cancel_grace then
					arm_grace(item, p)
				end
				return
			end
		end
		activate(item)
		origin = p
	end

	function self:leave_trigger(item: CorridorItem)
		if over_trigger == item then
			over_trigger = nil
		end
		schedule_close()
	end

	function self:click_trigger(item: CorridorItem)
		activate(item)
	end

	function self:enter_panel(item: CorridorItem)
		over_panel = item
		if live_active() == item then
			stop_grace()
			stop_close()
			origin = nil
		end
	end

	function self:leave_panel(item: CorridorItem)
		if over_panel == item then
			over_panel = nil
		end
		schedule_close()
	end

	function self:move_parent(p: Point)
		if over_trigger then
			return
		end
		local cur = live_active()
		if not cur or over_panel == cur then
			return
		end
		local panel = cur.panel
		if origin and panel then
			local left = is_left(cur)
			if M.toward(origin, p, panel, left) then
				local dir = if left then -1 else 1
				local was = pending_at
				local forward = if was then (p.x - was.x) * dir else CORRIDOR_NUDGE
				if was and forward <= -CORRIDOR_NUDGE then
					stop_grace()
					schedule_close()
				elseif not cancel_grace or pending_switch ~= nil or forward >= CORRIDOR_NUDGE then
					arm_grace(nil, p)
				end
				return
			end
		end
		stop_grace()
		schedule_close()
	end

	function self:leave_parent()
		schedule_close()
	end

	function self:opened(item: CorridorItem)
		stop_grace()
		stop_close()
		for _, other in items do
			if other ~= item and other.open:peek() then
				other.close()
			end
		end
		if active ~= item then
			origin = nil
		end
		active = item
	end

	function self:closed(item: CorridorItem)
		item.panel = nil
		if over_panel == item then
			over_panel = nil
		end
		if active == item then
			stop_grace()
			stop_close()
			active = nil
			origin = nil
		end
	end

	function self:close_all()
		stop_grace()
		stop_close()
		for _, item in items do
			if item.open:peek() then
				item.close()
			end
		end
		active = nil
		origin = nil
		over_trigger = nil
		over_panel = nil
	end

	function self:cleanup()
		stop_grace()
		stop_close()
		active = nil
		origin = nil
		over_trigger = nil
		over_panel = nil
	end

	return self
end

-- A row's "⋯" menu: the panel under its button, at the button's end, at the
-- menus' width. `ui.menu(Menu.more { open = state, anchor = button, … })`.
function M.more(props: { [any]: any }): { [any]: any }
	props.placement = props.placement or { side = "bottom", align = "end", offset = 4 }
	props.w = props.w or "$zeron.menu.width"
	return M.panel(props)
end

-- Focus back on `ref`'s control once what stood in for it is gone (a rename
-- done), so the keyboard carries on from there.
function M.refocus(ref: any)
	ui.after(0, function()
		local el = ref:peek()
		if el then
			el:focus()
		end
	end)
end

return M
