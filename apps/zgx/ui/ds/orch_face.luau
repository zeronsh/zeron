-- Zimmer's faces (zimmer-v3 apps/desktop/ui/kit/presence/presence.luau), copied for the
-- Orchestrators: its presence tokens are constants here.
-- agent/presence: an Agent's face. The mark's pill (a stadium, radius half the
-- height) filled with the Agent's own fluid, at the seven presence sizes; its
-- identity is a seed and a hue, Home is the same fluid in ember, and a state is
-- only how the fluid moves and where its light sits (3.1 to 3.9).
--
--   Presence { size = "card", seed = 52731, hue = "iris", state = "working" }
--   Presence { size = "sidebar", home = true, state = agent_state }   -- a State: changes flow
--
-- A change runs in Rust: the face is rebuilt from the old state's flow and the
-- shader's progress lane is tweened to the new one over the change's duration
-- (presence.shift, settle, flow_in, freeze). The loops (drift, vortex,
-- flow, swell, hesitation, breath) run on the shader clock while the face shows
-- and hold after 60 s. Under Reduce Motion a state is a still and a change is a
-- presence.reduced_fade crossfade.
local fluid = require("@self/orch_face_fluid")
local motion = require("@self/motion")
local control = require("@self/control")

-- A living pill's face (P.2): the plain pill on the refined finish, or one of ten.
export type Look = "plain" | "quiet" | "round" | "solo" | "sly" | "wide" | "bold" | "smile" | "kawaii"
export type Status =
	"idle"
	| "thinking"
	| "working"
	| "waits"
	| "stuck"
	| "done"
	| "offline"
	-- Working, said by the kind of work its tool does (the Runtime's `doing`).
	| "reading"
	| "writing"
	| "searching"
	| "running"
	| "browsing"
	| "delegating"
-- What a face is made of (orch_hue.face_material, the person's choice for every face).
export type Material = "solid" | "glass" | "pixel"
export type Size = "tab" | "row" | "island" | "sidebar" | "live" | "card" | "hero"
export type Hue =
	"cherry"
	| "sand"
	| "citron"
	| "lime"
	| "sage"
	| "mint"
	| "lagoon"
	| "sky"
	| "cobalt"
	| "iris"
	| "orchid"
	| "rose"
	| "graphite"
	-- Home starts in it; any Agent can wear it. Not in `hues`, which lists the wheel.
	| "ember"
	-- The wheel's orange between ember and sand, added after them in the shader's order.
	| "amber"
export type Value<T> = T | State<T> | (() -> T)
-- A call's states (3.10): the face as the voice surface.
export type CallState =
	"connecting"
	| "listening"
	| "you_speak"
	| "thinking"
	| "it_speaks"
	| "interrupted"
	| "muted"
	| "ended"

export type Props = {
	-- One of the presence sizes (presence.size.* × presence.h.*); `card` by default.
	size: Size?,
	-- A tall slot: the pill on its side, never a crop.
	vertical: boolean?,
	-- The genome: the composition (0 to 1048575) and the hue (else read from the seed).
	seed: number?,
	hue: Hue?,
	-- The second hue, in degrees (else the hue ± 28°, by a bit of the seed).
	hue2: number?,
	-- Home: the same fluid in Zimmer's ember (hue 42, second hue 62, seed 203).
	home: boolean?,
	-- A living pill (P.1 to P.6): the refined finish and this face, drawn in a 44 by 34 box that
	-- leaves the body room to hop and holds its own floor shadow. Give that box as w and h.
	look: Look?,
	-- The state, or a State/function of it: a change then flows from one to the next.
	state: Value<Status>?,
	-- A still in the middle of a change (3.9's frames): from this state, at this progress.
	from: Status?,
	progress: number?,
	-- A loop's still (0 to 1) when it does not run.
	phase: number?,
	-- Whether the loops run while the face shows (true by default; never under Reduce Motion).
	live: boolean?,
	-- The night ramp, forced on or off; by default the subtree's theme says.
	night: boolean?,
	-- What it is made of: solid (matte, its shadow under it), glass (its rim and its shadow let
	-- what is behind show through) or pixel (a sprite in its own few colours, ringed in its ink).
	-- Glass by default.
	material: Material?,
	-- Genome overrides (3.3): 3 to 5 pools, how much it speckles, how much rests along the foot.
	pools: number?,
	grain: number?,
	ground: number?,
	-- The fluid over the whole box, no pill, edge or volume (an aura behind a card); give w and h.
	field: boolean?,
	w: number?,
	h: number?,
	-- The host's drop shadow in the Agent's hue (ember while it waits, none offline).
	shadow: boolean?,
	-- The hairline every picture gets (zimmer.image_edge), as Pen draws it; not a stroke of the face.
	edge: boolean?,
	-- The voice surface (kit.voice.Orb sets these): the call's state and the two voices' levels (0 to 1).
	call: CallState?,
	agent_level: number?,
	user_level: number?,
	-- The accessible name ("Thesis, working"): a face alone says nothing.
	label: (string | State<string> | () -> string)?,
	id: string?,
	class: string?,
}

local M = {}

-- In the shader's order.
M.statuses = {
	"idle",
	"thinking",
	"working",
	"waits",
	"stuck",
	"done",
	"offline",
	"reading",
	"writing",
	"searching",
	"running",
	"browsing",
	"delegating",
} :: { Status }
-- The ways of working, from what its tool does: each moves the face its own way.
M.doings = { "reading", "writing", "searching", "running", "browsing", "delegating" } :: { Status }
M.sizes = { "tab", "row", "island", "sidebar", "live", "card", "hero" } :: { Size }
-- Around the wheel, then the two that hold less colour; the shader's hueAt is in this order.
M.hues = {
	"cherry",
	"sand",
	"citron",
	"lime",
	"sage",
	"mint",
	"lagoon",
	"sky",
	"cobalt",
	"iris",
	"orchid",
	"rose",
	"graphite",
} :: { Hue }
-- The hues a seed draws from when it was given none: the first eight, so no Agent changes colour.
M.seeded_hues = { "citron", "sage", "lagoon", "sky", "cobalt", "iris", "orchid", "rose" } :: { Hue }
M.looks = {
	"plain",
	"quiet",
	"round",
	"solo",
	"sly",
	"wide",
	"bold",
	"smile",
	"kawaii",
} :: { Look }
-- The face an Agent wears when it was given none (a fresh account's Home, an Agent
-- from before faces): one of the first six faces, drawn from its seed, else its id,
-- so it is the same wherever it shows and never changes. Never the plain pill, which is only chosen.
function M.face_for(seed: number?, id: string?): Look
	local n = seed
	if n == nil then
		n = 0
		local key = id or ""
		for i = 1, #key do
			n = (n * 31 + string.byte(key, i)) % 1048576
		end
	end
	-- (From the faces offered, so the Orchestrators show them all.)
	return M.offered[1 + math.floor(n :: number) % #M.offered]
end

M.material_names = { solid = "Solid", glass = "Glass", pixel = "Pixel" } :: { [string]: string }
M.look_names = {
	plain = "Plain",
	quiet = "Quiet",
	round = "Round",
	solo = "Solo",
	sly = "Sly",
	wide = "Wide",
	bold = "Bold",
	smile = "Smile",
	kawaii = "Kawaii",
} :: { [Look]: string }
M.calls = {
	"connecting",
	"listening",
	"you_speak",
	"thinking",
	"it_speaks",
	"interrupted",
	"muted",
	"ended",
} :: { CallState }

local STATE_INDEX: { [string]: number } = {}
for i, name in M.statuses do
	STATE_INDEX[name] = i - 1
end
local CALL_INDEX: { [string]: number } = {}
for i, name in M.calls do
	CALL_INDEX[name] = i - 1
end
-- (Zeron offers the eight drawn faces. The realistic ones (soft, toon, the film oval), the
-- anime ones and Zeron's own (its logo's tiles for eyes) were tried here and retired; an
-- orchestrator that wore one wears its own drawn
-- face instead.)
M.retired =
	{ soft = true, toon = true, film_oval = true, sparkle = true, sharp = true, stern = true, zeron = true } :: { [string]: boolean }
M.offered = {} :: { Look }
for i = 2, #M.looks do
	table.insert(M.offered, M.looks[i])
end
local LOOK_INDEX: { [string]: number } = {}
for i, name in M.looks do
	LOOK_INDEX[name] = i
end
local HUE_INDEX: { [string]: number } = {}
for i, name in M.hues do
	HUE_INDEX[name] = i - 1
end
HUE_INDEX.ember = #M.hues
HUE_INDEX.amber = #M.hues + 1

-- The words for a state, as 3.2 names them.
M.names = {
	idle = "Idle",
	thinking = "Thinking",
	working = "Working",
	waits = "Waits on you",
	stuck = "Stuck",
	done = "Done",
	offline = "Offline",
	reading = "Reading",
	writing = "Writing",
	searching = "Searching",
	running = "Running a command",
	browsing = "Browsing",
	delegating = "Handing off",
} :: { [Status]: string }

-- A size's width, height and radius, as numbers (the tokens hold one value in every mode).
local BOX: { [string]: { number } } = {
	tab = { 16, 10, 5 },
	row = { 24, 14, 7 },
	island = { 28, 16, 8 },
	sidebar = { 40, 24, 12 },
	live = { 54, 32, 16 },
	card = { 96, 56, 28 },
	hero = { 240, 142, 71 },
}
function M.box(size: Size): (number, number, number)
	local b = BOX[size]
	return b[1], b[2], b[3]
end

-- The f32 arithmetic hash the shader reads its genome with, so script and GPU agree.
local function f32(x: number): number
	local v: any = string.unpack("<f", string.pack("<f", x))
	return v
end
local function fract(x: number): number
	return f32(x - math.floor(x))
end
local function hash11(q: number): number
	local p = fract(f32(f32(q) * f32(0.1031)))
	p = f32(p * f32(p + f32(33.33)))
	p = f32(p * f32(p + p))
	return fract(p)
end

-- The hue a seed draws when none is given (the shader's `hueAt(hash11(seed + 1.3) × 8)`).
function M.hue_of(seed: number): Hue
	local s = f32(math.floor(seed) + 0.5)
	return M.seeded_hues[math.floor(hash11(f32(s + 1.3)) * 8) + 1]
end

-- The shadow's colour token: the hue's, Home's, ember while it waits, none offline.
function M.shadow_token(props: { hue: Hue?, home: boolean?, seed: number? }, status: Status): string?
	if status == "offline" then
		return nil
	elseif status == "waits" then
		return "$presence.shadow.waits"
	elseif props.home or props.hue == "ember" then
		return "$presence.shadow.home"
	end
	return `$presence.shadow.{props.hue or M.hue_of(props.seed or 0)}`
end

-- Pen's uniforms for a face: what the drafted boards pass to agent-presence.glsl. A change's two
-- clocks (presence's `plan`): where the state it leaves was in its loop (`from_t`, s) and where
-- the change's own clock starts (`base`, s).
function M.uniforms(
	props: Props,
	status: Status,
	from: Status?,
	progress: number?,
	live: boolean,
	from_t: number?,
	base: number?
): { [string]: number | string }
	local u: { [string]: number | string } = {
		u_seed = props.seed or 0,
		u_hue_index = if props.hue then HUE_INDEX[props.hue] else -1,
		u_home = if props.home then 1 else 0,
		u_state = STATE_INDEX[status],
		u_from = STATE_INDEX[(from or status) :: string],
		u_progress = progress or 1,
		u_phase = props.phase or 0.4,
		u_live = if live then 1 else 0,
		u_field = if props.field then 1 else 0,
		u_pools = props.pools or -1,
		u_grain_gene = props.grain or -1,
		u_ground_gene = props.ground or -1,
		u_hue2 = props.hue2 or -1,
		u_look = if props.look then LOOK_INDEX[props.look] else 0,
		u_quiet = if props.look then 1 else 0,
		u_from_t = from_t or 0,
		u_base = base or 0,
	}
	u.u_glass = if props.material == "solid" then 0 else 1
	u.u_pixel = if props.material == "pixel" then 1 else 0
	if props.night ~= nil then
		u.u_night = if props.night then 1 else 0
	end
	if props.call then
		u.u_call = 1
		u.u_call_state = CALL_INDEX[props.call]
		u.u_agent_level = props.agent_level or 0.6
		u.u_user_level = props.user_level or 0.6
	end
	return u
end

-- How long a change to this state takes (ms). Its shape is the shader's (`changeK`, `entrance`):
-- the face leaves at once and lands soft, and one that hops gathers itself first; each reads
-- within its first quarter second, and the next change can take it over at any frame.
function M.change(from: Status, to: Status): number
	if to == "waits" then
		return 440
	elseif to == "done" then
		return 480
	elseif to == "offline" then
		return 520
	elseif from == "offline" then
		return 480
	elseif to == "stuck" then
		return 380
	end
	return 320
end

-- What a living pill does, at no cost while nothing happens. Movement means activity: an Agent
-- at work moves on a short loop; idle it only blinks now and then, in its own way (the shader's
-- `rest`), on a timer (`BLINKS`); waiting on you or done it hops once as the state begins, then
-- holds still; stuck and offline hold still. Its own gesture is for the pointer
-- (`NOTICES`). The loops are declared: zgx draws them once into a small sheet and Core Animation
-- plays it, so they take no frame, no wake and no CPU from the app (but in a layer, the
-- sidebar's, where they tick).
local MOVES: { [Status]: { period: number, fps: number } } = {
	thinking = { period = 2.4, fps = 20 },
	working = { period = 1.92, fps = 20 },
	reading = { period = 2.4, fps = 20 },
	writing = { period = 1.6, fps = 20 },
	searching = { period = 2.4, fps = 20 },
	running = { period = 2.0, fps = 20 },
	browsing = { period = 3.0, fps = 20 },
	delegating = { period = 2.4, fps = 20 },
}
-- An idle face's blinks: about every `every` seconds, each gap drawn afresh between a quarter of
-- it and nearly twice it, so a face never blinks like a clock; now and then a double blink
-- (`double`, its chance). `pace` is the shader's blinkPace (Quiet's slow blink, Bold's quick
-- one): it sets the clip's length.
local BLINKS: { [string]: { every: number, double: number, pace: number } } = {
	quiet = { every = 14, double = 0, pace = 0.74 },
	round = { every = 10, double = 0.5, pace = 1 },
	solo = { every = 12, double = 0.15, pace = 1 },
	sly = { every = 12.5, double = 0.1, pace = 1 },
	wide = { every = 10, double = 0.25, pace = 1 },
	bold = { every = 12, double = 0.1, pace = 1.18 },
	smile = { every = 11, double = 0.2, pace = 1 },
	kawaii = { every = 10.5, double = 0.3, pace = 1 },
}
-- (A blink's clip, as the shader's blinkCurve runs it: one blink, or two 0.36 s apart.)
local BLINK_S, DOUBLE_S = 0.32, 0.68
local GESTURE_FPS = 30
-- A change of state is drawn at this rate (pixel art at its own): no more frames than it shows.
local CHANGE_FPS = 30
-- Pixel art moves as sprites do, a step at a time: fewer frames, and smaller sheets to bake.
local PIXEL_FPS = 12

-- What a face does when the pointer comes over it, a secondary answer that never
-- changes its state: the shader's clock from 20 s (`pose`, "Noticed"), once.
local NOTICES: { [Status]: boolean } = { idle = true, waits = true, done = true }
local NOTICE_MS = 1600
local NOTICE_AT = 20

-- The printed faces move only on the styleguide's boards, which show their motion.
M.specimens = false

-- A number from 0 to 1 drawn from two, the same each time.
local function rand(a: number, b: number): number
	local x = math.sin(a * 12.9898 + b * 78.233) * 43758.5453
	return x - math.floor(x)
end

-- Where a face is in a loop of `period` ms at `now`: its own moment, from its seed, the same
-- wherever it shows and whenever it starts, so a loop picks up where a change left it and two
-- faces of one Agent move as one.
local function loop_at(seed: number?, period: number, now: number): number
	return (now + (seed or 0) * 97) % period
end

-- When a face next blinks after `now` (ms), and whether twice. Time is cut in spans of `every`,
-- each its own moment for each face (from its seed): a face blinks alike wherever it shows,
-- and two faces seldom together.
local function next_blink(
	seed: number,
	b: { every: number, double: number, pace: number },
	now: number
): (number, boolean)
	local span = b.every * 1000
	local off = rand(seed, 0.5) * span
	local j = math.floor((now + off) / span)
	local at, k = 0, j
	while true do
		at = k * span - off + span * (0.12 + 0.76 * rand(seed, k))
		if at > now + 20 then
			break
		end
		k += 1
	end
	return at, rand(seed + 0.31, k) < b.double
end

-- A change starts up to 70 ms late, by the face's seed and look, so faces that change together
-- ripple rather than move as one; two faces of one Agent still move together.
local function stagger(seed: number?, look: string?): number
	return math.floor(rand(seed or 0, (LOOK_INDEX[look or ""] or 0) + 0.7) * 70)
end

-- Starts what a shown face does, and returns how to stop it: `stop(true)` leaves its
-- animation to the clip that takes it over (a notice).
local function play(el: Element, props: Props, status: Status): (boolean?) -> ()
	local pixel = props.material == "pixel"
	local moves = if props.look == "plain" then nil else MOVES[status]
	if moves then
		local period = moves.period * 1000
		local anim: any = anime.animate(el, {
			shaderTime = { 0, moves.period },
			duration = period,
			loop = true,
			ease = "linear",
			frameRate = if pixel then PIXEL_FPS else moves.fps,
		})
		anim.currentTime = loop_at(props.seed, period, ui.now())
		return function(keep: boolean?)
			if not keep then
				anime.utils.remove(el)
			end
		end
	end
	local blink = if status == "idle" and props.look ~= "plain" then BLINKS[(props.look or "") :: string] else nil
	if not blink then
		return function(_: boolean?) end
	end
	local b = blink :: { every: number, double: number, pace: number }
	local seed = props.seed or 0
	-- A blink now and then, on a timer: between two nothing draws. (A loop resting between them
	-- would keep the window drawing wherever zgx can't bake it: in the sidebar's layer, or among
	-- more faces than its sheets hold.)
	local cancel: (() -> ())? = nil
	local playing = false
	local function blink_once(double: boolean)
		-- (One at a time: a clock that catches up fires its missed timer late, never twice.)
		if playing then
			return
		end
		playing = true
		local from = if double then 10 else 0
		local length = (if double then DOUBLE_S else BLINK_S) / b.pace
		anime.animate(el, {
			shaderTime = { from, from + length },
			duration = length * 1000,
			ease = "linear",
			frameRate = if pixel then PIXEL_FPS else GESTURE_FPS,
			-- (Its clock back at the start: a capped clip's last frame can fall short of its end,
			-- and its face would hold there, mid-blink.)
			onComplete = function()
				playing = false
				anime.utils.set(el, { shaderTime = 0 })
			end,
		})
	end
	local function schedule()
		local now = ui.now()
		local at, double = next_blink(seed, b, now)
		cancel = ui.after(at - now, function()
			cancel = nil
			blink_once(double)
			schedule()
		end)
	end
	-- (Still until then, at its clip's start: its clock may hold where a change or a notice left it.)
	anime.utils.set(el, { shaderTime = 0 })
	schedule()
	return function(keep: boolean?)
		if cancel then
			(cancel :: () -> ())()
			cancel = nil
		end
		if not keep then
			anime.utils.remove(el)
			anime.utils.set(el, { shaderTime = 0 })
		end
	end
end

-- What a face shows for a state: a still (Reduce Motion, the first state, a fixed state) or a
-- change from the previous state over `duration` ms, `delay` ms late, its clocks as
-- `M.uniforms` takes them.
export type Plan = {
	from: Status?,
	progress: number?,
	live: boolean,
	duration: number?,
	delay: number?,
	from_t: number?,
	base: number?,
}

function M.plan(props: Props, status: Status, previous: Status?, reduced: boolean, now: number?): Plan
	local live = props.live ~= false and not reduced
	if reduced or previous == nil or previous == status then
		return { from = props.from, progress = props.progress, live = live }
	end
	local t = now or ui.now()
	local duration = M.change(previous, status)
	local delay = stagger(props.seed, props.look)
	-- The change's clock runs from now to its end, a second a second: the state it leaves goes on
	-- from where its loop is now (`from_t`), and a state that moves is already where its loop is
	-- (`base`), so its loop takes over on the change's last frame. A still one's clock runs up to 0,
	-- where it rests.
	local leaving, coming = MOVES[previous], MOVES[status]
	local from_t = if leaving and live then loop_at(props.seed, leaving.period * 1000, t) / 1000 else 0
	local base = if coming and live
		then loop_at(props.seed, coming.period * 1000, t) / 1000
		else -(delay + duration) / 1000
	return {
		from = previous,
		progress = 0,
		live = live,
		duration = duration,
		delay = delay,
		from_t = from_t,
		base = base,
	}
end

-- The face node itself, for kits that build on it (the call's orb).
function M.face(props: Props, status: Status, plan: Plan, on_mount: ((Element) -> ())?): Node
	local from, progress, live = plan.from, plan.progress, plan.live
	local w, h, r
	if props.field then
		w, h, r = props.w or 240, props.h or 142, 0
	else
		w, h, r = M.box(props.size or "card")
		w, h = props.w or w, props.h or h
		if props.h then
			r = h / 2
		end
	end
	if props.vertical then
		w, h = h, w
	end
	local seen = if from and progress and progress < 1 and not on_mount then from else status
	-- A change is drawn from its start: the first frame shows where it comes from (progress 0), not
	-- where it goes, before its tween has taken the lane.
	local changing = on_mount ~= nil and from ~= nil
	local living = props.look ~= nil
	if living then
		r = 0
	end
	local shadow_colour = if props.shadow == false
			or living
			or props.field
			or props.call == "ended"
		then nil
		else M.shadow_token(props, seen)
	local short = math.min(w, h)
	local stop: ((boolean?) -> ())? = nil
	local started = 0
	local shown: Element? = nil
	local noticing = false
	-- (Until then its change plays: a loop, a blink or a notice waits for it. Never longer than the
	-- change, whatever the clock does meanwhile: a test's frozen clock stands in 2000.)
	local settle = if changing then (plan.delay or 0) + (plan.duration or 0) else 0
	local settled_at = ui.now() + settle
	local function settling(): number
		return math.clamp(settled_at - ui.now(), 0, settle)
	end
	local fps = if props.material == "pixel" then PIXEL_FPS else GESTURE_FPS
	return ui.div {
		id = props.id,
		class = props.class,
		w = w,
		h = h,
		shrink = 0,
		rounded = ui.raw(r, "presence.r.*: half the height"),
		bg_shader = fluid.shader,
		shader_params = fluid.pack(
			M.uniforms(
				props,
				status,
				from,
				if on_mount and not changing then 1 else progress,
				if living then live and props.look ~= "plain" else live,
				plan.from_t,
				plan.base
			)
		),
		shader_clock = not living and live and M.specimens,
		on_visible = if living and live
			then function(visible: boolean, el: Element)
				shown = if visible then el else nil
				if stop then
					stop()
					stop = nil
				end
				started += 1
				if visible then
					-- After a change of state: a loop can't bake while its look still moves.
					local at = started
					ui.after(settling(), function()
						if at == started then
							stop = play(el, props, status)
						end
					end)
				end
			end
			else nil,
		on_hover = if living
				and live
				and NOTICES[status]
				and props.look ~= "plain"
			then function(over: boolean)
				local el = shown
				if not over or not el or noticing or settling() > 0 then
					return
				end
				noticing = true
				-- The clip replaces the loop on the same property (anime's default
				-- composition); removing the loop first would take the clip with it. A
				-- blink's timer stops: the clip's end starts another.
				if stop then
					stop(true)
				end
				stop = nil
				started += 1
				local at = started
				anime.animate(el, {
					shaderTime = { NOTICE_AT, NOTICE_AT + NOTICE_MS / 1000 },
					duration = NOTICE_MS,
					ease = "linear",
					frameRate = fps,
					onComplete = function()
						noticing = false
						-- (Back at rest whatever comes next: the face shown again or anew meanwhile
						-- would otherwise hold the gesture's last frame, its eyes narrowed or away.)
						anime.utils.set(el, { shaderTime = 0 })
						if at == started and shown == el then
							stop = play(el, props, status)
						end
					end,
				})
			end
			else nil,
		shadow = if shadow_colour
			then ui.raw({
				x = 0,
				y = short * 0.07,
				blur = short * 0.2,
				spread = 0,
				color = shadow_colour,
			}, "presence.shadow.y and .blur × the height")
			else nil,
		border = if props.edge == false or living then nil else control.HAIRLINE,
		border_color = if props.edge == false or living then nil else "$border.strong",
		role = "img",
		label = props.label or M.names[status],
		on_mount = on_mount,
	}
end

local function reader(v: Value<string>?): (() -> string)?
	if v == nil or type(v) ~= "function" and type(v) ~= "table" and type(v) ~= "userdata" then
		return nil
	elseif type(v) == "function" then
		return v :: () -> string
	end
	local s = v :: State<string>
	return function()
		return s:get()
	end
end

-- Follows a value that changes: `build(value, previous, reduced)` makes the face for each new
-- value; with motion reduced (macOS's or Zeron's own, ds/motion) one face crossfades into the
-- next, within motion.FADE.
function M.follow(value: Value<string>, build: (value: any, previous: any, reduced: boolean) -> Node): Node
	local read = reader(value)
	if not read then
		local fixed = value :: string
		return ui.presence(motion.reduced, function(reduced: boolean)
			return build(fixed, nil, reduced)
		end)
	end
	local follow = read
	local last: string? = nil
	return ui.presence(motion.reduced, function(reduced: boolean)
		return ui.presence(
			follow,
			function(current: string)
				local previous = last
				last = current
				return build(current, previous, reduced)
			end,
			-- (The new face comes in quickly and the old one goes late, so the two never let the window
			-- show through.)
			if reduced
				then {
					enter = { opacity = { 0, 1 }, duration = motion.FADE, ease = "out(2)" },
					exit = { opacity = 0, duration = motion.FADE, ease = "in(3)" },
				}
				else nil
		)
	end)
end

-- A change on the face's two lanes, in Rust, at `fps`: its progress (shaderParam15, evenly from 0
-- to 1 once its `delay` is over: the shader shapes it) and its own clock (shaderTime, from `base`,
-- from now). The face's own params hold the start, so its first frame is where the change comes
-- from; the end is set once its time is up, so a face the change never reached because it was
-- out of view shows the new state.
function M.tween(plan: Plan, fps: number): (Element) -> ()
	local duration, delay, base = plan.duration or 0, plan.delay or 0, plan.base or 0
	return function(el: Element)
		anime.utils.set(el, { shaderTime = base })
		anime.animate(el, {
			shaderParam15 = { from = 0, to = 1, duration = duration, delay = delay },
			shaderTime = { from = base, to = base + (delay + duration) / 1000, duration = delay + duration },
			duration = delay + duration,
			ease = "linear",
			frameRate = fps,
		})
		ui.after(delay + duration, function()
			anime.utils.set(el, { shaderParam15 = 1 })
		end)
	end
end

-- A face given no look wears its own (face_for), never the bare fluid: the pill
-- keeps its slot and the living pill is laid over it in its larger box, as
-- rail.Face lays it, so nothing around it moves. Auras (field), the voice
-- surface (call) and a pill chosen plain keep the fluid alone.
local function drawn(props: Props): Node
	-- The change in flight: one taken over early starts from where the face still mostly was
	-- (the state it was leaving), never from a pose it hadn't reached. (The shader's changeK is
	-- past half way a fifth of the way in.)
	local leaving: Status? = nil
	local since, till = 0, 0
	local fps = if props.material == "pixel" then PIXEL_FPS else CHANGE_FPS
	return M.follow(
		(props.state or "idle") :: Value<string>,
		function(status: Status, previous: Status?, reduced: boolean): Node
			local now = ui.now()
			local from = previous
			if previous and leaving and now - since > -100 and now - since < 0.2 * (till - since) then
				from = leaving
			end
			local plan = M.plan(props, status, from, reduced, now)
			if plan.duration then
				leaving = from
				since = now + (plan.delay or 0)
				till = since + (plan.duration :: number)
			else
				leaving = nil
			end
			local tween = if plan.duration then M.tween(plan, fps) else nil
			return M.face(props, status, plan, tween)
		end
	)
end

local function living(props: Props): Node
	local w, h
	if props.w then
		w, h = props.w, props.h or props.w
	else
		w = M.box(props.size or "card")
		h = w
	end
	-- (A project's tile, square; the box keeps room to hop and a shadow, and on each side a whole
	-- number of points for the sign on its corner, so a sprite stays on the screen's pixels.)
	local box_w = w + 2 * math.ceil(w * 0.17)
	local box_h = w / 0.9 * 1.30
	local pill_h = w
	local face = table.clone(props) :: any
	face.look = props.look or M.face_for(props.seed, props.id)
	face.size = nil
	face.w = box_w
	face.h = box_h
	face.id = nil
	face.shadow = nil
	-- Still unless it stands for the Agent now (the faces' policy): a face in a
	-- list costs nothing.
	face.live = props.live == true
	return ui.div {
		id = props.id,
		class = props.class,
		relative = true,
		w = w,
		h = h,
		shrink = 0,
		ui.div {
			absolute = true,
			left = ui.raw((w - box_w) / 2, "centres the living pill's box on its slot"),
			top = ui.raw(h / 2 - box_h / 2 - 0.08 * pill_h, "the pill sits low in its box, room to hop"),
			w = box_w,
			h = box_h,
			drawn(face),
		},
	}
end

function M.Presence(props: Props): Node
	-- (A living pill keeps its box whether its look was chosen or drawn.)
	if not props.field and props.call == nil and not props.vertical then
		return living(props)
	end
	return drawn(props)
end

return M
