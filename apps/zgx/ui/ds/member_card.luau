export type BadgeStyle = "ink" | "outline" | "foil"
export type Badge = { label: string, glyph: string?, style: BadgeStyle? }

export type Layer = { src: string, depth: number }

export type Holo = "aurora" | "reverse" | "secret" | "starlight" | "glyph"
local HOLOS: { Holo } = { "aurora", "reverse", "secret", "starlight", "glyph" }

export type Props = {
	number: number,
	name: string | () -> string,
	tagline: string?,
	since: string,
	layers: { Layer }?,
	art: string?,
	-- (A state or a function too: the art follows it, the card stays.)
	seed: control.Live<string>?,
	scenes: number?,
	scene: number?,
	sky: number?,
	art_number: number?,
	art_title: string?,
	finish: string?,
	badges: { Badge }?,
	holo: Holo?,
	still: boolean?,
	shadow: string?,
	on_hover: ((inside: boolean) -> ())?,
	arrive: boolean?,
	glint: (() -> boolean)?,
}

local card_size = require("@self/card_size")
local control = require("@self/control")
local motion = require("@self/motion")
local text_styles = require("@self/text_styles")
local ds_decode = require("@self/decode")
local card_seed = require("@self/card_seed")
local card_scenes = require("@self/card_scenes")
local prefers = require("@self/prefers")
local sizes = require("@self/sizes")

local W, H = card_size.W, card_size.H
-- A badge's pill and its glyph's box, and the pill by the name.
local BADGE_H = sizes.CHIP
local BADGE_GLYPH = { w = 10, h = 12 }
local NAME_PILL = 22
-- How far it tilts toward the pointer, in degrees at its edge.
local TILT = 12

