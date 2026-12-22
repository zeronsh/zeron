--!strict
-- The Design Lab compositor's pure core (reports/render.md): blend modes as
-- version 2.0.2 draws them (Skia's, W3C Compositing Level 1), the effect stack
-- in the format's order, what the canvas can draw exactly, and the CSS and SVG an
-- exporter writes for the same item. No `ui`: the service, the window and
-- the exporters share it.
--
-- the format's order for one node: background blur, drop shadows (in list order,
-- each knocked out under a translucent silhouette), fills (each with its own
-- blend), inner shadows, children, stroke. Layer blur and opacity wrap it.
-- Every blur takes sigma = radius / 2.

local M = {}

-- Canonical names, as the Lab and its pickers show them.
M.MODES = {
	"normal", "darken", "multiply", "colorBurn", "lighten", "screen", "colorDodge", "plus",
	"overlay", "softLight", "hardLight", "difference", "exclusion", "hue", "saturation", "color", "luminosity",
}
M.LABELS = {
	normal = "Normal", darken = "Darken", multiply = "Multiply", colorBurn = "Color burn", lighten = "Lighten",
	screen = "Screen", colorDodge = "Color dodge", plus = "Plus lighter", overlay = "Overlay", softLight = "Soft light",
	hardLight = "Hard light", difference = "Difference", exclusion = "Exclusion", hue = "Hue", saturation = "Saturation",
	color = "Color", luminosity = "Luminosity",
}
-- the format's own spelling for each canonical mode (what a saved file carries).
M.DESIGN_FILE = {
	normal = "normal", darken = "darken", multiply = "multiply", colorBurn = "colorBurn", lighten = "light",
	screen = "screen", colorDodge = "colorDodge", plus = "linearDodge", overlay = "overlay", softLight = "softLight",
	hardLight = "hardLight", difference = "difference", exclusion = "exclusion", hue = "hue", saturation = "saturation",
	color = "color", luminosity = "luminosity",
}
-- the format's `k8`: linearBurn draws as multiply, light as lighten, linearDodge as plus.
local ALIAS: { [string]: string } = {
	normal = "normal", darken = "darken", multiply = "multiply", linearBurn = "multiply", colorBurn = "colorBurn",
	lighten = "lighten", light = "lighten", screen = "screen", colorDodge = "colorDodge", linearDodge = "plus",
	plus = "plus", plusLighter = "plus", overlay = "overlay", softLight = "softLight", hardLight = "hardLight",
	difference = "difference", exclusion = "exclusion", hue = "hue", saturation = "saturation", color = "color",
	luminosity = "luminosity",
}
M.ALIAS = ALIAS

-- The canonical mode, or nil for normal (and for an unknown name).
function M.mode(name: any): string?
	if type(name) ~= "string" then
		return nil
	end
	local m = ALIAS[name]
	if m == nil or m == "normal" then
		return nil
	end
	return m
end

-- Colours ---------------------------------------------------------------------

export type RGBA = { r: number, g: number, b: number, a: number }

local function byte(s: string, i: number): number
	return tonumber(string.sub(s, i, i + 1), 16) or 0
end

-- "#rgb", "#rrggbb", "#rrggbbaa" -> 0..1 channels (straight alpha).
function M.rgba(hex: any): RGBA?
	if type(hex) ~= "string" or string.sub(hex, 1, 1) ~= "#" then
		return nil
	end
	local h = string.sub(hex, 2)
	if #h == 3 or #h == 4 then
		local out = ""
		for k = 1, #h do
			local ch = string.sub(h, k, k)
			out ..= ch .. ch
		end
		h = out
	end
	if #h == 6 then
		h ..= "ff"
	end
	if #h ~= 8 or not string.match(h, "^%x+$") then
		return nil
	end
	return { r = byte(h, 1) / 255, g = byte(h, 3) / 255, b = byte(h, 5) / 255, a = byte(h, 7) / 255 }
end

