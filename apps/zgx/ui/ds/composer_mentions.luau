-- Mentions in the draft: `@` a file or folder, `/` a command, `$` a skill
-- (Zeron's triggers, crates/ui/src/composer.rs: `@` and `/` after a space
-- or at a start, `$` not before a digit, none inside code). As one is
-- typed, a tray opens from the composer's top with what matches (the deck's
-- kind, on the composer's own glass, the pill staying where it is), its
-- first row lit; ↑ and ↓ move (the list scrolling to keep it in view), Enter or Tab
-- take the row (with no row, Enter sends the draft), Escape puts it away for
-- that token.
-- It shows while the caret is in a token, the field has the keys, the
-- window is at the front and the composer is in view, unless that token's
-- list was put away; the caret leaving the token, or a trigger typed, ends
-- that. Hidden is never put away: the window going to the back, Settings
-- over the page, the field losing the keys. A row chosen lands in the draft
-- as its token and a space: a file by its name alone (as Zeron's chips name
-- it), the shortest end of its path that tells it from another of that
-- name; the path it stands for is kept beside the draft (`refs`).
--
-- A token in the draft is styled in type alone (zgx's text has no inline
-- chips, and a wash made a selection of every mention): its trigger greyed
-- as a markdown marker is, a file's name in the text's ink a weight up, a
-- command's or a skill's in the accent. Quiet at rest, plainly a
-- reference, calm in a long sentence.
--
--   local m = mentions.use { field = field, value = draft, sources = { ["@"] = files, ["/"] = commands, ["$"] = skills } }
--   m.tray()                         -- in the composer's frame
--   on_key = function(e) if m.keys(e) then return true end … end
--   on_caret = m.on_caret, highlight = mentions.highlight

local Icon = require("@self/icon")
local FileIcon = require("@self/file_icons")
local FadeText = require("@self/fade_text")
local Menu = require("@self/menu")
local Skeleton = require("@self/skeleton")
local Launcher = require("@self/mention_launcher")
local control = require("@self/control")
local motion = require("@self/motion")
local InlineError = require("@self/inline_error")

local M = {}

local tokens = require("@self/mention_tokens")
local ComposerAtoms = require("@self/composer_atoms")
local Draft = require("@self/draft_text")
local locale = require("@self/locale")
local Text = require("@self/text")

-- How wide an item's name may run before its detail.
local LABEL_MAX = 180

export type Trigger = tokens.Trigger
export type Item = tokens.Item
export type Sources = tokens.Sources
export type Token = tokens.Token

M.token = tokens.token
M.pick = tokens.pick
M.filter = tokens.filter
M.short = tokens.short
M.highlight = tokens.highlight

-- How many rows show before the list scrolls, and the panel's width.
local ROWS, WIDTH = 7, 320
-- A row's height: the menus', as the `@` list's.
local function row_h(): number
	return ui.theme.get("zeron.menu.row") :: number
