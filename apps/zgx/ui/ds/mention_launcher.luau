local Icon = require("@self/icon")
local FileIcon = require("@self/file_icons")
local Menu = require("@self/menu")
local Kbd = require("@self/kbd")
local Tile = require("@self/tile")
local locale = require("@self/locale")
local Text = require("@self/text")
local Tabs = require("@self/tabs")

local M = {}

local ROWS, PLACE = 8, 34
local EMPTY_LIST: { any } = {}
local EMPTY_MAP: { [string]: number } = {}

local function utf8_floor(s: string, k: number): number
	local len = #s
	if k <= 0 then
		return 0
	end
	if k >= len then
		return len
	end
	while k > 0 and bit32.band(string.byte(s, k + 1), 0xC0) == 0x80 do
		k -= 1
	end
	return k
end

local function utf8_ceil(s: string, k: number): number
	local len = #s
	if k <= 0 then
		return 0
	end
	if k >= len then
		return len
	end
	while k < len and bit32.band(string.byte(s, k + 1), 0xC0) == 0x80 do
		k += 1
	end
	return k
end
local function row_h(): number
	return (ui.theme.get("zeron.menu.row") :: number)
end

function M.width(): number
	local own = (ui.theme.get("zeron.menu.launcher.width") :: number)
	local least = (ui.theme.get("zeron.menu.launcher.min_width") :: number)
	local margin = (ui.theme.get("space.4") :: number)
	local window = (ui :: any).window
	local state = if type(window) == "table" or type(window) == "userdata" then window.size else nil
	local ok, v = pcall(function(): any
		return if state ~= nil then state:get() else nil
	end)
	local w = if ok and type(v) == "table" and type(v.width) == "number" then v.width else 0
	if w <= 1 then
		return own
	end
	return math.max(least, math.min(own, w - 2 * margin))
end

export type Section = { id: string, label: any }
export type Entry = { item: any, i: number }

