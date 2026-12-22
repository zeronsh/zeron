--!nonstrict
-- Lane 20: web captures into layers (engine/dom_import), the service import
-- with sources and undo (engine/ext/p20_dom), comparison (engine/dom_compare).
-- Run from anywhere: luau design-lab/tests/dom_import_test.luau
-- Needs the assembled plugin at design-lab/build/design-lab (a link to a
-- private copy is enough). The fixture capture comes from
-- tests/dom/bridge_test.cjs --write (headless Chromium on tests/dom/fixture.html).

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local RealDesigns = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Edit = require(ENGINE .. "edit")
local Svg = require(ENGINE .. "svg")
local Text = require(ENGINE .. "text")
local Import = require(ENGINE .. "dom_import")
local Compare = require(ENGINE .. "dom_compare")
local Dom = require(ENGINE .. "ext/p20_dom")
local CAPTURE = require("./dom/fixture_capture")

Text.use(function(s: string, o: any)
	return #s * o.size * 0.56, o.line_height or o.size * 1.2
end)

local zeron = S.zeron
S.use("one")
RealDesigns.init(zeron)
Images.init(zeron)
S.Designs = RealDesigns
local json = zeron.json
local test, eq, ok, has = S.test, S.eq, S.ok, S.has

-- Designs as the import uses it, in memory (commit and rollback as the
-- svg_target test does); Images is the real module over the fake database.
local function copy(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		o[k] = copy(x)
	end
	return o
end
local Store = { designs = {}, order = {}, kv = {}, n = 0, commits = {}, rollbacks = 0 }
function Store.create(name, doc)
	Store.n += 1
	local d = { did = "dl" .. Store.n, name = name or "Untitled design", version = 0, doc = doc or { version = "1.0", children = {} }, rootv = {} }
	d.doc.children = d.doc.children or {}
	d.saved = copy(d.doc)
	Store.designs[d.did] = d
	table.insert(Store.order, d.did)
	return d
end
function Store.get(did)
	return assert(Store.designs[did], "not_found: no Design " .. tostring(did))
end
function Store.delete(did)
	Store.designs[did] = nil
	table.remove(Store.order, table.find(Store.order, did))
end
function Store.list()
	local out = {}
	for _, did in Store.order do
		table.insert(out, { did = did })
	end
	return out
end
function Store.kv_get(k)
	return copy(Store.kv[k])
end
function Store.kv_set(k, v)
	Store.kv[k] = copy(json.decode(json.encode(v)))
end
function Store.commit(d, label, by, chat)
	d.version += 1
	d.saved = copy(d.doc)
	table.insert(Store.commits, { did = d.did, label = label, by = by, chat = chat })
	local roots = {}
	for _, n in d.doc.children do
		roots[n.id] = d.version
	end
	return { version = d.version, roots = roots, seq = #Store.commits }
end
function Store.rollback(d)
	Store.rollbacks += 1
	d.doc = copy(d.saved)
end
local Designs = Store

local function deps(): any
	return { Edit = Edit, Designs = Store, Images = Images, Svg = Svg, Text = Text, json = json, now = function() return 1700000000 end }
end
local function cap(): any
	return json.decode(CAPTURE)
end
local function walk(n: any, f: (any, any?) -> (), parent: any?)
	f(n, parent)
	for _, c in (n.children or {}) do
		walk(c, f, n)
	end
end
local function find(n: any, pred: (any) -> boolean): any?
	local hit = nil
	walk(n, function(x)
		if not hit and pred(x) then
			hit = x
		end
	end)
	return hit
end
local function count(n: any): number
	local k = 0
	walk(n, function()
		k += 1
	end)
	return k
end
local function near(a: any, b: number, what: string)
	if type(a) ~= "number" or math.abs(a - b) > 0.02 then
		error(`{what}: expected ~{b}, got {tostring(a)}`, 2)
	end
end

-- ── the converter alone ──────────────────────────────────────────────────

test("convert: a page Frame with flattened wrappers, paints, text and sources", function()
	local layer, sources, warnings, stats = Import.convert(cap(), {})
	ok(layer, "layer")
	eq(layer.type, "frame"); eq(layer.name, "Northwind Fixture"); eq(layer.x, 0); eq(layer.clip, true)
	eq(layer.width, 900)
	eq(#sources, count(layer), "one source per layer, pre-order")
	eq(stats.layers, #sources)
	ok(stats.flattened > 3, "paintless wrappers flattened")
	local card = find(layer, function(n) return n.name == "PlanCard" end)
	ok(card, "component name used for the layer")
	eq(card.width, 200); eq(card.height, 120); eq(card.cornerRadius, 14)
	eq(card.stroke.thickness, 2); eq(card.stroke.fill, "#111827"); eq(card.stroke.align, "inside")
	eq(card.effect[1].type, "shadow"); eq(card.effect[1].blur, 24); eq(card.effect[1].spread, -4); eq(card.effect[1].color, "#00000040")
	local g = card.fill
	eq(g.type, "gradient"); eq(g.gradientType, "linear"); eq(g.rotation, -90)
	eq(g.colors[1].color, "#FF0000"); eq(g.colors[2].color, "#0000FF")
	local solo = find(layer, function(n) return n.name == "article#plan-solo" end)
	ok(type(solo.fill) == "string" and #solo.fill == 7, "oklch background as hex")
	eq(solo.stroke.thickness.bottom, 3); eq(solo.stroke.thickness.top, 0); eq(solo.stroke.dashPattern[1], 9)
	local h1 = find(layer, function(n) return n.type == "text" and n.content == "GROCERIES PLANNED" end)
	eq(h1.fontSize, 40); eq(h1.fontWeight, 700); near(h1.lineHeight, 1.2, "line height"); eq(h1.letterSpacing, -1)
	eq(h1.fontFamily, "Inter"); eq(h1.textGrowth, "auto"); eq(h1.fill, "#1C1917")
	local strong = find(layer, function(n) return n.type == "text" and n.content == "what you like" end)
	eq(strong.fontWeight, 700)
	local team = find(layer, function(n) return n.type == "text" and n.content == "Team" end)
	-- text inside the card: placed relative to the card (span at 18,18)
	eq(team.x, 18); eq(team.y, 18)
	local clipper = find(layer, function(n) return n.name == "div#clipper" end)
	eq(clipper.clip, true); eq(clipper.children[1].width, 300)
	local field = find(layer, function(n) return n.name == "input#email" end)
	eq(field.children[1].content, "you@example.com")
	has(warnings, "picture", "image without a store becomes a placeholder note")
end)

test("convert: rotation keeps the element's centre and true size", function()
	local layer = Import.convert(cap(), {})
	local badge = find(layer, function(n) return n.name == "div#badge" end)
	eq(badge.width, 60); eq(badge.height, 20); eq(badge.rotation, -30)
	-- the centre the page drew it at
	local c = cap()
	local node = nil
	local function look(n)
		if n.htmlId == "badge" then node = n end
		for _, k in (n.children or {}) do look(k) end
	end
	look(c.root)
	local cx, cy = node.rect.x + node.rect.width / 2, node.rect.y + node.rect.height / 2
	-- centre from the stored (turned) corner: corner + turned(rotation)
	local a = math.rad(-badge.rotation)
	local tx, ty = math.cos(a) * 30 - math.sin(a) * 10, math.sin(a) * 30 + math.cos(a) * 10
	-- badge.x is relative to its parent frame (the root after flattening)
	near(badge.x + tx, cx, "centre x"); near(badge.y + ty, cy, "centre y")
end)

test("convert: pictures, vectors and fonts through callbacks", function()
	local asked = {}
	local layer, _, warnings, stats = Import.convert(cap(), {
		asset = function(id) table.insert(asked, id) return "media:k-" .. id end,
		svg = function(markup, w, h)
			ok(string.find(markup, "<circle", 1, true), "svg markup")
			return { type = "frame", width = w, height = h, children = { { type = "ellipse", width = 20, height = 20, fill = "#FDE68A" } } }
		end,
		family = function(list) return list[2] end,
	})
	eq(#asked, 1)
	local img = find(layer, function(n) return n.name == "img#pic" end)
	eq(img.type, "rectangle"); eq(img.fill.type, "image"); eq(img.fill.url, "media:k-a1"); eq(img.fill.mode, "stretch")
	eq(stats.vectors, 1)
	local logo = find(layer, function(n) return n.name == "svg.logo" end)
	eq(logo.x, 24); eq(logo.y, 12); eq(logo.children[1].type, "ellipse")
	local h1 = find(layer, function(n) return n.type == "text" and n.content == "GROCERIES PLANNED" end)
	eq(h1.fontFamily, "Arial", "first available family")
	-- the fixture's background tile doesn't exist: that one, and only that one, is reported
	local pictures = {}
	for _, w in warnings do
		if string.find(w, "picture") then
			table.insert(pictures, w)
		end
	end
	eq(#pictures, 1); has(pictures, "1 background picture")
end)

test("convert: responsive mode turns a verified flex row into auto layout", function()
	local layer = Import.convert(cap(), { mode = "responsive" })
	local row = find(layer, function(n) return n.name == "div.cards" end)
	ok(row, "flex row kept as a frame")
	eq(row.layout, "horizontal"); eq(row.gap, 20); eq(row.alignItems, "start")
	eq(row.padding[4], 24, "left padding measured")
	eq(row.children[3].rotation, -30)
	-- the rotated badge refuses a layout: the row stays fixed? (absolute only for positioned)
	local header = find(layer, function(n) return n.name == "header#top" end)
	eq(header.layout, "horizontal"); eq(header.alignItems, "center"); eq(header.gap, 16)
end)

test("convert: rejects what isn't a capture and limits layers", function()
	local l, _, w = Import.convert({ format = "nope" }, {})
	eq(l, nil); has(w, "Expected a web capture")
	local l2, s2, w2 = Import.convert(cap(), { max_layers = 10 })
	ok(l2, "partial import")
	ok(#s2 <= 12, "layer cap " .. #s2)
	has(w2, "first 10 layers")
end)

test("families: CSS stacks parsed and generics mapped", function()
	local f = Import.families("\"Inter Display\", 'Segoe UI', sans-serif")
	eq(f[1], "Inter Display"); eq(f[2], "Segoe UI"); eq(f[3], "sans-serif")
	eq(Import.GENERIC["monospace"], "Geist Mono")
end)

-- ── the service import ───────────────────────────────────────────────────

local PNG = S.png(4, 4, "red")

local function with_picture(): any
	local c = cap()
	c.assets.a1.data = "data:image/png;base64," .. PNG
	return c
end

test("import: a new Design, one undo step, pictures stored, sources kept", function()
	local told = {}
	local r = Dom.import(nil, { capture = with_picture() }, nil, function(...) table.insert(told, { ... }) end, deps())
	eq(r.error, nil, "error")
	ok(r.did and r.created, "created")
	eq(r.version, 1); eq(#told, 1)
	local d = Designs.get(r.did)
	local root = d.doc.children[1]
	eq(root.id, r.id); eq(root.name, "Northwind Fixture")
	local img = find(root, function(n) return n.name == "img#pic" end)
	ok(string.match(img.fill.url, "^media:"), "picture stored")
	local key = string.sub(img.fill.url, 7)
	ok(Images.get(key), "bytes kept")
	local link = Images.links(r.did)[img.fill.url]
	eq(string.gsub(tostring(link), "^img:", ""), key)
	local logo = find(root, function(n) return n.name == "svg.logo" end)
	ok(logo and logo.children and #logo.children > 0, "svg as layers")
	local s = Dom.sources(deps(), r.did)
	local card = find(root, function(n) return n.name == "PlanCard" end)
	eq(s.layers[card.id].selector, "#plan-team"); eq(s.layers[card.id].component, "PlanCard")
	local team = find(root, function(n) return n.type == "text" and n.content == "Team" end)
	eq(s.layers[team.id].selector, "#plan-team > span"); eq(s.layers[team.id].text, 1)
	local cid = s.layers[card.id].c
	eq(s.captures[cid].url, CAPTURE and cap().url)
	eq(s.captures[cid].viewport.width, 900)
	-- vector children carry no source
	eq(s.layers[logo.children[1].id], nil)
	-- lookup inherits from the nearest imported ancestor
	local found = Dom.lookup(deps(), d, { card.id, logo.children[1].id })
	eq(found[card.id].own, true)
	eq(found[logo.children[1].id].selector, "#top > svg"); eq(found[logo.children[1].id].own, false)
	eq(found[card.id].url, cap().url)
	eq(Dom.roots(deps(), d)[1], root.id)
end)

test("import: into a Frame of an existing Design, with version check", function()
	local d = Designs.create("Board", { version = "1.0", children = {
		{ id = "f1", type = "frame", name = "Slot", x = 0, y = 0, width = 400, height = 300 },
		{ id = "t1", type = "text", name = "Label", content = "x", fill = "#000000" },
	} })
	local stale = Dom.import(d, { capture = cap(), target = "f1", expectedVersion = 99 }, nil, nil, deps())
	has({ stale.error }, "Design changed")
	local notframe = Dom.import(d, { capture = cap(), target = "t1" }, nil, nil, deps())
	has({ notframe.error }, "pick a Frame")
	local none = Dom.import(d, { capture = cap(), target = "zz" }, nil, nil, deps())
	has({ none.error }, "No layer")
	local r = Dom.import(d, { capture = cap(), target = "f1", expectedVersion = d.version, mode = "responsive" }, "chat-1", nil, deps())
	eq(r.error, nil, "error")
	eq(r.created, nil)
	local slot = Designs.get(d.did).doc.children[1]
	eq(#slot.children, 1); eq(slot.children[1].id, r.id); eq(slot.children[1].x, 0)
	eq(r.version, 1)
	local last = Store.commits[#Store.commits]
	eq(last.by, "agent"); eq(last.chat, "chat-1"); ok(string.find(last.label, "Import", 1, true), "one labelled step")
end)

test("import: onto the board right of what's there", function()
	local d = Designs.create("Board 2", { version = "1.0", children = {
		{ id = "f1", type = "frame", name = "A", x = 100, y = 0, width = 400, height = 300 },
	} })
	local r = Dom.import(d, { text = json.encode(cap()) }, nil, nil, deps())
	eq(r.error, nil)
	local top = Designs.get(d.did).doc.children[2]
	eq(top.x, 620); eq(top.y, 0)
end)

test("import: an element dropped on the board lands at the drop point, in one step", function()
	local d = Designs.create("Drop board", { version = "1.0", children = {
		{ id = "outer", type = "frame", name = "Page", x = 1000, y = 200, width = 800, height = 600, children = {
			{ id = "inner", type = "frame", name = "Slot", x = 40, y = 60, width = 400, height = 300 },
		} },
	} })
	local before = #Store.commits
	-- on the bare board: exactly where it was let go (rounded)
	local r = Dom.import(d, { capture = cap(), drop_x = 320.4, drop_y = -75.6 }, nil, nil, deps())
	eq(r.error, nil, "error")
	local top = Designs.get(d.did).doc.children[2]
	eq(top.id, r.id); eq(top.x, 320); eq(top.y, -76)
	eq(#Store.commits, before + 1, "one undo step")
	ok(string.find(Store.commits[#Store.commits].label, "Import", 1, true), "labelled")
	-- into a nested Frame: the drop point in that Frame's own coordinates
	local r2 = Dom.import(Designs.get(d.did), { capture = cap(), target = "inner", drop_x = 1100, drop_y = 300 }, nil, nil, deps())
	eq(r2.error, nil, "error")
	local slot = Designs.get(d.did).doc.children[1].children[1]
	eq(slot.children[1].id, r2.id); eq(slot.children[1].x, 60); eq(slot.children[1].y, 40)
	eq(#Store.commits, before + 2, "one step each")
	-- a drop point that isn't a number is ignored (right of the board as before)
	local r3 = Dom.import(Designs.get(d.did), { capture = cap(), drop_x = 0 / 0, drop_y = 5 }, nil, nil, deps())
	eq(r3.error, nil)
	ok(Designs.get(d.did).doc.children[3].x > 1800, "fallback placement")
end)

test("import: refuses bad input without creating a Design", function()
	local n = #Designs.list()
	local r1 = Dom.import(nil, { text = "{not json" }, nil, nil, deps())
	has({ r1.error }, "not valid JSON")
	local r2 = Dom.import(nil, { text = "{\"format\":\"other\"}" }, nil, nil, deps())
	has({ r2.error }, "Expected a web capture")
	local r3 = Dom.import(nil, { capture = { format = Import.FORMAT, root = { kind = "box", rect = { x = 0, y = 0, width = 0, height = 0 } } } }, nil, nil, deps())
	eq(r3.error ~= nil, false, "an empty element still makes a frame")
	eq(#Designs.list(), n + 1)
end)

test("picture: a screenshot becomes an image layer with its source", function()
	local d = Designs.create("Shots", { version = "1.0", children = {
		{ id = "f1", type = "frame", name = "A", x = 0, y = 0, width = 300, height = 200 },
	} })
	local told = {}
	local png = S.png(4, 3)
	local r = Dom.picture(d, { dataUrl = "data:image/png;base64," .. png, scope = "element", url = "https://shop.test/plans?x=1",
		title = "Plans", rect = { x = 10, y = 20, width = 240, height = 180 }, viewport = { width = 900, height = 700 }, selector = "#plan-team" },
		nil, function(...) table.insert(told, { ... }) end, deps())
	eq(r.error, nil, "error")
	local layer = Designs.get(d.did).doc.children[2]
	eq(layer.id, r.id); eq(layer.type, "rectangle")
	eq(layer.x, 420); eq(layer.width, 240); eq(layer.height, 180)
	eq(layer.name, "shop.test element")
	ok(string.match(layer.fill.url, "^media:"), "stored picture")
	eq(#told, 1)
	local last = Store.commits[#Store.commits]
	eq(last.by, "you"); eq(last.label, "Picture of shop.test element")
	local s = Dom.sources(deps(), d.did)
	eq(s.layers[r.id].kind, "picture"); eq(s.layers[r.id].selector, "#plan-team")
	local meta = s.captures[s.layers[r.id].c]
	eq(meta.url, "https://shop.test/plans?x=1"); eq(meta.viewport.width, 900); eq(meta.scope, "element")
	-- tops lists it for the Inspector and agents
	local tops = Dom.tops(deps(), d)
	eq(#tops, 1); eq(tops[1].id, r.id); eq(tops[1].kind, "picture"); eq(tops[1].url, meta.url)
	-- without a size the picture's own is used; bad input is refused without a commit
	local n = #Store.commits
	local r2 = Dom.picture(d, { base64 = png }, "chat-9", nil, deps())
	eq(r2.width, 4); eq(r2.height, 3)
	eq(Store.commits[#Store.commits].by, "agent")
	has({ Dom.picture(d, { dataUrl = "data:image/jpeg;base64,AAAA" }, nil, nil, deps()).error }, "PNG")
	has({ Dom.picture(d, {}, nil, nil, deps()).error }, "PNG")
	eq(#Store.commits, n + 1)
end)

test("import: the extension's picture capture becomes one image layer", function()
	local c = { format = Import.FORMAT, version = 3, url = "https://shop.test/plans", title = "Plans", scope = "viewport",
		viewport = { width = 900, height = 700, dpr = 1, scrollX = 0, scrollY = 0 }, origin = { x = 0, y = 0 }, nodes = 1,
		fonts = {}, warnings = {}, assets = { a1 = { data = "data:image/png;base64," .. S.png(900, 700) } },
		root = { tag = "img", selector = "", kind = "raster", rect = { x = 0, y = 0, width = 900, height = 700 }, image = { asset = "a1", fit = "stretch" } } }
	local r = Dom.import(nil, { capture = c }, nil, nil, deps())
	eq(r.error, nil, "error")
	local top = Designs.get(r.did).doc.children[1]
	local img = find(top, function(n) return type(n.fill) == "table" and n.fill.type == "image" end)
	ok(img, "an image layer")
	eq(img.width, 900); eq(img.height, 700)
	ok(string.match(img.fill.url, "^media:"), "stored")
	local s = Dom.sources(deps(), r.did)
	eq(s.captures[s.layers[top.id].c].url, "https://shop.test/plans")
end)

test("agent tools: relay to the live window, gates, pictures and import", function()
	local served, tools, emitted = {}, {}, {}
	local window_reply = nil -- what the fake window answers each dom_request with
	local env = {
		zeron = { json = json, sleep = function() return { await = function() end } end, tool = function(t) tools[t.name] = t.run end },
		serve = function(name, fn) served[name] = fn end,
		emit = function(name, payload)
			table.insert(emitted, { name = name, payload = payload })
			if name == "dom_request" and window_reply then
				served.dom_reply({ id = payload.id, result = window_reply(payload.call) })
			end
		end,
		held = function(did) return Designs.get(did) end,
		exclusive = function(_did, fn) return fn() end,
		tell_changed = function() end,
		deps = deps(),
	}
	Dom.install(env)
	for _, n in { "dom_import", "dom_sources", "dom_picture", "dom_compare", "dom_status", "dom_reply" } do
		ok(served[n], n .. " served")
	end
	-- no window open: a plain error, nothing emitted
	local r0 = tools.design_browser({ action = "inspect", selector = "h1" }, { chat = "c1" })
	has({ r0.error }, "Go live")
	eq(#emitted, 0)
	eq(#served.dom_status({ window = "live", open = true, url = "https://shop.test/", agents = false }).windows, 1)
	local calls = {}
	window_reply = function(c)
		table.insert(calls, c)
		if c.fn == "screenshot" then
			return { dataUrl = "data:image/png;base64,QUJD", width = 10, height = 10 }
		elseif c.fn == "capture" then
			local cp = cap()
			cp.assets = { a1 = { data = "data:image/png;base64," .. PNG } }
			return cp
		end
		return { ok = true, fn = c.fn, action = c.action }
	end
	local shot = tools.design_browser({ action = "screenshot", scope = "viewport" }, { chat = "c1" })
	eq(shot.dataUrl, nil); eq(shot.imageContent[1].data, "QUJD"); eq(shot.imageContent[1].mimeType, "image/png")
	local capd = tools.design_browser({ action = "capture" }, { chat = "c1" })
	eq(capd.assets, nil); eq(capd.pictures, 1); eq(capd.format, Import.FORMAT)
	local click = tools.design_browser({ action = "click", selector = "#buy" }, { chat = "c1" })
	eq(click.fn, "act"); eq(click.action, "click")
	eq(calls[#calls].selector, "#buy")
	has({ tools.design_browser({ action = "act" }, nil).error }, "Unknown action")
	has({ tools.design_browser({ action = "eval", text = "1" }, nil).error }, "Unknown action")
	local m = tools.design_browser({ action = "measure", selector = "#a", to = "#b" }, nil)
	eq(m.fn, "measure"); eq(calls[#calls].a.selector, "#a"); eq(calls[#calls].b.selector, "#b")
	-- import: capture through the window, then layers with one commit by the agent
	local before = #Store.commits
	local imp = tools.design_browser({ action = "import", scope = "page" }, { chat = "c9" })
	eq(imp.error, nil, "import error"); ok(imp.did, "a Design")
	eq(#Store.commits, before + 1); eq(Store.commits[#Store.commits].by, "agent")
	-- compare without text captures the live page
	local cmp = tools.design_dom_compare({ did = imp.did }, { chat = "c9" })
	eq(cmp.error, nil, "compare error"); eq(#cmp.reports, 1); eq(cmp.reports[1].ok, true, "unchanged page matches")
	-- a window that never answers times out
	window_reply = nil
	Dom.RELAY_TIMEOUT = 0.2
	has({ tools.design_browser({ action = "ping" }, nil).error }, "did not answer")
	-- the browser starts being presented while an agent waits: the wait ends
	-- with the reason, the late answer is dropped, and nothing more is sent
	Dom.RELAY_TIMEOUT = 5
	local CLOSED = "The live browser is being presented; agents can't use it"
	window_reply = function(_c)
		served.dom_status({ window = "live", open = false, closed = CLOSED })
		return { ok = true, fn = "late" }
	end
	eq(tools.design_browser({ action = "inspect", selector = "h1" }, nil).error, CLOSED)
	window_reply = nil
	local sent = #emitted
	eq(tools.design_browser({ action = "screenshot" }, nil).error, CLOSED)
	eq(#emitted, sent, "nothing sent while presenting")
	-- back on the board, then the window closing
	eq(#served.dom_status({ window = "live", open = true, url = "https://shop.test/" }).windows, 1)
	eq(#served.dom_status({ window = "live", open = false }).windows, 0)
	has({ tools.design_browser({ action = "ping" }, nil).error }, "Go live")
	eq(served.dom_reply({ id = "r999", result = {} }).ok, false)
end)

test("import: a preferred Frame when it can take it, else beside the browser layer", function()
	local d = Designs.create("Placed", { version = "1.0", children = {
		{ id = "b1", type = "rectangle", name = "Browser", x = 50, y = 30, width = 800, height = 600 },
		{ id = "f1", type = "frame", name = "Slot", x = 0, y = 900, width = 400, height = 300 },
		{ id = "f2", type = "frame", name = "Locked", x = 0, y = 1300, width = 400, height = 300, locked = true },
	} })
	local r1 = Dom.import(d, { capture = cap(), prefer = "f1", beside = "b1" }, nil, nil, deps())
	eq(r1.error, nil)
	local slot = Designs.get(d.did).doc.children[2]
	eq(#slot.children, 1); eq(slot.children[1].id, r1.id)
	-- a locked Frame or a shape is not a reason to fail: it goes beside the browser
	local r2 = Dom.import(d, { capture = cap(), prefer = "f2", beside = "b1" }, nil, nil, deps())
	eq(r2.error, nil)
	local top = Designs.get(d.did).doc.children[4]
	eq(top.id, r2.id); eq(top.x, 890); eq(top.y, 30)
	local r3 = Dom.import(d, { capture = cap(), prefer = "b1" }, nil, nil, deps())
	eq(r3.error, nil); eq(Designs.get(d.did).doc.children[5].id, r3.id)
	-- an explicit target still refuses
	has({ Dom.import(d, { capture = cap(), target = "f2" }, nil, nil, deps()).error }, "locked")
end)

-- ── comparison ───────────────────────────────────────────────────────────

test("compare: same capture matches; a changed page reports what differs", function()
	local r = Dom.import(nil, { capture = cap() }, nil, nil, deps())
	local d = Designs.get(r.did)
	local same = Dom.compare(deps(), d, { capture = cap() })
	eq(#same.reports, 1)
	local rep = same.reports[1]
	ok(rep.matched > 15, "matched " .. rep.matched)
	eq(#rep.missing, 0)
	eq(#rep.changed, 0, "no differences: " .. (rep.changed[1] and json.encode(rep.changed[1]) or ""))
	eq(rep.ok, true)
	-- the live page changed: card wider and recoloured, a heading reworded, a node gone
	local live = cap()
	local function each(n, f)
		f(n)
		for _, c in (n.children or {}) do each(c, f) end
	end
	each(live.root, function(n)
		if n.htmlId == "plan-solo" then n.rect.width = 240; n.style.background = "#00FF00" end
		if n.kind == "text" and n.text.content == "GROCERIES PLANNED" then n.text.content = "MEALS PLANNED"; n.text.font.size = 36 end
		if n.htmlId == "clipper" then n.selector = "#renamed" end
	end)
	local diff = Dom.compare(deps(), d, { capture = live })
	local rep2 = diff.reports[1]
	eq(rep2.ok, false)
	local props = {}
	for _, c in rep2.changed do
		for _, x in c.diffs do
			props[c.selector .. " " .. x.prop] = x
		end
	end
	ok(props["#plan-solo width"], "width diff")
	eq(props["#plan-solo width"].live, 240)
	ok(props["#plan-solo fill"], "fill diff")
	ok(props["body > section > h1 content"], "content diff")
	eq(props["body > section > h1 fontSize"].live, 36)
	local gone = false
	for _, m in rep2.missing do
		if m.selector == "#clipper" then gone = true end
	end
	ok(gone, "missing element reported")
	ok(string.find(rep2.summary, "differ", 1, true), rep2.summary)
end)

-- Ledger 133 (tests/dom/site_fixture.py): the Design published as a running
-- page by lanes 28/29 (lane 22's export), captured by lane 20 at revision 1
-- and, after an agent's edit, revision 2. The page imported beside the
-- original matches itself; revision 2 shows up as the edits; the Design side
-- edited to match agrees again.
test("site: a published Design page beside the original, compared and iterated on both", function()
	local SITE = require("./dom/site_revs")
	local rev1, rev2 = json.decode(SITE.rev1), json.decode(SITE.rev2)
	local r = Dom.import(nil, { capture = rev1, name = "Checkout (running page)" }, nil, nil, deps())
	eq(r.error, nil, "import error")
	local d = Designs.get(r.did)
	local same = Dom.compare(deps(), d, { capture = rev1 })
	eq(same.reports[1].ok, true, "revision 1 matches its import")
	ok(same.reports[1].matched > 0, "elements matched")
	local diff = Dom.compare(deps(), d, { capture = rev2 })
	local rep = diff.reports[1]
	eq(rep.ok, false, "revision 2 differs")
	local content, fill = nil, nil
	for _, c in rep.changed do
		for _, x in c.diffs do
			if x.prop == "content" and string.find(tostring(x.live), "Total 99", 1, true) then
				content = { id = c.id, x = x }
			elseif x.prop == "fill" and string.upper(tostring(x.live)) == "#7C3AED" then
				fill = { id = c.id, x = x }
			end
		end
	end
	ok(content, "the reworded total reported: " .. rep.summary)
	ok(string.find(tostring(content.x.design), "Draft total 4242", 1, true), "against the original text")
	ok(fill, "the recoloured card reported")
	-- iterate on the design side: take the page's changes, one step
	local function set(n, id, k, v)
		if n.id == id then n[k] = v return true end
		for _, ch in (n.children or {}) do
			if set(ch, id, k, v) then return true end
		end
		return false
	end
	ok(set(d.doc.children[1], content.id, "content", content.x.live), "text layer found")
	local filled = d.doc.children[1]
	ok(set(filled, fill.id, "fill", fill.x.live), "card layer found")
	Store.commit(d, "Match the running page", "person")
	local again = Dom.compare(deps(), d, { capture = rev2 })
	eq(again.reports[1].ok, true, "agree again: " .. again.reports[1].summary)
end)

test("compare: no imported layers and bad captures are errors", function()
	local d = Designs.create("Empty", { version = "1.0", children = {} })
	has({ Dom.compare(deps(), d, { capture = cap() }).error }, "no imported web layers")
	has({ Dom.compare(deps(), d, { text = "[]" }).error }, "Expected a web capture")
	has({ Compare.compare(nil, {}, cap()).error }, "No imported layers")
end)

S.finish()
