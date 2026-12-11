local tree_line = require("@self/tree_line")
local Icon = require("@self/icon")
local Mark = require("@self/mark")
local status = require("@self/status")
local FadeText = require("@self/fade_text")
local island = require("@self/island")
local TitleBar = require("@self/title_bar")
local Tile = require("@self/tile")
local Surface = require("@self/surface")
local Avatar = require("@self/avatar")
local Switch = require("@self/switch")
local Glass = require("@self/glass")
local Menu = require("@self/menu")
local icon_button = require("@self/icon_button")
local IconButton = icon_button.IconButton
local ToggleButton = require("@self/toggle_button")
local ContextMenu = require("@self/context_menu")
local motion = require("@self/motion")
local seam = require("@self/seam")
local locale = require("@self/locale")
local SessionRow = require("@self/session_row")
local People = require("@self/people")
local badge = require("@self/badge")
local trace = require("@self/perf_trace")
local bare_input = require("@self/field").bare
local Text = require("@self/text")
local Kbd = require("@self/kbd")
local Tooltip = require("@self/tooltip")
local control = require("@self/control")
local sizes = require("@self/sizes")

-- A name being edited in place, and the section menu's width.
local RENAME_H = 20
local SECTION_MENU = 180

local split_grouped = ui.shared("split.grouped", {} :: { string })
local split_dragging = ui.shared("split.dragging", false)
local split_grouped_set = ui.computed(function(): { [string]: boolean }
	local out: { [string]: boolean } = {}
	for _, id in split_grouped:get() do
		out[id] = true
	end
	return out
end)
local function in_split(id: string): boolean
	return split_grouped_set:get()[id] == true
end

export type Session = {
	id: string,
	title: string,
	status: status.Kind?,
	time: (number | string)?,
	agent: Mark.Name?,
	device: string?,
	branch: string?,
	subagents: number?,
	pr: PullRequest?,
	created: (number | string)?,
	shelf: string?,
	rank: number?,
	crew: Crew?,
	project: string?,
	-- A chat orchestrating (not a bot): its hue's tile for its glyph, its
	-- crew's size.
	orch: Orch?,
}
export type Crew = { name: string, hue: number? }
export type Orch = { hue: number?, total: number, working: number }
export type PullRequest = { number: number, state: ("open" | "merged" | "closed" | "draft")?, title: string? }
export type Project = { id: string, name: string, hue: string?, src: string?, emoji: string?, icon: string?, empty: boolean?, unused: boolean?, sessions: { Session } }
export type User = { id: string?, name: string, avatar: string? }
export type Organize = string
export type Details = {
	branch: State<boolean>,
	pr: State<boolean>,
	harness: State<boolean>,
	project_icon: State<boolean>,
	location: State<boolean>,
	archived: State<boolean>?,
	project_filter: State<boolean>?,
	empty_projects: State<boolean>?,
	keep_active: State<boolean>?,
	-- The chats an orchestrator started (crew threads), listed among the
	-- rest, where the caller has them. On unless the caller says.
	orchestrator_chats: State<boolean>?,
}
export type Sort = "updated" | "created"
export type Section = { id: string, name: string, sessions: { string } }
export type Places = { pinned: { string }, sections: { Section } }
export type Live<T> = T | State<T> | () -> T
-- An orchestrator as its sidebar row says it: its hue, its crew working
-- of all of it, and how many of its things need you.
-- (`archived`: listed only when archived ones are asked for; quieter.)
export type OrchRow = { id: string, name: string, hue: number?, working: number, total: number, needs: number, paused: boolean?, archived: boolean?, face: string? }
-- (An orchestrator's face: its row's (orch_hue.orchestrator_face), else what its counts say.)
local function face_of(r: OrchRow): string
	return r.face or (if r.needs > 0 then "waits" elseif r.working > 0 then "working" else "idle")
end
-- The Control room's row (its count: what needs you) and the Orchestrators
-- section under the top, each orchestrator a row.
export type Orchestration = {
	-- Whether it shows at all (Orchestrators on, as the caller hears it);
	-- built only once it does. Always, without it.
	on: (() -> boolean)?,
	-- An orchestrator's dot (its hue, `size`, `pulse` while its crew
	-- works): the caller's, as the Orchestrators section and a crew
	-- thread's mark wear it.
	Dot: ((props: { hue: any, size: number, w: number?, pulse: (() -> boolean)?, state: (() -> string)? }) -> Node)?,
	-- A chat orchestrating's tile (its hue), where its glyph would be.
	Tile: ((props: { hue: any, size: number? }) -> Node)?,
	control: { count: () -> number, selected: (() -> boolean)?, on_click: (() -> ())? }?,
	list: Live<{ OrchRow }>?,
	selected: ((id: string) -> boolean)?,
	on_open: ((id: string) -> ())?,
	on_new: (() -> ())?,
	-- A row's context menu (ds/context_menu's entries), nil for none.
	menu: ((id: string) -> { ContextMenu.Entry }?)?,
	-- Whether the Orchestrators section shows (the view menu's toggle); on
	-- without it. Shown, it shows with none in it too: its "+", and a row
	-- to make the first.
	shown: (() -> boolean)?,
}
-- What the view menu's groups past Show are given: `close()` closes it;
-- `menu(entries)` closes it and opens those entries (ds/context_menu's)
-- under its "…".
export type ViewMore = { close: () -> (), menu: (entries: { ContextMenu.Entry }) -> () }
export type Props = {
	compact: State<boolean>,
	organize: State<any>?,
	organize_order: State<{ string }>?,
	sort: State<Sort>?,
	details: Details?,
	places: State<Places>?,
	here: Live<string?>?,
	collapsed: State<boolean>,
	limit: (() -> number)?,
	direct: (() -> boolean)?,
	loading: (() -> boolean)?,
	island: boolean?,
	width: State<number>?,
	default_width: number?,
	shown: State<number>?,
	before: number?,
	on_reset: (() -> ())?,
	selected: State<string?>,
	pinned: Live<{ Session }>?,
	card: boolean?,
	-- A plain column on the window's colour (the single-page layout), where
	-- `card` is one set into it: a rule at its edge, there at rest, a grip
	-- that only resizes, its rail growing into place and a row's drag on
	-- the menus' glass.
	flat: boolean?,
	projects: Live<{ Project }>,
	user: Live<User>?,
	top: (number | () -> number)?,
	on_new: ((project: string?, device: string?) -> ())?,
	on_search: (() -> ())?,
	pages: State<{ any }>?,
	on_page: ((page: any) -> ())?,
	-- Orchestration's place in it, under Search (and the pages): the
	-- Control room and the Orchestrators section.
	orchestration: Orchestration?,
	-- Capabilities' row: over the Control room while that shows, else
	-- under Search (and the pages). Not Orchestrators': it's everyone's.
	capabilities: { selected: (() -> boolean)?, on_click: (() -> ())? }?,
	-- The view menu's groups past Show (each a ds/menu Group), in order.
	view_more: ((more: ViewMore) -> { Node })?,
	on_archive: ((id: string) -> ())?,
	activity: State<boolean>?,
	on_activity_settings: (() -> ())?,
	on_user: (() -> ())?,
	user_open: (() -> boolean)?,
	on_settings: (() -> ())?,
	settings_open: (() -> boolean)?,
	offset: State<number>?,
	folded: State<{ [string]: boolean }>?,
	expanded: State<{ [string]: boolean }>?,
	order: State<{ string }>?,
	jump_hints: (() -> boolean)?,
	archived: Live<{ Session }>?,
	known: Live<{ Project }>?,
	on_unarchive: ((id: string) -> ())?,
	renaming_session: State<string?>?,
	on_rename: ((id: string, title: string) -> ())?,
	on_card: ((card: { id: string, x: number, y: number, w: number, h: number }?) -> ())?,
	narrowed: (() -> boolean)?,
	notice: Node?,
	tip: Node?,
	menu: ((id: string) -> { ContextMenu.Entry }?)?,
	marked: State<{ [string]: boolean }>?,
	menu_many: ((ids: { string }) -> { ContextMenu.Entry }?)?,
	project_menu: ((id: string) -> { ContextMenu.Entry }?)?,
}

-- Widths: Zeron's default, the inset either side, and the leading slot (a
-- compact row's height); collapsed, the slot and its insets.
local WIDE, PAD = 256, 8
-- A row's height.
local function slot_h(): number
	return ui.theme.get("zeron.sidebar.row") :: number
end
-- How far it resizes (Zeron's: 242 to 400, 256 by default).
-- (The orchestrators as a list, or a grid of their faces alone, four
-- across, larger; kept on this device.)
local orch_hue = require("@self/orch_hue")
local orch_view = orch_hue.sidebar_view
local GRID_GAP = 4
local MIN_W, MAX_W = 242, 400
local TALL = 46
-- A section's title (Pinned, yours, the groups'): a short row over its
-- sessions.
local TITLE = control.SCALE.xs
-- How far an icon beside a name sits from its line's middle (down;
-- negative, up). An icon is taller than a name's capitals, so centred it
-- hangs below the baseline and reads low: it sits half a point up.
local OPTICAL = -0.5
local FLY_ROW = WIDE - PAD * 2
local UNKNOWN = "Unknown device"
local FLY_ROOM = 400
-- How everything moves: one ease.
local SLIDE = { duration = motion.STEPS.slow, ease = motion.CURVES.enter }
local FADE = { duration = motion.STEPS.base }
-- Rows moving aside for a dragged one, and closing up after it (Zeron's
-- TAB_SLIDE: 150 ms, easing out).
local DRAG_SLIDE = { duration = motion.STEPS.fast, ease = motion.CURVES.enter }
-- How many of a group's sessions show before "Show N more" (the session
-- open, and with `keep_active` those in a state, showing past them).
local GROUP_FIRST = 5

local URGENCY: { [string]: number } = {
	approval = 1,
	input = 2,
	failed = 3,
	limited = 4,
	working = 5,
	waiting = 6,
	connecting = 7,
	plan = 8,
	woke = 9,
	done = 10,
}

type Sessions = { Session } | () -> { Session }
local function listed(sessions: Sessions): { Session }
	return if type(sessions) == "function" then sessions() else sessions
end

local function pressing(sessions: { Session }): status.Kind?
	local best: status.Kind? = nil
	for _, s in sessions do
		if s.status and (best == nil or URGENCY[s.status] < URGENCY[best :: string]) then
			best = s.status
		end
	end
	return best
end

local function list_gap(): number
	return (ui.theme.get("zeron.list.gap") :: number)
end
local function words_inset(): number
	return (ui.theme.get("space.2") :: number)
end

local corner = SessionRow.corner_button

-- (Two sessions' tables saying the same, a few levels down: one handed
-- back as a new table, the whole list written again, keeps the one held.)
local function same_row(a: any, b: any, depth: number): boolean
	if rawequal(a, b) then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" or depth <= 0 then
		return false
	end
	for k, v in a do
		if not same_row(v, b[k], depth - 1) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

-- (The longest any of its motions runs, delay and all, in ms.)
local MOTION_MAX = 5000
-- How much of the window the view menu leaves clear (its top past the title
-- bar's line, its foot off the window's), and its least before it scrolls.
local VIEW_MENU_CLEAR, VIEW_MENU_MIN = 56, 240

-- A `flat` sidebar's type: a style's size and weight, on the font's own line.
local OWN_LINE: { [string]: { [string]: string } } = {
	label = { text_size = "$font.size.xs", weight = "$font.weight.medium" },
	footnote = { text_size = "$font.size.xs" },
	body = { text_size = "$font.size.md" },
	body_strong = { text_size = "$font.size.md", weight = "$font.weight.medium" },
}
local function on_own_line(plain: (any) -> Node): (any) -> Node
	return function(p: any): Node
		local q = table.clone(p)
		for k, v in OWN_LINE[q.style] or {} do
			if q[k] == nil then
				q[k] = v
			end
		end
		if q.tone and q.tone ~= "inherit" then
			q.color = `$text.{q.tone}`
		end
		q.style, q.tone = nil, nil
		return plain(q)
	end
end

local GO = 90
local COME, COME_AFTER = 180, 140
local CLOSE, CLOSE_AFTER = 240, GO
local OPEN = 260
local FLY = 200
local DWELL, WARM = 550, 400
local QUIET = { bg = "$zeron.secondary.bg", ink = "$text.secondary" }
local UNIT: { [string]: number } = { m = 60, h = 3600, d = 86400, w = 604800 }
local SHELF_FIRST, SHELF_MORE = 10, 25
local EMPTIES = "::empty_projects"
local NONE = 0.001
local SCROLL_BAND, SCROLL_MAX = 48, 12
local REGROUP: PresenceOptions = {
	w_full = true,
	grow = 1,
	min_h = 0,
	enter = motion.transition({ opacity = { 0, 1 }, duration = COME, delay = GO }),
	exit = motion.transition({ opacity = 0, duration = GO }),
}
local ORGANIZE: { { value: Organize, label: string, icon: Icon.Name } } = {
	{ value = "project", label = "ds.sidebar.view.by_project", icon = "folder" },
	{ value = "device", label = "ds.sidebar.view.by_device", icon = "laptop" },
	{ value = "none", label = "ds.sidebar.view.none", icon = "list" },
}
local SORT: { { value: Sort, label: string, icon: Icon.Name } } = {
	{ value = "updated", label = "ds.sidebar.view.last_updated", icon = "clock-circle" },
	{ value = "created", label = "ds.sidebar.view.created", icon = "calendar" },
}
local line = SessionRow.line
local label = SessionRow.label
local hint = SessionRow.hint
local pr_badge = SessionRow.pr_badge
local subagents_pill = SessionRow.subagents
local gutter = SessionRow.gutter

type Index = {
	projects: { Project },
	project_of: { [string]: Project },
	by_project: { [string]: Project },
	by_id: { [string]: Session },
	archived: { [string]: Session },
	pinned_ids: { string },
	everything: { Session },
	devices: { string },
	here: string?,
}
type Drag = { id: string, list: string, index: number, h: number }
type Over = { list: string, index: number }
type Row = {
	lead: Node?,
	words: Node,
	name: string | () -> string,
	h: (() -> number)?,
	leads: (() -> boolean)?,
	indent: (() -> number)?,
	wide: boolean?,
	less: number?,
	selected: (() -> boolean)?,
	current: (() -> boolean)?,
	hovered: State<boolean>?,
	on_click: ((e: ClickEvent) -> ())?,
	class: string?,
	provide: { [string]: any }?,
	ref: Ref?,
	on_press: ((e: PointerEvent) -> ())?,
}
type Tree = SessionRow.Tree
type Place = { wide: boolean?, on_pick: (() -> ())?, list: string?, list_now: (() -> string)?, by_now: (() -> Organize)?, at: (() -> number)?, tree: Tree?, tree_of: (() -> Tree?)? }
type Group = {
	key: string,
	name: string | () -> string,
	tile: (hidden: () -> boolean, sessions: Sessions?) -> Node,
	sessions: Sessions,
	new_in: boolean?,
	project: string?,
	device: string?,
	project_name: string?,
	shows_tile: (() -> boolean)?,
	children: { Group }?,
	empty: boolean?,
	unused: boolean?,
}
type Anim = { from: number, to: number, at: number, dur: number, delay: number, on_done: (() -> ())?, css: boolean? }
type Fold = { key: string, is_open: () -> boolean, write: (boolean) -> (), h: Anim, o: Anim, present: boolean, together: boolean, dur: number? }
type Gap = { list: string, index: number, h: number, a: Anim, closing: boolean }
type Item = {
	kind: string,
	key: string,
	place: string,
	chain: { Fold },
	base: () -> number,
	s: Session?,
	by: Organize?,
	list: string?,
	index: number?,
	last: boolean?,
	trunk: (() -> number)?,
	g: Group?,
	sec: Section?,
	n: number?,
	title: string?,
	text: string?,
	fold: (() -> Fold)?,
	open: State<boolean>?,
	gap: Gap?,
	grow: Anim?,
	leaving: boolean?,
	through: (() -> { number })?,
	pkey: string?,
	gs: { Group }?,
}
type Shape = { items: { Item }, at: { [string]: number }, counts: { [string]: number } }

local function eased(f: () -> number, how: any): any
	return motion.tween(ui.computed(f), how)
end

local function full_order(v: any): { string }
	local out = SessionRow.levels(v)
	for _, l in { "project", "device" } do
		if not table.find(out, l) then
			table.insert(out, l)
		end
	end
	return out
end

local function follow<T>(v: Live<T>?, empty: T): T
	if v == nil then
		return empty
	elseif type(v) == "function" then
		return (v :: any)()
	elseif type(v) == "userdata" or (type(v) == "table" and getmetatable(v :: any) ~= nil) then
		return (v :: any):get()
	end
	return v :: any
end

local function placed_in(p: Places): { [string]: string }
	local at: { [string]: string } = {}
	for _, id in p.pinned do
		at[id] = "pinned"
	end
	for _, sec in p.sections do
		for _, id in sec.sessions do
			at[id] = sec.id
		end
	end
	return at
end

local edge_fades = control.edge_fades

local function fades(props: ContainerProps, shown: () -> boolean): ContainerProps
	local el: Element? = nil
	local was = shown()
	ui.effect(function()
		local on = shown()
		if on == was then
			return
		end
		was = on
		if el then
			local opacity: Tween = if on then { to = 1, duration = COME, delay = COME_AFTER } else { to = 0, duration = GO }
			local animate: any = anime.animate
			animate(el, motion.params({ opacity = opacity } :: any))
		end
	end)
	props.opacity = if was then 1 else 0
	props.on_mount = function(e: Element)
		el = e
	end
	return props
end

local function folds(
	props: ContainerProps,
	shown: () -> boolean,
	tall: () -> number,
	low: number?,
	fade: boolean?,
	together: boolean?
): ContainerProps
	local el: Element? = nil
	local rest = low or 0
	local fading = fade ~= false
	local was_on = shown()
	local was_h = if was_on then tall() else rest
	ui.effect(function()
		local on = shown()
		local h = if on then tall() else rest
		if on == was_on and h == was_h then
			return
		end
		was_on, was_h = on, h
		local target = el
		if not target then
			return
		end
		if together then
			local opacity: Tween? = if fading
				then { to = if on then 1 else 0, duration = if on then OPEN else CLOSE, ease = SLIDE.ease }
				else nil
			anime.animate(target, motion.params({
				h = { to = h, duration = if on then OPEN else CLOSE, ease = SLIDE.ease },
				opacity = opacity,
			}))
		elseif on then
			local opacity: Tween? = if fading then { to = 1, duration = COME, delay = COME_AFTER } else nil
			anime.animate(target, motion.params({
				h = { to = h, duration = OPEN, ease = SLIDE.ease },
				opacity = opacity,
			}))
		else
			local opacity: Tween? = if fading then { to = 0, duration = GO } else nil
			anime.animate(target, motion.params({
				opacity = opacity,
				h = { to = h, duration = CLOSE, delay = CLOSE_AFTER, ease = SLIDE.ease },
			} :: any))
		end
	end)
	local on = shown()
	props.h = if on then tall() else rest
	props.opacity = if on or not fading then 1 else 0
	props.overflow = "hidden"
	props.shrink = 0
	props.on_mount = function(e: Element)
		el = e
	end
	return props
end

-- A group's letter on its tile, in the sidebar's own Text. (`flat`: a
-- weight up.)
local function tile_letter(text: any, flat: boolean?, letter: any): Node
	return text {
		letter,
		style = "label",
		tone = "inherit",
		weight = if flat then "$font.weight.semibold" else nil,
	}
end

