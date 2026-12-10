--!strict
-- Capabilities' pieces, one look for its three tabs: a list across the page
-- (yours first, what you can add after), each row opening its own page within
-- Capabilities (a back link, then one readable column), a state in plain
-- words, and where a capability is.

local ds = require("@ds")
local material = require("@ds/material")
local FadeText = require("@ds/fade_text")
local Menu = require("@ds/menu")

local M = {}

export type Tone = "success" | "warning" | "danger" | "neutral" | "info"

-- A state: a dot in its tone and its word (the word carries it, the dot only
-- echoes it).
function M.State(props: { word: () -> string, tone: () -> Tone, class: string? }): Node
	return ui.row {
		class = props.class,
		gap = "$zeron.space.tight",
		items = "center",
		shrink = 0,
		ui.div {
			w = "$space.2",
			h = "$space.2",
			shrink = 0,
			rounded = "$radius.full",
			aria_hidden = true,
			bg = function(): string
				return `$zeron.tone.{props.tone()}.ink`
			end,
		},
		ui.text {
			props.word,
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			color = "$text.secondary",
		},
	}
end

-- The list's search, one for the page: each tab clears it as it opens; it's
-- kept while an item's page is open, so going back finds the list as it was.
M.query = ui.state("capabilities_query", "")

function M.matches(...: string?): boolean
	local q = string.lower(M.query:get())
	if q == "" then
		return true
	end
	for i = 1, select("#", ...) do
		local s = select(i, ...)
		if s and string.find(string.lower(s), q, 1, true) then
			return true
		end
	end
	return false
end

-- Each tab's scroll position, kept while its rows' pages are open.
local offsets: { [string]: State<number> } = {}
function M.offset(tab: string): State<number>
	local s = offsets[tab]
	if not s then
		s = ui.state(`capabilities_offset_{tab}`, 0)
		offsets[tab] = s
	end
	return s
end

-- The row to give the keyboard back to as the list comes back (`tab|key`).
M.restore = ui.state("capabilities_restore", nil :: string?)

export type RowProps = {
	key: string,
	selected: () -> boolean,
	on_focus: () -> (),
	on_open: () -> (),
	lead: Node,
	name: () -> string,
	line: () -> string,
	where: (() -> string)?,
	state: Node?,
	trail: Node?,
	class: string?,
}

-- A row of a list: what identifies it leads (its mark, its name, one line),
-- then where it is, its state, and its quick actions. A list box's option:
-- the arrows move between rows, a click or Enter opens its page.
function M.Row(props: RowProps): Node
	return ui.column {
		-- (Back from its page, the row it opened has the keyboard again.)
		on_mount = function(el: any)
			if M.restore:peek() == props.key then
				M.restore:set(nil)
				el:focus()
			end
		end,
		class = props.class,
		role = "option",
		label = props.name,
		selected = props.selected,
		focusable = true,
		w_full = true,
		shrink = 0,
		cursor = "pointer",
		focus = { outline = "$zeron.focus.width", outline_color = "$zeron.focus.ring", outline_offset = -2 },
		on_click = props.on_open,
		on_focus = props.on_focus,
		ds.Surface {
			depth = "flat",
			interactive = true,
			selected = props.selected,
			rounded = 0,
			border = 0,
			w_full = true,
			direction = "row",
			items = "center",
			px = "$space.4",
			py = "$space.3",
			gap = "$space.4",
			props.lead,
			ui.column {
				basis = 0,
				grow = 5,
				min_w = 0,
				gap = "$zeron.space.hair",
				FadeText {
					props.name,
					w_full = true,
					min_w = 0,
					text_size = "$font.size.md",
					line_height = "$font.line.md",
					weight = "$font.weight.medium",
					color = "$text.primary",
				},
				FadeText {
					props.line,
					w_full = true,
					min_w = 0,
					text_size = "$font.size.sm",
					line_height = "$font.line.sm",
					color = "$text.tertiary",
				},
			},
			if props.where
				then FadeText {
					props.where,
					class = "capability-where",
					basis = 0,
					grow = 2,
					min_w = 0,
					text_size = "$font.size.sm",
					line_height = "$font.line.sm",
					color = "$text.secondary",
				}
				else nil,
			if props.state then ui.row { basis = 0, grow = 2, min_w = 0, items = "center", props.state } else nil,
			if props.trail then ui.row { shrink = 0, items = "center", justify = "end", props.trail } else nil,
		},
	}
end

export type MoreItem = {
	icon: string,
	label: () -> string,
	run: () -> (),
	shown: (() -> boolean)?,
	danger: boolean?,
}