local function b255(v: number): number
	return math.clamp(math.floor(v * 255 + 0.5), 0, 255)
end

function M.hex(c: RGBA): string
	return string.format("#%02x%02x%02x%02x", b255(c.r), b255(c.g), b255(c.b), b255(c.a))
end

-- Blend functions -----------------------------------------------------------------

local function sep(f: (number, number) -> number): (RGBA, RGBA) -> RGBA
	return function(b: RGBA, s: RGBA): RGBA
		return { r = f(b.r, s.r), g = f(b.g, s.g), b = f(b.b, s.b), a = 1 }
	end
end

local function hard(b: number, s: number): number
	if s <= 0.5 then
		return b * 2 * s
	end
	local t = 2 * s - 1
	return b + t - b * t
end

local function lum(c: RGBA): number
	return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b
end
local function clip_color(c: RGBA): RGBA
	local l = lum(c)
	local n = math.min(c.r, c.g, c.b)
	local x = math.max(c.r, c.g, c.b)
	local r, g, b = c.r, c.g, c.b
	if n < 0 then
		local d = l - n
		r, g, b = l + (r - l) * l / d, l + (g - l) * l / d, l + (b - l) * l / d
	end
	if x > 1 then
		local d = x - l
		r, g, b = l + (r - l) * (1 - l) / d, l + (g - l) * (1 - l) / d, l + (b - l) * (1 - l) / d
	end
	return { r = r, g = g, b = b, a = 1 }
end
local function set_lum(c: RGBA, l: number): RGBA
	local d = l - lum(c)
	return clip_color({ r = c.r + d, g = c.g + d, b = c.b + d, a = 1 })
end
local function sat(c: RGBA): number
	return math.max(c.r, c.g, c.b) - math.min(c.r, c.g, c.b)
end
local function set_sat(c: RGBA, s: number): RGBA
	local ch: { { k: string, v: number } } = { { k = "r", v = c.r }, { k = "g", v = c.g }, { k = "b", v = c.b } }
	table.sort(ch, function(x: { k: string, v: number }, y: { k: string, v: number }): boolean
		return x.v < y.v
	end)
	local mn, md, mx = ch[1], ch[2], ch[3]
	local out = { r = 0, g = 0, b = 0, a = 1 } :: any
	if mx.v > mn.v then
		out[md.k] = (md.v - mn.v) * s / (mx.v - mn.v)
		out[mx.k] = s
	end
	out[mn.k] = 0
	return out
end

local F: { [string]: (RGBA, RGBA) -> RGBA } = {
	multiply = sep(function(b, s) return b * s end),
	screen = sep(function(b, s) return b + s - b * s end),
	overlay = sep(function(b, s) return hard(s, b) end),
	darken = sep(math.min),
	lighten = sep(math.max),
	colorDodge = sep(function(b, s)
		if b <= 0 then return 0 end
		if s >= 1 then return 1 end
		return math.min(1, b / (1 - s))
	end),
	colorBurn = sep(function(b, s)
		if b >= 1 then return 1 end
		if s <= 0 then return 0 end
		return 1 - math.min(1, (1 - b) / s)
	end),
	hardLight = sep(hard),
	softLight = sep(function(b, s)
		if s <= 0.5 then
			return b - (1 - 2 * s) * b * (1 - b)
		end
		local d = if b <= 0.25 then ((16 * b - 12) * b + 4) * b else math.sqrt(b)
		return b + (2 * s - 1) * (d - b)
	end),
	difference = sep(function(b, s) return math.abs(b - s) end),
	exclusion = sep(function(b, s) return b + s - 2 * b * s end),
	hue = function(b, s) return set_lum(set_sat(s, sat(b)), lum(b)) end,
	saturation = function(b, s) return set_lum(set_sat(b, sat(s)), lum(b)) end,
	color = function(b, s) return set_lum(s, lum(b)) end,
	luminosity = function(b, s) return set_lum(b, lum(s)) end,
}
M.F = F

