-- Tabs: the views of one thing, side by side, the chosen one marked. Looks:
-- `underline` (a page's or a panel's sections: a two-point bar springing
-- under the chosen label, a hairline under them all), `pill` (a quiet run
-- of views in a header: the chosen one on the flat selected wash, the
-- segmented control's thumb without its track), `list` (a window's pages,
-- down its side) and `icon` (a square a glyph, its label its name and its
-- tooltip). A tab may carry an icon and a count. One Tab stop, the arrows
-- moving between tabs (zgx gives `role = "tablist"` that; the list's run
-- down) and choosing as they go.
--
-- `Tabs { value = state, options = { { value = "files", label = "Files", count = 12 }, … } }`.
--
-- What the rows that aren't a plain run need:
--   glide = false       the chosen wash moves at once
--   focusable = false   the keys are elsewhere (a field's, cycling them)
--   collapsible = true  clicking the chosen one sets nil
--   on_choose           takes the choice instead of setting `value`
--   options             a function or a state, for tabs that come and go

local motion = require("@self/motion")
local Icon = require("@self/icon")
local TabStrip = require("@self/tab_strip")
local control = require("@self/control")
local Text = require("@self/text")
local SectionTitle = require("@self/section_title")

-- (A tab's label may be a message, `ui.t`, drawn as it is.)
export type Option = {
	value: any,
	label: any,
	-- What assistive technology calls it, when not what it shows.
	name: any?,
	icon: Icon.Name?,
	-- In the icon's place (a Tile, a mark; a function makes it where it shows).
	lead: any?,
	-- A number, a function of one, or a node (a RollText).
	count: any?,
	-- Whether the label shows (its name stays).
	label_when: (() -> boolean)?,
	tooltip: (string | Node)?,
	-- The glyph alone: its label is its name and its tooltip.
	icon_only: boolean?,
	-- A heading between runs, in a list: not a tab.
	heading: any?,
	-- Whether it's there.
	when: (() -> boolean)?,
	expanded: (() -> boolean)?,
	disabled: boolean?,
	id: string?,
	class: string?,
}
export type Look = "underline" | "pill" | "list" | "icon"
export type Props = {
	value: any,
	options: { Option } | (() -> { Option }) | Readable<{ Option }>,
	look: Look?,
	size: ("xs" | "sm" | "md")?,
	-- What assistive technology calls the list.
	label: Label?,
	rule: boolean?,
	trail: Node?,
	inset: any?,
	on_change: ((value: any) -> ())?,
	on_choose: ((value: any) -> ())?,
	-- A click on the chosen one chooses it again (a page gone back to its
	-- top, a jump).
	reselect: boolean?,
	glide: boolean?,
	focusable: boolean?,
	collapsible: boolean?,
	-- Whether focus arriving chooses (the arrows' way; on by default).
	follow_focus: boolean?,
	-- Whether a tab counts as chosen, when more than `value` says.
	chosen: ((value: any) -> boolean)?,
	-- The indicator shows only while this holds.
	indicator_when: (() -> boolean)?,
	-- A tab's height, corner and side room, when not the look's.
	height: any?,
	tab_w: any?,
	rounded: any?,
	px: any?,
	pl: any?,
	pr: any?,
	gap: any?,
	-- `icon` look: its mark, the wash or a short accent bar on the rule
	-- beside it (`bar_side` says which).
	mark: ("wash" | "bar")?,
	bar_side: ("top" | "bottom")?,
	-- The ink of a tab at rest, and under the pointer.
	rest_ink: (string | () -> string)?,
	hover_ink: string?,
	-- The chosen one keeps its look as it's pressed.
	hold_chosen: boolean?,
	label_style: Text.Style?,
	-- A quiet count: `footnote`, tertiary, whichever is chosen.
	quiet_count: boolean?,
	tooltip_delay: number?,
	-- Merged last into the row of tabs.
	box: { [any]: any }?,
}

local SPRING: SpringOptions = motion.SPRINGS.control

local press = ui.variants {
	variants = { held = { [true] = {}, [false] = { active = { bg = "$pressed" } } } },
	defaults = { held = false },
}

return ui.component(function(props: Props): Node
	local value = props.value
	local look: Look = props.look or "underline"
	local size: "xs" | "sm" | "md" = props.size or "md"
	local pill, list, glyphs = look == "pill", look == "list", look == "icon"
	local fixed = type(props.options) == "table" and getmetatable(props.options :: any) == nil
	local glide = fixed and props.glide ~= false and (pill or look == "underline")
	local bar = glyphs and props.mark == "bar"
	-- The chosen one on its own wash, where nothing glides to it.
	local flat = not glide and (pill or list or (glyphs and not bar))
	local height = props.height
		or (
			if list then "$zeron.menu.row"
			elseif glyphs then control.SCALE.md
			elseif pill then control.SCALE[size]
			elseif size == "sm" then control.SCALE.md
			else control.SCALE.lg
		)
	local corner = props.rounded
		or (
			if pill then "$radius.lg"
			elseif list then "$radius.md"
			elseif glyphs then "$zeron.icon_button.radius"
			else "$radius.sm"
		)
	local can_focus = props.focusable ~= false
	local follows = can_focus and not props.collapsible and props.follow_focus ~= false
	local function rest(): string
		local r = props.rest_ink
		if type(r) == "function" then
			return r()
		end
		return r or "$text.secondary"
	end
	local function take(v: any)
		if props.on_choose then
			props.on_choose(v)
		else
			value:set(v)
		end
		if props.on_change then
			props.on_change(v)
		end
	end
	local function choose(o: Option)
		if o.disabled then
			return
		end
		local was = value:peek()
		if props.collapsible and was == o.value then
			take(nil)
		elseif was ~= o.value or props.reselect then
			take(o.value)
		end
	end
	local refs: { [any]: any } = {}

	local function tab(o: Option): Node
		if o.heading then
			return ui.row {
				h = "$zeron.menu.heading",
				px = "$space.2",
				pt = "$space.2",
				items = "center",
				SectionTitle { o.heading },
			}
		end
		local ref = ui.ref()
		refs[o.value] = ref
		local function chosen(): boolean
			if props.chosen then
				return props.chosen(o.value)
			end
			return value:get() == o.value
		end
		local hovered = ui.use_state(false)
		local washes = (pill or list or glyphs) and not o.disabled
		local count: Node? = nil
		if o.count ~= nil then
			local c = o.count
			if type(c) == "number" or type(c) == "function" then
				count = Text {
					function()
						return tostring(if type(c) == "function" then (c :: () -> any)() else c)
					end,
					style = if props.quiet_count then "footnote" else "label",
					tabular = true,
					color = if props.quiet_count
						then "$text.tertiary"
						else function()
							return if chosen() then "$text.secondary" else "$text.tertiary"
						end,
				}
			else
				count = c
			end
		end
		local lead: Node? = nil
		if o.lead ~= nil then
			lead = if type(o.lead) == "function" then (o.lead :: () -> Node)() else o.lead
		elseif o.icon then
			lead = ui.div {
				shrink = 0,
				y = control.NUDGE,
				Icon { name = o.icon, size = if size == "md" or list then "md" else "sm" },
			}
		end
		local words: Node? = nil
		if not o.icon_only then
			local style: Text.Style = props.label_style
				or (if list then "body" elseif size == "md" then "body_strong" else "caption_strong")
			local text = Text { o.label, style = style, tone = "inherit" }
			words = if o.label_when then ui.show(o.label_when, text) else text
		end
		local node = ui.row {
			id = o.id,
			class = o.class,
			ref = ref,
			role = "tab",
			selected = chosen,
			expanded = o.expanded,
			label = o.name or o.label,
			tooltip = o.tooltip or (if o.icon_only then control.text(o.label) else nil),
			tooltip_delay = props.tooltip_delay,
			focusable = can_focus and not o.disabled,
			disabled = o.disabled,
			cursor = if o.disabled then nil else "pointer",
			opacity = if o.disabled then "$zeron.disabled" else nil,
			w = if glyphs then props.tab_w or height else nil,
			w_full = if list then true else nil,
			h = height,
			px = if props.pl or props.pr
				then nil
				else props.px or (if glyphs then 0 elseif pill then "$space.3" elseif list then "$space.2" else "$space.1"),
			pl = props.pl,
			pr = props.pr,
			gap = if list then "$space.2" else "$zeron.space.tight",
			items = "center",
			justify = if glyphs then "center" else nil,
			shrink = 0,
			rounded = corner,
			relative = true,
			bg = if flat
				then function(): string
					return if chosen() then "$zeron.selected.flat.bg" else "transparent"
				end
				else nil,
			color = function(): string
				if chosen() then
					return "$text.primary"
				end
				return if props.hover_ink and washes and hovered:get() then props.hover_ink else rest()
			end,
			-- (Under the pointer, the wash fades in, `TabStrip.Wash`, the ink
			-- brightening, to `hover_ink` where it's said; pressed, it darkens,
			-- as the strips'. The underline look changes ink alone.)
			hover = if o.disabled or props.hover_ink then nil else { color = "$text.primary" },
			variants = if washes
				then press {
					held = function(): boolean
						return (flat or props.hold_chosen == true) and chosen()
					end,
				}
				else nil,
			on_hover = if washes
				then function(inside: boolean)
					hovered:set(inside)
				end
				else nil,
			focus = if can_focus then (if list then control.ring_inset else control.ring) else nil,
			on_click = function()
				choose(o)
			end,
			on_key = if follows then control.note_arrow else nil,
			on_focus = if follows
				then function()
					if control.arrowed() then
						choose(o)
					end
				end
				else nil,
			if washes
				then TabStrip.Wash(function(): boolean
					return hovered:get() and (bar or not chosen())
				end, corner)
				else nil,
			lead,
			words,
			count,
			-- A short bar on the rule beside the row, over it or under it.
			if bar
				then ui.show(
					chosen,
					ui.div {
						absolute = true,
						left = ui.theme.get("space.2") :: number,
						right = ui.theme.get("space.2") :: number,
						top = if props.bar_side == "top" then -4 else nil,
						bottom = if props.bar_side == "top" then nil else -4,
						h = 2,
						rounded = "$radius.full",
						bg = "$accent",
					}
				)
				else nil,
		}
		return if o.when then ui.show(o.when, node) else node
	end

	local kids: { any } = {}
	if fixed then
		local options = props.options :: { Option }
		for _, o in options do
			table.insert(kids, tab(o))
		end
		if glide then
			local function shown(o: Option): boolean
				return o.heading == nil and (o.when == nil or o.when())
			end
			local function width(o: Option): number
				local r = refs[o.value]
				return if r then r.width or 0 else 0
			end
			-- The gap between tabs, in points for the indicator's sums (the
			-- row's own gap, zeron.space.hair or space.4).
			local GAP = if pill then 2 else 16
			local function measured(): boolean
				for _, o in options do
					if shown(o) and width(o) <= 0 then
						return false
					end
				end
				return true
			end
			local function place(): (number, number)
				local v = value:get()
				local at, first = 0, nil
				for _, o in options do
					if shown(o) then
						first = first or o
						if o.value == v then
							return at, width(o)
						end
						at += width(o) + GAP
					end
				end
				-- (Nothing chosen: on the first, or nowhere when that's allowed.)
				return 0, if first and not props.collapsible then width(first) else 0
			end
			local w = motion.spring(ui.computed(function(): number
				local _, tab_w = place()
				return tab_w
			end), SPRING)
			local x = motion.spring(ui.computed(function(): number
				local at = place()
				return at
			end), SPRING)
			local when = props.indicator_when
			local indicator = if pill
				then ui.div {
					absolute = true,
					left = 0,
					top = 0,
					h = height,
					rounded = corner,
					bg = "$zeron.selected.flat.bg",
					w = w,
					x = x,
					opacity = if when
						then ui.tween(ui.computed(function(): number
							return if when() then 1 else 0
						end), motion.step("base"))
						else nil,
					pointer_events = "none",
				}
				else ui.div {
					absolute = true,
					left = 0,
					bottom = 0,
					h = 2,
					rounded = "$radius.full",
					bg = "$text.primary",
					w = w,
					x = x,
					pointer_events = "none",
				}
			table.insert(kids, 1, ui.show(measured, indicator))
		end
	else
		-- (A state holds no message or function: it holds the tabs' keys,
		-- each row made from the options as they stand.)
		local options: any = props.options
		local current: { [any]: Option } = {}
		local function key_of(o: Option): any
			return if o.heading then `heading:{o.heading}` else o.value
		end
		local keys = ui.computed(function(): { any }
			local now: { Option } = if type(options) == "function" then (options :: () -> { Option })() else options:get()
			local out: { any } = {}
			for _, o in now do
				local k = key_of(o)
				current[k] = o
				table.insert(out, k)
			end
			return out
		end)
		table.insert(
			kids,
			ui.each(keys, function(k: any): Node
				return tab(current[k])
			end, {
				key = function(k: any): any
					return k
				end,
				w_full = if list then true else nil,
				gap = if list then "$zeron.list.gap" else "$zeron.space.hair",
				direction = if list then nil else "row",
			})
		)
	end
	local row_props: { [any]: any } = {
		role = "tablist",
		label = props.label,
		relative = true,
		gap = props.gap
			or (if pill or glyphs then "$zeron.space.hair" elseif list then "$zeron.list.gap" else "$space.4"),
		items = if list then nil else "center",
		shrink = 0,
		w_full = if list then true else nil,
		focus_group = if list then "vertical" else nil,
	}
	for k, v in props.box or {} do
		row_props[k] = v
	end
	for _, k in kids do
		table.insert(row_props, k)
	end
	local row = if list then ui.column(row_props) else ui.row(row_props)
	if look ~= "underline" or props.rule == false then
		return row
	end
	local line = if props.trail or props.inset
		then ui.row { w_full = true, px = props.inset, items = "center", gap = "$space.3", row, ui.div { grow = 1 }, props.trail }
		else row
	return ui.column {
		relative = true,
		w_full = true,
		ui.div { absolute = true, left = 0, right = 0, bottom = 0, h = control.HAIRLINE, bg = "$border.subtle", pointer_events = "none" },
		line,
	}
end)