local function arrange(items: { any }, all: boolean): { any }
	local out = {}
	local last: string? = nil
	for i, item in items do
		if all and item.section ~= last then
			last = item.section
			table.insert(out, { heading = item.section or "", first = #out == 0 })
		end
		table.insert(out, { item = item, i = i })
	end
	return out
end
local function shape(entries: { any }): { string }
	local lines = {}
	for _, entry in entries do
		table.insert(lines, if entry.heading then "heading" else "row")
	end
	return lines
end

-- Brings row `i` of `items` into the list's view (its `offset`), as the
-- keys light it (ds/menu `reveal`).
function M.reveal(offset: State<number>, items: { any }, all: boolean, i: number, standing: number?)
	if type(items) ~= "table" then
		return
	end
	local entries = arrange(items, all)
	for n, entry in entries do
		if entry.i == i then
			Menu.reveal(offset, shape(entries), n, ROWS, row_h(), standing)
			return
		end
	end
end

export type Props = {
	token: any,
	shown: any,
	active: State<number>,
	offset: State<number>?,
	scope: State<string>,
	sections: { Section },
	counts: () -> { [string]: number },
	loading: () -> boolean,
	-- Whether its search has yet to answer: no count is said until it has.
	searching: (() -> boolean)?,
	-- What an empty scope says.
	empty: (scope: string, query: string) -> string,
	-- Why its list couldn't be had, if it couldn't: said in place of `empty`.
	failed: (() -> string?)?,
	-- The most the panel may stand (nil: any): its list scrolls in the rest.
	room: (() -> number?)?,
	-- A ref on its list, for `M.reveal` to read how tall it stands.
	list_ref: any?,
	choose: (item: any) -> (),
}

local function spans(label: string, from: number, to: number, s: number?, e: number?): { Node }
	local out: { Node } = {}
	local b_from = utf8_floor(label, from - 1)
	local b_to = utf8_ceil(label, to)
	if b_from >= b_to then
		return out
	end
	local function add(a: number, b: number, bold: boolean)
		if a >= b then
			return
		end
		table.insert(out, ui.span {
			string.sub(label, a + 1, b),
			literal = true,
			weight = if bold then "$font.weight.semibold" :: any else nil,
		})
	end
	if not s or not e or e < from or s > to then
		add(b_from, b_to, false)
		return out
	end
	local ms = math.max(b_from, utf8_floor(label, s - 1))
	local me = math.min(b_to, utf8_ceil(label, e))
	if ms >= me then
		add(b_from, b_to, false)
		return out
	end
	add(b_from, ms, false)
	add(ms, me, true)
	add(me, b_to, false)
	return out
end

local function extension(label: string): number?
	local at = string.match(label, "^.+()%.[%w_%-]+$")
	if at and #label - at < 12 then
		return at
	end
	return nil
end

local function title(label: string, query: string, keep_ext: boolean): Node
	local text = if type(label) == "string" then label else ""
	local s, e = nil, nil
	if query ~= "" then
		s, e = string.find(string.lower(text), string.lower(query), 1, true)
	end
	local look = { text_size = "$font.size.md", color = "$text.primary" }
	local at = if keep_ext then extension(text) else nil
	local function rich(from: number, to: number, cut: boolean): Node
		local r: { [any]: any } = { text_size = look.text_size, color = look.color }
		if cut then
			r.shrink = 1
			r.min_w = 0
			r.truncate = true
		else
			r.shrink = 0
		end
		for _, n in spans(text, from, to, s, e) do
			table.insert(r, n)
		end
		return ui.rich(r)
	end
	if not at then
		return rich(1, #text, true)
	end
	return ui.row {
		shrink = 1,
		min_w = 0,
		items = "baseline",
		rich(1, at - 1, true),
		rich(at, #text, false),
	}
end

local function place(text: string): string
	local n = utf8.len(text) or #text
	if n <= PLACE then
		return text
	end
	local from = utf8.offset(text, n - PLACE + 2) or 1
	return "…" .. string.sub(text, from)
end

local function tile(item: any): Node
	local t = item.tile
	if t then
		return Tile { label = t.label, hue = t.hue, src = t.src, emoji = t.emoji, project = t.project, size = 18 }
	end
	local lead: Node
	if item.file or item.dir or item.file_icon then
		lead = FileIcon { name = item.file_icon or item.label, dir = item.dir, size = 14 }
	else
		lead = Icon { name = item.icon or "paperclip", size = "sm" }
	end
	return Menu.well(lead)
end

function M.Panel(props: Props): Node
	local function query(): string
		local t = props.token:get()
		return if t then t.query else ""
	end
	local function trigger(): string
		local t = props.token:get()
		return if t then t.trigger else "@"
	end
	local function count_text(n: number): string
		return locale.s(if n == 1 then "ds.mention_launcher.result" else "ds.mention_launcher.results", { n = n })
	end
	local function uncounted(): boolean
		return props.searching ~= nil and props.searching()
	end
	-- Each band (the top, the scopes, the list, the keys) is inset from the
	-- panel's edge as a menu's group is, its lines a row's: every band's text
	-- starts where the rows' tiles do and ends where their ↵ does, and each
	-- rule has the inset over it and under it.
	local function band(child: Node): Node
		return ui.column { w_full = true, shrink = 0, p = "$space.1", child }
	end
	local head = band(ui.row {
		h = "$zeron.menu.row",
		w_full = true,
		px = "$space.2",
		gap = "$space.2",
		items = "center",
		ui.row {
			w = "$zeron.menu.glyph.box",
			shrink = 0,
			justify = "center",
			Text { trigger, style = "body", tone = "tertiary" },
		},
		ui.row {
			grow = 1,
			min_w = 0,
			gap = "$space.2",
			items = "center",
			ui.row {
				grow = 1,
				min_w = 0,
				items = "center",
				ui.show(function(): boolean
					return query() ~= ""
				end, Text {
					query,
					literal = true,
					style = "body",
					min_w = 0,
					truncate = true,
				}, Text {
					locale.t("ds.mention_launcher.placeholder"),
					style = "body",
					tone = "tertiary",
					min_w = 0,
					truncate = true,
				}),
			},
			Text {
				function(): string
					local counts = props.counts() or EMPTY_MAP
					return if uncounted() then "" else count_text(counts[props.scope:get()] or 0)
				end,
				style = "footnote",
				tone = "tertiary",
				shrink = 0,
				tabular = true,
			},
		},
	})
	local scope_list: { Section } = { { id = "all", label = locale.t("ds.mention_launcher.all") } }
	for _, s in props.sections do
		table.insert(scope_list, s)
	end
	local scope_options: { Tabs.Option } = {}
	for _, s in scope_list do
		table.insert(scope_options, {
			value = s.id,
			label = s.label,
			-- (Two digits' room whatever it says, so the tabs stand still as
			-- the counts arrive; the second line is that room, unseen.)
			count = ui.column {
				shrink = 0,
				items = "center",
				Text {
					function(): string
						local counts = props.counts() or EMPTY_MAP
						return if uncounted() then "" else tostring(counts[s.id] or 0)
					end,
					style = "footnote",
					tone = "tertiary",
					tabular = true,
				},
				ui.div {
					h = 0,
					overflow = "hidden",
					aria_hidden = true,
					Text { "00", style = "footnote", tabular = true, literal = true },
				},
			},
		})
	end
	-- (Not focusable: the keys stay in the composer, Tab going through them.)
	local scopes = Tabs {
		look = "pill",
		size = "xs",
		rounded = Menu.row_radius(),
		px = "$space.2",
		glide = false,
		focusable = false,
		reselect = true,
		quiet_count = true,
		label = locale.t("ds.mention_launcher.scopes"),
		value = props.scope,
		options = scope_options,
		on_change = function()
			props.active:set(1)
		end,
		box = { w_full = true },
	}
	-- The rows, and in All a heading over each section's.
	local labels: { [string]: any } = {}
	for _, s in props.sections do
		labels[s.id] = s.label
	end
	local placed = ui.computed(function(): { any }
		return arrange(props.shown:get() or EMPTY_LIST, props.scope:get() == "all")
	end)
	local function row(item: any, i: number): Node
		local function lit(): boolean
			return props.active:get() == i
		end
		local line = ui.ref()
		local function key_room(): number
			local key = (ui.theme.get("zeron.menu.launcher.key") :: number)
			local gap = (ui.theme.get("zeron.space.tight") :: number)
			return key + gap
		end
		local function full(): number?
			local w = line.width
			return if w and w > 0 then w else nil
		end
		local meta: { [any]: any } = { shrink = 100, min_w = 0, gap = "$space.2", items = "baseline", justify = "end" }
		if type(item.detail) == "string" and item.detail ~= "" then
			table.insert(meta, Text {
				place(item.detail),
				style = "caption",
				tone = "tertiary",
				literal = true,
				shrink = 1,
				min_w = 0,
				truncate = true,
			})
		end
		if item.side then
			table.insert(meta, ui.row {
				w = "$zeron.menu.launcher.time",
				shrink = 0,
				justify = "end",
				Text { item.side, style = "caption", tone = "tertiary", literal = true, tabular = true },
			})
		end
		return ui.button {
			id = `mention-{i}`,
			role = "option",
			selected = lit,
			label = item.label,
			h = "$zeron.menu.row",
			w_full = true,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			rounded = Menu.row_radius(),
			bg = function(): string
				return if lit() then "$hover" else "transparent"
			end,
			hover = {},
			active = { bg = "$pressed" },
			focus = { outline = 0, border = 0 },
			cursor = "pointer",
			on_hover = function(inside: boolean)
				if inside then
					props.active:set(i)
				end
			end,
			on_click = function()
				props.choose(item)
			end,
			tile(item),
			ui.row {
				grow = 1,
				min_w = 0,
				relative = true,
				ui.row {
					ref = line,
					grow = 1,
					min_w = 0,
					ui.row {
						grow = 1,
						min_w = 0,
						overflow = "hidden",
						mr = function(): number
							return if lit() and full() then key_room() else 0
						end,
						fade_x = function(): { number }
							return { 0, if lit() and full() then ((ui.theme.get("space.4") :: number)) else 0 }
						end,
						ui.row {
							w = full,
							shrink = 0,
							grow = 1,
							min_w = 0,
							gap = "$space.2",
							items = "baseline",
							ui.row { grow = 1, min_w = 0, title(item.label or "", query(), item.section ~= "chats") },
							if (type(item.detail) == "string" and item.detail ~= "") or item.side then ui.row(meta) else nil,
						},
					},
				},
				ui.row {
					absolute = true,
					top = 0,
					bottom = 0,
					right = 0,
					items = "center",
					pointer_events = "none",
					ui.show(lit, Kbd { keys = "enter", tone = "quiet" }),
				},
			},
		}
	end
	local rows = ui.each(placed, function(entry: any): Node
		if entry.heading then
			return Menu.Heading { labels[entry.heading] or "", first = entry.first }
		end
		return row(entry.item, entry.i)
	end, {
		key = function(entry: any): string
			return if entry.heading then `h:{entry.heading}:{entry.first}` else `r:{entry.i}:{entry.item.section or ""}:{entry.item.value}`
		end,
		gap = "$zeron.list.gap",
	})
	local function list_cap(): number
		return Menu.list_height(shape(placed:get() or EMPTY_LIST), ROWS, row_h())
	end
	local function legend(keys: Node, what: string): Node
		return ui.row {
			gap = "$zeron.space.tight",
			items = "center",
			shrink = 0,
			keys,
			Text { what, style = "footnote", tone = "tertiary" },
		}
	end
	local foot = band(ui.row {
		h = "$zeron.menu.row",
		w_full = true,
		px = "$space.2",
		gap = "$space.4",
		items = "center",
		legend(ui.row { gap = "$zeron.space.hair", Kbd { keys = "up" }, Kbd { keys = "down" } }, locale.s("ds.mention_launcher.navigate")),
		legend(Kbd { keys = "enter" }, locale.s("ds.mention_launcher.insert")),
		legend(Kbd { keys = "tab" }, locale.s("ds.mention_launcher.switch_tab")),
	})
	-- What a scope with nothing in it (or nothing yet) says, a row's line.
	local function failed(): string?
		return if props.failed then props.failed() else nil
	end
	local content_ref, list_ref = ui.ref(), props.list_ref or ui.ref()
	return ui.column {
		ref = content_ref,
		id = "mention-launcher",
		focus_on_press = false,
		w_full = true,
		gap = 0,
		head,
		band(scopes),
		Menu.Rule(),
		Menu.List {
			id = "mention-list",
			before = {
				-- (In All, under the first section's heading, where its rows land.)
				ui.show(props.loading, ui.column {
					w_full = true,
					gap = "$zeron.list.gap",
					ui.show(function(): boolean
						return props.scope:get() == "all"
					end, Menu.Heading { props.sections[1] and props.sections[1].label or "", first = true }),
					Menu.Loading { label = locale.t("ds.mention_launcher.loading") },
				}),
				ui.show(function(): boolean
					return not props.loading() and failed() ~= nil
				end, Menu.Note {
					function(): string
						return failed() or ""
					end,
					id = "mention-failed",
					failed = true,
				}),
				ui.show(function(): boolean
					return not props.loading() and #(props.shown:get() or EMPTY_LIST) == 0 and failed() == nil
				end, Menu.Note {
					function(): string
						return props.empty(props.scope:get(), query())
					end,
					id = "mention-empty",
				}),
			},
			lines = rows,
			ref = list_ref,
			h = Menu.fitted(list_cap, content_ref, list_ref, props.room or function(): number?
				return nil
			end, row_h() * Menu.LEAST_ROWS),
			offset = props.offset,
			role = "listbox",
			label = locale.t("ds.mention_launcher.results_label"),
		},
		Menu.Rule(),
		foot,
	}
end

return M
