local motion = require("@self/motion")
local decode = require("@self/decode")
local RollText = require("@self/roll_text")
local Text = require("@self/text")
local prefers = require("@self/prefers")
local locale = require("@self/locale")
local control = require("@self/control")

export type Level = { value: string, label: string }
export type Props = {
	value: State<string?>,
	levels: { Level } | () -> { Level },
	on_change: ((value: string) -> ())?,
	-- A header over the track: this title, the level's name beside it
	-- (rolling as it changes), and the caller's control at its right (a
	-- toggle: Fast mode).
	title: (string | Message)?,
	accessory: Node?,
	label: Label?,
	keys: boolean?,
}

local H, KNOB = 24, 18
-- The level's colour laid under the pointer.
local HOVER_WASH = 0.1

local FPS = 12

type Look = { token: string, to: number, wander: number, drift: number }
local LOOKS: { [string]: Look } = {
	none = { token = "none", to = 0.24, wander = 0.18, drift = 0.1 },
	minimal = { token = "minimal", to = 0.34, wander = 0.22, drift = 0.14 },
	low = { token = "low", to = 0.44, wander = 0.26, drift = 0.18 },
	medium = { token = "medium", to = 0.56, wander = 0.3, drift = 0.24 },
	high = { token = "high", to = 0.68, wander = 0.34, drift = 0.3 },
	xhigh = { token = "xhigh", to = 0.82, wander = 0.38, drift = 0.38 },
	max = { token = "max", to = 0.96, wander = 0.44, drift = 0.48 },
}
LOOKS.extended, LOOKS.ultra, LOOKS.deep = LOOKS.xhigh, LOOKS.max, LOOKS.max
local LADDER = { "none", "minimal", "low", "medium", "high", "xhigh", "max" }
local function look_of(id: string, i: number, n: number): Look
	local known = LOOKS[id]
	if known then
		return known
	end
	local at = if n > 1 then (i - 1) / (n - 1) else 0
	return LOOKS[LADDER[math.clamp(math.floor(at * (#LADDER - 1) + 0.5) + 1, 1, #LADDER)]]
end

local function ink(look: Look): string
	return `$zeron.effort.{look.token}`
end

local FIELD = ui.shader(decode.GLYPHS .. [[
fn es_hash(p:vec2<f32>)->f32 { return fract(sin(dot(p,vec2(127.1,311.7)))*43758.5453); }
fn es_noise(p:vec2<f32>)->f32 {
 let i=floor(p); let f=fract(p); let u=f*f*(3.-2.*f);
 let a=es_hash(i); let b=es_hash(i+vec2(1.,0.));
 let c=es_hash(i+vec2(0.,1.)); let d=es_hash(i+vec2(1.,1.));
 return mix(mix(a,b,u.x),mix(c,d,u.x),u.y);
}
fn fill(input:FillInput)->vec4<f32> {
 let ink=input.params[0];
 let r=input.params[1];
 let q=input.params[2];
 let px=max(1.,round(r.x*input.scale))/input.scale;
 let cell=vec2(6.,8.)*px;
 let rows=floor(input.size.y/cell.y);
 let top=(input.size.y-rows*cell.y)*.5;
 let p=vec2(input.p.x,input.p.y-top);
 if p.y<0. || p.y>=rows*cell.y {return vec4(0.);}
 let c=floor(p/cell);
 let u=clamp((c.x+.5)*cell.x/max(q.w,1.),0.,1.);
 var d=r.y+(r.z-r.y)*pow(u,r.w);
 d+=(es_noise(vec2(c.x*.31-input.time*q.y,c.y*.57+q.z))-.5)*q.x;
 d=clamp(d,0.,1.);
 let g=glyph(u32(d*10.999));
 let fp=vec2<u32>(floor((p-c*cell)/px));
 var lit=0.;
 if fp.x<5u && fp.y<7u {lit=f32((select(g.y,g.x>>(fp.y*5u),fp.y<6u)>>(4u-fp.x))&1u);}
 return vec4(ink.rgb,ink.a*lit*(.45+.55*d));
}
]], { fps = FPS })

return ui.component(function(props: Props): Node
	local given = props.levels
	local function levels(): { Level }
		return if type(given) == "function" then given() else given
	end
	local function count(): number
		return #levels()
	end
	local track = ui.ref()
	local hover = ui.use_state(-1)
	local pressed = ui.use_state(false)
	local live = ui.use_state(nil :: number?)

	local function index(): number
		local dragged = live:get()
		if dragged then
			return dragged
		end
		local v = props.value:get()
		for i, l in levels() do
			if l.value == v then
				return i
			end
		end
		return 1
	end
	local function look(i: number): Look
		local list = levels()
		local l = list[i]
		return look_of(if l then l.value else "", i, #list)
	end
	local function inner(): number
		return math.max((track.width or 200) - 4, KNOB)
	end
	local function measured(): boolean
		return (track.width or 0) > KNOB + 4
	end
	local function frac(i: number): number
		local n = count()
		return if n > 1 then (i - 1) / (n - 1) else 0
	end
	local function nearest(f: number): number
		local n = count()
		return math.clamp(math.floor(f * (n - 1) + 0.5) + 1, 1, n)
	end
	local function spot(f: number): number
		return 2 + KNOB / 2 + math.floor(f * (inner() - KNOB) + 0.5)
	end
	local function edge(f: number): number
		return spot(f) - 2
	end
	local function at(e: any): number
		local span = inner() - KNOB
		if span <= 0 then
			return 0
		end
		return frac(nearest(math.clamp(((e.local_x or 0) - 2 - KNOB / 2) / span, 0, 1)))
	end
	local function tap()
		pcall(ui.invoke, "haptic.step")
	end
	local function set(i: number, quiet: boolean?)
		local l = levels()[i]
		if not l or l.value == props.value:peek() then
			return
		end
		if props.on_change then
			props.on_change(l.value)
		else
			props.value:set(l.value)
		end
		if not quiet then
			tap()
		end
	end
	local function grown(): boolean
		return hover:get() >= 0 or pressed:get()
	end
	local function grow(a: number, b: number): any
		return motion.tween(ui.computed(function(): number
			return if grown() then b else a
		end), motion.step("base"))
	end

	local pos = ui.use_state(0)
	local settling: any = nil
	local function put(x: number, ease: boolean)
		if settling then
			settling:cancel()
			settling = nil
		end
		if not ease or motion.reduced_now() or math.abs(pos:peek() - x) < 0.5 then
			pos:set(x)
			return
		end
		settling = anime.animate(pos, motion.timed({ value = x }, "fast", "enter") :: TableParams)
	end
	local placed = false
	ui.effect(function()
		if pressed:get() or not measured() then
			return
		end
		put(spot(frac(index())), placed)
		placed = true
	end)
	local function under(e: any): number
		return math.clamp(e.local_x or 0, spot(0), spot(1))
	end
	local function level_at(x: number): number
		local span = inner() - KNOB
		return nearest(if span > 0 then (x - spot(0)) / span else 0)
	end
	local function follow(e: any)
		local x = under(e)
		put(x, false)
		local i = level_at(x)
		if i ~= index() then
			live:set(i)
			tap()
		end
	end
	local function let_go()
		local i = live:peek()
		ui.batch(function()
			pressed:set(false)
			live:set(nil)
			if i then
				set(i, true)
			end
		end)
	end

	local field = ui.presence(function(): string?
		if not measured() then
			return nil
		end
		return look(index()).token
	end, function(): Node
		local l = look(index())
		local el = ui.ref()
		ui.effect(function()
			local at = pos:get() - 2
			local node = el:peek()
			if node then
				anime.utils.set(node, { shaderParam11 = at })
			end
		end)
		return ui.div {
			ref = el,
			w = inner,
			h = H - 4,
			bg_shader = FIELD,
			shader_params = { ink(l), { 1, 0.04, l.to, 1.4 }, { l.wander, l.drift, 3, pos:peek() - 2 }, { 0, 0, 0, 0 } },
			on_mount = function(node)
				anime.utils.set(node, { shaderParam11 = pos:peek() - 2 })
				if not motion.reduced_now() then
					anime.animate(node, {
						shaderTime = { 0, 600 },
						duration = 600000,
						loop = true,
						ease = "linear",
						frameRate = FPS,
					})
				end
			end,
		}
	end, {
		absolute = true,
		left = 0,
		top = 0,
		w = inner,
		h = H - 4,
		enter = motion.timed({ opacity = { 0, 1 } }, "slow"),
		exit = motion.timed({ opacity = 0 }, "slow"),
	})

	local notches = ui.each(
		ui.computed(function(): { number }
			local out: { number } = {}
			for k = 2, count() - 1 do
				table.insert(out, k)
			end
			return out
		end),
		function(k: number): Node
			return ui.div {
				absolute = true,
				top = (H - 6) / 2,
				w = 2,
				h = 6,
				rounded = "$radius.full",
				bg = "$border.strong",
				pointer_events = "none",
				left = function()
					return spot(frac(k)) - 1
				end,
			}
		end,
		{
			key = function(k: number): number
				return k
			end,
		}
	)

	local keys = props.keys ~= false
	local groove = ui.div {
		ref = track,
		w_full = true,
		h = H,
		shrink = 0,
		relative = true,
		rounded = "$radius.md",
		cursor = "pointer",
		bg = "$zeron.slider.track",
		label = props.label or props.title or locale.t("ds.effort_slider.reasoning"),
		focusable = keys,
		on_hover = function(inside: boolean)
			if not inside then
				hover:set(-1)
			end
		end,
		on_press = function(e)
			pressed:set(true)
			follow(e)
		end,
		on_pointer_move = function(e)
			hover:set(at(e))
			if pressed:peek() then
				follow(e)
			end
		end,
		on_release = let_go,
		on_key = if keys
			then function(e)
				local i = index()
				if e.key == "ArrowLeft" or e.key == "ArrowDown" then
					set(math.max(1, i - 1))
				elseif e.key == "ArrowRight" or e.key == "ArrowUp" then
					set(math.min(count(), i + 1))
				elseif e.key == "Home" then
					set(1)
				elseif e.key == "End" then
					set(count())
				else
					return false
				end
				return true
			end
			else nil,
		-- What moves (the ghost, the fill, the notches, the thumb), mounted
		-- once the track has its width: built before it, they sprang from a
		-- stand-in width to their place each time the slider opened.
		ui.show(measured, ui.div {
			absolute = true,
			left = 0,
			top = 0,
			right = 0,
			bottom = 0,
			pointer_events = "none",
			ui.div {
				absolute = true,
				left = 2,
				top = 2,
				bottom = 2,
				pointer_events = "none",
				w = motion.tween(ui.computed(function(): number
					return edge(math.max(hover:get(), 0))
				end), motion.step("fast")),
				opacity = motion.tween(ui.computed(function(): number
					return if hover:get() >= 0 then 1 else 0
				end), motion.step("fast")),
				ui.div {
					w_full = true,
					h_full = true,
					rounded = "$radius.sm",
					opacity = HOVER_WASH,
					bg = function()
						local h = hover:get()
						return ink(look(if h >= 0 then nearest(h) else index()))
					end,
				},
			},
			ui.div {
				absolute = true,
				left = 2,
				top = 2,
				bottom = 2,
				rounded = "$radius.sm",
				overflow = "hidden",
				pointer_events = "none",
				w = function(): number
					return pos:get() - 2
				end,
				ui.div {
					absolute = true,
					left = 0,
					top = 0,
					right = 0,
					bottom = 0,
					opacity = "$zeron.slider.tint",
					bg = function()
						return ink(look(index()))
					end,
				},
				field,
				ui.div {
					absolute = true,
					left = 0,
					top = 0,
					right = 0,
					bottom = 0,
					rounded = "$radius.sm",
					border = control.HAIRLINE,
					opacity = "$zeron.slider.ring",
					pointer_events = "none",
					border_color = function()
						return ink(look(index()))
					end,
				},
			},
			notches,
			ui.div {
				class = "effort-thumb",
				absolute = true,
				left = grow(0, -1),
				pointer_events = "none",
				x = function(): number
					return pos:get() - KNOB / 2
				end,
				top = grow(1, 0),
				w = grow(KNOB, KNOB + 2),
				h = grow(H - 2, H),
				rounded = "$radius.md",
				bg = function()
					return ink(look(index()))
				end,
				shadow = "$shadow.sm",
				ui.div {
					absolute = true,
					left = 2,
					top = 2,
					w = grow(KNOB - 4, KNOB - 2),
					h = grow(H - 6, H - 4),
					rounded = "$radius.sm",
					bg = "$zeron.primary.bg",
					ui.div {
						absolute = true,
						w = 2,
						h = 8,
						rounded = "$radius.full",
						left = grow(6, 7),
						top = grow(5, 6),
						bg = "$zeron.primary.text",
					},
				},
			},
		}),
	}

	if not props.title then
		return groove
	end
	-- The header, one line: the title, the level's name beside it (rolling
	-- as it changes), the caller's control at the right.
	return ui.column {
		w_full = true,
		gap = "$space.2",
		ui.row {
			w_full = true,
			px = "$space.2",
			items = "center",
			gap = "$space.2",
			ui.row {
				grow = 1,
				min_w = 0,
				gap = "$space.2",
				items = "center",
				-- (As the model's chip reads: its name, then its level, quieter.)
				Text {
					props.title,
					style = "body",
					shrink = 0,
				},
				RollText {
					function(): string
						local l = levels()[index()]
					return if l then l.label else ""
					end,
					text_size = "$font.size.md",
					color = "$text.tertiary",
				},
			},
			props.accessory,
		},
		groove,
	}
end)