local shine = ui.shader(ds_decode.GLYPHS .. [[
fn spectrum(t: f32) -> vec3<f32> {
	return vec3<f32>(0.5) + 0.5 * cos(6.2831853 * (vec3<f32>(fract(t)) + vec3<f32>(0.0, 0.33, 0.67)));
}
fn hash2(c: vec2<f32>) -> f32 {
	return fract(sin(dot(c, vec2<f32>(127.1, 311.7))) * 43758.5453);
}
fn fill(input: FillInput) -> vec4<f32> {
	let uv = input.p / input.size;
	let at = input.params[0].xy;
	let k = input.params[0].z;
	let finish = u32(input.params[0].w + 0.5);
	if (k <= 0.001) { return vec4<f32>(0.0); }
	let tilt = at - vec2<f32>(0.5);
	// The paper's part of the card, under the words: every finish runs the
	// card's full height but steps back there, so the words stay legible.
	let paper = smoothstep(0.5, 0.62, uv.y);
	let quiet = mix(1.0, 0.4, paper);
	let across = (uv.x - at.x) + (uv.y - at.y);
	var rgb = vec3<f32>(1.0);
	var a = 0.0;
	switch finish {
		case 1u: {
			// Reverse: glitter across the card, each fleck catching the light
			// at its own angle.
			let cell = floor(input.p / 2.5);
			let h = hash2(cell);
			let glint = pow(max(sin(h * 40.0 + tilt.x * 9.0 + tilt.y * 7.0), 0.0), 14.0) * step(0.5, h);
			rgb = mix(spectrum(h * 2.0 + tilt.x), vec3<f32>(1.0), 0.35);
			a = (glint * 0.7 + 0.05) * mix(1.0, 0.35, paper);
		}
		case 2u: {
			// Secret: a fine cross-hatch, its colours turning with the angle,
			// brightest along a band through the pointer.
			let d1 = fract((input.p.x + input.p.y) / 4.0);
			let d2 = fract((input.p.x - input.p.y) / 4.0);
			let lines = max(1.0 - smoothstep(0.0, 0.2, abs(d1 - 0.5)), 1.0 - smoothstep(0.0, 0.2, abs(d2 - 0.5)));
			rgb = spectrum((uv.x - uv.y) * 1.3 + tilt.x * 1.6 - tilt.y);
			a = lines * (0.1 + 0.26 * exp(-across * across * 3.0)) * quiet;
		}
		case 3u: {
			// Starlight: four-point stars, sparse, glinting as it turns.
			let size = 16.0;
			let cell = floor(input.p / size);
			let h = hash2(cell);
			let centre = (cell + vec2<f32>(0.3 + 0.4 * hash2(cell + 7.0), 0.3 + 0.4 * hash2(cell + 13.0))) * size;
			let d = abs(input.p - centre);
			let star = exp(-d.x * 0.7 - d.y * 4.0) + exp(-d.y * 0.7 - d.x * 4.0) + exp(-dot(d, d) * 0.5);
			let glint = pow(max(sin(h * 30.0 + tilt.x * 8.0 - tilt.y * 6.0), 0.0), 6.0) * step(0.62, h);
			rgb = mix(vec3<f32>(1.0), spectrum(h + uv.y), 0.3);
			a = (min(star * glint, 1.0) * 0.95 + 0.05 * exp(-across * across * 4.0)) * quiet;
		}
		case 4u: {
			// Glyph: our characters lighting up in colour along a band through
			// the pointer.
			let px = 1.5;
			let cell_size = vec2<f32>(6.0, 8.0) * px;
			let cell = floor(input.p / cell_size);
			let c = vec2<u32>(max(cell, vec2<f32>(0.0)));
			let g = glyph(1u + u32(cell_hash(c) * 9.999));
			let fp = vec2<u32>(floor((input.p - cell * cell_size) / px));
			var lit = 0.0;
			if (fp.x < 5u && fp.y < 7u) {
				lit = f32((select(g.y, g.x >> (fp.y * 5u), fp.y < 6u) >> (4u - fp.x)) & 1u);
			}
			rgb = spectrum(uv.y * 1.5 + uv.x * 0.7 + tilt.x);
			a = lit * exp(-across * across * 7.0) * 0.6 * mix(1.0, 0.3, paper);
		}
		default: {
			// Aurora: broad, soft spectral pillars down the card, sliding
			// against the tilt, pastel, easing in and out along their length.
			let x = uv.x * 2.2 - tilt.x * 2.0 + uv.y * 0.35;
			let pillar = smoothstep(0.0, 1.0, 0.5 + 0.5 * cos(x * 6.2831853));
			rgb = mix(spectrum(uv.x * 0.6 - tilt.x * 1.1 + uv.y * 0.25), vec3<f32>(1.0), 0.35);
			let along = smoothstep(0.0, 0.25, uv.y) * (1.0 - smoothstep(0.75, 1.0, uv.y));
			a = pillar * 0.24 * along * quiet;
		}
	}
	return vec4<f32>(rgb, a * k);
}]])

local glare = ui.shader([[
fn fill(input: FillInput) -> vec4<f32> {
	let uv = input.p / input.size;
	let off = uv - input.params[0].xy;
	let k = input.params[0].z;
	if (k <= 0.001) { return vec4<f32>(0.0); }
	return vec4<f32>(vec3<f32>(1.0), exp(-dot(off, off) * 5.0) * 0.22 * k);
}]])

local sky = ui.layer_shader(ds_decode.GLYPHS .. [[
fn layer(input: LayerInput) -> vec4<f32> {
	let px = max(input.params[0].x, 1.0);
	let cell_size = vec2<f32>(6.0, 8.0) * px;
	let origin = vec2<f32>(input.params[0].y, input.params[0].z);
	let p = input.p + origin;
	let cell = floor(p / cell_size);
	let at = zgx_sample((cell + 0.5) * cell_size - origin);
	let own = input.color;
	let index = u32(pow(clamp((dot(at.rgb, vec3<f32>(0.299, 0.587, 0.114)) * at.a - 0.3) / 0.65, 0.0, 1.0), 1.6) * 10.999);
	let g = glyph(index);
	let fp = vec2<u32>(floor((p - cell * cell_size) / px));
	var lit = 0.0;
	if (fp.x < 5u && fp.y < 7u) {
		lit = f32((select(g.y, g.x >> (fp.y * 5u), fp.y < 6u) >> (4u - fp.x)) & 1u);
	}
	let ink = at.rgb / max(max(at.r, max(at.g, at.b)), 0.25);
	let k = lit * 0.62;
	return vec4<f32>(ink * k + own.rgb * 0.88 * (1.0 - k), own.a);
}]])

