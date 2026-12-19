local motion = require("@self/motion")

export type Glyph = "agent" | "subagent"
export type Props = { glyph: Glyph?, size: number?, drawn: number?, ink: string? }

local SMALL = 9.5

local GAP = 1 / ((1 + math.sqrt(5)) / 2) ^ 4
local GLYPHS = {
	agent = { rows = { "###.#", "##.##", "#.###" }, cycle = 1.05 },
	subagent = { rows = { "##.", "#.#", ".##" }, cycle = 0.75 },
}
local LIT, REST = 0.62, 0.2
local FPS = 30

local function hash(r: number, c: number): number
	local x = math.sin(r * 127.1 + c * 311.7) * 43758.5453
	return x - math.floor(x)
end

local function num(x: number): string
	return string.format("%.6f", x)
end

local function shader(name: Glyph): any
	local g = GLYPHS[name]
	local rows = g.rows
	local R, N = #rows, #(rows[1])
	local D = N - 1 + R - 1
	local w, h = N + (N - 1) * GAP, R + (R - 1) * GAP
	local tiles: { string } = {}
	for r = 1, R do
		for i = 1, N do
			if string.sub(rows[r], i, i) == "#" then
				local phase = (i - 1 + r - 1) / (D + 1) + (hash(r + 6, i + 12) - 0.5) * 0.03
				local x = (i - 1) * (1 + GAP) + 0.5 - w / 2
				local y = (r - 1) * (1 + GAP) + 0.5 - h / 2
				table.insert(tiles, ` a=max(a,zr_tile(q,vec2({num(x)},{num(y)}),{num(phase)},t,s,k,&tone));`)
			end
		end
	end
	return ui.shader(string.format([[
// A tile's angle (radians) at x of its cycle: up to its lit face at once,
// round to its rest slowly, then at rest.
fn zr_angle(x:f32)->f32 {
 let A=.09; let RL=.46;
 if x<A { let u=x/A; return (1.-pow(1.-u,3.))*3.14159265; }
 if x<A+RL {
  let u=(x-A)/RL;
  var e=0.; if u<.5 { e=4.*u*u*u; } else { e=1.-pow(-2.*u+2.,3.)/2.; }
  return 3.14159265*(1.+e);
 }
 return 0.;
}
// Coverage of one tile (a squircle, |x|⁴+|y|⁴=1, flipping about its upright
// axis) at q (points from the glyph's centre); its face's tone into tone.
fn zr_tile(q:vec2<f32>,c:vec2<f32>,phase:f32,t:f32,s:f32,k:f32,tone:ptr<function,f32>)->f32 {
 let x=select(fract(fract(t-phase)+1.),.99,t<0.);
 let cs=cos(zr_angle(x));
 let edge=1.-abs(cs);
 let hw=.5*k*max(.04,abs(cs));
 let hh=.5*k*(1.+.06*edge);
 let d=abs(q-c*k);
 let f=pow(pow(d.x/hw,4.)+pow(d.y/hh,4.),.25);
 // (Distance, roughly, in pixels: the radius along the narrower side.)
 let cov=clamp(.5-(f-1.)*min(hw,hh)*s,0.,1.);
 if cov>0. { *tone=select(%s,%s,cs>=0.)*(1.-.55*edge); }
 return cov;
}
fn fill(input:FillInput)->vec4<f32> {
 let ink=input.params[0];
 let side=min(input.size.x,input.size.y);
 // Its tiles' larger side: as asked (params[1].y), else the square's.
 let want=input.params[1].y;
 let k=select(side,min(want,side),want>0.)/%s;
 let q=input.p-input.size*.5;
 let s=input.scale;

 // Still (motion reduced): every tile on its resting face.
 let still=input.params[1].x>.5;
 let t=select(input.time/%s,-1.,still);
 var tone=0.;
 var a=0.;
%s
 return vec4(ink.rgb,ink.a*a*tone);
}
]], num(LIT), num(REST), num(math.max(w, h)), num(g.cycle), table.concat(tiles, "\n")))
end

local shaders: { [Glyph]: any } = {}
local function shader_of(name: Glyph): any
	local made = shaders[name]
	if not made then
		made = shader(name)
		shaders[name] = made
	end
	return made
end

local function in_phase(anim: any, period: number)
	anim.currentTime = ui.now() % period
end

return function(props: Props): Node
	local name: Glyph = props.glyph or "agent"
	local size = props.size or 16
	local drawn = props.drawn or (if name == "subagent" then SMALL else 0)
	local cycle = GLYPHS[name].cycle
	local period = cycle * 1000
	local playing = false
	return ui.div {
		w = size,
		h = size,
		shrink = 0,
		aria_hidden = true,
		class = `agent-loader-{name}`,
		bg_shader = shader_of(name),
		shader_params = { props.ink or "$text.secondary", { if motion.reduced_now() then 1 else 0, drawn, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } },
		on_visible = function(visible: boolean, el: Element)
			if visible then
				if not playing and not motion.reduced_now() then
					playing = true
					in_phase(
						anime.animate(el, {
							shaderTime = { 0, cycle },
							duration = period,
							loop = true,
							ease = "linear",
							frameRate = FPS,
						}),
						period
					)
				end
			elseif playing then
				playing = false
				anime.utils.remove(el)
			end
		end,
	}
end
