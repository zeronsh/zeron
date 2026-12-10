-- Zimmer's face fluid (zimmer-v3 apps/desktop/ui/kit/presence/material.luau), copied for
-- the Orchestrators. Zimmer's tokens are literals here; the ink follows Zeron's text.primary.
-- The face's fluid: brand/shaders/agent-presence.glsl ported to a zgx WGSL fill.
-- One material in every state; a state is only how the fluid moves and where
-- its light sits. Pen's uniforms (u_seed, u_hue_index, u_state…) are packed
-- into the four vec4s a zgx fill reads:
--   params[0]  u_orange      "#ee5e14"
--   params[1]  r  the material: 0.25 pixel, else 1;  a  0.5 glass, else 1
--              g  a change: where the state it leaves was in its loop (u_from_t, s)
--              b  a change: where its own clock (shaderTime) starts (u_base, s)
--   params[2]  the theme's ink ("$text.primary"): its lightness is u_night, so a
--              face follows the theme of the subtree it sits in
--   params[3]  x  u_seed + 2^20 × (u_hue_index + 1)
--              y  u_state + 16 u_from + 256 (a call: u_call_state; else u_look) + 4096 u_home
--                 + 8192 u_field + 16384 u_call + 32768 u_live
--                 + 65536 × (0 theme, 1 day, 2 night) + 262144 u_quiet, plus u_phase as its fraction
--              z  a call: 256 × agent level + user level (each 0–255); else
--                 u_pools + 1 + 8 × grain + 512 × ground (0–50, 63 from the seed)
--                 + 32768 × u_hue2 (degrees, 511 from the hue)
--              w  u_progress, alone on its lane (shaderParam15) so a change tweens in Rust
-- u_look: 0 the printed presence; 1 the refined finish, plain; 2 to 11 a living pill's face, 12
-- to 14 a face being tried, in a
-- 44 x 34 box that leaves the body room to hop (agent-presence.glsl u_finish, agent-face.glsl).
-- (Zimmer's kit/material types, inlined.)
export type Uniforms = { [string]: number | string }
export type Params = { read [number]: string | { number } }
local material = {}

local M = {}

M.shader = ui.shader(
	[[
const PI: f32 = 3.14159265;
const TAU: f32 = 6.2831853;
const LDIR: vec2<f32> = vec2<f32>(-0.2873, 0.9578);
const SDIR: vec2<f32> = vec2<f32>(-0.4472, 0.8944);

var<private> gFrag: vec2<f32>;
var<private> gQ: vec2<f32>;
var<private> gDq: f32;
var<private> gH: f32;
var<private> gPx: f32;
var<private> gAsp: f32;
var<private> gLod: f32;
var<private> gSeed: f32;
var<private> gH1: f32;
var<private> gH2: f32;
var<private> gNight: f32;
var<private> gPools: f32;
var<private> gGrainG: f32;
var<private> gGroundG: f32;
var<private> gLead: f32;
var<private> gSpan: f32;
var<private> gHome: f32;
// Ember's fluid, Home's or any Agent's that wears it: kept off its deepest stop by day.
var<private> gEmber: f32;
// While it works, the kind of work (0 none; 1 reading, 2 writing, 3 searching, 4 running, 5
// browsing, 6 delegating): states 9 to 14 are working, done this way.
var<private> gAct: f32;
var<private> gG: vec2<f32>;
var<private> gDi: f32;
var<private> gTilt: f32;
var<private> gLoop: f32;
var<private> gK: f32 = 1.0;
var<private> gE: f32 = 0.05;
var<private> gHeat: f32;
var<private> gOrange: vec3<f32>;
var<private> gOnOrange: vec3<f32>;
// 1 on glass (the island's tint lets the window show through), 0 solid.
var<private> gGlass: f32;
var<private> gTile: f32;
// How the face is drawn: 0 as it is, 1 as pixel art.
var<private> gMode: f32;
// (Pixel art: one of its pixels in the face's own units, 0 when it is not pixel art. Its eyes,
// mouth, gaze and moves keep to whole pixels, so both eyes are drawn alike.)
var<private> gCellU: f32 = 0.0;
var<private> gFinish: f32 = 0.0;
// A quiet face: its substance holds still, and `input.time` is its loop (moving) or its blink (at rest).
var<private> gQuiet: f32 = 0.0;
var<private> gMoment: f32 = 0.0;

var<private> fDrift: f32;
var<private> fConv: f32;
var<private> fAlign: f32;
var<private> fSwirl: f32;
var<private> fOrbit: f32;
var<private> fTravel: f32;
var<private> fStretch: f32;
var<private> fTail: f32;
var<private> fPress: f32;
var<private> fNudge: f32;
var<private> fSink: f32;
var<private> fSwell: f32;
var<private> fGround: f32;
var<private> fChroma: f32;
var<private> fDim: f32;
var<private> fDeep: f32;
var<private> fGrey: f32;
var<private> fOrange: f32;
var<private> fLight: f32;
var<private> fLightAt: vec2<f32>;
var<private> fLightR: vec2<f32>;
var<private> fHeadLight: f32;
var<private> fChurn: f32;
var<private> fBreath: f32;

fn ss(a: f32, b: f32, x: f32) -> f32 {
	let t = clamp((x - a) / (b - a), 0.0, 1.0);
	return t * t * (3.0 - 2.0 * t);
}
fn gmod(x: f32, y: f32) -> f32 { return x - y * floor(x / y); }
fn hash11(q: f32) -> f32 {
	var p = fract(q * 0.1031);
	p = p * (p + 33.33);
	p = p * (p + p);
	return fract(p);
}
fn hash21(p: vec2<f32>) -> f32 {
	var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
	p3 = p3 + dot(p3, p3.yzx + 33.33);
	return fract((p3.x + p3.y) * p3.z);
}
fn vnoise(p: vec2<f32>) -> f32 {
	let i = floor(p);
	let f = fract(p);
	let u = f * f * (3.0 - 2.0 * f);
	let a = hash21(i);
	let b = hash21(i + vec2<f32>(1.0, 0.0));
	let c = hash21(i + vec2<f32>(0.0, 1.0));
	let d = hash21(i + vec2<f32>(1.0, 1.0));
	return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}
fn fbm(p0: vec2<f32>) -> f32 {
	var p = p0;
	var s = 0.0;
	var a = 0.5;
	var n = 0.0;
	let gain = mix(0.5, 0.20, gFinish);
	for (var i = 0; i < 4; i = i + 1) {
		s = s + a * vnoise(p);
		n = n + a;
		p = p * 2.03 + vec2<f32>(1.7, 9.2);
		a = a * gain;
	}
	return s / n * 0.9375;
}
fn oklch(L: f32, C: f32, H: f32) -> vec3<f32> {
	let hr = radians(H);
	let a = C * cos(hr);
	let b = C * sin(hr);
	let l_ = L + 0.3963377774 * a + 0.2158037573 * b;
	let m_ = L - 0.1055613458 * a - 0.0638541728 * b;
	let s_ = L - 0.0894841775 * a - 1.2914855480 * b;
	let l = l_ * l_ * l_;
	let m = m_ * m_ * m_;
	let s = s_ * s_ * s_;
	let lin = clamp(vec3<f32>(
		4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
		-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
		-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s), vec3<f32>(0.0), vec3<f32>(1.0));
	let lo = 12.92 * lin;
	let hi = 1.055 * pow(lin, vec3<f32>(1.0 / 2.4)) - 0.055;
	return mix(lo, hi, step(vec3<f32>(0.0031308), lin));
}
// The hues, in presence.hues' order around the wheel: cherry, sand, citron, lime, sage, mint,
// lagoon, sky, cobalt, iris, orchid, rose, graphite, then ember, which any Agent can wear (Home
// starts in it). Sand and graphite hold less colour (hueChroma).
fn hueAt(k: f32) -> f32 {
	// (Then graphite, ember, and amber, the wheel's orange added last so the others kept their numbers.)
	var h = array<f32, 15>(20.0, 75.0, 95.0, 122.0, 145.0, 165.0, 185.0, 220.0, 255.0, 285.0, 320.0, 345.0, 255.0, 42.0, 65.0);
	return h[u32(clamp(k, 0.0, 14.0))];
}
fn hueChroma(k: f32) -> f32 {
	if (k > 12.5) { return 1.0; }
	if (k > 11.5) { return 0.10; }
	if (k > 0.5 && k < 1.5) { return 0.45; }
	return 1.0;
}
// A seed with no hue of its own draws from the eight it always has: citron, sage, lagoon, sky,
// cobalt, iris, orchid, rose.
fn seededHue(k: f32) -> f32 {
	var h = array<f32, 8>(2.0, 4.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0);
	return h[u32(clamp(k, 0.0, 7.0))];
}
fn inOrange(h: f32) -> f32 { return step(12.0, h) * step(h, 78.0); }
fn easeOut(t0: f32) -> f32 { let t = clamp(t0, 0.0, 1.0); return 1.0 - pow(1.0 - t, 4.0); }
fn easeInOut(t0: f32) -> f32 { let t = clamp(t0, 0.0, 1.0); return t * t * (3.0 - 2.0 * t); }
fn sdStadium(p: vec2<f32>, a: f32, R: f32) -> f32 { return length(vec2<f32>(max(abs(p.x) - a, 0.0), p.y)) - R; }
// (An Orchestrator's face is a project's tile, a square with its corners rounded.)
const TILE_R: f32 = 0.27;
fn sdTile(p: vec2<f32>, h: f32) -> f32 { let r = TILE_R * h * 2.0; let q = abs(p) - vec2<f32>(h - r); return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r; }
fn rot(p: vec2<f32>, a: f32) -> vec2<f32> { let c = cos(a); let s = sin(a); return vec2<f32>(c * p.x - s * p.y, s * p.x + c * p.y); }
fn screen(col: vec3<f32>, lift: vec3<f32>) -> vec3<f32> { return 1.0 - (1.0 - col) * (1.0 - lift); }

fn flowIdle() {
	fDrift = 0.0; fConv = 0.0; fAlign = 0.0; fSwirl = 0.0; fOrbit = 0.0; fTravel = 0.0; fStretch = 0.0;
	fTail = 0.0; fPress = 0.0; fNudge = 0.0; fSink = 0.0; fSwell = 0.0; fGround = 1.0; fChroma = 1.0;
	fDim = 1.0; fDeep = 0.0; fGrey = 0.0; fOrange = 0.0; fLight = 0.0; fLightAt = vec2<f32>(0.0);
	fLightR = vec2<f32>(0.5, 0.3); fHeadLight = 0.0; fChurn = 0.0; fBreath = 0.0;
}

fn ramp(t: f32, h1: f32, h2: f32, night: f32, k: f32) -> vec3<f32> {
	let d1 = (h1 - 100.0) / 28.0; let y1 = exp(-d1 * d1);
	let d2 = (h2 - 100.0) / 28.0; let y2 = exp(-d2 * d2);
	// Warm hues (orange to yellow) go brown or olive when deep: by night they stay lighter.
	let dw = (h1 - 70.0) / 38.0; let w1 = exp(-dw * dw);
	// Vivid in both themes: by day the palest stop still holds its colour, by night the deepest
	// is a colour, never a brown or a black.
	let c0 = mix(oklch(0.900, 0.080 * k, h1), oklch(0.380 + 0.12 * w1, 0.105 * k, h1), night);
	let c1 = mix(oklch(0.810, 0.150 * k, h1), oklch(0.480 + 0.12 * w1, 0.160 * k, h1 + 8.0 * y1), night);
	let c2 = mix(oklch(0.710 + 0.07 * y1, (0.210 + 0.03 * y1) * k, h1), oklch(0.620 + 0.10 * w1, 0.215 * k, h1), night);
	let c3 = mix(oklch(0.650 + 0.10 * y2, 0.245 * k, h2), oklch(0.710 + 0.06 * y2, 0.225 * k, h2), night);
	let c4 = mix(oklch(0.550 + 0.22 * y1, (0.225 + 0.02 * y1) * k, h1 + 6.0 * y1), oklch(0.870, 0.130 * k, h1), night);
	let e = gE;
	var col = c0;
	col = mix(col, c1, ss(0.22 - e, 0.22 + e, t));
	col = mix(col, c2, ss(0.45 - e, 0.45 + e, t));
	col = mix(col, c3, ss(0.68 - e, 0.68 + e, t));
	col = mix(col, c4, ss(0.92 - e, 0.92 + e, t));
	return col;
}
fn ink(f: f32, k: f32) -> vec3<f32> {
	var t = f;
	if (gEmber > 0.5 && gNight < 0.5) { t = min(f * 0.80, 0.76); }
	return ramp(t, gH1, gH2, gNight, k * gK);
}
fn grainAmt() -> f32 { return 0.22 * gGrainG * mix(0.12, 1.0, gLod) * mix(1.0, 0.10, gFinish); }
fn gn(o: f32) -> f32 { return hash21(gFrag + vec2<f32>(o, o * 1.7) + gSeed * 0.017) - 0.5; }

// The fluid's density (x) and the light it holds (y).
fn fluid(q0: vec2<f32>) -> vec2<f32> {
	var light = 0.0;
	var q = q0 / (1.0 + fSwell);
	let v = q / vec2<f32>(1.3, 1.0);
	let vr = dot(v, v);
	q = rot(q, fSwirl * exp(-vr / 0.07));
	let wq = q - vec2<f32>(gLead * fTravel * 0.85, 0.0);
	let w = vec2<f32>(fbm(wq * 1.7 + gSeed * 0.0037 + fDrift), fbm(wq * 1.7 + gSeed * 0.0037 + 5.2 - fDrift));
	q = q + (w - 0.5) * 0.42 * mix(0.4, 1.0, gLod) * (1.0 + fChurn);

	let L = gLoop;
	let wall = gLead * gSpan * 1.05;
	var f = 0.0;
	for (var i = 0; i < 5; i = i + 1) {
		let fi = f32(i);
		if (fi < gPools) {
			var c: vec2<f32>;
			var r: f32;
			if (i == 0) {
				c = vec2<f32>(gLead * gSpan * (0.42 + 0.22 * hash11(gSeed + 3.1)), -0.06 + 0.14 * (hash11(gSeed + 5.7) - 0.5));
				r = 0.30 + 0.06 * hash11(gSeed + 7.3);
			} else if (i == 1) {
				c = vec2<f32>(-gLead * gSpan * (0.35 + 0.40 * hash11(gSeed + 8.1)), 0.05 + 0.14 * (hash11(gSeed + 9.9) - 0.5));
				r = 0.20 + 0.07 * hash11(gSeed + 10.3);
			} else {
				c = vec2<f32>((hash11(gSeed + fi * 3.1) - 0.5) * 2.0 * gSpan, (hash11(gSeed + fi * 5.7) - 0.5) * 0.44);
				r = 0.12 + 0.09 * hash11(gSeed + fi * 7.3);
			}
			r = r * mix(1.7, 1.0, sqrt(gLod));
			r = r * (1.0 + 0.045 * (sin(fBreath + fi * 1.9) - sin(fi * 1.9)) + 0.030 * (sin(fBreath * 1.62 + fi * 4.1) - sin(fi * 4.1)));
			var wt = 0.55 + 0.45 * hash11(gSeed + fi * 2.2);
			c = c + vec2<f32>(sin(fDrift * 9.0 + fi * 2.1), cos(fDrift * 7.0 + fi * 1.3)) * vec2<f32>(0.05, 0.025);
			var slot = (fi - 3.0) * 0.30 + 0.12 * gLead;
			if (i == 0) { slot = gLead * 0.58; } else if (i == 1) { slot = -gLead * 0.58; }
			c = mix(c, vec2<f32>(slot * gSpan, -0.17 + 0.03 * (hash11(gSeed + fi) - 0.5)), fSink);
			r = mix(r, mix(0.30, 0.24, sqrt(gLod)) * mix(1.5, 1.0, sqrt(gLod)), fSink * 0.7);
			wt = mix(wt, 0.85, fSink);
			c = mix(c, vec2<f32>(c.x * 0.12, c.y * 0.2), clamp(fConv, 0.0, 1.0));
			c.x = c.x * (1.0 - min(fConv, 0.0));
			c.y = c.y * (1.0 - fAlign);
			c = rot(c / vec2<f32>(1.3, 1.0), fOrbit) * vec2<f32>(1.3, 1.0);
			c.x = mix(c.x, wall + (c.x - wall) * 0.30, fPress);
			c.x = c.x + fNudge;
			c.x = gmod(c.x + gLead * fTravel + L * 0.5, L) - L * 0.5;
			var rr = vec2<f32>(r * 1.45, r * 0.92) * (1.0 + clamp(fConv, 0.0, 1.0) * mix(-0.24, 0.25, sqrt(gLod)));
			rr.x = rr.x * (1.0 + fStretch - fPress * 0.25);
			rr.y = rr.y * (1.0 - fStretch * 0.22 - fSink * 0.30 + fPress * 0.10);
			for (var k = 0; k < 2; k = k + 1) {
				let cc = c - vec2<f32>(f32(k) * gLead * L, 0.0);
				var d = q - cc;
				let ahead = step(0.0, d.x * gLead);
				d = d / (rr * vec2<f32>(mix(1.0 + fTail, 1.0, ahead), 1.0));
				let e = exp(-dot(d, d));
				f = f + wt * e;
				let hd = (d - vec2<f32>(gLead * 0.45, 0.0)) * vec2<f32>(1.0, 0.8);
				light = light + fHeadLight * wt * exp(-dot(hd, hd) * 1.6);
			}
		}
	}
	// (A tile: its ground stays low, under the face, never a band across it.)
	let foot = ss(select(0.12, -0.22, gFinish > 0.5), -0.62, q.y + (fbm(q * 2.6 + gSeed * 0.001) - 0.5) * 0.30);
	f = f + gGroundG * fGround * foot;
	return vec2<f32>(clamp(f * 0.82, 0.0, 1.25), light);
}

fn picture(q: vec2<f32>) -> vec2<f32> {
	// (A tile is as tall as it is wide: its pools stand taller, so they fill it, never a stripe.)
	let fl = fluid(q * vec2<f32>(1.0, mix(1.0, 0.62, gTile)));
	var f = fl.x;
	f = f + 0.13 * (1.0 - gNight * 0.4);
	f = f + mix(0.16, 0.12, gNight) * ss(-0.16, 0.0, gDq);
	// Refined: the fluid settles around the face, unless the state gathers it to the centre.
	let fz = (q - vec2<f32>(0.0, 0.035 + TILE_UP)) / vec2<f32>(0.52, 0.44);
	f = f * (1.0 - gFinish * 0.24 * exp(-dot(fz, fz)) * (1.0 - 0.75 * clamp(fConv, 0.0, 1.0)));
	return vec2<f32>(f * mix(1.10, 1.0, gLod), fl.y);
}

fn emberIn(q: vec2<f32>, f: f32, amt: f32) -> f32 {
	gHeat = 0.0;
	if (amt <= 0.001) { return 0.0; }
	let k = easeOut(amt);
	let w = vec2<f32>(fbm(q * 1.7 + gSeed * 0.0037 + 2.0), fbm(q * 1.7 + gSeed * 0.0037 + 8.1)) - 0.5;
	let dist = length((q + w * 0.34 * mix(0.4, 1.0, gLod)) / vec2<f32>(1.10, 1.0));
	let reach = mix(0.04, mix(0.66, 0.56, gLod), k) * (1.0 + fSwell * 2.0);
	let m = 1.0 - ss(reach - 0.24, reach, dist);
	let core = dist / (mix(0.30, 0.24, gLod) * k) + (fbm(q * 3.1 + gSeed * 0.002 + 4.0) - 0.5) * 0.9;
	gHeat = exp(-core * core);
	return f * m;
}

fn face(q: vec2<f32>) -> vec3<f32> {
	let pic = picture(q);
	var f = pic.x;
	var light = pic.y;
	f = f + fDeep;
	f = mix(f, 0.30, fGrey * 0.60);
	let g0 = gn(0.0) * grainAmt();
	let chroma = fChroma * (1.0 - fGrey * 0.94);
	var col = ink(f + g0, chroma);

	let lq = (q - fLightAt) / fLightR;
	light = light + fLight * exp(-dot(lq, lq));
	light = light * mix(0.65, 1.0, gLod) * (0.6 + 0.4 * ss(0.15, 0.7, f));
	let lt = clamp(light, 0.0, 1.0);
	var glow = mix(oklch(0.90, 0.11 * gK, gH2), oklch(0.96, 0.07, gH2), gNight);
	glow = mix(glow, mix(oklch(0.93, 0.06, 70.0), gOnOrange, 0.35), fOrange);
	col = screen(col, glow * lt * mix(0.62, 0.85, gNight));

	let o = emberIn(q, f, fOrange);
	if (o > 0.0) {
		let og = o + g0;
		let e = gE;
		let t0 = mix(0.62, 0.84, gLod);
		let hg = gHeat + g0 * 0.6;
		let hot = oklch(0.760, 0.170, 56.0);
		var oc = mix(gOrange, hot, ss(0.42 - e, 0.42 + e, hg) * ss(0.05, 0.5, gLod));
		let heart = ss(0.86 - e, 0.86 + e, hg) * ss(0.2, 0.7, gLod);
		oc = mix(oc, mix(oklch(0.885, 0.085, 66.0), gOnOrange, 0.20), heart);
		col = mix(col, oc, ss(t0 - e, t0 + e, og));
	}

	let alive = 1.0 - 0.80 * fGrey;
	let vol = mix(0.50, 1.0, gLod) * alive;
	let ndl = dot(gG, LDIR);
	let shade = gTilt * ss(-0.15, 1.0, ndl);
	let shadeTint = mix(oklch(0.80, 0.085 * chroma * gK, gH1), vec3<f32>(0.50), gNight);
	col = col * mix(vec3<f32>(1.0), shadeTint, shade * mix(0.62, 0.50, gNight) * vol);
	let caustic = gTilt * ss(0.05, 1.0, -ndl) * (0.45 + 0.75 * ss(0.25, 0.85, f));
	let causticCol = mix(vec3<f32>(1.0, 0.995, 0.985), oklch(0.88, 0.09 * chroma, gH2), gNight);
	col = screen(col, causticCol * clamp(caustic, 0.0, 1.0) * mix(0.60, 0.42, gNight) * vol);

	let rimW = max(1.15 * gPx, 0.020);
	let band = 1.0 - ss(rimW * 0.50, rimW, gDi);
	let rim = ink(min(f + 0.30, 1.2) + g0, chroma);
	let rimSide = mix(mix(0.50, 1.0, 0.5 - 0.5 * ndl), mix(0.45, 1.0, 0.5 + 0.5 * ndl), gNight);
	col = mix(col, rim, band * rimSide * mix(0.85, 1.0, alive) * mix(1.0, 0.58, gFinish));
	col = screen(col, glow * lt * band * 0.9);
	if (fOrange > 0.001) {
		let hq = q / vec2<f32>(1.0, 1.0);
		let nearH = exp(-dot(hq, hq) / 0.55);
		let warm = easeInOut(fOrange) * ss(0.30, 0.75, nearH);
		col = mix(col, gOrange, band * warm);
		let halo = exp(-gDi / 0.045) * warm * mix(0.5, 1.0, gLod);
		col = mix(col, mix(oklch(0.84, 0.10, 55.0), gOrange, gNight * 0.6), halo * mix(0.42, 0.34, gNight));
	}

	let sp = (gDi - 0.115) / 0.050;
	let along = max(gQ.x + (gAsp - 1.0) * 0.5, 0.0);
	var spec = exp(-sp * sp) * ss(0.62, 0.98, dot(gG, SDIR)) * exp(-along * along / 0.05);
	spec = spec * ss(0.08, 0.45, gLod) * alive;
	col = screen(col, vec3<f32>(1.0) * spec * mix(0.55, 0.26, gNight));

	return col * fDim;
}

// (A tile's body costs little: two stops of its colour, a gloss, and what it is
// doing drawn as one light. No fluid: at the sizes a tile shows, its turns were never seen.)
// What it is doing, as one light over its body (0 to 1): thinking breathes at its middle; at
// work, the kind of work shows: reading runs a line down it, searching sends out a ring, running
// a quick sheen, browsing a slow one, delegating two lights leaving it. Writing has none: its
// eyes and their rhythm say it. (Waiting keeps its own colour: its sign says it, `drawSign`.)
fn tileMotif(q: vec2<f32>, st: f32, act: f32, t: f32) -> f32 {
	if (st > 0.5 && st < 1.5) {
		let br = 0.5 - 0.5 * cos(TAU * t / 3.2);
		let c = q / (vec2<f32>(0.30, 0.26) * (0.85 + 0.30 * br));
		return exp(-dot(c, c)) * (0.30 + 0.35 * br);
	}
	if (st < 1.5 || st > 2.5) { return 0.0; }
	let a = floor(act + 0.5);
	if (a > 0.5 && a < 1.5) {
		let d = (q.y - (0.42 - fract(t / 2.4) * 0.84)) / 0.045;
		return exp(-d * d) * 0.50;
	}
	// (Writing's line of text under its eyes is gone: a face's clock holds still at its body, so
	// it stayed a soft spot under the left eye, its pen's first stroke, floating there.)
	if (a > 1.5 && a < 2.5) { return 0.0; }
	if (a > 2.5 && a < 3.5) {
		let c = fract(t / 1.8);
		let d = (length(q) - c * 0.70) / 0.040;
		return exp(-d * d) * (1.0 - c) * ss(0.0, 0.12, c) * 0.85;
	}
	if (a > 3.5 && a < 4.5) {
		let d = (dot(q, vec2<f32>(0.7071, 0.7071)) - (-0.80 + 1.60 * fract(t / 0.9))) / 0.07;
		return exp(-d * d) * 0.55;
	}
	if (a > 4.5 && a < 5.5) {
		let d = (q.x - (-0.62 + 1.24 * fract(t / 2.6))) / 0.08;
		return exp(-d * d) * 0.40;
	}
	if (a > 5.5) {
		let c = fract(t / 1.5);
		let dq = (vec2<f32>(abs(q.x), q.y) - vec2<f32>(0.10 + c * 0.40, -0.26)) / vec2<f32>(0.06, 0.05);
		return exp(-dot(dq, dq)) * ss(0.10, 0.35, c) * (1.0 - c * 0.6) * 0.85;
	}
	let d = (dot(q, vec2<f32>(0.7071, 0.7071)) - (-0.80 + 1.60 * fract(t / 1.8))) / 0.08;
	return exp(-d * d) * 0.45;
}
fn tileBody(q: vec2<f32>, motif: f32) -> vec3<f32> {
	// (A tile keeps its colour in every state but offline: what it is in says its sign, its
	// eyes, how it holds itself. Stuck only mutes it a little.)
	let k = mix(1.0, fChroma, 0.3) * (1.0 - fGrey * 0.94) * gK;
	let up = ss(-0.5, 0.5, q.y);
	let top = oklch(mix(0.75, 0.68, gNight), 0.17 * k, gH1 + 4.0);
	let bot = oklch(mix(0.61, 0.53, gNight), 0.22 * k, gH1 - 6.0);
	var col = mix(bot, top, up);
	if (gGlass > 0.5) {
		// Glass: the light that goes through it gathers along its bottom, in its own colour, and
		// its top takes one crisp streak of the sky.
		let cq = (q - vec2<f32>(0.0, -0.33)) / vec2<f32>(0.34, 0.12);
		col = screen(col, oklch(0.86, 0.14 * k, gH1 + 12.0) * exp(-dot(cq, cq)) * mix(0.40, 0.34, gNight));
		// (The sky's streak: a crescent just inside its top edge, thickest at its middle and gone
		// before the corners, brightest against the edge; a faint sheen under it, upper left.)
		let i0 = max(0.018, 1.0 * gPx);
		let xw = (q.x + 0.02) / 0.36;
		let th = max(0.080 * (1.0 - xw * xw), 0.0);
		let cres = ss(i0 * 0.5, i0 * 1.2, gDi) * (1.0 - ss(i0 + th - gPx, i0 + th + gPx, gDi)) * ss(0.25, 0.75, gG.y) * step(0.004, th);
		let lit = 1.0 - 0.35 * clamp((gDi - i0) / max(th, 1.0e-3), 0.0, 1.0);
		let sh = (q - vec2<f32>(-0.16, 0.20)) / vec2<f32>(0.32, 0.20);
		col = screen(col, vec3<f32>(1.0) * (cres * lit * mix(0.88, 0.70, gNight) + exp(-dot(sh, sh)) * 0.08) * (1.0 - 0.5 * fGrey));
	} else {
		// Solid: matte, one soft gloss along its upper part.
		let gq = (q - vec2<f32>(-0.04, 0.30)) / vec2<f32>(0.42, 0.15);
		col = screen(col, vec3<f32>(1.0) * exp(-dot(gq, gq)) * mix(0.20, 0.12, gNight) * (1.0 - 0.5 * fGrey));
	}
	let mc = oklch(0.97, 0.05 * k, gH2);
	col = screen(col, mc * clamp(motif * 1.25, 0.0, 1.0) * mix(0.90, 0.70, gNight) * (1.0 - fGrey));
	return col * fDim;
}

fn flowFor(st: f32, live: f32, t: f32, s: f32) {
	flowIdle();
	var ph = s * 6.0;
	if (live > 0.5) { ph = t; }
	fBreath = select(0.0, t * 0.85, live > 0.5);
	if (st < 0.5) {
		fDrift = select(0.0, t * 0.012, live > 0.5);
		fSwell = select(0.0, 0.008 * sin(TAU * t / 8.0), live > 0.5);
	} else if (st < 1.5) {
		let br = 0.5 - 0.5 * cos(TAU * ph / 6.0);
		fConv = 0.80 + 0.10 * br;
		fOrbit = ph * 0.08;
		fSwirl = 2.3 + 0.5 * br;
		fGround = 0.20;
		fLight = 0.60 + 0.25 * br;
		fLightAt = vec2<f32>(0.0, -0.01);
		fLightR = vec2<f32>(0.34, 0.24) * (0.9 + 0.2 * br);
		fDrift = ph * 0.004;
	} else if (st < 2.5) {
		fTravel = select(s * 0.9, t * 0.06, live > 0.5);
		fAlign = 0.65;
		fStretch = 0.85;
		fTail = 1.10;
		fGround = 0.55;
		fHeadLight = 0.46;
	} else if (st < 3.5) {
		let br = 0.5 - 0.5 * cos(TAU * ph / 4.0);
		fOrange = 1.0;
		fConv = 0.58;
		fAlign = 0.25;
		fSwell = 0.070 + 0.020 * br;
		fGround = 0.45;
		fLight = 0.20 + 0.10 * br;
		fLightAt = vec2<f32>(0.0, 0.0);
		fLightR = vec2<f32>(0.30, 0.20);
		fBreath = fBreath * 0.35;
	} else if (st < 4.5) {
		let c = fract(ph / 5.0);
		let fwd = ss(0.00, 0.16, c) - ss(0.42, 0.62, c) * 1.6 + ss(0.70, 0.84, c) * 0.6;
		fPress = 0.85;
		fNudge = gLead * 0.035 * fwd;
		fAlign = 0.30;
		fChroma = 0.50;
		fDim = mix(0.97, 0.90, gNight);
		fGround = 0.7;
	} else if (st < 5.5) {
		fSink = 1.0;
		fStretch = 0.35;
		fGround = 1.25;
		fLight = 0.32;
		fLightAt = vec2<f32>(0.0, -0.06);
		fLightR = vec2<f32>(gAsp * 0.40, 0.11);
		fBreath = fBreath * 0.5;
	} else {
		fGrey = 1.0;
		fBreath = 0.0;
	}
}

fn spring(p: f32) -> f32 { return easeInOut(p) + 0.14 * sin(PI * ss(0.45, 1.0, p)); }

fn flowFrom(fromSt: f32, st: f32, p: f32, live: f32, t: f32, s: f32) {
	flowFor(fromSt, live, t, s);
	let a0 = fDrift; let a1 = fConv; let a2 = fAlign; let a3 = fSwirl; let a4 = fOrbit; let a5 = fTravel; let a6 = fStretch;
	let a7 = fTail; let a8 = fPress; let a9 = fNudge; let b0 = fSink; let b1 = fSwell; let b2 = fGround; let b3 = fChroma;
	let b4 = fDim; let b5 = fDeep; let b6 = fGrey; let b7 = fLight; let b8 = fHeadLight; let b9 = fOrange; let c0 = fBreath;
	let l0 = fLightAt; let l1 = fLightR;
	flowFor(st, live, t, s);
	let same = 1.0 - step(0.5, abs(fromSt - st));
	let km = mix(spring(p), 1.0, same);
	let kc = easeInOut(p);
	let kOut = 1.0 - easeInOut(clamp(p / 0.45, 0.0, 1.0));
	let kIn = easeInOut(clamp((p - 0.40) / 0.60, 0.0, 1.0));
	fDrift = mix(a0, fDrift, kc) + 0.10 * kc * (1.0 - same);
	fConv = mix(a1, fConv, km); fAlign = mix(a2, fAlign, km);
	fSwirl = mix(a3, fSwirl, km); fOrbit = mix(a4, fOrbit, km);
	fStretch = mix(a6, fStretch, km); fTail = mix(a7, fTail, km); fPress = mix(a8, fPress, km);
	fNudge = mix(a9, fNudge, km); fSink = mix(b0, fSink, km); fSwell = mix(b1, fSwell, km);
	fGround = mix(b2, fGround, kc); fChroma = mix(b3, fChroma, kc); fDim = mix(b4, fDim, kc);
	fDeep = mix(b5, fDeep, kc); fGrey = mix(b6, fGrey, kc); fBreath = mix(c0, fBreath, kc);
	let wasFlowing = step(0.5, abs(a5)) * (1.0 - same);
	var goal = fTravel;
	if (wasFlowing > 0.5) { goal = gLoop * floor(a5 / gLoop + 0.5) + fTravel; }
	fTravel = mix(a5, goal, select(mix(p * p, 1.0, same), easeOut(p), wasFlowing > 0.5));
	let lightIn = fLight * kIn;
	let lightOut = b7 * kOut;
	if (lightOut > lightIn) { fLightAt = l0; fLightR = l1; }
	fLight = mix(max(lightIn, lightOut), fLight, same);
	fHeadLight = mix(max(fHeadLight * kIn, b8 * kOut), fHeadLight, same);
	let emberUp = fOrange * easeInOut(clamp((p - 0.22) / 0.78, 0.0, 1.0));
	let emberOut = b9 * (1.0 - easeOut(clamp(p / 0.55, 0.0, 1.0)));
	fOrange = mix(max(emberUp, emberOut), fOrange, same * step(0.5, b9));
	fChurn = 0.55 * sin(PI * clamp(p, 0.0, 1.0)) * (1.0 - same);
}

// ---------------------------------------------------------------------------------------------
// A living pill (agent-face.glsl, boards P.1 to P.6): the refined finish, a body that moves, and
// a face of one or two exact marks. The marks: (x, y, half width, half height) and
// (radius, tilt, curvature, strength).
var<private> mL0: vec4<f32>;
var<private> mL1: vec4<f32>;
var<private> mR0: vec4<f32>;
var<private> mR1: vec4<f32>;
var<private> mSolo: f32;
var<private> mTurn: f32;
var<private> mLook: vec2<f32>;
var<private> pSq: f32;
var<private> pHop: f32;
var<private> pTilt: f32;
var<private> pX: f32;
var<private> pNarrow: f32;
var<private> pGaze: vec2<f32>;
// The mouth (strength 0 when the face has none), and what the eyes are: lit (light in both
// themes), with pupils; open (0 while closed in an arc); how shut a blink has them.
var<private> mM0: vec4<f32>;
var<private> mM1: vec4<f32>;
var<private> mLit: f32;
// Kawaii keeps the deep eyes every tile had before they turned light: dark, glinting.
var<private> mDeep: f32;
var<private> mPupil: f32;
var<private> mOpen: f32 = 1.0;
var<private> mShut: f32;
// Each eye's lids: how much of its height the top lid covers (0 to 1), that lid's angle
// (radians; above 0 its inner corner is lower, determined; below, its outer one, worried), and
// how much the bottom lid covers (a smile pushing up).
var<private> mLidL: vec3<f32>;
var<private> mLidR: vec3<f32>;
// Whether a deep eye's glint shows (it dims when stuck), and how big a face's one hop is on
// entering a state that calls for one (waits, done): its personality's amplitude.
var<private> mGlint: f32 = 1.0;
var<private> mAmp: f32 = 1.0;
// The richer eyes (Kawaii, Soft, Toon, and the faces the styleguide is trying): how an eye is drawn (0 a mark
// of ink, 1 an anime eye, 2 a kawaii one, 4 a film one) and, for an anime eye, its style (0
// sparkle, 1 sharp, 2 soft); its lash line's thickness; its brows (thickness, 0 for none; each
// brow's lift and how far its inner end rises); its cheeks.
var<private> mEye: f32;
var<private> mStyle: f32;
var<private> mLash: f32;
var<private> mBrowT: f32;
var<private> mBrow: vec4<f32>;
var<private> mBlush: f32;
// A face's own gesture at rest, added to its pose.
var<private> rGaze: vec2<f32>;
var<private> rTilt: f32;
var<private> rHop: f32;
var<private> rSq: f32;
var<private> rNarrow: f32;

fn rhash(q: f32) -> f32 {
	var p = fract(q * 0.1031 + 0.37);
	p = p * (p + 33.33);
	p = p * (p + p);
	return fract(p);
}
fn cubeOut(t0: f32) -> f32 { let t = 1.0 - clamp(t0, 0.0, 1.0); return 1.0 - t * t * t; }
fn bump(t0: f32) -> f32 { let s = sin(PI * clamp(t0, 0.0, 1.0)); return s * s; }
fn saccade(t: f32) -> f32 {
	if (t <= 0.0) { return 0.0; }
	return cubeOut(t / 0.085) + 0.13 * sin(PI * clamp((t - 0.06) / 0.17, 0.0, 1.0));
}
// A blink: the lids fall fast, hold shut a beat and rise more slowly, easing out, as an eye opens
// slower than it shuts. Shut from 70 to 130 ms, so pixel art's 12 frames a second always catch it
// shut; open again by 320 ms.
fn blinkCurve(t: f32) -> f32 {
	if (t <= 0.0 || t >= 0.32) { return 0.0; }
	if (t < 0.07) { return ss(0.0, 0.07, t); }
	if (t < 0.13) { return 1.0; }
	return 1.0 - cubeOut((t - 0.13) / 0.19);
}
fn blinkAt(T: f32, period: f32, s: f32) -> f32 {
	let c = T / period + s * 7.0;
	let id = floor(c);
	let f = fract(c) * period;
	let at = 0.25 + rhash(id + s) * (period - 1.0);
	var b = blinkCurve(f - at);
	if (rhash(id * 1.7 + s + 0.3) > 0.72) { b = max(b, blinkCurve(f - at - 0.36)); }
	return b;
}
// A glance: where the eyes go (x, y), and the body's slower follow (z).
fn glanceAt(T: f32, period: f32, s: f32) -> vec3<f32> {
	let c = T / period + s * 5.0;
	let id = floor(c);
	let f = fract(c) * period;
	let at = 0.5 + rhash(id + s * 3.0) * (period - 2.5);
	let hold = 0.62 + 0.75 * rhash(id + 0.4 + s);
	let x = f - at;
	let env = saccade(x) * (1.0 - easeInOut((x - hold) / 0.13));
	let follow = easeInOut((x - 0.03) / 0.30) * (1.0 - easeInOut((x - hold - 0.05) / 0.36));
	let pick = rhash(id * 2.3 + s + 0.9);
	var to = vec2<f32>(0.25, 0.95);
	if (pick < 0.40) { to = vec2<f32>(-1.0, -0.05); } else if (pick < 0.80) { to = vec2<f32>(1.0, -0.05); }
	return vec3<f32>(to * env, to.x * follow);
}
// A face's own value, in presence.looks' order from Quiet.
fn pick(f: f32, v: array<f32, 13>) -> f32 {
	var a = v;
	return a[u32(clamp(floor(f + 0.5), 0.0, 12.0))];
}
fn mouth(w: f32, h: f32, r: f32) {
	mM0 = vec4<f32>(0.0, -0.088, w, 0.0);
	mM1 = vec4<f32>(r, 0.0, 2.0 * h / (w * w + h * h + 1.0e-4), 1.0);
}
// The marks at rest: mX0 = centre and half extents, mX1 = radius, turn, curvature, strength.
fn restFace(f: f32) {
	mM0 = vec4<f32>(0.0); mM1 = vec4<f32>(0.0);
	mLit = 0.0; mPupil = 0.0; mOpen = 1.0;
	mLidL = vec3<f32>(0.0); mLidR = vec3<f32>(0.0); mAmp = 1.0; mGlint = 1.0; mDeep = 0.0;
	mEye = 0.0; mStyle = 0.0; mLash = 0.0; mBrowT = 0.0; mBrow = vec4<f32>(0.0); mBlush = 0.0;
	let i = floor(f + 0.5);
	// (On a tile every face's eyes are light, each in its own shape; Kawaii's are deep.)
	if (gTile > 0.5) { mEye = 2.0; }
	if (i < 0.5) {
		mR0 = vec4<f32>(0.158, 0.022, 0.0, 0.060); mR1 = vec4<f32>(0.074, 0.0, 0.0, 1.0);
		mL0 = vec4<f32>(-0.158, 0.022, 0.0, 0.060); mL1 = mR1;
	} else if (i < 1.5) {
		mR0 = vec4<f32>(0.250, 0.030, 0.0, 0.0); mR1 = vec4<f32>(0.090, 0.0, 0.0, 1.0);
		mL0 = vec4<f32>(-0.250, 0.030, 0.0, 0.0); mL1 = mR1;
	} else if (i < 2.5) {
		mR0 = vec4<f32>(0.0, 0.018, 0.0, 0.082); mR1 = vec4<f32>(0.102, 0.0, 0.0, 1.0);
		mL0 = mR0; mL1 = mR1;
	} else if (i < 3.5) {
		mR0 = vec4<f32>(0.150, 0.018, 0.0, 0.062); mR1 = vec4<f32>(0.060, 0.46, 0.0, 1.0);
		mL0 = vec4<f32>(-0.150, 0.018, 0.0, 0.062); mL1 = vec4<f32>(0.060, -0.46, 0.0, 1.0);
	} else if (i < 4.5) {
		// Wide: tall light eyes, set apart.
		mR0 = vec4<f32>(0.218, 0.030, 0.0, 0.070); mR1 = vec4<f32>(0.074, 0.0, 0.0, 1.0);
		mL0 = vec4<f32>(-0.218, 0.030, 0.0, 0.070); mL1 = mR1;
		mLit = 1.0;
	} else if (i < 5.5) {
		// Bold: thick bars, leaning the same way.
		mR0 = vec4<f32>(0.172, 0.035, 0.0, 0.080); mR1 = vec4<f32>(0.062, -0.24, 0.0, 1.0);
		mL0 = vec4<f32>(-0.172, 0.035, 0.0, 0.080); mL1 = mR1;
	} else if (i < 6.5) {
		// Smile: two dots over a smile.
		mR0 = vec4<f32>(0.185, 0.085, 0.0, 0.0); mR1 = vec4<f32>(0.056, 0.0, 0.0, 1.0);
		mL0 = vec4<f32>(-0.185, 0.085, 0.0, 0.0); mL1 = mR1;
		mouth(0.092, -0.050, 0.027);
	} else if (i < 7.5) {
		// Kawaii: big round dark eyes, two highlights, cheeks.
		mR0 = vec4<f32>(0.240, 0.000, 0.0, 0.022); mR1 = vec4<f32>(0.134, 0.0, 0.0, 1.0);
		mL0 = vec4<f32>(-0.240, 0.000, 0.0, 0.022); mL1 = mR1;
		mEye = 2.0; mBlush = 1.0; mPupil = 1.0; mDeep = 1.0;
	}
}
fn arcMarks(w: f32, h: f32, r: f32) {
	let k = 2.0 * h / (w * w + h * h);
	mOpen = 0.0;
	mL0.z = w; mL0.w = 0.0; mL1.x = r; mL1.y = 0.0; mL1.z = k;
	mR0.z = w; mR0.w = 0.0; mR1.x = r; mR1.y = 0.0; mR1.z = k;
}
fn lids(top: f32, angle: f32, bottom: f32) {
	mLidL = vec3<f32>(top, angle, bottom);
	mLidR = mLidL;
}
// (A tile's face. A square is narrower than a pill's long band: the eyes keep inside
// its straight part (the corners' rounding left free), never closer than a gap their own size
// asks for, made smaller only when they can't fit, and lifted a little above the middle, the
// mouth with them.)
const TILE_SPAN: f32 = 0.355;
const TILE_UP: f32 = 0.035;
fn tileFace() {
	let e = max(mL0.z + mL1.x, 0.001);
	if (abs(mL0.x) < 0.01) {
		// (One eye, in the middle: kept as it is, only no wider than the span.)
		grow(min(1.0, TILE_SPAN / e));
	} else {
		let g = max(0.040, 0.32 * e);
		let k = min(1.0, (TILE_SPAN - g) / (2.0 * e));
		grow(k);
		let ek = e * k;
		let c = clamp(abs(mL0.x) * 0.86, g + ek, TILE_SPAN - ek);
		mL0.x = -c;
		mR0.x = c;
	}
	mL0.y = mL0.y + TILE_UP;
	mR0.y = mR0.y + TILE_UP;
	mM0.y = mM0.y * 1.15 + TILE_UP;
	if (gCellU > 0.0) {
		// (Pixel art: its eyes and mouth on the grid's half pixels, the left the right's mirror.)
		let h = 0.5 * gCellU;
		mR0.x = round(mR0.x / h) * h;
		mR0.y = round(mR0.y / h) * h;
		mL0.y = round(mL0.y / h) * h;
		if (abs(mL0.x) > 0.01) { mL0.x = -mR0.x; } else { mL0.x = mR0.x; }
		mM0.y = round(mM0.y / h) * h;
	}
}
fn grow(k: f32) {
	mL0 = vec4<f32>(mL0.xy, mL0.zw * k); mL1.x = mL1.x * k;
	mR0 = vec4<f32>(mR0.xy, mR0.zw * k); mR1.x = mR1.x * k;
}
// How each face performs a state its own way, over the shared grammar: a trait it keeps in
// every state (a resting lid, where it looks, how big its one hop is) and at most a few states it
// plays differently. Waiting and stuck stay legible on every face: a face only tempers them.
fn personality(st: f32, i: f32) {
	let idle = st < 0.5;
	let thinking = st > 0.5 && st < 1.5;
	let working = st > 1.5 && st < 2.5;
	let waits = st > 2.5 && st < 3.5;
	let stuck = st > 3.5 && st < 4.5;
	let done = st > 4.5 && st < 5.5;
	let offline = st > 5.5 && st < 6.5;
	if (i < 0.5) {
		// Quiet: steady, understated. It thinks with lids dropped, not eyes away; it never hops.
		mAmp = 0.0;
		if (thinking) { lids(0.35, 0.0, 0.0); }
	} else if (i < 1.5) {
		// Round: guileless, easily delighted. Wider waiting, smaller stuck, a higher hop.
		mAmp = 1.25;
		if (waits) { grow(1.14); }
		if (stuck) { grow(0.85); }
	} else if (i < 2.5) {
		// Solo: the focused specialist; its one lid says it all. Working, a slit.
		if (working) { lids(0.40, 0.0, 0.22); }
		if (thinking) { lids(0.25, 0.17, 0.0); }
	} else if (i < 3.5) {
		// Sly: wry, its lids always a little down and in. One drops further when it thinks;
		// stuck, its slant straightens: its composure gone.
		if (idle || waits) { lids(select(0.20, 0.30, waits), 0.20, 0.0); }
		if (thinking) { mLidL = vec3<f32>(0.50, 0.20, 0.0); mLidR = vec3<f32>(0.20, 0.20, 0.0); }
		if (done) { lids(0.0, 0.0, 0.0); }
		if (stuck) { mL1.y = 0.0; mR1.y = 0.0; }
	} else if (i < 4.5) {
		// Wide: earnest, a little anxious. Stuck, it shows it; done, relief.
		if (waits) { mL0.w = mL0.w * 1.15; mR0.w = mR0.w * 1.15; }
		if (stuck) { lids(0.30, -0.35, 0.15); }
		if (done) { lids(0.0, 0.0, 0.30); }
	} else if (i < 5.5) {
		// Bold: driven. It thinks with a flat stare, works with lids angled in, and stuck it gets
		// frustrated, never sad; done, its bars straighten.
		mAmp = 1.1;
		if (thinking) { lids(0.35, 0.0, 0.0); }
		if (working) { lids(0.34, 0.26, 0.0); }
		if (stuck) { lids(0.40, 0.50, 0.0); }
		if (waits) { mL1.y = 0.0; mR1.y = 0.0; }
	} else if (i < 6.5) {
		// Smile: the warm host; its mouth is its instrument (below), its eyes smile when done.
		if (done) { lids(0.0, 0.0, 0.30); }
	} else if (i < 7.5) {
		// Kawaii: done, closed arcs and redder cheeks; stuck, smaller eyes and the light dimmed.
		mAmp = 1.3;
		if (done) { arcMarks(0.120, 0.075, 0.032); lids(0.0, 0.0, 0.0); mBlush = 1.6; }
		if (waits) { mBlush = 1.3; }
		if (stuck) { grow(0.86); mGlint = 0.4; }
	}
}
// The brows' grammar, for faces with brows: each brow's lift, then how far its inner end rises
// (worried above 0, set below).
fn brows(st: f32) {
	if (st < 0.5) { mBrow = vec4<f32>(0.0); }
	else if (st < 1.5) { mBrow = vec4<f32>(0.034, -0.006, 0.10, -0.12); }
	else if (st < 2.5) { mBrow = vec4<f32>(-0.018, -0.018, -0.26, -0.26); }
	else if (st < 3.5) { mBrow = vec4<f32>(0.042, 0.042, 0.06, 0.06); }
	else if (st < 4.5) { mBrow = vec4<f32>(0.016, 0.016, 0.40, 0.40); }
	else if (st < 5.5) { mBrow = vec4<f32>(0.030, 0.030, -0.04, -0.04); }
	else { mBrow = vec4<f32>(-0.012, -0.012, 0.0, 0.0); }
}
// A state's expression: one grammar every face reads the same (lids, size, closed arcs), then
// the face's own way of performing it (`personality`).
fn express(st: f32, f: f32) {
	let i = floor(f + 0.5);
	let solo = i > 1.5 && i < 2.5;
	let w = select(0.090, 0.155, solo);
	// Thin marks (bars and dashes) close into arcs; round eyes smile from below.
	let thin = i < 0.5 || (i > 2.5 && i < 3.5) || (i > 4.5 && i < 5.5);
	if (st < 0.5) {
	} else if (st < 1.5) {
		// Thinking: lids a quarter down, eyes up and away (pose), held.
		lids(0.25, 0.0, 0.0);
	} else if (st < 2.5) {
		// Working: focused, lids a little in from above and up from below.
		lids(0.30, 0.17, 0.10);
	} else if (st < 3.5) {
		// Waits on you: eyes wide open.
		mL0.w = mL0.w * 1.16 + 0.026; mR0.w = mR0.w * 1.16 + 0.026;
		mL1.x = mL1.x * 1.08; mR1.x = mR1.x * 1.08;
	} else if (st < 4.5) {
		// Stuck: worried, outer corners down, eyes a little smaller, looking low.
		lids(0.30, -0.26, 0.0);
		grow(0.9);
		mL0.y = mL0.y - 0.012; mR0.y = mR0.y - 0.012;
	} else if (st < 5.5) {
		// Done: happy.
		if (thin) { arcMarks(w, 0.060, 0.034); } else { lids(0.0, 0.0, 0.45); }
	} else {
		arcMarks(w * 0.72, 0.0, 0.026);
		mL1.w = 0.42; mR1.w = 0.42;
	}
	brows(st);
	personality(st, i);
	if (st > 1.5 && st < 2.5 && gAct > 0.5) { actFace(); }
	// A mouth says the state too.
	if (mM1.w > 0.5) {
		if (st < 0.5) {
		} else if (st < 1.5) { mouth(0.070, 0.0, 0.021);
		} else if (st < 2.5) { mouth(0.056, 0.0, 0.021);
		} else if (st < 3.5) { mouth(0.0, 0.0, 0.036);
		} else if (st < 4.5) { mouth(0.075, 0.028, 0.022);
		} else if (st < 5.5) { mouth(0.098, -0.056, 0.027);
		} else { mouth(0.050, 0.0, 0.019); mM1.w = 0.42; }
	}
}
// At rest a face does almost nothing: movement means activity. Idle, it blinks now and then
// in its own way; every other state at rest holds still (waiting and done hop once as they
// begin, in the change). orch_face.luau's `BLINKS` picks when and which: a blink is its clip from
// 0, a double one from 10 s (the second a touch lighter, as a second blink is). The clip starts
// and ends still.
fn rest(st: f32, f: f32, t: f32) -> f32 {
	rGaze = vec2<f32>(0.0); rTilt = 0.0; rHop = 0.0; rSq = 0.0; rNarrow = 0.0;
	if (st > 0.5) { return 0.0; }
	let u = (t - select(0.0, 10.0, t >= 10.0)) * blinkPace(f);
	if (t >= 10.0) { return max(blinkCurve(u), 0.9 * blinkCurve(u - 0.36)); }
	return blinkCurve(u);
}
// How fast a face blinks: Quiet slowly and softly, Bold quick and hard, the rest as blinkCurve.
// (orch_face.luau's BLINKS gives each its clip's length by the same.)
fn blinkPace(f: f32) -> f32 {
	let i = floor(f + 0.5);
	if (i < 0.5) { return 0.74; }
	if (i > 4.5 && i < 5.5) { return 1.18; }
	return 1.0;
}
// A face's own gesture, which it plays when the pointer comes over it (pose's "Noticed"):
// a glance, a side-eye, a tilt, a hop, a nod. It sets the r* lanes and returns its blink.
fn character(f: f32, t: f32) -> f32 {
	rGaze = vec2<f32>(0.0); rTilt = 0.0; rHop = 0.0; rSq = 0.0; rNarrow = 0.0;
	let i = floor(f + 0.5);
	if (i < 0.5) { return blinkCurve(t * 0.75); }
	if (i < 1.5) { return max(blinkCurve(t), blinkCurve(t - 0.36)); }
	if (i < 2.5 || (i > 5.5 && i < 6.5)) {
		let k = select(0.050, 0.070, i > 5.5);
		let h = bump((t - 0.12) / 0.34);
		rHop = k * h;
		rSq = 0.05 * bump(t / 0.14) - 0.6 * k * h + 0.06 * bump((t - 0.44) / 0.16);
		return blinkCurve(t - 0.55);
	}
	if (i < 3.5) {
		let g = saccade(t - 0.05) * (1.0 - easeInOut((t - 1.05) / 0.25));
		rGaze = vec2<f32>(g, 0.0);
		rNarrow = 0.38 * g;
		rTilt = -0.030 * g;
		return 0.0;
	}
	if (i < 4.5) { return blinkCurve(t); }
	if (i < 5.5) {
		let n = bump(t / 0.42);
		rSq = 0.070 * n;
		return blinkCurve(t - 0.48);
	}
	return blinkCurve(t);
}
// How each kind of work moves the eyes: a loop of its own (orch_face.luau's MOVES), still at rest.
fn actPose(T: f32, m: f32, s: f32, reach: f32, breath: f32) {
	let a = floor(gAct + 0.5);
	let moving = m > 0.5;
	if (a < 1.5) {
		// Reading: along a line, a little low, in four steps, then back to its start, dipping to the
		// next line on the way (and up again by the loop's end, so it meets itself).
		let P = 2.4;
		let tt = fract(T / P + s) * P;
		let dur = P - 0.40;
		let at = min(tt, dur) / (dur / 4.0);
		let i = min(floor(at), 3.0);
		let into = (at - i) * (dur / 4.0);
		let back = easeInOut((tt - dur) / 0.30);
		let x = mix(-0.70 + 1.40 * (i + min(saccade(into), 1.08)) / 4.0, -0.70, back);
		let dip = select(0.0, bump((tt - dur) / 0.40), tt > dur);
		pGaze = select(vec2<f32>(0.20, -0.50), vec2<f32>(x * reach, -0.50 - 0.12 * dip), moving);
		pSq = m * (-0.006 * breath);
		pTilt = m * 0.012 * x;
		pX = m * 0.008 * x;
	} else if (a < 2.5) {
		// Writing: eyes down on its line, the pen's small strokes, a nod at each word, then back to
		// the line's start. (A sprite nods a pixel down: smaller, a nod is lost to its grid.)
		let P = 1.6;
		let tt = fract(T / P + s) * P;
		let line = P - 0.30;
		let on = min(tt, line);
		let back = easeInOut((tt - line) / 0.30);
		let stroke = sin(TAU * on / (line / 4.0));
		let nod = select(bump(fract(on / (line / 2.0)) / 0.30), 0.0, tt >= line);
		let x = mix(-0.35 + 0.70 * on / line + 0.10 * stroke, -0.35, back);
		pGaze = select(vec2<f32>(-0.10, -0.75), vec2<f32>(x * reach, -0.75 - 0.20 * nod), moving);
		pHop = m * select(0.006, -0.032, gMode > 0.5) * nod;
		pSq = m * 0.012 * nod;
		pTilt = m * 0.010 * stroke;
	} else if (a < 3.5) {
		// Searching: quick looks to four places, up and around.
		let P = 2.4;
		let tt = fract(T / P + s) * P;
		let slot = floor(tt / 0.6);
		let into = tt - slot * 0.6;
		let k = floor(s * 97.0);
		let before = gmod(slot + 3.0, 4.0);
		let to = vec2<f32>(rhash(slot * 1.7 + k) * 2.0 - 1.0, 0.20 + 0.70 * rhash(slot * 2.9 + 1.3 + k));
		let was = vec2<f32>(rhash(before * 1.7 + k) * 2.0 - 1.0, 0.20 + 0.70 * rhash(before * 2.9 + 1.3 + k));
		let g = mix(was, to, min(saccade(into), 1.1));
		pGaze = select(vec2<f32>(0.60, 0.60), vec2<f32>(g.x * reach, g.y), moving);
		pTilt = m * -0.020 * g.x;
		pHop = m * 0.010 * bump(into / 0.20);
	} else if (a < 4.5) {
		// Running: the eyes follow a slow circle, as a spinner turns.
		let ang = TAU * fract(T / 2.0 + s);
		pGaze = select(vec2<f32>(0.50, 0.35), vec2<f32>(0.60 * cos(ang) * reach, 0.42 * sin(ang)), moving);
		pTilt = m * 0.015 * cos(ang);
		pSq = m * (0.008 - 0.012 * breath);
	} else if (a < 5.5) {
		// Browsing: down a page in three steps, drifting side to side, then back to its top.
		let P = 3.0;
		let tt = fract(T / P + s) * P;
		let dur = P - 0.45;
		let at = min(tt, dur) / (dur / 3.0);
		let i = min(floor(at), 2.0);
		let into = (at - i) * (dur / 3.0);
		let back = easeInOut((tt - dur) / 0.35);
		let y = mix(0.45 - 1.05 * (i + min(saccade(into), 1.06)) / 3.0, 0.45, back);
		let x = 0.35 * sin(TAU * tt / P * 2.0);
		pGaze = select(vec2<f32>(0.10, -0.10), vec2<f32>(x * reach, y), moving);
		pTilt = m * 0.010 * x;
	} else {
		// Delegating: it looks one way, then the other, as if passing work on; a hop at each turn.
		let P = 2.4;
		let tt = fract(T / P + s) * P;
		let second = tt > 1.2;
		let into = tt - select(0.0, 1.2, second);
		let g = min(saccade(into), 1.08);
		let x = select(mix(1.0, -1.0, g), mix(-1.0, 1.0, g), second);
		pGaze = select(vec2<f32>(-0.90, 0.10), vec2<f32>(x * 0.95 * reach, 0.10), moving);
		pHop = m * 0.030 * bump(into / 0.35);
		pSq = m * (0.020 * bump(into / 0.20) - 0.025 * bump(into / 0.35));
		pTilt = m * -0.030 * x;
	}
}
// The lids and brows each kind of work wears, over the face's own.
fn actFace() {
	let a = floor(gAct + 0.5);
	if (a < 1.5) { lids(0.30, 0.0, 0.10); mBrow = vec4<f32>(-0.010, -0.010, -0.10, -0.10); }
	else if (a < 2.5) { lids(0.42, 0.10, 0.0); mBrow = vec4<f32>(-0.020, -0.020, -0.25, -0.25); }
	else if (a < 3.5) { lids(0.0, 0.0, 0.0); grow(1.05); mBrow = vec4<f32>(0.040, 0.020, 0.10, 0.0); }
	else if (a < 4.5) { lids(0.26, 0.0, 0.20); mBrow = vec4<f32>(-0.010, -0.010, -0.18, -0.18); }
	else if (a < 5.5) { lids(0.20, 0.0, 0.05); mBrow = vec4<f32>(0.010, 0.010, 0.0, 0.0); }
	else { lids(0.08, 0.0, 0.0); mBrow = vec4<f32>(0.030, 0.0, 0.05, -0.05); }
}
fn pose(st: f32, T: f32, m: f32, f: f32, s: f32) {
	pSq = 0.0; pHop = 0.0; pTilt = 0.0; pX = 0.0; pNarrow = 0.0;
	pGaze = vec2<f32>(0.0);
	let moving = m > 0.5;

	// Each face has its own pace.
	let blinkP = pick(f, array<f32, 13>(5.1, 3.4, 4.2, 5.6, 3.6, 5.0, 4.0, 3.6, 4.4, 4.2, 4.4, 5.8, 4.8));
	let glanceP = pick(f, array<f32, 13>(6.3, 4.0, 4.8, 7.2, 5.0, 6.0, 4.6, 4.2, 4.8, 4.6, 4.8, 7.0, 5.4));
	let breathR = pick(f, array<f32, 13>(0.95, 1.25, 1.0, 0.85, 1.0, 0.9, 1.2, 1.25, 1.15, 1.1, 1.15, 0.85, 1.0));
	let reach = pick(f, array<f32, 13>(0.78, 1.0, 1.2, 1.05, 1.0, 0.8, 1.0, 1.0, 1.15, 1.1, 1.15, 0.8, 1.2));
	let lean = pick(f, array<f32, 13>(0.022, 0.022, 0.045, 0.022, 0.03, 0.03, 0.05, 0.06, 0.05, 0.05, 0.05, 0.025, 0.04));

	// A breath fills quickly and lets go slowly.
	let phase = fract(T * breathR / 3.6 + s);
	let quiet = gQuiet > 0.5;
	let breath = select(select(1.0 - easeInOut((phase - 0.40) / 0.60), easeInOut(phase / 0.40), phase < 0.40), 0.5, quiet);
	let sway = select((vnoise(vec2<f32>(T * 0.19 + s * 9.0, 2.0)) - 0.5) * 2.0, 0.0, quiet);
	let wander = select((vnoise(vec2<f32>(T * 0.13 + s * 4.0, 7.0)) - 0.5) * 2.0, 0.0, quiet);
	var blink = m * blinkAt(T, blinkP, s);
	rGaze = vec2<f32>(0.0); rTilt = 0.0; rHop = 0.0; rSq = 0.0; rNarrow = 0.0;
	if (quiet) { blink = (1.0 - m) * rest(st, f, gMoment); }

	if (st < 0.5) {
		let g = glanceAt(T, glanceP, s);
		let c = fract((T + s * 21.0) / 17.0) * 17.0;
		let sigh = select(0.0, bump(c / 1.9), c < 1.9);
		let release = select(0.0, bump((c - 1.5) / 1.2), c >= 1.5 && c < 2.7);
		pGaze = m * vec2<f32>(g.x * reach, g.y * 0.8);
		pSq = m * (0.014 - 0.028 * breath - 0.034 * sigh + 0.024 * release);
		pTilt = m * (0.014 * sway - g.z * lean);
		pX = m * (0.008 * wander + g.z * 0.014);
		pNarrow = m * sigh * 0.28;
	} else if (st < 1.5) {
		// Quiet, two looks that close on themselves: a loop of 2.4 s.
		let stepT = select(1.45, 1.2, quiet);
		let c = T / stepT + s * 3.0;
		let raw = floor(c);
		let id = select(raw, gmod(raw, 2.0), quiet);
		let before = select(raw - 1.0, gmod(raw - 1.0, 2.0), quiet);
		let tt = fract(c) * stepT;
		let a = rhash(id + s) * 1.5 - 0.75;
		let b = rhash(before + s) * 1.5 - 0.75;
		let x = select(0.55, mix(b, a, min(saccade(tt), 1.1)), moving);
		// (Its height goes with it, never in one step.)
		let lift = 0.78 + 0.16 * (mix(rhash(before * 1.9 + s), rhash(id * 1.9 + s), min(saccade(tt), 1.0)) - 0.5);
		pGaze = vec2<f32>(x * reach, select(0.78, lift, moving));
		pTilt = -0.040 + m * (0.026 * sway - 0.018 * x);
		pSq = m * (0.008 - 0.016 * breath);
		pX = m * 0.012 * x;
	} else if (st < 2.5 && gAct > 0.5) {
		actPose(T, m, s, reach, breath);
	} else if (st < 2.5) {
		let lineT = 1.92;
		let tt = fract(T / lineT + s) * lineT;
		let steps = 5.0;
		let dur = lineT - 0.34;
		let at = min(tt, dur) / (dur / steps);
		let i = min(floor(at), steps - 1.0);
		let into = (at - i) * (dur / steps);
		let back = easeInOut((tt - dur) / 0.20);
		let x = mix(-0.72 + 1.44 * (i + min(saccade(into), 1.08)) / steps, -0.72, back);
		let nod = select(0.0, bump(into / 0.20), tt < dur);
		let dip = select(0.0, bump((tt - dur) / 0.34), tt > dur);
		pGaze = select(vec2<f32>(0.45, -0.30), vec2<f32>(x * reach, -0.30 - 0.20 * dip), moving);
		pHop = m * (0.010 * nod);
		pSq = m * (0.016 * nod - 0.006 * breath);
		pTilt = m * (0.018 * x + 0.006 * sway);
		pX = m * 0.010 * x;
	} else if (st < 3.5) {
		let c = fract(T / 2.7 + s) * 2.7;
		let h1 = select(0.0, sin(PI * c / 0.34), c < 0.34);
		let h2 = select(0.0, sin(PI * (c - 0.42) / 0.30) * 0.72, c >= 0.42 && c < 0.72);
		let land = select(0.0, bump((c - 0.34) / 0.08), c >= 0.34 && c < 0.42)
			+ select(0.0, bump((c - 0.72) / 0.18) * 0.8, c >= 0.72 && c < 0.90);
		let crouch = select(0.0, bump((c - 2.5) / 0.2), c > 2.5);
		pHop = select(select(0.05, 0.0, quiet), 0.125 * max(h1, h2), moving);
		pSq = select(select(-0.03, 0.0, quiet), 0.10 * land + 0.055 * crouch - 0.060 * max(h1, h2) - 0.006 * breath, moving);
		pTilt = m * 0.010 * sway;
	} else if (st < 4.5) {
		let c = fract(T / 3.3 + s) * 3.3;
		let press = easeInOut(c / 0.28) * (1.0 - easeInOut((c - 0.92) / 0.34));
		let shake = select(0.0, sin((c - 0.28) * 44.0) * bump((c - 0.28) / 0.64), c > 0.28 && c < 0.92);
		let sag = easeInOut((c - 1.0) / 0.45) * (1.0 - easeInOut((c - 2.8) / 0.45));
		let dir = select(-1.0, 1.0, rhash(s + 0.7) > 0.5);
		pGaze = select(vec2<f32>(-0.45, -0.45), vec2<f32>(dir * mix(0.65, 0.2, sag), mix(0.0, -0.75, sag)), moving);
		pX = m * (dir * 0.040 * press + 0.018 * shake);
		pTilt = select(0.04, dir * -0.060 * press + 0.040 * sag * dir, moving);
		pSq = select(0.04, 0.040 * press + 0.070 * sag, moving);
		pNarrow = m * sag * 0.24;
	} else if (st < 5.5) {
		let c = fract(T / 5.6 + s) * 5.6;
		let nod = select(0.0, bump(c / 0.62), c < 0.62);
		pSq = 0.040 + m * (0.012 - 0.022 * breath + 0.030 * nod);
		pTilt = m * 0.034 * sin(T * 0.72 + s * 6.0);
		pHop = m * 0.014 * select(0.0, sin(PI * (c - 0.14) / 0.34), c > 0.14 && c < 0.48);
		blink = 0.0;
	} else {
		pSq = 0.06;
		blink = 0.0;
	}

	pGaze = pGaze + rGaze; pTilt = pTilt + rTilt; pHop = pHop + rHop; pSq = pSq + rSq;
	pNarrow = max(pNarrow, rNarrow);
	// Noticed: the pointer came over it (orch_face.luau plays its clock from 20 s). It
	// answers the hand without changing what it is doing: it plays its own gesture. Busy, it
	// doesn't look.
	let rt = gMoment - 20.0;
	if (rt >= 0.0) {
		let env = easeInOut(rt / 0.18) * (1.0 - easeInOut((rt - 0.85) / 0.30));
		let hop = bump(rt / 0.35);
		if (st < 0.5 || (st > 2.5 && st < 3.5) || (st > 4.5 && st < 5.5)) {
			// Awake, it plays its own gesture.
			blink = max(blink, character(f, rt));
			pGaze = pGaze + rGaze; pTilt = pTilt + rTilt; pHop = pHop + rHop; pSq = pSq + rSq;
			pNarrow = max(pNarrow, rNarrow);
		}
	}
	// A blink (or a squint) closes the lids over the eye as it is: drawRich draws them
	// (`blinkLids`).
	mShut = max(blink, pNarrow);
}
// A stadium along a true circular arc, so a stroke keeps one width from end to end.
fn markD(p: vec2<f32>, a: vec4<f32>, b: vec4<f32>) -> f32 {
	var q = rot(p - a.xy, b.y);
	if (abs(b.z) > 0.01) {
		let Rc = 1.0 / abs(b.z);
		let up = select(-1.0, 1.0, b.z > 0.0);
		let v = vec2<f32>(q.x, up * q.y + Rc);
		q = vec2<f32>(atan2(v.x, v.y) * Rc, up * (length(v) - Rc));
	}
	let e = abs(q) - a.zw;
	return length(max(e, vec2<f32>(0.0))) + min(max(e.x, e.y), 0.0) - b.x;
}
// What an eye's lids leave of it: above 0 is under a lid. `side` is 1 for the right eye. `mBow`
// curves both lids up at the eye's corners (a kawaii eye shuts in a soft smile, not a dash).
var<private> mBow: f32;
fn lidCut(p: vec2<f32>, c: vec2<f32>, h: f32, lid: vec3<f32>, side: f32) -> f32 {
	var d = -1.0e3;
	let bow = mBow * (p.x - c.x) * (p.x - c.x) / max(h, 1.0e-3);
	if (lid.x > 0.001) {
		let top = c.y + h * (1.0 - 2.0 * lid.x) + side * (p.x - c.x) * tan(lid.y) + bow;
		d = max(d, (p.y - top) * cos(lid.y));
	}
	if (lid.z > 0.001) {
		d = max(d, c.y - h * (1.0 - 2.0 * lid.z) + bow - p.y);
	}
	return d;
}
// The lids a blink (or a squint, `mShut`) closes over the eye's own: the top one falls to a line
// a little below its middle and the bottom one rises to meet it, so a shut eye is a line as wide
// as the eye, never an eye made smaller; a slanted lid levels as it shuts. `fm` is where they
// meet and `th` the line they leave, as parts of the eye's height from its bottom.
fn blinkLids(lid: vec3<f32>, fm: f32, th: f32) -> vec3<f32> {
	let s = mShut;
	if (s <= 0.001) { return lid; }
	let top = 1.0 - fm - 0.5 * th;
	let bot = fm - 0.5 * th;
	return vec3<f32>(max(lid.x, mix(lid.x, top, s)), lid.y * (1.0 - s), max(lid.z, mix(lid.z, bot, s * s)));
}
fn faceD(fp: vec2<f32>) -> f32 {
	let fg = fp - mLook;
	let pl = (fg - mL0.xy) / (1.0 - mTurn) + mL0.xy;
	let pr = (fg - mR0.xy) / (1.0 + mTurn) + mR0.xy;
	let dR = max(markD(pr, mR0, mR1) * (1.0 + mTurn), lidCut(pr, mR0.xy, mR0.w + mR1.x, mLidR, 1.0));
	var d = dR;
	if (mSolo < 0.5) {
		d = min(max(markD(pl, mL0, mL1) * (1.0 - mTurn), lidCut(pl, mL0.xy, mL0.w + mL1.x, mLidL, -1.0)), dR);
	}
	if (mM1.w > 0.01) { d = min(d, markD(fg, mM0, mM1)); }
	return d;
}
// One eye's shape where its lids leave it, in its own turned space: x what shows, y the eye
// alone, z its lid's cut.
fn eyeShape(pe: vec2<f32>, a: vec4<f32>, b: vec4<f32>, lid: vec3<f32>, side: f32, tk: f32) -> vec3<f32> {
	let dE = markD(pe, a, b) * tk;
	let dC = lidCut(pe, a.xy, a.w + b.x, lid, side);
	return vec3<f32>(max(dE, dC), dE, dC);
}
// The row (in pixels from its middle) of a sprite's arc `k` pixels out, on a circle of radius `Rc`
// bowed up (`up` 1) or down.
fn arcRow(k: f32, Rc: f32, up: f32, u: f32) -> f32 {
	let x = k * u;
	return round(-up * (Rc - sqrt(max(Rc * Rc - x * x, 0.0))) / u);
}
// A mark (markD's) as a sprite draws it when it is an arc or a dot, on a grid of pixels `u` wide:
// a line a pixel thick, a pixel to each column, stepping as its curve does and down a column where
// it steps more than one; with no length, a block as wide as the mark. x is -u on it and u off it,
// yz its middle on the grid. (On the face's middle its columns pair off about it, so the sprite
// stays its own mirror.)
fn pxArc(p: vec2<f32>, a: vec4<f32>, b: vec4<f32>, u: f32) -> vec3<f32> {
	let mid = abs(a.x) < 0.01;
	let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), a.xy >= vec2<f32>(0.0));
	let ax = abs(a.xy) / u;
	if (a.z < 0.5 * u) {
		var nb = vec2<f32>(max(round(2.0 * b.x / u), 1.0));
		if (mid) { nb.x = max(2.0 * round(b.x / u), 2.0); }
		let odd = nb - 2.0 * floor(nb * 0.5) > vec2<f32>(0.5);
		let c = s * select(floor(ax + 0.5), floor(ax) + 0.5, odd) * u;
		let q = abs(p - c) - 0.5 * nb * u;
		return vec3<f32>(select(u, -u, max(q.x, q.y) < 0.0), c);
	}
	let c = vec2<f32>(select(s.x * (floor(ax.x) + 0.5) * u, 0.0, mid), s.y * (floor(ax.y) + 0.5) * u);
	let Rc = 1.0 / max(abs(b.z), 1.0e-4);
	let up = select(-1.0, 1.0, b.z >= 0.0);
	let o = select(0.0, 0.5, mid);
	let half = round(Rc * sin(min(a.z / Rc, 0.5 * PI)) / u - o) + o;
	let ij = (p - c) / u;
	let k = round(abs(ij.x) - o) + o;
	let j = round(ij.y);
	let ri = arcRow(k, Rc, up, u);
	let rn = arcRow(max(k - 1.0, o), Rc, up, u);
	let lo = select(ri, rn + 1.0, ri > rn + 1.5);
	let hi = select(ri, rn - 1.0, ri < rn - 1.5);
	return vec3<f32>(select(u, -u, k < half + 0.25 && j > lo - 0.5 && j < hi + 0.5), c);
}
fn over(col: vec3<f32>, c: vec3<f32>, a: f32) -> vec3<f32> { return mix(col, c, clamp(a, 0.0, 1.0)); }
fn disc(p: vec2<f32>, c: vec2<f32>, r: vec2<f32>, aa: f32) -> f32 {
	let q = (p - c) / r;
	return 1.0 - ss(-aa, aa, (length(q) - 1.0) * min(r.x, r.y));
}
// The one rich eye left, kawaii's (mEye 2): a deep, nearly black eye with its hue glowing at
// the bottom, a darker rim and two clean highlights, a hairline lash, cheeks. Detail fades out
// below a card's size, where it would only blur. (The anime, film and sharp eyes were tried here
// and retired.)
fn drawRich(col0: vec3<f32>, fp: vec2<f32>, aa: f32, lod: f32, off: f32) -> vec3<f32> {
	var col = col0;
	let night = gNight;
	let ck = min(gK, 1.0);
	let fine = ss(0.15, 0.55, lod);
	let fg = fp - mLook;
	let ink = mix(oklch(0.21, 0.075 * ck, gH1), oklch(0.17, 0.05 * ck, gH1), night);
	// (A blinking eye keeps its light until its lids nearly meet: shut, the line is its ink.)
	let closed = clamp(max(1.0 - mOpen, ss(0.86, 0.97, mShut)), 0.0, 1.0);
	// Cheeks, under the eyes.
	if (mBlush * (1.0 - off) > 0.01) {
		let blush = mix(oklch(0.72, 0.14, 14.0), oklch(0.62, 0.13, 10.0), night);
		for (var k = 0; k < 2; k = k + 1) {
			let side = select(-1.0, 1.0, k == 1);
			let cq = (fp - mLook * 0.6 - vec2<f32>(side * 0.270, -0.150 + TILE_UP)) / vec2<f32>(0.090, 0.048);
			var ba = exp(-dot(cq, cq));
			if (gCellU > 0.0) {
				// (A sprite's cheek is a line of three pixels on its grid, the left the right's mirror.)
				let u = gCellU;
				let bc = vec2<f32>(side * (floor(0.270 / u) + 0.5) * u, (floor((-0.150 + TILE_UP) / u) + 0.5) * u)
					+ round(mLook * 0.6 / u) * u;
				ba = select(0.0, 1.0, abs(fp.x - bc.x) < 1.5 * u && abs(fp.y - bc.y) < 0.5 * u);
			}
			col = over(col, blush, ba * 0.70 * min(mBlush, 1.6) / 1.6 * 1.25 * (1.0 - off));
		}
	}
	for (var k = 0; k < 2; k = k + 1) {
		let right = k == 1;
		let side = select(-1.0, 1.0, right);
		let X0 = select(mL0, mR0, right);
		let X1 = select(mL1, mR1, right);
		let lid0 = select(mLidL, mLidR, right);
		let hEye = max(X0.w + X1.x, 1.0e-3);
		// (Shut, its lids meet two fifths of the way up; Kawaii's in a soft smile.)
		var lid = blinkLids(lid0, 0.40, 0.030 / (2.0 * hEye));
		mBow = select(0.0, 0.5 * mShut * mShut, mDeep > 0.5 && gCellU <= 0.0);
		let tk = select(1.0 - mTurn, 1.0 + mTurn, right);
		let pe = (fg - X0.xy) / tk + X0.xy;
		var dV = eyeShape(pe, X0, X1, lid, side, tk).x;
		let ww = max(X0.z + X1.x, 1.0e-3);
		// (Where a sprite's eye sits on its grid: a deep eye's glint is set from it.)
		var ec = X0.xy;
		if (gCellU > 0.0 && max(ww, X0.w + X1.x) < 1.4 * gCellU) {
			// (A sprite's dot of an eye is a block of its pixels, two by two, its bottom row as it
			// blinks (one row, it is gone for the shut frame): three across, it would be a cross.)
			let u1 = gCellU;
			let tall = X0.w + X1.x > 0.75 * u1;
			let c = vec2<f32>(round(X0.x / u1) * u1, select((floor(X0.y / u1) + 0.5) * u1, round(X0.y / u1) * u1, tall));
			let hb = select(0.5 * u1, u1, tall);
			let q = abs(pe - c) - vec2<f32>(u1, hb);
			let shut = lidCut(pe, c, hb, blinkLids(vec3<f32>(0.0), select(0.5, 0.25, tall), select(0.0, 0.5, tall)), side);
			dV = max(max(max(q.x, q.y), lidCut(pe, X0.xy, X0.w + X1.x, lid0, side)), shut);
			ec = c;
		} else if (gCellU > 0.0 && abs(X1.z) < 0.01) {
			// (A sprite's eye is a whole number of its pixels each way, set on its grid, rounded as
			// much as whole pixels allow: drawn as it fell on the grid, a bar six pixels tall lost a
			// row to each cap and read as a dot. Three wide it is a bar with square ends (rounded, it
			// would end in a point); wider, an even number, so its caps end on two pixels and a blink
			// narrows it about its middle. Turned, it is a bar with square ends whose rows shift a
			// whole pixel at a time: a turned cap is a stray pixel.)
			let u1 = gCellU;
			let hE = X0.w + X1.x;
			let turned = abs(X1.y) >= 0.05;
			let v = 2.0 * ww / u1 + 0.4;
			var nx = round(v);
			// (One eye in the middle is an even number wide, so the sprite stays its own mirror.)
			if ((nx > 3.5 && !turned) || abs(X0.x) < 0.01) { nx = 2.0 * round(v * 0.5); }
			let n = vec2<f32>(max(nx, 2.0), max(round(2.0 * hE / u1), 1.0));
			// (A blink takes it a whole row at a time, from the top, to the one row two fifths up.)
			let jc = clamp(floor(0.40 * n.y), 0.0, n.y - 1.0);
			lid = blinkLids(lid0, (jc + 0.5) / n.y, 1.0 / n.y);
			let odd = n - 2.0 * floor(n * 0.5) > vec2<f32>(0.5);
			// (Its middle between two pixels, or on one when that number is odd: the nearest such
			// place away from the face's middle, so it sits alike at every size.)
			let ax = abs(X0.xy) / u1;
			let c = select(vec2<f32>(-1.0), vec2<f32>(1.0), X0.xy >= vec2<f32>(0.0))
				* select(floor(ax + 0.5), floor(ax) + 0.5, odd) * u1;
			let hs = 0.5 * n * u1;
			// (Its corners as round, for its size, as the eye's own.)
			let rs = select(min(X1.x / max(min(ww, hE), 1.0e-4), 1.0) * min(hs.x, hs.y), 0.0, (odd.x && n.x < 3.5) || turned);
			let sh = select(0.0, round((pe.y - c.y) * tan(X1.y) / u1) * u1, turned);
			let e = abs(pe - vec2<f32>(sh, 0.0) - c) - (hs - rs);
			let dB = length(max(e, vec2<f32>(0.0))) + min(max(e.x, e.y), 0.0) - rs;
			// (A corner pixel is in only when its middle is well inside the curve: one the curve
			// only grazes would square a cap.)
			dV = max(dB + 0.16 * u1, lidCut(pe, c, hs.y, lid, side));
			ec = c;
		} else if (gCellU > 0.0) {
			// (A sprite's arc, a happy eye or a sleeping one: drawn as it fell on the grid, a
			// sleeping eye's arc was a T.)
			let pa = pxArc(pe, X0, X1, gCellU);
			ec = pa.yz;
			dV = max(pa.x, lidCut(pe, ec, X1.x, lid, side));
		}
		let u = (pe - X0.xy) / vec2<f32>(ww, max(X0.w + X1.x, 1.0e-3));
		// (A sprite's pixel is in its eye when its middle is well inside: one its edge only grazes
		// would be half its ink, or a pixel's bump on a round eye's top.)
		let aEye = select(1.0 - ss(-aa, aa, dV), select(0.0, 1.0, dV < -0.04 * gCellU), gCellU > 0.0);
		let hh = max(X0.w + X1.x, 1.0e-3);
		let mm = min(ww, hh);
		let px = gCellU > 0.0;
		// (How much this point's edge faces up: the top of an eye, under its lid.)
		let ny = (eyeShape(pe + vec2<f32>(0.0, 0.006), X0, X1, lid, side, tk).x - dV) / 0.006;
		// (Every eye is light, as Zimmer's Wide was: white, the face's hue deep in its bottom, and
		// no pupil and no glint. What a face feels is in its eyes' shape and how they move.)
		var eye = mix(oklch(0.990, 0.012, gH1), oklch(0.880, 0.060 * ck, gH1), ss(0.2, -1.0, u.y));
		// (It is set into the face, a well lit from above, its depth in proportion to the eye: its
		// top wall in shade, deepest at the edge and fading inward; a little shade all round where
		// the wall meets it; its bottom wall catching the light in a thin bright line.)
		let wall = 0.30 * mm;
		let inW = 1.0 - ss(0.0, wall, -dV);
		let up = ss(-0.15, 0.85, ny);
		let down = ss(-0.15, 0.85, -ny);
		if (px) {
			// (A sprite's: light, its lower half that hue when it is large enough to show two, a
			// step and not a blend.)
			eye = select(oklch(0.990, 0.012, gH1), oklch(0.880, 0.060 * ck, gH1), mm >= 3.0 * gCellU && u.y < -0.05);
		} else {
			let shade = oklch(0.70, 0.085 * ck, gH1);
			eye = mix(eye, shade, inW * inW * (0.18 + 0.62 * up) * fine);
			let rim = 1.0 - ss(0.0, 0.10 * mm, -dV);
			eye = mix(eye, vec3<f32>(1.0), rim * down * 0.75 * fine);
		}
		var gl = 0.0;
		if (mDeep > 0.5) {
			// (Kawaii's deep eye: its ink, a little of its hue lighter in its bottom, a darker rim
			// inside, and a glint, two in a large one.)
			eye = mix(oklch(0.42, 0.14 * ck, gH1), oklch(0.15, 0.05 * ck, gH1), ss(-0.95, 0.6, u.y));
			let uc = (pe - X0.xy) / mm;
			let gA = vec2<f32>(-0.28 * ww, 0.34 * hh) / mm;
			if (px) {
				let inkE = oklch(0.15, 0.05 * ck, gH1);
				eye = select(inkE, mix(inkE, col0, 0.42), mm >= 3.0 * gCellU && u.y < -0.05);
				// (A sprite's glint: one pixel, two by two in a large eye, the same in both eyes;
				// where that falls outside a small eye's rounded corner, one pixel in; all or
				// nothing, and none in an eye too small to hold one.)
				let u1 = gCellU;
				let gc = ec + gA * mm;
				let big = mm > 2.6 * u1;
				var gs = select((floor(gc / u1) + 0.5) * u1, round(gc / u1) * u1, big);
				// (Placed by the eye's own lids: a blink's covers it where it is.)
				if (eyeShape(gs, X0, X1, lid0, side, 1.0).x > -0.25 * u1) {
					gs = gs + u1 * vec2<f32>(sign(X0.x - gs.x), sign(X0.y - gs.y));
				}
				let r = select(0.5 * u1, u1, big);
				gl = select(0.0, 0.97, mGlint > 0.5 && mm > 1.8 * u1 && abs(fg.x - gs.x) < r && abs(fg.y - gs.y) < r && dV < 0.0);
			} else {
				eye = over(eye, oklch(0.10, 0.03, gH1), ss(-0.022, -0.003, dV) * 0.55 * fine);
				gl = disc(uc, gA, vec2<f32>(0.34, 0.34), aa / mm) * mGlint * 0.97
					+ disc(uc, vec2<f32>(0.40 * ww, -0.34 * hh) / mm, vec2<f32>(0.14, 0.14), aa / mm) * mGlint * fine * 0.85;
			}
			eye = over(eye, vec3<f32>(1.0), min(gl, 1.0));
		}
		// Shut (a blink, an arc), the eye is its ink.
		eye = mix(eye, ink, closed);
		eye = mix(eye, vec3<f32>(dot(eye, vec3<f32>(0.30, 0.55, 0.15))), off);
		col = over(col, eye, aEye);
		if (closed < 0.99 && !px) {
			let open = 1.0 - closed;
			// (The face's own lip round the well: lit just above it, where it faces the light, and
			// a shade darker just under it; a body's tone, never a drawn line.)
			if (mDeep < 0.5) {
				let lip = 1.0 - ss(0.0, 0.16 * mm, dV);
				let outside = ss(-aa, aa, dV);
				col = mix(col, col + (vec3<f32>(1.0) - col) * 0.40, lip * outside * up * 0.55 * open * fine);
				col = mix(col, col * 0.80, lip * outside * down * 0.40 * open * fine);
			}
			// (Its edge where wall meets lip: deepest along its top; by day a fainter line all round,
			// so a light eye never melts into a pale body.)
			let band = 1.0 - ss(-aa, aa, abs(dV + 0.0015) - 0.0045);
			let edgeC = mix(ink, col0 * 0.45, 0.35);
			let light = (1.0 - mDeep) * mix(0.22, 0.0, night);
			col = over(col, edgeC, band * open * max(up * 0.50, light));
		}
	}
	mBow = 0.0;
	if (mM1.w > 0.01) {
		var aM = 1.0 - ss(-aa, aa, markD(fg, mM0, mM1));
		// (A sprite's mouth is drawn as its arcs are.)
		if (gCellU > 0.0) { aM = select(0.0, 1.0, pxArc(fg, mM0, mM1, gCellU).x < 0.0); }
		col = over(col, ink, aM * min(mM1.w, 1.0));
	}
	return col;
}
// The face in the fluid: the Agent's deepest ink by day, its light by night, one clean edge.
// Lit eyes are light in both themes; pupils are its deepest ink, with a glint. `off` is how far
// it has gone offline (0 to 1), grey as it goes.
fn drawMarks(col0: vec3<f32>, b: vec2<f32>, f: f32, aa: f32, lod: f32, ember: f32, off: f32) -> vec3<f32> {
	var col = col0;
	let night = gNight;
	let fp = b / (1.0 + 0.36 * (1.0 - lod));
	mSolo = select(0.0, 1.0, f > 1.5 && f < 2.5);
	mLook = pGaze * vec2<f32>(select(0.052, 0.075, mSolo > 0.5), 0.034) * (1.0 - 0.55 * mPupil);
	mTurn = clamp(pGaze.x, -1.0, 1.0) * 0.07;
	if (gCellU > 0.0) {
		mLook = round(mLook / gCellU) * gCellU;
		mTurn = 0.0;
	}
	if (mEye > 0.5) { return drawRich(col, fp, aa, lod, off); }
	let ck = min(gK, 1.0);
	let d = faceD(fp);
	let strength = mR1.w;
	let zp = (b - vec2<f32>(0.0, 0.02)) / vec2<f32>(0.50, 0.33);
	let zone = exp(-dot(zp, zp)) * strength;
	var dusk = mix(oklch(0.34, 0.100 * ck, gH1), oklch(0.42, 0.130, 40.0), ember);
	dusk = mix(dusk, vec3<f32>(0.20), off);
	col = mix(mix(col, col + (vec3<f32>(1.0) - col) * 0.18 * (1.0 - mLit), zone), mix(col, dusk, zone * 0.50), night);
	let seat = faceD(fp + vec2<f32>(0.0, 0.011));
	let catchLight = (1.0 - ss(-aa, aa, seat)) * ss(-aa, aa, d) * lod;
	col = col + catchLight * strength * mix(vec3<f32>(0.20), vec3<f32>(-0.07), night) * mix(vec3<f32>(1.0) - col, col, night);
	let rise = ss(-0.16, 0.16, fp.y);
	var deep = mix(mix(oklch(0.235, 0.105 * ck, gH1), oklch(0.300, 0.125 * ck, gH1), rise),
		mix(oklch(0.270, 0.095, 34.0), oklch(0.330, 0.115, 36.0), rise), ember);
	var glowInk = mix(mix(oklch(0.930, 0.040 * ck, gH1), oklch(0.995, 0.012, gH1), rise),
		mix(oklch(0.945, 0.045, 74.0), oklch(0.995, 0.015, 82.0), rise), ember);
	deep = mix(deep, vec3<f32>(0.32), off); glowInk = mix(glowInk, vec3<f32>(0.80), off);
	let a = 1.0 - ss(-aa, aa, d);
	// A lit eye by day keeps a hairline of its ink, so it never melts into a pale body.
	if (mLit > 0.5) {
		let ring = (1.0 - ss(-aa, aa, d - 0.012)) * (1.0 - a) * (1.0 - night) * strength;
		col = mix(col, deep, ring * 0.28);
	}
	let inkCol = select(mix(deep, glowInk, night), mix(glowInk, vec3<f32>(1.0), 0.35), mLit > 0.5);
	col = mix(col, inkCol, a * strength);
	// Depth, where a face is large enough to show it: a mark is shaded under its top edge and
	// takes the fluid's own light along its bottom one, and an open eye catches a glint.
	let fine = ss(0.25, 0.60, lod) * strength * (1.0 - off);
	if (mLit < 0.5 && fine > 0.001) {
		let topEdge = ss(-aa, aa, faceD(fp + vec2<f32>(0.0, 0.022))) * a;
		let botEdge = ss(-aa, aa, faceD(fp - vec2<f32>(0.0, 0.022))) * a;
		let shade = mix(deep * 0.70, mix(glowInk, oklch(0.80, 0.06 * ck, gH1), 0.6), night);
		let bounce = mix(oklch(0.50, 0.15 * ck, gH2), oklch(0.82, 0.11 * ck, gH2), night);
		col = mix(col, shade, topEdge * 0.40 * fine);
		col = mix(col, bounce, botEdge * mix(0.50, 0.45, night) * fine);
		let open = mOpen * (1.0 - mShut);
		for (var k = 0; k < 2; k = k + 1) {
			if (k == 0 && mSolo > 0.5) { continue; }
			let X0 = select(mL0, mR0, k == 1);
			let X1 = select(mL1, mR1, k == 1);
			let ww = X0.z + X1.x;
			let hh = X0.w + X1.x;
			let gc = X0.xy + mLook + vec2<f32>(-0.32 * ww, 0.40 * hh);
			let gd = length(fp - gc) - (0.16 * min(ww, hh) + 0.004) * open;
			col = mix(col, vec3<f32>(1.0), (1.0 - ss(-aa, aa, gd)) * a * fine * open * mix(0.70, 0.0, night));
		}
	}
	return col;
}

fn sdSeg(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
	let pa = p - a;
	let ba = b - a;
	let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
	return length(pa - ba * h);
}
// The sign a face wears on its corner for a state that speaks to you, in Zeron's own words for
// them: waiting on you a question, stuck a warning, done a check, thinking three
// dots that light in turn. 0 none.
fn signKind(st: f32) -> f32 {
	if (st > 2.5 && st < 3.5) { return 1.0; }
	if (st > 3.5 && st < 4.5) { return 2.0; }
	if (st > 4.5 && st < 5.5) { return 3.0; }
	if (st > 0.5 && st < 1.5) { return 4.0; }
	return 0.0;
}
// Its colour, Zeron's for each (status.input, done, failed: the question is the theme's own,
// params[0]).
fn signFill(kind: f32) -> vec3<f32> {
	if (kind < 1.5) { return gOrange; }
	if (kind < 2.5) { return mix(oklch(0.565, 0.150, 25.0), oklch(0.660, 0.160, 25.0), gNight); }
	return mix(oklch(0.590, 0.130, 163.0), oklch(0.700, 0.135, 163.0), gNight);
}
// Where it sits, in the box: on the tile's top-right corner as the body is posed, half on it and
// half off as a status dot sits on an avatar, so it rides every hop and lean; never past the box.
// `r` its radius, which shrinks as the face grows (it is read at a glance, never a headline).
fn signR(pill: f32) -> f32 { return mix(0.22, 0.16, ss(20.0, 60.0, pill)); }
// `off` moves it from the corner, `room` is what it needs to the box's edge.
fn signAt(off: vec2<f32>, room: vec2<f32>, bound: vec2<f32>) -> vec2<f32> {
	var c = vec2<f32>(0.42);
	c = vec2<f32>(c.x * (1.0 + pSq * 0.62), (c.y + 0.5) * (1.0 - pSq) - 0.5);
	c = rot(c + vec2<f32>(0.0, 0.5), -pTilt) - vec2<f32>(0.0, 0.5) + vec2<f32>(pX, pHop);
	return min(c + off, bound - room);
}
// Its glyph, in the bubble's own units (the bubble is the unit circle).
fn signGlyph(kind: f32, p: vec2<f32>) -> f32 {
	if (kind < 1.5) {
		let c = vec2<f32>(0.0, 0.20);
		let R = 0.27;
		let v = p - c;
		let a = atan2(v.y, v.x);
		let e1 = c + R * vec2<f32>(cos(-0.80), sin(-0.80));
		let e2 = c + R * vec2<f32>(cos(-2.85), sin(-2.85));
		var d = abs(length(v) - R);
		if (a < -0.80 && a > -2.85) { d = min(length(p - e1), length(p - e2)); }
		d = min(d, sdSeg(p, e1, vec2<f32>(0.0, -0.10)));
		d = min(d, sdSeg(p, vec2<f32>(0.0, -0.10), vec2<f32>(0.0, -0.20)));
		return min(d - 0.105, length(p - vec2<f32>(0.0, -0.48)) - 0.115);
	}
	if (kind < 2.5) {
		return min(sdSeg(p, vec2<f32>(0.0, 0.42), vec2<f32>(0.0, -0.10)) - 0.115, length(p - vec2<f32>(0.0, -0.45)) - 0.12);
	}
	return min(sdSeg(p, vec2<f32>(-0.38, 0.02), vec2<f32>(-0.10, -0.27)), sdSeg(p, vec2<f32>(-0.10, -0.27), vec2<f32>(0.40, 0.30))) - 0.115;
}
// Lays its sign over what is drawn (straight alpha), `w` how far it has come (0 to 1): it pops
// in, a little past its size and back. `ctr` and `r` from `signAt` and `signR`.
fn drawSign(src: vec4<f32>, kind: f32, w: f32, q: vec2<f32>, ctr: vec2<f32>, r: f32, pill: f32, scale: f32, t: f32) -> vec4<f32> {
	if (w < 0.001) { return src; }
	let e = clamp(w, 0.0, 1.0);
	let rr = r * max(e + 0.22 * sin(PI * e) * (1.0 - e), 0.001);
	let p = (q - ctr) / rr;
	let px = 1.0 / (scale * rr * pill);
	let body = length(p) - 1.0;
	var fill = signFill(kind);
	var ink = vec3<f32>(1.0);
	var g = 1.0;
	let ck = min(gK, 1.0);
	if (kind > 3.5 && kind < 4.5) {
		// (A thought: the window's own white, its dots in the face's colour, lit in turn.)
		fill = mix(vec3<f32>(1.0), oklch(0.34, 0.008, 260.0), gNight);
		ink = oklch(mix(0.58, 0.80, gNight), 0.16 * ck, gH1);
		for (var i = 0; i < 3; i = i + 1) {
			let x = -0.44 + 0.44 * f32(i);
			let on = 0.5 + 0.5 * cos(TAU * (t / 1.2 - f32(i) * 0.22));
			g = min(g, length(p - vec2<f32>(x, 0.0)) - mix(0.10, 0.15, on));
		}
	} else {
		g = signGlyph(kind, p);
	}
	// (Its glyph only where it is large enough to read: smaller, the dot of its colour says it.)
	let readable = ss(4.0, 7.0, rr * pill * scale);
	let a = 1.0 - ss(-px, px, body);
	let ga = (1.0 - ss(-px, px, g)) * readable;
	// (A hairline a shade darker, so a light dot keeps its edge on a light window.)
	let rim = (1.0 - ss(0.0, px * 1.5, abs(body + px * 1.2))) * ss(6.0, 10.0, rr * pill * scale);
	var col = mix(fill, fill * 0.72, rim * 0.55);
	col = mix(col, ink, ga);
	let sa = a * clamp(e * 3.0, 0.0, 1.0);
	// (A moat cut through the tile's corner under it, so the dot stands clear of the body as a
	// status dot does on an avatar: the window shows through.)
	let keep = clamp((body - max(1.6 * px, 0.13)) / px + 0.5, 0.0, 1.0);
	let ua = src.a * mix(1.0, keep, clamp(e * 3.0, 0.0, 1.0));
	let oa = sa + ua * (1.0 - sa);
	return vec4<f32>((col * sa + src.rgb * ua * (1.0 - sa)) / max(oa, 0.001), oa);
}

// A sign in pixel art: its glyph alone, with no bubble or ring
// round it (a sprite has no room for one), drawn a pixel at a time in its colour just off the
// sprite's corner. A sprite of twenty pixels or more gets the bold set, strokes two pixels wide,
// so the sign weighs what a smooth one does; a smaller one the light set, a pixel wide. Each row
// is read from its left (its highest bit), from the top.
fn signSize(kind: f32, big: bool) -> vec2<i32> {
	if (kind < 1.5) { return select(vec2<i32>(3, 5), vec2<i32>(6, 7), big); }
	if (kind < 2.5) { return select(vec2<i32>(1, 5), vec2<i32>(2, 7), big); }
	if (kind < 3.5) { return select(vec2<i32>(5, 3), vec2<i32>(7, 5), big); }
	return select(vec2<i32>(5, 1), vec2<i32>(8, 2), big);
}
fn signRow(kind: f32, big: bool, row: i32) -> u32 {
	var g = array<u32, 7>(7u, 1u, 3u, 0u, 2u, 0u, 0u);
	if (big) {
		g = array<u32, 7>(30u, 51u, 3u, 6u, 12u, 0u, 12u);
		if (kind > 1.5 && kind < 2.5) { g = array<u32, 7>(3u, 3u, 3u, 3u, 0u, 3u, 3u); }
		else if (kind > 2.5 && kind < 3.5) { g = array<u32, 7>(3u, 6u, 108u, 56u, 16u, 0u, 0u); }
		else if (kind > 3.5) { g = array<u32, 7>(219u, 219u, 0u, 0u, 0u, 0u, 0u); }
	} else {
		if (kind > 1.5 && kind < 2.5) { g = array<u32, 7>(1u, 1u, 1u, 0u, 1u, 0u, 0u); }
		else if (kind > 2.5 && kind < 3.5) { g = array<u32, 7>(1u, 18u, 12u, 0u, 0u, 0u, 0u); }
		else if (kind > 3.5) { g = array<u32, 7>(21u, 0u, 0u, 0u, 0u, 0u, 0u); }
	}
	return g[u32(clamp(row, 0, 6))];
}
// `o` is this pixel's place from the glyph's bottom-left pixel, in the sprite's pixels, y down.
fn drawPixelSign(src: vec4<f32>, kind: f32, w: f32, o0: vec2<i32>, t: f32, big: bool) -> vec4<f32> {
	if (w < 0.2) { return src; }
	// (It rises into place two pixels, a pixel at a time, and sinks the same way out.)
	let o = o0 - vec2<i32>(0, i32(round(2.0 * (1.0 - clamp(w, 0.0, 1.0)))));
	let n = signSize(kind, big);
	let row = n.y - 1 + o.y;
	if (o.x < 0 || o.x >= n.x || row < 0 || row >= n.y) { return src; }
	if (((signRow(kind, big, row) >> u32(n.x - 1 - o.x)) & 1u) == 0u) { return src; }
	var c = signFill(kind);
	if (kind > 3.5 && kind < 4.5) {
		// (A thought's dots, in the face's colour, light in turn.)
		let ck = min(gK, 1.0);
		let lit = 0.5 + 0.5 * cos(TAU * (t / 1.2 - floor(f32(o.x * 3) / f32(n.x)) * 0.22));
		c = select(mix(oklch(0.80, 0.07 * ck, gH1), oklch(0.42, 0.06 * ck, gH1), gNight),
			mix(oklch(0.56, 0.16 * ck, gH1), oklch(0.84, 0.11 * ck, gH1), gNight), lit > 0.5);
	}
	return vec4<f32>(c, 1.0);
}

// The sprite's edge at a point of the box: the tile as posed (`pose`), so a pixel
// can ask whether its neighbours are inside it.
fn spriteD(p: vec2<f32>, res: vec2<f32>, pill: f32) -> f32 {
	var v = p - res * 0.5;
	v.y = -v.y;
	var b = v / pill + vec2<f32>(0.0, 0.08) - vec2<f32>(pX, pHop);
	b = rot(b + vec2<f32>(0.0, 0.5), pTilt) - vec2<f32>(0.0, 0.5);
	b = vec2<f32>(b.x / (1.0 + pSq * 0.62), (b.y + 0.5) / (1.0 - pSq) - 0.5);
	return sdTile(b * pill, pill * 0.5);
}

// Whether a state moves on its own clock (orch_face.luau's MOVES): thinking, working and its kinds.
fn movesAt(raw: f32) -> f32 { return select(0.0, 1.0, (raw > 0.5 && raw < 2.5) || raw > 6.5); }
// How far a change's face has come (0 to 1) at `p`, its progress, even in time. Most leave at
// once and land soft, readable within a tenth of a second; one that hops changes face in the
// air, after it gathers itself; going to sleep eases out and in.
fn changeK(p: f32, to: f32) -> f32 {
	if (to > 5.5 && to < 6.5) { return easeInOut(p); }
	if ((to > 2.5 && to < 3.5) || (to > 4.5 && to < 5.5)) { return cubeOut(ss(0.06, 0.62, p)); }
	return cubeOut(p);
}
// The body's part in a change (`changeK` is the face's). Waiting on you or done, one hop as high
// as its face's amplitude: it gathers itself, leaves the floor stretched, lands squashed and
// settles (a sprite dips a pixel to gather and to land). Every other change, a small gulp as it
// takes the new state in; stuck, a shiver that dies away; woken, a stretch.
fn entrance(p: f32, was: f32, to: f32) {
	let amp = mAmp;
	if ((to > 2.5 && to < 3.5) || (to > 4.5 && to < 5.5)) {
		let crouch = select(0.0, bump(p / 0.16), p < 0.16);
		let u = clamp((p - 0.14) / 0.46, 0.0, 1.0);
		let up = p > 0.14 && p < 0.60;
		let air = select(0.0, 4.0 * u * (1.0 - u), up);
		let stretch = select(0.0, abs(1.0 - 2.0 * u) * ss(0.0, 0.12, u) * (1.0 - ss(0.86, 1.0, u)), up);
		let land = select(0.0, bump((p - 0.58) / 0.18), p > 0.58 && p < 0.76);
		let settle = select(0.0, bump((p - 0.74) / 0.26), p > 0.74);
		pHop = pHop + 0.075 * amp * air;
		pSq = pSq + amp * (0.055 * crouch - 0.050 * stretch + 0.065 * land - 0.015 * settle);
		if (gMode > 0.5) { pHop = pHop - 0.045 * amp * max(crouch, land); }
		return;
	}
	pSq = pSq + 0.040 * sin(PI * p) * (1.0 - p);
	if (to > 3.5 && to < 4.5) {
		pX = pX + 0.028 * sin(TAU * 3.0 * p) * (1.0 - p) * (1.0 - p) * ss(0.0, 0.06, p);
	}
	if (was > 5.5 && was < 6.5) {
		pSq = pSq - 0.050 * bump(p / 0.70);
	}
}
// How far the sign of the state it comes to has come: with the hop, as the body leaves the
// floor; else just after the face starts to change.
fn signIn(p: f32, to: f32) -> f32 {
	if ((to > 2.5 && to < 3.5) || (to > 4.5 && to < 5.5)) { return ss(0.14, 0.46, p); }
	return ss(0.08, 0.50, p);
}

// params[0] ember (u_orange), params[1] the material and a change's two clocks (see M.pack),
// params[2] the ink of the theme (zimmer.ink: its lightness says night), params[3] the packed
// numbers (see material.luau).
fn fill(input: FillInput) -> vec4<f32> {
	gOrange = input.params[0].rgb;
	gOnOrange = vec3<f32>(1.0);
	gGlass = select(0.0, 1.0, input.params[1].a < 0.99);
	let mr = input.params[1].r;
	gMode = select(1.0, 0.0, mr > 0.7);
	let inkTheme = input.params[2].rgb;
	let n = input.params[3];
	let seedHue = n.x;
	let hueCode = floor(seedHue / 1048576.0);
	let uSeed = seedHue - hueCode * 1048576.0;
	let uHueIndex = hueCode - 1.0;
	let codes = floor(n.y);
	let uPhase = n.y - codes;
	let uState = gmod(codes, 16.0);
	let uFrom = gmod(floor(codes / 16.0), 16.0);
	let uCallState = gmod(floor(codes / 256.0), 16.0);
	let uHome = gmod(floor(codes / 4096.0), 2.0);
	let uField = gmod(floor(codes / 8192.0), 2.0);
	let uCall = gmod(floor(codes / 16384.0), 2.0);
	let uLive = gmod(floor(codes / 32768.0), 2.0);
	gQuiet = gmod(floor(codes / 262144.0), 2.0);
	gMoment = input.time;
	let nightCode = gmod(floor(codes / 65536.0), 4.0);
	var uPools = -1.0;
	var uGrain = -1.0;
	var uGround = -1.0;
	var uHue2 = -1.0;
	var uAgentLevel = 0.6;
	var uUserLevel = 0.6;
	if (uCall > 0.5) {
		uAgentLevel = floor(n.z / 256.0) / 255.0;
		uUserLevel = gmod(n.z, 256.0) / 255.0;
	} else {
		uPools = gmod(n.z, 8.0) - 1.0;
		let gq = gmod(floor(n.z / 8.0), 64.0);
		let dq = gmod(floor(n.z / 512.0), 64.0);
		let h2 = floor(n.z / 32768.0);
		uGrain = select(gq / 50.0, -1.0, gq > 50.5);
		uGround = select(dq / 50.0, -1.0, dq > 50.5);
		uHue2 = select(h2, -1.0, h2 > 360.5);
	}
	let uProgress = n.w;
	let inkL = dot(inkTheme, vec3<f32>(0.2126, 0.7152, 0.0722));
	var uNight = ss(0.35, 0.65, inkL);
	if (nightCode > 0.5) { uNight = nightCode - 1.0; }

	let uLook = select(uCallState, 0.0, uCall > 0.5);
	gTile = select(0.0, 1.0, uLook > 0.5);
	gFinish = step(0.5, uLook);
	let scale = max(input.scale, 0.5);
	gFrag = floor(input.p * scale);
	let res = input.size;
	var W = max(res.x, res.y);
	var H = min(res.x, res.y);
	// (Pixel art draws the face once a pixel of its own, at the pixel's middle: 24 to
	// the tile's width, each a whole number of the screen's pixels, the grid set on the tile's
	// middle at rest, so the sprite is as symmetric as its face.)
	let tileW = min(res.x, res.y * 0.90 / 1.30);
	// (Never under two of the screen's pixels: smaller, a sprite is only a sharp face.)
	let cell = max(round(tileW * scale / 24.0), 2.0) / scale;
	let gridC = round((res * 0.5 + vec2<f32>(0.0, 0.08 * tileW)) * scale) / scale;
	var pin = input.p;
	if (gMode > 0.5) { pin = gridC + (floor((input.p - gridC) / cell) + 0.5) * cell; }
	// (Pixel art measures from the grid's own middle, so the sprite is exactly symmetric.)
	var px = pin - select(res * 0.5, gridC - vec2<f32>(0.0, 0.08 * tileW), gMode > 0.5);
	gCellU = select(0.0, (cell / tileW) / (1.0 + 0.36 * (1.0 - clamp((tileW - 10.0) / 40.0, 0.0, 1.0))), gMode > 0.5);
	px.y = -px.y;

	// A living pill: the state's pose and marks, then the body moved as one, squashing on its floor.
	let faceAt = uLook - 2.0;
	let rawSt = floor(uState + 0.5);
	let rawFrom = floor(uFrom + 0.5);
	// (States 7 on are working, by what it does: reading 7 to delegating 12.)
	let actSt = select(0.0, rawSt - 6.0, rawSt > 6.5);
	let actFrom = select(0.0, rawFrom - 6.0, rawFrom > 6.5);
	let lSt = select(rawSt, 2.0, rawSt > 6.5);
	let lFrom = select(rawFrom, 2.0, rawFrom > 6.5);
	let lProg = clamp(uProgress, 0.0, 1.0);
	let lChanging = (abs(lFrom - lSt) > 0.5 || abs(actFrom - actSt) > 0.5) && lProg < 0.999;
	gAct = actSt;
	var lK = 1.0;
	// (The face's clocks: the state it is in, and while it changes the state it leaves.)
	var lT = 1.3;
	var lTf = 1.3;
	var lPill = 0.0;
	var lQ = vec2<f32>(0.0);
	if (uLook > 0.5) {
		lPill = min(res.x, res.y * 0.90 / 1.30);
		lQ = px / lPill;
		lQ.y = lQ.y + 0.08;
		pSq = 0.0; pHop = 0.0; pTilt = 0.0; pX = 0.0;
		if (uLook > 1.5) {
			let s = rhash(floor(uSeed) + 0.5);
			// (A state moves on its own clock only while the face is live, and only a state that
			// moves: thinking, working and its kinds.)
			let live1 = step(0.5, uLive);
			let mTo = live1 * movesAt(rawSt);
			let mFrom = live1 * movesAt(rawFrom);
			lT = select(1.3, input.time, mTo > 0.5);
			if (lChanging) {
				// A change carries on from where the face was: the state it leaves goes on from its
				// place in its loop (params[1].g) by the change's own clock (input.time from
				// params[1].b), and the state it comes to is already at its own place. Nothing blinks
				// or answers the pointer meanwhile.
				lTf = select(1.3, input.params[1].g + max(input.time - input.params[1].b, 0.0), mFrom > 0.5);
				gMoment = -1.0;
				gAct = actFrom;
				restFace(faceAt); express(lFrom, faceAt); pose(lFrom, lTf, mFrom, faceAt, s);
				let aL0 = mL0; let aL1 = mL1; let aR0 = mR0; let aR1 = mR1;
				let aSq = pSq; let aHop = pHop; let aTilt = pTilt; let aX = pX; let aG = pGaze;
				let aOpen = mOpen; let aLidL = mLidL; let aLidR = mLidR;
				let aBrow = mBrow; let aBlush = mBlush; let aGlint = mGlint; let aM0 = mM0; let aM1 = mM1;
				gAct = actSt;
				restFace(faceAt); express(lSt, faceAt); pose(lSt, lT, mTo, faceAt, s);
				lK = changeK(lProg, lSt);
				mL0 = mix(aL0, mL0, lK); mL1 = mix(aL1, mL1, lK); mR0 = mix(aR0, mR0, lK); mR1 = mix(aR1, mR1, lK);
				mM0 = mix(aM0, mM0, lK); mM1 = mix(aM1, mM1, lK);
				pSq = mix(aSq, pSq, lK);
				pHop = mix(aHop, pHop, lK); pTilt = mix(aTilt, pTilt, lK); pX = mix(aX, pX, lK);
				pGaze = mix(aG, pGaze, lK);
				mOpen = mix(aOpen, mOpen, lK);
				mLidL = mix(aLidL, mLidL, lK); mLidR = mix(aLidR, mLidR, lK);
				mBrow = mix(aBrow, mBrow, lK); mBlush = mix(aBlush, mBlush, lK); mGlint = mix(aGlint, mGlint, lK);
				entrance(lProg, lFrom, lSt);
			} else {
				restFace(faceAt); express(lSt, faceAt); pose(lSt, lT, mTo, faceAt, s);
			}
			tileFace();
			if (gMode > 0.5) {
				// (A sprite moves a whole pixel at a time, and never squashes or leans.)
				let cq = cell / lPill;
				pTilt = 0.0;
				pSq = 0.0;
				pHop = round(pHop / cq) * cq;
				pX = round(pX / cq) * cq;
			}
		}
		var body = lQ - vec2<f32>(pX, pHop);
		body = rot(body + vec2<f32>(0.0, 0.5), pTilt) - vec2<f32>(0.0, 0.5);
		body = vec2<f32>(body.x / (1.0 + pSq * 0.62), (body.y + 0.5) / (1.0 - pSq) - 0.5);
		px = body * lPill;
		H = lPill;
		W = lPill;
	} else if (res.y > res.x) {
		px = px.yx;
	}
	let R = H * 0.5;
	let a = (W - H) * 0.5;
	var d = select(sdStadium(px, a, R), sdTile(px, R), uLook > 0.5);
	if (uField > 0.5) { d = -1.0e4; }
	gH = H;
	gPx = 1.0 / (H * scale);
	gAsp = W / H;
	gQ = px / H;
	gDq = d / H;
	gLod = clamp((H - 10.0) / 60.0, 0.0, 1.0);
	gE = mix(mix(0.15, 0.05, gLod), 0.24, gFinish);
	gLoop = gAsp + 1.4;

	let cq = vec2<f32>(clamp(gQ.x, -a / H, a / H), 0.0);
	let vq = gQ - cq;
	let lv = length(vq);
	gG = select(vec2<f32>(0.0, 1.0), vq / max(lv, 1e-4), lv > 1e-4);
	if (uLook > 0.5) {
		// A tile: straight along its sides, round only at its corners.
		let tq = abs(gQ) - vec2<f32>(0.5 - TILE_R);
		var tn = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), tq.x > tq.y);
		if (tq.x > 0.0 && tq.y > 0.0) { tn = normalize(tq); }
		gG = tn * select(vec2<f32>(-1.0), vec2<f32>(1.0), gQ >= vec2<f32>(0.0));
	}
	gDi = max(-gDq, 0.0);
	let sl = 1.0 - clamp(gDi / mix(0.44, 0.32, gLod), 0.0, 1.0);
	gTilt = sl * sl;

	// While watched the loops run on the engine's clock; they hold after 60 s (presence.loop_limit).
	let live = step(0.5, uLive) * (1.0 - gQuiet);
	// A living pill keeps moving: its face and its fluid share one clock.
	let t = select(min(input.time * live, 60.0), input.time * live, uLook > 0.5);

	gSeed = floor(uSeed) + 0.5;
	gHome = step(0.5, uHome);
	var hk = seededHue(floor(hash11(gSeed + 1.3) * 8.0));
	if (uHueIndex >= 0.0) { hk = floor(uHueIndex + 0.5); }
	gH1 = hueAt(hk);
	let sgn = select(-1.0, 1.0, hash11(gSeed + 2.7) > 0.5);
	gH2 = gmod(gH1 + sgn * 28.0, 360.0);
	if (inOrange(gH2) > 0.5) { gH2 = gmod(gH1 - sgn * 28.0, 360.0); }
	if (uHue2 >= 0.0) { gH2 = uHue2; }
	if (hk > 12.5 && hk < 13.5) { gH2 = 62.0; }
	if (gHome > 0.5) { gH1 = 42.0; gH2 = 62.0; gSeed = 203.5; }
	gEmber = max(gHome, step(12.5, hk) * step(hk, 13.5));
	gPools = select(3.0 + floor(hash11(gSeed + 4.4) * 3.0), uPools, uPools >= 0.0);
	gPools = min(gPools, 2.0 + floor(gLod * 3.0 + 0.5));
	gGrainG = select(0.55 + 0.45 * hash11(gSeed + 6.6), uGrain, uGrain >= 0.0);
	gGroundG = select(0.15 + 0.35 * hash11(gSeed + 9.1), uGround, uGround >= 0.0);
	gNight = clamp(uNight, 0.0, 1.0);
	gK = select(hueChroma(hk), mix(0.92, 1.0, gNight), gEmber > 0.5);
	gLead = select(-1.0, 1.0, hash11(gSeed + 0.7) > 0.5);
	gSpan = max(gAsp * 0.5 - 0.24, 0.12);

	let st = select(floor(uState + 0.5), 2.0, uState > 6.5);
	let fromSt = select(floor(uFrom + 0.5), 2.0, uFrom > 6.5);
	let p = clamp(uProgress, 0.0, 1.0);
	let qv = gQ + gG * gTilt * 0.10 * mix(0.35, 1.0, gLod);
	var col: vec3<f32>;
	var tileM = 0.0;

	if (uCall > 0.5) {
		let cs = floor(uCallState + 0.5);
		var A = uAgentLevel;
		var U = uUserLevel;
		if (live > 0.5) {
			A = clamp(0.25 + 0.55 * fbm(vec2<f32>(t * 2.6, 3.0)) + 0.3 * sin(t * 9.0) * fbm(vec2<f32>(t, 1.0)), 0.0, 1.0);
			U = clamp(0.2 + 0.7 * fbm(vec2<f32>(t * 3.1, 7.0)), 0.0, 1.0);
		}
		var cst = 0.0;
		if (cs < 0.5 || (cs > 2.5 && cs < 3.5)) { cst = 1.0; } else if (cs > 6.5) { cst = 6.0; }
		var cp = 1.0;
		if (cs < 0.5) { cp = 0.0; } else if (cs > 6.5) { cp = easeInOut(p); }
		flowFrom(0.0, cst, cp, live, t, uPhase);
		if (cs < 0.5) {
			let ph = select(uPhase, fract(t / 4.0), live > 0.5);
			fConv = mix(-0.30, 0.55, easeOut(ph));
			fLight = 0.45 * easeOut(ph);
			fLightR = vec2<f32>(0.34, 0.24);
			fDrift = ph * 0.05;
		}
		var agentLevel = 0.0;
		if (cs > 3.5 && cs < 4.5) { agentLevel = A; }
		else if (cs > 4.5 && cs < 5.5) { agentLevel = A * (1.0 - easeOut(p)); }
		else if (cs > 5.5 && cs < 6.5) { agentLevel = A * 0.7; }
		var userLevel = 0.0;
		if (cs > 1.5 && cs < 2.5) { userLevel = U; }
		else if (cs > 4.5 && cs < 5.5) { userLevel = U * 0.9; }
		else if (cs > 0.5 && cs < 1.5) { userLevel = 0.12; }
		let wph = select(uPhase, t * 0.9, live > 0.5);
		let e2 = gQ / vec2<f32>(gAsp * 0.5, 0.5);
		let rr = length(e2);
		let pulse = 0.5 + 0.5 * cos(TAU * (rr * 1.1 - wph));
		let env = ss(1.05, 0.10, rr);
		var q = qv - (gQ / max(rr, 0.05)) * pulse * env * 0.10 * agentLevel;
		fLight = max(fLight, agentLevel * (0.40 + 0.50 * pulse));
		fLightAt = vec2<f32>(0.0);
		fLightR = vec2<f32>(0.30 + 0.25 * agentLevel, 0.22 + 0.10 * agentLevel);
		let rd = e2 / max(rr, 1e-3);
		let alongF = fbm(gQ * 1.5 + vec2<f32>(t * 0.25, gSeed * 0.01));
		let where_ = ss(mix(0.58, 0.36, userLevel), mix(0.76, 0.56, userLevel), alongF);
		let reach = 0.08 + 0.30 * userLevel;
		let inflow = exp(max(-gDq, 0.0) * -1.0 / reach) * where_;
		q = q - rd * inflow * 0.05 * userLevel;
		fDeep = fDeep + inflow * (0.15 + 0.60 * userLevel);
		col = face(q);
	} else if (uLook > 0.5) {
		flowFrom(fromSt, st, p, live, t, uPhase);
		if (d * scale < 1.0) {
			var m = tileMotif(gQ, lSt, actSt, t);
			if (lChanging) { m = mix(tileMotif(gQ, lFrom, actFrom, t), m, lK); }
			tileM = m;
			col = tileBody(gQ, m);
		}
	} else {
		flowFrom(fromSt, st, p, live, t, uPhase);
		col = face(qv);
	}

	let shapeA = clamp(0.5 - d * scale, 0.0, 1.0);
	if (uLook > 0.5) {
		// The tile's surface for where it sits: its top edge catches light, more on glass (a bevel
		// the window shows through) and on dark; on light solid only a hint.
		let edgeW = max(1.4 * gPx, 0.026);
		let topEdge = (1.0 - ss(0.0, edgeW, gDi)) * ss(0.15, 0.95, gG.y) * ss(0.25, 0.75, gLod + 0.4);
		col = screen(col, vec3<f32>(1.0) * topEdge * mix(mix(0.12, 0.30, gGlass), mix(0.20, 0.38, gGlass), gNight));
		// Solid, it is a matte object: its bottom edge turns from the light.
		let lowEdge = (1.0 - ss(0.0, edgeW * 1.6, gDi)) * ss(0.15, 0.95, -gG.y) * ss(0.25, 0.75, gLod + 0.4);
		col = col * (1.0 - lowEdge * 0.16 * (1.0 - gGlass));
		// Glass turns light at its rim all round, as glass seen edge on does.
		let rim = (1.0 - ss(0.0, max(2.2 * gPx, 0.060), gDi)) * ss(0.25, 0.75, gLod + 0.4);
		col = screen(col, oklch(0.95, 0.04, gH1) * rim * 0.30 * gGlass);
		// (Pixel art paints its own body: its face goes on its flat colour, in its daylight ink.)
		let flatB = clamp(tileBody(vec2<f32>(0.0), 0.0), vec3<f32>(0.0), vec3<f32>(1.0));
		if (gMode > 0.5) { col = flatB; }
		if (uLook > 1.5 && shapeA > 0.002) {
			// (A tile waiting keeps its own colour and its own ink: its sign says it waits.)
			let ember = 0.0;
			let night0 = gNight;
			if (gMode > 0.5) { gNight = 0.0; }
			// (A sprite's marks have hard edges: each of its pixels is in a mark or not.)
			col = drawMarks(col, gQ, faceAt, select(0.72 / lPill, 1.0e-4, gMode > 0.5), clamp((lPill - 10.0) / 40.0, 0.0, 1.0), ember, fGrey);
			gNight = night0;
		}
		// Its shadow: the body's own shape, a little below it. It tightens on the floor and
		// spreads as the body leaves it, and it only ever darkens what is under it.
		let lift = clamp(pHop / 0.125, 0.0, 1.0);
		var sq = lQ - vec2<f32>(pX * 0.5, -0.050);
		// (Squashed with the body, from the floor, so it never shows over a squashed body's top.)
		sq = vec2<f32>(sq.x / (1.0 + pSq * 0.62), (sq.y + 0.5) / (1.0 - pSq) - 0.5);
		let sd = sdTile(sq, mix(0.49, 0.46, lift));
		let soft = mix(0.050, 0.085, lift);
		var floorA = (1.0 - ss(-soft, soft, sd)) * mix(0.30, 0.15, lift) * mix(1.0, 1.25, gNight);
		// (On glass a shadow muddies what shows through: lighter, nearly none on dark glass.)
		floorA = floorA * mix(1.0, mix(0.55, 0.30, gNight), gGlass);
		let bx = res * 0.5 - abs(input.p - res * 0.5);
		floorA = floorA * ss(0.0, lPill * 0.05, min(bx.x, bx.y));
		var floorC = mix(oklch(0.34, 0.075, gH1), oklch(0.08, 0.015, gH1), gNight);
		if (st > 5.5 && st < 6.5) { floorC = mix(vec3<f32>(0.30), vec3<f32>(0.04), gNight); floorA = floorA * 0.6; }
		// On glass its rim is glass too: what is behind shows through its last few points.
		let bodyA = shapeA * mix(1.0, mix(0.72, 1.0, ss(0.0, 0.14, gDi)), gGlass);
		var outA = bodyA + floorA * (1.0 - bodyA);
		var rgb = (clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)) * bodyA + floorC * floorA * (1.0 - bodyA)) / max(outA, 0.001);
		if (gMode > 0.5) {
			// Pixel art: a sprite in its own few colours. Its body is one flat colour lit as a sprite
			// is: a row of its light under its top edge, its shade over its bottom and down its right,
			// no glint. Its face is in its ink, a deep tone where an eye lightens and on
			// a mark's soft edge; white where it shines, its blush on its cheeks. What it is doing
			// shows in its light, in two bands, never dithered. One pixel of ink rings it, a pixel
			// with a neighbour outside, so its corners step one pixel at a time; it stands on
			// nothing: no soft shadow.
			let lw = vec3<f32>(0.2126, 0.7152, 0.0722);
			let ck = min(gK, 1.0) * (1.0 - fGrey);
			let B = flatB;
			let ink = oklch(0.23, 0.080 * ck, gH1);
			let lit = mix(B, vec3<f32>(1.0, 0.97, 0.88), 0.36);
			let shade = B * vec3<f32>(0.78, 0.74, 0.86);
			let deep = mix(ink, shade, 0.45);
			let white = vec3<f32>(1.0, 0.99, 0.96);
			let blush = mix(B, oklch(0.68, 0.17 * (1.0 - fGrey), 12.0), 0.75);
			let c0 = clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
			let lB = dot(B, lw);
			let lC = dot(c0, lw);
			let lI = dot(ink, lw);
			// (How many of its pixels in from its edge.)
			let dc = gDi * lPill / cell;
			var c = B;
			if (dc < 2.0 && gG.y > 0.6) { c = lit; }
			// (Its top right corner stays in its light: shade there would be a stray pixel.)
			if ((dc < 3.0 && gG.y < -0.6) || (dc < 2.0 && gG.x > 0.6 && gG.y < 0.6)) { c = shade; }
			let mv = clamp(tileM * 1.2, 0.0, 1.0) * (1.0 - fGrey);
			if (mv > 0.72) { c = mix(lit, white, 0.55); } else if (mv > 0.40) { c = lit; }
			let dark = (lB - lC) / max(lB - lI, 0.04);
			let light = (lC - lB) / max(1.0 - lB, 0.04);
			if (dark > 0.86) { c = ink; }
			else if (dark > 0.45) { c = deep; }
			else if (dark > 0.22) { c = shade; }
			else if (light > 0.50) { c = white; }
			else if (light > 0.22) { c = lit; }
			// (Only kawaii has cheeks: elsewhere a soft change of its body is no mark.)
			else if (mEye > 0.5 && length(c0 - B) > 0.07) { c = blush; }
			let ring = spriteD(pin + vec2<f32>(cell, 0.0), res, lPill) >= 0.0 || spriteD(pin - vec2<f32>(cell, 0.0), res, lPill) >= 0.0
				|| spriteD(pin + vec2<f32>(0.0, cell), res, lPill) >= 0.0 || spriteD(pin - vec2<f32>(0.0, cell), res, lPill) >= 0.0;
			// (Its outline is its ink by day; on a dark window a deep tone of its own colour, or
			// it would vanish into the window and the sprite would lose its edge.)
			if (ring) { c = mix(ink, oklch(0.40, 0.10 * ck, gH1), gNight); }
			rgb = c;
			outA = select(0.0, 1.0, shapeA > 0.5);
		}
		if (uLook > 1.5) {
			let bound = vec2<f32>(res.x * 0.5 / lPill, res.y * 0.5 / lPill + 0.08);
			let kNow = signKind(lSt);
			let kFrom = select(0.0, signKind(lFrom), lChanging);
			var sg = vec4<f32>(rgb, outA);
			let sr = signR(lPill);
			let sc = signAt(vec2<f32>(0.0), vec2<f32>(sr + 0.012), bound);
			// (In pixel art, this pixel's place from the glyph's bottom-left pixel, in the sprite's
			// own pixels: the glyph stands on its grid a pixel off the corner, its own size kept
			// inside the box.)
			let pc = cell / lPill;
			let big = tileW / cell >= 20.0;
			let nG = vec2<f32>(signSize(max(kNow, kFrom), big));
			let gc = signAt(vec2<f32>(pc), (nG - 0.5) * pc, bound);
			let sp = res * 0.5 + vec2<f32>(gc.x, 0.08 - gc.y) * lPill;
			let spG = gridC + (floor((sp - gridC) / cell) + 0.5) * cell;
			let so = vec2<i32>(round((pin - spG) / cell));
			// (The sign it leaves goes first; the new one comes with the body's gesture: `signIn`.)
			let wFrom = 1.0 - ss(0.0, 0.40, lProg);
			let wNow = select(1.0, signIn(lProg, lSt), lChanging);
			// (Thinking speaks only where its dots can be seen, and they light in turn by its own
			// clock.)
			if (kFrom > 0.5 && abs(kFrom - kNow) > 0.5 && (abs(kFrom - 4.0) > 0.5 || lPill > 26.0)) {
				if (gMode > 0.5) { sg = drawPixelSign(sg, kFrom, wFrom, so, lTf, big); } else { sg = drawSign(sg, kFrom, wFrom, lQ, sc, sr, lPill, scale, lTf); }
			}
			if (kNow > 0.5 && (abs(kNow - 4.0) > 0.5 || lPill > 26.0)) {
				if (gMode > 0.5) { sg = drawPixelSign(sg, kNow, wNow, so, lT, big); } else { sg = drawSign(sg, kNow, wNow, lQ, sc, sr, lPill, scale, lT); }
			}
			rgb = sg.rgb;
			outA = sg.a;
		}
		return vec4<f32>(rgb, outA);
	}
	return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), shapeA);
}
]],
	{ fps = 30 }
)