local function numbered(n: number): string
	return `{string.format("%03d", (n // 1000) % 1000)}·{string.format("%03d", n % 1000)}`
end

-- The card's paper at an alpha (a gradient's stop takes a colour, not a token).
local function paper(alpha: string): string
	return string.sub(ui.theme.get("zeron.card.paper") :: string, 1, 7) .. alpha
end

local function mono(text: string, size: string, color: string, spacing: number?, weight: string?): Node
	return ui.text {
		text,
		literal = true,
		font = "$zeron.card.mono",
		text_size = size,
		weight = weight,
		letter_spacing = spacing,
		color = color,
	}
end

local function badge(b: Badge): Node
	local style = b.style or "ink"
	local ink = if style == "ink" then "$zeron.card.light" else "$zeron.card.ink"
	return ui.row {
		h = BADGE_H,
		px = "$space.2",
		gap = "$space.1",
		items = "center",
		rounded = "$radius.full",
		bg = if style == "ink" then "$zeron.card.pill" else nil,
		border = if style == "outline" then 1 else nil,
		border_color = if style == "outline" then "$zeron.card.rule" else nil,
		gradient = if style == "foil"
			then { angle = 120, stops = { "#c9d6ffcc", "#efd0f2cc", "#ffe0c6cc", "#cdf1e6cc" } }
			else nil,
		if b.glyph
			then ui.div {
				w = BADGE_GLYPH.w,
				h = BADGE_GLYPH.h,
				items = "center",
				justify = "center",
				ui.text {
					b.glyph,
					literal = true,
					font = "$zeron.card.mono",
					text_size = "$zeron.card.size.badge",
					line_height = "$zeron.card.line.badge",
					weight = "$font.weight.medium",
					color = ink,
				},
			}
			else nil,
		ui.text {
			string.upper(b.label),
			literal = true,
			font = "$zeron.card.mono",
			text_size = "$zeron.card.size.badge",
			line_height = "$zeron.card.line.badge",
			weight = "$font.weight.medium",
			letter_spacing = text_styles.TRACK.wide,
			color = ink,
		},
	}
end

