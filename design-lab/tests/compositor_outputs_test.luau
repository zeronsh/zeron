--!nonstrict
-- Lane 10 offline end-to-end fixture (run by compositor_outputs_test.py on an
-- assembled plugin with lanes 01, 10, 11, 12 and 15). One document, drawn by
-- the assembled tab/draw.luau through each output path:
--
--   render  the scene the service sends for an agent screenshot or a PNG
--           export, drawn whole (tab/render.luau `draw_root(c, root)`)
--   board   the editor's board (tab/canvas.luau, `draw_root(c, root, false)`
--           with Motion.on_board())
--   play    Simulate's composed frame (engine/sim.luau `Sim.compose`, what
--           Simulate screenshots draw, by Play's rules)
--
-- each on a host without layers (today's binaries: lane 10's emulation) and
-- on one with every layer feature (`c:features()` v1: lanes 31/32's native
-- paths). All pixels here are SIMULATED by tests/compositor_raster.luau's
-- software canvas; which backend a real host used is told by the pixel
-- signatures checked below (`signature`), which differ between the two.
local R = require("./compositor_raster")
local BUNDLE = require("./bundle")
local PPM = (...) == "ppm"
local P = "../design-lab/"
local DesignFile = require(P .. "engine/design_file")
local Resolve = require(P .. "engine/resolve")
local Layout = require(P .. "engine/layout")
local Scene = require(P .. "engine/scene")
local Sim = require(P .. "engine/sim")
local LabShader = require(P .. "engine/lab_shader")
-- (text measured as 0.6 em a character, one line: no shaper offline)
require(P .. "engine/text").use(function(s: string, o: any)
	return #s * (o.size or 12) * 0.6, o.line_height or (o.size or 12) * 1.2
end)

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
		print("ok   " .. what)
	else
		failed += 1
		print("FAIL " .. what)
	end
end

-- ── the window modules, loaded with the test's ui ─────────────────────────────

local BOARD = false
local SHADER_FRAME: any = nil -- lane 15's live frame, once the worker sent one
local SHADER_KEY = "custom/ab12"
-- ui.render_canvas for lane 11's board bitmaps: drawn at once, at the test's
-- scale, kept by token; decode_image gives the bitmap back
local BITMAPS, bn = {}, 0
local canvas: any
local UI = setmetatable({
	render_canvas = function(draw, o)
		local c = canvas(nil)
		draw(c)
		bn += 1
		local tok = "bm" .. bn
		BITMAPS[tok] = { img = c.img, raster = true }
		return { after = function(_, ok)
			ok(tok)
		end }
	end,
	decode_image = function(tok)
		return { after = function(_, ok)
			ok(BITMAPS[tok])
		end }
	end,
}, { __index = R.ui })
local function stub_any(t)
	return setmetatable(t, { __index = function()
		return function() end
	end })