-- The progress lane, for `anime.animate(el, { shaderParam15 = … })`.
M.progress_lane = "shaderParam15"

local function num(u: Uniforms, key: string, default: number): number
	local v = u[key]
	return if type(v) == "number" then v else default
end

local function token(u: Uniforms, key: string, default: string): string
	local v = u[key]
	return if type(v) == "string" then v else default
end

local function gene(v: number): number
	return if v < 0 then 63 else math.clamp(math.floor(v * 50 + 0.5), 0, 50)
end

local function level(v: number): number
	return math.clamp(math.floor(v * 255 + 0.5), 0, 255)
end

-- Pen's uniforms, as the drafted pages and the Presence component name them.
function M.pack(u: Uniforms): Params
	local night = u.u_night
	local night_code = if type(night) == "number" then (if night >= 0.5 then 2 else 1) else 0
	local call = num(u, "u_call", 0) >= 0.5
	local codes = math.floor(num(u, "u_state", 0) + 0.5)
		+ 16 * math.floor(num(u, "u_from", 0) + 0.5)
		+ 256 * math.clamp(math.floor((if call then num(u, "u_call_state", 1) else num(u, "u_look", 0)) + 0.5), 0, 15)
		+ 4096 * (if num(u, "u_home", 0) >= 0.5 then 1 else 0)
		+ 8192 * (if num(u, "u_field", 0) >= 0.5 then 1 else 0)
		+ 16384 * (if call then 1 else 0)
		+ 32768 * (if num(u, "u_live", 0) >= 0.5 then 1 else 0)
		+ 65536 * night_code
		+ 262144 * (if num(u, "u_quiet", 0) >= 0.5 then 1 else 0)
	-- The codes take 19 of a float's 24 bits: the phase keeps the last 5, a 16th.
	local phase = math.clamp(math.floor(num(u, "u_phase", 0.4) * 16 + 0.5) / 16, 0, 15 / 16)
	local z = if call
		then 256 * level(num(u, "u_agent_level", 0.6)) + level(num(u, "u_user_level", 0.6))
		else (math.clamp(math.floor(num(u, "u_pools", -1) + 0.5), -1, 5) + 1) + 8 * gene(
			num(u, "u_grain_gene", -1)
		) + 512 * gene(num(u, "u_ground_gene", -1)) + 32768 * (if num(u, "u_hue2", -1) < 0
			then 511
			else math.clamp(math.floor(num(u, "u_hue2", 0) + 0.5), 0, 360))
	local hue = math.clamp(math.floor(num(u, "u_hue_index", -1) + 0.5), -1, 14)
	local seed = math.clamp(math.floor(num(u, "u_seed", 4242)), 0, 1048575)
	return {
		-- (A tile's first colour is Zeron's for a question waiting on you: its sign wears it.)
		if num(u, "u_look", 0) > 0.5 then "$zeron.status.input" else token(u, "u_orange", "#ee5e14"),
		-- (Its second lane, numbers: the material (r 0.25 pixel, else 1; a 0.5 glass, else 1), and a
		-- change's two clocks, where the state it leaves was in its loop (g, s) and where the change's
		-- own clock starts (b, s).)
		{
			if num(u, "u_pixel", 0) >= 0.5 then 0.25 else 1,
			num(u, "u_from_t", 0),
			num(u, "u_base", 0),
			if num(u, "u_glass", 1) >= 0.5 then 0.5 else 1,
		},
		"$text.primary",
		{ seed + 1048576 * (hue + 1), codes + phase, z, math.clamp(num(u, "u_progress", 1), 0, 1) },
	}
end

local HUES = {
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
	"ember",
	"amber",
}

-- The flat colour shown where no shader draws (headless): the Agent's hue.
function M.fallback(u: Uniforms): string
	if num(u, "u_home", 0) >= 0.5 then
		return "#e88761"
	end
	local hue = HUES[math.floor(num(u, "u_hue_index", 9) + 0.5) + 1] or "iris"
	return "$text.secondary"
end

M.material = {
	shader = function(_u: Uniforms): Shader?
		return M.shader
	end,
	params = M.pack,
	clock = true,
	fallback = M.fallback,
}

return M
