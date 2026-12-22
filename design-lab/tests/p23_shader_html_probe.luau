--!nonstrict
-- Lane 23 probe in an assembled copy (01 + 12 + 15 + 23, copied to
-- <copy>/engine/ by tests/p23_shader_html_test.py): shader effects in
-- Export.html through engine/shader_html.luau, and the slide delivery's notes.
-- Prints "ok"/"FAIL" lines, then @@<key> sections (pages and expected boxes)
-- for the browser check.
local Text = require("./text")
Text.use(function(s, o)
	return #s * (o.size or 16) * 0.55, (o.line_height or (o.size or 16) * 1.25)
end)
local Export = require("./export")
local Scene = require("./scene")
local Layout = require("./layout")
local Resolve = require("./resolve")
local S = require("./lab_shader")
local H = require("./shader_html")
local Ext = require("./ext/p23_slides")

local passed, failed = 0, 0
local function check(name: string, fn: () -> ())
	local ok, e = pcall(fn)
	if ok then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(e))
	end
end
local function has(s, sub, what)
	assert(string.find(s, sub, 1, true), (what or "") .. ": expected " .. sub)
end
local function hasnt(s, sub, what)
	assert(not string.find(s, sub, 1, true), (what or "") .. ": unexpected " .. sub)
end

local SRC1 = "/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(1.0); }\n"
local SRC2 = "/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(0.5); }\n"
local K1, K2 = S.hash(SRC1), S.hash(SRC2)
S._remember(K1, SRC1)
S._remember(K2, SRC2)
local function fx(key)
	return { type = "shader", url = "shaders/" .. key .. ".glsl", labKey = key, uniforms = {} }
end

local function text(id, s, x, y)
	return { id = id, type = "text", name = id, x = x or 4, y = y or 4, content = s, fontFamily = "Inter", fontSize = 12, fill = "#ffffff" }
end
local function box(id, x, y, w, h, extra)
	local n = { id = id, type = "frame", name = id, x = x, y = y, width = w, height = h, fill = "#38bdf8", children = {} }
	for k, v in extra or {} do
		n[k] = v
	end
	return n
end

-- The design. `still(id)` gives an effect's labStill (or nil).
local function design(still: (string) -> string?): any
	local function e(id, list)
		local out = {}
		for i, f in list do
			local c = table.clone(f)
			if i == 1 then
				c.labStill = still(id)
			end
			out[i] = c
		end
		return out
	end
	local page = box("page", 0, 0, 900, 640, { fill = "#0f172a", children = {
		box("card", 40, 40, 240, 160, { effect = e("card", { fx(K1) }), children = { text("label", "Inside") } }),
		box("after", 320, 40, 120, 160, { fill = "#22c55e" }),
		box("turned", 120, 280, 160, 80, { rotation = 30, effect = e("turned", { fx(K1) }), children = { text("tt", "TurnedText") } }),
		box("flipped", 470, 260, 120, 80, { flipX = true, effect = e("flipped", { fx(K1) }), children = { text("ft", "FlipText") } }),
		box("stack", 470, 40, 150, 100, { effect = e("stack", { fx(K1), fx(K2) }), children = { text("st", "StackText") } }),
		box("row", 40, 460, 420, 100, { layout = "horizontal", gap = 10, fill = "#1e293b", children = {
			box("ra", 0, 0, 100, 80, { fill = "#f97316" }),
			box("rfx", 0, 0, 120, 80, { effect = e("rfx", { fx(K1) }), children = { text("rt", "RowText") } }),
			box("rb", 0, 0, 100, 80, { fill = "#a855f7" }),
		} }),
		box("outer", 500, 400, 220, 160, { effect = e("outer", { fx(K1) }), children = {
			box("inner", 20, 20, 100, 60, { effect = e("inner", { fx(K2) }), children = { text("it", "InnerText") } }),
		} }),
		box("tilt", 700, 200, 120, 120, { rotation = 15, fill = "#334155", children = {
			box("tiltc", 10, 10, 60, 40, { effect = e("tiltc", { fx(K1) }), children = { text("tc", "TiltText") } }),
		} }),
		box("stale1", 300, 220, 90, 40, { effect = e("stale1", { fx(K1) }), children = { text("sx", "StaleText") } }),
		box("nost", 300, 380, 90, 40, { effect = e("nost", { fx(K1) }), children = { text("nx", "NoStillText") } }),
		box("unl", 160, 400, 90, 40, { effect = e("unl", { fx(K1) }), children = { text("ux", "UnlinkedText") } }),
		box("tail", 760, 580, 60, 40, { fill = "#eab308" }),
	} })
	local rootfx = box("rootfx", 0, 700, 200, 100, { effect = e("rootfx", { fx(K1) }), children = { text("rx", "RootText") } })
	-- Interactive component: the "On" member's glow has an effect
	local m1 = box("m1", 1000, 0, 120, 60, { reusable = true, variant = { set = "Sw", props = { On = false } }, fill = "#cbd5e1",
		interactions = { { trigger = "click", actions = { { action = "changeTo", to = "m2" } } } },
		children = { box("knob", 4, 4, 52, 52, { fill = "#ffffff" }) } })
	local m2 = box("m2", 1200, 0, 120, 60, { reusable = true, variant = { set = "Sw", props = { On = true } }, fill = "#22c55e",
		interactions = { { trigger = "click", actions = { { action = "changeTo", to = "m1" } } } },
		children = { box("glow", 60, 4, 52, 52, { effect = e("glow", { fx(K1) }), children = { text("gx", "GlowText") } }) } })
	local home = box("home", 0, 900, 390, 300, { fill = "#f8fafc", children = {
		{ id = "sw1", type = "instance", ref = "m1", x = 20, y = 20 },
		box("below", 20, 120, 200, 40, { fill = "#0ea5e9" }),
	} })
	return { children = { page, rootfx, m1, m2, home } }
