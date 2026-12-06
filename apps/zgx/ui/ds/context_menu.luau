local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local RollText = require("@self/roll_text")
local Kbd = require("@self/kbd")
local Menu = require("@self/menu")
local menu_point = require("@self/menu_point")
local SafeTriangle = require("@self/safe_triangle")
local glass_of = require("@self/glass")
local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")

export type Entry = {
	label: (string | Message)?,
	icon: Icon.Name?,
	shortcut: string?,
	on_select: (() -> ())?,
	danger: boolean?,
	confirm: (string | Message)?,
	disabled: (boolean | string | Message)?,
	checked: (() -> boolean)?,
	keep_open: boolean?,
	submenu: { Entry }?,
	lead: (() -> Node)?,
	detail: { icon: Icon.Name?, text: string }?,
	heading: (string | Message)?,
	separator: boolean?,
}
export type At = { x: number, y: number, local_x: number, local_y: number }
export type Props = {
	items: (at: At) -> { Entry }?,
	open: State<boolean>?,
	ring: string?,
	label: Label?,
	width: number?,
	still: { Entry }?,
	hook: ((open_at: (x: number, y: number) -> boolean) -> ())?,
	[any]: any,
}

local WIDTH = "$zeron.menu.width"
-- Typing: how long between letters they still make one name (as zgx's own
-- menus and AppKit's).
local TYPEAHEAD = 750
local ARM_GUARD = 300
local BLINK = 50

local function rule(): Node
	return Menu.Rule()
end
local function heading(name: string): Node
	return Menu.Heading { name, first = true }
end

-- One open menu's panel (the root, or a submenu): its rows, the keys among
-- them, and the submenus they open. `chain` is shared by every level of one
-- menu: how to close it all, and whether the key being handled is why a
-- submenu opens or closes now.
type Chain = { close: () -> (), by_key: boolean }
-- A level's props: its entries; `back`, a submenu's, out to its trigger;
-- `keyed`, opened from the keys (its first item lit); `live`, whether this
-- level still shows; and, a submenu's, telling its trigger's level where it
-- is, that the pointer reached it, and how the keys go into it, and asking
-- for the row that opened it.
type PanelProps = {
	entries: { Entry },
	chain: Chain,
	back: (() -> ())?,
	keyed: () -> boolean,
	live: () -> boolean,
	placed: ((el: Element) -> ())?,
	entered: (() -> ())?,
	ready: ((go_in: () -> ()) -> ())?,
	opener: (() -> Element?)?,
	-- Drawn in place, not opened (the gallery's specimen): its submenus'
	-- rows only, nothing focused as it shows.
	still: boolean?,
}
-- The items the keys stop at, in order: each its element (once mounted),
-- whether it can be chosen, and a submenu's open state.
-- A submenu's trigger also keeps its panel's box, once built, and how the
-- keys go into it while it is already open.
type Stop = { entry: Entry, el: Element?, enabled: boolean, open: State<boolean>?, panel: Element?, enter: (() -> ())? }

local panel_component: ((props: PanelProps) -> Node)? = nil
local function Panel(props: PanelProps): Node
	local make = panel_component
	if not make then
		error("context_menu: a level was drawn before its component was made")
	end
	return make(props)
end

local function glass(props: { [any]: any }): { [any]: any }
	props.p = 0
	props.gap = 0
	return glass_of.style(props, "menu")
end

local function plain(list: { Entry }): { Entry }
	local out: { Entry } = {}
	for i, e in list do
		local any_message = control.is_message(e.label) or control.is_message(e.confirm) or control.is_message(e.heading) or control.is_message(e.disabled)
		if any_message then
			local c = table.clone(e) :: any
			c.label = control.text(e.label)
			c.confirm = control.text(e.confirm)
			c.heading = control.text(e.heading)
			if control.is_message(e.disabled) then
				c.disabled = control.text(e.disabled)
			end
			out[i] = c
		else
			out[i] = e
		end
	end
	return out
end

local function build_panel(props: PanelProps): Node
	local entries, chain, back, keyed = plain(props.entries), props.chain, props.back, props.keyed
	local stops: { Stop } = {}
	local box: Element? = nil
	local focused = ui.use_state(0)
	local armed = ui.use_state(0)
	local armed_at = 0
	local blinking = ui.use_state(0)
	local blink_on = ui.use_state(true)

	-- The open submenu's trigger (its place; it stays named while the keys
	-- have closed it under a resting pointer).
	local sub_at = 0
	-- The row under the pointer (its place; 0: none).
	local under = 0
	local hand_over: (i: number) -> () = function() end
	local intent = SafeTriangle.new {
		panel = function(): Element?
			local s = stops[sub_at]
			return if s then s.panel else nil
		end,
		trigger = function(): Element?
			local s = stops[sub_at]
			return if s then s.el else nil
		end,
		is_open = function(): boolean
			local s = stops[sub_at]
			return s ~= nil and s.open ~= nil and s.open:peek()
		end,
		commit = function(row: number)
			hand_over(row)
		end,
	}
	local function sub_open(): boolean
		local s = stops[sub_at]
		return s ~= nil and s.open ~= nil and s.open:peek()
	end

	local function focus(i: number)
		local s = stops[i]
		if s and s.el then
			s.el:focus()
			focused:set(i)
		end
	end
	local function rest()
		if box and focused:peek() ~= 0 then
			box:focus()
			focused:set(0)
		end
	end
	local function close_sub()
		intent.reset()
		local s = stops[sub_at]
		if s and s.open then
			s.open:set(false)
		end
		sub_at = 0
	end
	-- Row `i` takes over from whatever submenu was open: its own opens (the
	-- trigger keeping the focus, so the keys stay with this panel until →
	-- goes in), or it lights.
	hand_over = function(i: number)
		local had = sub_open()
		close_sub()
		local s = stops[i]
		if s.open then
			sub_at = i
			s.open:set(true)
			if focused:peek() ~= i then
				focus(i)
			end
			-- (Again once zgx has moved the focus into the submenu it opened.)
			ui.after(0, function()
				if under == i and sub_at == i then
					focus(i)
				end
			end)
		elseif s.enabled then
			if focused:peek() ~= i then
				focus(i)
			end
			-- (Again once the submenu has given the focus back to its trigger.)
			if had then
				ui.after(0, function()
					if under == i then
						focus(i)
					end
				end)
			end
		else
			rest()
		end
	end
	-- The pointer reached row `i` (or moved on it, to `p`).
	local function reached(i: number, p: { x: number, y: number }?)
		under = i
		local s = stops[i]
		if s.open and sub_at == i then
			if s.open:peek() then
				intent.on_trigger(p)
				if focused:peek() ~= i then
					focus(i)
				end
				return
			end
			-- Closed from the keys under a resting pointer: it stays closed
			-- until the pointer comes back to it.
			if p then
				return
			end
		end
		if not intent.over(i, p) then
			hand_over(i)
		end
	end
	local function left_row(i: number)
		if under == i then
			under = 0
		end
		intent.left(i)
		-- Off every row (out of the panel, or into a rule): nothing lit,
		-- unless a submenu is open (its trigger stays lit).
		ui.after(0, function()
			if under == 0 and not sub_open() and not intent.holding() and focused:peek() == i then
				rest()
			end
		end)
	end
	-- Whether zgx's own closing of a submenu (the pointer reaching another
	-- of its menu's rows) waits: while the pointer is heading for that
	-- submenu. Never as the menu itself goes or from the keys, and only so
	-- many times a turn, so a close can't be refused for ever.
	local refused = 0
	local function refuse(): boolean
		if chain.by_key or not props.live() or not intent.holding() or refused >= 8 then
			return false
		end
		refused += 1
		if refused == 1 then
			ui.after(0, function()
				refused = 0
			end)
		end
		return true
	end

	local function choose(i: number, from_keys: boolean)
		local s = stops[i]
		if not s or not s.enabled or blinking:peek() ~= 0 then
			return
		end
		local e = s.entry
		if s.open then
			sub_at = i
			-- (Open already, from the pointer: the keys go in.)
			if s.open:peek() and s.enter then
				s.enter()
			else
				s.open:set(true)
			end
			return
		end
		if e.confirm and armed:peek() ~= i then
			armed:set(i)
			armed_at = ui.now()
			return
		end
		if e.confirm and ui.now() - armed_at < ARM_GUARD then
			return
		end
		if e.keep_open then
			if e.on_select then
				e.on_select()
			end
			return
		end
		blinking:set(i)
		blink_on:set(false)
		ui.after(BLINK, function()
			blink_on:set(true)
			ui.after(BLINK, function()
				blinking:set(0)
				chain.close()
				if e.on_select then
					e.on_select()
				end
			end)
		end)
	end

	-- The keys move to row `i`: a submenu open from another row closes.
	local function key_to(i: number)
		if sub_at ~= i and sub_open() then
			close_sub()
			-- (Again once the submenu has given the focus back to its trigger.)
			ui.after(0, function()
				focus(i)
			end)
		end
		focus(i)
	end

	-- Typing: what has been typed toward a name, and when last.
	local typed = ""
	local typed_at = 0
	local function seek(ch: string)
		local now = ui.now()
		if now - typed_at > TYPEAHEAD then
			typed = ""
		end
		typed_at = now
		typed ..= string.lower(ch)
		local same = string.rep(string.sub(typed, 1, 1), #typed) == typed
		local want = if same then string.sub(typed, 1, 1) else typed
		local from = focused:peek()
		local n = #stops
		local start = if same or from == 0 then from else from - 1
		for k = 1, n do
			local i = (start + k - 1) % n + 1
			local s = stops[i]
			local name = string.lower(s.entry.label or "")
			if s.enabled and string.sub(name, 1, #want) == want then
				key_to(i)
				return
			end
		end
	end
	local function step(by: number)
		local n = #stops
		if n == 0 then
			return
		end
		local i = focused:peek()
		if i == 0 then
			i = if by > 0 then 0 else n + 1
		end
		for _ = 1, n do
			i = (i + by - 1) % n + 1
			if stops[i].enabled then
				key_to(i)
				return
			end
		end
	end
	local function edge(first: boolean)
		local n = #stops
		for k = 1, n do
			local i = if first then k else n - k + 1
			if stops[i].enabled then
				key_to(i)
				return
			end
		end
	end
	if props.ready then
		props.ready(function()
			edge(true)
		end)
	end

	local function keys(e: KeyEvent): boolean
		local k = e.key
		local i = focused:peek()
		-- A key settles where the pointer was heading.
		intent.reset()
		chain.by_key = true
		ui.after(0, function()
			chain.by_key = false
		end)
		if k == "ArrowDown" then
			step(1)
		elseif k == "ArrowUp" then
			step(-1)
		elseif k == "Home" or k == "PageUp" then
			edge(true)
		elseif k == "End" or k == "PageDown" then
			edge(false)
		elseif k == "ArrowRight" or k == "ArrowLeft" then
			local s = stops[i]
			-- Open already, the arrow pointing at it goes in. (Closed, zgx's
			-- own key opens it, mirrored right to left.)
			if s and s.open and s.open:peek() and s.el and s.panel and SafeTriangle.into(s.el, s.panel) == k then
				choose(i, true)
				return true
			end
			-- A submenu's way back out, the way it really opened.
			local from = if props.opener then props.opener() else nil
			if back and from and box and SafeTriangle.back(from, box) == k then
				back()
				return true
			end
			return not (s and s.open)
		elseif k == " " and typed ~= "" and ui.now() - typed_at <= TYPEAHEAD then
			-- Mid-name, a space is part of it ("Stop waiting").
			seek(k)
		elseif k == "Enter" or k == " " or k == "Space" then
			-- (Held, it does nothing more: an armed item asks a second press.)
			if i ~= 0 and not e["repeat"] then
				choose(i, true)
			end
		elseif k == "Escape" then
			local s = stops[sub_at]
			if s and s.open and s.open:peek() then
				-- One level: the submenu open beside this row.
				local at = sub_at
				s.open:set(false)
				focus(at)
			elseif back then
				back()
			else
				chain.close()
			end
		elseif k == "Tab" then
			chain.close()
		elseif #k == 1 and not e.cmd and not e.ctrl and not e.alt and not e.meta then
			seek(k)
		else
			return false
		end
		return true
	end

	local groups: { Node } = {}
	local group: { Node } = {}
	local title: string? = nil
	local function flush()
		if #group > 0 or title then
			local rows = table.clone(group)
			if title then
				table.insert(rows, 1, heading(title))
			end
			if #groups > 0 then
				table.insert(groups, rule())
			end
			table.insert(groups, ui.column {
				w_full = true,
				p = "$space.1",
				gap = "$zeron.list.gap",
				role = if title then "group" else nil,
				label = title,
				table.unpack(rows),
			})
		end
		group = {}
		title = nil
	end

	for _, e in entries do
		if e.separator then
			flush()
			continue
		end
		if e.heading then
			flush()
			title = e.heading
			continue
		end
		local reason = if type(e.disabled) == "string" then e.disabled else nil
		local enabled = not e.disabled
		local stop: Stop = { entry = e, el = nil, enabled = enabled, open = nil }
		table.insert(stops, stop)
		local i = #stops
		-- (Out of reach, the row dims, ds/control, its inks kept.)
		local ink: any = if e.danger then "$danger" else "$text.primary"
		local glyph_ink: any = if e.danger then "$danger" elseif not enabled then "$text.secondary" else nil
		local lit = function(): boolean
			if blinking:get() == i then
				return blink_on:get()
			end
			return focused:get() == i
		end
		local said = function(): string
			return if armed:get() == i then e.confirm or "" else e.label or ""
		end
		local glyph = if e.lead
			then ui.div { w = "$zeron.menu.glyph.box", h = "$zeron.menu.glyph.box", shrink = 0, items = "center", justify = "center", e.lead() }
			elseif e.icon then Menu.glyph(e.icon, glyph_ink)
			else nil
		local name: Node = if e.confirm then RollText { said, text_size = "$font.size.md", color = ink, grow = 1, min_w = 0 } else FadeText {
			e.label or "",
			style = "body",
			color = ink,
			grow = 1,
		}
		if reason then
			name = ui.column {
				grow = 1,
				min_w = 0,
				gap = "$zeron.space.hair",
				Text { e.label or "", style = "body", color = ink },
				Text { reason, style = "caption", tone = "tertiary", wrap = true },
			}
		end
		local detail = e.detail
		if detail and not reason then
			-- What tells it apart, under its name.
			name = ui.column {
				grow = 1,
				min_w = 0,
				gap = "$zeron.space.hair",
				ui.text { e.label or "", text_size = "$font.size.md", line_height = "$font.line.md", color = ink, truncate = true },
				ui.row {
					class = "menu-row-detail",
					gap = "$space.1",
					items = "center",
					min_w = 0,
					color = "$text.tertiary",
					if detail.icon then Icon { name = detail.icon, size = 12 } else nil,
					ui.text { detail.text, text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.tertiary", truncate = true, min_w = 0 },
				},
			}
		end
		local trail: { Node } = {}
		if e.checked and e.shortcut then
			table.insert(trail, Menu.check(e.checked))
		end
		if e.shortcut then
			table.insert(trail, Kbd {
				keys = e.shortcut,
				tone = if enabled then "quiet" else "disabled",
			})
		end
		if e.checked and not e.shortcut then
			table.insert(trail, Menu.check(e.checked))
		end
		if e.submenu then
			table.insert(trail, Menu.chevron())
		end

		local look: { [any]: any } = {
			cursor = if enabled then "pointer" else "default",
			label = e.label,
			description = reason,
			bg = function()
				if armed:get() == i then
					return "$zeron.menu.danger"
				end
				if lit() then
					return if e.danger then "$zeron.menu.danger" else "$hover"
				end
				-- Its submenu open: lit while the pointer is over it.
				return "transparent"
			end,
			focus = { outline = 0, border = 0 },
			hover = {},
			active = {},
			on_mount = function(el: Element)
				stop.el = el
			end,
			on_focus = function()
				focused:set(i)
			end,
			on_blur = function()
				if focused:peek() == i then
					focused:set(0)
				end
				if armed:peek() == i then
					armed:set(0)
				end
			end,
			on_hover = function(inside: boolean)
				if inside then
					reached(i, nil)
				else
					left_row(i)
				end
			end,
			on_pointer_move = function(ev: PointerEvent)
				reached(i, { x = ev.x, y = ev.y })
			end,
			on_click = function()
				choose(i, false)
			end,
		}
		Menu.look(look, reason ~= nil or (detail ~= nil))
		if not enabled then
			look.opacity = "$zeron.disabled"
		end

		local row: Node
		if e.submenu and props.still then
			look.role = "menuitem"
			look.focusable = true
			table.insert(look, glyph or Menu.glyph_space())
			table.insert(look, name)
			for _, t in trail do
				table.insert(look, t)
			end
			row = ui.row(look)
		elseif e.submenu and enabled then
			-- (Out of reach, it is a row like the others below: no submenu
			-- for the pointer or → to open, its chevron still saying one.)
			-- A submenu: zgx's own, so this panel stays live beside it (its
			-- rows still take the pointer) and it opens beside its row,
			-- flipping to the other side short of room. What it shows is
			-- this panel's to say (`reached`): zgx opens one as the pointer
			-- reaches its row and closes the others, across the very rows
			-- the pointer crosses on its way to the one that is open.
			local open = ui.use_state(false)
			stop.open = open
			local sub_entries = e.submenu
			local live = props.live
			look.bg = function()
				if lit() or open:get() then
					return "$hover"
				end
				return "transparent"
			end
			look.active = { bg = "$hover" }
			local trigger_props = table.clone(look)
			table.insert(trigger_props, glyph or Menu.glyph_space())
			table.insert(trigger_props, name)
			for _, t in trail do
				table.insert(trigger_props, t)
			end
			local trigger = ui.menu_item(trigger_props :: any)
			row = ui.submenu(glass({
				open = function(): boolean
					return open:get()
				end,
				on_close = function(now: boolean)
					if now then
						if chain.by_key then
							sub_at = i
							open:set(true)
						end
					elseif not refuse() then
						open:set(false)
					end
				end,
				label = e.label,
				trigger = trigger,
				placement = { side = "right", align = "start", offset = 7 },
				w = WIDTH,
				Panel {
					entries = sub_entries,
					chain = chain,
					keyed = function(): boolean
						return false
					end,
					live = function(): boolean
						return open:peek() and live()
					end,
					back = function()
						open:set(false)
						focus(i)
					end,
					placed = function(el: Element)
						stop.panel = el
					end,
					entered = intent.entered,
					ready = function(go_in: () -> ())
						stop.enter = go_in
					end,
					opener = function(): Element?
						return stop.el
					end,
				},
			}) :: any)
		else
			local row_props = table.clone(look)
			row_props.role = "menuitem"
			row_props.focusable = enabled
			row_props.disabled = not enabled
			-- (Out of reach it takes no pointer: the box round it does.)
			row_props.pointer_events = if enabled then nil else "none"
			if e.checked then
				row_props.checked = e.checked
			end
			table.insert(row_props, glyph or Menu.glyph_space())
			table.insert(row_props, name)
			for _, t in trail do
				table.insert(row_props, t)
			end
			row = ui.row(row_props)
			if not enabled then
				row = ui.div {
					w_full = true,
					on_hover = function(inside: boolean)
						if inside then
							reached(i, nil)
						else
							left_row(i)
						end
					end,
					on_pointer_move = function(ev: PointerEvent)
						reached(i, { x = ev.x, y = ev.y })
					end,
					row,
				}
			end
		end
		table.insert(group, row)
	end
	flush()

	return ui.column {
		w_full = true,
		gap = 0,
		focusable = true,
		focus = { outline = 0 },
		on_key = keys,
		on_hover = function(inside: boolean)
			if inside and props.entered then
				props.entered()
			end
		end,
		on_mount = function(el: Element)
			box = el
			if props.placed then
				props.placed(el)
			end
			if props.still or back then
				return
			end
			local function settle()
				if focused:peek() ~= 0 then
					return
				end
				if keyed() then
					edge(true)
				else
					el:focus()
				end
			end
			ui.after(0, settle)
			ui.after(48, settle)
		end,
		table.unpack(groups),
	}
end
panel_component = ui.component(build_panel)

local claimed = false

return ui.component(function(props: Props): Node
	if props.still then
		local specimen: ContainerProps = {
			w = props.width or WIDTH,
			shrink = 0,
			Panel {
				entries = props.still,
				chain = { close = function() end, by_key = false },
				keyed = function(): boolean
					return false
				end,
				live = function(): boolean
					return false
				end,
				still = true,
			},
		}
		glass(specimen)
		return ui.column(specimen)
	end
	local open = props.open or ui.use_state(false)
	local at = ui.use_state({ x = 0, y = 0 })
	local entries: { Entry } = {}
	local keyed = false
	local ringed = ui.use_state(false)
	local items = props.items
	local asked = false

	local function show(e: At, from_keys: boolean): boolean
		if claimed then
			return false
		end
		local list = items(e)
		if not menu_point.has_items(list) then
			return false
		end
		claimed = true
		ui.after(0, function()
			claimed = false
		end)
		ui.batch(function()
			open:set(false)
			entries = list :: { Entry }
			-- (On whole window points: ds/menu_point.)
			local x, y = menu_point.at(e.x, e.y, e.x - e.local_x, e.y - e.local_y)
			at:set({ x = x, y = y })
		end)
		ui.after(0, function()
			asked = true
			keyed = from_keys
			ringed:set(from_keys)
			open:set(true)
		end)
		return true
	end
	local self_ref = ui.ref()
	if props.hook then
		props.hook(function(x: number, y: number): boolean
			local el = self_ref:peek()
			local ox, oy = if el then el.x or 0 else 0, if el then el.y or 0 else 0
			return show({ x = x, y = y, local_x = x - ox, local_y = y - oy }, false)
		end)
	end
	ui.effect(function()
		if not open:get() then
			keyed = false
			asked = false
			ringed:set(false)
		end
	end)

	local chain: Chain = {
		close = function()
			open:set(false)
		end,
		by_key = false,
	}

	local point = ui.div { w = 1, h = 1 }
	local menu = ui.menu(glass({
		open = open,
		anchor = point,
		label = props.label or locale.t("ds.context_menu.label"),
		placement = { side = "right", align = "start", offset = 0 },
		autofocus = false,
		w = props.width or WIDTH,
		build = function()
			if not asked then
				local el = self_ref:peek()
				local h = if el then el.height or 0 else 0
				local x, y = if el then el.x or 0 else 0, if el then el.y or 0 else 0
				entries = items({ x = x, y = y + h, local_x = 0, local_y = h }) or {}
				local px, py = menu_point.at(x, y + h, x, y)
				at:set({ x = px, y = py })
				-- Nothing to choose: closed again, no panel.
				if not menu_point.has_items(entries) then
					ui.after(0, function()
						open:set(false)
					end)
				end
				keyed = true
				ringed:set(true)
			end
			return Panel {
				entries = entries,
				chain = chain,
				keyed = function(): boolean
					return keyed
				end,
				live = function(): boolean
					return open:peek()
				end,
			}
		end,
	}) :: any)

	local box: { [any]: any } = {}
	for k, v in props do
		if k ~= "items" and k ~= "open" and k ~= "ring" and k ~= "label" and k ~= "width" and k ~= "children" and k ~= "hook" then
			box[k] = v
		end
	end
	box.relative = true
	box.ref = self_ref
	box.context_menu = function(e: PointerEvent): { Node }?
		local el = self_ref:peek()
		local h = if el then el.height or 0 else 0
		show({ x = e.x, y = e.y, local_x = e.local_x, local_y = e.local_y }, h > 0 and e.local_y >= h - 0.5)
		return nil
	end
	if props.ring then
		table.insert(box, ui.show(function(): boolean
			return open:get() and ringed:get()
		end, ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			rounded = props.ring,
			border = 0,
			border_color = "$focus.ring",
			outline = "$zeron.focus.width",
			outline_color = "$zeron.focus.ring",
			outline_offset = "$zeron.focus.offset",
			pointer_events = "none",
		}))
	end
	table.insert(box, ui.div {
		class = "context-menu-point",
		absolute = true,
		left = function(): number
			return at:get().x
		end,
		top = function(): number
			return at:get().y
		end,
		w = 1,
		h = 1,
		pointer_events = "none",
		menu,
	})
	return ui.div(box)
end)
