-- Settings search: the field atop the list of pages (⌘F), finding pages and the settings on them, and opening one at its row.

local ds = require("@ds")
local route = require("@app/screens/shell/route")
local Text = require("@ds/text")
local control = require("@ds/control")

local M = {}

export type Words = string | Message
export type Row = { key: string, title: Words, section: Words?, terms: Words? }
export type Hit = {
	page: string,
	key: string?,
	title: string,
	where: string,
	score: number,
}

type Entry = { page: string, key: string?, title: Words, page_title: Words, section: Words?, terms: Words }

local TITLE, TERMS, SECTION, PAGE, EXACT = 100, 40, 30, 20, 100

M.revision = ui.state("settings_search_revision", 0)
local pages: { [string]: { Entry } } = {}
local page_order: { string } = {}

function M.index(page: string, title: Words, terms: Words, rows: { Row })
	local list: { Entry } = { { page = page, title = title, page_title = title, terms = terms } }
	for _, r in rows do
		table.insert(list, {
			page = page,
			key = r.key,
			title = r.title,
			page_title = title,
			section = r.section,
			terms = r.terms or "",
		})
	end
	if not pages[page] then
		table.insert(page_order, page)
	end
	pages[page] = list
	M.revision:set(M.revision:peek() + 1)
end

function M.unindex(page: string)
	if not pages[page] then
		return
	end
	pages[page] = nil
	local at = table.find(page_order, page)
	if at then
		table.remove(page_order, at)
	end
	M.revision:set(M.revision:peek() + 1)
end

M.query = ui.state("settings_search_query", "")
M.at = ui.state("settings_search_at", 1)
M.lit = ui.state("settings_search_lit", nil :: string?)

local function words(s: string): { string }
	local out = {}
	for w in string.gmatch(string.lower(s), "[%w$/&'\128-\255]+") do
		table.insert(out, w)
	end
	return out
end

local function match(word: string, field: string, weight: number): number
	local text = string.lower(field)
	local from = 1
	local best = 0
	while true do
		local at = string.find(text, word, from, true)
		if not at then
			break
		end
		local start = at == 1 or string.find(string.sub(text, at - 1, at - 1), "[%w]") == nil
		best = math.max(best, if start then weight * 3 / 2 else weight)
		from = at + 1
	end
	return best
end

local function said(w: Words): string
	return if type(w) == "string" then w else (w :: Message):get()
end

function M.find(query: string): { Hit }
	local q = words(query)
	if #q == 0 then
		return {}
	end
	local whole = string.lower((string.gsub(query, "^%s*(.-)%s*$", "%1")))
	local hits: { Hit } = {}
	local n = 0
	for _, page in page_order do
		for _, e in pages[page] or {} do
			n += 1
			local score = 0
			local all = true
			local title, page_title = said(e.title), said(e.page_title)
			local section = if e.section then said(e.section) else nil
			local terms = said(e.terms)
			for _, w in q do
				local s = math.max(
					match(w, title, TITLE),
					match(w, terms, TERMS),
					if section then match(w, section, SECTION) else 0,
					match(w, page_title, PAGE)
				)
				if s == 0 then
					all = false
					break
				end
				score += s
			end
			if all then
				if string.lower(title) == whole then
					score += EXACT
				end
				table.insert(hits, {
					page = e.page,
					key = e.key,
					title = title,
					where = if e.key == nil then "" elseif section then `{page_title} · {section}` else page_title,
					score = score * 10000 - n,
				})
			end
		end
	end
	table.sort(hits, function(a: Hit, b: Hit): boolean
		return a.score > b.score
	end)
	return hits
end

local function id_of(h: Hit): string
	return `{h.page}:{h.key or ""}`
end

M.hits = ui.computed(function(): { Hit }
	M.revision:get()
	return M.find(M.query:get())
end)

local lit_timer: (() -> ())? = nil
function M.open(hit: Hit)
	route.settings(hit.page)
	if lit_timer then
		lit_timer()
		lit_timer = nil
	end
	M.lit:set(hit.key)
	if hit.key then
		lit_timer = ui.after(1600, function()
			M.lit:set(nil)
		end)
	end
end

local VIEW_TOP = 38
local function scroll_state(): State<number>?
	local shell = require("@app/screens/shell/settings") :: any
	return shell.scroll
end

function M.anchor(key: string, row: Node, fit: boolean?): Node
	local here = ui.ref()
	ui.effect(function()
		local el = here:get()
		if not el or M.lit:get() ~= key then
			return
		end
		local scroll = scroll_state()
		if scroll and el.y then
			scroll:set(math.max(0, scroll:peek() + el.y - VIEW_TOP - 48))
		end
	end)
	return ui.div {
		ref = here,
		id = `setting-{key}`,
		w_full = not fit,
		relative = true,
		row,
		ui.div {
			absolute = true,
			left = 0,
			top = 0,
			right = 0,
			bottom = 0,
			pointer_events = "none",
			aria_hidden = true,
			bg = "$zeron.selected.flat.bg",
			opacity = function()
				return if M.lit:get() == key then 1 else 0
			end,
		},
	}
end