end

local function deep(v)
	if type(v) ~= "table" then
		return v
	end
	local c = {}
	for k, x in v do
		c[k] = deep(x)
	end
	return c
end

-- Pass 1: every output layer's live id (as the board computes it) and box,
-- per source id, from the scene of each laid-out root (Instances' members too).
local outputs = {}
local function scan(doc)
	local d = deep(doc)
	local roots = Resolve.new(d):roots(d)
	Layout.run(roots)
	for _, r in roots do
		for _, it in Scene.items(r, {}) do
			if it.fxo then
				outputs[it.fxo] = { live = it.fill[1].live, box = it.box, root = r.id }
			end
		end
	end
end
scan(design(function()
	return nil
end))
-- (the glow inside the Instance shows only in the "On" state: its member's own scene)
assert(outputs.glow, "the member's glow has an output layer")

local function url_for(id, sig)
	return "lab:custom/" .. K1 .. ".5f3e9a" .. string.sub(S.hash(id), 1, 6) .. "-" .. sig
end
local URL = {}
local function still(id)
	local o = outputs[id]
	if id == "nost" or not o then
		return nil
	end
	local sig = S.still_sig(o.live)
	if id == "stale1" then
		sig = "0000000000"
	end
	URL[id] = url_for(id, sig)
	return URL[id]
end
local DOC = design(still)
local LINKS = {}
for id, u in URL do
	if id ~= "unl" then
		LINKS[u] = "img:pic-" .. id
	end
end

local FLAT = { "card", "turned", "flipped", "stack", "rfx", "outer", "tiltc", "rootfx" }
local KEPT = { stale1 = "stale", nost = "missing", unl = "missing" }

local function export(ids, opts)
	opts.shaderLinks = LINKS
	opts.layerIds = true
	return Export.html(deep(DOC), ids, opts), opts
end

local function rule(html, id)
	local cls = string.match(html, '<%w+ class="([%w%-]+)[^"]*" data%-id="' .. id .. '"')
	assert(cls, "an element for " .. id)
	local body = string.match(html, "%." .. string.gsub(cls, "%-", "%%-") .. " {(.-)}")
	assert(body, "a rule for " .. id)
	return body
end

local MODES = {
	{ "page css", { "page" }, {} },
	{ "fragment css", { "page" }, { scaffold = false } },
	{ "fragment tailwind", { "page" }, { scaffold = false, css = "tailwind" } },
	{ "page tailwind (twcss)", { "page" }, { css = "tailwind", twcss = true } },
	{ "prototype", nil, { prototype = true } },
}
local pages = {}
for _, m in MODES do
	local name, ids, o = m[1], m[2], m[3]
	local html, opts
	check(name .. ": exports", function()
		html, opts = export(ids, o)
		assert(type(html) == "string" and #html > 0)
	end)
	if not html then
		continue
	end
	pages[name] = html
	check(name .. ": no output layer, no picture key, every ordinary layer", function()
		hasnt(html, "~fx")
		hasnt(html, "img:")
		hasnt(html, "missing:")
		for _, id in { "page", "after", "row", "ra", "rb", "tilt", "tail" } do
			has(html, 'data-id="' .. id .. '"', id)
		end
	end)
	check(name .. ": a current still replaces its subtree, under the layer's own id", function()
		for _, id in FLAT do
			if id ~= "rootfx" then
				has(html, 'data-id="' .. id .. '"', id)
				has(html, URL[id], id .. "'s still")
			end
		end
		for _, t in { "Inside", "TurnedText", "FlipText", "StackText", "RowText", "InnerText", "TiltText" } do
			hasnt(html, t, "flattened content")
		end
		hasnt(html, 'data-id="inner"', "the nested effect goes with its parent's still")
		hasnt(html, 'data-id="label"', "children left out")
	end)
	check(name .. ": without a current, linked still the content stays", function()
		for _, t in { "StaleText", "NoStillText", "UnlinkedText" } do
			has(html, t)
		end
		hasnt(html, URL.stale1, "the stale still")
		hasnt(html, URL.unl, "the unlinked still")
		local n = H.notes(opts)
		local kept = {}
		for _, k in n.kept do
			kept[k.id] = k.reason
		end
		for id, why in KEPT do
			assert(kept[id] == why, `{id}: {tostring(kept[id])}, wanted {why}`)
		end
		local flat = {}
		for _, f in n.flat do
			flat[f.id] = f.src
		end
		for _, id in FLAT do
			if id ~= "rootfx" then
				assert(flat[id] == URL[id], id .. " noted flat")
			end
		end
	end)
	check(name .. ": sibling order kept", function()
		local function at(id)
			return (assert(string.find(html, 'data-id="' .. id .. '"', 1, true), id))
		end
		assert(at("card") < at("after") and at("after") < at("turned"), "card, after, turned")
		assert(at("ra") < at("rfx") and at("rfx") < at("rb"), "row order")
		assert(at("stale1") < at("nost") and at("unl") < at("tail"), "later siblings")
	end)
	if o.css ~= "tailwind" then
		check(name .. ": one placement, no second turn or flip, opacity once", function()
			local c = rule(html, "card")
			hasnt(c, "transform", "upright card")
			has(c, "100% 100%", "the still stretched over the box")
			for _, id in { "turned", "flipped", "tiltc" } do
				local r = rule(html, id)
				has(r, "transform: matrix(", id)
				hasnt(r, "rotate(", id)
				hasnt(r, "scale(", id)
			end
			hasnt(rule(html, "rfx"), "transform", "upright in the flow")
			hasnt(rule(html, "rfx"), "display: flex", "no layout of its own")
		end)
	else
		check(name .. ": no picture key in classes, the placement is written", function()
			for cls in string.gmatch(html, 'class="([^"]*)"') do
				hasnt(cls, "img:", "class")
				if o.twcss then
					-- (a whole page: pictures in class rules of their own)
					hasnt(cls, "url(", "class")
				end
			end
			has(html, "matrix(", "the turned still's matrix")
		end)
	end
end

check("prototype: a variant state's effect gets its still in its own section", function()
	local html = pages.prototype
	has(html, 'data-id="sw1"', "the Instance")
	has(html, URL.glow, "the On member's glow still")
	hasnt(html, "GlowText", "its content left out")
	has(html, 'data-id="below"', "the sibling after the Instance")
end)

check("root with an effect: one picture at the page's root", function()
	local html, opts = export({ "rootfx" }, {})
	has(html, 'data-id="rootfx"')
	has(html, URL.rootfx)
	hasnt(html, "RootText")
	hasnt(html, "~fx")
	hasnt(rule(html, "rootfx"), "transform")
	assert(H.notes(opts).flat[1].id == "rootfx")
	pages.root = html
end)

check("M.items: the given list untouched, counts consistent, no output layers", function()
	local d = deep(DOC)
	local roots = Resolve.new(d):roots(d)
	Layout.run(roots)
	local items = Scene.items(roots[1], {})
	local before = {}
	for i, it in items do
		before[i] = { it, it.n, it.fill, it.fxl }
	end
	local opts = { shaderLinks = LINKS }
	H.begin(d, opts)
	local out = H.items(items, opts)
	assert(#before == #items, "same length")
	for i, b in before do
		assert(items[i] == b[1] and items[i].n == b[2] and items[i].fill == b[3] and items[i].fxl == b[4], "item " .. i .. " unchanged")
	end
	local index = {}
	for i, it in out do
		assert(it.fxo == nil and it.fxl == nil and it.fxs == nil, "no output layer or marks")
		index[it.id] = i
	end
	-- each item's n is exactly its descendants that follow it
	for i, it in out do
		local count, j = 0, i + 1
		while j <= #out do
			local p, inside = out[j].p, false
			while p do
				if p == it.id then
					inside = true
					break
				end
				local pi = index[p]
				p = pi and out[pi].p
			end
			if not inside then
				break
			end
			count += 1
			j += 1
		end
		assert((it.n or 0) == count, `{it.id}: n={it.n} but {count} descendants follow`)
	end
	assert(index.card and out[index.card].n == 0 and out[index.card].labFlat == URL.card)
	assert(index.stale1 and out[index.stale1].n == 1, "kept subtree")
end)

check("delivery: embedded and relative stills, notes with names", function()
	local function io_for(log)
		return {
			export = function(doc, ids, opts)
				opts.shaderLinks = LINKS
				return Export.html(doc, ids, opts)
			end,
			timeline = function()
				return nil
			end,
			image = function(url)
				local key = LINKS[url]
				if key then
					return { key = string.sub(key, 5), mime = "image/png", base64 = "U1RJTEw=" }
				end
				return nil
			end,
			write = function(path, data, b64)
				table.insert(log, path)
				return "/scratch/out/" .. path
			end,
		}
	end
	local d = { did = "d1", name = "Shaders", doc = deep(DOC) }
	local out = Ext.build(d, { did = "d1", ids = { "page" }, assets = "embed", motion = false }, io_for({}))
	local text = {}
	for _, p in out.preflight do
		table.insert(text, p.level .. ":" .. p.text)
	end
	local all = table.concat(text, "\n")
	has(out.html, 'url("data:image/png;base64,U1RJTEw=")', "embedded still")
	for _, id in FLAT do
		if id ~= "rootfx" then
			hasnt(out.html, URL[id], id .. " resolved")
		end
	end
	hasnt(out.html, "img:")
	has(all, "info:7 shader effects exported as a still")
	has(all, "warn:Shader effect with no still yet, exported as its plain content: nost, unl")
	has(all, "warn:Shader effect with an out-of-date still, exported as its plain content: stale1")
	hasnt(all, "left out: HTML can't run them")
	local log = {}
	local rel = Ext.build(d, { did = "d1", ids = { "page" }, assets = "relative", target = "folder", folder = "shaders", motion = false }, io_for(log))
	assert(rel.path, "written")
	local wrote = table.concat(log, ",")
	has(wrote, "assets/pic-card.png", "the still beside the page")
	print("@@delivery\n" .. all .. "\n@@end")
end)

check("delivery: a still the Design no longer has is said, not dropped", function()
	local d = { did = "d1", name = "Shaders", doc = deep(DOC) }
	local io = {
		export = function(doc, ids, opts)
			opts.shaderLinks = LINKS
			return Export.html(doc, ids, opts)
		end,
		timeline = function()
			return nil
		end,
		image = function(url)
			if url == URL.card then
				return nil -- (the picture row is gone)
			end
			return if LINKS[url] then { key = "k", mime = "image/png", base64 = "U1RJTEw=" } else nil
		end,
	}
	local out = Ext.build(d, { did = "d1", ids = { "page" }, assets = "embed", motion = false }, io)
	local all = {}
	for _, p in out.preflight do
		table.insert(all, p.level .. ":" .. p.text)
	end
	local s = table.concat(all, "\n")
	has(s, "warn:1 shader effect still was not found. References kept as they were")
	has(out.html, URL.card, "its reference kept")
end)

-- boxes for the browser: each flattened layer's upright box, from its root's top-left
local roots_at = {}
for _, r in DOC.children do
	roots_at[r.id] = { x = r.x, y = r.y }
end
local lines = {}
for _, id in FLAT do
	local o = outputs[id]
	local r = roots_at[o.root]
	table.insert(lines, string.format("%s %s %.3f %.3f %.3f %.3f", id, o.root, o.box.x - r.x, o.box.y - r.y, o.box.w, o.box.h))
end
print("@@boxes\n" .. table.concat(lines, "\n") .. "\n@@end")
for name, html in pages do
	print("@@page:" .. name .. "\n" .. html .. "\n@@end")
end
print(`p23_shader_html_probe: {passed} passed, {failed} failed`)
