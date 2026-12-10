local M = {}

export type Size = "sm" | "md" | "lg"

M.H = { sm = 28, md = 32, lg = 40 } :: { [Size]: number }
M.RADIUS = { sm = "$radius.md", md = "$radius.lg", lg = "$radius.lg" } :: { [Size]: string }
M.TEXT = { sm = "$font.size.sm", md = "$font.size.md", lg = "$font.size.lg" } :: { [Size]: string }
M.PAD = { sm = "$space.2", md = "$zeron.space.snug", lg = "$space.3" } :: { [Size]: string }
M.PAD_PT = { sm = 8, md = 10, lg = 12 } :: { [Size]: number }
-- The icon sizes (ds/icon_sizes), for what works one into a measure; an
-- `Icon` takes the name itself.
M.ICON = require("@ds/icon_sizes")

export type Step = "xs" | "sm" | "md" | "lg"

-- The one height scale every control stands on, and the corner at each
-- step (a smaller control never takes a larger corner). Chips and glyphs
-- that aren't controls keep theirs (a Tag, a status dot, a checkbox's box).
M.SCALE = { xs = 24, sm = 28, md = 32, lg = 40 } :: { [Step]: number }
M.SCALE_RADIUS = { xs = "$radius.md", sm = "$radius.md", md = "$radius.lg", lg = "$radius.lg" } :: { [Step]: string }

-- A line of a list, a menu or a select's options. A settings row is another
-- pattern (a name over what it does, a control at its end), held at
-- `zeron.settings.row`.
M.ROW = "$zeron.menu.row"

-- A hairline's thickness, whatever draws it, and the round marks set
-- beside a name: a list's bullet, a changed file's dot.
M.HAIRLINE = 1
-- An outline that marks what's chosen or what a drop lands on.
M.RING = 2
-- A status's colour laid as a wash under its words.
M.STATUS_WASH = 0.1
-- What lifts a glyph or a line of words onto its neighbours' optical middle.
M.NUDGE = -0.5
-- How far a status dot hangs past its tile's corner.
M.DOT_OUTSET = -3
M.DOT = { xs = 4, sm = 5, md = 6, lg = 8 }

-- A pane of the window (the sidebar, the page, the panel, Settings' list and
-- page): its corners and its one hairline. Where nothing may move for it,
-- `border_over = true` paints it over what the pane holds.
M.PANE = { rounded = "$zeron.inset.radius", border = M.HAIRLINE, border_color = "$zeron.inset.edge" }

-- How far a 16 glyph or box sits down to centre on an 18 line.
M.GLYPH_DROP = ui.raw(1, "centres a 16 glyph on an 18 line")

-- The negative margins, each named for what it lines up: a piece pulled out
-- over its own padding, or past its container's inset, so what shows lands
-- on an edge the eye already follows.
M.PULL = {
	-- A ×: its box past the corner, its glyph as far from the top as the end,
	-- on the title's line, or on the padding's edge.
	close_to_top = ui.raw(-4, "a ×'s glyph as far from the top as from the end"),
	close_on_title = ui.raw(-2, "centres a × on its title's line"),
	close_on_edge = ui.raw(-4, "a ×'s glyph on the edge, its box past it"),
	close_in_chip = { sm = ui.raw(-4, "a small chip's × in its corner"), md = ui.raw(-6, "a chip's × in its corner") },
	-- A button whose words start on the words above it.
	button_on_text = ui.raw(-6, "a button's label on the text over it"),
	small_button_on_text = ui.raw(-10, "a small button's label on the text's edge"),
	-- A row's wash hanging a step past the words it holds.
	wash_past_text = ui.raw(-8, "a row's wash a step past the text's edge"),
	-- What sits closer than the gap it stands in: a row under a title, a
	-- heading over its text, a lane under a reply, tabs on their rule.
	row_under_title = ui.raw(-8, "up a row's inset, under the title"),
	heading_on_text = ui.raw(-6, "a heading closer to what it heads"),
	lane_under_text = ui.raw(-12, "a lane under the text, not a block gap below it"),
	tabs_on_rule = ui.raw(-4, "a tab bar meets its rule"),
	-- Half the title strip up: centred on the window, as the eye reads it.
	centre_on_window = ui.raw(-38, "half the title strip up"),
}

