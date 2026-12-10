local palette = require("@self/palette")
local motion = require("@self/motion")

export type Props = {
	seed: string,
	size: number?,
	label: Label?,
	cut: { x: number, r: number }?,
	src: (string | () -> string?)?,
}

local WHEEL = {
	"red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal",
	"cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose",
}
local STEPS = { "300", "500", "600" }

local WAVES = ui.shader([[
fn fill(input:FillInput)->vec4<f32> {
 let uv=input.p/max(input.size,vec2(1.))-.5;
 let s=input.params[3];
 let a=s.x*6.2831853;
 let r=vec2(cos(a)*uv.x-sin(a)*uv.y,sin(a)*uv.x+cos(a)*uv.y);
 let k=2.2+s.y*2.4;
 let t1=.5+.5*sin(r.x*k+s.z*6.2831853+1.6*sin(r.y*k*1.3+s.w*6.2831853));
 let t2=.5+.5*sin(r.y*k*.9-s.w*6.2831853+1.3*sin(r.x*k*1.1+s.z*6.2831853));
 let c=mix(mix(input.params[0].rgb,input.params[1].rgb,smoothstep(.15,.85,t1)),input.params[2].rgb,.65*smoothstep(.3,.95,t2));
 // The cut, edged over half a point either side.
 let w=input.size.x;
 let d=distance(input.p,vec2(input.params[0].w*w,.5*input.size.y))-input.params[1].w*w;
 let keep=mix(1.,smoothstep(-.5,.5,d),input.params[2].w);
 return vec4(c,keep);
}
]])

local function hash(s: string): number
	local h = 2166136261
	for i = 1, #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = (bit32.lshift(h, 24) + h * 403) % 4294967296
	end
	return h
end

local function channel(hex: string, at: number): number
	local n = tonumber(string.sub(hex, at, at + 1), 16)
	assert(n, "not a #rrggbb colour")
	return n / 255
end

local function rgb(hex: string): { number }
	return { channel(hex, 2), channel(hex, 4), channel(hex, 6), 1 }
end

local function waves(props: Props): Node
	local size = props.size or 20
	local state = hash(props.seed)
	local function next(): number
		state = (state * 1664525 + 1013904223) % 4294967296
		return state / 4294967296
	end
	local base = math.floor(next() * #WHEEL)
	local function hue(offset: number): string
		return WHEEL[(base + offset) % #WHEEL + 1]
	end
	local colors = {
		rgb((palette :: any)[hue(0)][STEPS[1]]),
		rgb((palette :: any)[hue(1)][STEPS[2]]),
		rgb((palette :: any)[hue(-1)][STEPS[3]]),
	}
	local cut = props.cut
	colors[1][4] = if cut then cut.x / size else 0
	colors[2][4] = if cut then cut.r / size else 0
	colors[3][4] = if cut then 1 else 0
	return ui.div {
		w = size,
		h = size,
		shrink = 0,
		rounded = "$radius.full",
		overflow = "hidden",
		label = props.label,
		bg_shader = WAVES,
		shader_params = { colors[1], colors[2], colors[3], { next(), next(), next(), next() } },
	}
end

return function(props: Props): Node
	local given = props.src
	if not given then
		return waves(props)
	end
	local size = props.size or 20
	local function src(): string
		local v = if type(given) == "function" then given() else given
		return v or ""
	end
	return ui.presence(src, function(s: string): Node
		if s == "" then
			return waves(props)
		end
		return ui.div {
			w = size,
			h = size,
			shrink = 0,
			rounded = "$radius.full",
			overflow = "hidden",
			label = props.label,
			ui.image {
				src = s,
				w_full = true,
				h_full = true,
				fit = "cover",
				aria_hidden = true,
				fallback = waves({ seed = props.seed, size = size }),
			},
		}
	end, { w = size, h = size, shrink = 0, enter = motion.timed({ opacity = { 0, 1 } }, "base"), exit = motion.timed({ opacity = 0 }, "instant") })
end