-- B(Cb, Cs) for a canonical mode (the colour part, no alpha).
function M.blend(b: RGBA, s: RGBA, mode: string?): RGBA
	local f = if mode then F[mode] else nil
	if not f then
		return { r = s.r, g = s.g, b = s.b, a = 1 }
	end
	return f(b, s)
end

-- One source pixel over one backdrop pixel, straight alpha in and out:
-- W3C's general formula (Cs' = (1 - ab) Cs + ab B(Cb, Cs), then source over),
-- and Skia's Plus for `plus` (a Porter-Duff sum, clamped).
function M.over(b: RGBA, s: RGBA, mode: string?): RGBA
	local as, ab = s.a, b.a
	if mode == "plus" then
		local ao = math.min(1, as + ab)
		if ao <= 0 then
			return { r = 0, g = 0, b = 0, a = 0 }
		end
		local function ch(cb: number, cs: number): number
			return math.min(1, as * cs + ab * cb) / ao
		end
		return { r = ch(b.r, s.r), g = ch(b.g, s.g), b = ch(b.b, s.b), a = ao }
	end
	local ao = as + ab * (1 - as)
	if ao <= 0 then
		return { r = 0, g = 0, b = 0, a = 0 }
	end
	local x = M.blend(b, s, mode)
	local function ch(cb: number, cs: number, cx: number): number
		local cs2 = (1 - ab) * cs + ab * cx
		return (as * cs2 + (1 - as) * ab * cb) / ao
	end
	return { r = ch(b.r, s.r, x.r), g = ch(b.g, s.g, x.g), b = ch(b.b, s.b, x.b), a = ao }
end

-- The colour to fill with, by plain source-over, so that `src` drawn over a
-- uniform `dst` gives what `mode` gives: exact for any coverage of `src`
-- (antialiased edges, blurred shadows), since Cs' depends only on Cb and Cs.
-- Keeps `src`'s alpha. `dst` nil or transparent: `src` as it is.
function M.mix_rgba(dst: RGBA?, src: RGBA, mode: string?): RGBA
	if not mode or not dst or dst.a <= 0 then
		return src
	end
	local ab = dst.a
	if mode == "plus" then
		if src.a <= 0 then
			return src
		end
		local out = M.over(dst, src, "plus")
		-- X with  a X + (1 - a) ab Cb = ao Co  (clamped to a colour)
		local function ch(cb: number, co: number): number
			return math.clamp((out.a * co - (1 - src.a) * ab * cb) / src.a, 0, 1)
		end
		return { r = ch(dst.r, out.r), g = ch(dst.g, out.g), b = ch(dst.b, out.b), a = src.a }
	end
	local x = M.blend(dst, src, mode)
	return {
		r = (1 - ab) * src.r + ab * x.r,
		g = (1 - ab) * src.g + ab * x.g,
		b = (1 - ab) * src.b + ab * x.b,
		a = src.a,
	}
end

function M.mix(dst_hex: string?, src_hex: string, mode: string?): string
	local s = M.rgba(src_hex)
	if not s or not mode then
		return src_hex
	end
	local d = if dst_hex then M.rgba(dst_hex) else nil
	return M.hex(M.mix_rgba(d, s, mode))
end

-- Paints ----------------------------------------------------------------------------

-- A paint's colour at full coverage (alpha times its opacity and `op`), or
-- nil when it isn't one colour.
function M.solid(p: any, op: number?): RGBA?
	if type(p) ~= "table" or p.k ~= "solid" then
		return nil
	end
	local c = M.rgba(p.color)
	if not c then
		return nil
	end
	c.a *= (p.op or 1) * (op or 1)
	return c
end

