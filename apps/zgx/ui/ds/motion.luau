local prefers = require("@self/prefers")

local M = {}

M.reduce = ui.persist("motion_reduce", false)
function M.reduced(): boolean
	return M.reduce:get() or prefers.reduced_motion:get()
end
function M.reduced_now(): boolean
	return M.reduce:peek() or prefers.reduced_motion:peek()
end
M.FADE = 120

-- What loops or arrives slowly, past the duration steps: `blink`, a status's
-- beat; `breathe`, a quiet pulse; `shimmer`, what's on its way; `sweep`, a
-- bar crossing; `marquee`, words too long for their row; `arrive`, a card
-- landing (`arrive_delay` after its first; `settle`, its last move);
-- `scene` and `page`, onboarding's changes.
M.AMBIENT = {
	blink = 200,
	breathe = 700,
	shimmer = 900,
	sweep = 1400,
	marquee = { delay = 700, rest = 1000, least = 900 },
	arrive = 900,
	arrive_delay = 120,
	settle = 820,
	scene = 1000,
	page = 420,
}

-- A movement's duration as motion allows: `ms`, or nothing (reduced).
function M.ms(ms: number): number
	return if M.reduced_now() then 0 else ms
end

local function landed(target: any, opts: { from: any?, to: any? }): any
	if opts.from == nil or opts.to == nil then
		return target
	end
	local function now(): any
		if type(target) == "function" then
			return target()
		elseif type(target) == "userdata" or type(target) == "table" then
			local ok, getter = pcall(function()
				return (target :: any).get
			end)
			if ok and type(getter) == "function" then
				return (target :: any):get()
			end
		end
		return target
	end
	if type(target) == "boolean" then
		return if target then opts.to else opts.from
	end
	return ui.computed(function(): any
		local v = now()
		if type(v) == "boolean" then
			return if v then opts.to else opts.from
		end
		return v
	end)
end

function M.tween(target: any, opts: TweenOptions): any
	return if M.reduced_now() then landed(target, opts :: any) else ui.tween(target, opts)
end

function M.spring(target: any, opts: SpringOptions): any
	return if M.reduced_now() then landed(target, opts :: any) else ui.spring(target, opts)
end

local MOVES = {
	x = true, y = true, translateX = true, translateY = true, translate_x = true, translate_y = true,
	scale = true, scaleX = true, scaleY = true, rotate = true, w = true, h = true, width = true,
	height = true, value = true, left = true, top = true, right = true, bottom = true, blur = true,
}

