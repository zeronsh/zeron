local motion = require("@self/motion")
local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")

local function said(label: Label?, v: number?): string
	local name = control.text(label) or locale.s("ds.progress.name")
	if v then
		return locale.s("ds.progress.value", { name = name, percent = math.floor(v * 100 + 0.5) })
	end
	return locale.s("ds.progress.working", { name = name })
end

local M = {}

export type Tone = "accent" | "info" | "success" | "warning" | "danger" | "neutral"
export type Value = (State<number?> | () -> number?)?

local function reader(v: Value): () -> number?
	if v == nil then
		return function()
			return nil
		end
	elseif type(v) == "function" then
		return v
	end
	return function()
		return (v :: State<number?>):get()
	end
end

export type ToneValue = Tone | () -> Tone

local function ink(tone: ToneValue?): string
	local t: Tone? = if type(tone) == "function" then (tone :: any)() else tone :: any
	if t == nil or t == "accent" then
		return "$zeron.switch.on"
	elseif t == "neutral" then
		return "$text.secondary"
	end
	return `$zeron.tone.{t}.ink`
end

export type BarProps = {
	value: Value,
	tone: ToneValue?,
	size: ("thin" | "regular" | "thick")?,
	label: Label?,
	w: number?,
	w_full: boolean?,
	grow: number?,
}

local THICK = { thin = 3, regular = 4, thick = 6 }

M.ProgressBar = ui.component(function(props: BarProps): Node
	local h = THICK[props.size or "regular"]
	local get = reader(props.value)
	local track = ui.ref()
	local indeterminate = props.value == nil
	local fill: Node
	if indeterminate then
		local sweep: any = nil
		fill = ui.div {
			absolute = true,
			left = 0,
			top = 0,
			h = h,
			w = "40%",
			rounded = "$radius.full",
			bg = if type(props.tone) == "function"
				then function()
					return ink(props.tone)
				end
				else ink(props.tone),
			on_resize = function(_size, el)
				local w = track.width or 0
				if sweep then
					sweep:cancel()
				end
				if motion.reduced_now() then
					return
				end
				sweep = anime.animate(el, { x = { -w * 0.4, w }, duration = motion.AMBIENT.sweep, ease = "inOut(2)", loop = true })
			end,
		}
		ui.on_cleanup(function()
			if sweep then
				sweep:cancel()
			end
		end)
	else
		fill = ui.div {
			absolute = true,
			left = 0,
			top = 0,
			h = h,
			rounded = "$radius.full",
			bg = if type(props.tone) == "function"
				then function()
					return ink(props.tone)
				end
				else ink(props.tone),
			w = motion.tween(ui.computed(function(): number
				return math.clamp(get() or 0, 0, 1) * (track.width or 0)
			end), motion.step("page", "enter")),
		}
	end
	return ui.div {
		ref = track,
		role = "status",
		label = function()
			local v = get()
			return said(props.label, v)
		end,
		relative = true,
		overflow = "hidden",
		h = h,
		w = if props.w_full or props.grow then nil else (props.w or 240),
		w_full = props.w_full,
		grow = props.grow,
		rounded = "$radius.full",
		bg = "$zeron.switch.track",
		fill,
	}
end)

local ARC = [[
fn zp_arc(d:vec2<f32>,R:f32,c:f32,ha:f32,hw:f32)->f32 {
 var th=degrees(atan2(d.x,-d.y));
 var da=th-c; da=da-360.*round(da/360.);
 if abs(da)<=ha { return abs(length(d)-R)-hw; }
 let e=radians(c+sign(da)*ha);
 return length(d-vec2(sin(e),-cos(e))*R)-hw;
}
fn fill(input:FillInput)->vec4<f32> {
 let ink=input.params[0];
 let q=input.params[1];
 let hw=q.z*.5;
 let d=input.p-input.size*.5;
 let R=min(input.size.x,input.size.y)*.5-hw;
 let groove=clamp(.5-(abs(length(d)-R)-hw)*input.scale,0.,1.)*q.w;
 var c=0.; var ha=0.;
 if q.y>.5 {
  let t=input.time;
  let len=30.+240.*(.5-.5*cos(t*2.4));
  c=t*300.+len*.5;
  ha=len*.5;
 } else {
  let v=clamp(q.x,0.,1.);
  ha=v*180.; c=ha;
 }
 var arc=0.;
 if ha>.01 { arc=clamp(.5-zp_arc(d,R,c,ha,hw)*input.scale,0.,1.); }
 return vec4(ink.rgb,ink.a*max(arc,groove));
}
]]
local STILL = ui.shader(ARC)
local SPIN = ui.shader(ARC, { fps = 60 })

export type RingProps = { value: Value, tone: ToneValue?, size: number?, label: Label? }

M.ProgressRing = ui.component(function(props: RingProps): Node
	local size = props.size or 16
	local get = reader(props.value)
	local spin = props.value == nil
	-- (Still, with motion reduced, as the bar is: a quarter of the ring,
	-- held, says it's busy without moving.)
	local arc = get
	if spin and motion.reduced_now() then
		spin = false
		arc = function(): number?
			return 0.25
		end
	end
	-- The stroke: an eighth of the ring, never under a point and a half.
	local stroke = math.max(1.5, size / 8)
	local GROOVE = 0.18
	local ring = ui.ref()
	if not spin then
		ui.effect(function()
			local v = arc() or 0
			local el = ring:get()
			if el then
				anime.animate(el, motion.timed({ shaderParam4 = v }, "page", "enter") :: ElementParams)
			end
		end)
	end
	return ui.div {
		w = size,
		h = size,
		shrink = 0,
		role = "status",
		label = function()
			local v = get()
			return said(props.label, v)
		end,
		bg_shader = if spin then SPIN else STILL,
		shader_params = { ink(props.tone), { arc() or 0, if spin then 1 else 0, stroke, GROOVE } },
		ref = ring,
	}
end)

-- A line saying something is on its way: the ring (`label` its name) before
-- the words, quiet. `progress.Line { ui.t("…"), label = "Loading" }`.
function M.Line(props: { [number]: any, label: string }): Node
	return ui.row {
		gap = "$space.2",
		items = "center",
		M.ProgressRing { size = 14, tone = "neutral", label = props.label },
		Text { props[1], style = "caption", tone = "tertiary" },
	}
end

return M