-- A group's tile (a project's, a device's, pinned's): `inside` on its hue
-- (a palette hue's 500, inked in its 50; or `{ bg, ink }`, tokens of its
-- own), or the project's own artwork; and, when its sessions can't be
-- seen, a badge for the most pressing of them.
-- (`project`: a project's id, its tile then `.project-icon`.)
local function group_tile(hue: string | { bg: string, ink: string } | () -> string?, inside: Node, sessions: Sessions, hidden: () -> boolean, src: (string | () -> string?)?, emoji: (() -> string?)?, project: string?): Node
	local function badge(kind: status.Kind): Node
		return ui.div {
			absolute = true,
			right = control.DOT_OUTSET,
			top = control.DOT_OUTSET,
			status.StatusDot { kind = kind, size = 8 },
		}
	end
	if type(sessions) == "table" then
		local most = pressing(sessions)
		return ui.div {
			relative = true,
			w = "$zeron.menu.glyph.box",
			h = "$zeron.menu.glyph.box",
			Tile { hue = if type(hue) == "string" or type(hue) == "function" then hue :: any else nil, inside = inside, size = 18, src = src, emoji = emoji, project = project },
			if most then ui.show(hidden, badge(most)) else nil,
		}
	end
	return ui.div {
		relative = true,
		w = "$zeron.menu.glyph.box",
		h = "$zeron.menu.glyph.box",
		Tile { hue = if type(hue) == "string" or type(hue) == "function" then hue :: any else nil, inside = inside, size = 18, src = src, emoji = emoji, project = project },
		ui.presence(function(): status.Kind?
			return if hidden() then pressing(listed(sessions)) else nil
		end, badge),
	}
end

local function age_at(s: Session, made: boolean?, now: number): number
	local t = if made then s.created or s.time else s.time
	if type(t) == "number" then
		return now - t
	elseif type(t) == "string" then
		local n, unit = string.match(t, "^(%d+)(%a)$")
		local count = if n then tonumber(n) else nil
		local scale = if unit then UNIT[unit] else nil
		if count and scale then
			return count * scale
		end
		return if t == "now" then 0 else math.huge
	end
	return math.huge
end

local function named(key: string, name: string): string
	if key == "all" then
		return locale.s("ds.sidebar.sessions")
	elseif key == `device:{UNKNOWN}` or string.sub(key, -#`/device:{UNKNOWN}`) == `/device:{UNKNOWN}` then
		return locale.s("ds.sidebar.unknown_device")
	end
	return name
end

local function css_ease(x: number): number
	local function bez(t: number, a: number, b: number): number
		local u = 1 - t
		return 3 * u * u * t * a + 3 * u * t * t * b + t * t * t
	end
	local t = x
	for _ = 1, 8 do
		local err = bez(t, 0.25, 0.25) - x
		if math.abs(err) < 1e-4 then
			break
		end
		local u = 1 - t
		local slope = 3 * u * u * 0.25 + 6 * u * t * (0.25 - 0.25) + 3 * t * t * (1 - 0.25)
		if math.abs(slope) < 1e-6 then
			break
		end
		t = math.clamp(t - err / slope, 0, 1)
	end
	return bez(t, 0.1, 1)
end

local function value(a: Anim, t: number): number
	if a.dur <= 0 then
		return a.to
	end
	local p = math.clamp((t - a.at - a.delay) / a.dur, 0, 1)
	p = if a.css then css_ease(p) else 1 - (1 - p) ^ 3
	return a.from + (a.to - a.from) * p
end

local function still(v: number): Anim
	return { from = v, to = v, at = 0, dur = 0, delay = 0 }
end

local function row_ink(it: Item, t: number): number
	local o = if it.grow then value(it.grow, t) else 1
	for _, f in it.chain do
		o *= value(f.o, t)
	end
	return o
end

-- (`text`: the sidebar's own Text, a `flat` one's on the font's own line.)
local function drop_here(key: string, text: any): Node
	return ui.row {
		w_full = true,
		h = control.SCALE.lg,
		shrink = 0,
		px = "$space.2",
		items = "center",
		text { locale.t(key), style = "footnote", tone = "tertiary" },
	}
end

local function menu_item(icon: Icon.Name, name: string, pick: () -> (), danger: boolean?): Node
	return Menu.Row { icon = icon, label = name, danger = danger, role = "menuitem", on_click = pick }
end

-- (The menu is built as it opens: its words, read then, are the locale's.
-- Each row's `label` its message's key.)
-- (`off`: out of reach, as what Activity stands aside from is while it's on.)
local function menu_row(icon: Icon.Name, name: string, on: () -> boolean, pick: () -> (), off: boolean?, radio: boolean?): Node
	return Menu.Row { icon = icon, label = name, checked = on, radio = radio, on_click = pick, disabled = off }
end

local function laid_h(h: number?): number
	local x = h or 0
	return if x > 0 then x else 1
end

return ui.component(function(props: Props): Node
	local Text: any = if props.flat then on_own_line(ui.text) else Text
	local FadeText: any = if props.flat then on_own_line(FadeText) else FadeText
	local compact = props.compact
	local collapsed = props.collapsed
	local is_island = props.island == true
	local im = island.metrics()
	local function railed(): boolean
		return is_island
	end
	local wide = props.width or ui.use_state(WIDE)
	local limit = props.limit
	local function room(): number
		return if limit then math.min(wide:get(), limit()) else wide:get()
	end
	local function room_now(): number
		return if limit then math.min(wide:peek(), limit()) else wide:peek()
	end
	local before = props.before or 0
	local function target(): number
		if collapsed:get() then
			return 0
		end
		return room() + before
	end
	local shown_w = ui.use_state(target())
	local function card_w(): number
		return math.max(shown_w:get() - before, 0)
	end
	local resize = {
		active = false,
		dragging = ui.use_state(false),
		over = ui.use_state(false),
		from_x = 0,
		from_w = 0,
		drag = seam.drag(),
	}
	do
		local easing: any = nil
		local steps = 0
		local was_folded = collapsed:peek()
		local base = shown_w:peek()
		local step = ui.use_state(0)
		-- (The page beside it lands as the step ends: ds/motion `landing`.)
		if not props.island then
			motion.glide("sidebar", step)
		end
		ui.effect(function()
			local to = target()
			local folded_now = collapsed:get()
			local turned = folded_now ~= was_folded
			was_folded = folded_now
			local direct = props.direct ~= nil and props.direct()
			if to == base then
				return
			end
			if resize.active then
				if easing then
					easing:cancel()
					easing = nil
				end
				step:set(0)
				base = to
			elseif turned or not direct then
				local showing = base + step:peek()
				base = to
				if easing then
					easing:cancel()
					easing = nil
				end
				step:set(showing - to)
				local params = motion.column(step:peek(), 0)
				steps += 1
				local this = steps
				params.onComplete = function()
					if steps == this then
						easing = nil
					end
				end
				easing = anime.animate(step, params)
			else
				base = to
			end
			shown_w:set(math.max(base + step:peek() + resize.drag.nudge:peek(), 0))
		end)
		ui.effect(function()
			local w = math.max(base + step:get() + resize.drag.nudge:get(), 0)
			if shown_w:peek() ~= w then
				shown_w:set(w)
			end
		end)
	end
	if props.shown then
		local told = props.shown
		ui.effect(function()
			local w = shown_w:get()
			if told:peek() ~= w then
				told:set(w)
			end
		end)
	end
	local selected = props.selected
	local mark: {
		state: State<{ [string]: boolean }>?,
		is: (string) -> boolean,
		any: () -> boolean,
		clear: () -> (),
		through: (string) -> (),
		pickable: { string },
	}
	do
		local marked = props.marked
		local anchor: string? = nil
		local box = {
			state = marked,
			pickable = {} :: { string },
			is = function(id: string): boolean
				return marked ~= nil and marked:get()[id] == true
			end,
			any = function(): boolean
				return marked ~= nil and next(marked:get()) ~= nil
			end,
			clear = function()
				if marked and next(marked:peek()) ~= nil then
					marked:set({})
				end
			end,
			through = function(id: string) end,
		}
		box.through = function(id: string)
			local pickable = box.pickable
			local to = table.find(pickable, id)
			if not marked or not to then
				return
			end
			local from = if next(marked:peek()) ~= nil then anchor else selected:peek()
			local at = (if from then table.find(pickable, from) else nil) or to
			anchor = pickable[at]
			local through: { [string]: boolean } = {}
			for i = math.min(at, to), math.max(at, to) do
				through[pickable[i]] = true
			end
			marked:set(through)
		end
		mark = box
	end
	local shown_wide = eased(function(): number
		return if collapsed:get() then 0 else 1
	end, motion.timed(FADE, "base"))
	-- Its view options: how it groups, and what a session shows.
	local organize: State<any> = props.organize or ui.use_state({ "project" } :: any)
	local organize_order: State<{ string }> = props.organize_order or ui.use_state({ "project", "device" })
	ui.effect(function()
		local on = SessionRow.levels(organize:get())
		if #on == 2 then
			local order = full_order(organize_order:peek())
			if order[1] ~= on[1] then
				organize_order:set(on)
			end
		end
	end)
	local function by_now(): Organize
		return SessionRow.organize_key(organize:get())
	end
	local function by_peek(): Organize
		return SessionRow.organize_key(organize:peek())
	end
	local function act_now(): boolean
		return props.activity ~= nil and props.activity:get() == true
	end
	local function act_peek(): boolean
		return props.activity ~= nil and props.activity:peek() == true
	end
	local details: Details = props.details
		or {
			branch = ui.use_state(true),
			pr = ui.use_state(true),
			harness = ui.use_state(true),
			project_icon = ui.use_state(true),
			location = ui.use_state(true),
		}
	local sort: State<Sort> = props.sort or ui.use_state("updated" :: Sort)
	local index = ui.computed(function(): Index
		local projects = follow(props.projects, {} :: { Project })
		local here: string? = follow(props.here, nil :: string?)
		local out: Index = { projects = projects, project_of = {}, by_project = {}, by_id = {}, archived = {}, pinned_ids = {}, everything = {}, devices = {}, here = here }
		for _, p in follow(props.known, {} :: { Project }) do
			out.by_project[p.id] = p
		end
		for _, s in follow(props.archived, {} :: { Session }) do
			out.archived[s.id] = s
		end
		for _, p in projects do
			out.by_project[p.id] = p
			for _, s in p.sessions do
				out.project_of[s.id] = p
				out.by_id[s.id] = s
				table.insert(out.everything, s)
			end
		end
		for _, s in follow(props.pinned, {} :: { Session }) do
			out.by_id[s.id] = s
			table.insert(out.pinned_ids, s.id)
		end
		local seen: { [string]: boolean } = {}
		if here then
			for _, s in out.everything do
				if s.device == here then
					table.insert(out.devices, here)
					seen[here] = true
					break
				end
			end
		end
		for _, s in out.everything do
			local d = s.device or UNKNOWN
			if not seen[d] then
				seen[d] = true
				table.insert(out.devices, d)
			end
		end
		return out
	end)
	local function project_of(id: string): Project?
		local all = index:get()
		local stored = all.archived[id]
		return all.project_of[id] or (if stored and stored.project then all.by_project[stored.project] else nil)
	end
	local function look(p: Project): (() -> string?, () -> string?, () -> string?)
		local function now(): Project
			return index:get().by_project[p.id] or p
		end
		return function(): string?
			return now().hue
		end, function(): string?
			return now().src
		end, function(): string?
			return now().emoji
		end
	end
	local places: State<Places> = props.places or ui.use_state({ pinned = index:peek().pinned_ids, sections = {} } :: Places)
	local function place(id: string, list: string?, index: number?)
		local p = places:peek()
		local function without(ids: { string }): { string }
			local out: { string } = {}
			for _, other in ids do
				if other ~= id then
					table.insert(out, other)
				end
			end
			return out
		end
		local function into(ids: { string }): { string }
			table.insert(ids, math.clamp(index or #ids + 1, 1, #ids + 1), id)
			return ids
		end
		local pinned = without(p.pinned)
		if list == "pinned" then
			into(pinned)
		end
		local sections: { Section } = {}
		for _, sec in p.sections do
			local ids = without(sec.sessions)
			if list == sec.id then
				into(ids)
			end
			table.insert(sections, { id = sec.id, name = sec.name, sessions = ids })
		end
		places:set({ pinned = pinned, sections = sections })
	end
	local function sections_edit(edit: ({ Section }) -> { Section })
		local p = places:peek()
		local copy: { Section } = {}
		for _, sec in p.sections do
			table.insert(copy, { id = sec.id, name = sec.name, sessions = table.clone(sec.sessions) })
		end
		places:set({ pinned = p.pinned, sections = edit(copy) })
	end
	local dnd: any = {
		drag = ui.use_state(nil :: Drag?),
		over = ui.use_state(nil :: Over?),
		grab_dy = 0,
		drag_y = nil :: number?,
		held = ui.use_state(false),
		zone = nil :: Fold?,
		gaps = {} :: { Gap },
		leaving = still(0),
		gaps_shape = ui.use_state(0),
		slides = {} :: { [string]: Anim },
		slid = ui.use_state(0),
		starting = nil :: Drag?,
	}
	local renaming = ui.use_state(nil :: string?)
	local session_renaming: State<string?> = props.renaming_session or ui.use_state(nil :: string?)
	local folded = props.folded or ui.use_state({} :: { [string]: boolean })
	local expanded = props.expanded or ui.use_state({} :: { [string]: boolean })
	local keep_active: State<boolean> = details.keep_active or ui.use_state(true)
	local slots = ui.use_state({} :: { [string]: number })
	local function hinting(): boolean
		return props.jump_hints ~= nil and props.jump_hints() and not railed()
	end
	local function detail(s: Session, by: Organize): string
		local p = project_of(s.id)
		return SessionRow.detail(if p then p.name else nil, s.device, s.branch, by, details.location:get(), details.branch:get())
	end
	local function session_h(s: Session, by: Organize): number
		if compact:get() or detail(s, by) == "" then
			return slot_h()
		end
		return TALL
	end
	local list_offset = props.offset or ui.use_state(0)
	local list_view = ui.ref()

	local flyout: { state: (State<boolean>) -> State<boolean>, toggle: (State<boolean>) -> () }
	do
		local list: { State<boolean> } = {}
		local function show(open: State<boolean>)
			for _, other in list do
				if other ~= open then
					other:set(false)
				end
			end
			open:set(true)
		end
		flyout = {
			state = function(hovered: State<boolean>): State<boolean>
				local open = ui.use_state(false)
				table.insert(list, open)
				ui.effect(function()
					if not open:get() then
						hovered:set(false)
					end
				end)
				return open
			end,
			toggle = function(open: State<boolean>)
				if open:peek() then
					open:set(false)
				else
					show(open)
				end
			end,
		}
	end

	local function row(r: Row): Node
		local hovered = r.hovered or ui.use_state(false)
		local is_selected = r.selected
		local function narrow(): boolean
			return not r.wide and railed()
		end
		local function indent(): number
			return if r.indent then r.indent() else 0
		end
		local function width(): number
			if r.wide then
				return FLY_ROW
			elseif railed() then
				return im.control
			end
			return room() - PAD * 2 - (r.less or 0)
		end
		local height = if railed() and not r.wide then im.control elseif r.h then eased(r.h, motion.timed(SLIDE, "slow", "enter")) else slot_h()
		-- Its slot: the rail's own size there; closed, the words' inset.
		local slot = if railed() and not r.wide then im.control else slot_h()
		local leads = r.leads
		local function slot_w(): number
			if leads and not leads() then
				return words_inset()
			end
			return slot
		end
		local function words(): Node?
			if railed() and not r.wide then
				return nil
			end
			local box: ContainerProps = {
				w = function(): number
					return (if r.wide then FLY_ROW else room() - PAD * 2 - indent() - (r.less or 0)) - slot_w()
				end,
				h_full = true,
				shrink = 0,
				r.words,
			}
			if not r.wide then
				fades(box, function(): boolean
					return not narrow()
				end)
			end
			return ui.div(box)
		end
		local content = {
			ui.div {
				w = if leads then eased(slot_w, motion.timed(SLIDE, "slow", "enter")) else slot,
				h = slot,
				shrink = 0,
				items = "center",
				justify = "center",
				overflow = if leads then "hidden" else nil,
				color = "$text.secondary",
				ui.div {
					y = if railed() and not r.wide then 0 else OPTICAL,
					if leads
						then ui.div(fades({ r.lead }, leads))
						else r.lead,
				},
			},
			words(),
		}
		if r.indent then
			table.insert(content, 1, ui.div {
				w = function(): number
					return indent()
				end,
				hidden = function(): boolean
					return indent() <= 0
				end,
				shrink = 0,
			})
		end
		local body: Node
		if r.wide then
			body = ui.row {
				label = r.name,
				w = width,
				h = height,
				shrink = 0,
				items = "start",
				overflow = "hidden",
				rounded = "$radius.sm",
				cursor = "pointer",
				bg = function()
					if is_selected and is_selected() then
						return "$zeron.menu.selected"
					end
					return if hovered:get() then "$hover" else "transparent"
				end,
				active = { bg = "$pressed" },
				on_hover = function(inside: boolean)
					hovered:set(inside)
				end,
				on_click = r.on_click,
				table.unpack(content),
			}
		else
			body = Surface {
				depth = "flat",
				selected = function(): boolean
					return is_selected ~= nil and is_selected()
				end,
				current = r.current,

				on_click = r.on_click,
				on_hover = function(inside: boolean)
					hovered:set(inside)
				end,
				label = r.name,
				w = width,
				h = height,
				shrink = 0,
				border = 0,
				rounded = if railed() then "$radius.md" else nil,
				overflow = if railed() then "visible" else "hidden",
				ui.row {
					w = function(): number
						return if railed() then im.control else room() - PAD * 2 - (r.less or 0)
					end,
					h_full = true,
					shrink = 0,
					items = "start",
					table.unpack(content),
				},
			}
		end
		local function tip(name: string): Node
			return ui.div {
				absolute = true,
				left = 0,
				top = 0,
				w = slot_h(),
				h = slot_h(),
				tooltip = name,
				tooltip_delay = 150,
				pointer_events = "none",
			}
		end
		local name = r.name
		return ui.div {
			class = r.class,
			provide = r.provide,
			relative = true,
			shrink = 0,
			ref = r.ref,
			on_press = r.on_press,
			body,
			ui.show(narrow, if type(name) == "function" then ui.presence(name, tip) else tip(name)),
		}
	end

	local function now_of(s: Session): () -> Session
		local last = s
		local row = ui.computed(function(): Session
			local all = index:get()
			local cur = all.by_id[s.id] or all.archived[s.id]
			if cur and not same_row(cur, last, 4) then
				last = cur
				-- (Counted: tests/whole_list's "one status, one row".)
				trace.hit("sidebar.row")
			end
			return last
		end)
		return function(): Session
			return row:get()
		end
	end
	local function agent(s: Session, strong: () -> boolean, cur: (() -> Session)?): Node
		return SessionRow.mark(cur or now_of(s), strong)
	end
	local chat_tile = props.orchestration and props.orchestration.Tile
	local function session_glyph(s: Session, strong: () -> boolean, row: (() -> Session)?): Node
		local cur = row or now_of(s)
		local function orchestrating(): boolean
			return chat_tile ~= nil and cur().orch ~= nil
		end
		return ui.div {
			ui.show(orchestrating, function(): Node
				return (chat_tile :: any) {
					hue = function(): number?
						local o = cur().orch
						return if o then o.hue else nil
					end,
					size = 14,
				}
			end),
			ui.show(
				function(): boolean
					return not orchestrating() and railed() and cur().status ~= nil
				end,
				status.StatusIcon {
					kind = function(): status.Kind
						return (cur().status or "working") :: status.Kind
					end,
					size = 16,
				}
			),
			ui.show(function(): boolean
				return not orchestrating() and (not railed() or cur().status == nil)
			end, agent(s, strong, cur)),
		}
	end

	local function lead_at(): number
		return if details.harness:get() then (slot_h() - 14) / 2 else words_inset()
	end
	local function on_tree(body: Node, now_tree: () -> Tree?): Node
		return SessionRow.on_tree(body, now_tree, lead_at, list_gap())
	end
	local card: { hide: (boolean?) -> (), rest: (string, Ref) -> (), leave: (string) -> () }
	do
		local shown: string? = nil
		local waiting: string? = nil
		local cancel: (() -> ())? = nil
		local gone_at = -math.huge
		local function hide(cold: boolean?)
			if cancel then
				cancel()
				cancel = nil
			end
			waiting = nil
			if shown then
				shown = nil
				gone_at = if cold then -math.huge else ui.now()
				if props.on_card then
					props.on_card(nil)
				end
			elseif cold then
				gone_at = -math.huge
			end
		end
		local function rest(id: string, el: Ref)
			if not props.on_card or shown == id or waiting == id then
				return
			end
			if cancel then
				cancel()
				cancel = nil
			end
			local function show_now()
				cancel, waiting = nil, nil
				local box = el:peek()
				if session_renaming:peek() ~= nil or not box or box.x == nil then
					return
				end
				shown = id
				if props.on_card then
					props.on_card({ id = id, x = box.x or 0, y = box.y or 0, w = box.width or 0, h = box.height or 0 })
				end
			end
			if shown ~= nil or ui.now() - gone_at < WARM then
				show_now()
			else
				waiting = id
				cancel = ui.after(DWELL, show_now)
			end
		end
		local function leave(id: string)
			if waiting == id then
				hide()
			elseif shown == id then
				hide()
			end
		end
		ui.effect(function()
			list_offset:get()
			session_renaming:get()
			hide(true)
		end)
		card = { hide = hide, rest = rest, leave = leave }
	end

	local function session_row(s: Session, by: Organize, place: Place?): Node
		local in_flyout = place ~= nil and place.wide == true
		local list_now = if place then place.list_now else nil
		local list_by = if place then place.by_now else nil
		local on_shelf = ui.computed(function(): boolean
			return (if list_now then list_now() elseif place then place.list else nil) == "archived"
		end)
		local by_here = ui.computed(function(): Organize
			return if list_by then list_by() else by
		end)
		local on_pick = if place then place.on_pick else nil
		local hovered = ui.use_state(false)
		local function jump(): number?
			if in_flyout or not hinting() or on_shelf:get() then
				return nil
			end
			return slots:get()[s.id]
		end
		local card_ref = ui.ref()
		if not in_flyout then
			local was = false
			ui.effect(function()
				local on = hovered:get() and not railed()
				if on and not was then
					card.rest(s.id, card_ref)
				elseif was and not on then
					card.leave(s.id)
				end
				was = on
			end)
			ui.on_cleanup(function()
				card.leave(s.id)
			end)
		end
		local cur = now_of(s)
		local function second_line(): boolean
			return not compact:get() and detail(cur(), by_here:get()) ~= ""
		end
		local second = SessionRow.second_line(function(): string
			return detail(cur(), by_here:get())
		end, function(): boolean
			return details.branch:get() and cur().branch ~= nil
		end, second_line, fades)
		local function is_open(): boolean
			return selected:get() == s.id or in_split(s.id)
		end
		local function markable(): boolean
			return mark.state ~= nil and not in_flyout and not on_shelf:get()
		end
		local function picked(): boolean
			return markable() and mark.is(s.id)
		end
		local function strong(): boolean
			return cur().status ~= nil or is_open() or picked()
		end
		local function editing(): boolean
			return not in_flyout and session_renaming:get() == s.id
		end
		local draft = ui.use_state(s.title)
		local function rename_done(keep: boolean)
			if session_renaming:peek() ~= s.id then
				return
			end
			session_renaming:set(nil)
			local v = string.match(draft:peek(), "^%s*(.-)%s*$") or ""
			if keep and v ~= "" and v ~= cur().title and props.on_rename then
				props.on_rename(s.id, v)
			end
		end
		local title: Node = ui.show(
			editing,
			ui.input(bare_input({
				value = draft,
				label = locale.t("ds.sidebar.session_name"),
				placeholder = locale.t("ds.sidebar.session_name"),
				grow = 1,
				min_w = 0,
				h = RENAME_H,
				text_size = "$font.size.md",
				weight = "$font.weight.medium",
				color = "$text.primary",
				select_on_focus = true,
				on_key = function(e): boolean
					if e.key == "Enter" then
						rename_done(true)
						return true
					elseif e.key == "Escape" then
						rename_done(false)
						return true
					end
					return false
				end,
				on_blur = function()
					rename_done(true)
				end,
				on_mount = function(el)
					draft:set(cur().title)
					if el:focus() then
						return
					end
					local tries = 0
					local function take()
						if session_renaming:peek() ~= s.id then
							return
						end
						tries += 1
						if not el:focus() and tries < 10 then
							ui.after(16, take)
						end
					end
					ui.after(16, take)
				end,
			})),
			label(function(): string
				return cur().title
			end, strong, nil)
		)
		local function tiled(): string?
			if not details.project_icon:get() or SessionRow.groups_by(by_here:get(), "project") then
				return nil
			end
			local p = project_of(s.id)
			return if p then p.id else nil
		end
		title = ui.row {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.tight",
			items = "center",
			ui.show(function(): boolean
				return tiled() ~= nil
			end, function(): Node
				return ui.presence(tiled, function(_: string): Node
					local p = project_of(s.id)
					if not p then
						return ui.div {}
					end
					if p.icon then
						return Tile { inside = Icon { name = p.icon, size = "micro" }, size = 16 }
					end
					local hue, src, emoji = look(p)
					return Tile { label = p.name, hue = hue, src = src, emoji = emoji, size = 16, project = p.id }
				end, { shrink = 0, y = OPTICAL })
			end),
			title,
		}
		local crew = s.crew
		local crew_dot = props.orchestration and props.orchestration.Dot
		title = ui.row {
			class = "session-title",
			grow = 1,
			min_w = 0,
			items = "center",
			gap = if crew then "$zeron.space.tight" else nil,
			title,
			if crew and crew_dot
				then ui.div {
					class = "session-crew",
					shrink = 0,
					p = 3,
					role = "img",
					label = locale.s("ds.sidebar.crew_of", { name = crew.name }),
					tooltip = locale.s("ds.sidebar.crew_of", { name = crew.name }),
					crew_dot { hue = crew.hue, size = 6 },
				}
				else nil,
		}
		local body = row {
			class = "session-row",
			provide = { session = s.id },
			ref = card_ref,
			on_press = if in_flyout
				then nil
				else function(e: PointerEvent)
					card.hide(true)
					if e.clicks == 2 and not e.shift and props.on_rename then
						ui.after(0, function()
							session_renaming:set(s.id)
						end)
					end
				end,
			name = function(): string
				return cur().title
			end,
			h = function(): number
				return session_h(cur(), by_here:get())
			end,
			indent = if place and place.tree_of
				then function(): number
					local t = (place.tree_of :: () -> Tree?)()
					return if t then gutter(t) else 0
				end
				elseif place and place.tree then function(): number
					return gutter(place.tree :: Tree)
				end
				else nil,
			leads = function(): boolean
				return details.harness:get()
			end,
			wide = in_flyout,
			hovered = hovered,
			lead = if in_flyout then agent(s, strong, cur) else session_glyph(s, strong, cur),
			words = ui.column {
				w_full = true,
				gap = "$zeron.space.hair",
				line(
					title,
					if s.pr then ui.show(details.pr, pr_badge(s.pr)) else nil,
					subagents_pill(function(): number
						return cur().subagents or 0
					end),
					SessionRow.Corner {
						cur = cur,
						hovered = hovered,
						jump = jump,
						action = ui.show(
							function(): boolean
								return on_shelf:get()
							end,
							function(): Node
								return corner("ds.sidebar.unarchive", "inbox", function()
									if props.on_unarchive then
										props.on_unarchive(s.id)
									end
								end)
							end,
							function(): Node
								return corner("ds.sidebar.archive", "archive-minimalistic", function()
									if props.on_archive then
										props.on_archive(s.id)
									end
								end)
							end
						),
					}
				),
				-- Pulled up under the title: the line's own inset is the row's.
				ui.div { mt = control.PULL.row_under_title, second },
			},
			selected = function(): boolean
				if markable() and mark.any() then
					return picked()
				end
				return is_open()
			end,
			current = if mark.state and not in_flyout then is_open else nil,
			on_click = function(e: ClickEvent)
				if markable() and e.shift then
					mark.through(s.id)
					return
				end
				mark.clear()
				selected:set(s.id)
				if on_pick then
					on_pick()
				end
			end,
		}
		if props.menu then
			local menu, menu_many = props.menu, props.menu_many
			body = ContextMenu {
				label = locale.t("ds.sidebar.session_actions"),
				ring = "$radius.md",
				w_full = true,
				shrink = 0,
				items = function()
					if markable() and mark.state and menu_many then
						local all = mark.state:peek()
						if all[s.id] then
							local ids: { string } = {}
							for _, id in mark.pickable do
								if all[id] then
									table.insert(ids, id)
								end
							end
							if #ids > 1 then
								return menu_many(ids)
							end
						else
							mark.clear()
						end
					end
					return menu(s.id)
				end,
				body,
			}
		end
		local tree = if place then place.tree else nil
		local tree_of: (() -> Tree?)? = if place then place.tree_of else nil
		if tree_of == nil and tree then
			local fixed = tree :: Tree
			tree_of = function(): Tree?
				return fixed
			end
		end
		if tree_of then
			body = on_tree(body, tree_of :: () -> Tree?)
		end
		local list = if place then place.list else nil
		if not list then
			return body
		end
		local at = (place :: Place).at
		local function dragged(): boolean
			local d = dnd.drag:get()
			return d ~= nil and d.id == s.id
		end
		local row_ref = ui.ref()
		return ui.div {
			ref = row_ref,
			w_full = true,
			shrink = 0,
			opacity = function(): number
				return if dragged() then 0 else 1
			end,
			on_press = function(e)
				dnd.grab_dy = e.local_y
			end,
			on_drag = function(): any
				if on_shelf:peek() then
					return nil
				end
				local from = if list_now then list_now() else list :: string
				dnd.start({ id = s.id, list = from, index = if at then at() else 1, h = session_h(cur(), by_here:peek()) + list_gap() })
				split_dragging:set(true)
				return { session = s.id }
			end,
			drag_preview = function()
				local r = row_ref:peek()
				local card: ContainerProps = {
					w = if r and r.width then r.width else room_now() - PAD * 2,
					h = session_h(cur(), by_here:peek()),
					items = "start",
					rounded = "$radius.md",
					ui.div {
						w = slot_h(),
						h = slot_h(),
						shrink = 0,
						items = "center",
						justify = "center",
						color = "$text.secondary",
						agent(s, function(): boolean
							return true
						end, cur),
					},
					line(label(cur().title)),
				}
				if props.flat then
					Glass.style(card, "menu")
				else
					card.bg = "$background"
					card.shadow = "$shadow.sm"
				end
				return ui.row(card)
			end,
			on_drag_end = function()
				split_dragging:set(false)
				dnd.stop()
			end,
			body,
		}
	end

	local function fly(title: string | () -> string, sessions: Sessions, by: Organize, open: State<boolean>, anchor: Node): Node
		local offset = ui.use_state(0)
		return ui.popover(Glass.style({
			open = open,
			anchor = anchor,
			label = title,
			placement = { side = "right", align = "start", offset = PAD + 4 },
			w = WIDE - PAD * 2 + 8 + 2,
			p = "$space.1",
			gap = "$zeron.list.gap",
			rounded = "$radius.lg",
			build = function()
				local function close()
					open:set(false)
				end
				type Laid = { ids: { string }, heights: { number }, total: number }
				local laid = ui.computed(function(): Laid
					local list = listed(sessions)
					local ids: { string } = {}
					local heights: { number } = {}
					local out: Laid = { ids = ids, heights = heights, total = 0 }
					for i, s in list do
						local h = session_h(s, by) + (if i < #list then list_gap() else 0)
						out.ids[i], out.heights[i] = s.id, h
						out.total += h
					end
					return out
				end)
				local function over(): boolean
					return laid:get().total > FLY_ROOM
				end
				return ui.column {
					w_full = true,
					gap = "$zeron.list.gap",
					Menu.Heading { if type(title) == "function" then title() else title },
					ui.list {
						w_full = true,
						h = function(): number
							return math.min(laid:get().total, FLY_ROOM)
						end,
						offset = offset,
						heights = function(): { number }
							return laid:get().heights
						end,
						overscroll = "contain",
						key = function(i: number): string
							return laid:peek().ids[i]
						end,
						row = function(id: string): Node
							local s = index:peek().by_id[id]
							if not s then
								return ui.div {}
							end
							return session_row(s, by, { wide = true, on_pick = close })
						end,
						fade = function(): { number }
							return if over() then { 12, 12 } else { 0, 0 }
						end,
						fade_overflow = over,
					},
				}
			end,
		}, "menu"))
	end

	local function holds(sessions: Sessions): boolean
		local id = selected:get()
		for _, s in listed(sessions) do
			if s.id == id then
				return true
			end
		end
		return false
	end

	local function section(title: Message, open: State<boolean>?, count: (() -> number)?): Node
		local foldable = open ~= nil
		return ui.div(folds({
			class = "section-header",
			w_full = true,
			relative = true,
			SessionRow.Section {
				title = title,
				open = if foldable then function(): boolean
					return (open :: State<boolean>):get()
				end else nil,
				count = count,
				on_toggle = if foldable
					then function()
						(open :: State<boolean>):set(not (open :: State<boolean>):peek())
					end
					else nil,
				frame = {
					absolute = true,
					left = 0,
					top = 0,
					w = function(): number
						return room() - PAD * 2
					end,
					pointer_events = function()
						return if collapsed:get() then "none" else "auto"
					end,
				},
				wrap = function(row: ContainerProps): ContainerProps
					return fades(row, function(): boolean
						return not railed()
					end)
				end,
			},
		}, function(): boolean
			return not railed()
		end, function(): number
			return TITLE
		end, 8, false))
	end

	local function ordered(sessions: { Session }, placed: { [string]: string }): { Session }
		local order: { [string]: number } = {}
		local ages: { [string]: number } = {}
		local sorted: { Session } = {}
		local made = sort:peek() == "created"
		local now = os.time()
		for i, s in sessions do
			if not placed[s.id] then
				order[s.id] = i
				ages[s.id] = age_at(s, made, now)
				table.insert(sorted, s)
			end
		end
		if #sorted > 1 then
			table.sort(sorted, function(a: Session, b: Session): boolean
				local x, y = ages[a.id], ages[b.id]
				if x ~= y then
					return x < y
				end
				return order[a.id] < order[b.id]
			end)
		end
		return sorted
	end
	local function by_recency(groups: { Group }): { Group }
		local made = sort:peek() == "created"
		local now = os.time()
		local rank: { [Group]: number } = {}
		local newest: { [Group]: number } = {}
		for i, g in groups do
			rank[g] = i
			local first = listed(g.sessions)[1]
			newest[g] = if first then age_at(first, made, now) else math.huge
		end
		if #groups > 1 then
			table.sort(groups, function(a: Group, b: Group): boolean
				if newest[a] ~= newest[b] then
					return newest[a] < newest[b]
				end
				return rank[a] < rank[b]
			end)
		end
		return groups
	end
	local function groups_of(by: Organize, placed: { [string]: string }): ({ Group }, string)
		local ix = index:get()
		local everything, devices = ix.everything, ix.devices
		local levels = SessionRow.levels(by)
		local function level_groups(level: string, subset_list: { Session }?, prefix: string, outer: Group?): { Group }
			local outer_device = if outer and outer.device and outer.device ~= UNKNOWN then outer.device else nil
			local groups: { Group } = {}
			if level == "project" then
				local by_proj: { [string]: { Session } }? = nil
				if subset_list ~= nil then
					local map: { [string]: { Session } } = {}
					for _, s in subset_list do
						local p = ix.project_of[s.id]
						if p then
							local bucket = map[p.id]
							if not bucket then
								bucket = {}
								map[p.id] = bucket
							end
							table.insert(bucket, s)
						end
					end
					by_proj = map
				end
				for _, p in ix.projects do
					local own: { Session }
					if by_proj ~= nil then
						local mine = by_proj[p.id]
						if not mine or #mine == 0 then
							continue
						end
						own = mine
					else
						own = ordered(p.sessions, placed)
					end
					table.insert(groups, {
						key = `{prefix}project:{p.id}`,
						name = p.name,
						sessions = own,
						new_in = true,
						project = p.id,
						device = outer_device,
						empty = if subset_list == nil and p.empty == true and #p.sessions == 0 then true else nil,
						unused = if subset_list == nil and p.unused == true and #p.sessions == 0 then true else nil,
						shows_tile = function(): boolean
							return details.project_icon:get()
						end,
						tile = function(hidden: () -> boolean, live: Sessions?): Node
							if p.icon then
								return group_tile(QUIET, Icon { name = p.icon, size = "xs" }, live or own, hidden)
							end
							local hue, src, emoji = look(p)
							return group_tile(
								function(): string?
									return hue() or "gray"
								end,
								tile_letter(Text, props.flat, string.upper(string.sub(p.name, 1, 1))),
								live or own,
								hidden,
								src,
								emoji,
								p.id
							)
						end,
					})
				end
			else
				local by_dev: { [string]: { Session } } = {}
				local source = if subset_list ~= nil then subset_list else everything
				for _, s in source do
					local dev = s.device or UNKNOWN
					local bucket = by_dev[dev]
					if not bucket then
						bucket = {}
						by_dev[dev] = bucket
					end
					table.insert(bucket, s)
				end
				for _, d in devices do
					local raw = by_dev[d]
					local on: { Session }
					if subset_list ~= nil then
						if not raw or #raw == 0 then
							continue
						end
						on = raw
					else
						on = if raw then ordered(raw, placed) else {}
					end
					local in_project = outer ~= nil and outer.project ~= nil and d ~= UNKNOWN
					table.insert(groups, {
						key = `{prefix}device:{d}`,
						name = d,
						device = d,
						new_in = if in_project then true else nil,
						project = if in_project then (outer :: Group).project else nil,
						project_name = if in_project then (outer :: Group).name :: string else nil,
						sessions = on,
						tile = function(hidden: () -> boolean, live: Sessions?): Node
							return group_tile(QUIET, Icon { name = if d == ix.here then "laptop" else "remote-server", size = "xs" }, live or on, hidden)
						end,
					})
				end
			end
			return by_recency(groups)
		end
		if #levels > 0 then
			local groups = level_groups(levels[1], nil, "")
			if levels[2] then
				for _, g in groups do
					g.children = level_groups(levels[2], listed(g.sessions), `{g.key}/`, g)
				end
			end
			return groups, if levels[1] == "project" then "ds.sidebar.projects" else "ds.sidebar.devices"
		end
		local groups: { Group } = {}
		local all = ordered(everything, placed)
		table.insert(groups, {
			key = "all",
			name = "Sessions",
			sessions = all,
			tile = function(hidden: () -> boolean, live: Sessions?): Node
				return group_tile(QUIET, Icon { name = "list", size = "xs" }, live or all, hidden)
			end,
		})
		return groups, "ds.sidebar.sessions"
	end
	local opened: { [string]: State<boolean> } = setmetatable({}, {
		__index = function(t: any, key: string): any
			local st = {
				get = function(_): boolean
					return not folded:get()[`group:{key}`]
				end,
				peek = function(_): boolean
					return not folded:peek()[`group:{key}`]
				end,
				set = function(_, on: boolean)
					local f = table.clone(folded:peek())
					f[`group:{key}`] = if on then nil else true
					folded:set(f)
				end,
			}
			rawset(t, key, st)
			return st
		end,
	}) :: any

	local function new_corner(g: Group, now: () -> Group): Node
		local project_name = g.project_name or g.name :: string
		local key, args = "ds.sidebar.new_chat_in", { name = project_name } :: { [string]: any }
		if g.device then
			key, args = "ds.sidebar.new_chat_in_on", { name = project_name, device = g.device }
		end
		return corner(key, "plus", function()
			if props.on_new then
				local cur = now()
				props.on_new(cur.project, cur.device)
			end
		end, args)
	end

	local function group(g: Group, by: Organize): (Node, () -> number)
		local given = g.name
		local function name(): string
			return named(g.key, if type(given) == "function" then given() else given)
		end
		local open = opened[g.key]
		local function hidden(): boolean
			return railed() or not open:get()
		end
		local hovered = ui.use_state(false)
		local flyout_open = flyout.state(hovered)
		local function n(): string
			return tostring(#listed(g.sessions))
		end
		local header = row {
			class = "section-header",
			provide = if g.project then { project = g.project } else nil,
			name = name,
			hovered = hovered,
			lead = g.tile(hidden, g.sessions),
			leads = if railed() then nil else g.shows_tile,
			words = line(
				FadeText {
					name,
					style = "body_strong",
					grow = 1,
					color = "$text.primary",
				},
				ui.row {
					shrink = 0,
					items = "center",
					ui.show(function(): boolean
						return not open:get() and (not hovered:get() or not g.new_in)
					end, hint(n)),
					if g.new_in
						then ui.show(
							hovered,
							new_corner(g, function(): Group
								return g
							end)
						)
						else nil,
				}
			),
			selected = function(): boolean
				return railed() and holds(g.sessions)
			end,
			on_click = function()
				if railed() then
					flyout.toggle(flyout_open)
				else
					open:set(not open:peek())
				end
			end,
		}
		local anchor = ui.div {
			w = if railed() then im.control else slot_h(),
			h = if railed() then im.control else slot_h(),
			pointer_events = "none",
		}
		local function tall(): number
			return slot_h()
		end
		return ui.column {
			w_full = true,
			gap = 0,
			shrink = 0,
			relative = true,
			header,
			ui.div {
				absolute = true,
				left = 0,
				top = 0,
				pointer_events = "none",
				fly(name, g.sessions, by, flyout_open, anchor),
			},
		}, tall
	end

	local function capabilities_row(): Node?
		local c = props.capabilities
		if not c then
			return nil
		end
		return row {
			name = function(): string
				return locale.s("ds.sidebar.capabilities")
			end,
			class = "capabilities-row",
			lead = Icon { name = "plug-circle", size = "md" },
			words = line(label(function(): string
				return locale.s("ds.sidebar.capabilities")
			end)),
			selected = c.selected,
			on_click = function(_: ClickEvent)
				if c.on_click then
					c.on_click()
				end
			end,
		}
	end
	local function orchestration_shown(): boolean
		local o = props.orchestration
		return o ~= nil and (o.on == nil or o.on())
	end

	local function orchestration_rows(o: Orchestration): Node
		local Dot: (props: any) -> Node = o.Dot or function(_: any): Node
			return ui.div {}
		end
		local list: any = o.list
		if type(list) == "function" then
			list = ui.computed(list)
		elseif type(list) ~= "table" or (list :: any).get == nil then
			local plain = list or {}
			list = ui.computed(function(): { OrchRow }
				return plain
			end)
		end
		local orch_open = opened["::orchestrators"]
		local function any_listed(): boolean
			return #((list :: any):get() :: { OrchRow }) > 0
		end
		local function count_pill(n: () -> number, class: string): Node
			return ui.show(function(): boolean
				return n() > 0
			end, ui.div { class = class, shrink = 0, badge.Count { n = n, tone = "accent" } })
		end
		local control_row: Node? = nil
		local c = o.control
		if c then
			local cn = c.count
			local lead: Node = if railed()
				then ui.div {
					relative = true,
					Icon { name = "monitor", size = "md" },
					ui.show(function(): boolean
						return cn() > 0
					end, ui.div { absolute = true, right = control.DOT_OUTSET, top = control.DOT_OUTSET, badge.Dot { tone = "accent", size = 7 } }),
				}
				else Icon { name = "monitor", size = "md" }
			control_row = row {
				name = function(): string
					return locale.s("ds.sidebar.control_room")
				end,
				class = "control-room-row",
				lead = lead,
				words = line(label(function(): string
					return locale.s("ds.sidebar.control_room")
				end), count_pill(cn, "control-room-count")),
				selected = c.selected,
				on_click = c.on_click,
			}
		end
		local function orch_row(now: State<OrchRow>): Node
			local function cur(): OrchRow
				return now:get()
			end
			local function paused(): boolean
				return cur().paused == true
			end
			local function archived(): boolean
				return cur().archived == true
			end
			local function quiet(): boolean
				return paused() or archived()
			end
			local function counts(): string
				local r = cur()
				return if r.total > 0 then `{r.working}/{r.total}` else ""
			end
			local pause_mark = ui.row {
				class = "orchestrator-paused",
				shrink = 0,
				gap = "$zeron.space.hair",
				items = "center",
				label = locale.t("ds.sidebar.paused"),
				role = "img",
				ui.div { w = 2, h = 8, rounded = "$radius.full", bg = "$text.tertiary" },
				ui.div { w = 2, h = 8, rounded = "$radius.full", bg = "$text.tertiary" },
			}
			local body = row {
				name = function(): string
					return cur().name
				end,
				class = "orchestrator-row",
				provide = { orchestrator = now:peek().id },
				lead = Dot {
					hue = function(): number?
						return cur().hue
					end,
					size = 8,
					-- (A face in a project tile's box, so its edges and
					-- its gap to the name are a project's.)
					w = 18,
					pulse = function(): boolean
						return cur().working > 0 and not quiet()
					end,
					-- (Zimmer's faces show what it's doing.)
					state = function(): string
						return face_of(cur())
					end,
				},
				words = line(
					label(function(): string
						return cur().name
					end, function(): boolean
						return not quiet()
					end, nil, "orchestrator-name", "$text.tertiary"),
					ui.show(function(): boolean
						return paused() and not archived()
					end, pause_mark),
					ui.show(archived, ui.div {
						class = "orchestrator-archived",
						shrink = 0,
						color = "$text.tertiary",
						label = locale.t("ds.sidebar.archived_orchestrator"),
						role = "img",
						Icon { name = "archive-minimalistic", size = "xs" },
					}),
					ui.show(function(): boolean
						return not quiet() and counts() ~= ""
					end, ui.div { class = "orchestrator-crew", shrink = 0, hint(counts) }),
					count_pill(function(): number
						return cur().needs
					end, "orchestrator-needs")
				),
				selected = function(): boolean
					return o.selected ~= nil and o.selected(cur().id)
				end,
				on_click = function()
					if o.on_open then
						o.on_open(now:peek().id)
					end
				end,
			}
			local menu = o.menu
			if menu then
				body = ContextMenu {
					label = locale.t("ds.sidebar.bot_actions"),
					ring = "$radius.md",
					w_full = true,
					shrink = 0,
					items = function()
						return menu(now:peek().id)
					end,
					body,
				}
			end
			return body
		end
		local rows = ui.each(list, function(_: any, _i: number, now: State<OrchRow>): Node
			return orch_row(now)
		end, {
			key = function(r: OrchRow): string
				return r.id
			end,
		})
		-- A tile of the grid: its face alone, large, saying what it does;
		-- its name on hover (and to assistive technology), what waits on
		-- it a count at its corner.
		-- The grid's columns now: none (a list) up to three, then two to four.
		local function cols(): number
			return orch_hue.grid_cols(#((list :: any):get() :: { OrchRow }), orch_view:get())
		end
		local function orch_tile(now: State<OrchRow>, n: number): Node
			local function tile_w(): number
				return (room() - PAD * 2 - GRID_GAP * (n - 1)) / n
			end
			local function cur(): OrchRow
				return now:get()
			end
			local function quiet(): boolean
				return cur().paused == true or cur().archived == true
			end
			local function selected(): boolean
				return o.selected ~= nil and o.selected(cur().id)
			end
			local body = ui.button {
				class = "orchestrator-tile",
				label = function(): string
					return cur().name
				end,
				-- (In the tooltips' frame: a bare text node would float unframed.)
				tooltip = Tooltip { function(): string
					return cur().name
				end },
				relative = true,
				w = tile_w,
				h = tile_w,
				shrink = 0,
				px = 0,
				py = 0,
				items = "center",
				justify = "center",
				rounded = "$radius.lg",
				bg = function(): string
					return if selected() then "$zeron.menu.selected" else "transparent"
				end,
				hover = control.wash(),
				active = { bg = "$pressed" },
				focus = control.ring_inset,
				cursor = "pointer",
				on_click = function()
					if o.on_open then
						o.on_open(now:peek().id)
					end
				end,
				Dot {
					hue = function(): number?
						return cur().hue
					end,
					size = 8,
					w = orch_hue.GRID_FACE[n] or 42,
					pulse = function(): boolean
						return cur().working > 0 and not quiet()
					end,
					state = function(): string
						return face_of(cur())
					end,
				},
				-- (What needs you shows as its face's sign, a question on its corner: no count
				-- beside it. The Control room's row counts.)
			}
			local menu = o.menu
			if menu then
				body = ContextMenu {
					label = locale.t("ds.sidebar.bot_actions"),
					ring = "$radius.lg",
					shrink = 0,
					items = function()
						return menu(now:peek().id)
					end,
					body,
				}
			end
			return body
		end
		-- (Rebuilt when its columns change: a tile's face has one size.)
		local grid = if railed()
			then nil
			else ui.presence(function(): string
				return tostring(cols())
			end, function(key: string): Node
				local n = math.max(tonumber(key) or 4, 2)
				return ui.each(list, function(_: any, _i: number, now: State<OrchRow>): Node
					return orch_tile(now, n)
				end, {
					key = function(r: OrchRow): string
						return r.id
					end,
					w = function(): number
						return room() - PAD * 2
					end,
					direction = "row",
					flex_wrap = true,
					gap = GRID_GAP,
				})
			end)
		local function gridded(): boolean
			return cols() > 0
		end
		local hovered = ui.use_state(false)
		local title = if railed()
			then nil
			else ui.row {
				class = "orchestrators-header",
				w = function(): number
					return room() - PAD * 2
				end,
				h = TITLE,
				shrink = 0,
				mt = "$space.2",
				pl = "$space.2",
				pr = "$space.1",
				gap = "$space.1",
				items = "center",
				color = "$text.tertiary",
				cursor = "pointer",
				hover = { color = "$text.secondary" },
				label = locale.t("ds.sidebar.bots"),
				on_hover = function(inside: boolean)
					hovered:set(inside)
				end,
				on_click = function()
					orch_open:set(not orch_open:peek())
				end,
				Text {
					locale.t("ds.sidebar.bots"),
					style = "label",
					tone = "inherit",
					grow = 1,
				},
				if o.on_new then ui.div { class = "orchestrators-new", corner("ds.sidebar.new_bot", "plus", o.on_new) } else nil,
			}
		local first = if railed() or not o.on_new
			then nil
			else ui.show(
				function(): boolean
					return not any_listed()
				end,
				row {
					name = function(): string
						return locale.s("ds.sidebar.new_bot")
					end,
					class = "orchestrators-first",
					lead = ui.div { color = "$text.tertiary", Icon { name = "plus", size = "md" } },
					words = line(label(function(): string
						return locale.s("ds.sidebar.new_bot")
					end, function(): boolean
						return false
					end, nil, nil, "$text.tertiary")),
					on_click = o.on_new,
				}
			)
		return ui.column {
			id = if is_island then nil else "sidebar-orchestration",
			w_full = true,
			gap = "$zeron.list.gap",
			shrink = 0,
			-- (Capabilities first: everyone's, then what the bots are doing.)
			capabilities_row(),
			control_row,
			ui.show(
				function(): boolean
					if o.shown and not o.shown() then
						return false
					end
					return not railed() or any_listed()
				end,
				ui.column {
					class = "orchestrators-section",
					w_full = true,
					gap = "$zeron.list.gap",
					shrink = 0,
					title,
					if railed()
						then rows
						else ui.show(function(): boolean
							return orch_open:get()
						end, ui.column {
							w_full = true,
							gap = "$zeron.list.gap",
							shrink = 0,
							ui.show(function(): boolean
								return not gridded()
							end, rows),
							ui.show(gridded, ui.div { w_full = true, grid }),
							first,
						}),
				}
			),
		}
	end

	local top = ui.column {
		hook = if is_island then "rail.actions" else "sidebar.actions",
		id = if is_island then nil else "sidebar-actions",
		w_full = true,
		gap = "$zeron.list.gap",
		shrink = 0,
		row {
			name = function(): string
				return locale.s("ds.sidebar.new_chat")
			end,
			lead = Icon { name = "plus", size = "md" },
			words = line(label(function(): string
				return locale.s("ds.sidebar.new_chat")
			end), Kbd { keys = "cmd+n", tone = "quiet" }),
			on_click = function()
				if props.on_new then
					props.on_new(nil)
				end
			end,
		},
		row {
			name = function(): string
				return locale.s("ds.sidebar.search")
			end,
			lead = Icon { name = "search", size = "md" },
			words = line(label(function(): string
				return locale.s("ds.sidebar.search")
			end), Kbd { keys = "cmd+k", tone = "quiet" }),
			on_click = props.on_search,
		},
		if props.pages
			then ui.each(props.pages, function(_: any, _i: number, now: State<any>): Node
				local function title(): string
					return now:get().title or ""
				end
				return row {
					name = title,
					class = "plugin-page-row",
					lead = ui.presence(function(): string
						return now:get().icon or "widget"
					end, function(icon: string): Node
						return Icon { name = icon :: any, size = "md" }
					end),
					words = line(label(title)),
					on_click = function()
						if props.on_page then
							props.on_page(now:peek())
						end
					end,
				}
			end, {
				key = function(p: any): string
					return `{p.plugin}/{p.id}`
				end,
				w_full = true,
				gap = "$zeron.list.gap",
			})
			else nil,
		-- (Built once it shows: off, nothing of it made.)
		if props.orchestration
			then (if props.orchestration.on
				then ui.show(props.orchestration.on, function(): Node
					return orchestration_rows(props.orchestration :: Orchestration)
				end)
				else orchestration_rows(props.orchestration))
			else nil,
			-- (Without the Control room, Capabilities on its own.)
			if props.capabilities
				then ui.show(function(): boolean
					return not orchestration_shown()
				end, function(): Node
					return capabilities_row() :: Node
				end)
				else nil,
	}

	local function sessions_of(ids: { string }): { Session }
		local out: { Session } = {}
		local by_id = index:get().by_id
		for _, id in ids do
			local s = by_id[id]
			if s then
				table.insert(out, s)
			end
		end
		return out
	end
	local fold: any
	do
		local pins_open = opened["::pinned"]
		local archived_open = opened["::archived"]
		local activity_open = opened["::activity"]
		local function shelf_open(key: string): State<boolean>
			local k = `::shelf:{key}`
			return {
				get = function(_): boolean
					return folded:get()[k] == true
				end,
				peek = function(_): boolean
					return folded:peek()[k] == true
				end,
				set = function(_, on: boolean)
					local f = table.clone(folded:peek())
					f[k] = if on then true else nil
					folded:set(f)
				end,
			} :: any
		end
		local shelf_shown = ui.use_state(SHELF_FIRST)
		local groups_open = opened["::groups"]
		local empties_open: State<boolean> = {
			get = function(_): boolean
				return folded:get()[EMPTIES] == true
			end,
			peek = function(_): boolean
				return folded:peek()[EMPTIES] == true
			end,
			set = function(_, on: boolean)
				local f = table.clone(folded:peek())
				f[EMPTIES] = if on then true else nil
				folded:set(f)
			end,
		} :: any
		local function empties_shown(): boolean
			local st = (details :: any).empty_projects :: State<boolean>?
			return st == nil or st:get()
		end
		local clock = ui.use_state(0)
		local moving: { Anim } = {}
		local ticking: any = nil
		local function settle()
			local t = clock:peek()
			local left: { Anim } = {}
			local arrived: { Anim } = {}
			for _, a in moving do
				-- (Its end not a number (a place measured as NaN or inf), or long
				-- past any motion's: done, so the clock can stop: left in, it
				-- ran every frame for good, every row's height and ink again.)
				local ends = a.at + a.delay + a.dur
				if t >= ends or ends ~= ends or ends - a.at > MOTION_MAX or t - a.at > MOTION_MAX then
					table.insert(arrived, a)
				else
					table.insert(left, a)
				end
			end
			moving = left
			for _, a in arrived do
				if a.on_done then
					a.on_done()
				end
			end
			if #moving == 0 and ticking then
				ticking:cancel()
				ticking = nil
			end
		end
		local function anim(a: Anim?, to: number, dur: number, delay: number?, on_done: (() -> ())?): Anim
			if motion.reduced_now() then
				dur, delay = 0, 0
			end
			local t = clock:peek()
			local n: Anim = { from = if a then value(a, t) else to, to = to, at = t, dur = dur, delay = delay or 0, on_done = on_done }
			table.insert(moving, n)
			if not ticking then
				ticking = anime.animate(clock, {
					value = clock:peek() + 1e7,
					duration = 1e7,
					ease = "linear",
					onUpdate = settle,
				})
			end
			return n
		end
		local shape = ui.use_state(0)
		local folds_by: { [string]: Fold } = {}
		local function fold_of(key: string, is_open: () -> boolean, write: (boolean) -> (), together: boolean?, dur: number?): Fold
			local f = folds_by[key]
			if not f then
				local on = is_open()
				f = { key = key, is_open = is_open, write = write, h = still(if on then 1 else 0), o = still(if on then 1 else 0), present = on, together = together == true, dur = dur }
				folds_by[key] = f
			end
			return f
		end
		local function fold_set(f: Fold, on: boolean)
			f.write(on)
			shape:set(shape:peek() + 1)
			local open, close = f.dur or OPEN, f.dur or CLOSE
			if on then
				f.present = true
				f.h = anim(f.h, 1, open, 0, function()
					shape:set(shape:peek() + 1)
				end)
				f.o = anim(f.o, 1, if f.together then open else COME, if f.together then 0 else COME_AFTER)
				f.h.css = true
			else
				f.o = anim(f.o, 0, if f.together then close else GO)
				f.h = anim(f.h, 0, close, if f.together then 0 else CLOSE_AFTER, function()
					if not f.is_open() and f.present then
						f.present = false
					end
					shape:set(shape:peek() + 1)
				end)
				f.h.css = true
			end
		end
		ui.effect(function()
			local f = folded:get()
			for key, one in folds_by do
				local id = string.match(key, "^sec:(.*)$")
				if id and (one.h.to == 1) == (f[id] == true) then
					fold_set(one, not f[id])
				elseif key == "empties" and (one.h.to == 1) ~= (f[EMPTIES] == true) then
					fold_set(one, f[EMPTIES] == true)
				end
			end
		end)
		fold = {
			clock = clock,
			shape = shape,
			shelf_shown = shelf_shown,
			anim = anim,
			set = fold_set,
			pins_open = pins_open,
			archived_open = archived_open,
			activity_open = activity_open,
			groups_open = groups_open,
			empties_open = empties_open,
			shelf_open = shelf_open,
			empties_shown = empties_shown,
			pinned = function(): Fold
				return fold_of("pinned", function(): boolean
					return pins_open:peek()
				end, function(on: boolean)
					pins_open:set(on)
				end)
			end,
			archived = function(): Fold
				return fold_of("archived", function(): boolean
					return archived_open:peek()
				end, function(on: boolean)
					archived_open:set(on)
				end)
			end,
			groups = function(): Fold
				return fold_of("groups", function(): boolean
					return groups_open:peek()
				end, function(on: boolean)
					groups_open:set(on)
				end, true)
			end,
			empties = function(): Fold
				return fold_of("empties", function(): boolean
					return empties_open:peek()
				end, function(on: boolean)
					empties_open:set(on)
				end, true, FLY)
			end,
			activity = function(): Fold
				return fold_of("activity", function(): boolean
					return activity_open:peek()
				end, function(on: boolean)
					activity_open:set(on)
				end)
			end,
			shelf = function(key: string): Fold
				local st = shelf_open(key)
				return fold_of(`shelf:{key}`, function(): boolean
					return st:peek()
				end, function(on: boolean)
					st:set(on)
				end)
			end,
			group = function(key: string): Fold
				local st = opened[key]
				return fold_of(key, function(): boolean
					return st:peek()
				end, function(on: boolean)
					st:set(on)
				end)
			end,
			section = function(id: string): Fold
				return fold_of(`sec:{id}`, function(): boolean
					return not folded:peek()[id]
				end, function(on: boolean)
					local f = table.clone(folded:peek())
					f[id] = if on then nil else true
					folded:set(f)
				end)
			end,
			more = function(key: string): Fold
				return fold_of(`more:{key}`, function(): boolean
					return expanded:peek()[key] == true
				end, function(on: boolean)
					local e = table.clone(expanded:peek())
					e[key] = if on then true else nil
					expanded:set(e)
				end)
			end,
			switch = function(f: () -> Fold, st: State<boolean>): any
				return {
					get = function(): boolean
						return st:get()
					end,
					peek = function(): boolean
						return st:peek()
					end,
					set = function(_, on: boolean)
						fold_set(f(), on)
					end,
				}
			end,
		}
	end

	do
		local function gaps_changed()
			dnd.gaps_shape:set(dnd.gaps_shape:peek() + 1)
		end
		dnd.gaps_changed = gaps_changed
		dnd.set_over = function(o: Over?)
			local cur = dnd.over:peek()
			if (cur == nil and o == nil) or (cur and o and cur.list == o.list and cur.index == o.index) then
				return
			end
			dnd.over:set(o)
			local d = dnd.drag:peek()
			if not d then
				return
			end
			local keep: Gap? = nil
			for _, g in dnd.gaps do
				if o and g.list == o.list and g.index == o.index then
					keep = g
				elseif not g.closing then
					g.closing = true
					local gone = g
					g.a = fold.anim(g.a, 0, motion.d("fast"), 0, function()
						if gone.closing then
							local kept: { Gap } = {}
							for _, other in dnd.gaps do
								if other ~= gone then
									table.insert(kept, other)
								end
							end
							dnd.gaps = kept
							gaps_changed()
						end
					end)
				end
			end
			if o and o.list ~= "regular" then
				if keep then
					keep.closing = false
					keep.a = fold.anim(keep.a, 1, motion.d("fast"))
				else
					table.insert(dnd.gaps, { list = o.list, index = o.index, h = d.h, a = fold.anim(still(0), 1, motion.d("fast")), closing = false })
				end
			end
			dnd.leaving = fold.anim(dnd.leaving, if o then 1 else 0, motion.d("fast"))
			gaps_changed()
		end
		dnd.start = function(d: Drag)
			dnd.starting = d
			ui.after(0, function()
				if dnd.starting ~= d then
					return
				end
				dnd.starting = nil
				dnd.gaps = {}
				dnd.leaving = still(0)
				dnd.zone = {
					key = "drag-zone",
					is_open = function(): boolean
						return true
					end,
					write = function() end,
					h = fold.anim(still(0), 1, motion.d("fast")),
					o = fold.anim(still(0), 1, motion.d("fast")),
					present = true,
					together = true,
				}
				dnd.drag:set(d)
				gaps_changed()
			end)
		end
		dnd.stop = function()
			dnd.starting = nil
			dnd.gaps = {}
			dnd.zone = nil
			dnd.leaving = still(0)
			dnd.over:set(nil)
			dnd.drag:set(nil)
			dnd.drag_y = nil
			gaps_changed()
		end
	end

	local function build_shape(by: Organize, act: boolean?): Shape
		fold.shape:get()
		dnd.gaps_shape:get()
		local p = places:get()
		local d = dnd.drag:get()
		local placed = placed_in(p)
		local items: { Item } = {}
		local counts: { [string]: number } = {}
		local gap_after = list_gap()
		local function add(it: Item)
			table.insert(items, it)
		end
		local function gap_rows(list: string, index: number, chain: { Fold }, place: string)
			for _, g in dnd.gaps do
				if g.list == list and g.index == index then
					add({ kind = "gap", key = `gap:{list}:{index}`, place = place, chain = chain, gap = g, base = function(): number
						return 0
					end })
				end
			end
		end
		local keep = keep_active:get()
		local open_id = selected:get()
		local function peeks(s: Session): boolean
			return keep and s.status ~= nil
		end
		local function folding(outer: { Fold }, f: Fold): (s: Session) -> { Fold }?
			local inside = table.clone(outer)
			table.insert(inside, f)
			return function(s: Session): { Fold }?
				if peeks(s) then
					return outer
				end
				return if f.present then inside else nil
			end
		end
		local function sessions_rows(
			list: string,
			all: { Session },
			row_by: Organize,
			chain: { Fold },
			place: string,
			trunk: (() -> number)?,
			chain_of: ((s: Session) -> { Fold }?)?,
			tail: boolean?
		)
			local sessions: { Session } = {}
			local chains: { [string]: { Fold } } = {}
			for _, s in all do
				local c = if chain_of then chain_of(s) else chain
				if c then
					table.insert(sessions, s)
					chains[s.id] = c
				end
			end
			local j = 0
			local moving = d
			for i, s in sessions do
				local dragged = moving ~= nil and moving.id == s.id
				if not dragged then
					j += 1
					gap_rows(list, j, chain, place)
				end
				add({
					kind = "session",
					key = `s:{s.id}`,
					place = place,
					chain = chains[s.id],
					s = s,
					by = row_by,
					list = list,
					index = if dragged then j + 1 else j,
					last = i == #sessions and not tail,
					trunk = trunk,
					base = function(): number
						return session_h(s, row_by) + gap_after
					end,
				})
			end
			gap_rows(list, j + 1, chain, place)
			counts[list] = j
		end
		local function title_h(): number
			return TITLE + gap_after
		end
		local function room(chain: { Fold }, place: string, key: string)
			add({ kind = "room", key = `room:{key}`, place = place, chain = chain, base = function(): number
				return (ui.theme.get("zeron.space.hair") :: number)
			end })
		end
		local function drop_row(chain: { Fold }, place: string, text: string)
			add({ kind = "drop", key = `drop:{place}`, place = place, chain = chain, text = text, base = function(): number
				return 40 + gap_after
			end })
		end

		local function finish(): Shape
			local t = fold.clock:peek()
			local list_now = list_view:peek()
			local view = ((list_now and list_now.height) or 0) + 2 * slot_h()
			if view < 600 then
				view = 600
			end
			local seen: { [Fold]: boolean } = {}
			for _, it in items do
				for _, f in it.chain do
					seen[f] = true
				end
			end
			for f in seen do
				if t < f.h.at + f.h.delay + f.h.dur then
					local kept: { Item } = {}
					local run, inside, rest, rest_chain, rest_place = 0, false, 0, nil :: { Fold }?, nil :: string?
					local spans = 0
					local function stand_in()
						spans += 1
						local h = rest
						table.insert(kept, { kind = "rest", key = if spans == 1 then `rest:{f.key}` else `rest:{spans}:{f.key}`, place = rest_place :: string, chain = rest_chain :: { Fold }, base = function(): number
							return h
						end })
						inside, rest, rest_chain, rest_place = false, 0, nil, nil
					end
					for _, it in items do
						local holds = table.find(it.chain, f) ~= nil
						if holds and run >= view then
							rest += it.base()
							if not rest_chain then
								local upto: { Fold } = {}
								for _, c in it.chain do
									table.insert(upto, c)
									if c == f then
										break
									end
								end
								rest_chain = upto
								rest_place = it.place
							end
							inside = true
						else
							if inside and not holds then
								stand_in()
							end
							if holds then
								run += it.base()
							end
							table.insert(kept, it)
						end
					end
					if inside then
						stand_in()
					end
					items = kept
				end
			end
			local at: { [string]: number } = {}
			for i, it in items do
				at[it.key] = i
			end
			return { items = items, at = at, counts = counts }
		end

		local pins = sessions_of(p.pinned)
		local function zoned(chain: { Fold }, for_drag: boolean): { Fold }
			if for_drag and dnd.zone then
				local out = { dnd.zone :: Fold }
				for _, f in chain do
					table.insert(out, f)
				end
				return out
			end
			return chain
		end
		if #pins > 0 or d ~= nil then
			local f = fold.pinned()
			local for_drag = #pins == 0
			add({ kind = "title", key = "title:pinned", place = "pinned", chain = zoned({}, for_drag), title = "ds.sidebar.pinned", n = #pins, fold = fold.pinned, open = fold.pins_open, base = title_h })
			sessions_rows("pinned", pins, "none", { f }, "pinned", nil, folding({}, f))
			if f.present then
				if #pins == 0 then
					drop_row(zoned({ f }, for_drag), "pinned", "ds.sidebar.drop_to_pin")
				end
				room(zoned({ f }, for_drag), "pinned", "pinned")
			end
		end
		if act then
			local list: { Session } = {}
			local shelved: { [string]: { Session } } = { working = {}, asleep = {} }
			for _, s in index:get().everything do
				if placed[s.id] == "pinned" then
					continue
				end
				local on = if s.shelf then shelved[s.shelf] else nil
				table.insert(on or list, s)
			end
			local function ranked(all: { Session }): { Session }
				table.sort(all, function(a: Session, b: Session): boolean
					local x, y = a.rank or 0, b.rank or 0
					if x ~= y then
						return x > y
					end
					return a.id < b.id
				end)
				return all
			end
			local lf = fold.activity()
			add({ kind = "title", key = "title:activity", place = "regular", chain = {}, title = "ds.sidebar.activity", n = #list, fold = fold.activity, open = fold.activity_open, base = title_h })
			if lf.present then
				sessions_rows("activity", ranked(list), "none", { lf }, "regular")
			end
			local shelves = {
				{ key = "working", title = "ds.sidebar.working", sessions = ranked(shelved.working) },
				{ key = "asleep", title = "ds.sidebar.asleep", sessions = ranked(shelved.asleep) },
			}
			local stored: { Session } = if props.archived then follow(props.archived, {} :: { Session }) else {}
			if #shelved.working + #shelved.asleep + #stored > 0 then
				add({ kind = "spacer", key = "spacer", place = "regular", chain = {}, base = function(): number
					return 0
				end })
			end
			for _, one in shelves do
				if #one.sessions > 0 then
					local key = one.key
					local f = fold.shelf(key)
					add({ kind = "title", key = `title:{key}`, place = "regular", chain = {}, title = one.title, n = #one.sessions, fold = function(): Fold
						return fold.shelf(key)
					end, open = fold.shelf_open(key), base = title_h })
					if f.present then
						sessions_rows(key, one.sessions, "none", { f }, "regular")
					end
				end
			end
			if #stored > 0 then
				local af = fold.shelf("archived")
				add({ kind = "title", key = "title:archived", place = "archived", chain = {}, title = "ds.sidebar.archived", n = #stored, fold = function(): Fold
					return fold.shelf("archived")
				end, open = fold.shelf_open("archived"), base = title_h })
				if af.present then
					local n = math.min(#stored, fold.shelf_shown:get())
					sessions_rows("archived", { table.unpack(stored, 1, n) }, "none", { af }, "archived")
					if #stored > n then
						add({ kind = "more", key = "more:archived", place = "archived", chain = { af }, n = #stored - n, base = function(): number
							return slot_h() + gap_after
						end })
					end
				end
			end
			return finish()
		end
		local narrow = props.narrowed ~= nil and props.narrowed()
		for _, sec in p.sections do
			local own = sessions_of(sec.sessions)
			if narrow and #own == 0 and d == nil then
				continue
			end
			local for_drag = narrow and #own == 0
			local f = fold.section(sec.id)
			add({ kind = "own", key = `own:{sec.id}`, place = sec.id, chain = zoned({}, for_drag), sec = sec, n = #own, base = title_h })
			sessions_rows(sec.id, own, "none", { f }, sec.id, nil, folding({}, f))
			if f.present then
				if #own == 0 then
					drop_row(zoned({ f }, for_drag), sec.id, "ds.sidebar.drop_sessions")
				else
					room({ f }, sec.id, sec.id)
				end
			end
		end
		local all_groups, title = groups_of(by, placed)
		local gs: { Group } = {}
		local empties: { Group } = {}
		local show_empties = fold.empties_shown()
		for _, g in all_groups do
			if g.unused and not show_empties then
				continue
			end
			if not g.empty then
				table.insert(gs, g)
			elseif show_empties then
				table.insert(empties, g)
			end
		end
		local gf = fold.groups()
		local count = if by == "none" then #listed(gs[1].sessions) else #gs + #empties
		add({ kind = "title", key = "title:groups", place = "regular", chain = {}, title = title, n = count, fold = fold.groups, open = fold.groups_open, base = title_h })
		if gf.present then
			local base = { gf }
			local function emit_group(g: Group, chain: { Fold }, only_peeks: boolean, outer: (() -> number)?)
				local f = fold.group(g.key)
				add({ kind = "group", key = `group:{g.key}`, place = "regular", chain = chain, g = g, trunk = outer, base = function(): number
					return slot_h() + gap_after
				end })
				local function trunk(): number
					local from = if outer then outer() + SessionRow.BEND + SessionRow.REACH else 0
					return from + (if g.shows_tile == nil or g.shows_tile() then slot_h() / 2 else 12.5)
				end
				local inside = table.clone(chain)
				table.insert(inside, f)
				local open_now = f.present and not only_peeks
				if g.children then
					local spans: { { from: number, to: number } } = {}
					local within: { [Group]: boolean } = {}
					local past = 0
					local peeking: { [Group]: boolean } = {}
					for i, c in g.children do
						local holds_open = false
						for _, sess in listed(c.sessions) do
							if peeks(sess) then
								peeking[c] = true
							end
							if sess.id == open_id then
								holds_open = true
							end
						end
						if i <= GROUP_FIRST or holds_open or peeking[c] then
							within[c] = true
						else
							past += 1
						end
					end
					local pkey = `{g.key}/groups`
					local xf = if past > 0 then fold.more(pkey) else nil
					local paged = past > 0 and open_now
					local more_chain = table.clone(inside)
					if xf then
						table.insert(more_chain, xf)
					end
					for _, c in g.children do
						if open_now and within[c] then
							local from = #items + 1
							emit_group(c, inside, false, trunk)
							table.insert(spans, { from = from, to = #items })
						elseif open_now and xf and xf.present then
							local from = #items + 1
							emit_group(c, more_chain, false, trunk)
							table.insert(spans, { from = from, to = #items })
						elseif not open_now and peeking[c] then
							local from = #items + 1
							emit_group(c, base, true, trunk)
							table.insert(spans, { from = from, to = #items })
						end
					end
					if paged then
						add({ kind = "pager", key = `more:{pkey}`, pkey = pkey, place = "regular", chain = inside, g = g, n = past, trunk = trunk, last = true, base = function(): number
							return slot_h() + gap_after
						end })
					end
					for i, span in spans do
						local head = items[span.from]
						local final = i == #spans and not paged
						head.last = final
						if not final then
							for j = span.from + 1, span.to do
								local it = items[j]
								local was = it.through
								it.through = function(): { number }
									local out = if was then table.clone(was()) else {}
									table.insert(out, trunk())
									return out
								end
							end
						end
					end
					return
				end
				local all = listed(g.sessions)
				local within: { [string]: boolean } = {}
				local past = 0
				for i, sess in all do
					if i <= GROUP_FIRST or sess.id == open_id or peeks(sess) then
						within[sess.id] = true
					else
						past += 1
					end
				end
				local xf = if past > 0 then fold.more(g.key) else nil
				local paged = past > 0 and open_now
				local shown = folding(base, f)
				sessions_rows(g.key, all, by, inside, "regular", trunk, function(sess: Session): { Fold }?
					local c = shown(sess)
					if only_peeks and not peeks(sess) then
						return nil
					end
					if c ~= nil and c ~= base then
						c = inside
					end
					if c == nil or within[sess.id] then
						return c
					end
					if xf and xf.present then
						local more = table.clone(c)
						table.insert(more, xf)
						return more
					end
					return nil
				end, paged)
				if paged then
					add({ kind = "pager", key = `more:{g.key}`, place = "regular", chain = inside, g = g, n = past, trunk = trunk, last = true, base = function(): number
						return slot_h() + gap_after
					end })
				end
			end
			for _, g in gs do
				if by == "none" then
					sessions_rows(g.key, listed(g.sessions), by, base, "regular")
				else
					emit_group(g, base, false, nil)
				end
			end
			if #empties > 0 then
				local ef = fold.empties()
				add({ kind = "empties", key = "empties", place = "regular", chain = base, n = #empties, gs = empties, base = function(): number
					return TITLE + gap_after
				end })
				if ef.present then
					local inner = { gf, ef }
					for _, g in empties do
						emit_group(g, inner, false, nil)
					end
				end
			end
		end
		local shelf: { Session } = if props.archived and details.archived and details.archived:get()
			then follow(props.archived, {} :: { Session })
			else {}
		if #shelf > 0 then
			local af = fold.archived()
			add({ kind = "title", key = "title:archived", place = "archived", chain = {}, title = "ds.sidebar.archived", n = #shelf, fold = fold.archived, open = fold.archived_open, base = title_h })
			if af.present then
				local n = math.min(#shelf, fold.shelf_shown:get())
				sessions_rows("archived", { table.unpack(shelf, 1, n) }, "none", { af }, "archived")
				if #shelf > n then
					add({ kind = "more", key = "more:archived", place = "archived", chain = { af }, n = #shelf - n, base = function(): number
						return slot_h() + gap_after
					end })
				end
			end
		end
		return finish()
	end

	local function hover_at(sh: Shape, heights: { number }, top_y: number, y: number)
		local cy = y - top_y + list_offset:peek()
		local top = 0
		local hit: Item? = nil
		local dy, hh = 0, 0
		for i, it in sh.items do
			local h = heights[i] or 0
			if cy < top + h or i == #sh.items then
				hit, dy, hh = it, cy - top, h
				break
			end
			top += h
		end
		if not hit then
			dnd.set_over(nil)
			return
		end
		local it = hit :: Item
		if it.place == "regular" then
			dnd.set_over({ list = "regular", index = 0 })
			return
		end
		local list = it.place
		local index: number
		if it.kind == "session" then
			index = if dy < hh / 2 then it.index :: number else (it.index :: number) + 1
			local d = dnd.drag:peek()
			if d and it.s and it.s.id == d.id then
				index = it.index :: number
			end
		elseif it.kind == "gap" then
			index = (it.gap :: Gap).index
		elseif it.kind == "title" or it.kind == "own" then
			index = 1
		else
			index = (sh.counts[list] or 0) + 1
		end
		dnd.set_over({ list = list, index = index })
	end
	local function section_drop(sh: Shape, heights: { number }, top_y: number, y: number, moving_id: string)
		local cy = y - top_y + list_offset:peek()
		local top = 0
		local blocks: { { id: string, from: number, to: number } } = {}
		for i, it in sh.items do
			local h = heights[i] or 0
			if it.kind == "own" then
				table.insert(blocks, { id = (it.sec :: Section).id, from = top, to = top + h })
			elseif #blocks > 0 and it.place == blocks[#blocks].id then
				blocks[#blocks].to = top + h
			end
			top += h
		end
		local target, after = nil :: string?, false
		for _, b in blocks do
			if cy < b.to or b == blocks[#blocks] then
				target, after = b.id, cy > (b.from + b.to) / 2
				break
			end
		end
		if not target or target == moving_id then
			return
		end
		sections_edit(function(all: { Section }): { Section }
			local moved: Section? = nil
			local rest: { Section } = {}
			for _, other in all do
				if other.id == moving_id then
					moved = other
				else
					table.insert(rest, other)
				end
			end
			if not moved then
				return all
			end
			for i, other in rest do
				if other.id == target then
					table.insert(rest, if after then i + 1 else i, moved)
					break
				end
			end
			return rest
		end)
	end

	local function pin_icon(pins: Sessions): Node
		local pin_hovered = ui.use_state(false)
		local flyout_open = flyout.state(pin_hovered)
		local function pinned(): string
			return locale.s("ds.sidebar.pinned")
		end
		local pin = row {
			name = pinned,
			hovered = pin_hovered,
			-- A tile as a project's (its pin where a project's initial is), but
			-- quiet: pinned is the chrome's, not a project.
			lead = group_tile(QUIET, Icon { name = "pin", size = "xs" }, pins, function(): boolean
				return railed()
			end),
			words = ui.div {},
			selected = function(): boolean
				return railed() and holds(pins)
			end,
			on_click = function()
				flyout.toggle(flyout_open)
			end,
		}
		return fly(pinned, pins, "none", flyout_open, pin)
	end

	local function lifted(h: number, ...: Node): Node
		local card: ContainerProps = {
			w = room_now() - PAD * 2,
			h = h,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			rounded = "$radius.md",
			...,
		}
		Glass.style(card, "menu")
		return ui.row(card)
	end

	local function own_title(id: string, now: () -> (Section, number)): Node
		local function sec_now(): Section
			return (now())
		end
		local f = function(): Fold
			return fold.section(id)
		end
		local function open(): boolean
			return not folded:get()[id]
		end
		local hovered = ui.use_state(false)
		local menu_open = ui.use_state(false)
		local name = ui.use_state(sec_now().name)
		local function editing(): boolean
			return renaming:get() == id
		end
		local function rename_done(keep: boolean)
			if renaming:peek() ~= id then
				return
			end
			renaming:set(nil)
			local v = string.match(name:peek(), "^%s*(.-)%s*$") or ""
			if keep and v ~= "" and v ~= sec_now().name then
				sections_edit(function(all: { Section }): { Section }
					for _, other in all do
						if other.id == id then
							other.name = string.sub(v, 1, 120)
						end
					end
					return all
				end)
			else
				name:set(sec_now().name)
			end
		end
		local dots = IconButton {
			icon = "more-horizontal",
			label = locale.t("ds.sidebar.section_options"),
			tooltip = locale.s("ds.sidebar.section_options"),
			size = "sm",
			tone = "quiet",
			lit = menu_open,
			on_click = function()
				menu_open:set(true)
			end,
		}
		local menu = ui.menu(Glass.style({
			open = menu_open,
			anchor = dots,
			placement = { side = "bottom", align = "end", offset = 4 },
			w = SECTION_MENU,
			p = 0,
			gap = 0,
			rounded = "$radius.lg",
			build = function()
				return Menu.Group {
					menu_item("pen", locale.s("ds.sidebar.rename"), function()
						menu_open:set(false)
						name:set(sec_now().name)
						renaming:set(id)
					end),
					menu_item("archive-minimalistic", locale.s("ds.sidebar.archive_all"), function()
						menu_open:set(false)
						if props.on_archive then
							for _, sid in sec_now().sessions do
								props.on_archive(sid)
							end
						end
					end),
					menu_item("trash-bin-minimalistic", locale.s("ds.sidebar.delete"), function()
						menu_open:set(false)
						sections_edit(function(all: { Section }): { Section }
							local kept: { Section } = {}
							for _, other in all do
								if other.id ~= id then
									table.insert(kept, other)
								end
							end
							return kept
						end)
					end, true),
				}
			end,
		}, "menu"))
		return ui.row {
			class = "section-header",
			w_full = true,
			h = TITLE,
			shrink = 0,
			pl = "$space.2",
			pr = "$space.1",
			gap = "$space.1",
			items = "center",
			color = "$text.tertiary",
			cursor = "pointer",
			hover = { color = "$text.secondary" },
			on_hover = function(inside: boolean)
				hovered:set(inside)
			end,
			on_click = function()
				if editing() then
					return
				end
				fold.set(f(), not open())
			end,
			on_drag = function()
				dnd.held:set(true)
				return { section = id }
			end,
			on_drag_end = function()
				dnd.held:set(false)
				dnd.drag_y = nil
			end,
			drag_preview = function()
				-- (A long name fades at the card's end, as on its row.)
				return lifted(TITLE, FadeText { sec_now().name, style = "label", literal = true, grow = 1, color = "$text.secondary" })
			end,
			ui.show(
				editing,
				ui.input(bare_input({
					value = name,
					label = locale.t("ds.sidebar.section_name"),
					placeholder = locale.t("ds.sidebar.section_name"),
					grow = 1,
					h = RENAME_H,
					text_size = "$font.size.xs",
					weight = "$font.weight.medium",
					color = "$text.primary",
					select_on_focus = true,
					on_key = function(e): boolean
						if e.key == "Enter" then
							rename_done(true)
							return true
						elseif e.key == "Escape" then
							rename_done(false)
							return true
						end
						return false
					end,
					on_blur = function()
						rename_done(true)
					end,
					on_mount = function(el)
						ui.after(0, function()
							el:focus()
						end)
					end,
				})),
				FadeText {
					function(): string
						return sec_now().name
					end,
					style = "label",
					grow = 1,
				}
			),
			ui.show(function(): boolean
				return not open() and not editing() and not hovered:get() and not menu_open:get()
			end, ui.row {
				shrink = 0,
				pr = "$space.1",
				hint(function(): string
					local _, n = now()
					return tostring(n)
				end),
			}),
			ui.show(function(): boolean
				return (hovered:get() or menu_open:get()) and not editing()
			end, menu),
		}
	end

	local function group_head(g: Group, now: () -> Group, tree_of: (() -> Tree?)?): Node
		local function sessions(): { Session }
			return listed(now().sessions)
		end
		local open = opened[g.key]
		local hovered = ui.use_state(false)
		local function hidden(): boolean
			return not open:get()
		end
		local function name(): string
			local n = now().name
			return named(g.key, if type(n) == "function" then n() else n)
		end
		local header = row {
			class = "section-header",
			provide = if g.project then { project = g.project } else nil,
			name = name,
			hovered = hovered,
			lead = g.tile(hidden, sessions),
			leads = g.shows_tile,
			indent = if tree_of
				then function(): number
					local t = (tree_of :: () -> Tree?)()
					return if t then gutter(t) else 0
				end
				else nil,
			words = SessionRow.header_words(
				name,
				function(): string
					return tostring(#sessions())
				end,
				hidden,
				if g.new_in then new_corner(g, now) else nil,
				if g.new_in
					then function(): boolean
						return hovered:get()
					end
					else nil
			),
			on_click = function()
				fold.set(fold.group(g.key), not open:peek())
			end,
		}
		local project, menu = g.project, props.project_menu
		if project and menu then
			header = ContextMenu {
				label = locale.t("ds.sidebar.project_actions"),
				ring = "$radius.md",
				w_full = true,
				shrink = 0,
				items = function()
					return menu(project)
				end,
				header,
			}
		end
		if tree_of then
			header = SessionRow.on_tree(header, tree_of, function(): number
				return if g.shows_tile == nil or g.shows_tile() then (slot_h() - 18) / 2 else words_inset()
			end, list_gap())
		end
		return header
	end

	local list_total = 0
	local order = ui.use_state({} :: { string })
	local live: { shape: Shape?, heights: { number } } = { shape = nil, heights = {} }
	local function the_list(by: Organize, act: boolean?): Node
		local current: Shape = { items = {}, at = {}, counts = {} }
		local version = 0
		local laid: { shape: Shape?, heights: { number } } = { shape = nil, heights = {} }
		local grows: { [string]: Anim } = {}
		local going: { [string]: { it: Item, after: string? } } = {}
		local pending: { [string]: number }? = nil
		local GLIDES: { [string]: boolean } = { session = true, group = true, pager = true, empties = true }
		local function quiet(): boolean
			local away = not is_island and collapsed:peek() and shown_w:peek() <= 0
			return dnd.drag:peek() == nil and dnd.starting == nil and not away
		end
		local function settled(it: Item, t: number): boolean
			for _, f in it.chain do
				if t < f.h.at + f.h.delay + f.h.dur then
					return false
				end
			end
			return true
		end
		local function folding(s: Shape): boolean
			for _, it in s.items do
				if it.kind == "rest" then
					return true
				end
			end
			return false
		end
		local function stood(s: Shape, hs: { number }, t: number): { [string]: number }
			local out: { [string]: number } = {}
			local y = 0
			for i, it in s.items do
				local a = dnd.slides[it.key]
				out[it.key] = y + (if a then value(a, t) else 0)
				y += laid_h(hs[i])
			end
			return out
		end
		local function ease_to(a: Anim?, from: number, to: number, on_done: (() -> ())?): Anim
			local n = fold.anim(a or still(from), to, motion.BASE, 0, on_done)
			n.css = true
			return n
		end
		local function reshaped(old: Shape?, hs: { number }, next: Shape): Shape
			local t = fold.clock:peek()
			if old and quiet() and not folding(old) and not folding(next) then
				local was_at = old.at
				local after: string? = nil
				for i, it in old.items do
					local key = it.key
					if next.at[key] then
						if going[key] then
							going[key] = nil
							grows[key] = ease_to(grows[key], 1, 1, nil)
						end
					elseif not going[key] and GLIDES[it.kind] and not it.leaving and (hs[i] or 0) > 0.5 and settled(it, t) then
						local left = table.clone(it)
						left.leaving = true
						local g: Anim
						g = ease_to(it.grow, 1, 0, function()
							if grows[key] == g then
								grows[key] = nil
								going[key] = nil
								fold.shape:set(fold.shape:peek() + 1)
							end
						end)
						grows[key] = g
						going[key] = { it = left, after = after }
					end
					if next.at[key] or going[key] then
						after = key
					end
				end
				for _, it in next.items do
					if not was_at[it.key] and GLIDES[it.kind] and settled(it, t) then
						local key = it.key
						local g: Anim
						g = ease_to(nil, 0, 1, function()
							if grows[key] == g then
								grows[key] = nil
							end
						end)
						grows[key] = g
					end
				end
			end
			local items = table.clone(next.items)
			local placed: { [string]: boolean } = {}
			for _, it in items do
				placed[it.key] = true
			end
			local left = 0
			for key in going do
				if placed[key] then
					going[key] = nil
				else
					left += 1
				end
			end
			while left > 0 do
				local moved = false
				for key, g in going do
					if not placed[key] and (g.after == nil or placed[g.after]) then
						local at = 1
						if g.after then
							for i, it in items do
								if it.key == g.after then
									at = i + 1
									break
								end
							end
						end
						table.insert(items, at, g.it)
						placed[key] = true
						left -= 1
						moved = true
					end
				end
				if not moved then
					for key in going do
						if not placed[key] then
							going[key] = nil
							grows[key] = nil
						end
					end
					break
				end
			end
			local at: { [string]: number } = {}
			for i, it in items do
				it.grow = grows[it.key]
				at[it.key] = i
			end
			return { items = items, at = at, counts = next.counts }
		end
		local shaped = ui.computed(function(): number
			local old = laid.shape
			local t = fold.clock:peek()
			local before = if old and quiet() then stood(old, laid.heights, t) else nil
			current = reshaped(old, laid.heights, build_shape(by, act == true))
			pending = before
			version += 1
			return version
		end)
		local sh = {
			get = function(_): Shape
				shaped:get()
				return current
			end,
			peek = function(_): Shape
				shaped:peek()
				return current
			end,
		}
		ui.effect(function()
			local s = sh:get()
			if (act == true) ~= act_peek() or (not act and by ~= by_peek()) then
				return
			end
			local ids: { string } = {}
			local shown: { string } = {}
			local picks: { string } = {}
			for _, it in s.items do
				if it.kind == "session" and not it.leaving then
					local id = (it.s :: Session).id
					table.insert(ids, id)
					local open = true
					for _, f in it.chain or {} do
						open = open and (f :: Fold).is_open()
					end
					if open then
						table.insert(shown, id)
						if it.list ~= "archived" then
							table.insert(picks, id)
						end
					end
				end
			end
			local function put(into: State<{ string }>, list: { string })
				local was = into:peek()
				local same = #was == #list
				for i = 1, if same then #list else 0 do
					if was[i] ~= list[i] then
						same = false
						break
					end
				end
				if not same then
					into:set(list)
				end
			end
			put(order, ids)
			mark.pickable = picks
			if props.order then
				put(props.order, shown)
			end
			local picked = if mark.state then mark.state:peek() else {}
			if mark.state and next(picked) ~= nil then
				local kept: { [string]: boolean } = {}
				for _, id in picks do
					kept[id] = picked[id]
				end
				for id in picked do
					if not kept[id] then
						mark.state:set(kept)
						break
					end
				end
			end
			local jumps: { [string]: number } = {}
			for i = 1, math.min(#shown, 9) do
				jumps[shown[i]] = i
			end
			local was = slots:peek()
			local same = true
			for id, n in jumps do
				same = same and was[id] == n
			end
			for id in was do
				same = same and jumps[id] ~= nil
			end
			if not same then
				slots:set(jumps)
			end
		end)
		local base_heights = ui.computed(function(): { compact_slot: number?, room_h: number, items: { number }? }
			local gap_after = list_gap()
			local room_h = (ui.theme.get("zeron.space.hair") :: number?) or 2
			if compact:get() then
				return { compact_slot = slot_h() + gap_after, room_h = room_h, items = nil }
			end
			local s = sh:get()
			local show_loc = details.location:get()
			local show_br = details.branch:get()
			local ix = index:get()
			local out = table.create(#s.items, 0) :: { number }
			for i, it in s.items do
				if it.kind == "session" then
					local sess = it.s :: Session
					local stored = ix.archived[sess.id]
					local proj = ix.project_of[sess.id] or (if stored and stored.project then ix.by_project[stored.project] else nil)
					local det = SessionRow.detail(if proj then proj.name else nil, sess.device, sess.branch, it.by :: Organize, show_loc, show_br)
					out[i] = (if det == "" then slot_h() else TALL) + gap_after
				elseif it.kind == "gap" then
					out[i] = 0
				elseif it.kind == "room" then
					out[i] = room_h
				else
					out[i] = it.base()
				end
			end
			return { compact_slot = nil, room_h = room_h, items = out }
		end)
		local heights = ui.computed(function(): { number }
			local s = sh:get()
			local bases = base_heights:get()
			local compact_slot = bases.compact_slot
			local base_items = bases.items
			local room_h = bases.room_h
			local t = fold.clock:get()
			local d = dnd.drag:get()
			local out = table.create(#s.items) :: { number }
			local total = 0
			for i, it in s.items do
				local h: number
				if it.kind == "gap" then
					local g = it.gap :: Gap
					h = g.h * value(g.a, t)
				else
					if compact_slot ~= nil then
						if it.kind == "session" then
							h = compact_slot
						elseif it.kind == "room" then
							h = room_h
						else
							h = it.base()
						end
					else
						h = (base_items :: { number })[i]
					end
					if d and it.s and it.s.id == d.id then
						h *= 1 - value(dnd.leaving, t)
					end
				end
				for _, f in it.chain do
					h *= value(f.h, t)
				end
				if it.grow then
					h *= value(it.grow, t)
				end
				h = math.max(h, NONE)
				out[i] = h
				total += h
			end
			local fill_at = s.at["spacer"]
			if fill_at then
				local view = list_view.height or 0
				local fill = math.max(NONE, view - (total - out[fill_at]))
				total += fill - out[fill_at]
				out[fill_at] = fill
			end
			list_total = total
			live.shape, live.heights = s, out
			laid.shape, laid.heights = s, out
			return out
		end)
		local function item_of(key: string): Item?
			local s = sh:get()
			local i = s.at[key]
			return if i then s.items[i] else nil
		end
		local EMPTY_TILES = 5
		local EMPTY_TILE, EMPTY_OVERLAP, EMPTY_GAP = control.ICON.lg, 6, 1.5
		-- What the row keeps before the stack, points: its insets, the word
		-- (an estimate, the longer of its locales'), the space, and the
		-- count's digits.
		local EMPTY_FIXED = 8 * 2 + 40 + 8 + 8
		local EMPTY_DIGIT = 7
		local NOTCH = ui.layer_shader([[
fn layer(input:LayerInput)->vec4<f32> {
 let w=input.size.x;
 let c=vec2(input.params[0].x*w,.5*input.size.y);
 let h=input.params[0].y*w;
 let r=input.params[0].z*w;
 let q=abs(input.p-c)-vec2(h-r);
 let d=length(max(q,vec2(0.0)))+min(max(q.x,q.y),0.0)-r;
 return vec4(input.color.rgb,input.color.a*smoothstep(-.5,.5,d));
}
]])
		local function empties_row(now: () -> Item): Node
			local function says(): string
				return locale.s("ds.sidebar.empty_projects", { n = now().n or 0 })
			end
			local function group_at(i: number): Group?
				return (now().gs or {})[i]
			end
			local function project_at(i: number): Project?
				local g = group_at(i)
				return if g then index:get().by_project[g.project :: string] else nil
			end
			local function fit(): number
				local free = room() - PAD * 2 - EMPTY_FIXED - EMPTY_DIGIT * #tostring(now().n or 0)
				if free < EMPTY_TILE then
					return 0
				end
				return math.min(EMPTY_TILES, 1 + math.floor((free - EMPTY_TILE) / (EMPTY_TILE - EMPTY_OVERLAP)))
			end
			local function shows(i: number): boolean
				return i <= fit() and group_at(i) ~= nil
			end
			local function flown(): number
				return value(fold.empties().h, fold.clock:get())
			end
			local stack_ref = ui.ref()
			local STEP = EMPTY_TILE - EMPTY_OVERLAP
			local function lands(i: number): (number, number)
				local g = group_at(i)
				local sh0 = sh:peek()
				local from, to = sh0.at["empties"], if g then sh0.at[`group:{g.key}`] else nil
				local box, list = stack_ref:peek(), list_view:peek()
				if not (from and to and box and list) then
					return 0, 0
				end
				local dy = (slot_h() - TITLE) / 2
				for k = from, to - 1 do
					dy += sh0.items[k].base()
				end
				local dx = list.x + PAD + (slot_h() - EMPTY_TILE) / 2 - (box.x + (i - 1) * STEP)
				return dx, dy
			end
			local function tile(i: number, cut: boolean): Node
				local held: { [any]: any } = {
					shrink = 0,
					w = EMPTY_TILE,
					h = EMPTY_TILE,
					Tile {
						size = EMPTY_TILE,
						label = function(): string
							local p = project_at(i)
							return if p then p.name else ""
						end,
						hue = function(): string?
							local p = project_at(i)
							return (p and p.hue) or "gray"
						end,
						src = function(): string?
							local p = project_at(i)
							return if p then p.src else nil
						end,
						emoji = function(): string?
							local p = project_at(i)
							return if p then p.emoji else nil
						end,
						project = function(): string?
							local p = project_at(i)
							return if p then p.id else nil
						end,
					},
				}
				if cut then
					held.layer_shader = NOTCH
					local half = EMPTY_TILE / 2 + EMPTY_GAP
					local radius = ((ui.theme.get("radius.sm") :: number)) + EMPTY_GAP
					held.layer_params = {
						{ (STEP + EMPTY_TILE / 2) / EMPTY_TILE, half / EMPTY_TILE, radius / EMPTY_TILE, 0 },
						{ 0, 0, 0, 0 },
						{ 0, 0, 0, 0 },
						{ 0, 0, 0, 0 },
					}
				end
				return ui.div(held)
			end
			local function slot(i: number): Node
				return ui.show(function(): boolean
					return shows(i)
				end, ui.div {
					shrink = 0,
					ml = if i == 1 then 0 else control.overlap(EMPTY_OVERLAP),
					-- (Flying: down to its row's icon as the fold opens, back as
					-- it closes; whole while it flies, it hands over to the
					-- row's own icon, fading in under it, over the last stretch.)
					x = function(): number
						local p = flown()
						return if p > 0 then p * (lands(i)) else 0
					end,
					y = function(): number
						local p = flown()
						if p <= 0 then
							return 0
						end
						local _, dy = lands(i)
						return p * dy
					end,
					opacity = function(): number
						return 1 - math.clamp((flown() - 0.75) / 0.25, 0, 1)
					end,
					ui.show(function(): boolean
						return not (i < EMPTY_TILES and shows(i + 1)) or flown() > 0
					end, tile(i, false)),
					if i < EMPTY_TILES
						then ui.show(function(): boolean
							return shows(i + 1) and flown() <= 0
						end, tile(i, true))
						else nil,
				})
			end
			local slots: { Node } = {}
			for i = 1, EMPTY_TILES do
				table.insert(slots, slot(i))
			end
			local frame: { [any]: any } = {
				class = "empty-projects",
				role = "button",
				label = says,
				w = function(): number
					return room() - PAD * 2
				end,
				h = TITLE,
				shrink = 0,
				pl = "$space.2",
				pr = "$space.2",
				items = "center",
				color = "$text.tertiary",
				cursor = "pointer",
				hover = { color = "$text.secondary" },
				on_click = function()
					fold.set(fold.empties(), not fold.empties_open:peek())
				end,
				Text {
					locale.t("ds.sidebar.empty_projects_word"),
					style = "label",
					tone = "inherit",
					shrink = 0,
				},
				ui.show(function(): boolean
					return flown() < 1 or not fold.empties_open:get()
				end, ui.row {
					class = "empty-projects-stack",
					ref = stack_ref,
					ml = "$space.2",
					shrink = 1,
					min_w = 0,
					items = "center",
					table.unpack(slots),
				}),
				ui.div { grow = 1 },
				Text {
					function(): string
						return tostring(now().n or 0)
					end,
					style = "footnote",
					tone = "inherit",
					shrink = 0,
					tabular = true,
				},
				ui.presence(says, function(name: string): Node
					return ui.div { absolute = true, left = 0, top = 0, w_full = true, h_full = true, tooltip = name, tooltip_delay = 150, pointer_events = "none" }
				end),
			}
			frame.relative = true
			return ui.div {
				w_full = true,
				h = TITLE,
				ui.row(fades(frame :: any, function(): boolean
					return not railed()
				end)),
			}
		end

		local function build(key: string): Node
			local it = item_of(key)
			if not it then
				return ui.div {}
			end
			local node: Node
			local function now(): Item
				return item_of(key) or (it :: Item)
			end
			local function tree_at(last: boolean?): () -> Tree?
				return function(): Tree?
					local cur = item_of(key)
					local trunk = if cur then cur.trunk else nil
					if not trunk then
						return nil
					end
					return {
						trunk = trunk :: () -> number,
						last = function(): boolean
							if last then
								return true
							end
							local c = item_of(key)
							return c ~= nil and c.last == true
						end,
						through = function(): { number }
							local c = item_of(key)
							return if c and c.through then c.through() else {}
						end,
					}
				end
			end
			if it.kind == "title" then
				node = section(locale.t(it.title :: string), fold.switch(it.fold :: () -> Fold, it.open :: State<boolean>), function(): number
					return now().n or 0
				end)
			elseif it.kind == "own" then
				node = own_title((it.sec :: Section).id, function(): (Section, number)
					local cur = now()
					return cur.sec :: Section, cur.n or 0
				end)
			elseif it.kind == "group" then
				node = group_head(it.g :: Group, function(): Group
					return now().g :: Group
				end, tree_at())
			elseif it.kind == "session" then
				local s = it.s :: Session
				local function at(): number
					local now = item_of(key)
					return if now and now.index then now.index else 1
				end
				node = session_row(s, it.by :: Organize, {
					list = it.list,
					list_now = function(): string
						local now = item_of(key)
						return if now and now.list then now.list else it.list :: string
					end,
					by_now = function(): Organize
						local now = item_of(key)
						return if now and now.by then now.by :: Organize else it.by :: Organize
					end,
					at = at,
					tree_of = tree_at(),
				})
			elseif it.kind == "drop" then
				node = drop_here(it.text :: string, Text)
			elseif it.kind == "pager" then
				local gkey = it.pkey or (it.g :: Group).key
				local function all_shown(): boolean
					return expanded:get()[gkey] == true
				end
				local says = SessionRow.pager_says(all_shown, function(): number
					return now().n or 0
				end)
				local tree_now = tree_at(true)
				node = on_tree(
					row {
						class = "group-pager",
						name = says,
						indent = function(): number
							local t = tree_now()
							return if t then gutter(t) else 0
						end,
						leads = function(): boolean
							return false
						end,
						lead = ui.div {},
						words = SessionRow.pager_words(says),
						on_click = function()
							fold.set(fold.more(gkey), not all_shown())
						end,
					},
					tree_now
				)
			elseif it.kind == "empties" then
				node = empties_row(now)
			elseif it.kind == "more" then
				node = row {
					name = function(): string
						return locale.s("ds.sidebar.show_more", { n = now().n or 0 })
					end,
					leads = function(): boolean
						return false
					end,
					lead = ui.div {},
					words = line(label(function(): string
						return locale.s("ds.sidebar.show_more", { n = now().n or 0 })
					end)),
					on_click = function()
						fold.shelf_shown:set(fold.shelf_shown:peek() + SHELF_MORE)
					end,
				}
			else
				node = ui.div {}
			end
			return ui.div {
				w_full = true,
				h = function(): number
					local s = sh:get()
					local i = s.at[key]
					return if i then heights:get()[i] or 0 else 0
				end,
				y = function(): number
					dnd.slid:get()
					local a = dnd.slides[key]
					return if a then value(a, fold.clock:get()) else 0
				end,
				overflow = if it.kind == "empties" then "visible" else "hidden",
				opacity = function(): number
					local now = item_of(key)
					local t = fold.clock:get()
					local o = if now then row_ink(now, t) else 1
					dnd.slid:get()
					local a = dnd.slides[key]
					if a and a.css and a.from < -slot_h() / 2 then
						local p = 1 - value(a, t) / a.from
						o *= 1 - 0.65 * math.sin(math.pi * math.clamp(p, 0, 1))
					end
					return o
				end,
				node,
			}
		end
		local function positions(): { [string]: number }
			local out: { [string]: number } = {}
			local s, hs = sh:peek(), heights:peek()
			local y = 0
			for i, it in s.items do
				out[it.key] = y
				y += laid_h(hs[i])
			end
			return out
		end
		local function slide_from(before: { [string]: number })
			for key, y in positions() do
				local was = before[key]
				if was and math.abs(was - y) > 0.5 then
					local a = fold.anim(still(was - y), 0, motion.d("fast"))
					-- (On the folds' curve: a drop's slide and the place it
					-- leaves closing run together, one motion.)
					a.css = true
					a.on_done = function()
						if dnd.slides[key] == a then
							dnd.slides[key] = nil
						end
					end
					dnd.slides[key] = a
				end
			end
			pending = nil
			dnd.slid:set(dnd.slid:peek() + 1)
		end
		ui.effect(function()
			shaped:get()
			local before = pending
			if not before then
				return
			end
			pending = nil
			local moved = false
			for key, y in positions() do
				local was = before[key]
				if was and math.abs(was - y) > 0.5 then
					local a: Anim
					a = fold.anim(still(was - y), 0, motion.duration(was - y), 0, function()
						if dnd.slides[key] == a then
							dnd.slides[key] = nil
						end
					end)
					a.css = true
					dnd.slides[key] = a
					moved = true
				end
			end
			if moved then
				dnd.slid:set(dnd.slid:peek() + 1)
			end
		end)
		return ui.list {
			ref = list_view,
			w_full = true,
			h_full = true,
			offset = list_offset,
			heights = function(): { number }
				return heights:get()
			end,
			key = function(i: number): string
				return sh:get().items[i].key
			end,
			row = function(key: string): Node
				return build(key)
			end,
			fade = edge_fades(list_offset, function(): number
				heights:get()
				return math.max(0, list_total - (list_view.height or 0))
			end),
			drop_when = function(payload: any): boolean
				return type(payload) == "table" and payload.split_pane == nil and (payload.session ~= nil or payload.section ~= nil)
			end,
			on_drag_over = function(payload: any, e)
				dnd.drag_y = e.y
				local el = list_view:peek()
				local top_y = if el then el.y else nil
				if payload.session and top_y then
					hover_at(sh:peek(), heights:peek(), top_y, e.y)
				end
			end,
			on_drag_leave = function(payload: any)
				if payload.session then
					dnd.set_over(nil)
				end
			end,
			on_drop = function(payload: any, e)
				local el = list_view:peek()
				local top_y = if el then el.y else nil
				if payload.section then
					if top_y then
						section_drop(sh:peek(), heights:peek(), top_y, e.y, payload.section)
					end
					return
				end
				if top_y then
					hover_at(sh:peek(), heights:peek(), top_y, e.y)
				end
				local o = dnd.over:peek()
				local before = positions()
				if top_y then
					before[`s:{payload.session}`] = e.y - top_y + list_offset:peek() - dnd.grab_dy
				end
				dnd.stop()
				if o then
					place(payload.session, if o.list == "regular" then nil else o.list, o.index)
				end
				slide_from(before)
			end,
		}
	end
	local middle: Node = ui.presence(function(): string
		return if act_now() then "activity" else `{by_now()}/{sort:get()}`
	end, function(): Node
		local act = act_peek()
		return the_list(if act then "none" else by_peek(), act)
	end, REGROUP)

	local foot: Node? = nil
	if props.user then
		local function who(): User
			return follow(props.user, { name = "" } :: User)
		end
		local function name(): string
			return who().name
		end
		local you = row {
			name = name,
			on_click = props.on_user,
			selected = props.user_open,
			-- (Room for settings' button beside it, and the list's gap.)
			less = if props.on_settings then slot_h() + ((ui.theme.get("zeron.list.gap") :: number)) else nil,
			-- Your avatar: a gradient of your own, from your id (another
			-- account, another avatar).
			lead = ui.presence(function(): string
				local u = who()
				return u.id or u.name
			end, function(seed: string): Node
				return Avatar {
					seed = seed,
					size = 20,
					label = who().name,
					src = function(): string?
						return who().avatar
					end,
				}
			end),
			words = line(label(name, nil, "$font.weight.medium")),
		}
		if props.on_settings then
			local on = ui.use_state(props.settings_open ~= nil and props.settings_open())
			if props.settings_open then
				local open = props.settings_open
				ui.effect(function()
					local v = open()
					if on:peek() ~= v then
						on:set(v)
					end
				end)
			end
			local on_settings = props.on_settings
			foot = ui.row {
				gap = "$zeron.list.gap",
				items = "center",
				you,
				ToggleButton {
					on = on,
					label = locale.s("ds.sidebar.settings"),
					icon = "settings",
					tone = "quiet",
					w = slot_h(),
					h = slot_h(),
					rounded = "$radius.lg",
					shrink = 0,
					opacity = shown_wide,
					on_change = function()
						on_settings()
					end,
				},
			}
		else
			foot = you
		end
	end

	if is_island then
		local function stack(n: number): number
			return n * im.control + math.max(n - 1, 0) * im.gap
		end
		local ROOM = 8
		local function tiles(): Node
			local by = by_peek()
			type Held = { key: string, name: string, sessions: { Session } }
			local held = ui.computed(function(): { Held }
				local p = places:get()
				local out: { Held } = {}
				if #p.pinned > 0 then
					table.insert(out, { key = "pinned", name = "Pinned", sessions = sessions_of(p.pinned) })
				end
				local narrow = props.narrowed ~= nil and props.narrowed()
				for _, sec in p.sections do
					local own = sessions_of(sec.sessions)
					if narrow and #own == 0 then
						continue
					end
					table.insert(out, { key = `section:{sec.id}`, name = sec.name, sessions = own })
				end
				for _, g in (groups_of(by, placed_in(p))) do
					if not g.empty and not (g.unused and not fold.empties_shown()) then
						table.insert(out, { key = g.key, name = g.name :: string, sessions = listed(g.sessions) })
					end
				end
				return out
			end)
			local keys = ui.computed(function(): { string }
				local out: { string } = {}
				for _, h in held:get() do
					table.insert(out, h.key)
				end
				return out
			end)
			local held_by_key = ui.computed(function(): { [string]: Held }
				local map: { [string]: Held } = {}
				for _, h in held:get() do
					map[h.key] = h
				end
				return map
			end)
			local function now(key: string): Held?
				return held_by_key:get()[key]
			end
			local function sessions(key: string): () -> { Session }
				return function(): { Session }
					local h = now(key)
					return if h then h.sessions else {}
				end
			end
			local made: { [string]: Group } = {}
			local function made_of(key: string): Group?
				if not made[key] then
					for _, g in (groups_of(by, {})) do
						made[g.key] = made[g.key] or g
					end
				end
				return made[key]
			end
			local function tile(key: string): Node
				if key == "pinned" then
					return ui.column {
						gap = "$zeron.island.gap",
						items = "center",
						pin_icon(sessions(key)),
						ui.div { h = im.group - im.gap * 2, shrink = 0 },
					}
				end
				local section_id = string.match(key, "^section:(.*)$")
				if section_id then
					local function name(): string
						local h = now(key)
						return if h then h.name else ""
					end
					return (group({
						key = key,
						name = name,
						sessions = sessions(key),
						tile = function(hidden: () -> boolean, live: Sessions?): Node
							return group_tile(
								QUIET,
								tile_letter(Text, props.flat, function(): string
									return string.upper(string.sub(name(), 1, 1))
								end),
								live or {},
								hidden
							)
						end,
					}, "none"))
				end
				local g = made_of(key)
				if not g then
					return ui.div {}
				end
				return (group({
					key = key,
					name = g.name,
					sessions = sessions(key),
					tile = g.tile,
					new_in = g.new_in,
					project = g.project,
					device = g.device,
					project_name = g.project_name,
					shows_tile = g.shows_tile,
				}, by))
			end
			local function pinned_room(): number
				local list = held:get()
				return if list[1] and list[1].key == "pinned" then im.group - im.gap else 0
			end
			local function tall(): number
				return stack(#held:get()) + pinned_room()
			end
			local function most(): number
				return stack(4) + pinned_room()
			end
			local rail_offset = ui.use_state(0)
			return ui.scroll {
				w = im.control + ROOM * 2,
				h = function(): number
					return math.min(tall(), most()) + ROOM * 2
				end,
				offset = rail_offset,
				fade = edge_fades(rail_offset, function(): number
					return tall() - math.min(tall(), most())
				end, ROOM + im.control / 2),
				ui.column {
					w_full = true,
					shrink = 0,
					p = ui.raw(ROOM, "the rail's room, counted in its height and fades"),
					items = "center",
					ui.each(keys, tile, {
						key = function(key: string): string
							return key
						end,
						animate = motion.layout({ duration = motion.BASE, ease = motion.EASE }),
						w_full = true,
						gap = "$zeron.island.gap",
						items = "center",
					}),
				},
			}
		end
		return ui.column {
			w = island.thickness(),
			p = "$zeron.island.pad",
			gap = im.group - ROOM,
			items = "center",
			opacity = ui.tween(ui.computed(function(): number
				return if collapsed:get() then 1 else 0
			end), motion.step("slow", "enter")),
			scale = if props.flat
				then motion.tween(ui.computed(function(): number
					return if collapsed:get() then 1 else 0.96
				end), motion.step("slow", "enter"))
				else nil,
			pointer_events = function()
				return if collapsed:get() then "auto" else "none"
			end,
			top,
			ui.presence(function(): string
				return by_now()
			end, tiles, {
				enter = motion.transition({ opacity = { 0, 1 }, duration = COME, delay = GO }),
				exit = motion.transition({ opacity = 0, duration = GO }),
			}),
		}
	end

	local view_menu: Node
	-- A menu a row of its opens in its place, under the "…" (`view_more`'s
	-- `menu`): the entries it's given, read once as it opens.
	-- (Its entries, its opener and where the trigger is: one table, so the
	-- component stays under Luau's 200 locals.)
	local more: { entries: { ContextMenu.Entry }?, open: ((x: number, y: number) -> boolean)?, at: Element? } = {}
	do
		local function new_section()
			local id = `section-{os.time()}-{math.random(1, 1e6)}`
			sections_edit(function(all: { Section }): { Section }
				local fresh: Section = { id = id, name = locale.s("ds.sidebar.new_section"), sessions = {} }
				table.insert(all, fresh)
				return all
			end)
			renaming:set(id)
		end
		local view_open = ui.use_state(false)
		local SHOW: { { key: string, label: string, icon: Icon.Name } } = {
			{ key = "branch", label = "ds.sidebar.view.branch", icon = "git-branch" },
			{ key = "pr", label = "ds.sidebar.view.pr", icon = "pull-request" },
			{ key = "harness", label = "ds.sidebar.view.harness", icon = "bot" },
			{ key = "project_icon", label = "ds.sidebar.view.project_icon", icon = "project-default" },
			{ key = "location", label = "ds.sidebar.view.location", icon = "remote-server" },
		}
		if (details :: any).keep_active then
			table.insert(SHOW, { key = "keep_active", label = "ds.sidebar.view.keep_active", icon = "bell" })
		end
		if (details :: any).project_filter then
			table.insert(SHOW, { key = "project_filter", label = "ds.sidebar.view.project_filter", icon = "folder" })
		end
		if (details :: any).archived then
			table.insert(SHOW, { key = "archived", label = "ds.sidebar.view.archived", icon = "archive-minimalistic" })
		end
		if (details :: any).empty_projects then
			table.insert(SHOW, { key = "empty_projects", label = "ds.sidebar.view.empty_projects", icon = "inbox" })
		end
		if (details :: any).orchestrator_chats then
			table.insert(SHOW, { key = "orchestrator_chats", label = "ds.sidebar.view.orchestrator_chats", icon = "users-group-rounded" })
		end
		local SHOWN: { [string]: () -> boolean } = {
			orchestrator_chats = function(): boolean
				local o = props.orchestration
				return o == nil or o.on == nil or o.on()
			end,
		}
		local view_trigger = IconButton {
			icon = "more-horizontal",
			label = locale.t("ds.sidebar.view.options"),
			tooltip = locale.s("ds.sidebar.view.options"),
			-- (On the title bar's line, one of its controls: its glyph held.)
			tone = if props.flat then nil else "bar",
			lit = view_open,
			on_click = function()
				view_open:set(true)
			end,
		}
		local function open_more(entries: { ContextMenu.Entry })
			view_open:set(false)
			more.entries = entries
			ui.after(0, function()
				local el = more.at
				if more.open and el and el.x and el.y then
					(more.open :: any)(el.x, el.y + (el.height or 0) + 4)
				end
			end)
		end
		local view_more: { Node } = {}
		-- Its rows' height, as last laid out (kept between openings, so it
		-- opens at its size).
		local rows_h = ui.use_state(0)
		view_menu = ui.popover(Glass.style({
			open = view_open,
			anchor = view_trigger,
			label = locale.t("ds.sidebar.view.options"),
			placement = if props.card then { side = "bottom", align = "start", offset = 4 } else { side = "right", align = "start", offset = PAD + 4 },
			w = "$zeron.menu.width",
			p = 0,
			gap = 0,
			rounded = "$radius.lg",
			build = function()
				local function levels(): { string }
					return SessionRow.levels(organize:get())
				end
				local function order_now(): { string }
					return full_order(organize_order:peek())
				end
				local function apply(order: { string }, on: { [string]: boolean })
					organize_order:set(order)
					local next: { string } = {}
					for _, l in order do
						if on[l] then
							table.insert(next, l)
						end
					end
					organize:set(next)
				end
				local function on_set(): { [string]: boolean }
					local on: { [string]: boolean } = {}
					for _, l in SessionRow.levels(organize:peek()) do
						on[l] = true
					end
					return on
				end
				local function toggle(level: string)
					local on = on_set()
					on[level] = not on[level] or nil
					apply(order_now(), on)
				end
				local function move(level: string, to: number)
					local order = order_now()
					local from = table.find(order, level)
					if not from or from == to or to < 1 or to > #order then
						return
					end
					table.remove(order, from)
					table.insert(order, to, level)
					apply(order, on_set())
				end
				local LABEL: { [string]: string } = { project = "ds.sidebar.view.by_project", device = "ds.sidebar.view.by_device" }
				local dragging = ui.use_state(nil :: string?)
				local function level_row(level: string): Node
					local function name(): string
						return locale.s(LABEL[level])
					end
					local hovered = ui.use_state(false)
					local function held(): boolean
						return dragging:get() == level
					end
					local function grip(lit: () -> boolean): Node
						return ui.div {
							w = "$zeron.menu.glyph.box",
							h = "$zeron.menu.glyph.box",
							shrink = 0,
							items = "center",
							justify = "center",
							color = function(): string
								return if lit() then "$text.secondary" else "$text.tertiary"
							end,
							cursor = function(): string
								return if held() then "grabbing" else "grab"
							end,
							Icon { name = "grip", size = (ui.theme.get("zeron.menu.glyph.size") :: number) },
						}
					end
					return Menu.Row {
						class = "organize-level",
						lead = grip(function(): boolean
							return hovered:get() or held()
						end),
						on_hover = function(inside: boolean)
							hovered:set(inside)
						end,
						label = name(),
						checked = function(): boolean
							return table.find(levels(), level) ~= nil
						end,
						opacity = function(): number
							return if held() then 0.35 else 1
						end,
						on_click = function()
							toggle(level)
						end,
						on_drag = function(): any
							dragging:set(level)
							return { organize_level = level }
						end,
						drag_preview = function()
							local inset = (ui.theme.get("space.1") :: number)
							local menu_w = (ui.theme.get("zeron.menu.width") :: number)
							local card: { [any]: any } = {
								w = menu_w - inset * 2,
								h = "$zeron.menu.row",
								px = "$space.2",
								gap = "$space.2",
								items = "center",
								rounded = "$zeron.menu.row_radius",
								color = "$text.primary",
								grip(function(): boolean
									return true
								end),
								Text { name(), style = "body", tone = "inherit", grow = 1 },
								-- (The menu's own check.)
								Menu.check(function(): boolean
									return table.find(levels(), level) ~= nil
								end),
							}
							Glass.style(card, "menu")
							return ui.row(card)
						end,
						on_drag_end = function()
							dragging:set(nil)
						end,
						drop_when = function(payload: any): boolean
							return type(payload) == "table" and payload.organize_level ~= nil and payload.organize_level ~= level
						end,
						on_drag_over = function(payload: any, e)
							local order = order_now()
							local from, here = table.find(order, payload.organize_level), table.find(order, level)
							if not from or not here then
								return
							end
							local past_middle = e.local_y > e.h / 2
							if (from < here and past_middle) or (from > here and not past_middle) then
								move(payload.organize_level, here)
							end
						end,
						on_drop = function(_payload: any) end,
						on_key = function(e: any): boolean?
							if e.alt and (e.key == "ArrowUp" or e.key == "ArrowDown") then
								local here = table.find(order_now(), level) or 1
								move(level, if e.key == "ArrowUp" then here - 1 else here + 1)
								return true
							end
							return nil
						end,
					}
				end
				local rows_order = ui.use_state(full_order(organize_order:peek()))
				ui.effect(function()
					local now = full_order(organize_order:get())
					local was = rows_order:peek()
					if was[1] ~= now[1] or was[2] ~= now[2] then
						rows_order:set(now)
					end
				end)
				local act = act_peek()
				local organize_rows: { Node } = { heading = locale.s("ds.sidebar.view.organize") } :: any
				if act then
					for _, level in order_now() do
						table.insert(
							organize_rows,
							menu_row(if level == "project" then "folder" else "laptop", locale.s(LABEL[level]), function(): boolean
								return table.find(levels(), level) ~= nil
							end, function() end, true)
						)
					end
				end
				if not act then table.insert(
					organize_rows,
					ui.each(
						rows_order,
						level_row,
						{
							key = function(level: string): string
								return level
							end,
							w_full = true,
							gap = "$zeron.list.gap",
							animate = motion.layout({ duration = motion.BASE, ease = motion.EASE }),
						}
					)
				) end
				for _, o in ORGANIZE do
					if o.value == "none" then
						table.insert(
							organize_rows,
							menu_row(o.icon, locale.s(o.label), function(): boolean
								return #levels() == 0
							end, function()
								organize:set({})
							end, act)
						)
					end
				end
				local sort_rows: { Node } = { heading = locale.s("ds.sidebar.view.sort") } :: any
				for _, o in SORT do
					table.insert(
						sort_rows,
						menu_row(o.icon, locale.s(o.label), function(): boolean
							return sort:get() == o.value
						end, function()
							sort:set(o.value)
							view_open:set(false)
						end, act, true)
					)
				end
				local show_rows: { Node } = { heading = locale.s("ds.sidebar.view.show") } :: any
				local ACTIVITY_OWNS: { [string]: boolean } = { keep_active = true, empty_projects = true, archived = true }
				for _, d in SHOW do
					if SHOWN[d.key] and not SHOWN[d.key]() then
						continue
					end
					local st = (details :: any)[d.key] :: State<boolean>
					local owned = act and ACTIVITY_OWNS[d.key] == true
					table.insert(
						show_rows,
						menu_row(d.icon, locale.s(d.label), function(): boolean
							return if owned and d.key == "archived" then true else st:get()
						end, function()
							st:set(not st:peek())
						end, owned)
					)
				end
				local activity_rows: Node? = nil
				if props.activity then
					local on = props.activity
					activity_rows = Menu.Group {
						Menu.Row {
							icon = "inbox",
							label = locale.s("ds.sidebar.view.activity"),
							checked = function(): boolean
								return on:get() == true
							end,
							on_click = function()
								on:set(not on:peek())
								view_open:set(false)
							end,
						},
						if props.on_activity_settings
							then Menu.Row {
								icon = "settings",
								label = locale.s("ds.sidebar.view.activity_settings"),
								on_click = function()
									local open_settings = props.on_activity_settings :: () -> ()
									view_open:set(false)
									open_settings()
								end,
							}
							else nil,
					}
				end
				-- The caller's groups past Show, a rule after each.
				view_more = {}
				if props.view_more then
					for _, g in props.view_more({
						close = function()
							view_open:set(false)
						end,
						menu = open_more,
					}) do
						table.insert(view_more, g)
						table.insert(view_more, Menu.Rule())
					end
				end
				local parts: { [any]: any } = { w_full = true, gap = 0 }
				if activity_rows then
					table.insert(parts, activity_rows)
					table.insert(parts, Menu.Rule())
				end
				for _, g in {
					Menu.Group(organize_rows :: any),
					Menu.Rule(),
					Menu.Group(sort_rows :: any),
					Menu.Rule(),
					Menu.Group(show_rows :: any),
					Menu.Rule(),
				} do
					table.insert(parts, g)
				end
				for _, g in view_more do
					table.insert(parts, g)
				end
				table.insert(parts, Menu.Group {
					Menu.Row {
						label = locale.s("ds.sidebar.view.compact"),
						cursor = "default",
						hover = {},
						active = {},
						trail = { Switch { value = compact, label = locale.s("ds.sidebar.view.compact") } },
					},
					Menu.Row {
						icon = "plus",
						label = locale.s("ds.sidebar.view.create_section"),
						role = "menuitem",
						disabled = act,
						on_click = function()
							view_open:set(false)
							new_section()
						end,
					},
				})
				-- (Taller than the window has room for, it scrolls: as tall as
				-- its rows, at most the window's room.)
				parts.on_resize = function(size: { w: number, h: number })
					if math.abs(size.h - rows_h:peek()) >= 0.5 then
						rows_h:set(size.h)
					end
				end
				local function room_h(): number
					local window = (ui :: any).window
					local state = if type(window) == "table" or type(window) == "userdata" then window.size else nil
					local ok, v = pcall(function(): any
						return if state ~= nil then state:get() else nil
					end)
					local h = if ok and type(v) == "table" and type(v.height) == "number" then v.height else 0
					-- (A window too short to say, a headless host's: no bound.)
					return if h > VIEW_MENU_MIN + VIEW_MENU_CLEAR then h - VIEW_MENU_CLEAR else math.huge
				end
				return ui.scroll {
					id = "sidebar-view-menu-scroll",
					w_full = true,
					-- (Not laid out yet, the first time: as tall as it needs.)
					h = function(): any
						local h = rows_h:get()
						return if h <= 0 then "auto" else math.min(h, room_h())
					end,
					fade = { 8, 8 },
					fade_overflow = true,
					ui.column(parts :: any),
				}
			end,
		}, "menu"))
	end

	do
		local function step_scroll(): boolean
			if dnd.drag:peek() == nil and not dnd.held:peek() then
				return false
			end
			local view = list_view:peek()
			local y = dnd.drag_y
			local view_y = if view then view.y else nil
			local view_h = if view then view.height else nil
			if not view_y or not view_h or not y then
				return true
			end
			local top, bottom = view_y, view_y + view_h
			local step = 0
			if y < top + SCROLL_BAND then
				step = -SCROLL_MAX * math.clamp((top + SCROLL_BAND - y) / SCROLL_BAND, 0, 1)
			elseif y > bottom - SCROLL_BAND then
				step = SCROLL_MAX * math.clamp((y - (bottom - SCROLL_BAND)) / SCROLL_BAND, 0, 1)
			end
			if step == 0 then
				return true
			end
			local most = math.max(0, list_total - (list_view.height or 0))
			local from = list_offset:peek()
			local to = math.clamp(from + step, 0, most)
			if to ~= from then
				list_offset:set(to)
				if dnd.drag:peek() and live.shape then
					hover_at(live.shape :: Shape, live.heights, view_y, y)
				end
			end
			return true
		end
		ui.effect(function()
			if dnd.drag:get() ~= nil or dnd.held:get() then
				ui.every(16, step_scroll)
			end
		end)
	end

	do
		local body_el: any = nil
		local fades_body = not is_island and not props.flat
		if fades_body then
			local folded_was = collapsed:peek()
			ui.effect(function()
				local folded_now = collapsed:get()
				if folded_now == folded_was then
					return
				end
				folded_was = folded_now
				if body_el then
					anime.animate(body_el, motion.content(not folded_now))
				end
			end)
		end
		local function top_inset(): number
			local t = props.top
			if type(t) == "function" then
				return t()
			end
			return t or 0
		end
		local top_prop: any = if type(props.top) == "function" then props.top else (props.top or 0)
		local body: { [any]: any } = {
			id = if fades_body then "sidebar-content" else nil,
			w = function(): number
				return if props.card then ui.raw(math.max(room() - 2, 0), "the sidebar's width inside its card's 1-point edge") else room()
			end,
			on_mount = function(el: any)
				body_el = el
				if fades_body then
					local animate: any = anime.animate
					animate(el, motion.content(not collapsed:peek(), true))
				end
			end,
			h_full = true,
			shrink = 0,
			px = ui.raw(PAD, "its inset, counted in its rows' widths"),
			pt = if props.card
				then ui.raw(PAD, "the card's own inset")
				else function(): number
					return ui.raw(top_inset() + 4, "the title bar's strip over it, then its own inset")
				end,
			gap = "$space.2",
			top,
		}
		if props.notice then
			table.insert(body, props.notice)
		end
		table.insert(body, ui.column {
			id = if is_island then nil else "sidebar",
			provide = { sessions = order },
			w_full = true,
			grow = 1,
			min_h = 0,
			ui.show(function(): boolean
				local ix = index:get()
				local grouped = SessionRow.levels(organize:get())[1] == "project" and #ix.projects > 0
				local loading = props.loading ~= nil and props.loading()
				return not is_island and not loading and not grouped and #ix.everything == 0 and #ix.pinned_ids == 0
			end, Text {
				locale.t("ds.sidebar.empty"),
				style = "footnote",
				tone = "tertiary",
				id = "sidebar-empty",
				px = "$space.2",
				pb = "$space.2",
				shrink = 0,
			}),
			middle,
		})
		local feet: { any } = {}
		if props.tip then
			table.insert(feet, props.tip)
		end
		if foot then
			table.insert(feet, ui.column {
				hook = false,
				w_full = true,
				h = slot_h() + PAD,
				shrink = 0,
				overflow = "hidden",
				foot,
			})
		end
		if #feet > 0 then
			table.insert(body, ui.column { w_full = true, shrink = 0, gap = "$zeron.list.gap", table.unpack(feet) })
		end
		local function edge_handle(gap: number, top_y: any, bottom_y: number): Node
			return ui.div {
				absolute = true,
				-- (Over the gap beside it: the seam's reach inside its middle, and the gap.)
				right = -gap,
				top = top_y,
				bottom = bottom_y,
				w = if props.flat then ui.raw(6, "the rule's grip") else seam.REACH + gap / 2,
				cursor = "col_resize",
				label = locale.t("ds.sidebar.resize"),
				pointer_events = function()
					return if collapsed:get() then "none" else "auto"
				end,
				on_hover = function(inside: boolean)
					resize.over:set(inside)
				end,
				on_press = function(e)
					if e.clicks == 2 and not props.flat then
						wide:set(props.default_width or WIDE)
						if props.on_reset then
							props.on_reset()
						end
						return
					end
					resize.from_x, resize.from_w = e.x, wide:peek()
					resize.active = true
					resize.dragging:set(true)
				end,
				on_pointer_move = function(e)
					if resize.active then
						local want = resize.from_w + e.x - resize.from_x
						if not props.flat then
							resize.drag.at(want, MIN_W, if limit then math.min(MAX_W, limit()) else MAX_W)
						end
						wide:set(math.clamp(want, MIN_W, MAX_W))
					end
				end,
				on_release = function()
					resize.active = false
					resize.dragging:set(false)
					resize.drag.release()
				end,
			}
		end
		local edge_lit = seam.lit(function(): boolean
			return (resize.over:get() or resize.dragging:get()) and not collapsed:get()
		end, resize.drag)
		local root = ui.column {
			id = if is_island then "rail" else nil,
			w = if props.card
				then "100%" :: any
				else card_w,
			hidden = function(): boolean
				return collapsed:get() and shown_w:get() <= 0
			end,
			h_full = true,
			shrink = 0,
			overflow = "hidden",
			relative = true,
			if props.card
				then ui.div {
					absolute = true,
					left = 0,
					right = 0,
					top = top_prop,
					bottom = sizes.FRAME.edge,
					overflow = "hidden",
					rounded = control.PANE.rounded,
					border = control.PANE.border,
					border_color = control.PANE.border_color,
					border_over = true,
					bg = "$zeron.inset.bg",
					ui.column(body),
				}
				else ui.column(body),
			if props.top
				then ui.div {
					id = "sidebar-drag",
					absolute = true,
					left = 0,
					right = 0,
					top = 0,
					h = top_prop,
					window_drag = true,
				}
				else ui.div {},
			ui.div {
				absolute = true,
				left = function(): number
					if props.card then
						return ui.raw(TitleBar.controls_end() - 10 + 8 - 5, "past the title bar's controls, by its group gap")
					end
					local button = (ui.theme.get("zeron.icon_button.md") :: number)
					return room() - PAD - button
				end,
				top = if props.top
					then function(): number
						return TitleBar.middle() - 12
					end
					else PAD,
				opacity = shown_wide,
				pointer_events = function()
					return if collapsed:get() then "none" else "auto"
				end,
				-- (Round it, what its rows open in its place: `view_more`'s menus.)
				ContextMenu {
					label = locale.t("ds.sidebar.view.options"),
					hook = function(open_at)
						more.open = open_at
					end,
					items = function(): { ContextMenu.Entry }?
						local e = more.entries
						more.entries = nil
						return e
					end,
					ui.div {
						id = "sidebar-view-more",
						on_visible = function(_v: boolean, el: Element)
							more.at = el
						end,
						view_menu,
					},
				},
			},
			if props.card
				then nil
				else ui.div {
					absolute = true,
					right = 0,
					top = 0,
					bottom = 0,
					w = control.HAIRLINE,
					pointer_events = "none",
					bg = "$border.strong",
					opacity = edge_lit,
				},
			if props.card then nil else edge_handle(0, 0, 0),
		}
		if not props.card then
			return root
		end
		local gap = (ui.theme.get("zeron.inset.gap") :: number?) or 4
		local card_top = top_prop
		return ui.div {
			relative = true,
			w = card_w,
			hidden = function(): boolean
				return collapsed:get() and shown_w:get() <= 0
			end,
			h_full = true,
			shrink = 0,
			root,
			ui.div {
				absolute = true,
				right = -gap,
				top = card_top,
				bottom = sizes.FRAME.edge,
				w = gap,
				rounded = "$radius.full",
				pointer_events = "none",
				-- (The cards beside it are its edge at rest; the
				-- hairline shows only under the pointer and as it's dragged.
				-- `flat`: nothing beside it, so it stands there at rest.)
				bg = if props.flat
					then function(): string
						return if resize.over:get() or resize.dragging:get() then "$border.strong" else "$border.subtle"
					end
					else "$border.strong",
				opacity = if props.flat then shown_wide else edge_lit,
			},
			edge_handle(gap, card_top, sizes.FRAME.edge),
		}
	end
end)