end
-- Kept from the window's top where nothing says how much room it has, and
-- the most it stands (Zeron's completion menus).
local MARGIN, MAX_H = 8, 320
-- What a tray holds round its list before it's been measured.
local TRAY_AROUND = 72
-- How it opens and folds: the deck's trays' fold.
local FOLD: TweenOptions = { duration = motion.STEPS.slow, ease = motion.CURVES.enter }

export type Use = {
	field: any,
	value: State<string>,
	atoms: State<{ ComposerAtoms.AtomEntry }>?,
	sources: any,
	titles: { [string]: string }?,
	empty: { [string]: string }?,
	-- Why a trigger's list couldn't be had, if it couldn't (a search that
	-- failed, an agent's commands not listed): said over what did come, in
	-- place of "No … available". Read as the list shows (followed).
	failed: ((trigger: Trigger) -> string?)?,
	-- Called with the item taken (after it lands in the draft).
	-- (And the token it is in the draft: a file's is its shortest name.)
	on_choose: ((item: Item, trigger: Trigger, token: string) -> ())?,
	enabled: ((trigger: Trigger) -> boolean)?,
	in_view: (() -> boolean)?,
	key: (() -> any)?,
	sections: { [string]: { Launcher.Section } }?,
	-- The composer's frame (a ref), and how much room its page has for the
	-- tray: without one, what's over the frame in the window.
	over: any?,
	room: (() -> number?)?,
}

local ALL_EACH = 6
local EMPTY_ITEMS: { Item } = {}
local EMPTY_MAP: { [any]: any } = {}

function M.use(opts: Use)
	local function sources(): any
		local given: any = opts.sources
		if type(given) == "userdata" then
			return given:get() or EMPTY_MAP
		end
		return given or EMPTY_MAP
	end
	local caret = ui.use_state(0)
	local focused = ui.use_state(false)
	local dismissed = ui.use_state({} :: { [any]: number })
	local was_text: string? = nil
	local function key_now(): any
		return if opts.key then opts.key() else ""
	end
	local function away_from(): number
		return (dismissed:get() or EMPTY_MAP)[key_now()] or -1
	end
	local function dismiss(key: any, from: number?)
		local all = dismissed:peek() or EMPTY_MAP
		if from ~= nil then
			was_text = opts.value:peek()
		end
		if all[key] ~= from then
			local next = table.clone(all)
			next[key] = from
			dismissed:set(next)
		end
	end
	local active = ui.use_state(1)
	local token = ui.computed(function(): Token?
		local t = Draft.token(opts.value, caret:get())
		if t and opts.enabled and not opts.enabled(t.trigger) then
			return nil
		end
		if t and opts.atoms and ComposerAtoms.touches_atom(opts.value:peek(), ComposerAtoms.live(opts.atoms), t.from, t.to) then
			return nil
		end
		return t
	end)
	local scope = ui.use_state("all")
	local function sections_of(t: Token?): { Launcher.Section }?
		return if t and opts.sections then opts.sections[t.trigger] else nil
	end
	local matched = ui.computed(function(): { [string]: { Item } }?
		local t = token:get()
		local secs = sections_of(t)
		if not t or not secs then
			return nil
		end
		local by: { [string]: { Item } } = {}
		for _, item in M.filter(sources()[t.trigger] or {}, t.query) do
			local id = (item :: any).section or ""
			by[id] = by[id] or {}
			table.insert(by[id], item)
		end
		return by
	end)
	local shown = ui.computed(function(): { Item }
		local t = token:get()
		if not t then
			return {}
		end
		local by = matched:get()
		local secs = sections_of(t)
		if by and secs then
			local out: { Item } = {}
			local only = scope:get()
			for _, sec in secs do
				if only == "all" or only == sec.id then
					for n, item in by[sec.id] or {} do
						if only == "all" and n > ALL_EACH then
							break
						end
						table.insert(out, item)
					end
				end
			end
			return out
		end
		local items = sources()[t.trigger]
		if not items then
			return {}
		end
		return M.filter(items, t.query)
	end)
	local function counts(): { [string]: number }
		local out: { [string]: number } = { all = 0 }
		for id, list in matched:get() or {} do
			out[id] = #list
			out.all += #list
		end
		return out
	end
	local scope_for = ""
	ui.effect(function()
		local t = token:get()
		local at = if t then `{t.trigger}{t.from}` else ""
		if at ~= scope_for then
			scope_for = at
			if scope:peek() ~= "all" then
				scope:set("all")
			end
		end
	end)
	local function loading(): boolean
		local t = token:get()
		return t ~= nil and sources()[t.trigger] == nil
	end
	local function live(): boolean
		if not focused:get() or ui.window.active:get() == false then
			return false
		end
		return not opts.in_view or opts.in_view()
	end
	-- The list shows while the caret is in a token whose list wasn't put
	-- away, wherever it could show. Nothing else decides it.
	local function open(): boolean
		local t = token:get()
		return t ~= nil and away_from() ~= t.from and live()
	end
	local offset = ui.use_state(0)
	-- The plain list's panel and scroll, and the launcher's list.
	local list_content, list_ref, launcher_list = ui.ref(), ui.ref(), ui.ref()
	-- The lit row brought into view, as the keys move it: past the rows
	-- that show, the list scrolls with it.
	local function reveal(i: number)
		local t = token:peek()
		local list = shown:peek() or EMPTY_ITEMS
		if sections_of(t) then
			Launcher.reveal(offset, list, scope:peek() == "all", i, launcher_list.height)
			return
		end
		local lines = {}
		for _ = 1, #list do
			table.insert(lines, "row")
		end
		Menu.reveal(offset, lines, i, ROWS, row_h(), list_ref.height)
	end
	ui.effect(function()
		token:get()
		active:set(1)
		offset:set(0)
	end)
	local was_key = key_now()
	ui.effect(function()
		local t = token:get()
		Draft.track(opts.value)
		local key = key_now()
		local moved = key ~= was_key
		was_key = key
		local gone = (dismissed:peek() or EMPTY_MAP)[key]
		if gone == nil then
			was_text = nil
			return
		end
		local text = opts.value:get()
		local typed = t ~= nil
			and was_text ~= nil
			and #text == #was_text + 1
			and string.sub(text, 1, t.from) .. string.sub(text, t.from + 2) == was_text
		was_text = text
		if moved then
			return
		end
		if t == nil or t.from ~= gone or typed then
			dismiss(key, nil)
		end
	end)
	local refs = ui.use_state({} :: { [string]: string })
	ui.effect(function()
		Draft.track(opts.value)
		local kept = refs:peek()
		local stale: { string } = {}
		for tok in kept do
			if #opts.value:find(tok, { limit = 1 }) == 0 then
				table.insert(stale, tok)
			end
		end
		if #stale > 0 then
			local next = table.clone(kept)
			for _, tok in stale do
				next[tok] = nil
			end
			refs:set(next)
		end
	end)
	local function choose(item: Item)
		local t = token:peek()
		local el = opts.field:peek()
		if not t or not el then
			return
		end
		local now = opts.value:peek()
		local from, to, text, tok = M.pick(now, t.to, item, sources())
		if not from or not to or not text or not tok then
			return
		end
		if opts.atoms then
			local spec = ComposerAtoms.from_mention(item, t.trigger, tok)
			if spec then
				local after = ComposerAtoms.insert_at(el, opts.value, opts.atoms, from, to, spec, true)
				caret:set(after)
				if opts.on_choose then
					opts.on_choose(item, t.trigger, tok)
				end
				return
			end
		end
		local old = string.sub(now, from + 1, to)
		local next = table.clone(refs:peek())
		next[old] = nil
		if item.file and item.value ~= string.sub(tok, 2) then
			next[tok] = item.value
		end
		refs:set(next)
		el:set_selection_bytes(from, to)
		el:replace_selection(text)
		caret:set(from + #text)
		if opts.on_choose then
			opts.on_choose(item, t.trigger, tok)
		end
	end
	local function keys(e: any): boolean
		if not open() then
			return false
		end
		local list = shown:peek() or EMPTY_ITEMS
		local secs = sections_of(token:peek())
		if secs and e.key == "Tab" then
			local order = { "all" }
			for _, sec in secs do
				table.insert(order, sec.id)
			end
			local at = table.find(order, scope:peek()) or 1
			scope:set(order[(at - 1 + (if e.shift then -1 else 1)) % #order + 1])
			active:set(1)
			offset:set(0)
			return true
		end
		if e.key == "ArrowDown" or e.key == "ArrowUp" then
			if #list == 0 then
				return true
			end
			local step = if e.key == "ArrowDown" then 1 else -1
			local i = (active:peek() - 1 + step) % #list + 1
			active:set(i)
			reveal(i)
			return true
		elseif e.key == "Enter" or e.key == "Tab" then
			local item = list[active:peek()]
			if item then
				choose(item)
				return true
			end
			return e.key == "Tab"
		elseif e.key == "Escape" then
			local t = token:peek()
			if t then
				dismiss(key_now(), t.from)
			end
			return true
		end
		return false
	end
	local function on_caret(_line: number, _column: number, _anchor: number, focus: number)
		caret:set(focus)
	end
	local function on_focus(now: boolean)
		if focused:peek() ~= now then
			focused:set(now)
		end
	end
	local function descendant(): string?
		local list = shown:get()
		return if open() and list and list[active:get()] then `mention-{active:get()}` else nil
	end
	local function row(item: Item, i: number): Node
		local lead: Node
		if item.file then
			lead = FileIcon { name = item.label, dir = item.dir, size = 14 }
		else
			lead = Icon { name = item.icon or "command", size = "sm" }
		end
		return ui.button {
			id = `mention-{i}`,
			role = "option",
			selected = function()
				return active:get() == i
			end,
			label = item.label,
			h = "$zeron.menu.row",
			w_full = true,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			rounded = Menu.row_radius(),
			bg = function()
				return if active:get() == i then "$hover" else "transparent"
			end,
			hover = {},
			active = { bg = "$pressed" },
			focus = { outline = 0, border = 0 },
			cursor = "pointer",
			on_hover = function(inside: boolean)
				if inside then
					active:set(i)
				end
			end,
			on_click = function()
				choose(item)
			end,
			Menu.well(lead),
			FadeText { item.label, style = "body", literal = true, shrink = 0, max_w = LABEL_MAX, color = "$text.primary" },
			if item.detail
				then FadeText { item.detail, style = "caption", literal = true, grow = 1, color = "$text.tertiary" }
				else nil,
		}
	end
	-- The room it has, up to the menus' most, less the rule under it. (Read
	-- as a token opens: what's typed moving the pill is no reason to lay the
	-- list out again.)
	local function room(): number?
		token:get()
		local most = if opts.room then opts.room() else nil
		if most == nil then
			local el = if opts.over then opts.over:peek() else nil
			most = if el and el.y then el.y - MARGIN else nil
		end
		if most == nil then
			return nil
		end
		return math.clamp(most, row_h() * Menu.LEAST_ROWS, MAX_H) - control.HAIRLINE
	end
	-- How tall it stands: all of what it holds, nothing when it's shut.
	local tray_ref = ui.ref()
	local tray_h = ui.computed(function(): number
		if not open() then
			return 0
		end
		return tray_ref.height or 0
	end)
	-- The least it stands: what's round its list and the rows a list keeps,
	-- or all it holds if that's less.
	local function tray_least(): number
		local h = tray_h:get()
		local list = if sections_of(token:get()) ~= nil then launcher_list.height else list_ref.height
		local around = if h > 0 and list then h - list else TRAY_AROUND
		local least = around + row_h() * Menu.LEAST_ROWS
		return if h > 0 then math.min(h, least) else least
	end
	local function tray(): Node
		local function title(): string
			local t = token:get()
			if not t then
				return ""
			end
			local titles = opts.titles or {}
			return titles[t.trigger]
				or locale.s(if t.trigger == "@" then "ds.composer_mentions.files" elseif t.trigger == "/" then "ds.composer_mentions.commands" else "ds.composer_mentions.skills")
		end
		local function empty(): string
			local t = token:get()
			if not t then
				return ""
			end
			local says = opts.empty or {}
			local what = says[t.trigger]
				or locale.s(
					if t.trigger == "@" then "ds.composer_mentions.what.files"
					elseif t.trigger == "/" then "ds.composer_mentions.what.commands"
					else "ds.composer_mentions.what.skills"
				)
			return locale.s(if t.query == "" then "ds.composer_mentions.none_available" else "ds.composer_mentions.none_matching", { what = what })
		end
		local function failed(): string?
			local t = token:get()
			if not t or not opts.failed then
				return nil
			end
			return opts.failed(t.trigger)
		end
		-- keyed by position, not by item: a keyed row outlives a re-filter with the
		-- index it was built at, so the lit row never matched, and two skills
		-- installed in two places share a name
		local placed = ui.computed(function(): { { item: Item, i: number } }
			local out = {}
			for i, item in shown:get() or EMPTY_ITEMS do
				table.insert(out, { item = item, i = i })
			end
			return out
		end)
		local rows = ui.each(placed, function(entry: { item: Item, i: number }): Node
			return row(entry.item, entry.i)
		end, {
			key = function(entry: { item: Item, i: number }): string
				return tostring(entry.i)
			end,
			gap = "$zeron.list.gap",
		})
		local skeleton: { Node } = {}
		for _ = 1, 3 do
			table.insert(skeleton, Skeleton.Row { lead = 18, line = 0 })
		end
		local content = ui.column {
			id = "mention-tray",
			ref = tray_ref,
			w_full = true,
			shrink = 0,
			-- (A press in it leaves the draft the keys.)
			focus_on_press = false,
			-- A launcher's trigger (`@`): the launcher; the others, the list.
			ui.show(function(): boolean
				return sections_of(token:get()) ~= nil
			end, Launcher.Panel {
				token = token,
				shown = shown,
				active = active,
				offset = offset,
				scope = scope,
				sections = ((opts.sections or {}) :: any)["@"] or {},
				counts = counts,
				loading = loading,
				failed = failed,
				room = room,
				list_ref = launcher_list,
				empty = function(which: string, q: string): string
					return locale.s(
						if q == "" then `ds.mention_launcher.empty.{which}` else `ds.mention_launcher.none.{which}`,
						{ q = q }
					)
				end,
				choose = choose,
			}, ui.column {
				ref = list_content,
				id = "mention-panel",
				focus_on_press = false,
				w_full = true,
				gap = 0,
				-- (Its heading clear of the composer's corner.)
				pt = "$space.1",
				Menu.List {
					id = "mention-list",
					before = {
						Menu.Heading { title, first = true },
						ui.show(loading, ui.column { gap = "$zeron.list.gap", table.unpack(skeleton) }),
						ui.show(function()
							return not loading() and failed() ~= nil
						end, ui.row {
							id = "mention-failed",
							h = "$zeron.menu.row",
							px = "$space.2",
							items = "center",
							InlineError { function(): string
								return failed() or ""
							end },
						}),
						ui.show(function()
							return not loading() and #(shown:get() or EMPTY_ITEMS) == 0 and failed() == nil
						end, ui.row {
							id = "mention-empty",
							h = "$zeron.menu.row",
							px = "$space.2",
							items = "center",
							Text { empty, style = "caption", tone = "tertiary" },
						}),
					},
					lines = rows,
					ref = list_ref,
					h = Menu.fitted(function(): number
						local lines = {}
						for _ = 1, #(shown:get() or EMPTY_ITEMS) do
							table.insert(lines, "row")
						end
						return Menu.list_height(lines, ROWS, row_h())
					end, list_content, list_ref, room, row_h() * Menu.LEAST_ROWS),
					offset = offset,
					role = "listbox",
					label = title,
				},
			}),
			-- The rule between it and what's under it, edge to edge.
			ui.div { h = control.HAIRLINE, w_full = true, shrink = 0, bg = "$border.subtle", aria_hidden = true },
		}
		return ui.column {
			absolute = true,
			left = 0,
			right = 0,
			bottom = "100%",
			overflow = "hidden",
			-- Its rows concentric with the composer's corner.
			theme = { zeron = { menu = { row_radius = control.nest("$zeron.composer.radius", 1, "$space.1") } } },
			h = motion.tween(tray_h, FOLD),
			opacity = motion.tween(ui.computed(function(): number
				return if open() then 1 else 0
			end), motion.step("base")),
			ui.show(open, content),
		}
	end
	return {
		token = token,
		shown = shown,
		active = active,
		open = open,
		keys = keys,
		on_caret = on_caret,
		on_focus = on_focus,
		descendant = descendant,
		choose = choose,
		tray = tray,
		tray_h = tray_h,
		tray_least = tray_least,
		refs = refs,
	}
end

return M