end
local STUB = {
	["tab/motion"] = stub_any({
		frame = function(k)
			-- (lane 15's keys carry a fresh input token each scene: matched by shader)
			return if SHADER_FRAME and type(k) == "string" and string.find(k, SHADER_KEY, 1, true) then SHADER_FRAME else nil
		end,
		on_board = function()
			return BOARD
		end,
	}),
	["tab/streaming"] = stub_any({ queue = function()
		return function() end
	end }),
	["tab/pointer"] = { ui = UI },
}
local loaded = {}
local function resolve(dir: string, rel: string): string
	local parts = if dir == "" then {} else string.split(dir, "/")
	for _, seg in string.split(rel, "/") do
		if seg == ".." then
			table.remove(parts)
		elseif seg ~= "." then
			table.insert(parts, seg)
		end
	end
	return table.concat(parts, "/")
end
local function load(key: string): any
	if STUB[key] then
		return STUB[key]
	end
	if loaded[key] ~= nil then
		return loaded[key]
	end
	local src = BUNDLE[key]
	assert(src, "window module not bundled: " .. key)
	local chunk = assert(loadstring(src, "=" .. key .. ".luau"))
	local dir = string.match(key, "^(.*)/[^/]*$") or ""
	setfenv(chunk, setmetatable({ ui = UI, require = function(p)
		return load(resolve(dir, p))
	end }, { __index = getfenv(1) }))
	local v = chunk()
	loaded[key] = v
	return v
end
local Draw = load("tab/draw")
R.C = load("engine/composite")

local ALL = { version = 1, layer = true, blend = true, blur = true, backdrop = true, mask = true }

-- A picture (lane 12's image paint) as the canvas gets it: one colour.
Draw.images["photo"] = { color = "#3366CC", w = 40, h = 40 }

local W, H = 120, 80
function canvas(features)
	local c = R.canvas(W, H, features, true)
	function c:image(bm, x, y, w, h, opts)
		table.insert(self.ops, "image")
		local op = (type(opts) == "table" and opts.opacity) or 1
		local p = R.ui.path():rect(x, y, w, h)
		if type(bm) == "table" and bm.raster then
			-- (a board bitmap drawn at the test's scale: its own pixels, in place)
			self:fill(p, { kind = "pixels", img = bm.img, op = op })
		else
			local col = if type(bm) == "table" and bm.color then bm.color else "#FF00FF"
			local cc = R.sample(col, 0, 0)
			self:fill(p, string.format("#%02x%02x%02x%02x", math.floor(cc.r * 255), math.floor(cc.g * 255), math.floor(cc.b * 255), math.floor(math.clamp(cc.a * op, 0, 1) * 255)))
		end
		table.remove(self.ops)
	end
	return c
end

-- ── the document (version 2.x) ────────────────────────────────────────────────────

local function screen(id, children, extra)
	local f = { type = "frame", id = id, name = id, x = 0, y = 0, width = W, height = H, fill = "#FFFFFF", layout = "none", children = children }
	for k, v in extra or {} do
		f[k] = v
	end
	return f
end
local function shader_screen(id, rotation)
	return screen(id, {
		{ type = "frame", id = id .. "_g", x = 20, y = 10, width = 80, height = 60, rotation = rotation, opacity = 0.6, layout = "none", fill = "#00FF00", children = {
			{ type = "rectangle", id = id .. "_c", x = 10, y = 10, width = 40, height = 40, fill = { type = "color", color = "#FF0000", blendMode = "multiply" } },
		} },
	})
end
local MESH = { type = "mesh_gradient", columns = 2, rows = 2, blendMode = "multiply",
	colors = { "#FF0000", "#FFFF00", "#00FFFF", "#0000FF" }, points = { { 0, 0 }, { 1, 0 }, { 0, 1 }, { 1, 1 } } }
local DOC = {
	version = "2.26",
	children = {
		-- translucent group: overlapping children and a text, isolated as one
		screen("group", {
			{ type = "frame", id = "g", x = 10, y = 10, width = 100, height = 60, opacity = 0.5, layout = "none", children = {
				{ type = "rectangle", id = "g_red", x = 0, y = 0, width = 60, height = 60, fill = "#FF0000" },
				{ type = "rectangle", id = "g_green", x = 30, y = 0, width = 60, height = 60, fill = "#00FF00" },
				{ type = "text", id = "g_text", x = 50, y = 20, content = "Hi", fontSize = 12, fill = "#0000FF" },
			} },
		}),
		-- rotated mesh (lane 11) multiplied over a grey frame
		screen("mesh", {
			{ type = "rectangle", id = "m", x = 30, y = 10, width = 60, height = 60, rotation = 30, fill = MESH },
		}, { fill = "#808080" }),
		-- image (lane 12) with a layer blur, next to a sharp copy
		screen("image", {
			{ type = "rectangle", id = "img_blur", x = 10, y = 20, width = 40, height = 40,
				fill = { type = "image", url = "img:photo", mode = "fill" }, effect = { type = "blur", radius = 8 } },
			{ type = "rectangle", id = "img_sharp", x = 70, y = 20, width = 40, height = 40,
				fill = { type = "image", url = "img:photo", mode = "fill" } },
		}),
		-- a mask over its later siblings, one of them a text
		screen("mask", {
			{ type = "ellipse", id = "mk", x = 20, y = 10, width = 60, height = 60, fill = "#000000" },
			{ type = "rectangle", id = "mk_red", x = 0, y = 0, width = 120, height = 80, fill = "#FF0000" },
			{ type = "text", id = "mk_in", x = 40, y = 34, content = "In", fontSize = 12, fill = "#0000FF" },
			{ type = "text", id = "mk_out", x = 100, y = 70, content = "Out", fontSize = 12, fill = "#0000FF" },
		}),
		-- glass: background blur and a multiplied translucent fill over a text
		screen("glass", {
			{ type = "text", id = "gl_text", x = 50, y = 36, content = "Back", fontSize = 12, fill = "#000000" },
			{ type = "rectangle", id = "gl", x = 30, y = 20, width = 60, height = 40,
				fill = { type = "color", color = "#FFFF0080", blendMode = "multiply" }, effect = { type = "background_blur", radius = 10 } },
		}),
		-- shader effects (lane 15, its own scene path) on a translucent group
		-- with a multiplied child: live only, with a still, turned with a
		-- still, and two effects stacked
		shader_screen("shader", 0),
		shader_screen("shader_still", 0),
		shader_screen("shader_turned", 20),
		shader_screen("shader_stack", 0),
	},
}

local d, warns = DesignFile.fromDesignFile(DOC)
assert(d, "imports: " .. table.concat(warns or {}, "; "))
local function walk(list, f)
	for _, n in list or {} do
		f(n)
		walk(n.children, f)
	end
end
-- Lane 15's shader effect as its agent tool writes it (`labKey`, uniforms,
-- `labStill`), over a project shader kept in its store.
local SHADER_KEY_HEX = "ab12"
LabShader._remember(SHADER_KEY_HEX, "/** @color */\nuniform vec3 u_c;\nvoid main(){ gl_FragColor = vec4(u_c, 1.0); }\n")
local function effect(still)
	return { type = "shader", labKey = SHADER_KEY_HEX, uniforms = { u_c = "#FF00FF" }, labStill = still }
end
walk(d.children, function(n)
	if n.id == "mk" then
		n.mask = true -- (the Lab's own key; the reference editor keeps it in metadata.vu)
	elseif n.id == "shader_g" then
		n.effect = { effect(nil) }
	elseif n.id == "shader_still_g" or n.id == "shader_turned_g" then
		n.effect = { effect("img:still1") }
	elseif n.id == "shader_stack_g" then
		n.effect = { effect(nil), { type = "shader", labKey = SHADER_KEY_HEX, uniforms = { u_c = "#00FFFF" } } }
	end
end)
-- (a still the service has stored: its picture, one colour here)
local IMAGES = { ["img:still1"] = "img:still1" }
Draw.images["still1"] = { color = "#00FFFFFF", w = 80, h = 60 }

local r = Resolve.new(d, {})
local roots = r:roots(d)
Layout.run(roots)
local by_root = {}
for _, root in roots do
	by_root[root.id] = root
end

local function items_of(id: string): { any }
	local items = Scene.items(by_root[id], { images = IMAGES, icons = function()
		return nil
	end })
	-- (stored pictures bound as the service's Library.bind does)
	for _, it in items do
		for _, p in it.fill or {} do
			if p.k == "image" and p.src == "missing:img:photo" then
				p.src = "img:photo"
			end
		end
	end
	return items
end

-- ── the outputs ───────────────────────────────────────────────────────────────

local function balanced(c): (boolean, string)
	local open = 0
	for _, op in c.ops do
		if op == "layer" then
			open += 1
		elseif op == "end_layer" then
			open -= 1
			if open < 0 then
				return false, "end_layer without a layer"
			end
		end
	end
	if open ~= 0 then
		return false, `{open} layers left open`
	end
	if c:depth() ~= 0 then
		return false, `{c:depth()} clips left open`
	end
	return true, "balanced"
end

local function count(c, what)
	local n = 0
	for _, op in c.ops do
		if op == what then
			n += 1
		end
	end
	return n
end

local function draw(kind: string, id: string, features: any, prep: ((any) -> any)?)
	local c = canvas(features)
	local items = items_of(id)
	if prep then
		items = prep(items)
	end
	if kind == "render" then
		BOARD = false
		Draw.draw_root(c, { id = id, nodes = items })
	elseif kind == "board" then
		-- the first frame (lane 11's meshes: lighter triangles meanwhile), then
		-- the redraw its bitmap's arrival asks for, which is what stays shown
		BOARD = true
		Draw.draw_root(canvas(features), { id = id, nodes = items }, false)
		Draw.draw_root(c, { id = id, nodes = items }, false)
		BOARD = false
	else
		local world = Sim.world(d, roots, { icons = function()
			return nil
		end })
		local result, views = Sim.run(world, { start = id, shots = "end" })
		assert(result, "Simulate: " .. tostring(views))
		local view = (views :: any)[#(views :: any)]
		local frame, box = Sim.compose(view, function(rid)
			return if rid == id then items else items_of(rid)
		end, "sim1")
		assert(frame and box, "Simulate composes a frame")
		assert(box.x == 0 and box.y == 0, "frame at the Screen's place")
		BOARD = false
		Draw.draw_root(c, frame)
	end
	return c
end

local KINDS = { "render", "board", "play" }
local HOSTS = { { name = "emulated", f = nil }, { name = "native", f = ALL } }
local OUT = {}

local function run(id: string, prep: ((any) -> any)?, tol: { number }?)
	OUT[id] = {}
	for _, host in HOSTS do
		local ref = nil
		for _, kind in KINDS do
			local ok, c = xpcall(draw, function(e) return tostring(e) .. "\n" .. debug.traceback() end, kind, id, host.f, prep)
			check(ok, `{id} {host.name} {kind}: drawn{if ok then "" else " (" .. tostring(c) .. ")"}`)
			if not ok then
				continue
			end
			local bal, why = balanced(c)
			check(bal, `{id} {host.name} {kind}: {why}`)
			if host.f == nil then
				check(count(c, "layer") == 0, `{id} emulated {kind}: no layer calls on a host without layers`)
			end
			OUT[id][host.name .. "/" .. kind] = c
			if PPM then
				local hex = string.gsub(R.ppm(c.img), ".", function(ch)
					return string.format("%02x", string.byte(ch))
				end)
				print(`PPM {id}-{host.name}-{kind} {hex}`)
			end
			if ref then
				local mx, mean = R.diff(ref.img, c.img)
				local t = tol or { 1, 0.01 }
				check(mx <= t[1] and mean <= t[2], string.format("%s %s %s = render (max %.1f mean %.3f, simulated)", id, host.name, kind, mx, mean))
				if kind == "board" and id == "mesh" then
					-- (lane 11 places the mesh on the board as its cached bitmap)
					check(count(c, "image") == 1 and count(ref, "image") == 0, `{id} {host.name} board: the mesh as lane 11's board bitmap`)
				else
					check(table.concat(ref.ops, ",") == table.concat(c.ops, ","), `{id} {host.name} {kind}: same commands as render`)
				end
			else
				ref = c
			end
		end
	end
end

local function rgb(c, x, y)
	local p = c.img.px[y * W + x + 1]
	return p.r * p.a + (1 - p.a), p.g * p.a + (1 - p.a), p.b * p.a + (1 - p.a)
end
local function near(a, b, t)
	return math.abs(a - b) <= t
end

-- 1. translucent group: the backend signature
run("group")
do
	local e, n = OUT.group["emulated/render"], OUT.group["native/render"]
	if e and n then
		-- (overlap of red and green at x 40..69, y 10..69; the text mark at 60,30)
		local er, eg, eb = rgb(e, 45, 15)
		local nr, ng, nb = rgb(n, 45, 15)
		check(near(nr, 0.5, 0.02) and near(ng, 1, 0.02) and near(nb, 0.5, 0.02),
			string.format("signature native: the group fades as one (%.2f %.2f %.2f, want 0.50 1.00 0.50)", nr, ng, nb))
		check(near(er, nr, 0.02) and near(eg, ng, 0.02) and near(eb, nb, 0.02),
			string.format("emulated: solid overlaps isolated by holes, as native (%.2f %.2f %.2f)", er, eg, eb))
		-- the signature: a text inside a translucent group over a sibling
		local tr, tg, tb = rgb(n, 62, 32)
		check(near(tr, 0.5, 0.02) and near(tg, 0.5, 0.02) and near(tb, 1, 0.02),
			string.format("signature native: the text fades with the group (%.2f %.2f %.2f, want 0.50 0.50 1.00)", tr, tg, tb))
		local sr, sg, sb = rgb(e, 62, 32)
		check(near(sr, 0.25, 0.02) and near(sg, 0.5, 0.02) and near(sb, 0.75, 0.02),
			string.format("signature emulated: the text fades alone over the faded green (%.2f %.2f %.2f, want 0.25 0.50 0.75)", sr, sg, sb))
		check(count(n, "text") == 1 and count(e, "text") == 1, "one text drawn per output (no duplicate, none missing)")
	end
end

-- 2. rotated mesh multiplied over grey (lane 11 blends; lane 10 leaves it)
run("mesh", nil, { 1, 0.01 })
do
	local e, n = OUT.mesh["emulated/render"], OUT.mesh["native/render"]
	if e and n then
		check(count(n, "layer") >= 1, `native: the mesh blends in a layer ({count(n, "layer")} layer calls)`)
		local mx, mean = R.diff(e.img, n.img)
		check(mean <= 1.5, string.format("mesh multiply: lane 11's emulated blend = native layer blend (max %.1f mean %.3f)", mx, mean))
		local r0, g0, b0 = rgb(n, 60, 40)
		check(r0 < 0.55 and g0 < 0.55 and b0 < 0.55, string.format("mesh centre multiplied over grey (%.2f %.2f %.2f, all <= 0.5)", r0, g0, b0))
		local cr, cg, cb = rgb(n, 2, 2)
		check(near(cr, 128 / 255, 0.01) and near(cg, 128 / 255, 0.01) and near(cb, 128 / 255, 0.01), "outside the turned square: the grey frame")
	end
end

-- 3. image with a layer blur (lane 12's image paint inside lane 10's layer)
run("image")
do
	local e, n = OUT.image["emulated/render"], OUT.image["native/render"]
	if e and n then
		check(count(n, "image") == 2 and count(e, "image") >= 1, `pictures drawn (native {count(n, "image")}, emulated {count(e, "image")})`)
		-- (the picture is #3366CC: red 0.2 inside, 1 on the white around it)
		local inside, edge, out = rgb(n, 30, 40), rgb(n, 10, 40), rgb(n, 6, 40)
		local s_edge, s_out = rgb(n, 70, 40), rgb(n, 68, 40)
		check(near(inside, 0.2, 0.03) and edge > 0.35 and out < 0.97,
			string.format("native: the picture is blurred (red inside %.2f, at the edge %.2f, 4 px out %.2f)", inside, edge, out))
		check(near(s_edge, 0.2, 0.01) and near(s_out, 1, 0.01), string.format("native: the sharp copy stays sharp (%.2f, %.2f)", s_edge, s_out))
		local e_edge, e_out = rgb(e, 10, 40), rgb(e, 6, 40)
		check(near(e_edge, 0.2, 0.01) and near(e_out, 1, 0.01),
			string.format("emulated (known gap): a picture is drawn sharp, its blur needs the native layer (%.2f, %.2f)", e_edge, e_out))
	end
end

-- 4. mask over later siblings, with texts inside and outside it
run("mask")
do
	for _, host in { "emulated", "native" } do
		local c = OUT.mask[host .. "/render"]
		if c then
			local r1, g1, b1 = rgb(c, 2, 2)
			check(near(r1, 1, 0.01) and near(g1, 1, 0.01) and near(b1, 1, 0.01), `{host}: outside the mask the frame's white shows`)
			local r2 = rgb(c, 50, 20)
			check(near(r2, 1, 0.01), `{host}: inside the mask the red shows`)
			local _, _, bin = rgb(c, 42, 36)
			check(near(bin, 1, 0.02), `{host}: the text inside the mask is drawn`)
		end
	end
	local n = OUT.mask["native/render"]
	if n then
		local r3, g3, b3 = rgb(n, 102, 72)
		check(near(r3, 1, 0.01) and near(g3, 1, 0.01) and near(b3, 1, 0.01), "native: the text outside the mask is cut")
	end
end

-- 5. glass: background blur and a multiplied translucent fill over a text
run("glass")
do
	local n = OUT.glass["native/render"]
	if n then
		check(count(n, "layer") >= 2, `native: backdrop and blend layers ({count(n, "layer")})`)
		local r0, g0, b0 = rgb(n, 52, 37)
		check(r0 > 0.25 and b0 < r0, string.format("native: the text behind the glass is blurred and tinted (%.2f %.2f %.2f)", r0, g0, b0))
	end
end

-- 6. shader effects (lane 15): its scene path makes the output layer
local function fx_items(id)
	local n, out = 0, nil
	for _, it in items_of(id) do
		if it.fxo then
			n += 1
			out = it
		end
	end
	return n, out
end
do
	local n, fx = fx_items("shader")
	check(n == 1 and fx and fx.fxs == nil, "lane 15 synthesizes one output layer, no still")
	run("shader")
	for _, host in { "emulated", "native" } do
		local c = OUT.shader[host .. "/render"]
		if c then
			local r0, g0, b0 = rgb(c, 60, 40)
			if host == "native" then
				-- (red multiplied over the group's green is black inside the layer; the layer at 0.6)
				check(near(r0, 0.4, 0.02) and near(g0, 0.4, 0.02) and near(b0, 0.4, 0.02),
					string.format("native, no frame yet: the subtree draws, isolated (%.2f %.2f %.2f, want 0.40 0.40 0.40)", r0, g0, b0))
			else
				-- (known gap: without layers a blend inside a translucent group blends
				-- with what is under the group too)
				check(near(r0, 0.4, 0.02) and near(g0, 0.4, 0.02) and near(b0, 0.16, 0.02),
					string.format("emulated (known gap), no frame yet: the multiply also reaches the white under the group (%.2f %.2f %.2f, want 0.40 0.40 0.16)", r0, g0, b0))
			end
			check(count(c, "image") == 0, `{host}, no frame yet: no output picture`)
		end
	end
	SHADER_FRAME = { color = "#FF00FFFF" }
	run("shader")
	SHADER_FRAME = nil
	for _, host in { "emulated", "native" } do
		local c = OUT.shader[host .. "/render"]
		if c then
			local r0, g0, b0 = rgb(c, 60, 40)
			check(near(r0, 1, 0.02) and near(g0, 0.4, 0.02) and near(b0, 1, 0.02),
				string.format("%s, live frame: it replaces the subtree at the group's opacity (%.2f %.2f %.2f, want 1.00 0.40 1.00)", host, r0, g0, b0))
			check(count(c, "layer") == 0, `{host}, live frame: no layer opened for the hidden subtree`)
		end
	end
end
do
	local n, fx = fx_items("shader_still")
	check(n == 1 and fx and fx.fxs == true, "with a still: the output layer carries it")
	run("shader_still")
	for _, host in { "emulated", "native" } do
		local c = OUT.shader_still[host .. "/render"]
		if c then
			local r0, g0, b0 = rgb(c, 60, 40)
			check(near(r0, 0.4, 0.02) and near(g0, 1, 0.02) and near(b0, 1, 0.02),
				string.format("%s, still, no frame: the still replaces the subtree in every output (%.2f %.2f %.2f, want 0.40 1.00 1.00)", host, r0, g0, b0))
		end
	end
end
do
	local n, fx = fx_items("shader_turned")
	check(n == 1 and fx ~= nil, "turned: one output layer")
	run("shader_turned")
	local c = OUT.shader_turned["native/render"]
	if c then
		local r0, g0, b0 = rgb(c, 60, 40)
		check(near(r0, 0.4, 0.02) and near(g0, 1, 0.02) and near(b0, 1, 0.02),
			string.format("turned: the still drawn at the centre (%.2f %.2f %.2f)", r0, g0, b0))
	end
end
do
	local n, fx = fx_items("shader_stack")
	check(n == 1 and fx and string.find(fx.fill[1].live, "+", 1, true) ~= nil, "two effects stacked: one output layer, both steps in its key")
	run("shader_stack")
end

print(`{passed} passed, {failed} failed (all pixels simulated by the software canvas)`)
if failed > 0 then
	error("compositor outputs test failed")
end
