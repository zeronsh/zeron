local locale = require("@self/locale")
local Links = require("@ds/links")
local Icon = require("@self/icon")
local Tile = require("@self/tile")
local control = require("@self/control")
local sizes = require("@self/sizes")
local material = require("@self/material")
local SectionTitle = require("@self/section_title")
local Hint = require("@self/hint")
local FadeText = require("@self/fade_text")
local PrivateText = require("@self/private_text")
local look = require("@self/look")
local Tabs = require("@self/tabs")
local SearchField = require("@self/search_field")
local EmptyState = require("@self/empty_state")
local Button = require("@self/button")
local skeleton = require("@self/skeleton")
local Text = require("@self/text")
local motion = require("@self/motion")
local layout = require("@self/layout")
local Page = require("@self/page")
local sizes = require("@self/sizes")

local M = {}

local MIN_TEXT = 180
-- The chevron at the end of a row that leads somewhere.
local CHEVRON = control.ICON.sm
-- Where the search glyph's ink starts inside its box at a small field's
-- size (its drawing's side bearing, measured): what a Catalog's search
-- moves it by to stand its ink on the rows' edge.
local SEARCH_INK = 1.5

-- Where a row's words start: ds/layout's, which every page's words share.
M.TEXT_INSET = layout.TEXT_INSET
M.inset = layout.inset

-- (Each word a component here takes may be a message, `ui.t`: drawn as it
-- is, or read where only a string will do, so it follows the locale.)
-- A page: ds/page, for Settings' pages as for a plugin's.
export type PageProps = Page.Props
M.Page = Page.Page

export type SectionProps = {
	title: (string | Message)?,
	description: (string | Message)?,
	trail: Node?,
	[number]: Child,
}

function M.Section(props: SectionProps): Node
	local children: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(children, c)
	end
	local head: Node? = nil
	if props.title or props.description then
		head = ui.column {
			px = M.inset(),
			gap = "$space.1",
			if props.title then SectionTitle { props.title, trail = props.trail, heading = 2 } else nil,
			if props.description then Hint { props.description } else nil,
		}
	end
	return ui.column {
		w_full = true,
		gap = "$space.2",
		role = "group",
		label = props.title,
		head,
		table.unpack(children),
	}
end

-- The hairline between a group's rows, from the card's edge to its edge
-- (a row that comes and goes brings its own: `Later`).
function M.Rule(opacity: any): Node
	-- (The class: what a test counts a card's hairlines by.)
	return layout.Divider { ink = "$zeron.settings.rule", class = "settings-rule", opacity = opacity }
end

function M.Later(on: () -> boolean, row: Node): Node
	return ui.show(on, ui.column { w_full = true, M.Rule(), row })
end

-- A card of rows, a hairline between each, running from the card's edge to
-- its edge: the rule splits the card, it doesn't underline the text.
-- `faded(i)`: the hairline over child `i` isn't drawn, its room kept (a
-- ringed row keeps the lines beside it from crowding its ring).
export type GroupProps = { faded: ((i: number) -> boolean)?, shrink: number?, [number]: Child }

function M.Group(props: GroupProps): Node
	local items: { any } = {}
	local n = 0
	local faded = props.faded
	for _, c in ipairs(props :: any) do
		if n > 0 then
			local at = n + 1
			table.insert(items, M.Rule(if faded
				then function(): number
					return if faded(at) then 0 else 1
				end
				else nil))
		end
		table.insert(items, c)
		n += 1
	end
	return ui.column {
		w_full = true,
		-- Never squeezed by a column short of room: it clips, so a squeezed
		-- card cuts its last row (setup's Make it yours, 121 in 117.2).
		shrink = props.shrink or 0,
		rounded = "$radius.xl",
		bg = material.card(),
		border = control.HAIRLINE,
		border_color = "$zeron.settings.edge",
		overflow = "hidden",
		table.unpack(items),
	}
end

-- What a card holds that isn't a row (a radio group): its one inset all round.
function M.Block(props: { [number]: Child }): Node
	local p: { [any]: any } = { w_full = true, p = "$space.4" }
	for _, c in ipairs(props :: any) do
		table.insert(p, c)
	end
	return ui.column(p)
end

-- A row in a card, washed edge to edge under the pointer: no inset and no
-- corner of its own (the card's corner clips the first and last, so the
-- only curve is the card's), as the board's rows and every settings list's
-- are. The row's own controls take their clicks; the wash only says which
-- row they're on. `over`, the caller's, says while the pointer's on it (a
-- row showing its actions then). Never a padded card with a rounded wash
-- inside it.
M.CatalogRow = ui.component(function(props: { row: Node, over: State<boolean>? }): Node
	local over = props.over or ui.use_state(false)
	return ui.column {
		class = "catalog-row",
		w_full = true,
		bg = function(): string
			return if over:get() then "$hover" else "transparent"
		end,
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		props.row,
	}
end)
local CatalogRow = M.CatalogRow

export type EachOptions = { key: (item: any) -> any, wash: boolean? }

function M.Each(list: State<{ any }>, row: (item: any, i: number, now: State<any>) -> Node, opts: EachOptions): Node
	local key = opts.key
	local function first(item: any): boolean
		local head = list:get()[1]
		return head ~= nil and key(head) == key(item)
	end
	return ui.show(
		function(): boolean
			return #list:get() > 0
		end,
		ui.column {
			w_full = true,
			rounded = "$radius.xl",
			bg = material.card(),
			border = control.HAIRLINE,
			border_color = "$zeron.settings.edge",
			overflow = "hidden",
			ui.each(list, function(item: any, i: number, now: State<any>): Node
				return ui.column {
					w_full = true,
					ui.show(
						function(): boolean
							return not first(item)
						end,
						M.Rule()
					),
					if opts.wash then CatalogRow { row = row(item, i, now) } else row(item, i, now),
				}
			end, {
				key = key,
				w_full = true,
			}),
		}
	)
end

export type EachListOptions = {
	key: (item: any) -> any,
	height: (item: any) -> number,
	text: ((item: any) -> string)?,
}

function M.EachList(list: State<{ any }>, row: (item: any, i: State<number>, now: State<any>) -> Node, opts: EachListOptions): Node
	local text = opts.text
	local unique = ui.computed(function(): { any }
		local raw = list:get()
		if type(raw) ~= "table" then
			return {}
		end
		local n_raw = #raw
		if n_raw == 0 then
			return raw
		end
		if n_raw == 1 then
			local first = raw[1]
			if first ~= nil and opts.key(first) ~= nil then
				return raw
			end
		end
		local seen: { [any]: boolean } = {}
		local dirty = false
		for i = 1, n_raw do
			local item = raw[i]
			if item == nil then
				dirty = true
				break
			end
			local k = opts.key(item)
			if k == nil or seen[k] then
				dirty = true
				break
			end
			seen[k] = true
		end
		if not dirty then
			return raw
		end
		table.clear(seen)
		local out: { any } = {}
		for i = 1, n_raw do
			local item = raw[i]
			if item ~= nil then
				local k = opts.key(item)
				if k ~= nil and not seen[k] then
					seen[k] = true
					table.insert(out, item)
				end
			end
		end
		return out
	end)
	return ui.show(
		function(): boolean
			return #unique:get() > 0
		end,
		ui.column {
			w_full = true,
			rounded = "$radius.xl",
			bg = material.card(),
			border = control.HAIRLINE,
			border_color = "$zeron.settings.edge",
			overflow = "hidden",
			ui.list {
				data = unique,
				key = opts.key,
				heights = function(): { number }
					local out: { number } = {}
					for i, item in unique:get() do
						out[i] = opts.height(item) + (if i > 1 then 1 else 0)
					end
					return out
				end,
				row_text = if text
					then function(i: number): string
						local item = unique:peek()[i]
						return if item ~= nil then text(item) else ""
					end
					else nil,
				w_full = true,
				virtualize = "ancestor",
				row = function(item: any, i: State<number>, now: State<any>): Node
					if item == nil then
						return ui.div {}
					end
					return ui.column {
						w_full = true,
						ui.show(
							function(): boolean
								return i:get() > 1
							end,
							M.Rule()
						),
						row(item, i, now),
					}
				end,
			},
		}
	)
end

function M.truncated_row_h(lead: number?): number
	local scaled = look.text_theme() or {}
	local function token(name: string): number
		return scaled[name] or (ui.theme.get(name) :: number)
	end
	local words = token("font.line.md") + token("zeron.space.hair") + token("font.line.sm")
	return math.max(token("zeron.settings.row"), 2 * token("space.3") + math.max(words, lead or 0))
end

export type RowProps = {
	label: string | Message | () -> string,
	description: (string | Message | () -> string)?,
	icon: Icon.Name?,
	lead: Node?,
	badge: Node?,
	control: Node?,
	-- How wide a Select in `control` stands, by what it holds (`sizes.SELECT`):
	-- the row's to say, so a page sizes nothing.
	control_width: sizes.SelectWidth?,
	-- The control under the text, full width.
	stacked: boolean?,
	on_click: (() -> ())?,
	href: (string | () -> string)?,
	value: (string | Message | () -> string)?,
	disabled: Props_disabled,
	danger: boolean?,
	truncate: boolean?,
	private_label: boolean?,
	private_description: boolean?,
	-- Who made it, leading the line under the name, before the description
	-- and in its ink (a plugin's, a template's). Empty, the description has
	-- the line alone: what's wrong with it is never cut for a name.
	byline: (string | Message | () -> string)?,
	detail: (string | Message | () -> string?)?,
	detail_action: Node?,
}

-- A long list's way to its next rows, under it: while `when` says there are
-- more, one quiet button in the list's middle. `[1]`, what it says.
function M.ShowMore(props: { [number]: any, id: string?, when: () -> boolean, on_click: () -> () }): Node
	return ui.show(
		props.when,
		ui.row {
			w_full = true,
			justify = "center",
			Button { id = props.id, tone = "ghost", size = "sm", on_click = props.on_click, props[1] },
		}
	)
end

function M.Row(props: RowProps): Node
	-- One line under the name, whichever of the two it has.
	local line: any = props.description or props.byline
	if props.byline and props.description then
		local byline, description = props.byline, props.description
		line = function(): string
			local who, what = control.text(byline) or "", control.text(description) or ""
			return if who == "" then what else `{who} · {what}`
		end
	end
	local text = ui.column {
		grow = 1,
		min_w = 0,
		gap = "$zeron.space.hair",
		ui.row {
			gap = "$space.2",
			items = "center",
			min_w = 0,
			if props.private_label
				then PrivateText {
					props.label,
					truncate = props.truncate,
					grow = if props.truncate then 1 else nil,
					style = "body_strong",
					color = if props.danger then "$zeron.tone.danger.ink" else "$text.primary",
				}
				elseif props.truncate
				then FadeText {
					props.label,
					style = "body_strong",
					-- (With a badge, only as wide as the name, so the badge sits
					-- right after it; it still shrinks to fade.)
					grow = if props.badge then nil else 1,
					shrink = 1,
					min_w = 0,
					color = if props.danger then "$zeron.tone.danger.ink" else "$text.primary",
				}
				else Text {
					props.label,
					literal = true,
					style = "body_strong",
					color = if props.danger then "$zeron.tone.danger.ink" else "$text.primary",
					wrap = true,
				},
			props.badge,
		},
		if line and props.private_description
			then PrivateText {
				line,
				truncate = props.truncate,
				style = "caption",
				tone = "tertiary",
			}
			elseif line and props.truncate
			then FadeText { line, style = "caption", min_w = 0, color = "$text.tertiary" }
			elseif line
			then Text { line, style = "caption", tone = "tertiary", wrap = true }
			else nil,
		if props.detail
			then ui.show(function(): boolean
				local d = control.text(props.detail)
				return d ~= nil and d ~= ""
			end, ui.row {
				w_full = true,
				gap = "$space.3",
				items = "start",
				Text {
					function(): string
						return control.text(props.detail) or ""
					end,
					literal = true,
					style = "caption",
					tone = "tertiary",
					grow = 1,
					min_w = 0,
					wrap = true,
				},
				props.detail_action,
			})
			else nil,
	}
	local lead: Node? = props.lead
	if not lead and props.icon then
		lead = ui.row {
			w = sizes.ROW_LEAD,
			h = sizes.ROW_LEAD,
			shrink = 0,
			items = "center",
			justify = "center",
			rounded = "$radius.lg",
			bg = "$zeron.secondary.bg",
			color = "$text.secondary",
			Icon { name = props.icon, size = "md" },
		}
	end
	local trail: Node? = props.control
	if props.on_click then
		trail = ui.row {
			gap = "$space.1",
			items = "center",
			shrink = 0,
			color = "$text.tertiary",
			if props.value then Text { props.value, style = "body", tone = "secondary" } else nil,
			-- The chevron's stroke ends at 15/24 of its box (the icon's own
			-- drawing), so the box is moved out by the rest: its ink, not its
			-- box, sits on the edge the row's other controls end on.
			ui.div { y = control.NUDGE, x = CHEVRON * (1 - 15 / 24), Icon { name = "alt-arrow-right", size = CHEVRON } },
		}
	end
	local function disabled(): boolean
		return control.value(props.disabled) == true
	end
	local row: { [any]: any } = {
		w_full = true,
		-- (At least a line's row; two lines grow past it.)
		min_h = "$zeron.settings.row",
		px = "$space.4",
		py = "$space.3",
		gap = if props.stacked then "$space.3" else "$space.4",
		disabled = props.disabled,
		opacity = if props.disabled
			then function(): any
				return if disabled() then "$zeron.disabled" else nil
			end
			else nil,
	}
	if props.on_click then
		row.role = "button"
		row.label = props.label
		row.focusable = function(): boolean
			return not disabled()
		end
		row.cursor = "pointer"
		row.on_click = props.on_click
		local href = props.href
		if href then
			row.context_menu = Links.outside_menu(function(): string?
				return if type(href) == "function" then href() else href
			end, props.on_click)
		end
		row.hover = { bg = "$hover" }
		row.active = { bg = "$pressed" }
		-- Inside the card's clip, the ring sits over the row's edge.
		row.focus = control.ring_inset
	end
	if props.stacked then
		row.direction = "column"
		row.items = "stretch"
		table.insert(row, ui.row { gap = "$space.3", items = "center", lead or text, if lead then text else nil })
		if trail then
			table.insert(row, trail)
		end
	else
		row.direction = "row"
		row.items = "center"
		local keeps_trail = props.truncate or props.on_click ~= nil
		row.flex_wrap = not keeps_trail
		table.insert(row, ui.row {
			grow = 1,
			basis = 0,
			min_w = if keeps_trail then 0 else MIN_TEXT,
			gap = "$space.3",
			items = "center",
			lead,
			text,
		})
		if trail then
			-- (A theme number, read as it is built: max_w takes points.)
			table.insert(row, ui.row {
				shrink = 0,
				max_w = ui.theme.get("zeron.settings.control") :: number?,
				items = "center",
				justify = "end",
				-- (What stands here is one column of one height and one fill:
				-- ds/select reads this.)
				provide = { select_width = props.control_width, in_settings_row = true },
				trail,
			})
		end
	end
	return ui.row(row)
end

export type NavItem = { value: any?, label: (string | Message)?, icon: Icon.Name?, tile: { label: string, hue: string?, svg: string? }?, heading: (string | Message)?, class: string? }
export type NavProps = {
	value: State<any>,
	items: { NavItem } | State<{ NavItem }> | () -> { NavItem },
	on_choose: ((value: any) -> ())?,
	w: number?,
	width: State<number>?,
	min_w: number?,
	max_w: number?,
	top: number?,
	card: boolean?,
	lead: { NavItem }?,
	head: Node?,
	hide_rows: (() -> boolean)?,
	foot: Node?,
	account: Node?,
}

function M.Nav(props: NavProps): Node
	-- (`lead` rows are buttons, over the list of pages.)
	local function lead_row(item: NavItem): Node
		local function on(): boolean
			return props.value:get() == item.value
		end
		return ui.row {
			class = item.class,
			role = "button",
			label = item.label,
			focusable = true,
			cursor = "pointer",
			w_full = true,
			h = "$zeron.menu.row",
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			rounded = "$radius.md",
			bg = function()
				return if on() then "$zeron.selected.flat.bg" else "transparent"
			end,
			color = function()
				return if on() then "$text.primary" else "$text.secondary"
			end,
			hover = control.wash(),
			focus = control.ring_inset,
			on_click = function()
				if props.on_choose then
					props.on_choose(item.value)
				else
					props.value:set(item.value)
				end
			end,
			if item.icon then ui.div { shrink = 0, y = control.NUDGE, Icon { name = item.icon, size = "md" } } else nil,
			Text { item.label or "", style = "body", tone = "inherit" },
		}
	end
	local leads: { Node } = {}
	for _, item in props.lead or {} do
		table.insert(leads, lead_row(item))
	end
	-- A page as a tab of the list's; a heading between runs.
	local function option(item: NavItem): Tabs.Option
		local tile = item.tile
		return {
			value = item.value,
			label = item.label or "",
			heading = item.heading,
			class = item.class,
			icon = item.icon,
			lead = if tile
				then function(): Node
					return Tile {
						label = tile.label,
						-- (Its own icon, a glyph on the quiet wash; else its initial on its hue.)
						hue = if tile.svg then nil else tile.hue,
						size = 16,
						inside = if tile.svg
							then ui.svg { code = tile.svg, w = control.ICON.micro, h = control.ICON.micro, shrink = 0, tint = "$text.primary", aria_hidden = true }
							else nil,
					}
				end
				else nil,
		}
	end
	local items = props.items
	local function options(): any
		if type(items) == "table" and getmetatable(items :: any) == nil then
			local out: { Tabs.Option } = {}
			for _, item in items :: { NavItem } do
				table.insert(out, option(item))
			end
			return out
		end
		-- (Each row stays its page's, keyed by its value, or its heading.)
		return function(): { Tabs.Option }
			local now = if type(items) == "function" then (items :: () -> { NavItem })() else (items :: any):get()
			local out: { Tabs.Option } = {}
			for _, given in now :: { NavItem } do
				local item = given
				-- (A message's words, read here: a message held in a list's
				-- state, or in its key, is no string.)
				if type(item) == "table" and (control.is_message(item.label) or control.is_message(item.heading)) then
					local copy = table.clone(item)
					if control.is_message(copy.label) then
						copy.label = control.text(copy.label)
					end
					if control.is_message(copy.heading) then
						copy.heading = control.text(copy.heading)
					end
					item = copy
				end
				table.insert(out, option(item))
			end
			return out
		end
	end
	-- The pages: one Tab stop (the open page), ↑ and ↓ between them, Enter
	-- opening the one the keys are on.
	local function pages(): Node
		return Tabs {
			look = "list",
			hover_ink = "$text.secondary",
			label = locale.t("ds.settings.nav.pages"),
			value = props.value,
			on_choose = props.on_choose,
			reselect = true,
			follow_focus = false,
			options = options(),
		}
	end
	local function scrolled(): Node
		return ui.scroll {
			w_full = true,
			grow = 1,
			min_h = 0,
			fade = { control.SCROLL_FADE, control.SCROLL_FADE },
			fade_overflow = true,
			pages(),
		}
	end
	local width = props.width
	local lo, hi = props.min_w or 0, props.max_w or math.huge
	local edge_over = ui.state("settings_nav_edge_over", false)
	local dragging = ui.state("settings_nav_dragging", false)
	local resizing, from_x, from_w = false, 0, 0
	return ui.column {
		w = if width
			then function(): number
				local w = math.clamp(width:get(), lo, hi)
				return if props.card then ui.raw(math.max(w - 2, 0), "inside the settings card's 1-point edge") else w
			end
			else props.w or 200,
		h_full = true,
		min_h = 0,
		shrink = 0,
		relative = true,
		px = "$space.2",
		pb = "$space.2",
		pt = if props.top then ui.raw(props.top + (ui.theme.get("space.2") :: number), "the title bar's strip over the rows, then the list's own inset") else "$space.2",
		gap = "$zeron.list.gap",
		ui.div {
			absolute = true,
			right = 0,
			top = 0,
			bottom = 0,
			w = control.HAIRLINE,
			pointer_events = "none",
			bg = function(): string
				if edge_over:get() or dragging:get() then
					return "$border.strong"
				end
				return if props.card then "transparent" else "$border.subtle"
			end,
		},
		if #leads > 0 then ui.column { w_full = true, gap = "$zeron.list.gap", table.unpack(leads) } else nil,
		props.head,
		if props.hide_rows
			then ui.show(function(): boolean
				return not (props.hide_rows :: () -> boolean)()
			end, scrolled(), ui.div { grow = 1, min_h = 0 })
			else scrolled(),
		props.foot,
		if props.account then ui.div { w_full = true, shrink = 0, pt = "$space.1", props.account } else nil,
		if width
			then ui.div {
				absolute = true,
				right = 0,
				top = 0,
				bottom = 0,
				w = 6,
				cursor = "col_resize",
				label = locale.t("ds.settings.nav.resize"),
				on_hover = function(inside: boolean)
					edge_over:set(inside)
				end,
				on_press = function(e)
					from_x, from_w = e.x, math.clamp(width:peek(), lo, hi)
					resizing = true
					dragging:set(true)
				end,
				on_pointer_move = function(e)
					if resizing then
						width:set(math.clamp(from_w + e.x - from_x, lo, hi))
					end
				end,
				on_release = function()
					resizing = false
					dragging:set(false)
				end,
			}
			else nil,
	}
end


export type CatalogProps = {
	title: string | Message,
	description: (string | Message)?,
	-- On the title's line, as a Page's (which device's).
	actions: Node?,
	search: { value: State<string>, placeholder: string | Message },
	tabs: { value: State<string>, label: string | Message, options: { any } },
	new: { label: string | Message, on_click: () -> () }?,
	import: { label: string | Message, on_click: () -> () }?,
	notice: (() -> Node)?,
	notice_when: (() -> boolean)?,
	status: () -> string,
	states: { [string]: () -> Node }?,
	found: State<{ any }>,
	row: (item: any, i: number, now: State<any>) -> Node,
	key: (item: any) -> any,
	none: (tab: string) -> Node,
	hint: { id: string?, text: string | Message }?,
	overlays: { Node }?,
}

local function trail(props: CatalogProps): Node?
	local new = if props.new
		then Button {
			tone = "secondary",
			size = "sm",
			on_click = props.new.on_click,
			props.new.label,
		}
		else nil
	local import = props.import
	if not import then
		return new
	end
	return ui.row {
		gap = "$space.2",
		items = "center",
		Button { tone = "ghost", size = "sm", on_click = import.on_click, import.label },
		new,
	}
end

function M.Catalog(props: CatalogProps): Node
	local query, tab = props.search.value, props.tabs.value
	local function said(node: Node): Node
		return ui.column { w_full = true, py = "$space.6", px = "$space.4", node }
	end
	local function nomatch(): Node
		return said(EmptyState {
			icon = "search",
			title = locale.t("ds.settings.catalog.nothing_matches", { query = query }),
			body = locale.t("ds.settings.catalog.try_another"),
			size = "sm",
			action = {
				label = locale.t("ds.settings.catalog.clear_search"),
				on_click = function()
					query:set("")
				end,
			},
		})
	end
	local function rows(): Node
		local key = props.key
		local function first(item: any): boolean
			local head = props.found:get()[1]
			return head ~= nil and key(head) == key(item)
		end
		return ui.each(props.found, function(item: any, i: number, now: State<any>): Node
			return ui.column {
				w_full = true,
				ui.show(function(): boolean
					return not first(item)
				end, M.Rule()),
				CatalogRow { row = props.row(item, i, now) },
			}
		end, { key = key, w_full = true })
	end
	local function inside(key: string): Node
		if key == "loading" then
			return ui.column {
				w_full = true,
				skeleton.Row { trail = 40 },
				M.Rule(),
				skeleton.Row { title = 96, line = 280, trail = 40 },
				M.Rule(),
				skeleton.Row { title = 120, line = 200, trail = 40 },
			}
		end
		local which = string.match(key, "^list:(%a+)") or "installed"
		if string.match(key, ":nomatch$") then
			return nomatch()
		elseif string.match(key, ":none$") then
			return said(props.none(which))
		end
		return rows()
	end
	local search = ui.div {
		w_full = true,
		shrink = 0,
		p = "$space.1",
		theme = { radius = { md = control.nest("$radius.xl", 1, "$space.1") } },
		SearchField {
			value = query,
			placeholder = props.search.placeholder,
			name = props.search.placeholder,
			size = "sm",
			quiet = true,
			w_full = true,
			pl = M.TEXT_INSET - 1 - ((ui.theme.get("space.1") :: number)) - SEARCH_INK,
		},
	}
	local function card(): Node
		return ui.column {
			id = "catalog-card",
			w_full = true,
			rounded = "$radius.xl",
			bg = material.card(),
			border = control.HAIRLINE,
			border_color = "$zeron.settings.edge",
			overflow = "hidden",
			search,
			M.Rule(),
			ui.presence(function(): string
				local s = props.status()
				if #props.found:get() > 0 then
					return `list:{tab:get()}`
				elseif s ~= "ready" then
					return "loading"
				end
				return if query:get() ~= "" then `list:{tab:get()}:nomatch` else `list:{tab:get()}:none`
			end, inside, motion.swap({ w_full = true })),
		}
	end
	local function body(key: string): Node
		local own = props.states and props.states[key]
		if own then
			return own()
		end
		return card()
	end
	local column: { any } = {
		w_full = true,
		gap = "$space.4",
		ui.row {
			w_full = true,
			items = "end",
			gap = "$space.2",
			Tabs {
				value = tab,
				label = props.tabs.label,
				rule = true,
				inset = M.inset(ui.theme.get("space.1") :: number?),
				options = props.tabs.options,
				trail = trail(props),
			},
		},
		if props.notice and props.notice_when
			then ui.show(props.notice_when, ui.column { w_full = true, (props.notice :: () -> Node)() })
			elseif props.notice then props.notice()
			else nil,
		ui.presence(function(): string
			local s = props.status()
			return if props.states and props.states[s] then s else "card"
		end, body, motion.swap({ w_full = true })),
	}
	if props.hint then
		table.insert(column, Text {
			style = "caption",
			tone = "tertiary",
			id = props.hint.id,
			props.hint.text,
			px = M.inset(),
			w_full = true,
			wrap = true,
		})
	end
	local page: { any } = {
		title = props.title,
		description = props.description,
		actions = props.actions,
		ui.column(column),
	}
	for _, overlay in props.overlays or {} do
		table.insert(page, overlay)
	end
	return M.Page(page :: any)
end

return M
