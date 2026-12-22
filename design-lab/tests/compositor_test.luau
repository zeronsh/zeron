--!nonstrict
-- Lane 10 compositor: blend math, effect stacks, CSS/SVG mapping, and pixel
-- tests of the patched tab/draw.luau (through tab/fx.luau) against a true
-- layered reference compositor (tests/compositor_raster.luau).
--   luau design-lab/tests/compositor_test.luau -a "$(cat patched/tab/draw.luau)" \
--       "$(cat patched/tab/speed.luau)" "$(cat baseline/tab/draw.luau)" "$(cat overlay/tab/fx.luau)"
-- (design-lab/tests/p10_compositor_test.py patches a scratch copy and runs it.)
local DRAW_SRC, SPEED_SRC, BASE_SRC, FX_SRC = ...
local C = require("../overlay/engine/composite")
local R = require("./compositor_raster")
R.C = C
-- A host whose renderers draw every layer operation (render-native.md).
local ALL = { version = 1, layer = true, blend = true, blur = true, backdrop = true, mask = true }

local failures, passed = 0, 0
local function test(name: string, f: () -> ())
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function near(a, b, tol, what)
	if type(a) ~= "number" or math.abs(a - b) > tol then
		error(`{what or "value"}: expected ~{tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v, what)
	if not v then
		error(what or "expected true", 2)
	end
end

-- ── blend math ───────────────────────────────────────────────────────────

test("aliases follow the format's k8", function()
	eq(C.mode("light"), "lighten")
	eq(C.mode("linearBurn"), "multiply")
	eq(C.mode("linearDodge"), "plus")
	eq(C.mode("normal"), nil)
	eq(C.mode("bogus"), nil)
	eq(C.mode(nil), nil)
	eq(#C.MODES, 17, "canonical modes")
	for _, m in C.MODES do
		ok(C.LABELS[m] and C.DESIGN_FILE[m], "label and the file format name for " .. m)
		eq(C.mode(C.DESIGN_FILE[m]), if m == "normal" then nil else m, "round trip " .. m)
	end
end)

test("W3C separable formulas", function()
	local b = { r = 0.2, g = 0.5, b = 0.8, a = 1 }
	local s = { r = 0.6, g = 0.3, b = 0.9, a = 1 }
	near(C.blend(b, s, "multiply").r, 0.12, 1e-9, "multiply")
	near(C.blend(b, s, "screen").r, 0.2 + 0.6 - 0.12, 1e-9, "screen")
	near(C.blend(b, s, "darken").g, 0.3, 1e-9, "darken")
	near(C.blend(b, s, "lighten").g, 0.5, 1e-9, "lighten")
	near(C.blend(b, s, "difference").r, 0.4, 1e-9, "difference")
	near(C.blend(b, s, "exclusion").r, 0.2 + 0.6 - 2 * 0.12, 1e-9, "exclusion")
	near(C.blend(b, s, "overlay").r, 2 * 0.2 * 0.6, 1e-9, "overlay (dark backdrop)")
	near(C.blend(b, s, "hardLight").g, 2 * 0.3 * 0.5, 1e-9, "hard light (dark source)")
	near(C.blend(b, s, "colorDodge").r, math.min(1, 0.2 / 0.4), 1e-9, "dodge")
	near(C.blend(b, s, "colorBurn").r, 1 - math.min(1, 0.8 / 0.6), 1e-9, "burn")
	near(C.blend(b, s, "softLight").g, 0.5 - (1 - 0.6) * 0.5 * 0.5, 1e-9, "soft light")
	eq(C.blend({ r = 0, g = 0, b = 0, a = 1 }, s, "colorDodge").r, 0, "dodge of black")
	eq(C.blend({ r = 1, g = 1, b = 1, a = 1 }, s, "colorBurn").r, 1, "burn of white")
end)

test("non-separable modes keep luminosity / hue as specified", function()
	local b = { r = 0.9, g = 0.2, b = 0.1, a = 1 }
	local s = { r = 0.1, g = 0.3, b = 0.9, a = 1 }
	local function lum(c)
		return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b
	end
	near(lum(C.blend(b, s, "color")), lum(b), 1e-6, "color keeps backdrop lum")
	near(lum(C.blend(b, s, "hue")), lum(b), 1e-6, "hue keeps backdrop lum")
	near(lum(C.blend(b, s, "luminosity")), lum(s), 1e-6, "luminosity takes source lum")
	local sat = C.blend(b, s, "saturation")
	near(lum(sat), lum(b), 1e-6, "saturation keeps backdrop lum")
	for _, m in { "hue", "saturation", "color", "luminosity" } do
		local x = C.blend(b, s, m)
		for _, ch in { "r", "g", "b" } do
			ok(x[ch] >= -1e-9 and x[ch] <= 1 + 1e-9, m .. " in gamut")
		end
	end
end)

test("mix over a uniform backdrop equals the general formula at any coverage", function()
	local dst = { r = 0.9, g = 0.8, b = 0.2, a = 1 }
	for _, mode in C.MODES do
		local m = C.mode(mode)
		for _, cov in { 1, 0.5, 0.1 } do
			local src = { r = 0.2, g = 0.4, b = 0.7, a = 0.8 * cov }
			local want = C.over(dst, src, m)
			local x = C.mix_rgba(dst, { r = 0.2, g = 0.4, b = 0.7, a = 0.8 }, m)
			local got = R.over(dst, { r = x.r, g = x.g, b = x.b, a = x.a * cov })
			if m == "plus" then
				-- (Plus clamps at 1: a source-over colour can only reach it from below)
				ok(got.r <= want.r + 1e-6 and want.r - got.r < 0.05, "plus r @" .. cov)
			else
				near(got.r, want.r, 1e-6, mode .. " r @" .. cov)
				near(got.g, want.g, 1e-6, mode .. " g @" .. cov)
				near(got.b, want.b, 1e-6, mode .. " b @" .. cov)
			end
			near(got.a, want.a, 1e-6, mode .. " alpha @" .. cov)
		end
	end
	eq(C.mix(nil, "#336699ff", "multiply"), "#336699ff", "no backdrop: as is")
	eq(C.mix("#ffffffff", "#336699ff", "multiply"), "#336699ff", "multiply over white")
	eq(C.mix("#000000ff", "#336699ff", "screen"), "#336699ff", "screen over black")
end)

test("effect stack: order, disabled, blur sums", function()
	local st = C.stack({
		{ k = "shadow", x = 0, y = 2, blur = 4, color = "#00000040" },
		{ k = "blur", radius = 3 },
		{ k = "shadow", inner = true, x = 1, y = 1, blur = 2, color = "#ff000080" },
		{ k = "shadow", x = 0, y = 8, blur = 16, color = "#00000020" },
		{ k = "bgblur", radius = 6 },
		{ k = "blur", radius = 4 },
		{ k = "shadow", x = 0, y = 0, blur = 2, color = "#00000000" },
		{ k = "shadow", x = 0, y = 0, blur = 2, color = "#000000ff", enabled = false },
	})
	eq(#st.drops, 2, "drops")
	eq(st.drops[2].y, 8, "drop order kept")
	eq(#st.inners, 1, "inners")
	near(st.blur, 5, 1e-9, "blurs add as Gaussians")
	near(st.bgblur, 6, 1e-9, "background blur")
	ok(C.stack(nil).blur == nil, "empty")
	ok(C.reach({ { k = "shadow", x = 3, y = -5, blur = 10, spread = 2 } }) >= 20, "reach")
end)

test("CSS mapping: the file format order, inset, filters, blend, mask clip", function()
	local fx = {
		{ k = "shadow", x = 0, y = 2, blur = 4, spread = 0, color = "#00000040" },
		{ k = "shadow", x = 0, y = 8, blur = 16, spread = 1, color = "#ff000080" },
		{ k = "shadow", inner = true, x = 1, y = 1, blur = 2, spread = 0, color = "#ffffff" },
	}
	local bs = C.box_shadow(fx) :: string
	ok(string.find(bs, "^inset 1px 1px 2px 0px #ffffff, 0px 8px 16px 1px rgba%(255, 0, 0, 0.502%), 0px 2px 4px 0px rgba%(0, 0, 0, 0.251%)$") ~= nil, "box-shadow " .. bs)
	local decl = {}
	for _, kv in C.css({ box = { x = 0, y = 0, w = 10, h = 10 }, fx = { { k = "blur", radius = 6 }, { k = "bgblur", radius = 10 } }, fill = { { k = "solid", color = "#ff0000", blend = "light" } } }) do
		decl[kv[1]] = kv[2]
	end
	eq(decl.filter, "blur(3px)", "layer blur sigma")
	eq(decl["backdrop-filter"], "blur(5px)", "backdrop sigma")
	eq(decl["mix-blend-mode"], "lighten", "the file format light is lighten")
	decl = {}
	for _, kv in C.css({ box = { x = 0, y = 0, w = 10, h = 10 }, fill = { { k = "solid", color = "#ff0000" }, { k = "solid", color = "#00ff00", blend = "multiply" } } }) do
		decl[kv[1]] = kv[2]
	end
	eq(decl["background-blend-mode"], "multiply, normal", "per paint, top layer first")
	local clip = C.clip_css({ box = { x = 10, y = 20, w = 30, h = 40 }, shape = { k = "ellipse" } }, { box = { x = 0, y = 0, w = 100, h = 100 } })
	eq(clip, "ellipse(15px 20px at 25px 40px)", "ellipse mask")
	clip = C.clip_css({ box = { x = 10, y = 20, w = 30, h = 40 }, shape = { k = "rect", r = { 4, 4, 4, 4 } } }, { box = { x = 5, y = 5, w = 50, h = 60 } })
	eq(clip, "inset(15px 15px 5px 5px round 4px 4px 4px 4px)", "rounded mask")
	local filters = C.drop_filter(fx)
	eq(#filters, 2, "drop-shadow filters (inner left out)")
	eq(filters[1], "drop-shadow(0px 2px 2px rgba(0, 0, 0, 0.251))", "filter sigma")
end)

test("SVG filter: knock-out, inner, blur", function()
	local defs, attr = C.svg_filter({ box = { x = 0, y = 0, w = 40, h = 20 }, fx = {
		{ k = "shadow", x = 0, y = 4, blur = 8, spread = 2, color = "#00000040" },
		{ k = "shadow", inner = true, x = 0, y = 1, blur = 2, color = "#ffffff80" },
		{ k = "blur", radius = 4 },
	} }, "fx1")
	ok(defs and attr == 'filter="url(#fx1)"', "attr")
	ok(string.find(defs :: string, 'operator="out"', 1, true), "drop shadow knocked out")
	ok(string.find(defs :: string, 'operator="dilate" radius="2"', 1, true), "spread")
	ok(string.find(defs :: string, 'stdDeviation="4"', 1, true), "shadow sigma = blur/2")
	ok(string.find(defs :: string, 'tableValues="1 0"', 1, true), "inner from inverted alpha")
	ok(string.find(defs :: string, '<feGaussianBlur in="all" stdDeviation="2"/>', 1, true), "layer blur last")
	eq(C.svg_filter({ box = { x = 0, y = 0, w = 1, h = 1 } }, "x"), nil, "no effects")
end)

test("support detection", function()
	eq(C.support({ fx = { { k = "shader" } } }).level, "raster", "shader effect")
	eq(C.support({ shape = { k = "rect" }, fill = { { k = "solid", color = "#fff" } }, fx = { { k = "shadow", color = "#000" } } }).level, "exact")
	local s = C.support({ t = "text", fx = { { k = "blur", radius = 2 } } })
	eq(s.level, "approx", "blurred text")
	eq(C.support({ fill = { { k = "solid", color = "#f00", blend = "multiply" } } }, { backdrop = "solid" }).level, "exact", "blend over solid")
	eq(C.support({ fill = { { k = "image", blend = "multiply" } } }).level, "approx", "blend on image")
end)

-- ── draw.luau through the software canvas ─────────────────────────────────

local function load_draw(src: string, fx_src: string?): any
	local speed = nil
	local fx = nil
	local env
	env = setmetatable({
		ui = R.ui,
		require = function(path: string): any
			if path == "./speed" then
				if not speed then
					local sc = assert(loadstring(assert(SPEED_SRC, "speed source"), "=tab/speed.luau"))
					setfenv(sc, env)
					speed = sc()
				end
				return speed
			end
			if path == "./fx" then
				if not fx then
					local fc = assert(loadstring(assert(fx_src, "fx source"), "=tab/fx.luau"))
					setfenv(fc, setmetatable({
						ui = R.ui,
						require = function(p2: string): any
							assert(p2 == "../engine/composite", "fx requires " .. p2)
							return C
						end,
					}, { __index = getfenv(1) }))
					fx = fc()
				end
				return fx
			end
			if path == "./streaming" then
				return setmetatable({ queue = function()
					return function() end
				end }, { __index = function()
					return function() end
				end })
			end
			assert(path == "./motion", "draw.luau requires " .. path)
			return setmetatable({ frame = function() end, on_board = function()
				return false
			end }, { __index = function()
				return function() end
			end })
		end,
	}, { __index = getfenv(1) })
	local chunk = assert(loadstring(src, "=tab/draw.luau"))
	setfenv(chunk, env)
	return chunk()
end

local function solid(color: string, blend: string?)
	return { k = "solid", color = color, blend = blend }
end
local function rect(id, x, y, w, h, fill, extra)
	local it = { id = id, t = "rectangle", box = { x = x, y = y, w = w, h = h }, shape = { k = "rect", r = { 0, 0, 0, 0 } }, fill = fill }
	for k, v in extra or {} do
		it[k] = v
	end
	return it
end
local function oval(id, x, y, w, h, fill, extra)
	local it = { id = id, t = "ellipse", box = { x = x, y = y, w = w, h = h }, shape = { k = "ellipse" }, fill = fill }
	for k, v in extra or {} do
		it[k] = v
	end
	return it
end
-- A white screen holding `kids` (flat items with their own `n`).
local function screen(kids: { any }, extra: any?)
	local nodes = { rect("screen", 0, 0, 48, 48, { solid("#ffffffff") }, extra) }
	for _, k in kids do
		table.insert(nodes, k)
	end
	nodes[1].n = #kids
	return { nodes = nodes, v = 1 }
end

local W, H = 48, 48
local NEW, OLD = nil, nil
if type(DRAW_SRC) == "string" and #DRAW_SRC > 0 then
	local okn, d = pcall(load_draw, DRAW_SRC, FX_SRC)
	if okn then
		NEW = d
	else
		failures += 1
		print("FAIL patched draw.luau did not load: " .. tostring(d))
	end
end
if type(BASE_SRC) == "string" and #BASE_SRC > 0 then
	local oko, d = pcall(load_draw, BASE_SRC, FX_SRC)
	if oko then
		OLD = d
	else
		print("note: baseline draw.luau did not load: " .. tostring(d))
	end
end

local evidence = {}
local NATIVE = {}
local function render(Draw, root, features, marks)
	local c = R.canvas(W, H, features, marks)
	Draw.draw_root(c, root)
	eq(c:depth(), 0, "clips balanced")
	if features then
		eq(c:layer_depth(), 0, "layers balanced")
	end
	return c
end

-- Draw a fixture both ways and compare with the reference.
-- `native_tol`: {max, mean} for the layered path where it differs from the
-- reference by design (antialiased edges only); else the same tolerances.
local function pixel(name: string, root: any, max_tol: number, mean_tol: number, native_tol: { number }?)
	test("pixels: " .. name, function()
		assert(NEW, "patched draw.luau")
		if NEW.fx then
			NEW.fx.reset()
		end
		local ref = R.reference(root.nodes, W, H, C)
		local c = render(NEW, root)
		local worst, mean, at = R.diff(c.img, ref)
		local before = "n/a"
		if OLD then
			local o = render(OLD, root)
			local bw, bm = R.diff(o.img, ref)
			before = string.format("%.1f/%.2f", bw, bm)
		end
		-- The native path: the same scene through layers, as 31/32 draw them.
		NEW.fx.reset()
		local nc = render(NEW, root, ALL)
		local nw, nm, nat = R.diff(nc.img, ref)
		local layers = 0
		for _, op in nc.ops do
			if op == "layer" then
				layers += 1
			end
		end
		table.insert(evidence, string.format("%-34s max %5.1f mean %5.2f  native %5.1f/%4.2f (%d layers)  (baseline %s)  ops %d",
			name, worst, mean, nw, nm, layers, before, #c.ops))
		NATIVE[name] = { max = nw, mean = nm, layers = layers }
		if worst > max_tol or mean > mean_tol then
			error(string.format("max %.1f mean %.2f at pixel %d (%d,%d): got %s want %s", worst, mean, at,
				(at - 1) % W, (at - 1) // W, R.at(c.img, (at - 1) % W, (at - 1) // W), R.at(ref, (at - 1) % W, (at - 1) // W)))
		end
		local nmax, nmean = max_tol, mean_tol
		if native_tol then
			nmax, nmean = native_tol[1], native_tol[2]
		end
		if nw > nmax or nm > nmean then
			error(string.format("native: max %.1f mean %.2f at (%d,%d): got %s want %s", nw, nm,
				(nat - 1) % W, (nat - 1) // W, R.at(nc.img, (nat - 1) % W, (nat - 1) // W), R.at(ref, (nat - 1) % W, (nat - 1) // W)))
		end
	end)
end

pixel("drop shadow, opaque", screen({ rect("a", 12, 10, 20, 16, { solid("#3366ccff") }, { fx = { { k = "shadow", x = 2, y = 4, blur = 6, spread = 1, color = "#00000066" } } }) }), 8, 0.4)
pixel("drop shadow knocked out (translucent)", screen({ rect("a", 12, 10, 20, 16, { solid("#3366cc66") }, { fx = { { k = "shadow", x = 3, y = 3, blur = 4, color = "#000000aa" } } }) }), 8, 0.4)
pixel("drop shadow under opacity 0.5", screen({ rect("a", 12, 10, 20, 16, { solid("#3366ccff") }, { op = 0.5, fx = { { k = "shadow", x = 3, y = 3, blur = 4, color = "#000000aa" } } }) }), 8, 0.4)
pixel("two drop shadows in order", screen({ oval("a", 10, 8, 24, 24, { solid("#ffcc00ff") }, { fx = {
	{ k = "shadow", x = 0, y = 2, blur = 2, color = "#ff000099" },
	{ k = "shadow", x = 4, y = 6, blur = 8, color = "#0000ff66" },
} }) }), 8, 0.4)
pixel("inner shadow", screen({ rect("a", 8, 8, 32, 28, { solid("#e0e0e0ff") }, { shape = { k = "rect", r = { 6, 6, 6, 6 } }, fx = { { k = "shadow", inner = true, x = 2, y = 3, blur = 4, color = "#00000099" } } }) }), 10, 0.5)
pixel("inner shadow with spread", screen({ oval("a", 8, 8, 32, 28, { solid("#88ccffff") }, { fx = { { k = "shadow", inner = true, x = 0, y = 0, blur = 2, spread = 3, color = "#003366cc" } } }) }), 12, 0.6)
pixel("inner + drop, ordered", screen({ rect("a", 10, 10, 26, 20, { solid("#ffffffff") }, { fx = {
	{ k = "shadow", x = 0, y = 3, blur = 6, color = "#00000055" },
	{ k = "shadow", inner = true, x = 0, y = -2, blur = 3, color = "#ff000088" },
} }) }), 10, 0.5)
pixel("layer blur, solid ellipse", screen({ oval("a", 12, 12, 24, 20, { solid("#cc3366ff") }, { fx = { { k = "blur", radius = 6 } } }) }), 6, 0.3)
pixel("multiply, overlapping circles", screen({
	oval("c", 4, 6, 26, 26, { solid("#00ffffff", "multiply") }),
	oval("m", 18, 6, 26, 26, { solid("#ff00ffff", "multiply") }),
	oval("y", 11, 18, 26, 26, { solid("#ffff00ff", "multiply") }),
}), 70, 0.7) -- (antialias seams where two clipped regions meet: zgx draws coverage by source-over)
for _, mode in C.MODES do
	if mode ~= "normal" then
		pixel("blend " .. mode, screen({
			rect("b", 6, 6, 22, 30, { solid("#cc4422ff") }),
			oval("s", 16, 12, 26, 26, { solid("#3388ddcc", C.DESIGN_FILE[mode]) }),
		}), 14, 0.4)
	end
end
pixel("gradient multiply over solid", screen({
	rect("b", 0, 20, 48, 28, { solid("#ffcc66ff") }),
	rect("g", 6, 6, 36, 36, { { k = "linear", rot = 90, stops = { { pos = 0, color = "#ff0000ff" }, { pos = 1, color = "#0000ffff" } }, blend = "multiply" } }),
}), 24, 1.5)
pixel("shadow multiply over colour", screen({
	rect("b", 0, 0, 48, 48, { solid("#44aa66ff") }),
	rect("a", 12, 10, 20, 16, { solid("#ffffffff") }, { fx = { { k = "shadow", x = 4, y = 4, blur = 6, color = "#ff0000cc", blend = "multiply" } } }),
}), 8, 0.4)
do
	local g = rect("g", 6, 6, 36, 36, nil, { op = 0.5, n = 2 })
	g.fill = nil
	pixel("opacity group isolates", screen({ g,
		rect("a", 8, 8, 20, 20, { solid("#ff0000ff") }),
		oval("b", 16, 16, 22, 22, { solid("#0000ffff") }),
	}), 20, 0.2)
	local g2 = rect("g", 6, 6, 36, 36, { solid("#00aa00ff") }, { op = 0.6, n = 1 })
	pixel("opacity group own fill under child", screen({ g2,
		rect("a", 14, 14, 20, 20, { solid("#ff0000ff") }),
	}), 10, 0.4)
end
do
	local f = rect("f", 8, 8, 32, 32, nil, { n = 2, fx = { { k = "shadow", x = 3, y = 3, blur = 4, color = "#00000099" } } })
	f.fill = nil
	pixel("frame without fill: union shadow", screen({ f,
		rect("a", 10, 10, 14, 14, { solid("#ff8800ff") }),
		oval("b", 20, 18, 16, 16, { solid("#0088ffff") }),
	}), 10, 0.5)
end
pixel("sibling mask", screen({
	oval("m", 8, 8, 32, 32, { solid("#000000ff") }, { mask = true }),
	rect("a", 4, 4, 24, 40, { solid("#ff0000ff") }, { mk = "m" }),
	rect("b", 24, 4, 20, 40, { solid("#0000ffff") }, { mk = "m" }),
}), 8, 0.3, { 64, 0.1 })
-- (native: the mask is one alpha mask over the siblings' layer, so where the
-- ellipse's antialiased edge crosses the red/blue seam the blue covers the red
-- before masking; the reference, like a clip per sibling, lets the red show
-- through by coverage x (1 - coverage) there: one pixel, mean 0.05)
pixel("background blur over solid shapes", screen({
	oval("x", 4, 4, 18, 18, { solid("#ff2200ff") }),
	rect("y", 26, 20, 16, 22, { solid("#0044ffff") }),
	rect("glass", 10, 10, 28, 26, { solid("#ffffff55") }, { fx = { { k = "bgblur", radius = 8 } } }),
}), 14, 0.8)
pixel("no effects: unchanged path", screen({
	rect("a", 4, 4, 20, 20, { solid("#123456ff") }),
	oval("b", 20, 20, 20, 20, { solid("#abcdefff") }),
}), 3, 0.1)


-- ── native layers: routing, partial support, text order ───────────────────

local function text_item(id, x, y, color, extra)
	local it = { id = id, t = "text", box = { x = x, y = y, w = 6, h = 4 }, text = { s = "Ab", size = 4 }, fill = { solid(color) } }
	for k, v in extra or {} do
		it[k] = v
	end
	return it
end

local function index_of(ops, name, from)
	for k = from or 1, #ops do
		if ops[k] == name then
			return k
		end
	end
	return nil
end

local function px_at(img, x, y)
	return img.px[y * W + x + 1]
end

local function close_rgb(p, r, g, b, tol, what)
	local ok_ = math.abs(p.r * p.a + (1 - p.a) - r) <= tol and math.abs(p.g * p.a + (1 - p.a) - g) <= tol
		and math.abs(p.b * p.a + (1 - p.a) - b) <= tol
	if not ok_ then
		error(string.format("%s: got %.3f %.3f %.3f (a %.3f), want %.3f %.3f %.3f", what, p.r, p.g, p.b, p.a, r, g, b))
	end
end

test("native: the hard cases (multiply seams, isolation) are exact through layers", function()
	for _, name in { "multiply, overlapping circles", "opacity group isolates", "layer blur, solid ellipse", "opacity group own fill under child" } do
		local n = NATIVE[name]
		ok(n ~= nil, "native result for " .. name)
		ok(n.layers > 0, name .. " used layers")
		ok(n.max <= 3, string.format("%s native max %.1f <= 3", name, n.max))
	end
	ok(NATIVE["no effects: unchanged path"].layers == 0, "no layers without effects")
	ok(NATIVE["sibling mask"].mean <= 0.1, "sibling mask: edge pixels only")
end)

test("native: features off or missing keep the emulation, op for op", function()
	assert(NEW and NEW.fx, "fx")
	local root = screen({
		rect("a", 6, 6, 22, 30, { solid("#cc4422ff") }),
		oval("s", 16, 12, 26, 26, { solid("#3388ddcc", "multiply") }, { op = 0.5, fx = { { k = "blur", radius = 4 } } }),
	})
	NEW.fx.reset()
	local plain = render(NEW, root)
	-- A host with the API but nothing registered (the no-op arms): version 1, all false.
	NEW.fx.reset()
	local none = render(NEW, root, { version = 1, layer = false, blend = false, blur = false, backdrop = false, mask = false })
	eq(table.concat(none.ops, ","), table.concat(plain.ops, ","), "same ops as without features")
	ok(index_of(none.ops, "layer") == nil, "no layer commands")
	local w = R.diff(none.img, plain.img)
	eq(w, 0, "same pixels")
	-- A host whose features() errors counts as none.
	NEW.fx.reset()
	local broken = R.canvas(W, H)
	function broken:features()
		error("old host")
	end
	NEW.draw_root(broken, root)
	ok(index_of(broken.ops, "layer") == nil, "an erroring features() emulates")
end)

test("native: each flag routes only its own operation", function()
	assert(NEW and NEW.fx, "fx")
	-- Layers but no blend: the multiply stays emulated, the group opacity is a layer.
	local g = rect("g", 6, 6, 36, 36, nil, { op = 0.5, n = 2 })
	g.fill = nil
	local root = screen({ g,
		rect("a", 8, 8, 20, 20, { solid("#ff0000ff") }),
		oval("b", 16, 16, 22, 22, { solid("#0000ffff", "multiply") }),
	})
	NEW.fx.reset()
	local c = render(NEW, root, { version = 1, layer = true, blend = false, blur = false, backdrop = false, mask = false })
	local layers = 0
	for _, op in c.ops do
		if op == "layer" then
			layers += 1
		end
	end
	eq(layers, 1, "one layer: the group's opacity")
	local ref = R.reference(root.nodes, W, H, C)
	local worst = R.diff(c.img, ref)
	-- (the emulated multiply's antialias seams, as in "multiply, overlapping circles")
	ok(worst <= 80, string.format("emulated multiply inside a native group: max %.1f", worst))
	-- Blend on, blur off: a blurred item keeps the shadow emulation, its paint blends in a layer.
	NEW.fx.reset()
	local b = render(NEW, screen({
		rect("a", 6, 6, 22, 30, { solid("#cc4422ff") }),
		oval("s", 16, 12, 26, 26, { solid("#3388ddcc", "multiply") }),
	}), { version = 1, layer = true, blend = true, blur = false, backdrop = false, mask = false })
	ok(index_of(b.ops, "layer") ~= nil, "blend through a layer")
end)

test("native: text order inside and outside groups", function()
	assert(NEW and NEW.fx, "fx")
	local g = rect("g", 4, 4, 40, 40, nil, { op = 0.5, n = 2 })
	g.fill = nil
	local root = screen({
		text_item("before", 10, 30, "#00ff00ff"),
		g,
		rect("a", 8, 8, 32, 32, { solid("#ff0000ff") }),
		text_item("inside", 12, 12, "#0000ffff"),
		text_item("after", 20, 20, "#000000ff"),
	})
	-- ("after" is the screen's child after the group: the group holds two)
	NEW.fx.reset()
	local c = render(NEW, root, ALL, true)
	local ops = c.ops
	local t1 = index_of(ops, "text")
	local l = index_of(ops, "layer")
	local t2 = index_of(ops, "text", (t1 or 0) + 1)
	local e = index_of(ops, "end_layer")
	local t3 = index_of(ops, "text", (t2 or 0) + 1)
	ok(t1 and l and t2 and e and t3, "all recorded: " .. table.concat(ops, ","))
	ok(t1 < l, "(a) the text before is recorded before the group")
	ok(l < t2 and t2 < e, "(b) the text inside is inside the layer")
	ok(e < t3, "(c) the text after follows the layer")
	-- (b) in pixels: the inside text is opaque blue in the layer, then faded with it.
	close_rgb(px_at(c.img, 13, 13), 0.5, 0.5, 1, 0.02, "inside text fades with its group")
	-- (a) the text before sits under the group's red at half
	close_rgb(px_at(c.img, 11, 31), 0.5, 0.5, 0, 0.02, "before text under the group's half red")
	-- (c) the text after is over everything
	close_rgb(px_at(c.img, 22, 21), 0, 0, 0, 0.02, "after text on top")
	-- The emulation draws the inside text over the half red: not isolated.
	NEW.fx.reset()
	local emu = render(NEW, root, nil, true)
	local p = px_at(emu.img, 13, 13)
	-- (half blue over half red: 0.5 0.25 0.75, where the group's layer gives 0.5 0.5 1)
	ok(p.g * p.a + (1 - p.a) < 0.35, "emulation shows the group's red through the text (the gap the native path closes)")
end)

test("native: a mask cuts text and images exactly", function()
	assert(NEW and NEW.fx, "fx")
	local root = screen({
		oval("m", 8, 8, 32, 32, { solid("#000000ff") }, { mask = true }),
		rect("a", 4, 4, 40, 40, { solid("#ff0000ff") }, { mk = "m" }),
		text_item("t", 9, 9, "#0000ffff", { mk = "m" }),
	})
	NEW.fx.reset()
	local c = render(NEW, root, ALL, true)
	local l, mk, e = index_of(c.ops, "layer"), index_of(c.ops, "mask"), index_of(c.ops, "end_layer")
	ok(l and mk and e and l < mk and mk < e, "layer, then mask, then end: " .. table.concat(c.ops, ","))
	-- (9,9) is inside the ellipse's box but outside the ellipse: nothing shows
	close_rgb(px_at(c.img, 9, 9), 1, 1, 1, 0.02, "text corner outside the ellipse is cut")
	close_rgb(px_at(c.img, 24, 24), 1, 0, 0, 0.02, "inside the mask")
end)

test("native: background blur over text samples real pixels", function()
	assert(NEW and NEW.fx, "fx")
	local root = screen({
		text_item("t", 18, 18, "#000000ff"),
		rect("glass", 10, 10, 28, 26, { solid("#ffffff22") }, { fx = { { k = "bgblur", radius = 8 } } }),
	})
	NEW.fx.reset()
	local c = render(NEW, root, ALL, true)
	ok(index_of(c.ops, "layer") ~= nil, "a backdrop layer")
	local p = px_at(c.img, 20, 19)
	local lum = p.r * p.a + (1 - p.a)
	ok(lum > 0.3 and lum < 0.98, string.format("text blurred behind the glass (%.2f)", lum))
	NEW.fx.reset()
	local emu = render(NEW, root, nil, true)
	local q = px_at(emu.img, 20, 19)
	-- (the emulation paints the backdrop's colour inside the glass: text behind it is lost)
	ok(q.r * q.a + (1 - q.a) > 0.9, "the emulation hides text behind the glass (the gap the native path closes)")
end)

test("native: lane 11 mesh paints are left to mesh_draw, with their map, in both paths", function()
	assert(NEW and NEW.fx, "fx")
	local mesh = { k = "mesh", blend = "multiply", mkey = "mesh:test", op = 1,
		stand = { k = "linear", rot = 90, stops = { { pos = 0, color = "#ff0000ff" }, { pos = 1, color = "#0000ffff" } } } }
	local root = screen({
		rect("b", 0, 0, 48, 48, { solid("#ffcc66ff") }),
		rect("g", 6, 6, 36, 36, { mesh }),
	})
	for _, features in { ALL, false } do
		NEW.fx.reset()
		local c = R.canvas(W, H, features or nil)
		NEW.fx.begin(root)
		-- (fx declines the mesh's fill: draw.luau's draw_fill, lane 11's
		-- mesh_draw.fill, draws it with the item's map and blends it itself)
		local handled = NEW.fx.fill(c, root.nodes[3], { a = 1, b = 0, c = 0, d = 1, e = 6, f = 6 }, 1, 3)
		NEW.fx.finish(c)
		eq(handled, false, "fx leaves the mesh fill to draw.luau (" .. (if features then "native" else "emulated") .. ")")
		ok(index_of(c.ops, "layer") == nil, "no extra blend layer from fx")
		NEW.fx.reset()
		local drawn = render(NEW, root, features or nil)
		ok(index_of(drawn.ops, "layer") == nil, "whole root: no fx layer around the mesh")
	end
	ok(C.support({ fill = { mesh } }).level == "approx", "mesh blend is approximate without layers")
end)

test("fast path: a board without effects plans nothing and adds no clips", function()
	assert(NEW and NEW.fx, "patched draw with fx")
	NEW.fx.reset()
	local root = screen({ rect("a", 4, 4, 20, 20, { solid("#123456ff") }), oval("b", 20, 20, 20, 20, { solid("#abcdefff") }) })
	local c = render(NEW, root)
	eq(NEW.fx.stats.planned, 0, "no plan")
	for _, op in c.ops do
		ok(op ~= "clip", "no clip ops")
	end
	local o = R.canvas(W, H)
	if OLD then
		OLD.draw_root(o, root)
		eq(#o.ops, #c.ops, "same op count as baseline")
	end
end)

test("plans are cached per scene", function()
	assert(NEW and NEW.fx, "patched draw with fx")
	NEW.fx.reset()
	local root = screen({ rect("a", 12, 10, 20, 16, { solid("#3366ccff") }, { fx = { { k = "shadow", x = 2, y = 4, blur = 6, color = "#00000066" } } }) })
	render(NEW, root)
	render(NEW, root)
	eq(NEW.fx.stats.planned, 1, "planned once")
	eq(NEW.fx.stats.begins, 2, "begun twice")
end)

test("orientation helpers", function()
	assert(NEW and NEW.fx, "fx")
	local Fx = NEW.fx
	local cw = { { "M", 0, 0 }, { "L", 10, 0 }, { "L", 10, 10 }, { "L", 0, 10 }, { "Z" } }
	ok(Fx.area(cw) > 0, "clockwise positive (y down)")
	ok(Fx.area(Fx.reversed(cw)) < 0, "reversed negative")
	local curve = { { "M", 0, 0 }, { "C", 5, -5, 10, -5, 10, 0 }, { "Q", 10, 10, 0, 10 }, { "Z" } }
	local back = Fx.reversed(curve)
	eq(back[1][2], 0, "starts at last point x")
	eq(back[1][3], 10, "starts at last point y")
	eq(back[2][1], "Q", "quad first")
	eq(back[3][1], "C", "then cubic")
	eq(back[3][2], 10, "cubic controls swapped")
	eq(back[3][3], -5, "cubic controls swapped y")
end)

test("report and raster detection", function()
	assert(NEW and NEW.fx, "fx")
	local root = screen({
		rect("a", 4, 4, 20, 20, { solid("#123456ff", "multiply") }),
		rect("s", 4, 4, 20, 20, { solid("#123456ff") }, { fx = { { k = "shader" } } }),
	})
	local rep = NEW.fx.report(root)
	eq(#rep, 2, "two items with work")
	eq(rep[1].support.level, "exact", "blend over the white screen")
	eq(rep[2].support.level, "raster", "shader effect")
	local need, why = NEW.fx.raster_needed(root)
	ok(need and why == "shader effect", "raster needed")
end)

print("")
for _, line in evidence do
	print(line)
end
print(string.format("%d passed, %d failed", passed, failures))
if failures > 0 then
	error("compositor tests failed")
end