-- A row's ⋯: its quick actions, in the app's menu.
function M.More(props: { name: () -> string, items: { MoreItem } }): Node
	local open = ui.use_state(false)
	local more = ds.IconButton {
		icon = "more-horizontal",
		label = ui.t("capabilities.more_for", {
			name = function(): string
				return props.name()
			end,
		}),
		size = "md",
		tone = "quiet",
		class = "capability-more",
		-- (Out of the list's arrow keys: from the keyboard, Enter opens the
		-- row's page, where every one of these actions is.)
		focusable = false,
		on_click = function()
			open:set(not open:peek())
		end,
	}
	local rows: { Node } = {}
	for _, it in props.items do
		local row = Menu.Row {
			icon = it.icon :: any,
			label = it.label,
			danger = it.danger,
			on_click = function()
				open:set(false)
				it.run()
			end,
		}
		table.insert(rows, if it.shown then ui.show(it.shown, row) else row)
	end
	return ui.div {
		ui.menu(Menu.panel {
			open = open,
			anchor = more,
			placement = { side = "bottom", align = "end", offset = 4 },
			w = 232,
			Menu.Group(rows :: any),
		}),
	}
end

-- A group of the list: its heading (and how many), then its rows in one card.
function M.Group(props: {
	title: Message | () -> string,
	count: (() -> number)?,
	shown: (() -> boolean)?,
	[number]: Node,
}): Node
	local rows: { Node } = {}
	for _, c in ipairs(props :: any) do
		table.insert(rows, c)
	end
	local body = ui.column {
		w_full = true,
		gap = "$space.2",
		role = "group",
		label = props.title,
		ui.row {
			px = "$space.1",
			gap = "$space.2",
			items = "center",
			ui.text {
				props.title,
				text_size = "$font.size.xs",
				line_height = "$font.line.xs",
				weight = "$font.weight.medium",
				color = "$text.tertiary",
			},
			if props.count
				then ui.text {
					function(): string
						return tostring((props.count :: () -> number)())
					end,
					tabular = true,
					text_size = "$font.size.xs",
					line_height = "$font.line.xs",
					color = "$text.tertiary",
				}
				else nil,
		},
		ui.column {
			w_full = true,
			rounded = "$radius.xl",
			bg = material.pick("$zeron.settings.tint", "$zeron.settings.card"),
			border = 1,
			border_color = "$zeron.settings.edge",
			overflow = "hidden",
			table.unpack(rows),
		},
	}
	return if props.shown then ui.show(props.shown, body) else body
end

-- Rows from a list, a rule between two.
function M.Each<T>(list: any, key: (item: T) -> string, row: (now: State<T>) -> Node): Node
	return ui.each(list, function(item: T, _i: number, now: State<T>): Node
		return ui.column {
			w_full = true,
			ui.show(function(): boolean
				local first = list:get()[1]
				return first ~= nil and key(first) ~= key(item)
			end, function(): Node
				return ds.Settings.Rule()
			end),
			row(now),
		}
	end, { key = key, w_full = true })
end

-- A tab's list across the page: its search (and the tab's own controls beside
-- it), then its groups, scrolled where it was left.
function M.List(props: { tab: string, label: Message, search: Message, tools: Node?, [number]: Node }): Node
	local groups: { Node } = {}
	for _, c in ipairs(props :: any) do
		table.insert(groups, c)
	end
	local offset = M.offset(props.tab)
	local saved = offset:peek()
	return ui.column {
		w_full = true,
		grow = 1,
		min_h = 0,
		gap = "$space.4",
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			ds.SearchField {
				value = M.query,
				placeholder = props.search :: any,
				name = props.search :: any,
				size = "sm",
				grow = 1,
			},
			props.tools,
		},
		ui.scroll {
			w_full = true,
			grow = 1,
			min_h = 0,
			offset = offset,
			-- (Put back once its rows are laid out: before, it would clamp.)
			on_mount = function(_: any)
				ui.after(0, function()
					if offset:peek() ~= saved then
						offset:set(saved)
					end
				end)
			end,
			fade = { 12, 12 },
			fade_overflow = true,
			ui.column {
				w_full = true,
				gap = "$space.6",
				pb = "$space.6",
				role = "listbox",
				label = props.label,
				focus_group = "vertical",
				table.unpack(groups),
			},
		},
	}
end