-- A gradient's stops resampled to `n` even positions (blending a gradient's
-- colours is not linear: it is resampled before each stop is blended).
function M.resample(stops: { any }, n: number): { any }
	local sorted = table.clone(stops)
	table.sort(sorted, function(a: any, b: any): boolean
		return (a.pos or 0) < (b.pos or 0)
	end)
	local out = {}
	for k = 0, n - 1 do
		local t = if n > 1 then k / (n - 1) else 0
		local c: RGBA? = nil
		if t <= (sorted[1].pos or 0) then
			c = M.rgba(sorted[1].color)
		elseif t >= (sorted[#sorted].pos or 1) then
			c = M.rgba(sorted[#sorted].color)
		else
			for j = 1, #sorted - 1 do
				local a, b = sorted[j], sorted[j + 1]
				local pa, pb = a.pos or 0, b.pos or 1
				if t >= pa and t <= pb then
					local ca, cb = M.rgba(a.color), M.rgba(b.color)
					if ca and cb then
						local u = if pb > pa then (t - pa) / (pb - pa) else 0
						c = { r = ca.r + (cb.r - ca.r) * u, g = ca.g + (cb.g - ca.g) * u, b = ca.b + (cb.b - ca.b) * u, a = ca.a + (cb.a - ca.a) * u }
					end
					break
				end
			end
		end
		c = c or { r = 0, g = 0, b = 0, a = 0 }
		table.insert(out, { pos = t, color = M.hex(c :: RGBA) })
	end
	return out
end

-- The mean colour of a gradient (an approximation for blurred gradients).
function M.mean(p: any, op: number?): RGBA?
	local s = M.solid(p, op)
	if s then
		return s
	end
	if type(p) ~= "table" or type(p.stops) ~= "table" or #p.stops == 0 then
		return nil
	end
	local r, g, b, a = 0, 0, 0, 0
	local even = M.resample(p.stops, 9)
	for _, st in even do
		local c = M.rgba(st.color) :: RGBA
		r += c.r * c.a
		g += c.g * c.a
		b += c.b * c.a
		a += c.a
	end
	if a <= 0 then
		return { r = 0, g = 0, b = 0, a = 0 }
	end
	return { r = r / a, g = g / a, b = b / a, a = a / #even * (p.op or 1) * (op or 1) }
end

-- The colour a stack of paints leaves where all are solid (nil if any isn't).
function M.flat(paints: { any }?, op: number?, under: RGBA?): RGBA?
	if not paints or #paints == 0 then
		return under
	end
	local acc = under or { r = 0, g = 0, b = 0, a = 0 }
	for _, p in paints do
		if p.gif then
			return nil
		end
		local s = M.solid(p, op)
		if not s then
			return nil
		end
		acc = M.over(acc, s, M.mode(p.blend))
	end
	return acc
end

-- Effects ---------------------------------------------------------------------------

export type Stack = { drops: { any }, inners: { any }, blur: number?, bgblur: number?, shader: boolean? }

-- The item's effects in the format's drawing order, disabled and empty ones left
-- out. Several layer blurs (or background blurs) add as Gaussians do.
function M.stack(fx: { any }?): Stack
	local out: Stack = { drops = {}, inners = {} }
	local blur2, bg2 = 0, 0
	for _, e in fx or {} do
		if type(e) ~= "table" or e.enabled == false then
			continue
		end
		if e.k == "shadow" then
			local c = M.rgba(e.color or "#00000040")
			if c and c.a > 0 then
				table.insert(if e.inner then out.inners else out.drops, e)
			end
		elseif e.k == "blur" and (e.radius or 0) > 0 then
			blur2 += e.radius * e.radius
		elseif e.k == "bgblur" and (e.radius or 0) > 0 then
			bg2 += e.radius * e.radius
		elseif e.k == "shader" then
			out.shader = true
		end
	end
	out.blur = if blur2 > 0 then math.sqrt(blur2) else nil
	out.bgblur = if bg2 > 0 then math.sqrt(bg2) else nil
	return out
end

-- How far an item's effects reach past its box (for bounds and big rects).
function M.reach(fx: { any }?): number
	local r = 0
	for _, e in fx or {} do
		if e.k == "shadow" and not e.inner then
			r = math.max(r, (e.blur or 0) * 1.5 + math.max(math.abs(e.x or 0), math.abs(e.y or 0)) + math.max(0, e.spread or 0))
		elseif e.k == "blur" then
			r = math.max(r, (e.radius or 0) * 1.5)
		end
	end
	return r
end

-- Whether the item's own paint covers its silhouette fully (a drop shadow
-- is then hidden under it as is; otherwise the file format knocks the shadow out).
function M.opaque(it: any, op: number?): boolean
	if (op or 1) < 0.999 or (it.op or 1) < 0.999 then
		return false
	end
	local fill = it.fill
	if not fill or #fill == 0 then
		return false
	end
	local any = false
	for _, p in fill do
		if p.k == "solid" then
			local c = M.solid(p, 1)
			if c and c.a >= 0.999 and not p.blend then
				any = true
			end
		elseif p.k == "image" then
			-- (a photo can be transparent: not known to cover)
		elseif type(p.stops) == "table" then
			local all = (p.op or 1) >= 0.999 and not p.blend
			for _, s in p.stops do
				local c = M.rgba(s.color)
				if not c or c.a < 0.999 then
					all = false
				end
			end
			if all then
				any = true
			end
		end
	end
	return any
end

-- Support detection ---------------------------------------------------------------

export type Support = { level: string, why: { string } }

-- What the canvas path draws for this item: "exact", "approx" (drawn, with
-- the listed differences) or "raster" (only a captured raster keeps it).
-- `ctx.backdrop`: "solid" (a known uniform colour behind it), "mixed", nil.
function M.support(it: any, ctx: any?): Support
	local why = {}
	local level = "exact"
	local function approx(w: string)
		table.insert(why, w)
		if level == "exact" then
			level = "approx"
		end
	end
	local st = M.stack(it.fx)
	if st.shader then
		level = "raster"
		table.insert(why, "shader effect")
	end
	if it.fxo then
		-- (lane 15: a shader effect's output, drawn from its captured frame)
		level = "raster"
		table.insert(why, "shader effect output")
	end
	local backdrop = if ctx then ctx.backdrop else nil
	if st.blur then
		if it.t == "text" or it.icon then
			approx("layer blur on text or icons is not blurred")
		end
		for _, p in it.fill or {} do
			if p.k == "image" then
				approx("layer blur on an image fill is not blurred")
			elseif p.k ~= "solid" then
				approx("layer blur on a gradient uses its mean colour")
			end
		end
		if (it.n or 0) > 0 then
			approx("layer blur blurs each child shape on its own")
		end
	end
	if st.bgblur and backdrop ~= "solid" then
		approx("background blur re-blurs solid shapes behind it; images and text behind stay sharp")
	end
	for _, p in it.fill or {} do
		if M.mode(p.blend) then
			if p.k == "image" then
				approx("blend mode on an image fill draws as normal")
			elseif p.k == "mesh" then
				approx("mesh blend: lane 11 blends over the holding layer's fill without native layers")
			elseif backdrop ~= "solid" then
				approx("blend mode resolved against solid shapes behind it only")
			end
		end
	end
	for _, e in st.drops do
		if M.mode(e.blend) and backdrop ~= "solid" then
			approx("shadow blend mode resolved against the background colour")
		end
	end
	for _, e in st.inners do
		if M.mode(e.blend) then
			approx("inner shadow blend mode resolved against the fill colour")
		end
	end
	if #st.inners > 0 and not it.shape then
		approx("inner shadow needs a shape")
	end
	if it.t == "text" and it.mk then
		approx("text is clipped by the mask's bounding box only")
	end
	return { level = level, why = why }
end

-- CSS for HTML export ------------------------------------------------------------

local function px(v: number): string
	local r = math.floor(v * 100 + 0.5) / 100
	if r == math.floor(r) then
		return tostring(math.floor(r)) .. "px"
	end
	return tostring(r) .. "px"
end

local function css_color(hex: string?): string
	local c = M.rgba(hex or "#000000") or { r = 0, g = 0, b = 0, a = 1 }
	if c.a >= 0.999 then
		return string.format("#%02x%02x%02x", b255(c.r), b255(c.g), b255(c.b))
	end
	return string.format("rgba(%d, %d, %d, %s)", b255(c.r), b255(c.g), b255(c.b), tostring(math.floor(c.a * 1000 + 0.5) / 1000))
end
M.css_color = css_color

local CSS_BLEND = {
	darken = "darken", multiply = "multiply", colorBurn = "color-burn", lighten = "lighten", screen = "screen",
	colorDodge = "color-dodge", plus = "plus-lighter", overlay = "overlay", softLight = "soft-light",
	hardLight = "hard-light", difference = "difference", exclusion = "exclusion", hue = "hue",
	saturation = "saturation", color = "color", luminosity = "luminosity",
}
M.CSS_BLEND = CSS_BLEND

-- `box-shadow` for the item's shadows in the format's order (CSS lists the topmost
-- first: the reference editor draws later shadows over earlier ones). Inner shadows go over
-- the fill and drop shadows under it in both.
function M.box_shadow(fx: { any }?): string?
	local st = M.stack(fx)
	local out = {}
	for k = #st.inners, 1, -1 do
		local e = st.inners[k]
		table.insert(out, `inset {px(e.x or 0)} {px(e.y or 0)} {px(e.blur or 0)} {px(e.spread or 0)} {css_color(e.color)}`)
	end
	for k = #st.drops, 1, -1 do
		local e = st.drops[k]
		table.insert(out, `{px(e.x or 0)} {px(e.y or 0)} {px(e.blur or 0)} {px(e.spread or 0)} {css_color(e.color)}`)
	end
	return if #out > 0 then table.concat(out, ", ") else nil
end

-- `filter: drop-shadow(...)` for a silhouette that is not the box (a frame
-- with no fill of its own, a path). No spread or inset in CSS filters.
function M.drop_filter(fx: { any }?): { string }
	local st = M.stack(fx)
	local out = {}
	for _, e in st.drops do
		table.insert(out, `drop-shadow({px(e.x or 0)} {px(e.y or 0)} {px((e.blur or 0) / 2)} {css_color(e.color)})`)
	end
	return out
end

-- A mask's clip, as `clip-path` in the target item's own box (both boxes in
-- one space). Rectangles and ellipses exactly; other shapes by their box.
function M.clip_css(mask: any, target: any): string?
	if type(mask) ~= "table" or not mask.box or not target.box then
		return nil
	end
	local mb, tb = mask.box, target.box
	local x, y = mb.x - tb.x, mb.y - tb.y
	local sh = mask.shape
	if sh and sh.k == "ellipse" and (sh.sweep or 360) >= 360 and (sh.inner or 0) <= 0 then
		return `ellipse({px(mb.w / 2)} {px(mb.h / 2)} at {px(x + mb.w / 2)} {px(y + mb.h / 2)})`
	end
	local top, left = y, x
	local right, bottom = tb.w - (x + mb.w), tb.h - (y + mb.h)
	local round = ""
	if sh and sh.k == "rect" and sh.r and ((sh.r[1] or 0) > 0 or (sh.r[2] or 0) > 0 or (sh.r[3] or 0) > 0 or (sh.r[4] or 0) > 0) then
		round = ` round {px(sh.r[1] or 0)} {px(sh.r[2] or 0)} {px(sh.r[3] or 0)} {px(sh.r[4] or 0)}`
	end
	return `inset({px(top)} {px(right)} {px(bottom)} {px(left)}{round})`
end

-- Every CSS declaration lane 10 owns for one item, as { property, value }
-- pairs in order. `has_box` false: the element's box is not its silhouette
-- (a frame without its own fill, a path drawn by SVG), so drop shadows go to
-- `filter`.
function M.css(it: any, has_box: boolean?): { { string } }
	local out: { { string } } = {}
	local filters = {}
	local st = M.stack(it.fx)
	if has_box == false then
		for _, f in M.drop_filter(it.fx) do
			table.insert(filters, f)
		end
	else
		local bs = M.box_shadow(it.fx)
		if bs then
			table.insert(out, { "box-shadow", bs })
		end
	end
	if st.blur then
		table.insert(filters, `blur({px(st.blur / 2)})`)
	end
	if #filters > 0 then
		table.insert(out, { "filter", table.concat(filters, " ") })
	end
	if st.bgblur then
		table.insert(out, { "-webkit-backdrop-filter", `blur({px(st.bgblur / 2)})` })
		table.insert(out, { "backdrop-filter", `blur({px(st.bgblur / 2)})` })
	end
	-- One blended paint on a leaf: the element blends with what is behind it.
	-- Several paints: each blends with the ones under it (background-blend-mode).
	local fill = it.fill or {}
	if #fill == 1 and M.mode(fill[1].blend) and (it.n or 0) == 0 then
		local blend_css: string = CSS_BLEND[M.mode(fill[1].blend) :: string]
		table.insert(out, { "mix-blend-mode", blend_css })
	elseif #fill > 1 then
		local modes, any = {}, false
		for k = #fill, 1, -1 do
			local m = M.mode(fill[k].blend)
			any = any or m ~= nil
			table.insert(modes, if m then CSS_BLEND[m] else "normal")
		end
		if any then
			table.insert(out, { "background-blend-mode", table.concat(modes, ", ") })
		end
	end
	if (it.op or 1) < 1 and (it.n or 0) > 0 then
		table.insert(out, { "isolation", "isolate" })
	end
	if it.mask then
		table.insert(out, { "visibility", "hidden" })
	end
	if type(it.mclip) == "table" then
		local clip = M.clip_css(it.mclip, it)
		if clip then
			table.insert(out, { "clip-path", clip })
		end
	end
	return out
end

-- SVG for vector export -----------------------------------------------------------

local function num(v: number): string
	local r = math.floor(v * 1000 + 0.5) / 1000
	if r == math.floor(r) then
		return tostring(math.floor(r))
	end
	return tostring(r)
end

local function svg_rgb(hex: string?): (string, string)
	local c = M.rgba(hex or "#000000") or { r = 0, g = 0, b = 0, a = 1 }
	return string.format("#%02x%02x%02x", b255(c.r), b255(c.g), b255(c.b)), num(c.a)
end

-- An SVG `<filter>` drawing the item's effects in the format's order: drop shadows
-- (knocked out under the shape), the shape, inner shadows. Returns the
-- defs markup and the attribute to put on the item, or nil without effects.
-- (`mix-blend-mode` of a shadow has no SVG primitive inside one filter:
-- feBlend is used, which covers the separable and HSL modes.)
function M.svg_filter(it: any, id: string): (string?, string?)
	local st = M.stack(it.fx)
	if #st.drops == 0 and #st.inners == 0 and not st.blur then
		return nil, nil
	end
	local parts = {}
	local merged = {}
	for k, e in st.drops do
		local rgb, a = svg_rgb(e.color)
		local name = `d{k}`
		local src = "SourceAlpha"
		if (e.spread or 0) > 0 then
			table.insert(parts, `<feMorphology in="SourceAlpha" operator="dilate" radius="{num(e.spread)}" result="{name}s"/>`)
			src = name .. "s"
		elseif (e.spread or 0) < 0 then
			table.insert(parts, `<feMorphology in="SourceAlpha" operator="erode" radius="{num(-e.spread)}" result="{name}s"/>`)
			src = name .. "s"
		end
		table.insert(parts, `<feGaussianBlur in="{src}" stdDeviation="{num((e.blur or 0) / 2)}" result="{name}b"/>`)
		table.insert(parts, `<feOffset in="{name}b" dx="{num(e.x or 0)}" dy="{num(e.y or 0)}" result="{name}o"/>`)
		table.insert(parts, `<feFlood flood-color="{rgb}" flood-opacity="{a}"/>`)
		table.insert(parts, `<feComposite in2="{name}o" operator="in" result="{name}c"/>`)
		-- (the file format: the shadow is knocked out under a translucent silhouette)
		table.insert(parts, `<feComposite in="{name}c" in2="SourceAlpha" operator="out" result="{name}"/>`)
		table.insert(merged, name)
	end
	table.insert(merged, "SourceGraphic")
	for k, e in st.inners do
		local rgb, a = svg_rgb(e.color)
		local name = `i{k}`
		table.insert(parts, `<feComponentTransfer in="SourceAlpha" result="{name}n"><feFuncA type="table" tableValues="1 0"/></feComponentTransfer>`)
		local src = name .. "n"
		if (e.spread or 0) > 0 then
			table.insert(parts, `<feMorphology in="{src}" operator="dilate" radius="{num(e.spread)}" result="{name}s"/>`)
			src = name .. "s"
		end
		table.insert(parts, `<feGaussianBlur in="{src}" stdDeviation="{num((e.blur or 0) / 2)}" result="{name}b"/>`)
		table.insert(parts, `<feOffset in="{name}b" dx="{num(e.x or 0)}" dy="{num(e.y or 0)}" result="{name}o"/>`)
		table.insert(parts, `<feFlood flood-color="{rgb}" flood-opacity="{a}"/>`)
		table.insert(parts, `<feComposite in2="{name}o" operator="in" result="{name}c"/>`)
		table.insert(parts, `<feComposite in="{name}c" in2="SourceAlpha" operator="in" result="{name}"/>`)
		table.insert(merged, name)
	end
	local merge = { "<feMerge result=\"all\">" }
	for _, n in merged do
		table.insert(merge, `<feMergeNode in="{n}"/>`)
	end
	table.insert(merge, "</feMerge>")
	table.insert(parts, table.concat(merge))
	if st.blur then
		table.insert(parts, `<feGaussianBlur in="all" stdDeviation="{num(st.blur / 2)}"/>`)
	end
	local pad = M.reach(it.fx) + 4
	local w, h = math.max(1, it.box.w), math.max(1, it.box.h)
	local fx, fy = -pad / w, -pad / h
	local defs = `<filter id="{id}" x="{num(fx * 100)}%" y="{num(fy * 100)}%" width="{num((1 - 2 * fx) * 100)}%" height="{num((1 - 2 * fy) * 100)}%" color-interpolation-filters="sRGB">`
		.. table.concat(parts) .. "</filter>"
	return defs, `filter="url(#{id})"`
end

-- Backdrops ---------------------------------------------------------------------

local function meets(a: any, b: any): boolean
	return a.x < b.x + b.w and b.x < a.x + a.w and a.y < b.y + b.h and b.y < a.y + a.h
end
M.meets = meets

local function contains(a: any, b: any): boolean
	return a.x <= b.x and a.y <= b.y and a.x + a.w >= b.x + b.w and a.y + a.h >= b.y + b.h
end
M.contains = contains

-- Earlier painted items whose box meets item i's (`bounds_of(it)` gives the
-- box in one space for all), in paint order, at most `cap`.
function M.overlaps(nodes: { any }, i: number, bounds_of: (any) -> any, cap: number?): { number }
	local out = {}
	local me = bounds_of(nodes[i])
	if not me then
		return out
	end
	local limit = cap or 64
	-- (from the nearest backwards, then put back in paint order)
	for j = i - 1, 1, -1 do
		local o = nodes[j]
		local b = o and bounds_of(o)
		if b and not o.hidden and meets(b, me) then
			table.insert(out, 1, j)
			if #out >= limit then
				break
			end
		end
	end
	return out
end

return M
