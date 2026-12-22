--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 12 (image fills, strokes, media clipboard) on an assembled plugin with
-- lanes 01 and 12 applied. Run by tests/p12_media_test.py, which copies this
-- file into the private plugin's root and passes the window modules' sources:
--   luau p12_media_test.luau -a <name> <source> [<name> <source> ...]
-- Engine modules load with the real `require` (they need no window globals);
-- window modules load from their sources with a fake `ui` and canvas.

local ARGS = { ... }
local SOURCES = {}
for i = 1, #ARGS, 2 do
	SOURCES[ARGS[i]] = ARGS[i + 1]
end

local passed, failed = 0, 0
local function test(name: string, fn: () -> ())
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function near(a: number, b: number, what: string?, eps: number?)
	if math.abs(a - b) > (eps or 1e-6) then
		error(`{what or "value"}: expected {b}, got {a}`, 2)
	end
end
local function eq(a: any, b: any, what: string?)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end

-- Fake window ---------------------------------------------------------------
local function fake_path()
	local p = { ops = {} }
	function p:rect(x, y, w, h, r)
		table.insert(self.ops, { "rect", x, y, w, h, r or 0 })
		return self
	end
	function p:ellipse(x, y, w, h)
		table.insert(self.ops, { "ellipse", x, y, w, h })
		return self
	end
	return p
end
local states = {}
-- A settled promise, as zgx's (`p:after(ok, err)`).
local function settled(ok: boolean, v: any)
	return {
		after = function(_, on_ok, on_err)
			if ok then
				on_ok(v)
			elseif on_err then
				on_err(v)
			end
		end,
	}
end
local SERVICE_CALLS = {}
-- What the service's JSON decoder makes of a clip text (the tests' few known texts).
local CLIP_TEXTS: { [string]: any } = {
	CLIP = { zeronDesignClip = 1, source = "other", nodes = { { type = "frame", id = "x" } }, boxes = { { 0, 0, 10, 10 } } },
}
local function fake_decode(text: string): any
	local v = CLIP_TEXTS[text]
	if v == nil then
		error("json: bad text", 0)
	end
	return v
