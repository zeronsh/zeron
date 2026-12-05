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
	height = true, value = true, left = true, top = true, right = true, bottom = true,
}

function M.params<P>(params: P): P
	if not M.reduced_now() then
		return params
	end
	local out = table.clone(params :: any)
	local moves = false
	for k in params :: any do
		if MOVES[k] then
			moves = true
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


M.TAB_SPRING = { stiffness = 420, damping = 34 } :: SpringOptions
function M.tab_ease(): AnimeEase
	return anime.createSpring { stiffness = M.TAB_SPRING.stiffness, damping = M.TAB_SPRING.damping }
end
M.TAB_LIFT = 1.03
M.TAB_LIFT_TWEEN = { duration = 120, ease = "out(3)" } :: TweenOptions
M.TAB_SLIDE_SPRING = { stiffness = 600, damping = 49 } :: SpringOptions
function M.tab_slide(): { [string]: any }?
	return M.layout { spring = anime.createSpring(M.TAB_SLIDE_SPRING) }
end
M.TAB_EDGE, M.TAB_EDGE_SPEED = 32, 700

return M