-- The same, worked out: past a piece's own `padding`, so its words keep the
-- edge; and a row of tiles or faces overlapping by `by`.
function M.past_padding(padding: number): any
	return ui.raw(-padding, "a piece's own padding, its words on the edge")
end

function M.overlap(by: number): any
	return ui.raw(-by, "tiles or faces overlapping")
end

-- A code block's head (a fence's, a diagram's): its height, and the room
-- that keeps a small control as far from its end as from its top and foot.
M.CODE_HEAD = { h = 34, room = (34 - M.SCALE.xs) / 2 }

-- A badge in a state's hue (a pull request's): its height, its wash of the
-- hue, and its glyph and number over that.
M.HUE_BADGE = { h = 16, wash = 0.1, ink = 0.85 }

-- The one wash under the pointer (the README's: one for hover, pressed and
-- selected), as a `hover` style, with the ink it brings up, if any.
function M.wash(ink: string?): Styles
	return { bg = "$hover", color = ink }
end

-- The other hovers more than one control wears: a filled control's firmer
-- wash (with its ink, or the fill alone), a selected one's, which holds, a
-- title bar's, a destructive one's, and the ink alone.
M.WASH_FIRM = { bg = "$zeron.secondary.hover", color = "$text.primary" } :: Styles
M.WASH_FILL = { bg = "$zeron.secondary.hover" } :: Styles
M.WASH_SELECTED = { bg = "$zeron.selected.flat.bg" } :: Styles
M.WASH_BAR = { bg = "$zeron.bar.hover", color = "$zeron.bar.ink" } :: Styles
M.WASH_DANGER = { bg = "$zeron.menu.danger", color = "$danger" } :: Styles
M.INK_UP = { color = "$text.primary" } :: Styles

-- A picture that is its own button has no room for a wash: it fades under
-- the pointer and pressed. `cropped`: what lies outside a crop.
M.FADE = { hover = 0.85, pressed = 0.7, cropped = 0.32 }

-- A control that can't be used: all of it at `$zeron.disabled`, its own ink
-- and fill kept, nothing under the pointer.
M.DISABLED = { opacity = "$zeron.disabled", cursor = "default" } :: Styles

-- The same look for a piece drawn without a recipe, while `disabled` (a
-- value, a state or a function) holds; nil when nothing can disable it.
function M.faded(disabled: unknown): any
	if disabled == nil or disabled == false then
		return nil
	end
	return function(): any
		return if M.value(disabled) == true then "$zeron.disabled" else nil
	end
end

-- Arrowing onto an option of a one-Tab-stop group (radios, segments, tabs)
-- chooses it; focus landing there any other way (a click, a rebuild giving
-- it back) doesn't. An option's `on_key` is `note_arrow`, and its `on_focus`
-- asks `arrowed`.
local ARROWS = { ArrowLeft = true, ArrowRight = true, ArrowUp = true, ArrowDown = true, Home = true, End = true }
local arrowing = false
function M.note_arrow(e: any): boolean
	if ARROWS[e.key] then
		arrowing = true
		ui.after(0, function()
			arrowing = false
		end)
	end
	return false
end

function M.arrowed(): boolean
	return arrowing
end

-- A mark's tile: its corner a quarter of its side, at any size.
function M.tile_radius(size: number): any
	return ui.raw(size * 0.25, "a mark tile's radius scales with it")
end

local PILL = 9999

local function points(v: any): number
	if type(v) == "number" then
		return v
	elseif v == "$radius.full" then
		return PILL
	end
	return (ui.theme.get(string.sub(v, 2)) :: number?) or 0
end

function M.nest(outer: any, ...: any): number
	local r = points(outer)
	if r >= PILL then
		return PILL
	end
	for _, inset in { ... } do
		r -= points(inset)
	end
	return math.max(0, r)
end

-- The same as a `rounded` prop: worked out, so off the radius scale.
function M.nested(outer: any, ...: any): any
	return ui.raw(M.nest(outer, ...), "concentric: its container's corner less the inset")
end