return ui.component(function(props: Props): Node
	local card_el = ui.ref()
	local px = ui.use_state(0.5)
	local py = ui.use_state(0.5)
	local shine_el = ui.ref()
	local glare_el = ui.ref()
	local lit = ui.use_state(false)
	local on_screen = ui.use_state(true)
	local strength = ui.use_state(0)
	local inside_now = false
	-- From the seed, what isn't given: the scene, the foil, and where the
	-- character field starts (its grid shifted within one cell, by the
	-- sky's low bits).
	local function seed_now(): string
		return (control.value(props.seed) :: string?) or ""
	end
	local function seeded(seed: string): any
		return if props.seed ~= nil then card_seed.pick(seed, props.scenes or card_scenes.COUNT) else nil
	end
	-- The foil's finish, as a shader's mode.
	local function mode_of(seed: string): number
		local s = seeded(seed)
		local holo = props.holo or (if s then s.holo else nil)
		return (table.find(HOLOS, holo or HOLOS[props.number % #HOLOS + 1]) or 1) - 1
	end

	local still = props.still == true or motion.reduced()
	local flat = motion.reduced()

	local foils: { [any]: any } = {}
	local function foil_of(el): any
		local f = foils[el]
		if not f then
			f = anime.createAnimatable(el, {
				shaderParam0 = { duration = 0 },
				shaderParam1 = { duration = 0 },
			})
			foils[el] = f
		end
		return f
	end

	local function aim(x: number, y: number)
		px:set(x + 0.5)
		py:set(y + 0.5)
		for _, s in { shine_el:peek(), glare_el:peek() } do
			if s then
				local f = foil_of(s)
				f.shaderParam0(x + 0.5)
				f.shaderParam1(y + 0.5)
			end
		end
	end

	local function layer(l: Layer): Node
		local d = l.depth
		return ui.div {
			id = "card-art",
			absolute = true,
			left = -24,
			right = -24,
			top = -16,
			bottom = -16,
			pointer_events = "none",
			x = if still then nil else ui.spring(px, { from = d * 8, to = -d * 8, stiffness = 160, damping = 22 }),
			y = if still then nil else ui.spring(py, { from = d * 5, to = -d * 5, stiffness = 160, damping = 22 }),
			ui.div {
				w_full = true,
				h_full = true,
				on_mount = function(el)
					if d > 0 and not still then
						local period = 16000 / d + (props.number % 5) * 900
						local drift = anime.animate(el, {
							x = { -d * 5, d * 5 },
							duration = period,
							alternate = true,
							loop = true,
							ease = "inOutSine",
							frameRate = 30,
						})
						drift.currentTime = ui.now() % (period * 2)
					end
				end,
				ui.image { src = l.src, w_full = true, h_full = true, fit = "cover" },
			},
		}
	end
	-- The sky, in characters: the still sky through the characters, its
	-- drifting layers over it, for one seed.
	local function art(seed: string): Node
		local s = seeded(seed)
		local scene_index = props.scene or (if s then s.scene else nil)
		local sky_seed = props.sky or (if s then s.sky else nil)
		local sky_origin = { 0, 0 }
		if sky_seed then
			sky_origin = { sky_seed % 9, math.floor(sky_seed / 9) % 12 }
		end
		local layers = props.layers
			or (if props.art then { { src = props.art, depth = 0 } } else nil)
			or (if scene_index then card_scenes.layers(scene_index) else nil)
			or { { src = "", depth = 0 } }
		local steady: { Node } = {}
		local drifting: { Node } = {}
		for _, l in layers do
			table.insert(if l.depth > 0 then drifting else steady, layer(l))
		end
		return ui.overlay {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				layer_shader = sky,
				layer_params = { { 1.5, sky_origin[1], sky_origin[2], 0 } },
				table.unpack(steady),
			},
			table.unpack(drifting),
		}
	end

	local badges: { Node } = {}
	for _, b in props.badges or {} do
		table.insert(badges, badge(b))
	end

	local arriving = props.arrive == true and not motion.reduced()
	local arrived = ui.use_state(not arriving)
	local function sweep()
		lit:set(true)
		ui.after(16, function()
			strength:set(1)
			for _, s in { shine_el:peek(), glare_el:peek() } do
				if s then
					anime.animate(s, {
						shaderParam0 = { -0.4, 1.4 },
						shaderParam1 = 0.45,
						duration = motion.AMBIENT.arrive,
						delay = motion.AMBIENT.arrive_delay,
						ease = "inOutSine",
					})
				end
			end
		end)
		ui.after(1000, function()
			if not inside_now then
				strength:set(0)
			end
		end)
		ui.after(1200, function()
			if not inside_now then
				lit:set(false)
			end
		end)
	end
	local function arrive(el: Element)
		anime.animate(el, {
			y = { 36, 0 },
			opacity = { 0, 1 },
			duration = motion.AMBIENT.settle,
			ease = motion.CURVES.enter,
			onComplete = function()
				arrived:set(true)
				anime.utils.cleanInlineStyles(el)
			end,
		})
		sweep()
	end
	local glint = props.glint
	if glint and not motion.reduced() then
		local was: boolean? = nil
		ui.effect(function()
			local now = glint()
			if was == false and now then
				sweep()
			end
			was = now
		end)
	end

	local card = ui.overlay {
		w = W,
		h = H,
		rounded = "$zeron.card.radius",
		overflow = "hidden",
		-- No fill of its own: the sky covers it and the paper rises over the
		-- sky, so each corner is drawn once (a paper fill under the sky, on the
		-- same curve, showed through its edge as a pale fringe).
		border = control.HAIRLINE,
		border_color = "$zeron.card.edge",
		ref = card_el,
		perspective = if flat then nil else 900,
		rotate_x = if flat then nil else ui.spring(py, { from = TILT, to = -TILT, stiffness = 220, damping = 28 }),
		rotate_y = if flat then nil else ui.spring(px, { from = -TILT, to = TILT, stiffness = 220, damping = 28 }),
		-- The art, on screen only (see `on_screen`): another seed, another
		-- art, in the same card.
		ui.show(on_screen, ui.presence(seed_now, art, { absolute = true, left = 0, right = 0, top = 0, bottom = 0 })),
		-- The paper rising through it, under the words.
		ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			gradient = {
				angle = 180,
				stops = {
					{ 0.28, paper("00") },
					{ 0.38, paper("1a") },
					{ 0.46, paper("4d") },
					{ 0.54, paper("99") },
					{ 0.61, paper("d1") },
					{ 0.68, paper("f0") },
					{ 0.76, paper("ff") },
				},
			},
		},
		ui.column {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			p = "$space.4",
			ui.row {
				items = "center",
				ui.text {
					"zeron",
					font = "$font.sans",
					weight = "$font.weight.bold",
					text_size = "$zeron.card.size.mark",
					color = "$zeron.card.light",
					grow = 1,
				},
				ui.div {
					h = NAME_PILL,
					px = "$space.2",
					rounded = "$radius.full",
					bg = "$zeron.card.pill",
					justify = "center",
					mono(numbered(props.number), "$zeron.card.size.number", "$zeron.card.light", text_styles.TRACK.wide),
				},
			},
			ui.div { grow = 1 },
			if #badges > 0 then ui.row { flex_wrap = true, gap = "$space.1", mb = "$space.3", table.unpack(badges) } else nil,
			ui.text {
				props.name,
				literal = true,
				font = "$font.sans",
				weight = "$font.weight.semibold",
				text_size = "$zeron.card.size.name",
				letter_spacing = text_styles.TRACK.tight,
				color = "$zeron.card.ink",
			},
			if props.tagline
				then ui.div { mt = "$space.1", mono(string.upper(props.tagline), "$zeron.card.size.tagline", "$zeron.card.muted", text_styles.TRACK.spread) }
				else nil,
			ui.div {
				self = "start",
				mt = "$space.3",
				h = NAME_PILL,
				px = "$space.2",
				rounded = "$radius.full",
				bg = "$zeron.card.pill",
				justify = "center",
				mono(props.since, "$zeron.card.size.number", "$zeron.card.light", text_styles.TRACK.wide),
			},
		},
		ui.show(
			lit,
			ui.overlay {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				pointer_events = "none",
				opacity = ui.tween(strength, motion.step("fast", "enter")),
				ui.presence(function(): number
					return mode_of(seed_now())
				end, function(mode: number): Node
					return ui.div {
						ref = shine_el,
						absolute = true,
						left = 0,
						right = 0,
						top = 0,
						bottom = 0,
						bg_shader = shine,
						shader_params = { { 0.5, 0.5, 1, mode } },
					}
				end, { absolute = true, left = 0, right = 0, top = 0, bottom = 0 }),
				ui.div {
					ref = glare_el,
					absolute = true,
					left = 0,
					right = 0,
					top = 0,
					bottom = 0,
					bg_shader = glare,
					shader_params = { { 0.5, 0.5, 1, 0 } },
				},
			}
		),
	}

	return ui.column {
		items = "center",
		gap = "$space.4",
		ui.div {
			w = W,
			h = H,
			shadow = props.shadow or "$zeron.card.shadow",
			rounded = "$zeron.card.radius",
			relative = true,
			opacity = function(): number
				return if arrived:get() then 1 else 0
			end,
			on_mount = if arriving then arrive else nil,
			on_visible = function(visible: boolean)
				on_screen:set(visible)
			end,
			card,
			ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				on_pointer_move = function(e)
					aim(e.local_x / W - 0.5, e.local_y / H - 0.5)
				end,
				on_hover = function(inside: boolean)
					inside_now = inside
					if inside then
						lit:set(true)
						ui.after(16, function()
							if inside_now then
								strength:set(1)
							end
						end)
					else
						aim(0, 0)
						strength:set(0)
						ui.after(260, function()
							if not inside_now then
								lit:set(false)
							end
						end)
					end
					if props.on_hover then
						props.on_hover(inside)
					end
				end,
			},
		},
		if props.art_number and props.art_title and props.finish
			then mono(
				`{string.format("%02d", props.art_number :: number)} — {props.art_title} · {props.finish}`,
				"$zeron.card.size.caption",
				"$zeron.card.caption",
				3
			)
			else nil,
	}
end)