-- An item's page within Capabilities: the way back (as Settings' pages within
-- a page say it), then the item in one readable column. Escape goes back too.
function M.Page(props: { back: Message, on_back: () -> (), name: string?, [number]: Node }): Node
	local body: { Node } = {}
	for _, c in ipairs(props :: any) do
		table.insert(body, c)
	end
	local page = ui.ref()
	local taken = false
	ui.effect(function()
		local el = page:get()
		if el and not taken then
			taken = true
			el:focus()
		end
	end)
	return ui.scroll {
		w_full = true,
		grow = 1,
		min_h = 0,
		fade = { 12, 12 },
		fade_overflow = true,
		ui.column {
			id = props.name,
			-- The page takes the keyboard as it opens (from a row, the history
			-- or the title bar's arrows), so Escape reaches it.
			focusable = true,
			role = "group",
			label = props.back,
			ref = page,
			on_key = function(e: KeyEvent): boolean?
				if e.key == "Escape" then
					props.on_back()
					return true
				end
				return nil
			end,
			w_full = true,
			self = "center",
			max_w = ui.theme.get("zeron.settings.measure") :: number?,
			gap = "$space.6",
			pb = "$space.8",
			ui.row {
				class = "capability-back",
				self = "start",
				gap = "$space.1",
				items = "center",
				cursor = "pointer",
				role = "button",
				focusable = true,
				label = ui.t("capabilities.back", {
					page = function(): string
						return (props.back :: any):get()
					end,
				}),
				color = "$text.tertiary",
				hover = { color = "$text.primary" },
				focus = { outline = "$zeron.focus.width", outline_color = "$zeron.focus.ring", outline_offset = 2 },
				rounded = "$radius.sm",
				on_click = props.on_back,
				ds.Icon { name = "alt-arrow-left", size = 14 },
				ui.text { props.back, text_size = "$font.size.sm", line_height = "$font.line.sm" },
			},
			table.unpack(body),
		},
	}
end

-- An item's head: its mark, its name, one line, its state, then its actions.
function M.Head(props: { lead: Node, name: () -> string, line: () -> string, state: Node?, actions: Node? }): Node
	return ui.column {
		w_full = true,
		gap = "$space.4",
		px = ds.Settings.inset(),
		ui.row {
			w_full = true,
			gap = "$space.4",
			items = "start",
			props.lead,
			ui.column {
				grow = 1,
				min_w = 0,
				gap = "$space.1",
				ui.text {
					props.name,
					heading = 1,
					text_size = "$font.size.xl",
					line_height = "$font.line.xl",
					weight = "$font.weight.semibold",
					color = "$text.primary",
					wrap = true,
					selectable = true,
				},
				ui.text {
					props.line,
					text_size = "$font.size.md",
					line_height = "$font.line.md",
					color = "$text.secondary",
					wrap = true,
					selectable = true,
				},
			},
			props.state,
		},
		props.actions,
	}
end

-- A fact of an item: what it is, and its value (copyable).
function M.Fact(props: { label: Message | () -> string, value: () -> string, mono: boolean?, control: Node? }): Node
	return ui.row {
		w_full = true,
		px = "$space.4",
		py = "$space.3",
		gap = "$space.4",
		items = "start",
		ui.text {
			props.label,
			shrink = 0,
			basis = 0,
			grow = 1,
			min_w = 0,
			text_size = "$font.size.md",
			line_height = "$font.line.md",
			color = "$text.secondary",
		},
		ui.text {
			props.value,
			basis = 0,
			grow = 2,
			min_w = 0,
			text_size = if props.mono then "$font.size.sm" else "$font.size.md",
			line_height = "$font.line.md",
			font = if props.mono then "$font.mono" else nil,
			color = "$text.primary",
			wrap = true,
			selectable = true,
		},
		props.control,
	}
end

-- A section of an item: a title and a card of rows (Settings' look, without
-- its rules between children: the facts bring their own, so a fact that shows
-- only sometimes brings its rule along).
function M.Section(props: {
	title: Message | () -> string,
	description: (Message | () -> string)?,
	shown: (() -> boolean)?,
	[number]: Node,
}): Node
	local rows: { Node } = {}
	for _, c in ipairs(props :: any) do
		table.insert(rows, c)
	end
	local body = ds.Settings.Section {
		title = props.title :: any,
		description = props.description :: any,
		ui.column {
			w_full = true,
			rounded = "$radius.xl",
			bg = material.pick("$zeron.settings.tint", "$zeron.settings.card"),
			border = 1,
			border_color = "$zeron.settings.edge",
			overflow = "hidden",
			table.unpack(rows),
		},
	}
	return if props.shown then ui.show(props.shown, body) else body
end

-- An empty state (a tab with nothing to list, an item that's gone).
function M.Nothing(
	props: { icon: any, title: Message | () -> string, body: (Message | () -> string)?, action: any? }
): Node
	return ui.column {
		w_full = true,
		pt = "$space.8",
		ds.EmptyState {
			icon = props.icon,
			size = "sm",
			title = props.title :: any,
			body = props.body :: any,
			action = props.action,
		},
	}
end

-- A hint inside a group's card (nothing listed, still looking…).
function M.Hint(text: () -> string): Node
	return ui.column {
		w_full = true,
		px = "$space.4",
		py = "$space.3",
		ds.Hint { text },
	}
end

-- A word list ("A, B and C"), as the app's lists say it.
function M.listed(items: { string }): string
	if #items == 0 then
		return ""
	elseif #items == 1 then
		return items[1]
	end
	local rest = table.clone(items)
	local last = table.remove(rest) :: string
	return ui.t("plugins.words.list", { rest = table.concat(rest, ui.t("plugins.words.list_sep"):get()), last = last })
		:get()
end

return M
