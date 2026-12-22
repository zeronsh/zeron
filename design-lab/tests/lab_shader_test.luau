local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- luau design-lab/tests/lab_shader_test.luau -a "$(cat design-lab/overlay/engine/lab_shader.luau)"
-- Lane 15: project GLSL shaders. Parser (the format's annotation rules, limits,
-- line numbers), content-addressed storage, live ids, the viewing scene
-- pass (custom fills, effect output layers), worker requests and replies,
-- and the design file import/export helpers.
local src = ...
assert(type(src) == "string" and #src > 0, "pass lab_shader.luau with -a")

-- An in-memory stand-in for engine/designs.luau's sql.
local rows = {}
local sql = {
	exec = function(q: string, a: any)
		if string.find(q, "^INSERT") then
			if not rows[a[1]] then rows[a[1]] = { source = a[2], name = a[3] } end
		end
	end,
	query = function(_q: string, a: any)
		local r = rows[a[1]]
		return if r then { r } else {}
	end,
}
local catalog = { { id = "shader/aurora", kind = "shader", body = "baurora" } }
local AURORA = "precision highp float;\nuniform float u_time;\nvoid main(){ gl_FragColor = vec4(u_time); }\n"

local function load()
	local mod = assert(loadstring(src))
	setfenv(mod, setmetatable({ require = function(name: string)
		if name == "./designs" then return { sql = sql } end
		if name == "../catalog" then return catalog end
		if name == "./pack/baurora" then return AURORA end
		error("unexpected require " .. name)
	end }, { __index = getfenv() }))
	return mod()
end
local S = load()

local passed = 0
local function test(name: string, fn: () -> ())
	local ok, e = pcall(fn)
	if not ok then
		error(name .. ": " .. tostring(e), 0)
	end
	passed += 1
end
local function has_error(r: any, line: number, needle: string): boolean
	for _, e in r.errors do
		if e.line == line and string.find(e.message, needle, 1, true) then return true end
	end
	return false
end

local GOOD = [[/** @resolution */
uniform vec2 u_resolution;
/** @time */
uniform float u_time;
/**
 * @label Tint
 * @color
 * @default #ff8800
 */
uniform vec3 u_tint;
/**
 * @default 0.5
 * @range 0, 2
 */
uniform float u_speed;
/** @default true */
uniform bool u_glow;
uniform ivec2 u_cells;
/** @content */
uniform sampler2D u_content;
/** @sdf */
uniform sampler2D u_shape;
uniform sampler2D u_pic;
void main() {
  vec2 uv = gl_FragCoord.xy / u_resolution;
  gl_FragColor = vec4(u_tint * uv.x, 1.0);
}
]]

test("parses the format's annotations into controls", function()
	local r = S.parse(GOOD)
	assert(#r.errors == 0, r.errors[1] and r.errors[1].message)
	local by = {}
	for _, u in r.uniforms do by[u.name] = u end
	assert(by.u_resolution.kind == "resolution")
	assert(by.u_time.kind == "time")
	assert(by.u_tint.kind == "color" and by.u_tint.default == "#ff8800" and by.u_tint.label == "Tint")
	assert(by.u_speed.kind == "float" and by.u_speed.min == 0 and by.u_speed.max == 2 and by.u_speed.default == 0.5)
	assert(by.u_speed.label == "Speed", "labels come from names")
	assert(by.u_glow.kind == "bool" and by.u_glow.default == true)
	assert(by.u_cells.kind == "vec" and by.u_cells.dims == 2 and by.u_cells.integer == true)
	assert(by.u_content.kind == "sampler" and by.u_content.fixed and by.u_content.default == (SavedNames.SAMPLER_PREFIX .. "object"))
	assert(by.u_shape.kind == "sdf")
	assert(by.u_pic.kind == "sampler" and not by.u_pic.fixed)
end)

test("reports errors with their lines", function()
	local r = S.parse("#version 300 es\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(has_error(r, 1, "#version 100"))
	r = S.parse("void main(){ gl_FragColor = vec4(1.0); }\n#include \"x.glsl\"\n")
	assert(has_error(r, 2, "#include"))
	r = S.parse("uniform float u_a[4];\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(has_error(r, 1, "arrays"))
	r = S.parse("void main(){}\n")
	assert(has_error(r, 1, "gl_FragColor"))
	r = S.parse("uniform float u;\n")
	assert(has_error(r, 1, "void main"))
	r = S.parse("\n/** @color */\nuniform float u_c;\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(has_error(r, 3, "@color requires vec3 or vec4"))
	r = S.parse("/** @range 2, 1 */\nuniform float u_c;\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(#r.errors == 1, "min above max")
	r = S.parse("uniform float a;\nuniform float a;\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(has_error(r, 2, "declared twice"))
	r = S.parse("uniform float _lab_x;\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(#r.errors >= 1)
	r = S.parse("#extension GL_EXT_shader_texture_lod : enable\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(has_error(r, 1, "not available"))
	-- comments don't count
	r = S.parse("// uniform float x[3];\n/* #include */\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	assert(#r.errors == 0, r.errors[1] and r.errors[1].message)
end)

test("caps the source, samplers and uniforms", function()
	assert(#S.parse(string.rep("a", S.MAX_SOURCE + 1)).errors == 1)
	local many = {}
	for i = 1, 5 do table.insert(many, `uniform sampler2D u_s{i};`) end
	table.insert(many, "void main(){ gl_FragColor = vec4(1.0); }")
	assert(has_error(S.parse(table.concat(many, "\n")), 1, "at most 4 textures"))
	local lots = {}
	for i = 1, 33 do table.insert(lots, `uniform float u_f{i};`) end
	table.insert(lots, "void main(){ gl_FragColor = vec4(1.0); }")
	assert(has_error(S.parse(table.concat(lots, "\n")), 1, "at most 32 uniforms"))
	assert(#S.parse(nil).errors == 1 and #S.parse("").errors == 1)
end)

test("hashes are stable 16-hex keys", function()
	local a, b = S.hash(GOOD), S.hash(GOOD .. " ")
	assert(#a == 16 and string.match(a, "^%x+$"), a)
	assert(a == S.hash(GOOD) and a ~= b)
end)

local KEY
test("stores valid sources only, content addressed", function()
	local key, parsed = S.put(GOOD, "glow.glsl")
	assert(key and #parsed.errors == 0)
	assert(S.put(GOOD) == key, "same text, same key")
	assert(rows[key].name == "glow")
	assert(S.get(key) == GOOD)
	assert(S.meta(key).uniforms[1].name == "u_resolution")
	local bad, why = S.put("void main(){}")
	assert(bad == nil and #why.errors > 0)
	assert(S.get("zz") == nil and S.get(nil) == nil)
	assert(S.path_of("My Shader!.glsl") == "shaders/my-shader-.glsl")
	KEY = key
end)

test("fills and effects keep a file shader stash", function()
	local f = S.fill(KEY, { path = "shaders/glow.glsl", uniforms = { u_speed = 1 } })
	assert(f.type == "image" and f.url == "lab:custom/" .. KEY and f[SavedNames.KEY].as == f.url)
	assert(f[SavedNames.KEY].shader.type == "shader" and f[SavedNames.KEY].shader.url == "shaders/glow.glsl")
	assert(S.key_of_fill(f) == KEY)
	assert(S.key_of_fill({ url = "lab:custom/" .. KEY .. ".abc123" }) == KEY, "still variant")
	assert(S.key_of_fill({ url = "lab:shader/aurora" }) == nil)
	local e = S.effect(KEY, {})
	assert(e.type == "shader" and e.labKey == KEY)
end)

test("live ids hold every value and binding", function()
	local id = S.live_id(KEY, { uniforms = { u_speed = 1.5, u_tint = "#00FF00", u_pic = "photo.png" } },
		{ ["photo.png"] = "img:k1" })
	local base, json = string.match(id, "^(custom/%x+)\n\n(.+)$")
	assert(base == "custom/" .. KEY, id)
	assert(string.find(json, '"u_speed":1.5', 1, true))
	assert(string.find(json, '"u_tint":"#00ff00"', 1, true))
	assert(string.find(json, '"u_glow":1', 1, true), "bool default")
	assert(string.find(json, '"u_cells":[0,0]', 1, true))
	assert(string.find(json, '"u_content":"@object"', 1, true))
	assert(string.find(json, '"u_shape":"@sdf"', 1, true))
	assert(string.find(json, '"u_pic":"@img:k1"', 1, true))
	assert(not string.find(json, "u_time", 1, true) and not string.find(json, "u_resolution", 1, true))
	-- garbage values fall back to defaults
	local id2 = S.live_id(KEY, { uniforms = { u_speed = 0 / 0, u_tint = "red" } })
	assert(string.find(id2, '"u_speed":0.5', 1, true) and string.find(id2, '"u_tint":"#ff8800"', 1, true))
	assert(S.live_id("ffffffffffffffff", {}) == nil)
end)

test("scene: custom fills get their size and inputs", function()
	local live = S.live_id(KEY, {})
	local plain = S.put("/** @default 1 */\nuniform float u_a;\nvoid main(){ gl_FragColor = vec4(u_a); }\n")
	local out = {
		{ id = "a", box = { x = 0, y = 0, w = 200, h = 100 }, n = 0, fill = { { k = "image", live = live, crop = { 1 } } } },
		{ id = "b", box = { x = 0, y = 0, w = 50, h = 20 }, n = 0, fill = { { k = "image", live = S.live_id(plain, {}) } } },
	}
	S.scene(out)
	local p = out[1].fill[1]
	assert(string.match(p.live, "^filter/[%d%-]+/custom/"), p.live)
	assert(string.find(p.live, '"@h":100,"@w":200', 1, true))
	assert(p.inputId and p.labInputs.object and p.labInputs.mask and p.labInputs.of == "a")
	assert(p.mode == "stretch" and p.crop[1] == 1, "other paint fields stay")
	local q = out[2].fill[1]
	assert(string.match(q.live, "^custom/%x+\n\n{\"@h\":20,\"@w\":50,\"u_a\":1}$"), q.live)
	assert(q.inputId == nil)
end)

test("scene: text shaders mask with the glyphs", function()
	local plain = S.put("void main(){ gl_FragColor = vec4(1.0); }\n")
	local out = { { id = "t", box = { x = 0, y = 0, w = 80, h = 40 }, text = { s = "Hi", th = 30 }, n = 0,
		fill = { { k = "image", live = S.live_id(plain, {}) } } } }
	S.scene(out)
	local p = out[1].fill[1]
	assert(p.labInputs.text and p.labInputs.mask)
	assert(string.find(p.live, '"@h":30', 1, true), "text height")
end)

test("scene: an effect becomes an output layer after its subtree", function()
	local eff = S.put("/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(1.0); }\n")
	local fx = S.scene_effect({ type = "shader", labKey = eff }, {})
	assert(fx.k == "shader" and string.find(fx.live, '"u_in":"@object"', 1, true))
	local out = {
		{ id = "root", box = { x = 0, y = 0, w = 400, h = 400 }, n = 3 },
		{ id = "card", p = "root", box = { x = 10, y = 10, w = 100, h = 60 }, n = 1, fx = { fx } },
		{ id = "label", p = "card", box = { x = 12, y = 12, w = 40, h = 10 }, n = 0 },
		{ id = "after", p = "root", box = { x = 0, y = 200, w = 10, h = 10 }, n = 0 },
	}
	S.scene(out)
	assert(#out == 5)
	assert(out[4].id == "card~fx" and out[4].fxo == "card" and out[4].p == "root")
	assert(out[5].id == "after")
	assert(out[1].n == 4, "the root now holds the output layer")
	assert(out[2].n == 1, "the effect's own subtree is unchanged")
	assert(out[2].fxl == out[4].fill[1].live)
	local p = out[4].fill[1]
	assert(p.labInputs.content and not p.labInputs.object and p.labInputs.of == "card")
	assert(string.find(p.live, '"u_in":"@content"', 1, true), "the subtree is the effect's object")
	assert(p.src == "missing:" and out[4].fxs == nil and out[2].fxs == nil, "no still yet")
	assert(out[4].labStale, "a layer without a still is out of date")
	assert(S.scene_effect({ type = "shader" }) == nil)
end)

test("scene: a turned effect renders in its own space into its upright box", function()
	local eff = S.put("/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(0.5); }\n")
	local fx = S.scene_effect({ type = "shader", labKey = eff }, {})
	-- 90 degrees: local x runs down the canvas, local y runs left
	local xf = { a = 0, b = 1, c = -1, d = 0, e = 100, f = 20 }
	local out = { { id = "x", box = { x = 0, y = 0, w = 40, h = 10 }, n = 0, xf = xf, fx = { fx } } }
	S.scene(out)
	assert(#out == 2 and out[1].fxl, "turned layers get the effect")
	local synth = out[2]
	assert(synth.box.x == 90 and synth.box.y == 20 and synth.box.w == 10 and synth.box.h == 40,
		`{synth.box.x},{synth.box.y} {synth.box.w}x{synth.box.h}`)
	local live = synth.fill[1].live
	assert(string.find(live, '"@bh":40,"@bw":10,"@xf":[0,1,-1,0],"@h":10,"@w":40', 1, true), live)
	-- the request carries the upright box at the frame's scale
	local id = string.gsub(live, "^filter/[^/]+/", "")
	local base, json = string.match(id, "^([^\n]+)\n[^\n]*\n(.+)$")
	local req = S.request({}, { id = base, uniforms = json })
	assert(req.width == 160 and req.height == 40 and req.bw == 40 and req.bh == 160, `{req.width} {req.bw}x{req.bh}`)
	-- a pure move is not a turn
	local moved = { { id = "m", box = { x = 0, y = 0, w = 40, h = 10 }, n = 0, xf = { a = 1, b = 0, c = 0, d = 1, e = 5, f = 6 }, fx = { fx } } }
	S.scene(moved)
	assert(moved[2].box.x == 5 and moved[2].box.y == 6 and not string.find(moved[2].fill[1].live, "@xf", 1, true))
end)

test("scene: stacked shader effects run as one chain", function()
	local a = S.put("/** @content */\nuniform sampler2D u_in;\n/** @default 1 */\nuniform float u_a;\nvoid main(){ gl_FragColor = vec4(u_a); }\n")
	local b = S.put("/** @content */\nuniform sampler2D u_src;\n/** @default 2 */\nuniform float u_b;\nvoid main(){ gl_FragColor = vec4(u_b); }\n")
	local fa, fb = S.scene_effect({ type = "shader", labKey = a }, {}), S.scene_effect({ type = "shader", labKey = b }, {})
	local out = { { id = "s", box = { x = 0, y = 0, w = 64, h = 32 }, n = 0, fx = { fa, { k = "blur" }, fb } } }
	S.scene(out)
	assert(#out == 2, "one output layer for the stack")
	local id = string.gsub(out[2].fill[1].live, "^filter/[^/]+/", "")
	local base, json = string.match(id, "^([^\n]+)\n[^\n]*\n(.+)$")
	assert(base == "custom/" .. a .. "+" .. b, base)
	local j1, j2 = string.match(json, "^({[^|]+})|({[^|]+})$")
	assert(j1 and string.find(j1, '"u_in":"@content"', 1, true) and string.find(j1, '"@w":64', 1, true), json)
	assert(j2 and string.find(j2, '"u_src":"@content"', 1, true) and string.find(j2, '"u_b":2', 1, true), json)
	local req, stream = S.request({}, { id = base, uniforms = json })
	assert(req and req.key == a and req.uniforms == j1, "the first step")
	local steps = req["then"]
	assert(steps and #steps == 1 and steps[1].key == b and steps[1].uniforms == j2 and steps[1].source, "the next step")
	assert(string.find(stream, "+" .. b, 1, true))
	-- a failed reply forgets every step's source
	S.reply(req, {}, { error = "x" })
	local again = S.request({}, { id = base, uniforms = json })
	assert(again.source and again["then"][1].source)
	-- mismatched or too long chains are refused
	local _, _, bad = S.request({}, { id = base, uniforms = j1 })
	assert(bad and bad.kind == "invalid")
	local long = "custom/" .. string.rep(a .. "+", 4) .. a
	local _, _, bad2 = S.request({}, { id = long, uniforms = string.rep(j1 .. "|", 4) .. j1 })
	assert(bad2 and bad2.kind == "invalid")
end)

test("stills: a stored still names the look it was drawn for", function()
	local eff = S.put("/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(0.25); }\n")
	local probe = { { id = "c", box = { x = 0, y = 0, w = 50, h = 50 }, n = 0, fx = { S.scene_effect({ type = "shader", labKey = eff }, {}) } } }
	S.scene(probe)
	local sig = S.still_sig(probe[2].fill[1].live)
	assert(#sig == 10 and sig == S.still_sig(string.gsub(probe[2].fill[1].live, "^filter/[^/]+/", "")), "the token is not part of it")
	local url = "lab:custom/" .. eff .. ".abc123def456-" .. sig
	assert(S.sig_of_url(url) == sig and S.key_of_fill({ url = url }) == eff)
	local images = { [url] = "img:still1" }
	local e = S.scene_effect({ type = "shader", labKey = eff, labStill = url }, images)
	assert(e.src == "img:still1" and e.sig == sig)
	local out = { { id = "c", box = { x = 0, y = 0, w = 50, h = 50 }, n = 0, fx = { e } } }
	S.scene(out)
	assert(out[1].fxs and out[2].fxs and out[2].fill[1].src == "img:still1", "the still stands in for exports")
	assert(not out[2].labStale, "same look: up to date")
	local resized = { { id = "c", box = { x = 0, y = 0, w = 60, h = 50 }, n = 0, fx = { e } } }
	S.scene(resized)
	assert(resized[2].labStale, "a new size makes it stale")
	-- fills: engine/scene.luau notes the still's signature by its picture
	local fill = S.live_id(eff, {})
	local sized = string.gsub(string.gsub(fill, "\n\n{", '\n\n{"@h":10,"@w":20,'), ',}', '}')
	local furl = "lab:custom/" .. eff .. ".ffff0000aaaa-" .. S.still_sig(sized)
	S.note(furl, { [furl] = "img:still2" })
	local f = { { id = "f", box = { x = 0, y = 0, w = 20, h = 10 }, n = 0, fill = { { k = "image", src = "img:still2", live = fill } } } }
	S.scene(f)
	assert(not f[1].fill[1].labStale, f[1].fill[1].live)
	local g = { { id = "g", box = { x = 0, y = 0, w = 21, h = 10 }, n = 0, fill = { { k = "image", src = "img:still2", live = fill } } } }
	S.scene(g)
	assert(g[1].fill[1].labStale)
	-- export drops the Lab's own fields
	local data = { children = { { effect = { { type = "shader", labKey = eff, labStill = url, labTime = 2, url = "shaders/x.glsl" } } } } }
	S.strip(data)
	local x = data.children[1].effect[1]
	assert(x.labKey == nil and x.labStill == nil and x.labTime == nil and x.url == "shaders/x.glsl")
end)

test("requests: source once, bounded size, validated inputs", function()
	local z = {}
	local json = '{"@h":100,"@w":2000,"u_pic":"@img:k1"}'
	local got = {}
	local function images_get(k: string): any
		table.insert(got, k)
		return { base64 = "iVBORw0KGgoAAAA" }
	end
	local req, key = S.request(z, { id = "custom/" .. KEY, uniforms = json, time = 90000 }, images_get)
	assert(req and req.kind == "custom" and req.source == GOOD, "source the first time")
	assert(req.width == 640 and req.height == 32, req.width .. "x" .. req.height)
	assert(req.time == 90000 % 86400)
	assert(req.images.k1 and got[1] == "k1")
	assert(#req.auto.resolution == 1 and req.auto.resolution[1] == "u_resolution" and req.auto.time[1] == "u_time")
	assert(string.find(key, "custom/" .. KEY, 1, true))
	local again = S.request(z, { id = "custom/" .. KEY, uniforms = json }, images_get)
	assert(again.source == nil and again.images == nil, "cached by the worker")
	-- a failed reply forgets what the worker holds
	local reply = { error = "Unable to play this shader" }
	S.reply(again, { diagnostics = { { line = 3, message = "'nope' : undeclared identifier" } }, renderer = "SwiftShader" }, reply)
	assert(reply.diagnostics[1].line == 3 and reply.detail and reply.renderer == "SwiftShader")
	local third = S.request(z, { id = "custom/" .. KEY, uniforms = json }, images_get)
	assert(third.source == GOOD and third.images.k1)
	-- inputs
	local _, _, bad = S.request(z, { id = "custom/" .. KEY, inputId = "x y" })
	assert(bad and bad.kind == "invalid")
	local _, _, bad2 = S.request(z, { id = "custom/" .. KEY, inputId = "1-2", inputs = { object = "not a png" } })
	assert(bad2 and bad2.kind == "invalid")
	local withInputs, k2 = S.request(z, { id = "custom/" .. KEY, inputId = "1-2", inputs = { object = "iVBORw0KGgo", bogus = "x" }, text = true })
	assert(withInputs.inputs.object and withInputs.inputs.bogus == nil and withInputs.text == true)
	assert(string.find(k2, "1-2", 1, true))
	local _, _, unknown = S.request(z, { id = "custom/0123456789abcdef" })
	assert(unknown and unknown.kind == "invalid")
	local _, _, huge = S.request(z, { id = "custom/" .. KEY, uniforms = "{" .. string.rep("1", 7000) .. "}" })
	assert(huge and huge.kind == "invalid")
	local still = S.request(z, { id = "custom/" .. KEY, uniforms = "{}", still = true, compile = true, time = 2 })
	assert(still.still and still.compile)
end)

test("file import: library shaders keep the fast path unless the text differs", function()
	local library = function(_name: string, paint: any): string?
		if paint.url == "shaders/aurora.glsl" then return "lab:shader/aurora" end
		return nil
	end
	local files = {
		["shaders/aurora.glsl"] = AURORA .. "\n\n",
		["shaders/mine.glsl"] = GOOD,
	}
	local fill, effect = S.importer(library, files)
	assert(fill("aurora", { url = "shaders/aurora.glsl" }) == "lab:shader/aurora")
	assert(fill("mine", { url = "shaders/mine.glsl" }) == "lab:custom/" .. KEY)
	assert(effect("mine", { url = "shaders/mine.glsl" }) == KEY)
	assert(fill("gone", { url = "shaders/gone.glsl" }) == nil)
	files["shaders/aurora.glsl"] = GOOD -- a project file named like a library shader
	local fill2 = S.importer(library, files)
	assert(fill2("aurora", { url = "shaders/aurora.glsl" }) == "lab:custom/" .. KEY)
end)

test("file export: sources and stripped keys", function()
	local doc = { children = {
		{ type = "frame", fill = { S.fill(KEY, { path = "shaders/glow.glsl" }) },
			effect = { S.effect(KEY, { path = "shaders/fx.glsl" }) } },
	} }
	local sources = S.sources(doc)
	assert(sources["shaders/glow.glsl"] == GOOD and sources["shaders/fx.glsl"] == GOOD)
	local data = { children = { { type = "frame", effect = { { type = "shader", url = "shaders/fx.glsl", labKey = KEY } } } } }
	S.strip(data)
	assert(data.children[1].effect[1].labKey == nil and data.children[1].effect[1].url == "shaders/fx.glsl")
	assert(string.sub(S.PLACEHOLDER, 1, 8) == "iVBORw0K")
end)

print(`lab_shader_test: {passed} passed`)
