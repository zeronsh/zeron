local motion = require("@self/motion")
local Icon = require("@self/icon")
local prefers = require("@self/prefers")
local locale = require("@self/locale")
local Text = require("@self/text")

local M = {}

export type Kind = "working" | "connecting" | "waiting" | "input" | "approval" | "plan" | "done" | "failed" | "limited" | "woke"

type KindInfo = { glyph: Icon.Name?, label: string, long: string, pulse: boolean? }
local NAMES: { [Kind]: { string } } = {
	working = { "ds.status.working", "ds.status.working" },
	connecting = { "ds.status.connecting", "ds.status.connecting" },
	waiting = { "ds.status.waiting", "ds.status.waiting" },
	input = { "ds.status.input", "ds.status.input_long" },
	approval = { "ds.status.approval", "ds.status.approval_long" },
	plan = { "ds.status.plan", "ds.status.plan_long" },
	done = { "ds.status.done", "ds.status.done_long" },
	failed = { "ds.status.failed", "ds.status.failed" },
	limited = { "ds.status.limited", "ds.limit.waiting" },
	woke = { "ds.status.woke", "ds.status.woke_long" },
}
local function kind(name: Kind, glyph: Icon.Name?, pulse: boolean?): KindInfo
	local names = NAMES[name]
	return setmetatable({ glyph = glyph, pulse = pulse }, {
		__index = function(_, field: string): string?
			if field == "label" then
				return locale.s(names[1])
			elseif field == "long" then
				return locale.s(names[2])
			end
			return nil
		end,
	}) :: any
end
local KINDS: { [Kind]: KindInfo } = {
	working = kind("working", "status-working", true),
	connecting = kind("connecting", "status-working", true),
	waiting = kind("waiting", "status-working", true),
	input = kind("input", "status-input"),
	approval = kind("approval", "status-approval"),
	plan = kind("plan"),
	done = kind("done", "status-done"),
	failed = kind("failed", "status-failed"),
	limited = kind("limited", "status-limited"),
	woke = kind("woke", "status-woke"),
}
M.KINDS = KINDS

local function hue(kind: Kind): string
	return if kind == "waiting" then "working" else kind
end

local elapsed = locale.elapsed
M.elapsed = elapsed
local ago = locale.ago_short
M.ago = ago

local clock = ui.state("ds_status_clock", os.time())
local due = ui.state("ds_status_clock_due", math.huge)
ui.effect(function()
	local at = due:get()
	if at == math.huge then
		return
	end
	ui.after(math.max(1, at - os.time()) * 1000, function()
		ui.batch(function()
			due:set(math.huge)
			clock:set(os.time())
		end)
	end)
end)
local function next_step(age: number): number
	local span = if age < 3600 then 60 elseif age < 86400 then 3600 elseif age < 7 * 86400 then 86400 else 7 * 86400
	return span - age % span
end
local GRID = 30
function M.since(t: number): number
	local now = math.max(clock:get(), os.time())
	local age = math.max(0, now - t)
	local at = math.ceil((now + next_step(age)) / GRID) * GRID
	if at < due:peek() then
		ui.after(0, function()
			if at < due:peek() then
				due:set(at)
			end
		end)
	end
	return age
end

local RING = ui.shader([[
// Distance to a round-ended arc on the ring (radius R) centred at angle c
// (degrees, clockwise from the top), `ha` degrees either way, hw thick.
fn zr_arc(d:vec2<f32>,R:f32,c:f32,ha:f32,hw:f32)->f32 {
 var th=degrees(atan2(d.x,-d.y));
 var da=th-c; da=da-360.*round(da/360.);
 if abs(da)<=ha { return abs(length(d)-R)-hw; }
 let e=radians(c+sign(da)*ha);
 return length(d-vec2(sin(e),-cos(e))*R)-hw;
}
fn fill(input:FillInput)->vec4<f32> {
 let ink=input.params[0];
 let u=min(input.size.x,input.size.y)/24.;
 let d=input.p-input.size*.5;
 let R=10.*u; let hw=u;
 // One run: the lead sets off, runs two laps, comes home (its rest is the
 // animation's pause between runs, at the run's end: even dashes).
 let RUN=3.9;
 let ph=clamp(input.time,0.,RUN);
 let amp=smoothstep(0.,.55,ph)*(1.-smoothstep(RUN-.75,RUN,ph));
 let tau=clamp(ph/RUN,0.,1.);
 let lead=720.*(.5-.5*cos(3.14159265*tau));
 let speed=sin(3.14159265*tau);
 // Where it pulls from: behind the lead, the more so the faster.
 let pull=lead-14.*speed;
 // Each dash's coverage here, and how stretched the most stretched one
 // covering it is (it lightens as it stretches).
 var a=0.;
 var lit=0.;
 for (var i=0;i<8;i++) {
  let c=45.*f32(i);
  var dl=pull-c; dl=dl-360.*round(dl/360.);
  // Ahead of the pull it reaches a little; behind it, further.
  let sig=select(40.,26.,dl<0.);
  let g=amp*exp(-(dl*dl)/(sig*sig));
  let cov=clamp(.5-zr_arc(d,R,c+sign(dl)*9.*g,10.95*(1.+1.3*g),hw)*input.scale,0.,1.);
  a=max(a,cov);
  lit=max(lit,g*cov);
 }
 // Stretched, stronger: lighter if its ink is light, darker if dark, by as
 // much as 60% at the full stretch.
 let t=.6*lit/max(a,.001);
 let toward=select(vec3(0.),vec3(1.),dot(ink.rgb,vec3(.2126,.7152,.0722))>.5);
 return vec4(mix(ink.rgb,toward,t),ink.a*a);
}
]])