-- A settings row the search can find and light, by its key.
function M.row(key: string, props: any): Node
	return M.anchor(key, ds.Settings.Row(props))
end

-- Where a typed word falls in `word`: its first place, from 1, and its
-- length (none: no typed word is in it).
local function found_in(word: string): (number?, number)
	local lower = string.lower(word)
	for _, q in words(M.query:get()) do
		local at = string.find(lower, q, 1, true)
		if at then
			return at, #q
		end
	end
	return nil, 0
end

local function titled(title: string): Node
	local runs: { any } = {}
	local first = true
	for word in string.gmatch(title, "%S+") do
		if not first then
			table.insert(runs, " ")
		end
		first = false
		local function part(which: string): () -> string
			return function(): string
				local at, n = found_in(word)
				if not at then
					return if which == "before" then word else ""
				end
				if which == "before" then
					return string.sub(word, 1, at - 1)
				elseif which == "match" then
					return string.sub(word, at, at + n - 1)
				end
				return string.sub(word, at + n)
			end
		end
		table.insert(runs, ui.span { part("before") })
		table.insert(runs, ui.span { part("match"), bg = "$zeron.match.wash", color = "$zeron.match.ink", radius = ui.raw(2, "a match's tint hugs its letters, inside the line") })
		table.insert(runs, ui.span { part("after") })
	end
	local props: { [any]: any } = { text_size = "$font.size.md", line_height = "$font.line.md" }
	for i, r in runs do
		props[i] = r
	end
	return ui.rich(props)
end

local field_ref = ui.ref()

function M.Field(): Node
	local function count(): number
		return #M.hits:get()
	end
	local function move(by: number)
		local n = count()
		if n == 0 then
			return
		end
		M.at:set(((M.at:peek() - 1 + by) % n) + 1)
	end
	ui.effect(function()
		M.query:get()
		M.at:set(1)
	end)
	local field = ds.SearchField {
		value = M.query,
		placeholder = ui.t("settings.search.placeholder"),
		shortcut = "cmd+f",
		name = ui.t("settings.search.placeholder"),
		size = "sm",
		w_full = true,
		on_key = function(e: any): boolean?
			if e.key == "ArrowDown" then
				move(1)
				return true
			elseif e.key == "ArrowUp" then
				move(-1)
				return true
			elseif e.key == "Enter" then
				local hit = M.hits:peek()[M.at:peek()]
				if hit then
					M.open(hit)
				end
				return true
			end
			return nil
		end,
	}
	local Icon = require("@ds/icon")
	local function icon_of(page: string): any
		local shell = require("@app/screens/shell/settings") :: any
		local p = shell.page(page)
		return if p and p.icon then p.icon else "settings-minimalistic"
	end
	local places = ui.computed(function(): { [string]: number }
		local out: { [string]: number } = {}
		for i, h in M.hits:get() do
			out[id_of(h)] = i
		end
		return out
	end)
	local function row(hit: State<Hit>): Node
		local mine = id_of(hit:peek())
		local function place(): number?
			return places:get()[mine]
		end
		local function on(): boolean
			return place() == M.at:get()
		end
		return ui.row {
			role = "option",
			label = function()
				return hit:get().title
			end,
			selected = on,
			cursor = "pointer",
			w_full = true,
			px = "$space.2",
			py = "$space.1",
			gap = "$space.2",
			items = "center",
			rounded = "$radius.md",
			bg = function()
				return if on() then "$zeron.selected.flat.bg" else "transparent"
			end,
			color = function()
				return if on() then "$text.primary" else "$text.secondary"
			end,
			hover = require("@ds/control").INK_UP,
			on_click = function()
				M.at:set(place() or 1)
				M.open(hit:peek())
			end,
			ui.div { shrink = 0, y = control.NUDGE, Icon { name = icon_of(hit:peek().page), size = "md" } },
			ui.column {
				grow = 1,
				min_w = 0,
				titled(hit:peek().title),
				ui.show(function()
					return hit:get().where ~= ""
				end, Text {
					function()
						return hit:get().where
					end,
					style = "footnote",
					tone = "tertiary",
				}),
			},
		}
	end
	local results = ui.column {
		id = "settings-search-results",
		role = "listbox",
		label = ui.t("settings.search.results"),
		w_full = true,
		gap = "$zeron.list.gap",
		ui.each(M.hits, function(_h: Hit, _i: number, hit: State<Hit>): Node
			return row(hit)
		end, {
			key = id_of,
			w_full = true,
			gap = "$zeron.list.gap",
		}),
		ui.show(function()
			return count() == 0
		end, Text {
			ui.t("settings.search.empty"),
			style = "caption",
			tone = "tertiary",
			px = "$space.2",
			py = "$space.2",
		}),
	}
	return ui.column {
		id = "settings-search",
		w_full = true,
		gap = "$space.2",
		pb = "$space.2",
		ui.div { ref = field_ref, w_full = true, field },
		ui.show(function()
			return M.query:get() ~= ""
		end, results),
	}
end

function M.focus(): boolean
	if route.current:peek().name ~= "settings" then
		return false
	end
	local el = field_ref:peek()
	return el ~= nil and el:focus() == true
end

return M