function M.params<P>(params: P): P
	if not M.reduced_now() then
		return params
	end
	local out = table.clone(params :: any)
	local moves = false
	for k, v in params :: any do
		if MOVES[k] then
			moves = true
		end
		-- (A property with its own timing: that one wins, so it's cut too.)
		if type(v) == "table" and v.duration ~= nil then
			local t = table.clone(v)
			t.duration = if MOVES[k] then 0 else math.min(v.duration, M.FADE)
			t.delay = 0
			out[k] = t
		end
	end
	out.duration = if moves then 0 else math.min((params :: any).duration or M.FADE, M.FADE)
	out.delay = 0
	return out :: P
end

function M.transition(spec: { [string]: any }?): { [string]: any }?
	if not spec or not M.reduced_now() then
		return spec
	end
	local out: { [string]: any } = {}
	for k, v in spec do
		if not MOVES[k] then
			out[k] = v
		end
	end
	out.duration = math.min(spec.duration or M.FADE, M.FADE)
	out.delay = nil
	return out
end

function M.layout(spec: { [string]: any }?): { [string]: any }?
	return if M.reduced_now() then nil else spec
end

M.EASE = "cubicBezier(.25,.1,.25,1)"
M.BASE, M.LONGEST, M.SIDEBAR = 180, 240, 256

function M.duration(distance: number): number
	local scale = math.clamp(math.sqrt(math.abs(distance) / M.SIDEBAR), 1, M.LONGEST / M.BASE)
	return M.BASE * scale
end

M.PANEL_MS = 280
M.PANEL_EASE = "cubicBezier(.22, 1, .36, 1)"
function M.panel(to: number): TableParams
	return { value = to, duration = M.ms(M.PANEL_MS), ease = M.PANEL_EASE }
end

function M.column(from: number, to: number): TableParams
	return { value = to, duration = M.ms(M.duration(to - from)), ease = M.EASE }
end

-- The columns on their way (the sidebar folding, the panel opening): each
-- its step left, the points its width still has to move by, easing to
-- nothing (`glide(name, step)`, a column a name). `landing()`: how far the
-- page beside them still has to widen (narrowing, below zero) as they land,
-- for what lays out once for where it lands rather than at each width on
-- the way (the composer's footer).
local glides: { [string]: State<number> } = {}
function M.glide(name: string, step: State<number>)
	glides[name] = step
end
function M.landing(): number
	local left = 0
	for _, step in glides do
		left += step:get()
	end
	return left
end

-- What moves with the sidebar (its own width is the sidebar's default or
-- near it): for `ui.tween`.
M.sidebar = { duration = M.BASE, ease = M.EASE } :: TweenOptions

M.FADE_FLOOR = 0.3
M.FADE_MS = 150
function M.content(on: boolean, at_once: boolean?, from_floor: boolean?): ElementParams
	local opacity = if on then 1 else M.FADE_FLOOR
	if at_once or M.reduced_now() then
		return { opacity = opacity, duration = 0 } :: any
	end
	local fade: { [string]: any } = { to = opacity, duration = M.FADE_MS, ease = M.EASE }
	if from_floor then
		fade.from = M.FADE_FLOOR
	end
	local params: { [string]: any } = { opacity = fade }
	if on then
		params.x = { from = M.SWEEP, to = 0, duration = M.PANEL_MS, ease = "linear" }
	end
	return params :: any
end
M.SWEEP = 0.01

M.NUDGE, M.BOUNCE_MS, M.BOUNCE_OUT = 5, 220, 0.32
M.SMOOTHSTEP = "cubicBezier(.3333,0,.6667,1)"
function M.bounce(toward: number): TableParams?
	if M.reduced_now() then
		return nil
	end
	return {
		value = {
			{ to = toward * M.NUDGE, duration = M.BOUNCE_MS * M.BOUNCE_OUT, ease = M.SMOOTHSTEP },
			{ to = 0, duration = M.BOUNCE_MS * (1 - M.BOUNCE_OUT), ease = M.SMOOTHSTEP },
		},
	} :: any
end

M.SNAPPY = { open = 250, close = 200, zoom = 200, ease = "out(4)" }

M.HOVER_MS, M.HOVER_EASE = 150, "cubicBezier(.4,0,.2,1)"
function M.hover(): TweenOptions
	return { duration = M.ms(M.HOVER_MS), ease = M.HOVER_EASE }
end


-- Tabs (ds/tabs, ds/tab_strip): a chosen wash gliding to the tab that takes
-- it, a tab let go settling into its place and the tabs beside one making
-- room, all on the control spring (`SPRINGS.control`, below): a `ui.spring`
-- sent somewhere new on the way keeps its speed.
-- That spring as an anime ease, for a tab settling.
function M.tab_ease(): AnimeEase
	return anime.createSpring { stiffness = M.SPRINGS.control.stiffness, damping = M.SPRINGS.control.damping }
end
M.TAB_LIFT = 1.03
M.TAB_LIFT_TWEEN = { duration = 120, ease = "out(3)" } :: TweenOptions
-- The tabs beside one moving, opening or closing slide over on it. (The tab
-- itself comes and goes at once: a chat alone's tab is replaced on each
-- navigation, too often for an entrance.) A strip's chosen wash follows its
-- tab on it too, so the two never drift apart.
function M.tab_slide(): { [string]: any }?
	return M.layout { spring = anime.createSpring(M.SPRINGS.control) }
end
M.TAB_EDGE, M.TAB_EDGE_SPEED = 32, 700

-- The one scale every duration stands on:
--   instant  80   a press answered, a value ticking
--   fast    120   a fade, a crossfade, something leaving
--   base    180   a popup or a row arriving, a toggle
--   slow    240   a sheet, a dialog's panel, a list making room
--   page    320   a page or a step changing
-- Loops and choreography (a shimmer, onboarding's title) keep their own.
export type Step = "instant" | "fast" | "base" | "slow" | "page"
M.STEPS = { instant = 80, fast = 120, base = 180, slow = 240, page = 320 } :: { [Step]: number }
M.STEP_ORDER = { "instant", "fast", "base", "slow", "page" } :: { Step }
-- standard: what moves within the window; enter: what arrives or answers,
-- decelerating; exit: what leaves, accelerating away; hover: the pointer's
-- fade.
export type Curve = "standard" | "enter" | "exit" | "hover"
M.CURVES = { standard = M.EASE, enter = "out(3)", exit = "in(2)", hover = M.HOVER_EASE } :: { [Curve]: string }
M.CURVE_ORDER = { "standard", "enter", "exit", "hover" } :: { Curve }

-- A step as motion allows: nothing with motion reduced (`M.ms`).
function M.d(step: Step): number
	return M.ms(M.STEPS[step])
end

-- The springs: `control`, what a control's part rides when its value
-- changes (a segment's thumb, a switch's knob, a chevron); `mark`, a check
-- or a dot popping in.
export type Spring = "control" | "mark"
M.SPRINGS = {
	control = { stiffness = 420, damping = 30 },
	mark = { stiffness = 520, damping = 26 },
} :: { [Spring]: SpringOptions }
M.SPRING_ORDER = { "control", "mark" } :: { Spring }

-- `spec` (its `from`, `to`) on the spring `name` says.
function M.sprung(spec: any, name: Spring): any
	local out = table.clone(spec)
	out.stiffness = M.SPRINGS[name].stiffness
	out.damping = M.SPRINGS[name].damping
	return out
end

-- An animation's options (a tween's, a presence's enter, exit or animate)
-- timed on `step`, eased on `curve` when given, as motion allows (`M.params`:
-- a move lands at once, a fade is a short crossfade).
-- `enter = motion.timed({ opacity = { 0, 1 }, y = { 8, 0 } }, "base", "enter")`.
function M.timed(spec: any, step: Step, curve: Curve?): any
	local out = table.clone(spec)
	out.duration = M.STEPS[step]
	if curve then
		out.ease = M.CURVES[curve]
	end
	return M.params(out)
end

-- A presence's states giving way in place, one at a time: the next fades
-- in over `fast`, the last out over `instant`. `opts` adds its own (`w_full`).
function M.swap(opts: { [string]: any }?): any
	local out: { [string]: any } = if opts then table.clone(opts) else {}
	out.enter = M.timed({ opacity = { 0, 1 } }, "fast")
	out.exit = M.timed({ opacity = 0 }, "instant", "exit")
	out.mode = "wait"
	return out
end

-- The same with nothing else to say: `ui.tween(x, motion.step("fast"))`.
function M.step(step: Step, curve: Curve?): any
	return M.timed({}, step, curve)
end

return M