local RUN, REST, FPS = 3.9, 900, 30

function M.in_phase(anim: any, period: number)
	anim.currentTime = ui.now() % period
end

local function looping(props: ContainerProps, start: (el: Element) -> Animation, period: number): Node
	local playing = false
	props.on_visible = function(visible: boolean, el: Element)
		if visible then
			if not playing and not motion.reduced_now() then
				playing = true
				M.in_phase(start(el), period)
			end
		elseif playing then
			playing = false
			anime.utils.remove(el)
		end
	end
	return ui.div(props)
end

local STEP = 100
local platform: string? = nil
local function stepped(): boolean
	if platform == nil then
		local ok, name = pcall(function(): any
			return ui.shared("platform", ""):peek()
		end)
		platform = if ok and type(name) == "string" then name else ""
	end
	return platform ~= "macos"
end
M.stepped = stepped
local step_clock = ui.state("ds_status_step", 0)
type Step = { el: Element, set: (el: Element, now: number) -> () }
local steps: { [any]: Step } = {}
local showing = 0
local stepping = false
local step_timer: any = nil
local function ring_time(now: number): number
	return math.min((now % (RUN * 1000 + REST)) / 1000, RUN)
end
local ticked = 0
local watch = ui.state("ds_status_watch", 0)
local watching = false
local step_start: () -> ()
ui.effect(function()
	if watch:get() == 0 then
		return
	end
	ui.every(1000, function(): boolean?
		if showing <= 0 then
			watching = false
			return false
		end
		step_start()
		return nil
	end)
end)
function step_start()
	if not watching then
		watching = true
		watch:set(watch:peek() + 1)
	end
	if stepping and ui.now() - ticked < 3 * STEP then
		return
	end
	stepping = true
	ticked = ui.now()
	local mine = {}
	step_timer = mine
	ui.every(STEP, function(): boolean?
		if step_timer ~= mine then
			return false
		end
		if showing <= 0 then
			showing = 0
			stepping = false
			return false
		end
		local now = ui.now()
		ticked = now
		step_clock:set(now)
		for key, st in steps do
			if not pcall(st.set, st.el, now) then
				M.unstep(key)
			end
		end
		return nil
	end)
end
function M.step(key: any, el: Element, set: (el: Element, now: number) -> ())
	if motion.reduced_now() then
		return
	end
	if not steps[key] then
		showing += 1
	end
	steps[key] = { el = el, set = set }
	pcall(set, el, ui.now())
	step_start()
end
function M.unstep(key: any)
	if steps[key] then
		steps[key] = nil
		showing -= 1
	end
end
local Stepper = ui.component(function(props: { node: ContainerProps, set: ((el: Element, now: number) -> ())? }): Node
	local key = {}
	local shown = false
	local function hide()
		if shown then
			shown = false
			if props.set then
				M.unstep(key)
			else
				showing -= 1
			end
		end
	end
	ui.on_cleanup(hide)
	local node = props.node
	node.on_visible = function(visible: boolean, el: Element)
		if visible and not shown then
			if motion.reduced_now() then
				return
			end
			shown = true
			if props.set then
				M.step(key, el, props.set)
			else
				showing += 1
				step_start()
			end
		elseif not visible then
			hide()
		end
	end
	return ui.div(node)
end)
function M.Stepped(node: ContainerProps, set: ((el: Element, now: number) -> ())?): Node
	return Stepper { node = node, set = set }
end
local function set_ring(el: Element, now: number)
	anime.utils.set(el, { shaderTime = ring_time(now) })
end
local function stepper(node: ContainerProps, is_ring: boolean?): Node
	return Stepper { node = node, set = if is_ring then set_ring else nil }
end
function M.sine_at(now: number, from: number, to: number, half: number): number
	local p = (now % (2 * half)) / half
	if p > 1 then
		p = 2 - p
	end
	return from + (to - from) * (0.5 - 0.5 * math.cos(math.pi * p))
end
local function step_at(period: number): number
	return step_clock:get() % period
end
M.test_step = {
	clock = step_clock,
	showing = function(): number
		return showing
	end,
	stepping = function(): boolean
		return stepping
	end,
	STEP = STEP,
}

export type Size = number | () -> number

