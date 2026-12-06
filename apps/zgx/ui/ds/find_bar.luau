-- A find bar: a field with the magnifier in it and its tally at the end, then
-- the previous and next match and Close. Enter and ↓ go on, Shift+Enter and ↑
-- back, Escape closes. It stands in the pane, a row over what it searches,
-- or floats over it (`placement = "float"`).
--
--   ds.FindBar { label = ui.t("chat.find.toolbar"), query = state,
--     tally = function() return ds.FindBarTally { query = …, count = n, current = at } end,
--     none = function() return n == 0 end, on_step = step, on_close = close }
--
-- What a search adds has its slots: `lead` before the field, `tools` after
-- it, `below` the rows under it (the module's `slot()` lines one up with the
-- field).

local glass = require("@self/glass")
local Icon = require("@self/icon")
local IconButton = require("@self/icon_button").IconButton
local TextField = require("@self/text_field")
local FadeText = require("@self/fade_text")
local toolbar = require("@self/toolbar")
local locale = require("@self/locale")

local FIELD, TALLY = 360, 96

export type Props = {
	-- The bar's name.
	label: Label,
	id: string?,
	query: State<string>,
	input_ref: any?,
	autofocus: boolean?,
	-- The field's name and placeholder, "Find" unless said.
	name: Label?,
	placeholder: any?,
	tally: () -> string,
	tally_tone: (() -> "tertiary" | "danger")?,
	-- Nothing to step to.
	none: () -> boolean,
	on_step: (by: number) -> (),
	on_close: () -> (),
	-- Tried first, with the field's keys.
	on_key: ((e: any) -> boolean?)?,
	lead: Node?,
	tools: Node?,
	below: { Node }?,
	max_field: number?,
	placement: ("row" | "float")?,
	-- Merged last: where a floating bar stands.
	box: { [any]: any }?,
}

-- What the tally says: "3 of 12", the count alone while none is current,
-- "No results", what's wrong with a pattern, or nothing before a search.
local function tally(o: { query: string, count: number, current: number?, more: boolean?, problem: string? }): string
	if o.problem then
		return o.problem
	end
	if o.query == "" then
		return ""
	end
	if o.count == 0 then
		return locale.s("ds.find_bar.no_results")
	end
	local total = if o.more then `{o.count}+` else tostring(o.count)
	local at = o.current or 0
	return if at > 0 then locale.s("ds.find_bar.count_of", { at = tostring(at), total = total }) else total
end

-- A glyph's width, for a row under the find row to line up with its field.
local function slot(): Node
	return ui.div { w = "$zeron.icon_button.sm", shrink = 0 }
end

local function step_button(key: string, icon: Icon.Name, on_click: () -> (), disabled: (() -> boolean)?): Node
	return IconButton {
		icon = icon,
		label = locale.t(key),
		size = "sm",
		tooltip_side = "bottom",
		disabled = disabled,
		on_click = on_click,
	}
end

local function FindBar(props: Props): Node
	local float = props.placement == "float"
	local tone = props.tally_tone
	local find_row = ui.row {
		w_full = true,
		gap = "$space.1",
		items = "center",
		props.lead,
		TextField {
			icon = "search",
			input_ref = props.input_ref,
			value = props.query,
			name = (props.name or locale.t("ds.find_bar.find")) :: any,
			placeholder = props.placeholder or function(): string
				return locale.s("ds.find_bar.find")
			end,
			size = "sm",
			grow = 1,
			max_w = props.max_field or FIELD,
			select_on_focus = true,
			autofocus = props.autofocus,
			trailing = ui.row {
				pr = "$space.1",
				FadeText {
					props.tally,
					style = "footnote",
					literal = true,
					max_w = TALLY,
					tabular = true,
					color = if tone
						then function(): string
							return if tone() == "danger" then "$danger" else "$text.tertiary"
						end
						else "$text.tertiary",
				},
			},
			on_key = function(e: any): boolean?
				if props.on_key and props.on_key(e) then
					return true
				end
				local k = string.lower(e.key)
				local plain = not (e.shift or e.cmd or e.ctrl or e.alt or e.meta)
				if k == "enter" then
					props.on_step(if e.shift then -1 else 1)
					return true
				elseif k == "arrowdown" and plain then
					props.on_step(1)
					return true
				elseif k == "arrowup" and plain then
					props.on_step(-1)
					return true
				elseif k == "escape" then
					props.on_close()
					return true
				end
				return nil
			end,
		},
		props.tools,
		-- (Whatever the field leaves goes here: it fills to its width first.)
		ui.div { grow = 0.001 },
		-- (A toolbar of its own: the field keeps its arrows.)
		toolbar.Toolbar {
			label = locale.t("ds.find_bar.matches"),
			gap = "$zeron.space.hair",
			box = { shrink = 0 },
			step_button("ds.find_bar.previous", "arrow-up", function()
				props.on_step(-1)
			end, props.none),
			step_button("ds.find_bar.next", "arrow-down", function()
				props.on_step(1)
			end, props.none),
			step_button("common.close", "close", props.on_close),
		},
	}
	local box: { [any]: any } = { id = props.id }
	if float then
		box.absolute = true
		box.p = "$space.1"
		glass.style(box, "menu")
	end
	for k, v in props.box or {} do
		box[k] = v
	end
	local bar: { [any]: any } = {
		look = if float then "plain" else "strip",
		roving = false,
		stack = true,
		label = props.label,
		box = box,
		find_row,
	}
	for _, row in props.below or {} do
		table.insert(bar, row)
	end
	return toolbar.Toolbar(bar :: any)
end

return { FindBar = FindBar, tally = tally, slot = slot }
