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
local Skeleton = require("@self/skeleton")
local control = require("@self/control")
local locale = require("@self/locale")
local EditorMenu = require("@self/editor_menu")
local Button = require("@self/button")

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
export type Menu = {
	open: State<boolean>,
	toggle: () -> (),
	on_mount: ((el: Element) -> ())?,
	on_hover: ((inside: boolean) -> ())?,
	on_pointer_move: ((ev: PointerEvent) -> ())?,
	on_click: (() -> ())?,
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
	filter: ((item: Item) -> boolean)?,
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
	head: Node?,
	extra: Node?,
	width: number?,
	trigger: ((menu: Menu) -> Node)?,
	submenu: boolean?,
	corridor: Menu.Corridor?,
	fold: (() -> number)?,
	accent: (() -> boolean)?,
	label: Label?,
	placement: { side: string?, align: string?, offset: number? }?,
	bottom_up: boolean?,
}

local ROW = 28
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

local VIEW, INSET, GUTTER = 220, 4, ROW
local function gap(): number
	return (ui.theme.get("zeron.list.gap") :: number?) or 2
end
local function step(): number
	return ROW + gap()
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
		text_size = "$font.size.md",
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
			w = 18,
			h = 18,
			shrink = 0,
			items = "center",
			justify = "center",
			AgentMark { label = item.label, seed = item.svg_seed, icon = item.svg, size = 14, bare = true },
		}
	end
	if item.mark then
		return ui.div { w = 18, h = 18, shrink = 0, items = "center", justify = "center", Mark { name = item.mark, size = 14, bare = true } }
	end
	local label = item.label or ""
	return ui.div {
		w = 18,
		h = 18,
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
		h = 26,
		px = "$space.2",
		gap = "$space.1",
		rounded = "$radius.md",
		text_size = "$font.size.sm",
		bg = "$zeron.secondary.bg",
		color = "$text.secondary",
		hover = { bg = "$zeron.secondary.hover", color = "$text.primary" },
		active = { bg = "$zeron.secondary.active", color = "$text.primary" },
		label = "$text.primary",
		detail = "$text.tertiary",
		glyph = 14,
	},
	ghost = {
		h = 32,
		px = "$zeron.space.tight",
		gap = "$zeron.space.tight",
		rounded = "$radius.md",
		text_size = "$font.size.sm",
		bg = "#00000000",
		color = "$text.primary",
		hover = { bg = "$hover" },
		active = { bg = "$pressed" },
		label = nil,
		detail = "$text.tertiary",
		glyph = 16,
	},
	chip = {
		h = 24,
		px = "$zeron.space.tight",
		gap = "$zeron.space.tight",
		rounded = "$radius.lg",
		text_size = "$font.size.sm",
		lift = "$zeron.space.hair",
		bg = "#00000000",
		color = "$zeron.dropdown.chip.ink",
		hover = { bg = "$hover", color = "$zeron.dropdown.chip.ink_hover" },
		active = { bg = "$pressed", color = "$zeron.dropdown.chip.ink_hover" },
		label = nil,
		detail = "$zeron.dropdown.chip.detail",
		glyph = 12,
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
				duration = math.max(900, travel * 25),
				delay = 700,
				loopDelay = 1000,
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
				ui.text {
					item.label or "",
					literal = true,
					shrink = 0,
					text_size = "$font.size.md",
					color = "$text.primary",
				},
				ui.show(function(): boolean
					return hint_shown(item)
				end, ui.text {
					item.hint or "",
					literal = true,
					shrink = 0,
					text_size = "$font.size.md",
					color = "$text.tertiary",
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
				if (keep == nil or keep(item)) and found(item, q) then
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
		return if item.description then tall_h[key_of(item)] or tall_row() else ROW
	end
	local function row_at(list: { Item }, i: number): (number, number)
		local top = INSET + (i - 1) * step()
		for j = 1, i - 1 do
			if list[j].description then
				top += height_of(list[j]) - ROW
			end
		end
		return top, if list[i] then height_of(list[i]) else ROW
	end
	local function extent(list: { Item }): number
		local h = list_h(#list)
		for _, item in list do
			if item.description then
				h += height_of(item) - ROW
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
	local function reveal(i: number)
		local list = shown:peek()
		local top, h = row_at(list, i)
		local o = offset:peek()
		local most = math.max(0, extent(list) - VIEW)
		if top - GUTTER < o then
			offset:set(math.max(0, top - GUTTER))
		elseif top + h + GUTTER > o + VIEW then
			offset:set(math.min(most, top + h + GUTTER - VIEW))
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
			at = if by > 0 then 0 else #list + 1
		end
		local i = (at + by - 1) % #list + 1
		hi:set(list[i])
		local n = #shown:peek()
		reveal(math.min(i, math.max(n, 1)))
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
	end
	local function settle(list: { Item })
		local chosen_at = if query:peek() == "" then index_of(value:peek()) else nil
		offset:set(0)
		if chosen_at and list[chosen_at] then
			hi:set(list[chosen_at].value)
			reveal(chosen_at)
		else
			hi:set(if list[1] then list[1].value else nil)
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
		label_node = FadeText { chosen, roll = true, rolls = rolls, color = TRIGGER[tone].label }
	end
	if props.loading then
		label_node = ui.show(props.loading, Skeleton.Bar { w = ui.raw(64, "about a model's name"), h = 10 }, label_node)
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
		else
			show_panel()
		end
	end
	local over_trigger = false
	local over_panel = false
	local cancel_close: (() -> ())? = nil
	local function stop_close()
		if cancel_close then
			cancel_close()
			cancel_close = nil
		end
	end
	local function hover(inside: boolean, panel: boolean)
		if panel then
			over_panel = inside
		else
			over_trigger = inside
		end
		stop_close()
		if not over_trigger and not over_panel and open:peek() then
			cancel_close = ui.after(150, function()
				cancel_close = nil
				if not over_trigger and not over_panel then
					open:set(false)
				end
			end)
		end
	end
	if props.submenu then
		if corridor then
			local item = corridor:register(open, show_panel, function()
				open:set(false)
			end)
			corridor_item = item
			ui.on_cleanup(function()
				corridor:unregister(item)
			end)
			ui.effect(function()
				if not open:get() then
					corridor:closed(item)
				end
			end)
		else
			ui.on_cleanup(stop_close)
			ui.effect(function()
				if not open:get() then
					stop_close()
					over_panel = false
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
	}) else ui.button {
		ref = trigger_ref,
		label = props.label,
		h = trigger_props.h,
		px = trigger_props.px,
		gap = trigger_props.gap,
		items = "center",
		rounded = trigger_props.rounded,
		text_size = trigger_props.text_size,
		weight = "$font.weight.medium",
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
		if tone == "filled" then Icon { name = "alt-arrow-down", size = 12 } else nil,
	}

	local panel = Menu.panel {
		class = "dropdown-panel",
		open = open,
		anchor = trigger,
		placement = props.placement or { side = "bottom", align = "start", offset = 6 },
		w = props.width or "$zeron.menu.width",
		build = function()
			local search_el: any = nil
			local function keys(e): boolean
				if
					props.expanded
					and not props.expanded()
					and (e.key == "ArrowDown" or e.key == "ArrowUp")
				then
					if props.on_expand then
						props.on_expand()
					end
					return true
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
					return true
				elseif e.key == "Tab" then
					open:set(false)
					local el = trigger_ref:peek()
					if el then
						el:focus()
					end
					return true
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
						h = 36,
						px = "$space.3",
						gap = "$space.2",
						items = "center",
						color = "$text.tertiary",
						Icon { name = "search", size = 14 },
						ui.input(EditorMenu.on({
							value = query,
							label = if named or type(given) ~= "function" then search else locale.t("common.search"),
							placeholder = search,
							grow = 1,
							h = 24,
							px = 0,
							border = 0,
							bg = "#00000000",
							focus = { border = 0, outline = 0 },
							text_size = "$font.size.md",
							on_key = keys,
							on_mount = function(el)
								search_el = el
								ui.after(0, function()
									el:focus()
								end)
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
						role = "option",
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
								return if under:get() == item.value then "$hover" else "#00000000"
							end
							if value:get() == item.value then
								return "$zeron.menu.selected"
							end
							return if hi:get() == item.value then "$hover" else "#00000000"
						end,
						on_hover = function(inside: boolean)
							if inside then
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
						opacity = if item.disabled then ui.raw(0.45, "a choice out of reach, dimmed") else nil,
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
										text_size = "$font.size.md",
										line_height = "$font.line.md",
										weight = "$font.weight.medium",
										color = "$text.primary",
									}
									else ui.text {
										item_label,
										literal = true,
										text_size = "$font.size.md",
										line_height = "$font.line.md",
										weight = "$font.weight.medium",
										color = "$text.primary",
									},
								ui.text {
									item.description,
									literal = true,
									text_size = "$font.size.sm",
									line_height = "$font.line.sm",
									color = "$text.tertiary",
									wrap = true,
								},
							}
							elseif item.bare then ui.row {
								grow = 1,
								min_w = 0,
								gap = "$space.2",
								items = "center",
								-- (Short of room, the tag gives way, never the name.)
								ui.text {
									item.label,
									shrink = 0,
									text_size = "$font.size.md",
									color = "$text.primary",
								},
								if item.tag
									then FadeText {
										item.tag,
										shrink = 1,
										min_w = 0,
										text_size = "$font.size.xs",
										color = "$text.tertiary",
									}
									else nil,
							}
							elseif item.hint then named(item, function(): boolean
								return hi:get() == item.value
							end)
							else text(item_label),
						if item.tag and not item.bare
							then ui.text {
								item.tag,
								literal = true,
								self = "center",
								shrink = 0,
								text_size = "$font.size.xs",
								color = "$text.tertiary",
							}
							else nil,
						if item.warn
							then ui.div { self = "center", shrink = 0, color = "$warning", Icon { name = "wifi-off", size = 12 } }
							else nil,
						trailing(item),
						if props.expanded
							then ui.show(function()
								return value:get() == item.value and not (props.expanded :: () -> boolean)()
							end, ui.div {
								self = "center",
								color = "$text.tertiary",
								Icon { name = "alt-arrow-down", size = 14 },
							})
							else nil,
					}, false)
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
						end, ui.column {
							w_full = true,
							gap = "$zeron.list.gap",
							Skeleton.Bar { w_full = true, h = ROW, rounded = Menu.row_radius() },
							Skeleton.Bar { w_full = true, h = ROW, rounded = Menu.row_radius() },
							Skeleton.Bar { w_full = true, h = ROW, rounded = Menu.row_radius() },
						}),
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
							ui.text {
								function(): string
									local s = said()
									return string.upper(control.text(if s then s.title else nil) or "")
								end,
								literal = true,
								font = "$font.mono",
								text_size = "$font.size.xs",
								letter_spacing = 1,
								color = "$text.secondary",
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
					table.insert(rows, gated(ui.column { w_full = true, p = "$space.1", gap = "$zeron.list.gap", table.unpack(items) }))
				else
					local h = if props.expanded then view_h else list_height
					local list = ui.show(
						function(): boolean
							return #shown:get() > 0
						end,
						ui.list {
							w_full = true,
							h = h,
							px = "$space.1",
							py = ui.raw(INSET - gap() / 2, "the list's inset, less a row's half gap"),
							data = shown,
							key = key_of,
							measured = true,
							height = step(),
							estimate = { height = step(), has = { description = { height = tall_row() - ROW } } },
							offset = offset,
							fade = function()
								if folded() then
									return { 0, 0 }
								end
								local most = math.max(0, whole:get() - list_height())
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
								ui.div { w_full = true },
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
									aria_hidden = true,
									focusable = false,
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
					table.insert(rows, gated(list))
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
							color = "$text.secondary",
							bg = function()
								return if hi:get() == key then "$hover" else "#00000000"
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
				return finish {
					w_full = true,
					gap = 0,
					role = "listbox",
					label = props.label,
					focusable = true,
					focus = { outline = 0 },
					on_mount = function(el)
						el:focus()
					end,
					on_key = keys,
					table.unpack(rows),
				}
			end
			if props.list_when then
				local list_when = props.list_when
				local root: any = nil
				ui.effect(function()
					if not list_when() and root then
						local el = root
						el:focus()
						ui.after(0, function()
							el:focus()
						end)
					end
				end)
				return finish {
					w_full = true,
					gap = 0,
					role = "listbox",
					label = props.label,
					focusable = true,
					focus = { outline = 0 },
					on_key = keys,
					on_mount = function(el)
						root = el
						if not list_when() then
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
				w_full = true,
				gap = 0,
				on_key = if on_escape
					then function(e): boolean
						return e.key == "Escape" and on_escape()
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
				on_mount = if corridor and corridor_item
					then function(el: Element)
						corridor:mount_panel(corridor_item :: Menu.CorridorItem, el)
					end
					else nil,
				on_hover = function(inside: boolean)
					if corridor and corridor_item then
						local item = corridor_item :: Menu.CorridorItem
						if inside then
							corridor:enter_panel(item)
						else
							corridor:leave_panel(item)
						end
					else
						hover(inside, true)
					end
				end,
				build(),
			}
		end)
		return ui.submenu(panel)
	end
	return ui.popover(panel)
end)