local function ring(ink: string, size: Size): Node
	if stepped() then
		return stepper({
			w = size,
			h = size,
			shrink = 0,
			bg_shader = RING,
			shader_params = { ink, { 0, 0, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } },
		}, true)
	end
	return looping({
		w = size,
		h = size,
		shrink = 0,
		bg_shader = RING,
		shader_params = { ink, { 0, 0, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } },
	}, function(el)
		return anime.animate(el, {
			shaderTime = { 0, RUN },
			duration = RUN * 1000,
			loop = true,
			loopDelay = REST,
			ease = "linear",
			frameRate = FPS,
		})
	end, RUN * 1000 + REST)
end

function M.Spinner(props: { size: number?, ink: string? }): Node
	return ring(props.ink or "$zeron.status.working", props.size or 14)
end

local function glyph(kind: Kind, size: Size): Node?
	local k = KINDS[kind]
	if kind == "working" or kind == "connecting" or kind == "waiting" then
		return ring(`$zeron.status.{hue(kind)}`, size)
	end
	return if k.glyph then Icon { name = k.glyph, size = size } else nil
end

function M.StatusIcon(props: { kind: Kind | () -> Kind, size: Size? }): Node
	local size: Size = props.size or 16
	local given = props.kind
	if type(given) ~= "function" then
		local kind = given :: Kind
		-- (Named for assistive technology, as StatusDot is: its long name.)
		return ui.div {
			shrink = 0,
			role = "img",
			label = KINDS[kind].long,
			color = `$zeron.status.{hue(kind)}`,
			glyph(kind, size),
		}
	end
	local kind = given :: () -> Kind
	local function drawn(): string
		local k = hue(kind())
		return if k == "working" or k == "connecting" then k else "glyph"
	end
	return ui.div {
		shrink = 0,
		role = "img",
		label = function(): string
			local k = KINDS[kind()]
			return if k then k.long else ""
		end,
		color = function(): string
			return `$zeron.status.{hue(kind())}`
		end,
		ui.switch(drawn, {
			working = ring("$zeron.status.working", size),
			connecting = ring("$zeron.status.connecting", size),
			-- (A kind with no entry, nil as a row goes or one a newer
			-- engine sends, draws no glyph.)
			glyph = ui.show(function(): boolean
				local k = KINDS[kind()]
				return k ~= nil and k.glyph ~= nil
			end, Icon {
				name = function(): Icon.Name
					local k = KINDS[kind()]
					return k and k.glyph or "status-done"
				end,
				size = size,
			}),
		}),
	}
end

M.Status = ui.component(function(props: { kind: Kind, label: string?, since: number? }): Node
	local k = KINDS[props.kind]
	local now = ui.use_state(os.time())
	if props.since and props.kind == "working" then
		ui.every(1000, function()
			now:set(os.time())
		end)
	end
	return ui.row {
		gap = "$space.1",
		items = "center",
		color = `$zeron.status.{hue(props.kind)}`,
		text_size = "$font.size.sm",
		weight = "$font.weight.medium",
		glyph(props.kind, 16),
		ui.text { props.label or locale.t(NAMES[props.kind][1]), literal = true },
		if props.since and props.kind == "working"
			then ui.text {
				function(): string
					return elapsed(now:get() - (props.since :: number))
				end,
			}
			else nil,
	}
end)

function M.StatusDot(props: { kind: Kind, size: number? }): Node
	local k = KINDS[props.kind]
	local size = props.size or 9
	local dot: ContainerProps = {
		w = size,
		h = size,
		shrink = 0,
		rounded = "$radius.full",
		bg = `$zeron.status.dot.{hue(props.kind)}`,
		tooltip = k.long,
		label = k.long,
	}
	if not k.pulse then
		return ui.div(dot)
	end
	return M.pulsing(dot)
end

-- A live dot's pulse (StatusDot's, badge.Dot's): `props`' node dimming to
-- half and back every two seconds, in six steps each way, only while it
-- can be seen, still when motion is reduced.
function M.pulsing(dot: ContainerProps): Node
	if stepped() then
		-- Dimming to half (200 ms), held (800), brightening (200), held:
		-- by the steps' clock.
		dot.opacity = function(): number
			local p = step_at(2 * (200 + 800))
			if p < 200 then
				return 1 - 0.5 * p / 200
			elseif p < 1000 then
				return 0.5
			elseif p < 1200 then
				return 0.5 + 0.5 * (p - 1000) / 200
			end
			return 1
		end
		return stepper(dot)
	end
	return looping(dot, function(el)
		return anime.animate(el, {
			opacity = { 1, 0.5 },
			duration = motion.AMBIENT.blink,
			ease = "steps(6)",
			loop = true,
			alternate = true,
			loopDelay = 800,
			frameRate = FPS,
		})
	end, 2 * (200 + 800))
end

function M.StatusTag(props: { kind: Kind }): Node
	local k = KINDS[props.kind]
	return ui.row {
		gap = "$space.1",
		items = "center",
		color = `$zeron.status.{hue(props.kind)}`,
		M.StatusDot { kind = props.kind, size = 6 },
		Text { locale.t(NAMES[props.kind][2]), style = "footnote", tone = "inherit" },
	}
end

return M