end
local NODES = {} -- the service's layers by id: their stored fill
local SERVICE = {
	call = function(_, name: string, args: any)
		table.insert(SERVICE_CALLS, { name = name, args = args })
		if name == "image_put" then
			return settled(true, { key = "k" .. #SERVICE_CALLS, w = 40, h = 20 })
		elseif name == "p12_media" then
			return settled(true, { key = "pic1" })
		elseif name == "p12_clip" then
			local clip, why = require("./engine/ext/p12_media").read_clip(fake_decode, args.text)
			return if clip then settled(true, { clip = clip }) else settled(false, "bad_params: " .. tostring(why))
		elseif name == "node" then
			local fill = NODES[args.id]
			return if fill then settled(true, { node = { id = args.id, fill = fill } }) else settled(false, "no such layer")
		elseif name == "p12_copy" then
			return settled(true, { text = "{\"type\":\"frame\"}", clip = if args.clip then "CLIP-" .. #SERVICE_CALLS else nil })
		elseif name == "p12_svg" then
			-- (frozen, as service replies are on the host)
			return settled(true, table.freeze({ node = table.freeze({ type = "frame", name = args.name, children = table.freeze({}) }), w = 30, h = 30 }))
		end
		return settled(false, "no such call")
	end,
}
local FILE_SESSION_CALLS = {}
local STUB_LIB_CALLS: { any } = {}
local CLIPBOARD = { types = {}, text = "", files = nil }
local FakeClipboard = {
	read_type = function(mime: string)
		return CLIPBOARD.types[mime]
	end,
	read = function()
		return CLIPBOARD.text
	end,
	write = function(c: any)
		if type(c) == "table" then
			CLIPBOARD.text, CLIPBOARD.types = c.text, c.types or {}
		else
			CLIPBOARD.text, CLIPBOARD.types = c, {}
		end
		return true
	end,
	read_image = function()
		return settled(true, CLIPBOARD.image)
	end,
	read_html = function()
		return CLIPBOARD.html
	end,
}
-- A state that refuses userdata (zgx states convert only some host userdata): keeps window state plain.
local function plain_state(v: any)
	local function check(x: any)
		if type(x) == "userdata" then
			error("state holds nil, booleans, numbers, strings, lists, tables and elements, not userdata", 2)
		end
	end
	check(v)
	local st = { v = v }
	function st:get()
		return self.v
	end
	function st:peek()
		return self.v
	end
	function st:set(x)
		check(x)
		self.v = x
	end
	return st
end
local FakeUI = {
	use_state = plain_state,
	effect = function(fn)
		fn()
	end,
	component = function(fn)
		return function(_props)
			return fn()
		end
	end,
	canvas = function(props)
		return props
	end,
	clipboard = FakeClipboard,
	read_file = function(f: any, opts: any)
		if f.refuse then
			error("ui.read_file: a script reads and writes only files the user picked", 0)
		end
		if opts and opts.base64 then
			return settled(true, "iVBORw0KGgo=")
		end
		return settled(true, "<svg xmlns='http://www.w3.org/2000/svg'/>")
	end,
	path = fake_path,
	state = function(name: string, init: any)
		local s = { v = init }
		function s:get()
			return self.v
		end
		function s:peek()
			return self.v
		end
		function s:set(v)
			self.v = v
		end
		states[name] = s
		return s
	end,
}
local function fake_canvas()
	local c = { calls = {} }
	local function rec(kind)
		return function(self, ...)
			table.insert(self.calls, { kind = kind, args = { ... } })
		end
	end
	for _, k in { "image", "clip", "restore", "fill", "stroke", "line", "rect" } do
		c[k] = rec(k)
	end
	function c:kinds(): string
		local out = {}
		for _, x in self.calls do
			table.insert(out, x.kind)
		end
		return table.concat(out, ",")
	end
	return c
end

local loaded = {}
local STUBS = {
	["tab/pointer"] = { ui = FakeUI },
	["tab/draw"] = { images = {}, ensure = function(keys, done) done() end },
	["tab/toast"] = { show = function() end },
	["tab/ia_clip"] = { newer = function() return false end },
	-- lane 14's library paste, as tab/p12_host.luau uses it
	["tab/libraries"] = {
		calls = {},
		for_ctx = function(ctx: any, source: any)
			return setmetatable({ lib_editor = "e-" .. tostring(ctx.name), lib_source = source }, { __index = source })
		end,
		paste = function(source: any, into: string?, fallback: () -> ())
			table.insert(STUB_LIB_CALLS, { source = source, into = into, page = source.page and source.page:peek(), fallback = fallback })
		end,
	},
	["zeron"] = function()
		return {
			service = function()
				return SERVICE
			end,
			context = function(name: string)
				return { name = name }
			end,
			-- (the window SDK has no `json`: Lab clips are read by the service, p12_clip)
		}
	end,
	["tab/file_session"] = {
		drop = function(files: any, where: string, panel: any, source: any, edit: any, ctx: any)
			table.insert(FILE_SESSION_CALLS, { files = files, where = where, panel = panel, source = source, ctx = ctx })
		end,
	},
}
local load_tab
local function resolve(from: string, path: string): any
	local dir = string.match(from, "^(.*)/[^/]+$") or ""
	local parts = {}
	for seg in string.gmatch(dir, "[^/]+") do
		table.insert(parts, seg)
	end
	for seg in string.gmatch(path, "[^/]+") do
		if seg == ".." then
			table.remove(parts)
		elseif seg ~= "." then
			table.insert(parts, seg)
		end
	end
	local full = table.concat(parts, "/")
	if STUBS[full] ~= nil then
		return STUBS[full]
	end
	if SOURCES[full] then
		return load_tab(full)
	end
	if string.sub(full, 1, 7) == "engine/" then
		return require("./" .. full)
	end
	error("test: no module " .. full .. " (from " .. from .. ")")
end
function load_tab(name: string): any
	if loaded[name] ~= nil then
		return loaded[name]
	end
	local src = assert(SOURCES[name], "no source for " .. name)
	local chunk = assert(loadstring(src, name))
	local env = setmetatable({
		ui = FakeUI,
		require = function(p: string)
			return resolve(name, p)
		end,
	}, { __index = getfenv(1) })
	setfenv(chunk, env)
	local m = chunk()
	loaded[name] = m
	return m
end

local Crop = require("./engine/image_crop")
local Dash = require("./engine/stroke_dash")

-- 077: crop math ----------------------------------------------------------------
test("the file format right-half transform reads as the right half", function()
	local c = Crop.from_transform({ 2, 0, 0, 1, -1, 0 })
	near(c.x, 0.5, "x")
	near(c.y, 0, "y")
	near(c.w, 0.5, "w")
	near(c.h, 1, "h")
end)
test("identity, missing and malformed transforms are no crop", function()
	eq(Crop.from_transform(nil), nil)
	eq(Crop.from_transform({ 1, 0, 0, 1, 0, 0 }), nil)
	eq(Crop.from_transform({ 1, 0, 0 }), nil)
	eq(Crop.from_transform({ 0, 0, 0, 0, 0, 0 }), nil)
	eq(Crop.from_transform({ 1, 0, 0, 1, 0 / 0, 0 }), nil)
end)
test("to_transform and from_transform round trip", function()
	local c = { x = 0.125, y = 0.2, w = 0.5, h = 0.4 }
	local t = Crop.to_transform(c)
	local back = Crop.from_transform(t)
	near(back.x, c.x, "x")
	near(back.y, c.y, "y")
	near(back.w, c.w, "w")
	near(back.h, c.h, "h")
	eq(Crop.to_transform({ x = 0, y = 0, w = 1, h = 1 }), nil, "full crop writes no transform")
end)
test("rotated matrices read as the upright box, flagged", function()
	-- 90 degrees: u' = v, v' = -u + 1
	local c, approx = Crop.from_transform({ 0, -1, 1, 0, 0, 1 })
	eq(approx, true, "approximated")
	near(c.x, 0)
	near(c.w, 1)
end)
test("cover places the crop over the box, centred, keeping its ratio", function()
	-- a 200x100 picture, crop the left half (100x100), into a 50x100 box
	local image, shown = Crop.place(50, 100, 200, 100, { x = 0, y = 0, w = 0.5, h = 1 }, "cover")
	-- scale 1 (max(50/100, 100/100)); region 100x100 centred: ox = -25
	near(image.w, 200, "w")
	near(image.h, 100, "h")
	near(image.x, -25, "x")
	near(image.y, 0, "y")
	near(shown.x, 0)
	near(shown.w, 50)
	eq(Crop.covers(shown, 50, 100), true)
end)
test("contain letterboxes the crop and clips to it", function()
	local image, shown = Crop.place(100, 100, 200, 100, { x = 0.5, y = 0, w = 0.5, h = 1 }, "contain")
	-- region 100x100 into 100x100: scale 1, image x = -100
	near(image.x, -100)
	near(shown.w, 100)
	local image2, shown2 = Crop.place(200, 100, 200, 100, { x = 0.5, y = 0, w = 0.5, h = 1 }, "contain")
	near(shown2.x, 50, "letterbox left")
	near(shown2.w, 100, "letterbox width")
	near(image2.x, 50 - 100, "picture left")
	eq(Crop.covers(shown2, 200, 100), false)
end)
test("stretch maps the crop onto the whole box", function()
	local image, shown = Crop.place(300, 50, 200, 100, { x = 0.25, y = 0.5, w = 0.5, h = 0.5 }, "stretch")
	near(image.w, 600)
	near(image.h, 100)
	near(image.x, -150)
	near(image.y, -50)
	eq(Crop.covers(shown, 300, 50), true)
end)
test("place refuses empty boxes and pictures", function()
	eq(Crop.place(0, 10, 10, 10, nil, "cover"), nil)
	eq(Crop.place(10, 10, 0, 10, nil, "cover"), nil)
end)
test("clamp keeps crops inside the picture and above the minimum", function()
	local c = Crop.clamp({ x = -1, y = 0.95, w = 3, h = 0 })
	near(c.x, 0)
	near(c.w, 1)
	near(c.h, Crop.MIN)
	near(c.y, 0.95, "y stays: the minimum height still fits below it")
end)
test("drag moves within the picture and resizes from handles", function()
	local s = { x = 0.2, y = 0.2, w = 0.5, h = 0.5 }
	local m = Crop.drag(s, "move", 0.5, 0.5)
	near(m.x, 0.5)
	near(m.y, 0.5)
	local r = Crop.drag(s, "se", 0.1, -0.1)
	near(r.w, 0.6)
	near(r.h, 0.4)
	local l = Crop.drag(s, "w", 0.6, 0)
	near(l.w, Crop.MIN, "left edge stops at the minimum")
	-- fixed 1:1 on a square picture
	local q = Crop.drag(s, "se", 0.2, 0.05, 1, 100, 100)
	near(q.w, q.h, "square kept")
end)
test("with_aspect fits a ratio inside the crop, centred", function()
	local c = Crop.with_aspect({ x = 0, y = 0, w = 1, h = 1 }, 1, 200, 100)
	near(c.w, 0.5)
	near(c.h, 1)
	near(c.x, 0.25)
end)
test("css: stretch percentages need no pixel size", function()
	eq(Crop.css({ x = 0.5, y = 0, w = 0.5, h = 1 }, "stretch"), "100% 0% / 200% 100%")
	eq(Crop.css({ x = 0.25, y = 0.25, w = 0.5, h = 0.5 }, "stretch"), "50% 50% / 200% 200%")
end)
test("css: cover with a known box uses the board's own placement", function()
	local css = Crop.css({ x = 0, y = 0, w = 0.5, h = 1 }, "cover", 50, 100, 200, 100)
	eq(css, "-25px 0px / 200px 100px")
end)

-- 080: dashes ---------------------------------------------------------------------
test("dash arrays: odd counts repeat, solid patterns read as nil", function()
	local d = Dash.normalize({ 4, 2, 1 })
	eq(#d, 6)
	eq(d[4], 4)
	eq(Dash.normalize({}), nil)
	eq(Dash.normalize({ 0, 0 }), nil)
	eq(Dash.normalize({ 4, 0 }), nil, "no gap is solid")
	eq(Dash.normalize({ 0, 4 })[2], 4, "dots kept")
	eq(Dash.normalize({ -3, "x" }), nil)
end)
test("a path's SVG stroke keeps its dash array, cap and join", function()
	eq(Dash.svg_attrs({ dash = { 6, 3, 1, 3 }, cap = "round", join = "bevel" }), ' stroke-dasharray="6 3 1 3" stroke-linecap="round" stroke-linejoin="bevel"')
	eq(Dash.svg_attrs({ dash = { 4, 2.5 } }), ' stroke-dasharray="4 2.5"')
	eq(Dash.svg_attrs({ w = { 1, 1, 1, 1 } }), "", "a plain stroke exports as before")
	eq(Dash.svg_attrs(nil), "")
end)
test("dash text parses and formats", function()
	local p = Dash.parse("4, 2 1;2")
	eq(#p, 4)
	eq(Dash.format(p), "4 2 1 2")
	eq(Dash.parse(""), nil)
	eq(Dash.parse("4 x"), false)
	eq(Dash.parse("4 0"), nil, "solid")
end)

-- 076/077: board drawing --------------------------------------------------------
local ImagePaint = load_tab("tab/image_paint")
local IDENT = { a = 1, b = 0, c = 0, d = 1, e = 10, f = 20 }
local function bitmap(w, h)
	-- (a userdata with w and h, as zgx's Bitmap)
	local u = newproxy(true)
	getmetatable(u).__index = { w = w, h = h }
	return u
end
local function shape_path(it, m, out)
	return fake_path():rect(m.e - out, m.f - out, it.box.w, it.box.h, 0)
end
test("an uncropped fill on a rectangle draws exactly as before", function()
	local c = fake_canvas()
	local it = { box = { w = 100, h = 50 }, shape = { k = "rect", r = { 8, 8, 8, 8 } } }
	ImagePaint.draw(c, bitmap(400, 200), 10, 20, 100, 50, { fit = "cover", radius = 8, opacity = 1 }, { k = "image", mode = "cover" }, it, IDENT, shape_path)
	eq(c:kinds(), "image")
	eq(c.calls[1].args[6].fit, "cover")
	eq(c.calls[1].args[6].radius, 8)
end)
test("a cropped fill clips to the rounded box and draws the whole picture placed", function()
	local c = fake_canvas()
	local it = { box = { w = 100, h = 100 }, shape = { k = "rect", r = { 6, 6, 6, 6 } } }
	local p = { k = "image", mode = "cover", crop = { x = 0.5, y = 0, w = 0.5, h = 1 } }
	ImagePaint.draw(c, bitmap(200, 100), 10, 20, 100, 100, { fit = "cover", radius = 6, opacity = 0.5 }, p, it, IDENT, shape_path)
	eq(c:kinds(), "clip,image,restore")
	local clip = c.calls[1].args[1].ops[1]
	eq(clip[1], "rect")
	eq(clip[6], 6, "rounded clip (GPU direct path supports it)")
	local a = c.calls[2].args
	near(a[2], 10 - 100, "picture x")
	near(a[4], 200, "picture w")
	eq(a[6].fit, "fill")
	eq(a[6].opacity, 0.5)
end)
test("a contain crop adds the crop's own clip", function()
	local c = fake_canvas()
	local it = { box = { w = 200, h = 100 }, shape = { k = "rect" } }
	local p = { k = "image", mode = "contain", crop = { x = 0.5, y = 0, w = 0.5, h = 1 } }
	ImagePaint.draw(c, bitmap(200, 100), 0, 0, 200, 100, { fit = "contain", radius = 0, opacity = 1 }, p, it, { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }, shape_path)
	eq(c:kinds(), "clip,clip,image,restore,restore")
end)
test("circles use a radius, ovals and paths clip to their outline", function()
	local c = fake_canvas()
	local circle = { box = { w = 40, h = 40 }, shape = { k = "ellipse", sweep = 360, inner = 0 } }
	ImagePaint.draw(c, bitmap(10, 10), 0, 0, 40, 40, { fit = "cover", radius = 0, opacity = 1 }, { k = "image" }, circle, { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }, shape_path)
	eq(c:kinds(), "image")
	eq(c.calls[1].args[6].radius, 20)
	local c2 = fake_canvas()
	local oval = { box = { w = 80, h = 40 }, shape = { k = "ellipse", sweep = 360, inner = 0 } }
	ImagePaint.draw(c2, bitmap(10, 10), 0, 0, 80, 40, { fit = "cover", radius = 0, opacity = 1 }, { k = "image" }, oval, { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }, shape_path)
	eq(c2:kinds(), "clip,image,restore")
end)
test("a picture without a pixel size draws uncropped", function()
	local c = fake_canvas()
	local it = { box = { w = 10, h = 10 }, shape = { k = "rect" } }
	ImagePaint.draw(c, "host:pic", 0, 0, 10, 10, { fit = "cover", radius = 0, opacity = 1 }, { k = "image", crop = { x = 0, y = 0, w = 0.5, h = 0.5 } }, it, { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }, shape_path)
	eq(c:kinds(), "image")
end)
test("a failing image call still restores every clip", function()
	local c = fake_canvas()
	function c:image()
		error("boom")
	end
	local it = { box = { w = 10, h = 10 }, shape = { k = "rect" } }
	local ok = pcall(ImagePaint.draw, c, bitmap(10, 10), 0, 0, 10, 10, { fit = "cover", radius = 0, opacity = 1 }, { k = "image", crop = { x = 0, y = 0, w = 0.5, h = 0.5 } }, it, { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }, shape_path)
	eq(ok, false)
	eq(c:kinds(), "clip,restore")
end)

-- 080: per-side strokes -----------------------------------------------------------
local StrokePaint = load_tab("tab/stroke_paint")
local apply = function(m, x, y)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
test("per-side inside stroke is one even-odd ring inside the box", function()
	local outer, inner = StrokePaint.ring(100, 50, { 4, 0, 2, 0 }, "inside", 0)
	eq(outer[1], 0)
	eq(outer[3], 100)
	eq(inner[2], 4)
	eq(inner[4], 44)
	local c = fake_canvas()
	StrokePaint.sides(c, { box = { w = 100, h = 50 }, shape = { k = "rect" } }, { a = 1, b = 0, c = 0, d = 1, e = 5, f = 5 }, { w = { 4, 0, 2, 0 }, align = "inside" }, "#000", apply)
	eq(c:kinds(), "fill")
	eq(c.calls[1].args[3], "evenodd")
	eq(#c.calls[1].args[1].ops, 2)
end)
test("outside and centre strokes grow the outer edge", function()
	local outer = StrokePaint.ring(100, 50, { 4, 4, 4, 0 }, "outside", 0)
	eq(outer[2], -4)
	eq(outer[3], 104)
	local o2, i2 = StrokePaint.ring(100, 50, { 4, 2, 4, 2 }, "center", 10)
	eq(o2[1], -1)
	eq(i2[1], 1)
	near(o2[5], 11.5, "outer radius grows")
end)
test("dashed per-side strokes draw a dashed line a side", function()
	local c = fake_canvas()
	StrokePaint.sides(c, { box = { w = 100, h = 50 }, shape = { k = "rect" } }, { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }, { w = { 2, 0, 2, 0 }, align = "inside", dash = { 4, 2 }, cap = "round" }, "#000", apply)
	eq(c:kinds(), "line,line")
	eq(c.calls[1].args[7].cap, "round")
	eq(c.calls[1].args[7].dash[1], 4)
	near(c.calls[1].args[2], 1, "top band middle")
end)

-- 080: inspector rules --------------------------------------------------------------
local StrokeOptions = load_tab("tab/stroke_options")
test("stroke settings change one property each", function()
	local s = { fill = "#000", thickness = 2, align = "inside" }
	local a = StrokeOptions.change(s, { sides = "custom" })
	eq(type(a.thickness), "table")
	eq(a.thickness.left, 2)
	local b = StrokeOptions.change(a, { side = 2, width = 0 })
	eq(b.thickness.right, 0)
	local none, why = StrokeOptions.change({ thickness = { top = 1, right = 0, bottom = 0, left = 0 } }, { side = 1, width = 0 })
	eq(none, nil)
	assert(why, "refuses zero on every side")
	eq(StrokeOptions.change(s, { join = "miter" }).join, nil, "miter is the default")
	eq(StrokeOptions.change(s, { join = "bevel" }).join, "bevel")
	eq(StrokeOptions.change(s, { cap = "butt" }).cap, nil)
	local dot = StrokeOptions.change(s, { preset = "dot" })
	eq(dot.cap, "round")
	eq(dot.dashPattern[1], 0)
	eq(StrokeOptions.preset(dot.dashPattern, dot.cap), "dot")
	local dash = StrokeOptions.change(s, { preset = "dash" })
	eq(StrokeOptions.preset(dash.dashPattern, dash.cap), "dash")
	eq(StrokeOptions.change(dash, { gap = 7 }).dashPattern[2], 7)
	local _, bad = StrokeOptions.change(dash, { gap = 0 })
	assert(bad, "gap 0 refused")
	eq(#StrokeOptions.change(s, { pattern = "4 2 1 2" }).dashPattern, 4)
	local _, unreadable = StrokeOptions.change(s, { pattern = "a b" })
	assert(unreadable, "unreadable dash text refused")
	eq(StrokeOptions.change(dash, { preset = "solid" }).dashPattern, nil)
	eq(StrokeOptions.change(a, { sides = "all" }).thickness, 2)
	eq(s.thickness, 2, "the original is never changed")
end)

-- 077: crop editor rules ------------------------------------------------------------
local Editor = load_tab("tab/image_crop_editor")
test("the editor finds the topmost enabled image paint", function()
	local i, p = Editor.image_paint({ "#fff", { type = "image", url = "a" }, { type = "image", url = "b", enabled = false } })
	eq(i, 2)
	eq(p.url, "a")
	eq(Editor.image_paint({ type = "image", url = "x" }), 1)
	eq(Editor.image_paint("#fff"), nil)
end)
test("the editor writes the crop as a file transform and clears it when full", function()
	local fill = { "#fff", { type = "image", url = "a", mode = "cover" } }
	local out = Editor.with(fill, 2, { x = 0.5, y = 0, w = 0.5, h = 1 }, nil)
	eq(out[2].transform[1], 2)
	eq(out[2].transform[5], -1)
	eq(fill[2].transform, nil, "input untouched")
	local reset = Editor.with(out, 2, { x = 0, y = 0, w = 1, h = 1 }, "contain")
	eq(reset[2].transform, nil)
	eq(reset[2].mode, "contain")
	local single = Editor.with({ type = "image", url = "a" }, 1, { x = 0, y = 0, w = 0.5, h = 0.5 }, nil)
	eq(single.type, "image", "a single fill stays single")
end)
test("handles hit the right corner, side or the inside", function()
	local c = { x = 0.2, y = 0.2, w = 0.6, h = 0.6 }
	eq(Editor.hit(c, 0.2, 0.2, 0.02, 0.02), "nw")
	eq(Editor.hit(c, 0.8, 0.8, 0.02, 0.02), "se")
	eq(Editor.hit(c, 0.5, 0.2, 0.02, 0.02), "n")
	eq(Editor.hit(c, 0.5, 0.5, 0.02, 0.02), "move")
	eq(Editor.hit(c, 0.05, 0.5, 0.02, 0.02), nil)
	near(Editor.ratio("16:9"), 16 / 9)
	near(Editor.ratio("layer", 300, 150), 2)
	eq(Editor.ratio("free"), nil)
end)

-- 141/142: media rules ----------------------------------------------------------------
local Media = load_tab("tab/media_clipboard")
-- (the window's services from lanes 03 and 08, as the Shell's tab/p12_host.luau provides them)
local Host = load_tab("tab/p12_host")
Host.provide()
test("file kinds and SVG detection", function()
	eq(Media.kind("a.PNG"), "image")
	eq(Media.kind("logo.svg"), "svg")
	eq(Media.kind("notes.txt"), nil)
	eq(Media.is_svg("<svg xmlns='http://www.w3.org/2000/svg'></svg>"), true)
	eq(Media.is_svg("  <?xml version='1.0'?><svg></svg>"), true)
	eq(Media.is_svg("hello <svg"), false)
	eq(Media.is_svg(nil), false)
end)
test("placed pictures keep their pixels, scaled down only to fit the board", function()
	local w, h = Media.fit_size(400, 200, { w = 200, h = 400 })
	eq(w, 200)
	eq(h, 100)
	local w2, h2 = Media.fit_size(40, 20, { w = 200, h = 400 })
	eq(w2, 40)
	eq(h2, 20)
end)
test("the board under a point is the deepest upright frame", function()
	local ix = { order = { "a", "b", "t" }, by = {
		a = { id = "a", it = { t = "frame", d = 0 }, bounds = { 0, 0, 500, 500 } },
		b = { id = "b", it = { t = "frame", d = 1 }, bounds = { 100, 100, 100, 100 } },
		t = { id = "t", it = { t = "text", d = 2 }, bounds = { 120, 120, 10, 10 } },
	} }
	eq(Media.frame_at(ix, 150, 150).id, "b")
	eq(Media.frame_at(ix, 50, 50).id, "a")
	eq(Media.frame_at(ix, 900, 900), nil)
end)
test("a placement clip is a Lab clip the paste op accepts", function()
	local c = Media.clip({ { type = "rectangle" } }, { { 1, 2, 3, 4 } })
	eq(c.zeronDesignClip, 1)
	eq(c.nodes[1], c.detached[1])
	eq(c.boxes[1][3], 3)
end)
test("Copy as PNG lowers the scale past one picture's pixels", function()
	eq(Media.scale_for(100, 100, 2), 2)
	local s = Media.scale_for(4000, 4000, 2)
	assert(4000 * s * 4000 * s <= Media.MAX_PIXELS, "fits")
	assert(s > 0.5, "not lowered more than needed")
end)

-- the file format round trip: the crop and stroke options survive -----------------------------------
test("a file image fill transform and stroke options survive import and export", function()
	local DesignFile = require("./engine/design_file")
	local doc = { version = "2.26", children = { {
		type = "rectangle", id = "r1", x = 0, y = 0, width = 100, height = 80,
		fill = { type = "image", url = "./images/a.png", mode = "contain", transform = { 2, 0, 0, 1, -1, 0 } },
		stroke = "#ff0000", strokeWidth = { top = 2, right = 0, bottom = 4, left = 0 },
		strokeLinecap = "round", strokeLinejoin = "bevel", strokeAlignment = "outer", strokeDash = { 4, 2, 1, 2 },
	} } }
	local lab, warns = DesignFile.fromDesignFile(doc)
	assert(lab, tostring(warns and warns[1]))
	local n = lab.children[1]
	while n and n.type ~= "rectangle" and n.children do
		n = n.children[1]
	end
	eq(n.fill.transform[1], 2, "transform kept in the Lab doc")
	eq(n.stroke.thickness.bottom, 4)
	eq(n.stroke.cap, "round")
	eq(n.stroke.join, "bevel")
	eq(#n.stroke.dashPattern, 4)
	local back = DesignFile.toDesignFile(lab, { form = "example" })
	local function find(list)
		for _, x in list do
			if x.id == "r1" then
				return x
			end
			if x.children then
				local f = find(x.children)
				if f then
					return f
				end
			end
		end
		return nil
	end
	local r = find(back)
	assert(r, "node back")
	eq(r.fill.transform[5], -1, "transform written back")
	eq(r.fill.mode, "contain")
	eq(r.strokeWidth.bottom, 4)
	eq(r.strokeLinecap, "round")
	eq(r.strokeLinejoin, "bevel")
	eq(r.strokeAlignment, "outer")
	eq(r.strokeDash[3], 1)
end)

-- The scene gives the board the crop and the stored pixel size ---------------------------
test("scene image paints carry crop and pixel size", function()
	local Scene = require("./engine/scene")
	local images = { ["./a.png"] = "img:k1", ["\0size\0./a.png"] = "640x480" }
	local ps = Scene.paints({ type = "image", url = "./a.png", mode = "cover", transform = { 2, 0, 0, 2, -0.5, -0.5 } }, images)
	local p = ps[1]
	eq(p.src, "img:k1")
	near(p.crop.x, 0.25)
	near(p.crop.w, 0.5)
	eq(p.iw, 640)
	eq(p.ih, 480)
	local plain = Scene.paints({ type = "image", url = "./a.png" }, images)[1]
	eq(plain.crop, nil)
end)

-- 142: design file JSON -----------------------------------------------------------------------------
test("Copy as JSON writes the file format node JSON, pretty and deterministic", function()
	local Ext = require("./engine/ext/p12_media")
	local DesignFile = require("./engine/design_file")
	local text = Ext.design_file_json(DesignFile, { { type = "rectangle", id = "a", name = "Card \"1\"", width = 10, height = 5, fill = "#fff", stroke = { fill = "#000", thickness = 2, dashPattern = { 3, 1 } } } })
	assert(string.find(text, '"type": "rectangle"', 1, true), text)
	assert(string.find(text, '"name": "Card \\"1\\""', 1, true), "escaped quotes")
	assert(string.find(text, '"strokeDash": [', 1, true), "the file format stroke keys: " .. text)
	assert(string.sub(text, 1, 1) == "{", "one node is an object")
	local two = Ext.design_file_json(DesignFile, { { type = "rectangle", id = "a" }, { type = "ellipse", id = "b" } })
	assert(string.sub(two, 1, 1) == "[", "several nodes are an array")
	eq(Ext.json({ a = {}, b = { 1, 2 }, c = 1.5, d = "x\n" }), '{\n  "a": [],\n  "b": [\n    1,\n    2\n  ],\n  "c": 1.5,\n  "d": "x\\n"\n}')
end)

-- 141: SVG becomes editable layers ------------------------------------------------------------
test("pasted or dropped SVG converts to editable layers", function()
	local Svg = require("./engine/svg")
	local doc = Svg.fromSvg('<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#f00"/></svg>', {})
	assert(doc and doc.children[1], "converted")
	eq(doc.children[1].type, "frame")
	eq(tonumber(doc.children[1].width), 40)
end)

-- Rotated and mirrored crops keep their turn ------------------------------------------
test("a mirrored picture cropped to its right half stays mirrored", function()
	local t = Crop.retarget({ -1, 0, 0, 1, 1, 0 }, { x = 0, y = 0, w = 1, h = 1 }, { x = 0.5, y = 0, w = 0.5, h = 1 })
	eq(t[1], -2)
	eq(t[5], 2)
	-- picture u = 0.5 and 1 land on the crop box's right and left edges
	near(t[1] * 0.5 + t[5], 1)
	near(t[1] * 1 + t[5], 0)
end)
test("moving a rotated crop keeps the rotation and moves the region", function()
	-- 90 degrees on the right half of a picture
	local t0 = { 0, -2, 1, 0, 0, 2 }
	local from, approx = Crop.from_transform(t0)
	eq(approx, true)
	local to = { x = from.x, y = from.y + 0.1, w = from.w, h = from.h * 0.5 }
	local t1 = Crop.retarget(t0, from, to)
	near(t1[2], -2, "rotation kept")
	near(t1[3], 2, "scaled along the shrunk side")
	local back = Crop.from_transform(t1)
	near(back.y, to.y, "new region top")
	near(back.h, to.h, "new region height")
end)
test("the editor and Reset crop keep a mirror, upright crops still clear", function()
	local mirrored = { type = "image", url = "a", transform = { -1, 0, 0, 1, 1, 0 } }
	local cropped = Editor.with(mirrored, 1, { x = 0.5, y = 0, w = 0.5, h = 1 }, nil)
	eq(cropped.transform[1], -2, "mirror kept")
	eq(Editor.same(Editor.reset_transform(cropped.transform), { -1, 0, 0, 1, 1, 0 }), true, "reset keeps the mirror")
	eq(Editor.reset_transform({ 2, 0, 0, 1, -1, 0 }), nil, "an upright crop resets to none")
end)

-- 077: HTML of a Fit crop clips to the crop's own box -----------------------------------
test("a Fit crop that leaves the box gets padding and a content-box clip", function()
	local pic = { k = "image", mode = "contain", crop = { x = 0.5, y = 0, w = 0.5, h = 1 }, iw = 200, ih = 100 }
	local pad, clips = Crop.fit_clip({ { k = "solid" }, pic }, { w = 200, h = 100 })
	eq(pad, "0px 50px 0px 50px")
	eq(clips, "content-box, border-box", "top layer first, as export writes them")
	eq(Crop.fit_clip({ pic }, { w = 100, h = 100 }), nil, "a crop that fills the box needs nothing")
	local cover = table.clone(pic)
	cover.mode = "cover"
	eq(Crop.fit_clip({ cover }, { w = 200, h = 100 }), nil)
	eq(Crop.fit_clip({ pic, pic }, { w = 200, h = 100 }), nil, "two clipped layers can't share one content box")
end)

test("HTML export gets picture sizes only, so urls stay as written", function()
	local links = { ["media:a"] = "img:k1", ["\0size\0media:a"] = "200x100", ["\0gif\0media:b"] = true }
	local sizes = Crop.sizes_only(links) :: any
	eq(sizes["\0size\0media:a"], "200x100")
	eq(sizes["media:a"], nil, "the url is not swapped for the stored key")
	eq(sizes["\0gif\0media:b"], nil)
	eq(Crop.sizes_only({ ["media:a"] = "img:k1" }), nil)
	eq(Crop.sizes_only(nil), nil)
	-- with the size known, a Fit crop's CSS is placed at its aspect, not stretched
	local crop = { x = 0.5, y = 0, w = 0.5, h = 1 }
	eq(Crop.css(crop, "contain", 200, 100, 200, 100), "-50px 0px / 200px 100px")
	eq(Crop.css(crop, "contain", 200, 100, nil, nil), "100% 0% / 200% 100%", "without it, drawn as stretch")
end)

test("Export.html's sizes: opts.sizes or the doc's links, found once per export", function()
	local call1, call2 = {}, {}
	local o = { sizes = { ["media:a"] = "img:k1", ["\0size\0media:a"] = "200x100" } }
	local a = Crop.export_sizes(nil, o, call1) :: any
	eq(a["\0size\0media:a"], "200x100")
	eq(a["media:a"], nil, "sizes only")
	o.sizes = { ["\0size\0media:a"] = "10x10" }
	eq(Crop.export_sizes(nil, o, call1), a, "the same export: found once")
	eq((Crop.export_sizes(nil, o, call2) :: any)["\0size\0media:a"], "10x10", "another export finds its own")
	eq(Crop.export_sizes(nil, {}, {}), nil, "no sizes and no Design: nothing")
	eq(Crop.export_sizes(nil, nil, nil), nil)
	eq((Crop.export_sizes(nil, o, nil) :: any)["\0size\0media:a"], "10x10", "without a per-export table: found each time")
end)

-- Crop geometry for exports: the matrix lands upright crops where `place` does --------------
local function near(a: number, b: number, msg: string)
	if math.abs(a - b) > 1e-6 then
		error(`{msg}: expected {b}, got {a}`, 2)
	end
end
test("upright crops: the geometry matrix puts the picture where place does", function()
	for _, mode in { "cover", "contain", "stretch" } do
		local crop = { x = 0.5, y = 0, w = 0.5, h = 1 }
		local image = Crop.place(200, 100, 200, 100, crop, mode) :: any
		local g = Crop.geometry(crop, mode, 200, 100, 200, 100)
		near(g.m[1] * 200, image.w, mode .. " width")
		near(g.m[4] * 100, image.h, mode .. " height")
		near(g.m[5], image.x, mode .. " x")
		near(g.m[6], image.y, mode .. " y")
		eq(g.m[2], 0)
		eq(g.m[3], 0)
	end
	local fit = Crop.geometry({ x = 0.5, y = 0, w = 0.5, h = 1 }, "contain", 200, 100, 200, 100)
	eq(fit.clip.x, 50, "a Fit crop is clipped to its own box")
	eq(fit.clip.w, 100)
	eq(Crop.geometry(nil, "cover", 200, 100, 200, 100).clip, nil, "a whole picture filling the box needs no clip")
	eq(Crop.geometry({ x = 0, y = 0, w = 1, h = 1 }, "cover", 200, 100, nil, nil), nil, "no pixel size, no geometry")
end)
test("mirrored and rotated crops keep their turn in the geometry", function()
	local mirror = (Crop.from_transform({ -1, 0, 0, 1, 1, 0 })) :: any
	assert(mirror and mirror.m, "a mirrored crop carries its matrix")
	local g = Crop.geometry(mirror, "stretch", 200, 100, 200, 100)
	near(g.m[1], -1, "flipped across")
	near(g.m[5], 200, "from the right edge")
	-- a quarter turn clockwise of a 200x100 picture is a 100x200 crop: no squashing
	local turn = (Crop.from_transform({ 0, 1, -1, 0, 1, 0 })) :: any
	local r = Crop.geometry(turn, "cover", 100, 200, 200, 100)
	-- picture pixel (0,0) (its red corner) lands at the box's top right, (0,100) at its top left
	near(r.m[5], 100, "red corner x")
	near(r.m[6], 0, "red corner y")
	near(r.m[3] * 100 + r.m[5], 0, "green corner x")
	near(r.m[1] * 200 + r.m[5], 100, "blue corner x")
	near(r.m[2] * 200 + r.m[6], 200, "blue corner y")
	eq(r.clip, nil)
	local fit = Crop.geometry(turn, "contain", 200, 200, 200, 100)
	eq(fit.clip.x, 50, "a turned Fit crop is letterboxed at its turned aspect")
	eq(fit.clip.w, 100)
end)
test("turned crops export as picture layers; upright ones stay backgrounds", function()
	local q = function(x: string): string return '"' .. x .. '"' end
	local esc = function(x: string): string return (string.gsub(x, '"', "&quot;")) end
	local turned = { k = "image", src = "media:a", mode = "contain", crop = Crop.from_transform({ 0, 1, -1, 0, 1, 0 }), iw = 200, ih = 100 }
	local html = Crop.html_layers({ { k = "solid" }, turned }, { w = 200, h = 200 }, q, esc) :: string
	assert(html, "a layer for the turned picture")
	assert(string.find(html, "matrix%(0,1,%-1,0,100,0%)"), "the turn, inside the Fit box: " .. html)
	assert(string.find(html, "left:50px;top:0px;width:100px;height:200px;overflow:hidden", 1, true), "the Fit box clips it")
	assert(string.find(html, "url(&quot;media:a&quot;)", 1, true), "the url as the exporter quotes it")
	assert(string.find(html, "width:200px;height:100px", 1, true), "drawn at the picture's own pixel size")
	local upright = { k = "image", src = "media:a", mode = "cover", crop = { x = 0.5, y = 0, w = 0.5, h = 1 }, iw = 200, ih = 100 }
	eq(Crop.html_layers({ upright }, { w = 200, h = 100 }, q, esc), nil)
	eq(Crop.is_turned(upright), false)
	eq(Crop.is_turned({ k = "image", src = "x", crop = turned.crop }), false, "without a pixel size it can't be drawn turned")
	eq(Crop.fit_clip({ turned }, { w = 200, h = 200 }), nil, "no background padding for a turned layer")
end)
test("mirrored, rotated and stacked picture transforms survive the file format round trip exactly", function()
	local DesignFile = require("./engine/design_file")
	local mats = { { -1, 0, 0, 1, 1, 0 }, { 0, 1, -1, 0, 1, 0 }, { 1.5, 0.25, -0.25, 1.5, -0.3, -0.1 } }
	local doc = { version = "2.26", children = { {
		type = "rectangle", id = "r2", x = 0, y = 0, width = 100, height = 80,
		fill = {
			{ type = "image", url = "./images/a.png", mode = "fill", transform = mats[1] },
			{ type = "color", color = "#00ff0080" },
			{ type = "image", url = "./images/b.png", mode = "contain", transform = mats[2] },
			{ type = "image", url = "./images/c.png", mode = "stretch", transform = mats[3] },
		},
	} } }
	local lab = DesignFile.fromDesignFile(doc)
	assert(lab, "imported")
	local back = DesignFile.toDesignFile(lab, { form = "example" })
	local function find(list)
		for _, x in list do
			if x.id == "r2" then
				return x
			end
			if x.children then
				local f = find(x.children)
				if f then
					return f
				end
			end
		end
		return nil
	end
	local r = find(back)
	assert(r and type(r.fill) == "table", "node back")
	local images = {}
	for _, f in r.fill do
		if f.type == "image" then
			table.insert(images, f)
		end
	end
	eq(#images, 3, "every picture paint kept, in order")
	for i, f in images do
		for k = 1, 6 do
			near(f.transform[k], mats[i][k], `picture {i} matrix [{k}]`)
		end
	end
	eq(images[2].mode, "contain")
end)

-- 141: one owner per dropped file --------------------------------------------------------
local function drop_ctx()
	local edits, toasts = {}, {}
	local source = {
		did = "d1",
		page = { peek = function() return "p2" end },
		edit = function(ops, label, opts)
			table.insert(edits, { ops = ops, label = label })
			if opts and opts.done then
				opts.done(true, { ids = { "n1", "n2" } })
			end
		end,
		select = function() end,
	}
	local ctx = {
		source = source,
		selection = function() return {} end,
		api = function() return nil end,
		toast = function(title, body, tone)
			table.insert(toasts, { title = title, body = body, tone = tone })
		end,
	}
	return ctx, edits, toasts
end
test("a mixed drop delivers every file once: pictures here, the rest to lane 03", function()
	table.clear(FILE_SESSION_CALLS)
	table.clear(SERVICE_CALLS)
	local ctx, edits, toasts = drop_ctx()
	local files = {
		{ name = "a.png", path = "/x/a.png" }, { name = ("b" .. SavedNames.EXT), path = ("/x/b" .. SavedNames.EXT) }, { name = "c.ttf", path = "/x/c.ttf" },
		{ name = "d.txt", path = "/x/d.txt" }, { name = "e.SVG", path = "/x/e.SVG" },
	}
	Media.dispatch(ctx, files, { x = 10, y = 20 })
	eq(#edits, 1, "one edit, one undo step")
	eq(edits[1].label, "Place 2 files")
	local op = edits[1].ops[1]
	eq(op.op, "paste")
	eq(#op.clip.nodes, 2)
	eq(op.page, "p2", "on the current page")
	eq(#FILE_SESSION_CALLS, 1, "lane 03 is called once")
	local rest = FILE_SESSION_CALLS[1].files
	eq(#rest, 3)
	eq(rest[1].name, ("b" .. SavedNames.EXT))
	eq(rest[2].name, "c.ttf")
	eq(rest[3].name, "d.txt", "lane 03 refuses what nobody takes")
	eq(FILE_SESSION_CALLS[1].where, "editor")
	eq(FILE_SESSION_CALLS[1].ctx, ctx)
	local placed = 0
	for _, c in SERVICE_CALLS do
		if c.name == "image_put" or c.name == "p12_svg" then
			placed += 1
		end
	end
	eq(placed, 2, "each picture read and stored once")
	eq(#toasts, 0)
end)
test("pictures only: lane 03 is never called", function()
	table.clear(FILE_SESSION_CALLS)
	local ctx, edits = drop_ctx()
	Media.dispatch(ctx, { { name = "a.webp", path = "/a.webp" } }, nil)
	eq(#FILE_SESSION_CALLS, 0)
	eq(#edits, 1)
	eq(edits[1].label, "Place image")
end)
test("a refused read places the rest and says which file", function()
	local ctx, edits, toasts = drop_ctx()
	Media.dispatch(ctx, { { name = "ok.png", path = "/ok.png" }, { name = "locked.png", path = "/locked.png", refuse = true } }, nil)
	eq(#edits, 1)
	eq(#edits[1].ops[1].clip.nodes, 1)
	eq(#toasts, 1)
	eq(toasts[1].tone, "danger")
	assert(string.find(toasts[1].body, "locked", 1, true), toasts[1].body)
end)
test("every read refused: no edit, one message", function()
	local ctx, edits, toasts = drop_ctx()
	Media.dispatch(ctx, { { name = "x.png", path = "/x.png", refuse = true } }, nil)
	eq(#edits, 0)
	eq(#toasts, 1)
end)
test("drops outside the board use the last open board, or say no", function()
	Media.canvas = nil
	eq(Media.drop_media({ { name = "a.png" } }), false, "no board: lane 03 keeps its own path")
	local ctx, edits = drop_ctx()
	local handler = Media.drop_handler(ctx.source, function() return nil end, nil, function() return {} end, function(x, y)
		return x * 2, y * 2
	end)
	eq(Media.drop_media({ { name = "a.png", path = "/a.png" } }), true)
	eq(#edits, 1)
	handler({ { name = "b.gif", path = "/b.gif" } }, { local_x = 5, local_y = 6 })
	eq(#edits, 2)
	local box = edits[2].ops[1].clip.boxes[1]
	eq(box[1], 10 - 20, "centred on the mapped drop point")
end)
test("copied file names are recognised from file manager text", function()
	local n = Media.file_uris(("file:///home/u/a%20b.png\r\nfile:///home/u/c" .. SavedNames.EXT .. "\n"))
	eq(#n, 2)
	eq(n[2], ("c" .. SavedNames.EXT))
	eq(Media.file_uris("/home/u/x.svg")[1], "x.svg", "absolute paths too")
	eq(Media.file_uris("hello world"), nil)
	eq(Media.file_uris(""), nil)
end)

-- 142 vs lane 05: Ctrl+V of this window's own copy is the board's paste ------------------
test("a copy puts the layers on the system clipboard and remembers its clip", function()
	local ctx = drop_ctx()
	CLIPBOARD.types, CLIPBOARD.text = { ["image/png"] = "stale" }, "old"
	Media.last_mark = nil
	Media.on_copy(ctx, { "n1" })
	eq(CLIPBOARD.text, "{\"type\":\"frame\"}", "design file JSON as text")
	eq(CLIPBOARD.types["image/png"], nil, "an older picture can't win the next paste")
	local mark = CLIPBOARD.types[Media.MARK]
	assert(type(mark) == "string" and mark == Media.last_mark, "the clip is this window's own")
	eq(Media.on_paste(ctx), false, "so Ctrl+V leaves it to the board's paste")
	Media.on_copy(ctx, {})
	eq(CLIPBOARD.types[Media.MARK], mark, "nothing selected: the clipboard is untouched")
end)
test("pasting this window's own copy is left to the board (lane 05's page and replace)", function()
	local ctx, edits = drop_ctx()
	ctx.source.node = nil
	CLIPBOARD.types = { [Media.MARK] = "CLIP" }
	CLIPBOARD.text = "{}"
	Media.last_mark = "CLIP"
	eq(Media.on_paste(ctx), false, "the board pastes")
	eq(#edits, 0)
	Media.last_mark = "OTHER"
	eq(Media.on_paste(ctx), true, "another window's layers are pasted here")
	eq(#edits, 1)
	eq(edits[1].ops[1].page, "p2", "with the current page")
	CLIPBOARD.types = {}
	CLIPBOARD.text = "plain words"
	eq(Media.on_paste(ctx), false, "ordinary text is the board's")
	CLIPBOARD.text = "file:///tmp/a.png"
	local toasts = {}
	ctx.toast = function(t) table.insert(toasts, t) end
	eq(Media.on_paste(ctx), true, "copied pictures without a host reader: a message, no paste")
	eq(#toasts, 1)
end)
test("copied files are dispatched when the host can read them", function()
	table.clear(FILE_SESSION_CALLS)
	local ctx, edits = drop_ctx()
	CLIPBOARD.types, CLIPBOARD.text = {}, ""
	FakeClipboard.read_files = function()
		return { { name = "p.png", path = "/p.png" }, { name = ("d" .. SavedNames.EXT), path = ("/d" .. SavedNames.EXT) } }
	end
	eq(Media.on_paste(ctx), true)
	FakeClipboard.read_files = nil
	eq(#edits, 1)
	eq(#FILE_SESSION_CALLS, 1)
	eq(FILE_SESSION_CALLS[1].files[1].name, ("d" .. SavedNames.EXT))
end)

test("the picker preview draws the stored picture from Draw.images, keys in state", function()
	local Draw = STUBS["tab/draw"]
	local u = newproxy(true)
	getmetatable(u).__index = { w = 200, h = 100 }
	Draw.images.pic1 = u
	local node = Editor.thumb({ did = "d1" }, "./a.png", { type = "image", mode = "cover", transform = { 2, 0, 0, 1, -1, 0 } })
	eq(node.id, "picker-image-preview")
	local c = fake_canvas()
	node.draw(c, 50, 50)
	eq(c:kinds(), "clip,image,restore", "drawn from Draw.images")
	Draw.images.pic1 = nil
end)

test("the Image section reads its layer quietly and skips one that left the board", function()
	local any_fn = setmetatable({}, { __index = function() return function() return {} end end })
	setmetatable(FakeUI, { __index = function() return function(p) return p or {} end end })
	local scene_item = { box = { w = 200, h = 100 }, fill = { { k = "image", src = "img:pic1", mode = "cover", iw = 200, ih = 100 } } }
	local on_board = { by = { n1 = { it = scene_item } } }
	-- what the section was built from (peek) and what the board holds when its effect runs (get)
	local now = on_board
	local index = { peek = function() return on_board end, get = function() return now end }
	local toasting = 0
	local ctx = {
		L = any_fn, Kit = any_fn, toast = function() end, edit = function() end,
		api = function() return { index = index } end,
		source = { did = "d1", node = function() toasting += 1 end },
	}
	local function reads(): number
		local n = 0
		for _, c in SERVICE_CALLS do
			if c.name == "node" then
				n += 1
			end
		end
		return n
	end
	table.clear(SERVICE_CALLS)
	NODES.n1 = { type = "image", url = "./a.png", mode = "fill" }
	local ok, err = pcall(Editor.section, ctx, "n1")
	eq(reads(), 1, "read while it is on the board: " .. tostring(ok) .. " " .. tostring(err))
	NODES.n1 = nil
	table.clear(SERVICE_CALLS)
	pcall(Editor.section, ctx, "n1")
	eq(reads(), 1, "an undo the board hasn't caught up with: read, refused by the service")
	eq(toasting, 0, "never through the source's read, which toasts its failures")
	now = { by = {} }
	table.clear(SERVICE_CALLS)
	pcall(Editor.section, ctx, "n1")
	setmetatable(FakeUI, nil)
	eq(reads(), 0, "replaced or deleted on the board too: not read")
end)
test("Figma layers on the clipboard are left to lane 21, even with a picture beside them", function()
	local ctx, edits = drop_ctx()
	local u = newproxy(true)
	getmetatable(u).__index = { w = 10, h = 10 }
	CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.image = {}, "", u
	CLIPBOARD.html = '<meta charset="utf-8"><span data-buffer="<!--(figma)ZmlnLWtpd2k=(/figma)-->"></span>'
	eq(Media.on_paste(ctx), false)
	eq(#edits, 0, "no picture pasted")
	CLIPBOARD.html = '<img src="https://example.com/a.png">'
	eq(Media.is_figma(CLIPBOARD.html), false, "an ordinary picture's HTML is not Figma's")
	CLIPBOARD.html, CLIPBOARD.image = nil, nil
end)
test("a capture document dropped with pictures goes to lane 03 as a document", function()
	table.clear(FILE_SESSION_CALLS)
	local ctx = drop_ctx()
	Media.dispatch(ctx, { { name = "page.zcapture.json", path = "/c/page.zcapture.json" }, { name = "shot.png", path = "/c/shot.png" } }, nil)
	eq(#FILE_SESSION_CALLS, 1)
	eq(#FILE_SESSION_CALLS[1].files, 1)
	eq(FILE_SESSION_CALLS[1].files[1].name, "page.zcapture.json")
end)

-- Pasting with a selection: into the selected frame, else the page ---------------------------
local function select_ctx(selected: { string })
	local ctx, edits, toasts = drop_ctx()
	ctx.selection = function() return selected end
	local ix = {
		by = {
			f1 = { id = "f1", it = { t = "frame", d = 1 }, bounds = { 0, 0, 400, 300 } },
			r1 = { id = "r1", it = { t = "rectangle", d = 1 }, bounds = { 500, 500, 50, 50 } },
		},
		order = { "f1", "r1" },
	}
	local view = { x = 0, y = 0, zoom = 1 }
	ctx.api = function()
		return { index = { peek = function() return ix end }, view = { peek = function() return view end } }
	end
	return ctx, edits, toasts
end
test("an SVG pasted with one frame selected goes inside it, centred", function()
	local ctx, edits = select_ctx({ "f1" })
	CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.html, CLIPBOARD.image = {}, '<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"></svg>', nil, nil
	eq(Media.on_paste(ctx), true)
	eq(#edits, 1)
	local op = edits[1].ops[1]
	eq(op.parent, "f1", "into the selected frame")
	eq(op.page, nil, "a frame's child needs no page")
	local box = op.clip.boxes[1]
	eq(box[1], 200 - 15, "centred in the frame")
	eq(box[2], 150 - 15)
end)
test("a picture pasted with a non-frame or several layers selected goes on the current page", function()
	local was = Media.encode
	Media.encode = function(_bitmap, done) done("iVBORw0KGgo=", 40, 20) end
	local u = newproxy(true)
	getmetatable(u).__index = { w = 40, h = 20 }
	for _, sel in { { "r1" }, { "f1", "r1" } } do
		local ctx, edits = select_ctx(sel)
		CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.html, CLIPBOARD.image = {}, "", nil, u
		eq(Media.on_paste(ctx), true)
		eq(#edits, 1, "one placement, one undo step")
		local op = edits[1].ops[1]
		eq(op.parent, nil, "not into a non-frame")
		eq(op.page, "p2", "on the current page")
		eq(edits[1].label, "Paste image")
	end
	Media.encode = was
	CLIPBOARD.image = nil
end)

-- P0: cross-window Lab clips without a JSON decoder in the window ---------------------------
test("the window never decodes clip JSON: the service reads it and one paste follows", function()
	local zstub = STUBS["zeron"]("design-lab")
	eq(zstub.json, nil, "the window SDK has no json")
	local ctx, edits, toasts = select_ctx({ "f1" })
	table.clear(SERVICE_CALLS)
	CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.html, CLIPBOARD.image = { [Media.MARK] = "CLIP" }, "{}", nil, nil
	Media.last_mark = nil
	eq(Media.on_paste(ctx), true, "another window's layers are this lane's")
	eq(#edits, 1, "one paste edit, one undo step")
	local op = edits[1].ops[1]
	eq(op.op, "paste")
	eq(op.clip.nodes[1].id, "x")
	eq(op.into, "f1", "into the selection, as the board's paste")
	eq(op.page, "p2", "with the current page")
	eq(#toasts, 0)
	local reads = 0
	for _, c in SERVICE_CALLS do
		reads += if c.name == "p12_clip" then 1 else 0
	end
	eq(reads, 1)
end)
test("corrupt, empty or oversized clips are refused with a message and nothing else is pasted", function()
	local Ext = require("./engine/ext/p12_media")
	CLIP_TEXTS.NONODES = { zeronDesignClip = 1, nodes = {} }
	CLIP_TEXTS.BADBOX = { zeronDesignClip = 1, nodes = { { type = "frame" } }, boxes = { { 0, 0, "x", 1 } } }
	CLIP_TEXTS.NOTLAB = { nodes = { { type = "frame" } } }
	CLIP_TEXTS.MISMATCH = { zeronDesignClip = 1, nodes = { { type = "frame" } }, detached = {} }
	CLIP_TEXTS.NAN = { zeronDesignClip = 1, nodes = { { type = "frame" } }, boxes = { { 0 / 0, 0, 1, 1 } } }
	for _, text in { "garbage", "NONODES", "BADBOX", "NOTLAB", "MISMATCH", "NAN" } do
		local clip, why = Ext.read_clip(fake_decode, text)
		eq(clip, nil, text)
		assert(type(why) == "string", text .. " says why")
		local ctx, edits, toasts = drop_ctx()
		local u = newproxy(true)
		getmetatable(u).__index = { w = 10, h = 10 }
		-- a picture and SVG text beside the bad clip must not be pasted instead
		CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.image = { [Media.MARK] = text }, "<svg xmlns='http://www.w3.org/2000/svg'/>", u
		eq(Media.on_paste(ctx), true, text .. ": handled")
		eq(#edits, 0, text .. ": nothing pasted")
		eq(#toasts, 1, text .. ": one message")
	end
	eq((Ext.read_clip(fake_decode, "")), nil, "empty")
	eq((Ext.read_clip(fake_decode, nil)), nil, "absent")
	local big = string.rep("x", Ext.MAX_CLIP + 1)
	local clip, why = Ext.read_clip(function() error("must not decode") end, big)
	eq(clip, nil)
	assert(string.find(why :: string, "too large"), "oversized: refused before decoding")
	local ctx, edits, toasts = drop_ctx()
	table.clear(SERVICE_CALLS)
	Media.paste_clip(ctx, big)
	eq(#SERVICE_CALLS, 0, "an oversized clip isn't even sent to the service")
	eq(#toasts, 1)
	CLIPBOARD.image = nil
end)
test("mixed clipboards: Figma first, then Lab layers, files, SVG, a picture, then text", function()
	local was = Media.encode
	Media.encode = function(_bitmap, done) done("iVBORw0KGgo=", 40, 20) end
	local u = newproxy(true)
	getmetatable(u).__index = { w = 40, h = 20 }
	local svg = "<svg xmlns='http://www.w3.org/2000/svg' width='30' height='30'/>"
	local figma = '<meta charset="utf-8"><span data-buffer="<!--(figma)ZmlnLWtpd2k=(/figma)-->"></span>'
	local cases = {
		{ "Figma beside everything", { [Media.MARK] = "CLIP" }, svg, figma, u, false, nil },
		{ "Lab layers beside SVG and a picture", { [Media.MARK] = "CLIP" }, svg, nil, u, true, "Paste" },
		{ "SVG beside a picture", {}, svg, nil, u, true, "Paste SVG" },
		{ "a picture alone", {}, "", nil, u, true, "Paste image" },
		{ "plain text", {}, "hello", nil, nil, false, nil },
	}
	for _, c in cases do
		local ctx, edits = drop_ctx()
		Media.last_mark = nil
		CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.html, CLIPBOARD.image = c[2], c[3], c[4], c[5]
		eq(Media.on_paste(ctx), c[6], c[1])
		eq(#edits, if c[7] then 1 else 0, c[1] .. ": one import at most")
		if c[7] then
			eq(edits[1].label, c[7], c[1])
		end
	end
	Media.encode = was
	CLIPBOARD.html, CLIPBOARD.image = nil, nil
end)

-- The board paste of an empty-clipboard Ctrl+V: the editor's hook (tab/p12_host.luau, attached by
-- the Shell) else the plain paste; nothing once the editor has closed.
do
	local function editor(name: string): any
		local edits = {}
		local page = { v = "p1" }
		function page:peek()
			return self.v
		end
		local ctx: any = { name = name, toast = function() end, selection = function() return {} end }
		ctx.source = { did = "d1", page = page, edit = function(ops, label, eo)
			table.insert(edits, { ops = ops, label = label })
			if eo and eo.done then
				eo.done(true, {})
			end
		end }
		return ctx, edits, page
	end
	test("board paste without editor hooks is the plain paste, once, at the key's target and page", function()
		local ctx, edits = editor("a")
		Media.board_paste(ctx, "f1", "p1")
		eq(#edits, 1, "one edit")
		eq(edits[1].label, "Paste")
		eq(edits[1].ops[1].into, "f1")
		eq(edits[1].ops[1].page, "p1")
	end)
	test("board paste through the editor's hooks: lane 14's paste on this editor's view, plain as its fallback", function()
		table.clear(STUB_LIB_CALLS)
		local ctx, edits = editor("a")
		local release = Host.attach(ctx)
		Media.board_paste(ctx, "f1", "p1")
		eq(#STUB_LIB_CALLS, 1, "one library paste")
		eq(#edits, 0, "no edit before lane 14 answers")
		local call = STUB_LIB_CALLS[1]
		eq(call.into, "f1")
		eq(rawget(call.source, "lib_editor"), "e-a", "this editor's view")
		call.fallback()
		eq(#edits, 1, "lane 14's fallback is the plain paste")
		release()
		eq(Media.editor_alive(ctx), false, "closed")
		Media.board_paste(ctx, "f1", "p1")
		eq(#STUB_LIB_CALLS, 1, "nothing asked once closed")
		eq(#edits, 1, "nothing pasted once closed")
	end)
	test("board paste after the page changed keeps the key's page and this editor's view", function()
		table.clear(STUB_LIB_CALLS)
		local ctx, _, page = editor("b")
		Host.attach(ctx)
		page.v = "p9"
		Media.board_paste(ctx, nil, "p1")
		local call = STUB_LIB_CALLS[1]
		eq(call.page, "p1", "the key's page")
		eq(rawget(call.source, "lib_editor"), "e-b", "this editor's view")
		eq(call.source.did, "d1", "the source behind it")
	end)
	test("two editors on one source keep their own hooks", function()
		table.clear(STUB_LIB_CALLS)
		local a = editor("a")
		local b = editor("b")
		b.source = a.source
		local rel_a = Host.attach(a)
		Host.attach(b)
		rel_a()
		Media.board_paste(a, nil, "p1")
		Media.board_paste(b, nil, "p1")
		eq(#STUB_LIB_CALLS, 1, "only the open editor asks")
		eq(rawget(STUB_LIB_CALLS[1].source, "lib_editor"), "e-b")
	end)
end

-- The window's services from other lanes (tab/p12_host.luau provides them; the media clipboard
-- requires none of them, since each reaches it back) --------------------------------------------
test("without lanes 03 and 08: pictures still land, other files get a message, Ctrl+V goes on", function()
	Media.provide({})
	table.clear(FILE_SESSION_CALLS)
	local ctx, edits, toasts = drop_ctx()
	Media.dispatch(ctx, { { name = "a.png", path = "/x/a.png" }, { name = ("b" .. SavedNames.EXT), path = ("/x/b" .. SavedNames.EXT) } }, nil)
	eq(#edits, 1, "the picture placed")
	eq(#FILE_SESSION_CALLS, 0)
	eq(#toasts, 1)
	eq(toasts[1].title, "1 file(s) not supported here")
	CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.html, CLIPBOARD.image = {}, "<svg xmlns='http://www.w3.org/2000/svg'></svg>", nil, nil
	eq(Media.on_paste(ctx), true, "no in-app clipboard to defer to: the SVG is pasted")
	CLIPBOARD.text = ""
	Host.provide()
	Media.dispatch(ctx, { { name = ("b" .. SavedNames.EXT), path = ("/x/b" .. SavedNames.EXT) } }, nil)
	eq(#FILE_SESSION_CALLS, 1, "provided again: lane 03 opens it")
	eq(FILE_SESSION_CALLS[1].where, "editor")
	eq(FILE_SESSION_CALLS[1].ctx, ctx)
end)
test("the board's newer in-app copy wins over everything on the system clipboard", function()
	local ia = STUBS["tab/ia_clip"]
	local was = ia.newer
	ia.newer = function()
		return true
	end
	table.clear(SERVICE_CALLS)
	local ctx, edits = drop_ctx()
	for _, set in {
		function() CLIPBOARD.types, CLIPBOARD.text = { [Media.MARK] = "other-window" }, "" end,
		function() CLIPBOARD.types, CLIPBOARD.text = {}, "<svg xmlns='http://www.w3.org/2000/svg'></svg>" end,
		function() CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.image = {}, "", "img" end,
	} do
		set()
		eq(Media.on_paste(ctx), false, "the board pastes its own copy")
	end
	eq(#edits, 0)
	eq(#SERVICE_CALLS, 0, "nothing read or stored")
	ia.newer = was
	CLIPBOARD.types, CLIPBOARD.text, CLIPBOARD.image = {}, "", nil
	table.clear(SERVICE_CALLS)
	CLIPBOARD.types = { [Media.MARK] = "other-window" }
	eq(Media.on_paste(ctx), true, "not newer: the other window's clip is pasted")
	CLIPBOARD.types = {}
end)
test("two editors on one source share the window's services; a late close stops only its own", function()
	table.clear(FILE_SESSION_CALLS)
	local a, ea = drop_ctx()
	local b, eb = drop_ctx()
	b.source = a.source
	local rel_a = Host.attach(a)
	Host.attach(b)
	rel_a()
	eq(Media.editor_alive(a), false)
	eq(Media.editor_alive(b), true)
	Media.dispatch(b, { { name = "p.png", path = "/p.png" }, { name = ("d" .. SavedNames.EXT), path = ("/d" .. SavedNames.EXT) } }, nil)
	eq(#FILE_SESSION_CALLS, 1, "lane 03 once, for the other editor")
	eq(FILE_SESSION_CALLS[1].ctx, b)
	eq(#FILE_SESSION_CALLS[1].files, 1)
	eq(FILE_SESSION_CALLS[1].files[1].name, ("d" .. SavedNames.EXT), "the picture not delegated")
	eq(#ea + #eb, 1, "one placement")
end)

print(`p12 media: {passed} passed, {failed} failed`)
if failed > 0 then
	error(`{failed} failed`)
end