-- A box that holds controls: its corner, the one inset on all four of its
-- sides (a `border` adds to it), and what follows from those: every radius
-- token inside takes the nested corner, so a Button or an IconButton in it,
-- whoever built them, comes out concentric in all its states without being
-- told. Adds them to `props`, and returns it.
function M.contain(props: { [any]: any }, box: { radius: any, inset: any, border: number? }): { [any]: any }
	local inner = M.nest(box.radius, box.border or 0, box.inset)
	props.rounded = box.radius
	props.p = box.inset
	props.theme = {
		radius = { sm = inner, md = inner, lg = inner, xl = inner },
		zeron = { icon_button = { radius = inner } },
	}
	return props
end

M.ring = {
	outline = "$zeron.focus.width",
	outline_color = "$zeron.focus.ring",
	outline_offset = "$zeron.focus.offset",
	border = 0,
} :: Styles

-- The same ring inside the edge, for a row its container clips at its
-- sides (a card's list row, a settings row): it sits over the row's edge.
M.ring_inset = {
	outline = "$zeron.focus.width",
	outline_color = "$zeron.focus.ring",
	outline_offset = -2,
	border = 0,
} :: Styles

-- The same ring round words with no padding of their own (a fold's "Show
-- more", a group's title): further out, the words staying on their edge.
M.ring_clear = {
	outline = "$zeron.focus.width",
	outline_color = "$zeron.focus.ring",
	outline_offset = 3,
	border = 0,
} :: Styles

-- The same ring on a box whose border is its own (a field-shaped button, a
-- swatch's chosen edge): the border stays.
M.ring_over = {
	outline = "$zeron.focus.width",
	outline_color = "$zeron.focus.ring",
	outline_offset = "$zeron.focus.offset",
} :: Styles

-- The same ring drawn by a box whose focus is inside it (a field's frame
-- around its input): while `on` says so, invalid in the danger's.
function M.ring_when(on: () -> boolean, invalid: (() -> boolean)?): { [string]: any }
	return {
		outline = function()
			return if on() then "$zeron.focus.width" else 0
		end,
		outline_offset = "$zeron.focus.offset",
		outline_color = function()
			return if invalid and invalid() then "$zeron.focus.error" else "$zeron.focus.ring"
		end,
	}
end

type Getter<T> = { get: (self: unknown) -> T }

export type Live<T> = T | Readable<T> | (() -> T)

local function is_state(v: unknown): boolean
	if type(v) == "userdata" then
		local ok, getter = pcall(function()
			return (v :: any).get
		end)
		return ok and type(getter) == "function"
	end
	return type(v) == "table" and getmetatable(v :: any) ~= nil and type((v :: any).get) == "function"
end

M.is_readable = is_state

function M.value(v: unknown): unknown
	if type(v) == "function" then
		v = (v :: () -> unknown)()
	end
	if is_state(v) then
		return (v :: Getter<unknown>):get()
	end
	return v
end

function M.dim(disabled: unknown): boolean | () -> boolean
	if disabled == nil or disabled == false then
		return false
	elseif disabled == true then
		return true
	end
	return function(): boolean
		return M.value(disabled) == true
	end
end

function M.is_message(v: unknown): boolean
	return typeof(v) == "MessageUd"
end

function M.text(v: unknown): string?
	if v == nil then
		return nil
	end
	local now = M.value(v)
	return if now == nil then nil else tostring(now)
end

function M.read(v: Props_error): string?
	return M.text(v)
end

function M.follow<T>(v: T | Readable<T> | (() -> T)): T | (() -> T)
	if type(v) == "function" then
		return v :: () -> T
	elseif is_state(v) then
		local state = v :: Getter<T>
		return function()
			return state:get()
		end
	end
	return v :: T
end

-- How deep a list's or a small panel's edges fade.
M.SCROLL_FADE = 12

-- A scroll's edge fades, for a list (whose runs past its edges zgx doesn't
-- measure, so `fade_overflow` can't say): each as deep as there is more past
-- it that way, easing out as an end comes. `over`: how far its content runs
-- past its view.
function M.edge_fades(offset: State<number>, over: () -> number, depth: number?): () -> { number }
	local d = depth or M.SCROLL_FADE
	return function(): { number }
		local o = offset:get()
		return { math.min(o, d), math.min(math.max(0, over() - o), d) }
	end
end

return M
