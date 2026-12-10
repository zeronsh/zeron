local Icon = require("@self/icon")
local motion = require("@self/motion")
local Mark = require("@self/mark")
local AgentMark = require("@self/agent_mark")
local RollText = require("@self/roll_text")
local FadeText = require("@self/fade_text")
local PrivateText = require("@self/private_text")
local Avatar = require("@self/avatar")
local Text = require("@self/text")
local Tile = require("@self/tile")
local ascii = require("@self/ascii")
local Menu = require("@self/menu")
local SafeTriangle = require("@self/safe_triangle")
local Skeleton = require("@self/skeleton")
local control = require("@self/control")
local sizes = require("@self/sizes")
local locale = require("@self/locale")
local EditorMenu = require("@self/editor_menu")
local Button = require("@self/button")
local bare_input = require("@self/field").bare
local text_styles = require("@self/text_styles")

export type Item = {
	value: string,
	label: string,
	mark: Mark.Name?,
	svg: string?,
	svg_seed: string?,
	icon: Icon.Name?,
	hue: string?,
	project: string?,
	src: string?,
	emoji: string?,
	description: string?,
	hint: string?,
	hint_when_found: boolean?,
	private: boolean?,
	tag: string?,
	-- No tile at its start: a list whose rows are all one kind of thing,
	-- told apart by their words alone (a machine's sizes). Its tag then
	-- follows its name, a suffix to it, with what ends the row
	-- (`trailing_item`) holding the right edge.
	bare: boolean?,
	-- More about it than its row says, under the pointer (a size's full
	-- specs).
	tooltip: string?,
	warn: boolean?,
	disabled: boolean?,
}
-- What a caller's own trigger is given: whether the panel is open, and how
-- to open or close it. A submenu trigger forwards its hover, pointer-move,
-- mount and press events so the hover corridor can keep it open across gaps
-- and sibling rows. `ref` goes on the trigger (the panel closes as it leaves
-- the view); `panel` is the open panel's box; `open_by_pointer` opens it
-- leaving the keys where they were; `enter` takes the keys into it.
export type Menu = {
	open: State<boolean>,
	toggle: () -> (),
	on_mount: ((el: Element) -> ())?,
	on_hover: ((inside: boolean) -> ())?,
	on_pointer_move: ((ev: PointerEvent) -> ())?,
	on_click: (() -> ())?,
	ref: Ref,
	panel: () -> Element?,
	open_by_pointer: () -> (),
	enter: () -> (),
}
export type Action = { label: string | Message | () -> string, icon: Icon.Name, on_click: (() -> ())?, shown: (() -> boolean)? }
export type EmptyAction = { label: string | Message, on_click: () -> () }
export type Empty = { title: string | Message, hint: (string | Message)?, action: EmptyAction?, loading: boolean? }
export type Tone = "filled" | "ghost" | "chip"
export type Props = {
	value: State<string?>,
	items: { Item } | State<{ Item }> | () -> { Item },
	actions: { Action }?,
	tone: Tone?,
	icon: (Icon.Name | () -> Icon.Name)?,
	mark: boolean?,
	placeholder: (string | Message)?,
	detail: (string | Message | () -> string)?,
	trail: Node?,
	roll_in_panel: boolean?,
	search: (string | Message | boolean | () -> string)?,
	-- Which items show at all (a tab's), before the search narrows them
	-- (`q`: what's being searched for, lowercased).
	filter: ((item: Item, q: string) -> boolean)?,
	-- Called as the panel opens.
	on_open: (() -> ())?,
	open_with: State<number>?,
	showing: State<boolean>?,
	extra_when: (() -> boolean)?,
	trailing_item: ((item: Item, lit: () -> boolean) -> Node?)?,
	wrap_item: ((item: Item, row: Node) -> Node)?,
	list_when: (() -> boolean)?,
	say: (() -> (string | Message)?)?,
	say_mark: (() -> Mark.Name?)?,
	empty: ((query: string) -> Empty)?,
	expanded: (() -> boolean)?,
	loading: (() -> boolean)?,
	on_expand: (() -> ())?,
	keep_open: boolean?,
	on_choose: ((value: string) -> ())?,
	on_escape: (() -> boolean)?,
	-- The panel's keys, the caller's first, given the highlighted item (true:
	-- handled).
	on_key: ((e: KeyEvent, highlighted: string?) -> boolean)?,
	-- At the panel's top, above a rule, and under a rule at its foot: the
	-- caller's own rows.
	head: Node?,
	extra: Node?,
	-- The panel's width: the menus' by default, `"$zeron.menu.panel_width"` for rows
	-- that carry more than a name.
	width: (number | string)?,
	-- The caller's own trigger in place of the chip (a row of another
	-- panel opening this one beside it, as a submenu).
	trigger: ((menu: Menu) -> Node)?,
	submenu: boolean?,
	corridor: Menu.Corridor?,
	fold: (() -> number)?,
	accent: (() -> boolean)?,
	label: Label?,
	placement: { side: string?, align: string?, offset: number? }?,
	-- Kept to the room on the side it opens on: the panel stops short of the
	-- window's edge and its list gives up the height, never the rows round
	-- it. (The composer's menus; `Menu.side` picks that side.)
	fit: boolean?,
	-- Told the least the panel stands and still reads, opened out: all of
	-- a short menu; round a list to search, `Menu.LEAST_ROWS` of its rows.
	on_height: ((height: number) -> ())?,
	-- The panel read bottom up (opening above its trigger): the head nearest
	-- the trigger, the search, then the list.
	bottom_up: boolean?,
	-- Out of reach (a value, a state or a function): the trigger dims to
	-- `$zeron.disabled` and doesn't open.
	disabled: (boolean | State<boolean> | () -> boolean)?,
}

-- A row of the panel: compact, full width. Actions wash under the pointer;
-- items wash where the highlight is (the pointer's or the keys'), so the
-- two never disagree.
-- (The menus' row, as a number: the list's geometry is worked out from it,
-- read as the list lays out, the themes loading after this module.)
local function row_h(): number
	return ui.theme.get("zeron.menu.row") :: number
end
local function row(props: Merge<ContainerProps, { tall: boolean? }>, hover: boolean?): Node
	local p = table.clone(props)
	local tall = p.tall == true
	p.tall = nil
	if hover == false then
		p.hover = {}
	end
	Menu.look(p, tall)
	return ui.row(p)
end

-- The list's geometry: its height before it scrolls, the inset above its
-- first row, and the room kept between the highlight and either edge as
-- the keys move it (a row: what comes next always shows).
local VIEW, INSET = 220, 4
-- A fitted panel: the least it stands, and its room from the window's edge.
local KEPT_LEAST, KEPT_MARGIN = 160, sizes.FRAME.edge + 8
-- The panel's border, top and bottom.
local PANEL_EDGES = 2
-- A model's name, about, while the list loads.
local NAME_W = 64
-- Between rows: the theme's list gap (`zeron.list.gap`, read as the list
-- lays out: the themes load after this module); and a row's step down the
-- list.
local function gap(): number
	return (ui.theme.get("zeron.list.gap") :: number)
end
local function step(): number
	return row_h() + gap()
end
local function list_h(n: number): number
	return INSET * 2 + math.max(n * step() - gap(), 0)
end
local function tall_row(): number
	local function token(name: string, default: number): number
		local v = ui.theme.get(name)
		return if type(v) == "number" then v else default
	end
	return token("space.2", 8) * 2 + token("font.line.md", 20) + token("zeron.space.hair", 2) + token("font.line.sm", 16)
end
local EMPTY_H = 128

local function text(label: string | Message | () -> string, tone: string?): Node
	return FadeText {
		label,
		literal = if type(label) == "string" then true else nil,
		style = "body",
		color = tone or "$text.primary",
		grow = 1,
	}
end

local function tile(item: Item): Node
	if item.private then
		return Avatar { seed = item.label, size = 18, label = locale.t("ds.provider_card.account") }
	end
	if item.hue or item.src or item.emoji then
		return Tile { label = item.label, hue = item.hue, src = item.src, emoji = item.emoji, size = 18, project = item.project }
	end
	if item.icon then
		return Menu.glyph(item.icon)
	end
	if item.svg then
		return ui.div {
			w = "$zeron.menu.glyph.box",
			h = "$zeron.menu.glyph.box",
			shrink = 0,
			items = "center",
			justify = "center",
			AgentMark { label = item.label, seed = item.svg_seed, icon = item.svg, size = 14, bare = true },
		}
	end
	if item.mark then
		return ui.div { w = "$zeron.menu.glyph.box", h = "$zeron.menu.glyph.box", shrink = 0, items = "center", justify = "center", Mark { name = item.mark, size = 14, bare = true } }
	end
	local label = item.label or ""
	return ui.div {
		w = "$zeron.menu.glyph.box",
		h = "$zeron.menu.glyph.box",
		shrink = 0,
		rounded = "$radius.sm",
		bg = "$zeron.secondary.bg",
		items = "center",
		justify = "center",
		ui.text {
			string.upper(string.sub(label, 1, 1)),
			font = "$font.mono",
			text_size = "$font.size.xs",
			weight = "$font.weight.semibold",
			color = "$accent",
		},
	}
end

local TRIGGER = {
	filled = {
		h = control.SCALE.sm,
		px = "$space.2",
		gap = "$space.1",
		rounded = "$radius.md",
		text_size = "$font.size.sm",
		bg = "$zeron.secondary.bg",
		color = "$text.secondary",
		hover = control.WASH_FIRM,
		active = { bg = "$zeron.secondary.active", color = "$text.primary" },
		label = "$text.primary",
		detail = "$text.tertiary",
		glyph = control.ICON.sm,
	},
	ghost = {
		h = control.SCALE.md,
		px = "$zeron.space.tight",
		gap = "$zeron.space.tight",
		rounded = "$radius.md",
		text_size = "$font.size.sm",
		bg = "transparent",
		color = "$text.primary",
		hover = control.wash(),
		active = { bg = "$pressed" },
		label = nil,
		detail = "$text.tertiary",
		glyph = control.ICON.md,
	},
	chip = {
		-- (The composer's footer chips: its 24 and 8, its glyph 6 in all
		-- round.)
		h = control.SCALE.xs,
		px = "$zeron.space.tight",
		gap = "$zeron.space.tight",
		rounded = "$radius.lg",
		text_size = "$font.size.sm",
		lift = "$zeron.space.hair",
		bg = "transparent",
		color = "$text.tertiary",
		hover = control.wash("$text.secondary"),
		active = { bg = "$pressed", color = "$text.secondary" },
		label = nil,
		detail = "$text.disabled",
		glyph = control.ICON.xs,
	},
}

local CHIP_LABEL, CHIP_FADE = 160, 24

local function folding(open: () -> boolean, height: number, ...: Node): Node
	return ui.column {
		class = "dropdown-fold",
		w_full = true,
		gap = 0,
		shrink = 0,
		overflow = "hidden",
		h = function(): number
			return if open() then height else 0
		end,
		opacity = function(): number
			return if open() then 1 else 0
		end,
		...,
	}
end

local function rule(): Node
	return Menu.Rule()
end

-- Each dropdown's own prefix for its rows' ids, what the search names as
-- the row the keys are on.
local instances = 0
-- The panel open last: how to put the keys back in it, as a submenu the
-- pointer opened takes them.
local home: (() -> boolean)? = nil

return ui.component(function(props: Props): Node
	local function items(): { Item }
		local given: any = props.items
		local out: any
		if type(given) == "function" then
			local call: () -> { Item } = given
			out = call()
		elseif type(given) == "userdata" then
			local state: State<{ Item }> = given
			out = state:get()
		else
			out = given
		end
		return if type(out) == "table" then out else {}
	end
	local open = ui.use_state(false)
	local query = ui.use_state("")
	local value = props.value
	local up = props.placement ~= nil and props.placement.side == "top"
	local bottom_up = props.bottom_up == true

	local function normalize_item(item: Item): Item
		if control.is_message(item.label) or control.is_message(item.description) or control.is_message(item.hint) or control.is_message(item.tag) then
			local copy = table.clone(item) :: any
			if control.is_message(copy.label) then
				copy.label = control.text(copy.label) or ""
			end
			if control.is_message(copy.description) then
				copy.description = control.text(copy.description)
			end
			if control.is_message(copy.hint) then
				copy.hint = control.text(copy.hint)
			end
			if control.is_message(copy.tag) then
				copy.tag = control.text(copy.tag)
			end
			return copy
		end
		return item
	end
	local function chosen(): string
		if props.say then
			local said = control.text(props.say())
			if said then
				return said
			end
		end
		local v = value:get()
		for _, item in items() do
			if type(item) == "table" and item.value == v then
				return control.text(item.label) or ""
			end
		end
		return control.text(props.placeholder) or locale.s("ds.dropdown.placeholder")
	end

	local function word_start(text: string, q: string): boolean
		local low = string.lower(text)
		local at = string.find(low, q, 1, true)
		while at do
			local before = if at > 1 then string.sub(text, at - 1, at - 1) else " "
			if not string.match(before, "%w") or (string.match(before, "%l") and string.match(string.sub(text, at, at), "%u")) then
				return true
			end
			at = string.find(low, q, at + 1, true)
		end
		return false
	end
	local function by_name(item: Item, q: string): boolean
		return q == "" or string.find(string.lower(item.label or ""), q, 1, true) ~= nil
	end
	local function found(item: Item, q: string): boolean
		if by_name(item, q) then
			return true
		end
		local hint = item.hint
		if not hint then
			return false
		end
		if word_start(hint, q) then
			return true
		end
		local label = string.lower(item.label or "")
		local together = label .. " " .. string.lower(hint)
		local from, to = string.find(together, q, 1, true)
		while from do
			if from <= #label and (to :: number) > #label + 1 then
				return true
			end
			from, to = string.find(together, q, from + 1, true)
		end
		return false
	end
	local function hint_shown(now: Item?): boolean
		return type(now) == "table" and now.hint ~= nil and (not now.hint_when_found or not by_name(now, string.lower(query:get())))
	end
	local NAMED_FADE = 24
	local function named(item: Item, lit: () -> boolean): Node
		local clip, line = ui.ref(), ui.ref()
		local el: any = nil
		local run: any = nil
		local function over(): number
			return math.max(0, (line.width or 0) - (clip.width or 0))
		end
		local function still()
			if run then
				run:cancel()
				run = nil
			end
			if el then
				anime.utils.cleanInlineStyles(el, "x")
			end
		end
		ui.effect(function()
			local on = lit()
			local past = over()
			if not on or past <= 0.5 or motion.reduced() or not el then
				still()
				return
			end
			if run then
				return
			end
			local travel = past + NAMED_FADE
			run = anime.animate(el, {
				x = { 0, -travel },
				-- (About 40 points a second: read as it passes, not a jump.)
				duration = math.max(motion.AMBIENT.marquee.least, travel * 25),
				delay = motion.AMBIENT.marquee.delay,
				loopDelay = motion.AMBIENT.marquee.rest,
				loop = true,
				alternate = true,
				ease = "inOut(2)",
			})
			ui.on_cleanup(still)
		end)
		return ui.row {
			ref = clip,
			grow = 1,
			min_w = 0,
			overflow = "hidden",
			items = "center",
			fade_x = function()
				local past = (line.width or 0) > (clip.width or 0) + 0.5
				local moving = past and lit() and not motion.reduced()
				return { if moving then NAMED_FADE else 0, if past then NAMED_FADE else 0 }
			end,
			ui.row {
				ref = line,
				shrink = 0,
				gap = "$space.2",
				items = "center",
				on_mount = function(node: any)
					el = node
				end,
				Text {
					item.label or "",
					literal = true,
					style = "body",
					shrink = 0,
				},
				ui.show(function(): boolean
					return hint_shown(item)
				end, Text {
					item.hint or "",
					literal = true,
					style = "body",
					tone = "tertiary",
					shrink = 0,
				}),
			},
		}
	end
	local function key_of(item: Item?): string
		if type(item) ~= "table" then
			return ""
		end
		local v = if item.value ~= nil then tostring(item.value) else ""
		return if item.hint
			then `{v}\0{item.hint}\0{if item.hint_when_found then "found" else "always"}`
			else v
	end
	local shown = ui.computed(function(): { Item }
		local q = string.lower(query:get())
		local out: { Item } = {}
		local seen: { [string]: boolean } = {}
		local keep = props.filter
		for _, raw in items() do
			if type(raw) == "table" then
				local item = normalize_item(raw)
				if (keep == nil or keep(item, q)) and found(item, q) then
					local k = key_of(item)
					if not seen[k] then
						seen[k] = true
						table.insert(out, item)
					end
				end
			end
		end
		return out
	end)

	local hi = ui.use_state(nil :: string?)
	local offset = ui.use_state(0)
	instances += 1
	local instance = instances
	local function row_id(v: string): string
		return `dropdown-{instance}-{v}`
	end
	-- A panel with more in it than its list: Tab goes through them.
	local controls = props.head ~= nil or props.extra ~= nil
	-- With no search, the highlight is the focus: each row takes it in turn.
	local roving = props.search == false
	-- The item under the pointer alone (the highlight follows the keys too):
	-- a folded panel's one row washes only under it.
	local under = ui.use_state(nil :: string?)
	local function index_of(v: string?): number?
		for i, item in shown:peek() do
			if item.value == v then
				return i
			end
		end
		return nil
	end
	local tall_h: { [string]: number } = {}
	local remeasured = ui.use_state(0)
	local function height_of(item: Item): number
		return if item.description then tall_h[key_of(item)] or tall_row() else row_h()
	end
	local function row_at(list: { Item }, i: number): (number, number)
		local top = INSET + (i - 1) * step()
		for j = 1, i - 1 do
			if list[j].description then
				top += height_of(list[j]) - row_h()
			end
		end
		return top, if list[i] then height_of(list[i]) else row_h()
	end
	local function extent(list: { Item }): number
		local h = list_h(#list)
		for _, item in list do
			if item.description then
				h += height_of(item) - row_h()
			end
		end
		return h
	end
	local whole = ui.computed(function(): number
		remeasured:get()
		return extent(shown:get())
	end)
	local function list_height(): number
		if #shown:get() == 0 then
			return EMPTY_H
		end
		return math.min(VIEW, whole:get())
	end
	-- The list's window as it stands (a panel kept below may have less).
	local list_ref = ui.ref()
	local function list_view(): number
		return math.min(VIEW, list_ref.height or VIEW)
	end
	-- Scroll so row `i` keeps a gutter from either edge.
	-- (A row with a description where it really is, as tall as it is.)
	local function reveal(i: number)
		local list = shown:peek()
		local top, h = row_at(list, i)
		local o = offset:peek()
		local view = list_view()
		local most = math.max(0, extent(list) - view)
		if top - row_h() < o then
			offset:set(math.max(0, top - row_h()))
		elseif top + h + row_h() > o + view then
			offset:set(math.min(most, top + h + row_h() - view))
		end
	end
	local actions: { Action } = props.actions or {}
	local function stops(): { string }
		local out: { string } = {}
		for _, item in shown:peek() do
			if not item.disabled then
				table.insert(out, item.value)
			end
		end
		for n, action in actions do
			if not action.shown or action.shown() then
				table.insert(out, `action:{n}`)
			end
		end
		return out
	end
	-- The rows' elements (with no search), and the row out of reach the
	-- pointer last rested on: the keys go on from there.
	local row_els: { [string]: Element } = {}
	local past: string? = nil
	-- The keys on `v`: lit, in view, and with no search, focused.
	-- (An action: the list at its end, so the order reads on.)
	local function light(v: string)
		hi:set(v)
		past = nil
		if roving and row_els[v] then
			row_els[v]:focus()
		end
		reveal(index_of(v) or math.max(#shown:peek(), 1))
	end
	local function move(by: number)
		local list = stops()
		if #list == 0 then
			return
		end
		local at = 0
		for i, v in list do
			if v == hi:peek() then
				at = i
			end
		end
		if at == 0 then
			-- On a row that isn't a stop: from its place among them.
			local from = index_of(hi:peek() or past)
			if from then
				local before = 0
				local now = shown:peek()
				for j = 1, from - 1 do
					if not now[j].disabled then
						before += 1
					end
				end
				at = if by > 0 then before else before + 1
			else
				at = if by > 0 then 0 else #list + 1
			end
		end
		-- Round the ends: past the last, the first; before the first, the last.
		light(list[(at + by - 1) % #list + 1])
	end
	-- Typing a name's first letters, with no search to type in: again and
	-- again, a letter steps through those it starts.
	local TYPEAHEAD = 750
	local typed, typed_at = "", 0
	local function label_of(v: string): string
		local n = string.match(v, "^action:(%d+)$")
		if n then
			local action = actions[tonumber(n) :: number]
			return if action then control.text(action.label) or "" else ""
		end
		for _, item in shown:peek() do
			if item.value == v then
				return item.label
			end
		end
		return ""
	end
	local function seek(ch: string)
		local now = ui.now()
		if now - typed_at > TYPEAHEAD then
			typed = ""
		end
		typed_at = now
		typed ..= string.lower(ch)
		local same = string.rep(string.sub(typed, 1, 1), #typed) == typed
		local want = if same then string.sub(typed, 1, 1) else typed
		local list = stops()
		local from = table.find(list, hi:peek() :: any) or 0
		local start = if same or from == 0 then from else from - 1
		for k = 1, #list do
			local v = list[(start + k - 1) % #list + 1]
			if string.sub(string.lower(label_of(v)), 1, #want) == want then
				light(v)
				return
			end
		end
	end
	-- How the keys go into the open panel, once it is built.
	local focus_in: (() -> boolean)? = nil
	local function keys_back()
		ui.after(0, function()
			if focus_in then
				focus_in()
			end
		end)
	end
	local function run(n: number)
		open:set(false)
		local action = actions[n]
		if action and action.on_click then
			action.on_click()
		end
	end
	local function choose(v: string)
		local n = string.match(v, "^action:(%d+)$")
		if n then
			run(tonumber(n) :: number)
			return
		end
		for _, item in shown:peek() do
			if item.value == v and item.disabled then
				return
			end
		end
		ui.batch(function()
			value:set(v)
			if props.on_choose then
				props.on_choose(v)
			end
			if not props.keep_open then
				open:set(false)
			end
		end)
		-- Kept open, the keys stay in it (the search it held them in may
		-- have folded away).
		if props.keep_open then
			keys_back()
		end
	end
	local function settle(list: { Item })
		local chosen_at = if query:peek() == "" then index_of(value:peek()) else nil
		offset:set(0)
		if chosen_at and list[chosen_at] then
			hi:set(list[chosen_at].value)
			reveal(chosen_at)
		else
			-- (The first that can be taken.)
			local first: string? = nil
			for _, item in list do
				if not item.disabled then
					first = item.value
					break
				end
			end
			hi:set(first)
		end
	end

	local view_h = ui.use_state(0)
	local function folded(): boolean
		return props.expanded ~= nil and not props.expanded()
	end
	local function on_row(i: number): number
		return (i - 1) * step()
	end
	local function height_for(list: { Item }, now: boolean, i: number?): number
		if now and i then
			return list_h(1)
		end
		return math.min(VIEW, math.max(EMPTY_H, list_h(#items())))
	end
	local was_folded: boolean? = nil
	local back_on_chosen: () -> () = function() end
	if props.expanded then
		ui.effect(function()
			local list = shown:get()
			local now = folded()
			local v = value:get()
			local i = index_of(v)
			local h = height_for(list, now, i)
			if was_folded == nil then
				view_h:set(h)
				if now and i then
					offset:set(on_row(i))
					hi:set(v)
				else
					settle(list)
				end
			elseif now ~= was_folded then
				local to: number
				if now then
					to = if i then on_row(i) else 0
					query:set("")
				else
					local most = math.max(0, list_h(#list) - h)
					local o = offset:peek()
					to = math.clamp(if up then o - (h - view_h:peek()) else o, 0, most)
					if i then
						hi:set(v)
					end
				end
				ui.batch(function()
					view_h:set(h)
					offset:set(to)
				end)
			else
				view_h:set(h)
				if now then
					if i then
						offset:set(on_row(i))
					end
				else
					settle(list)
				end
			end
			was_folded = now
		end)
		local hair = false
		back_on_chosen = function()
			local i = index_of(value:peek())
			if folded() and i then
				hair = not hair
				offset:set(on_row(i) + (if hair then 0.01 else 0))
			end
		end
		local function astray(): boolean
			local i = index_of(value:peek())
			return folded() and i ~= nil and math.abs(offset:peek() - on_row(i)) > 0.5
		end
		local mending = false
		ui.effect(function()
			offset:get()
			if mending or not astray() then
				return
			end
			mending = true
			ui.after(16, function()
				mending = false
				if astray() then
					offset:set(on_row(index_of(value:peek()) :: number))
				end
			end)
		end)
		ui.effect(function()
			if query:get() ~= "" and props.on_expand and folded() then
				props.on_expand()
			end
		end)
	else
		ui.effect(function()
			settle(shown:get())
		end)
	end
	local tone = props.tone or "filled"
	-- In a settings row, as wide as the column says and laid out as a Select
	-- beside it: its name from the start, its chevron at the end.
	local row_width: number? = if tone == "filled" and ui.use_context("in_settings_row", false) == true
		then sizes.SELECT[ui.use_context("select_width", "md") :: sizes.SelectWidth]
		else nil
	local function chosen_mark(): Mark.Name?
		local v = value:get()
		for _, item in items() do
			if type(item) == "table" and item.value == v then
				return if item.svg then nil else item.mark
			end
		end
		return if props.say_mark then props.say_mark() else nil
	end
	local function chosen_svg(): string
		local v = value:get()
		for _, item in items() do
			if type(item) == "table" and item.value == v then
				return if item.svg then `{item.svg_seed or control.text(item.label) or ""}\0{item.svg}` else ""
			end
		end
		return ""
	end
	local trigger_props = table.clone(TRIGGER[tone]) :: any
	trigger_props.bg = function()
		return if open:get() then TRIGGER[tone].hover.bg else TRIGGER[tone].bg
	end
	local leading: Child = nil
	if props.mark then
		local glyph = TRIGGER[tone].glyph
		leading = ui.row {
			shrink = 0,
			ui.show(function()
				return chosen_mark() ~= nil
			end, Mark {
				name = function(): Mark.Name
					return chosen_mark() or "claude"
				end,
				size = glyph,
				bare = true,
			}),
			ui.presence(chosen_svg, function(key: string): Node
				local seed, code = string.match(key, "^(.-)%z(.*)$")
				if not code or code == "" then
					return ui.div {}
				end
				return AgentMark { label = seed :: string, seed = seed, icon = code, size = glyph, bare = true }
			end),
		}
	elseif props.icon then
		leading = Icon { name = props.icon, size = TRIGGER[tone].glyph }
	else
		local function chosen_icon(): Icon.Name?
			local v = value:get()
			for _, item in items() do
				if type(item) == "table" and item.value == v then
					return item.icon
				end
			end
			return nil
		end
		local any_icon = false
		for _, item in items() do
			any_icon = any_icon or (type(item) == "table" and item.icon ~= nil)
		end
		if any_icon then
			local function glyph(): Node
				return Icon {
					name = function(): Icon.Name
						return chosen_icon() or "check"
					end,
					size = TRIGGER[tone].glyph,
				}
			end
			local accent = props.accent
			leading = ui.show(function()
				return chosen_icon() ~= nil
			end, if accent
				then ui.div {
					shrink = 0,
					ui.show(accent, ui.div { color = "$accent", glyph() }),
					ui.show(function()
						return not accent()
					end, glyph()),
				}
				else glyph())
		end
	end
	local rolls = if props.roll_in_panel
		then function(): boolean
			return open:peek()
		end
		else nil
	local detail: Child = nil
	if props.detail then
		local d = props.detail
		local function said(): string
			return control.text(d) or ""
		end
		local fold = props.fold
		detail = ui.show(function()
			return said() ~= "" and (fold == nil or fold() < 1)
		end, FadeText {
			said,
			mb = TRIGGER[tone].lift,
			roll = true,
			rolls = rolls,
			color = TRIGGER[tone].detail,
		})
	end
	local label_node: Node
	if tone == "chip" then
		local clip, text = ui.ref(), ui.ref()
		label_node = ui.row {
			ref = clip,
			mb = TRIGGER[tone].lift,
			min_w = 0,
			items = "center",
			max_w = CHIP_LABEL,
			overflow = "hidden",
			fade_x = function()
				local over = (text.width or 0) > (clip.width or 0) + 0.5
				return { 0, if over then CHIP_FADE else 0 }
			end,
			RollText { chosen, rolls = rolls, ref = text, shrink = 0, color = TRIGGER[tone].label },
		}
	else
		label_node = FadeText {
			chosen,
			grow = if row_width then 1 else nil,
			roll = true,
			rolls = rolls,
			color = TRIGGER[tone].label,
		}
	end
	if props.loading then
		label_node = ui.show(props.loading, Skeleton.Bar { w = NAME_W }, label_node)
	end
	local corridor = props.corridor
	local corridor_item: Menu.CorridorItem? = nil

	local function show_panel()
		if open:peek() then
			return
		end
		if props.on_open then
			props.on_open()
		end
		if corridor and corridor_item then
			corridor:opened(corridor_item)
		end
		query:set("")
		local v = value:peek()
		if v then
			hi:set(v)
		end
		open:set(true)
		local i = index_of(v)
		if props.expanded then
			local now = folded()
			view_h:set(height_for(shown:peek(), now, i))
			offset:set(if now and i then on_row(i) else 0)
			was_folded = now
		elseif i then
			reveal(i)
		end
	end
	if props.open_with then
		local asked = props.open_with
		local seen = asked:peek()
		ui.effect(function()
			local n = asked:get()
			if n ~= seen then
				seen = n
				if not open:peek() then
					show_panel()
				end
			end
		end)
	end
	if props.showing then
		local showing = props.showing
		ui.effect(function()
			local now = open:get()
			if showing:peek() ~= now then
				showing:set(now)
			end
		end)
		ui.on_cleanup(function()
			if showing:peek() then
				showing:set(false)
			end
		end)
	end
	local function toggle()
		if open:peek() then
			open:set(false)
		elseif control.value(props.disabled) ~= true then
			show_panel()
		end
	end
	-- A hover-opened submenu stays open across the gap between its row
	-- and panel. When coordinated by a `corridor`, the corridor owns the
	-- hover-intent cone and closing timers; otherwise leaving both starts
	-- a short, cancellable closing grace, which waits while the keys are in
	-- it (typing in its search).
	local over_trigger = false
	local over_panel = false
	local keys_inside = false
	local by_pointer = false
	local cancel_close: (() -> ())? = nil
	local function stop_close()
		if cancel_close then
			cancel_close()
			cancel_close = nil
		end
	end
	local function close_soon()
		stop_close()
		if over_trigger or over_panel or keys_inside or not open:peek() then
			return
		end
		cancel_close = ui.after(150, function()
			cancel_close = nil
			if over_trigger or over_panel or keys_inside then
				return
			end
			open:set(false)
		end)
	end
	local function hover(inside: boolean, panel: boolean)
		if panel then
			over_panel = inside
		else
			over_trigger = inside
		end
		stop_close()
		close_soon()
	end
	-- (Below: the pointer opening it.)
	local open_by_pointer: () -> ()
	if props.submenu then
		if corridor then
			-- Opened as the pointer reaches it (the keys staying where they
			-- were), and held open while they're in it.
			local item = corridor:register(open, function()
				open_by_pointer()
			end, function()
				open:set(false)
			end, function(): boolean
				return keys_inside
			end)
			corridor_item = item
			ui.on_cleanup(function()
				corridor:unregister(item)
			end)
			ui.effect(function()
				if not open:get() then
					corridor:closed(item)
					keys_inside = false
					by_pointer = false
				end
			end)
		else
			ui.on_cleanup(stop_close)
			ui.effect(function()
				if not open:get() then
					stop_close()
					over_panel = false
					keys_inside = false
					by_pointer = false
				end
			end)
		end
	elseif corridor then
		ui.on_cleanup(function()
			corridor:cleanup()
		end)
		ui.effect(function()
			if not open:get() then
				corridor:close_all()
			end
		end)
	end
	-- The pointer opening it: the keys stay in the panel it opens from.
	function open_by_pointer()
		if open:peek() then
			return
		end
		by_pointer = true
		toggle()
		ui.after(0, function()
			if open:peek() and by_pointer and home then
				home()
			end
		end)
	end
	local function enter()
		by_pointer = false
		if focus_in then
			focus_in()
		end
	end
	-- The submenu's own panel, once built.
	local panel_el: Element? = nil
	local trigger_ref = ui.ref()
	ui.effect(function()
		local w = trigger_ref.width
		if w ~= nil and w <= 0 and open:peek() then
			open:set(false)
		end
	end)
	local trigger = if props.trigger then props.trigger({
		open = open,
		toggle = toggle,
		on_mount = if props.submenu and corridor and corridor_item
			then function(el: Element)
				corridor:mount_trigger(corridor_item :: Menu.CorridorItem, el)
			end
			else nil,
		on_hover = if props.submenu
			then if corridor and corridor_item
				then function(inside: boolean)
					local item = corridor_item :: Menu.CorridorItem
					if inside then
						corridor:enter_trigger(item)
					else
						corridor:leave_trigger(item)
					end
				end
				else function(inside: boolean)
					hover(inside, false)
				end
			else nil,
		on_pointer_move = if props.submenu and corridor and corridor_item
			then function(ev: PointerEvent)
				corridor:move_trigger(corridor_item :: Menu.CorridorItem, { x = ev.x, y = ev.y })
			end
			else nil,
		on_click = if props.submenu and corridor and corridor_item
			then function()
				corridor:click_trigger(corridor_item :: Menu.CorridorItem)
			end
			else nil,
		ref = trigger_ref,
		panel = function(): Element?
			return panel_el
		end,
		open_by_pointer = open_by_pointer,
		enter = enter,
	}) else ui.button(text_styles.apply("caption_strong", {
		ref = trigger_ref,
		label = props.label,
		h = TRIGGER[tone].h,
		focus = control.ring,
		expanded = function(): boolean
			return open:get()
		end,
		disabled = props.disabled,
		opacity = control.faded(props.disabled),
		px = trigger_props.px,
		gap = trigger_props.gap,
		items = "center",
		rounded = trigger_props.rounded,
		w = row_width,
		min_w = 0,
		bg = trigger_props.bg,
		color = trigger_props.color,
		hover = trigger_props.hover,
		active = trigger_props.active,
		on_click = toggle,
		leading,
		if props.fold
			then ui.show(function()
				return (props.fold :: () -> number)() < 2
			end, label_node)
			else label_node,
		detail,
		props.trail,
		if tone == "filled"
			then ui.div {
				shrink = 0,
				color = if row_width then "$text.tertiary" else nil,
				Icon { name = "alt-arrow-down", size = if row_width then "sm" else "xs" },
			}
			else nil,
	}))

	-- The menus' glass (frosted: a light tint over the platform's own
	-- popover material; opaque: a solid panel). No padding of its own: its
	-- rules run edge to edge; each section insets itself.
	-- The panel's content, as tall as it stands.
	local content_ref = ui.ref()
	-- The room on the side it opens on, read as it opens.
	local function kept_room(): number
		open:get()
		local window = ui.window.size:peek()
		local el = trigger_ref:peek()
		if not props.fit or not el or not el.y or not el.height then
			return window.height
		end
		local gap = (props.placement and props.placement.offset) or 6
		-- (Upward, clear of the top bar.)
		local room = if up
			then el.y - gap - sizes.FRAME.top
			else window.height - (el.y + el.height + gap) - KEPT_MARGIN
		return math.max(KEPT_LEAST, room)
	end
	local panel = Menu.panel {
		class = "dropdown-panel",
		open = open,
		anchor = trigger,
		placement = props.placement or { side = "bottom", align = "start", offset = 6 },
		max_h = if props.fit then kept_room else nil,
		w = props.width or "$zeron.menu.width",
		build = function()
			local search_el: any = nil
			-- The folded row, and the panel's root: what holds the keys
			-- when the search doesn't.
			local fold_el: any = nil
			local root_el: any = nil
			local function focus_row(): boolean
				local v = hi:peek()
				local el = if v then row_els[v] else nil
				if el and el:focus() then
					return true
				end
				for _, stop in stops() do
					local other = row_els[stop]
					if other and other:focus() then
						hi:set(stop)
						return true
					end
				end
				return false
			end
			local function take_keys(): boolean
				if fold_el and folded() and fold_el:focus() then
					return true
				end
				if search_el and search_el:focus() then
					return true
				end
				if roving and focus_row() then
					return true
				end
				return root_el ~= nil and root_el:focus()
			end
			focus_in = take_keys
			if not props.submenu then
				home = take_keys
			end
			local function keys(e): boolean
				if props.on_key and props.on_key(e, hi:peek()) then
					return true
				end
				local plain = not (e.cmd or e.ctrl or e.alt or e.meta)
				if folded() then
					-- Folded, the arrows open it out, and typing does, into
					-- the search.
					if e.key == "ArrowDown" or e.key == "ArrowUp" then
						if props.on_expand then
							props.on_expand()
						end
						keys_back()
						return true
					elseif #e.key == 1 and e.key ~= " " and plain and props.search ~= false then
						query:set(e.key)
						ui.after(0, function()
							if search_el and search_el:focus() then
								local n = utf8.len(query:peek()) or #query:peek()
								search_el:set_selection(n, n)
							end
						end)
						return true
					end
				end
				if e.key == "ArrowDown" then
					move(1)
					return true
				elseif e.key == "ArrowUp" then
					move(-1)
					return true
				elseif e.key == "Enter" then
					local v = hi:peek()
					if v then
						choose(v)
					end
					return true
				elseif e.key == "Escape" and props.on_escape and props.on_escape() then
					keys_back()
					return true
				elseif e.key == "Tab" and not controls then
					-- Tab leaves it, as it leaves a menu: closed, the keys
					-- back on its trigger, to go on from there. (With more
					-- in the panel, it goes through them.)
					open:set(false)
					local el = trigger_ref:peek()
					if el then
						el:focus()
					end
					return true
				end
				-- A submenu's way back out: the arrow toward its row (in a
				-- search, while there's no text for it to move in).
				if props.submenu and (e.key == "ArrowLeft" or e.key == "ArrowRight") and query:peek() == "" then
					local from = trigger_ref:peek()
					if from and panel_el and SafeTriangle.back(from, panel_el) == e.key then
						open:set(false)
						return true
					end
				end
				if roving and plain then
					local list = stops()
					if e.key == "Home" or e.key == "End" then
						local v = list[if e.key == "Home" then 1 else #list]
						if v then
							light(v)
						end
						return true
					elseif e.key == " " and typed ~= "" and ui.now() - typed_at <= TYPEAHEAD then
						seek(e.key)
						return true
					elseif e.key == " " then
						local v = hi:peek()
						if v and not e["repeat"] then
							choose(v)
						end
						return true
					elseif #e.key == 1 then
						seek(e.key)
						return true
					end
				end
				return false
			end
			local function browse(): { Node }
				local rows: { Node } = {}
				local top: { Node } = {}
				local listless = props.search == false and #items() == 0 and props.empty == nil
				local function gated(node: Node): Node
					return if props.list_when then ui.show(props.list_when, node) else node
				end
				local function section(node: Node, is_head: boolean?)
					local shown = if is_head then node else gated(node)
					if listless then
						table.insert(top, shown)
					elseif bottom_up then
						table.insert(top, gated(rule()))
						table.insert(top, shown)
					else
						table.insert(top, shown)
						table.insert(top, gated(rule()))
					end
				end
				local head = if props.head then ui.column { w_full = true, p = "$space.1", gap = "$zeron.list.gap", props.head } else nil
				if head and not bottom_up then
					section(head, true)
				end
				if props.search ~= false then
					local given: any = props.search
					local named = type(given) == "string" or control.is_message(given)
					local search = if named or type(given) == "function"
						then given
						else locale.t("ds.dropdown.search_placeholder")
					local field = ui.row {
						h = sizes.MENU_SEARCH,
						px = "$space.3",
						gap = "$space.2",
						items = "center",
						color = "$text.tertiary",
						-- (In the rows' glyph column, its words on their names'.)
						ui.div {
							w = "$zeron.menu.glyph.box",
							h = "$zeron.menu.glyph.box",
							shrink = 0,
							items = "center",
							justify = "center",
							Icon { name = "search", size = "md" },
						},
						ui.input(bare_input({
							value = query,
							label = if named or type(given) ~= "function" then search else locale.t("common.search"),
							placeholder = search,
							grow = 1,
							h = control.SCALE.xs,
							text_size = "$font.size.md",
							on_key = keys,
							-- The row the keys are on, for assistive technology.
							active_descendant = function(): string?
								local v = hi:get()
								return if v then row_id(v) else nil
							end,
							-- Typing filters as the panel opens, whatever is
							-- above the search (a head's rows): focused after
							-- the popover gives focus to its first row.
							on_mount = function(el)
								search_el = el
								if not by_pointer then
									keys_back()
								end
							end,
						})),
					}
					section(field)
				end
				if head and bottom_up then
					section(head, true)
				end
				local function place_top()
					if props.expanded then
						local tall = (if props.head then 40 + 1 else 0) + (if props.search ~= false then 36 + 1 else 0)
						table.insert(rows, folding(props.expanded, tall, table.unpack(top)))
					else
						for _, node in top do
							table.insert(rows, node)
						end
					end
				end
				if not bottom_up then
					place_top()
				end
				local function trailing(item: Item): Node?
					local node = if props.trailing_item
						then props.trailing_item(item, function(): boolean
							return hi:get() == item.value
						end)
						else nil
					local expanded = props.expanded
					if not node or not expanded then
						return node
					end
					return ui.show(expanded, node)
				end
				local function item_row(item: Item?, measure: boolean): Node
					if type(item) ~= "table" then
						return ui.div {}
					end
					local item_label = item.label or ""
					local r = row({
						id = row_id(item.value),
						role = "option",
						disabled = item.disabled,
						-- With a search the keys stay in it, a press included;
						-- with none, each row takes them in turn.
						focusable = roving and not item.disabled,
						focus_on_press = if roving then nil else false,
						focus = { outline = 0, border = 0 },
						on_mount = if roving
							then function(el: Element)
								row_els[item.value] = el
							end
							else nil,
						on_focus = if roving
							then function()
								hi:set(item.value)
							end
							else nil,
						-- (Out of reach it takes no pointer: the box round it does.)
						pointer_events = if item.disabled then "none" else nil,
						-- A row with a hint is heard as it reads: its name,
						-- then its hint while that shows.
						label = if item.hint
							then function(): string
								return if hint_shown(item) then `{item_label} {item.hint}` else item_label
							end
							else nil,
						selected = function(): boolean
							return value:get() == item.value
						end,
						bg = function()
							if props.expanded and not props.expanded() then
								return if under:get() == item.value then "$hover" else "transparent"
							end
							if value:get() == item.value then
								return "$zeron.menu.selected"
							end
							return if hi:get() == item.value then "$hover" else "transparent"
						end,
						on_hover = function(inside: boolean)
							if inside then
								past = nil
								hi:set(item.value)
								under:set(item.value)
							elseif under:peek() == item.value then
								under:set(nil)
							end
						end,
						on_click = function()
							if props.expanded and not props.expanded() then
								if props.on_expand then
									props.on_expand()
								end
								return
							end
							choose(item.value)
						end,
						tall = item.description ~= nil,
						on_resize = if measure and item.description
							then function(size: { w: number, h: number })
								local key = key_of(item)
								if math.abs((tall_h[key] or 0) - size.h) >= 0.5 then
									tall_h[key] = size.h
									remeasured:set(remeasured:peek() + 1)
								end
							end
							else nil,
						opacity = if item.disabled
							then "$zeron.disabled"
							else nil,
						cursor = if item.disabled then "default" else nil,
						tooltip = item.tooltip,
						-- (Beside the panel, never over the rows round it.)
						tooltip_placement = if item.tooltip then { side = "right", align = "center", offset = 12 } else nil,
						tooltip_delay = if item.tooltip then 500 else nil,
						if item.bare then nil else tile(item),
						if item.description
							then ui.column {
								grow = 1,
								min_w = 0,
								gap = "$zeron.space.hair",
								if item.private
									then PrivateText {
										item_label,
										reveal = false,
										truncate = true,
										style = "body_strong",
										tone = "primary",
									}
									else Text {
										item_label,
										literal = true,
										style = "body_strong",
									},
								Text {
									item.description,
									literal = true,
									style = "caption",
									tone = "tertiary",
									wrap = true,
								},
							}
							elseif item.bare then ui.row {
								grow = 1,
								min_w = 0,
								gap = "$space.2",
								items = "center",
								-- (Short of room, the tag gives way, never the name.)
								Text { item.label, style = "body", shrink = 0 },
								if item.tag
									then FadeText {
										item.tag,
										shrink = 1,
										min_w = 0,
										style = "footnote",
										tone = "tertiary",
									}
									else nil,
							}
							elseif item.hint then named(item, function(): boolean
								return hi:get() == item.value
							end)
							else text(item_label),
						if item.tag and not item.bare
							then Text {
								item.tag,
								literal = true,
								style = "footnote",
								tone = "tertiary",
								self = "center",
								shrink = 0,
							}
							else nil,
						if item.warn
							then ui.div { self = "center", shrink = 0, color = "$warning", Icon { name = "wifi-off", size = "xs" } }
							else nil,
						trailing(item),
						if props.expanded
							then ui.show(function()
								return value:get() == item.value and not (props.expanded :: () -> boolean)()
							end, ui.div {
								self = "center",
								color = "$text.tertiary",
								Icon { name = "alt-arrow-down", size = "sm" },
							})
							else nil,
					}, false)
					if item.disabled then
						-- A disabled row hears no pointer: a box round it does,
						-- so the highlight leaves the row before it (and the
						-- keys go on from here), and a press on it leaves the
						-- keys where they are.
						r = ui.div {
							w_full = true,
							focus_on_press = false,
							on_hover = function(inside: boolean)
								if inside then
									past = item.value
									hi:set(nil)
								end
							end,
							r,
						}
					end
					if props.wrap_item then
						r = props.wrap_item(item, r)
					end
					if not props.expanded then
						return r
					end
					local expanded = props.expanded
					return ui.div {
						w_full = true,
						opacity = function(): number
							return if expanded() or value:get() == item.value then 1 else 0
						end,
						r,
					}
				end
				local function said(): Empty
					local q = query:get()
					if props.empty then
						local custom = props.empty(q)
						if type(custom) == "table" then
							return custom
						end
					end
					return {
						title = locale.s("ds.dropdown.no_matches"),
						hint = if q ~= "" then locale.s("ds.dropdown.nothing_matches", { query = q }) else nil,
					}
				end
				local function waiting(): boolean
					return (props.loading ~= nil and props.loading()) or (props.empty ~= nil and said().loading == true)
				end
				local function nothing(): { Node }
					return {
						ui.show(function()
							return #shown:get() == 0 and waiting()
						end, Menu.Loading { label = locale.t("common.loading") }),
						ui.show(function()
							return #shown:get() == 0 and not waiting()
						end, ui.column {
							w_full = true,
							h = if props.expanded
								then function(): number
									return math.max(EMPTY_H, view_h:get()) - INSET * 2
								end
								else EMPTY_H - INSET * 2,
							relative = true,
							overflow = "hidden",
							rounded = Menu.row_radius(),
							fade = { 16, 16 },
							px = "$space.4",
							gap = "$zeron.space.tight",
							items = "center",
							justify = "center",
							ui.div {
								absolute = true,
								left = 0,
								right = 0,
								top = 0,
								bottom = 0,
								pointer_events = "none",
								bg_shader = ascii.QUIET,
								shader_params = ascii.quiet("$text.tertiary", 0.15, { 100, 20 }),
								on_mount = ascii.drift,
							},
							Text {
								function(): string
									local s = said()
									return control.text(if s then s.title else nil) or ""
								end,
								literal = true,
								style = "label",
								tone = "secondary",
							},
							ui.show(function(): boolean
								local s = said()
								return s ~= nil and s.hint ~= nil
							end, Text {
								function(): string
									local s = said()
									return control.text(if s then s.hint else nil) or ""
								end,
								style = "caption",
								tone = "tertiary",
								align = "center",
								wrap = true,
								w_full = true,
							}),
							-- What fills it, where there's a way ("Retry"), read as
							-- it's pressed: the message is made again as it changes.
							ui.show(function(): boolean
								return said().action ~= nil
							end, ui.div {
								pt = "$zeron.space.tight",
								Button {
									tone = "secondary",
									size = "xs",
									label = function(): string
										local a = said().action
										return if a then control.text(a.label) or "" else ""
									end,
									on_click = function()
										local a = said().action
										if a then
											a.on_click()
										end
									end,
									function(): string
										local a = said().action
										return if a then control.text(a.label) or "" else ""
									end,
								},
							}),
						}),
					}
				end
				if listless then
				elseif props.search == false then
					local items: { Node } = {
						ui.show(
							function(): boolean
								return #shown:get() > 0
							end,
							ui.each(shown, function(item: Item)
								return item_row(item, false)
							end, { key = key_of, w_full = true, gap = "$zeron.list.gap" })
						),
					}
					for _, node in nothing() do
						table.insert(items, node)
					end
					-- (Beside other controls the list is a stop of its own, the
					-- panel round it no list.)
					table.insert(
						rows,
						gated(ui.column {
							w_full = true,
							p = "$space.1",
							gap = "$zeron.list.gap",
							role = if controls then "listbox" else nil,
							label = if controls then props.label else nil,
							on_key = if controls then keys else nil,
							table.unpack(items),
						})
					)
				else
					-- As tall as its rows, up to the view: a short list leaves
					-- no empty space under it.
					-- (Folding: the window's height, eased with its scroll.)
					local natural: any = if props.expanded then view_h else list_height
					-- Fitted: no taller than leaves what stands round it room in
					-- the panel, so the panel ends short of the window's edge.
					local function h(): number
						local v: number = if type(natural) == "function" then natural() else natural:get()
						local all, own = content_ref.height, list_ref.height
						if not props.fit or not all or not own then
							return v
						end
						local around = all - own + PANEL_EDGES
						if props.on_height and not folded() then
							local rows = Menu.LEAST_ROWS * step() - gap() + INSET * 2
							props.on_height(around + (if props.search == false then v else math.min(v, rows)))
						end
						return math.min(v, math.max(row_h() * 2, kept_room() - around))
					end
					-- Only the rows in view are built (a repository's thousands
					-- of branches cost what a screenful does), each as tall as
					-- it lays out.
					local list = ui.show(
						function(): boolean
							return #shown:get() > 0
						end,
						ui.list {
							ref = list_ref,
							w_full = true,
							h = h,
							px = "$space.1",
							py = ui.raw(INSET - gap() / 2, "the list's inset, less a row's half gap"),
							data = shown,
							key = key_of,
							measured = true,
							height = step(),
							estimate = { height = step(), has = { description = { height = tall_row() - row_h() } } },
							offset = offset,
							fade = function()
								if folded() then
									return { 0, 0 }
								end
								local most = math.max(0, whole:get() - list_view())
								local o = offset:get()
								return { math.min(o, 12), math.min(math.max(0, most - o), 12) }
							end,
							on_resize = function()
								back_on_chosen()
							end,
							row = function(item: Item?): Node
								if type(item) ~= "table" then
									return ui.div {}
								end
								return ui.column {
									w_full = true,
									py = ui.raw(gap() / 2, "half the list's gap, either side of a row"),
									item_row(item, true),
								}
							end,
						},
						ui.column {
							w_full = true,
							h = h,
							overflow = "hidden",
							ui.column {
								w_full = true,
								shrink = 0,
								p = "$space.1",
								gap = "$zeron.list.gap",
								-- (Not over rows on their way: they stand where theirs will.)
								ui.show(function(): boolean
								return not (props.loading ~= nil and props.loading())
								end, ui.div { w_full = true }),
								table.unpack(nothing()),
							},
						}
					)
					if props.expanded then
						local function chosen_value(): string?
							local v = value:peek()
							return if index_of(v) then v else nil
						end
						list = ui.div {
							w_full = true,
							relative = true,
							list,
							ui.show(
								folded,
								ui.div {
									class = "folded",
									absolute = true,
									left = 0,
									right = 0,
									top = 0,
									bottom = 0,
									cursor = "pointer",
									-- Folded, it is the panel's one row, and holds the keys.
									role = "button",
									label = function(): string
										return label_of(value:get() or "")
									end,
									focusable = true,
									focus = { outline = 0, border = 0 },
									on_key = keys,
									on_mount = function(el: Element)
										fold_el = el
										if not by_pointer then
											keys_back()
										end
									end,
									on_hover = function(inside: boolean)
										under:set(if inside then chosen_value() else nil)
									end,
									on_click = function()
										if props.on_expand then
											props.on_expand()
										end
										ui.after(0, function()
											if search_el then
												search_el:focus()
											end
										end)
									end,
								}
							),
						}
					end
					-- (A panel holding only its list is the list itself.)
					table.insert(
						rows,
						gated(ui.column {
							w_full = true,
							role = if props.list_when and not controls then nil else "listbox",
							label = if props.list_when and not controls then nil else props.label,
							list,
						})
					)
				end
				if props.actions and #props.actions > 0 then
					local all = props.actions
					local function any_shown(): boolean
						for _, action in all do
							if not action.shown or action.shown() then
								return true
							end
						end
						return false
					end
					local acts: { Node } = {}
					for n, action in props.actions do
						local key = `action:{n}`
						local made = row({
							id = row_id(key),
							focusable = roving,
							focus_on_press = if roving then nil else false,
							focus = { outline = 0, border = 0 },
							on_mount = if roving
								then function(el: Element)
									row_els[key] = el
								end
								else nil,
							on_focus = if roving
								then function()
									hi:set(key)
								end
								else nil,
							color = "$text.secondary",
							bg = function()
								return if hi:get() == key then "$hover" else "transparent"
							end,
							on_hover = function(inside: boolean)
								if inside then
									hi:set(key)
								end
							end,
							on_click = function()
								run(n)
							end,
							Menu.glyph(action.icon),
							text(action.label),
						}, false)
						table.insert(acts, if action.shown then ui.show(action.shown, made) else made)
					end
					table.insert(
						rows,
						ui.show(
							any_shown,
							ui.column {
								w_full = true,
								gap = 0,
								rule(),
								ui.column { w_full = true, p = "$space.1", gap = "$zeron.list.gap", table.unpack(acts) },
							}
						)
					)
				end
				if bottom_up then
					place_top()
				end
				return rows
			end
			local rows: { Node } = {}
			for _, row in browse() do
				table.insert(rows, row)
			end
			if props.extra then
				local foot = ui.column { w_full = true, rule(), ui.column { w_full = true, p = "$space.1", gap = "$zeron.list.gap", props.extra } }
				table.insert(rows, if props.extra_when then ui.show(props.extra_when, foot) else foot)
			end
			local function finish(col: { [any]: any }): Node
				if corridor and not props.submenu then
					col.on_pointer_move = function(ev: PointerEvent)
						corridor:move_parent({ x = ev.x, y = ev.y })
					end
					col.on_hover = function(inside: boolean)
						if not inside then
							corridor:leave_parent()
						end
					end
				end
				return ui.column(col)
			end
			if props.search == false then
				-- No field to type in: the rows take the keys, the one lit
				-- focused as it opens.
				if controls then
					return finish {
						ref = content_ref,
						-- (Its whole height, past a capped panel: what the list gives up is read from it.)
						shrink = 0,
						w_full = true,
						gap = 0,
						on_mount = function(el: Element)
							root_el = el
							if not by_pointer then
								keys_back()
							end
						end,
						table.unpack(rows),
					}
				end
				return finish {
					ref = content_ref,
					-- (Its whole height, past a capped panel: what the list gives up is read from it.)
					shrink = 0,
					-- The panel's full width, so its rules reach both edges
					-- (not the width of its widest row).
					w_full = true,
					gap = 0,
					role = "listbox",
					label = props.label,
					focusable = true,
					focus = { outline = 0 },
					on_mount = function(el: Element)
						root_el = el
						if by_pointer then
							return
						end
						el:focus()
						keys_back()
					end,
					on_key = keys,
					table.unpack(rows),
				}
			end
			-- A list that can go (`list_when`): the panel itself holds the focus
			-- when it does, as the search it was in goes with it (a popover
			-- loses its focus, and closes, otherwise), and takes the keys. (With
			-- rows of its own over the list, the first of them does.)
			if props.list_when then
				local list_when = props.list_when
				ui.effect(function()
					if not list_when() and root_el then
						-- At once (before the search can take the focus with it),
						-- and again once the list has gone.
						local el = root_el
						el:focus()
						ui.after(0, function()
							el:focus()
						end)
					end
				end)
				return finish {
					ref = content_ref,
					-- (Its whole height, past a capped panel: what the list gives up is read from it.)
					shrink = 0,
					w_full = true,
					gap = 0,
					role = if controls then nil else "listbox",
					label = if controls then nil else props.label,
					focusable = not controls,
					focus = { outline = 0 },
					on_key = if controls then nil else keys,
					on_mount = function(el: Element)
						root_el = el
						if not list_when() and not by_pointer then
							ui.after(0, function()
								el:focus()
							end)
						end
					end,
					table.unpack(rows),
				}
			end
			local on_escape = props.on_escape
			return finish {
				ref = content_ref,
				-- (Its whole height, past a capped panel: what the list gives up is read from it.)
				shrink = 0,
				w_full = true,
				gap = 0,
				on_key = if on_escape
					then function(e): boolean
						if e.key == "Escape" and on_escape() then
							keys_back()
							return true
						end
						return false
					end
					else nil,
				table.unpack(rows),
			}
		end,
	}
	if props.submenu then
		local build = panel.build
		panel.build = nil
		panel.anchor = nil
		panel.trigger = trigger
		panel.label = props.label
		panel[1] = ui.presence(function(): boolean
			return open:get()
		end, function(visible: boolean): Node
			if not visible then
				return ui.div {}
			end
			return ui.column {
				w_full = true,
				on_mount = function(el: Element)
					panel_el = el
					if corridor and corridor_item then
						corridor:mount_panel(corridor_item :: Menu.CorridorItem, el)
					end
				end,
				on_hover = function(inside: boolean)
					if corridor and corridor_item then
						local item = corridor_item :: Menu.CorridorItem
						over_panel = inside
						if inside then
							corridor:enter_panel(item)
						else
							corridor:leave_panel(item)
						end
					else
						hover(inside, true)
					end
				end,
				-- The keys in it (its search, typed in) hold it open.
				on_focus = function()
					keys_inside = true
					stop_close()
				end,
				on_blur = function()
					keys_inside = false
					if corridor and corridor_item then
						-- (The pointer gone meanwhile: it closes as it would have.)
						if not over_panel then
							corridor:leave_panel(corridor_item :: Menu.CorridorItem)
						end
					else
						close_soon()
					end
				end,
				build(),
			}
		end)
		return ui.submenu(panel)
	end
	return ui.popover(panel)
end)
