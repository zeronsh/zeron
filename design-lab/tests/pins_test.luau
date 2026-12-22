--!nonstrict
-- The board's comment tool, without a window:
--   pin_target.luau  what a click or a zone targets, snapshots, context text
--   pin_tool.luau    arming and restoring, hover, click and drag gestures,
--                    Enter → source.comment add (with target and zone) →
--                    board.saved, Escape, C, Queue (board.add), auto-send menu
-- Run from the checkout root: luau design-lab/tests/pins_test.luau

local P = require("../overlay/tab/pin_tool")
local T = require("../overlay/tab/pin_target")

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
local function show(v: any): string
	if type(v) ~= "table" then
		return tostring(v)
	end
	local keys = {}
	for k in v do
		table.insert(keys, tostring(k))
	end
	table.sort(keys)
	local out = {}
	for _, k in keys do
		table.insert(out, k .. "=" .. show(v[k] or v[tonumber(k)]))
	end
	return "{" .. table.concat(out, ",") .. "}"
end
local function eq(a: any, b: any, what: string?)
	if show(a) ~= show(b) then
		error(`{what or "value"}: expected {show(b)}, got {show(a)}`, 2)
	end
end
local function has(s: string, part: string)
	if not string.find(s, part, 1, true) then
		error(`expected "{part}" in:\n{s}`, 2)
	end
end

-- ── fixtures ─────────────────────────────────────────────────────────────

-- An index shaped as model.luau's: by, kids, bounds; upright nodes only.
local function node(id: string, parent: string, x: number, y: number, w: number, h: number, extra: any?): any
	local it = { id = id, p = if parent == "" then nil else parent, t = "frame", box = { x = x, y = y, w = w, h = h } }
	for k, v in extra or {} do
		it[k] = v
	end
	return { id = id, parent = parent, it = it, bounds = { x, y, w, h } }
end
local function index(list: { any }): any
	local by, kids = {}, { [""] = {} }
	for _, n in list do
		by[n.id] = n
		kids[n.parent] = kids[n.parent] or {}
		table.insert(kids[n.parent], n.id)
	end
	return { by = by, kids = kids }
end
local FILL = { { kind = "solid", color = "#2255FFFF" } }

-- home (100,100 400x800)
--   header (120,120 360x60, Auto layout)
--     menu-btn "Menu button" (380,130 90x40, painted) > label "See the menu"
--     logo (130,130 40x40) > glyph path (135,135 30x30)
--   section (120,200 360x500, unpainted)
--     para (140,220 320x60) text
--     chip (140,300 80x28, painted, unnamed "Frame 3") > star icon (146,304 20x20)
--     ghost (hidden), pinned (locked), hairline (no area)
--     card (instance) (140,400 300x120) > card/title text
-- settings (600,100 400x800)
local function fixture(): any
	return index({
		node("home", "", 100, 100, 400, 800, { name = "Home" }),
		node("header", "home", 120, 120, 360, 60, { name = "Header", lay = "horizontal" }),
		node("menu-btn", "header", 380, 130, 90, 40, { name = "Menu button", fill = FILL }),
		node(
			"label",
			"menu-btn",
			390,
			140,
			70,
			20,
			{ t = "text", name = "See the menu", text = { s = "See the menu" } }
		),
		node("logo", "header", 130, 130, 40, 40, { name = "Logo" }),
		node("glyph", "logo", 135, 135, 30, 30, { t = "path", name = "Vector" }),
		node("section", "home", 120, 200, 360, 500, { name = "Section" }),
		node(
			"para",
			"section",
			140,
			220,
			320,
			60,
			{ t = "text", name = "Text 4", text = { s = "Lorem   ipsum\ndolor sit amet" } }
		),
		node("chip", "section", 140, 300, 80, 28, { name = "Frame 3", fill = FILL }),
		node("star", "chip", 146, 304, 20, 20, { t = "icon", name = "star" }),
		node("ghost", "section", 300, 300, 100, 80, { hidden = true }),
		node("pinned", "section", 300, 300, 100, 80, { lock = true }),
		node("hairline", "section", 120, 390, 360, 0, { t = "line" }),
		node("card", "section", 140, 400, 300, 120, { name = "Card", inst = "comp-card" }),
		node("card/title", "card", 150, 410, 200, 30, { t = "text", text = { s = "Weekly report" } }),
		node("settings", "", 600, 100, 400, 800, { name = "Settings" }),
	})
end
local IX = fixture()

local function state(v: any): any
	local s = { v = v, sets = 0 }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
		self.sets += 1
	end
	return s
end

-- A controller over fakes: comment calls answered by `answer` (or held).
local function rig(opts: any?): any
	opts = opts or {}
	local r: any =
		{ comments = {}, queued = {}, saved = {}, toasts = {}, focused = 0, held = {}, autos = {}, toggles = {} }
	r.ix = opts.ix or fixture()
	r.tool = state(opts.tool or "move")
	r.sel = opts.selection or {}
	r.auto_on = false
	r.board = {
		add = function(did, item)
			if opts.board_fails then
				error "board down"
			end
			table.insert(r.queued, { did = did, item = item })
			return true
		end,
		saved = if opts.no_saved
			then nil
			else function(source, sid, note)
				if opts.board_fails then
					error "board down"
				end
				table.insert(r.saved, { source = source, sid = sid, note = note })
				return true
			end,
		auto = if opts.no_auto
			then nil
			else function(did, sid)
				table.insert(r.autos, { did = did, sid = sid })
				return r.auto_on
			end,
		toggle = if opts.no_auto
			then nil
			else function(did, sid)
				table.insert(r.toggles, { did = did, sid = sid })
				r.auto_on = not r.auto_on
			end,
	}
	r.source = { did = "d1", name = "Board" }
	r.c = P.new({
		tool = r.tool,
		state = state,
		index = function()
			return r.ix
		end,
		view = function()
			return opts.view
		end,
		selection = function()
			return r.sel
		end,
		comment = if opts.no_comment
			then nil
			else function(args, done)
				table.insert(r.comments, args)
				if opts.hold then
					table.insert(r.held, done)
				elseif opts.reject then
					done(false, "bad_params: nope")
				else
					done(true, { id = "c" .. #r.comments, n = #r.comments + 10 })
				end
			end,
		source = if opts.no_source then nil else r.source,
		session = opts.session,
		did = function()
			return if opts.no_did then nil else "d1"
		end,
		focus = function()
			r.focused += 1
		end,
		toast = function(t)
			table.insert(r.toasts, t)
		end,
		board = function()
			return if opts.no_board then nil else r.board
		end,
	})
	-- A click: press and release at one point.
	function r.click(lx, ly, cx, cy, alt)
		r.c.hook.press(lx, ly, cx, cy, alt)
		return r.c.hook.release(lx, ly, cx, cy)
	end
	-- A drag from one Canvas point to another (panel points = Canvas).
	function r.drag(x0, y0, x1, y1)
		r.c.hook.press(x0, y0, x0, y0, false)
		r.c.hook.drag((x0 + x1) / 2, (y0 + y1) / 2, (x0 + x1) / 2, (y0 + y1) / 2)
		r.c.hook.drag(x1, y1, x1, y1)
		return r.c.hook.release(x1, y1, x1, y1)
	end
	return r
end

-- ── names and kinds ──────────────────────────────────────────────────────

test("control words: whole words and prefixes, not inside other words", function()
	eq(T.word_kind "Button/Primary", "Button")
	eq(T.word_kind "menu-btn", "Button")
	eq(T.word_kind "tabBar", "Tab")
	eq(T.word_kind "Tabs", "Tab")
	eq(T.word_kind "Search field", "Input")
	eq(T.word_kind "searchButton", "Button")
	eq(T.word_kind "Search", "Search")
	eq(T.word_kind "table", nil)
	eq(T.word_kind "Stage", nil)
	eq(T.word_kind "Background", nil)
	eq(T.word_kind(nil), nil)
end)

test("badge: compact type and name; generic names give the label", function()
	eq(T.badge(IX, IX.by["menu-btn"]), { kind = "Button", name = "Menu button" })
	eq(T.badge(IX, IX.by.chip), { kind = "Button", name = "Frame 3" })
	eq(T.badge(IX, IX.by.para), { kind = "Text", name = "Lorem ipsum dolor sit amet" })
	eq(T.badge(IX, IX.by.header), { kind = "Auto layout", name = "Header" })
	eq(T.badge(IX, IX.by.card), { kind = "Instance", name = "Card" })
end)

-- ── picking ──────────────────────────────────────────────────────────────

test("a click on a button's label targets the button", function()
	local p = T.pick(IX, 400, 150)
	eq(p.node.id, "menu-btn")
	eq(p.leaf.id, "label")
	eq(p.screen.id, "home")
end)

test("Alt targets the deepest layer", function()
	eq(T.pick(IX, 400, 150, { deep = true }).node.id, "label")
	eq(T.pick(IX, 150, 310, { deep = true }).node.id, "star")
end)

test("an icon in a small painted frame targets the frame", function()
	eq(T.pick(IX, 150, 310).node.id, "chip")
end)

test("a paragraph in a plain section targets the text itself", function()
	eq(T.pick(IX, 200, 240).node.id, "para")
end)

test("an instance's inside targets the instance", function()
	eq(T.pick(IX, 200, 420).node.id, "card")
end)

-- The live board's "See the menu": a painted button around an unpainted
-- content frame named after its label, around an icon and the label text.
local function menu_fixture(content_paint: boolean, siblings: boolean): any
	local list = {
		node("s", "", 0, 0, 390, 844, { name = "Home" }),
		node("nav", "s", 0, 0, 390, 60, { name = "Nav", fill = if siblings then FILL else nil, lay = "horizontal" }),
		node("btn", "nav", 250, 10, 130, 40, { name = "Frame 12", fill = FILL }),
		node(
			"e2myi",
			"btn",
			258,
			14,
			114,
			32,
			{ name = "See the menu", lay = "horizontal", fill = if content_paint then FILL else nil }
		),
		node("ico", "e2myi", 260, 20, 20, 20, { t = "icon", name = "menu" }),
		node("qqeem", "e2myi", 284, 20, 84, 20, { t = "text", name = "See the menu", text = { s = "See the menu" } }),
	}
	if siblings then
		table.insert(list, node("btn2", "nav", 10, 10, 130, 40, { name = "Frame 13", fill = FILL }))
		table.insert(list, node("btn2t", "btn2", 20, 20, 100, 20, { t = "text", text = { s = "Home" } }))
	end
	return index(list)
end

test("the label's text and its frame named after it target the outer button", function()
	local ix = menu_fixture(false, false)
	eq(T.name_is_label(ix, ix.by.e2myi), true)
	eq(T.named_kind(ix, ix.by.e2myi), nil)
	eq(T.pick(ix, 320, 30).node.id, "btn") -- (the label)
	eq(T.pick(ix, 270, 30).node.id, "btn") -- (the icon)
	eq(T.pick(ix, 254, 12).node.id, "btn") -- (the button's padding)
	eq(T.pick(ix, 320, 30, { deep = true }).node.id, "qqeem")
	eq(T.badge(ix, ix.by.btn), { kind = "Button", name = "See the menu" })
	local s = T.text(T.snapshot_point(ix, T.pick(ix, 320, 30), 320, 30, {}))
	has(s, 'Target: Button "See the menu" id=btn')
	has(s, 'Under the pointer: Text "See the menu", id=qqeem')
end)

test("a painted content frame inside the button still goes out to the button", function()
	local ix = menu_fixture(true, false)
	eq(T.pick(ix, 320, 30).node.id, "btn")
end)

test("a row of buttons is not one button", function()
	local ix = menu_fixture(false, true)
	eq(T.pick(ix, 320, 30).node.id, "btn")
	eq(T.pick(ix, 60, 30).node.id, "btn2")
end)

test("a glyph in an unpainted frame stays on the glyph", function()
	eq(T.pick(IX, 150, 150).node.id, "glyph")
end)

test("a selected layer deeper than the target is what's meant", function()
	eq(T.pick(IX, 400, 150, { selected = { "label" } }).node.id, "label")
	eq(T.pick(IX, 400, 150, { selected = { "home" } }).node.id, "menu-btn")
end)

test("hidden, locked and hairline layers are passed over", function()
	eq(T.pick(IX, 350, 340).node.id, "section")
	eq(T.pick(IX, 200, 390).node.id, "section")
end)

test("the Screen's background, another Screen, off every Screen", function()
	local p = T.pick(IX, 110, 850)
	eq({ p.node.id, p.index }, { "home", 1 })
	eq(T.pick(IX, 700, 150).screen.id, "settings")
	eq(T.pick(IX, 550, 50), nil)
	eq(T.pick(nil, 1, 1), nil)
	eq(T.pick({}, 1, 1), nil)
end)

test("locate: the comment's place on the target", function()
	local loc = P.locate(IX, 400, 150)
	eq(loc, { screen = "home", x = 300, y = 50, node = "menu-btn", nx = 20, ny = 20 })
	eq(P.locate(IX, 110, 850), { screen = "home", x = 10, y = 750 })
	eq(P.locate(IX, 550, 50), nil)
end)

-- ── zones ────────────────────────────────────────────────────────────────

test("a zone lists the outermost layers wholly inside", function()
	local z = T.zone(IX, { x = 130, y = 210, w = 340, h = 130 })
	eq(z.screen.id, "home")
	eq(z.count, 2)
	eq({ z.layers[1].id, z.layers[2].id }, { "para", "chip" })
	eq(z.crossing, false)
end)

test("a zone with nothing inside lists the deepest layers it crosses", function()
	local z = T.zone(IX, { x = 395, y = 145, w = 10, h = 10 })
	eq(z.count, 0)
	eq(z.crossing, true)
	eq(z.layers[1].id, "label")
end)

test("a zone over two Screens goes to the larger overlap, clipped to it", function()
	local z = T.zone(IX, { x = 450, y = 150, w = 300, h = 100 })
	eq(z.screen.id, "settings")
	eq(z.rect, { 600, 150, 150, 100 })
	eq(T.zone(IX, { x = 520, y = 10, w = 50, h = 50 }), nil)
end)

-- ── snapshots and text ───────────────────────────────────────────────────

test("point snapshot: frame-local rects, path, parent, under, selection", function()
	local p = T.pick(IX, 400, 150)
	local s = T.snapshot_point(IX, p, 400, 150, { "para" })
	eq(s.kind, "layer")
	eq(s.layer.rect, { x = 280, y = 30, w = 90, h = 40 })
	eq(s.point, { x = 300, y = 50 })
	eq(s.path, "Home / Header / Menu button")
	eq(s.under.id, "label")
	eq(s.parent.id, "header")
	eq(s.children[1].label, "See the menu")
	eq(s.selection[1].id, "para")
	local text = T.text(s)
	has(text, 'Target: Button "Menu button" id=menu-btn')
	has(text, "x=280 y=30 w=90 h=40")
	has(text, "Path: Home / Header / Menu button")
	has(text, 'Under the pointer: Text "See the menu"')
	has(text, "Pin at x=300 y=50")
	has(text, 'Selected: Text "Lorem ipsum dolor sit amet" (para x=40 y=120 w=320 h=60)')
	has(text, 'Screen "Home" id=home, 400x800')
end)

test("zone snapshot: zone in Screen units and its layers", function()
	local z = T.zone(IX, { x = 130, y = 210, w = 340.25, h = 130 })
	local s = T.snapshot_zone(IX, z, {})
	eq(s.zone, { x = 30, y = 110, w = 340.3, h = 130 })
	local text = T.text(s)
	has(text, "Target: zone x=30 y=110 w=340.3 h=130")
	has(text, "Layers inside (2):")
	has(text, "path Home / Section / Lorem ipsum dolor sit amet")
end)

test("screen snapshot", function()
	local s = T.snapshot_point(IX, T.pick(IX, 110, 850), 110, 850, nil)
	eq(s.kind, "screen")
	has(T.text(s), 'Target: screen "Home" id=home')
end)

test("text stays under 2200 bytes of valid UTF-8, whatever the names", function()
	local list = { node("s", "", 0, 0, 2000, 2000, { name = "Écran" }) }
	for i = 1, 60 do
		table.insert(
			list,
			node(
				`n{i}`,
				"s",
				i * 30,
				10,
				20,
				20,
				{ t = "text", name = string.rep("日本語", 20) .. "\xff\xfe", text = { s = string.rep("é", 300) } }
			)
		)
	end
	local ix = index(list)
	local s = T.snapshot_zone(ix, T.zone(ix, { x = 0, y = 0, w = 2000, h = 2000 }), {})
	local text = T.text(s)
	assert(#text <= T.MAX_TEXT, `too long: {#text}`)
	assert(#text > 1500, "should fill the budget")
	assert(utf8.len(text) ~= nil, "invalid UTF-8")
	eq(#s.layers, T.ZONE_LIST)
end)

test("clip_bytes and valid_utf8", function()
	eq(T.clip_bytes("aé", 2), "a")
	eq(T.clip_bytes("aé", 3), "aé")
	eq(T.valid_utf8 "a\xffb", "a?b")
	eq(T.snippet "  a \n b  ", "a b")
	eq(T.snippet(string.rep("x", 100), 10), string.rep("x", 10) .. "…")
	eq(T.snippet "   ", nil)
end)

-- ── arming and restoring ─────────────────────────────────────────────────

test("arm keeps the tool before; cancel gives it back and focuses", function()
	local r = rig({ tool = "frame" })
	r.c.arm()
	eq(r.tool.v, "comment")
	eq(r.c.active(), true)
	eq(r.c.showing(), true)
	r.c.cancel()
	eq(r.tool.v, "frame")
	eq(r.c.showing(), false)
	eq(r.focused, 1)
end)

test("arming twice keeps the first tool; the eyedropper isn't given back", function()
	local r = rig({ tool = "pen" })
	r.c.arm()
	r.c.arm()
	r.c.cancel()
	eq(r.tool.v, "pen")
	local r2 = rig({ tool = "eyedrop" })
	r2.c.arm()
	r2.c.cancel()
	eq(r2.tool.v, "move")
end)

test("toggle arms then disarms", function()
	local r = rig({ tool = "hand" })
	r.c.toggle()
	eq(r.tool.v, "comment")
	r.c.toggle()
	eq(r.tool.v, "hand")
end)

-- ── keys ─────────────────────────────────────────────────────────────────

test("C arms and disarms; with modifiers or typing it isn't ours", function()
	local r = rig()
	eq(r.c.hook.key({ key = "c" }), true)
	eq(r.tool.v, "comment")
	eq(r.c.hook.key({ key = "C" }), true)
	eq(r.tool.v, "move")
	for _, k in
		{
			{ key = "c", cmd = true },
			{ key = "c", ctrl = true },
			{ key = "C", shift = true },
			{ key = "c", alt = true },
			{ key = "c", editing = true },
		}
	do
		eq(r.c.hook.key(k), false)
	end
	eq(r.tool.v, "move")
end)

test("Escape cancels only while armed or drafting; other keys pass", function()
	local r = rig({ tool = "text" })
	eq(r.c.hook.key({ key = "Escape" }), false)
	r.c.arm()
	eq(r.c.hook.key({ key = "v" }), false)
	eq(r.c.hook.key({ key = "Enter" }), false)
	r.click(10, 10, 400, 150)
	eq(r.c.hook.key({ key = "Escape" }), true)
	eq(r.c.pending.v, nil)
	eq(r.tool.v, "text")
end)

-- ── hover ────────────────────────────────────────────────────────────────

test("hover outlines exactly what a click would target, with its badge", function()
	local r = rig()
	r.c.arm()
	r.c.hook.hover(0, 0, 400, 150, false)
	eq(
		r.c.hover.v,
		{ id = "menu-btn", rect = { x = 380, y = 130, w = 90, h = 40 }, kind = "Button", name = "Menu button" }
	)
	local sets = r.c.hover.sets
	r.c.hook.hover(0, 0, 401, 151, false) -- (same target: no write)
	eq(r.c.hover.sets, sets)
	r.c.hook.hover(0, 0, 400, 150, true)
	eq(r.c.hover.v.id, "label")
	eq(r.c.hover.v.kind, "Text")
	r.c.hook.hover(0, 0, 110, 850, false)
	eq({ r.c.hover.v.id, r.c.hover.v.kind }, { "home", "Screen" })
	r.c.hook.hover(0, 0, 550, 50, false)
	eq(r.c.hover.v, nil)
	r.c.hook.hover(0, 0, 400, 150, false)
	r.c.hook.hover(nil, nil, nil, nil, false) -- (left the board)
	eq(r.c.hover.v, nil)
end)

-- ── clicking ─────────────────────────────────────────────────────────────

test("a click drops the draft pin on the target; the tool stays armed", function()
	local r = rig()
	r.c.arm()
	eq(r.c.hook.press(30, 40, 400, 150, false), true)
	eq(r.c.pending.v, nil) -- (placed on release)
	r.c.hook.release(30, 40, 400, 150)
	local p = r.c.pending.v
	eq(p.kind, "point")
	eq(p.loc.node, "menu-btn")
	eq({ p.lx, p.ly, p.cx, p.cy }, { 30, 40, 400, 150 })
	eq(p.rect, { x = 380, y = 130, w = 90, h = 40 })
	eq(p.badge, { kind = "Button", name = "Menu button" })
	eq(r.tool.v, "comment")
end)

test("a small wobble is still a click (under the threshold)", function()
	local r = rig()
	r.c.arm()
	r.c.hook.press(30, 40, 400, 150, false)
	r.c.hook.drag(33, 44, 403, 154)
	eq(r.c.marquee.v, nil)
	r.c.hook.release(33, 44, 403, 154)
	eq(r.c.pending.v.kind, "point")
	eq(r.c.pending.v.cx, 400) -- (where it was pressed)
end)

test("Alt-click deep-selects", function()
	local r = rig()
	r.c.arm()
	r.click(30, 40, 400, 150, true)
	eq(r.c.pending.v.loc.node, "label")
end)

test("a click inside the entry doesn't move the draft", function()
	local r = rig()
	r.c.arm()
	r.click(30, 40, 400, 150)
	local n1 = r.c.pending.v.n
	r.c.entry_box.x, r.c.entry_box.y, r.c.entry_box.w, r.c.entry_box.h = 50, 20, 248, 42
	r.click(60, 30, 700, 150)
	eq(r.c.pending.v.n, n1)
	r.click(5, 5, 700, 150)
	eq(r.c.pending.v.loc.screen, "settings")
	eq(r.c.pending.v.n, n1 + 1)
end)

test("off every Screen: the draft goes, still armed", function()
	local r = rig()
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.click(1, 1, 550, 50)
	eq(r.c.pending.v, nil)
	eq(r.tool.v, "comment")
end)

test("the draft and its outlines follow the view", function()
	local r = rig({ view = { x = 10, y = 20, zoom = 2 } })
	r.c.arm()
	r.click(30, 40, 400, 150)
	local x, y = r.c.point(r.c.pending.v)
	eq({ x, y }, { 810, 320 })
	eq(r.c.rect_on_overlay(r.c.pending.v.rect), { x = 770, y = 280, w = 180, h = 80 })
	local r2 = rig()
	r2.c.arm()
	r2.click(30, 40, 400, 150)
	x, y = r2.c.point(r2.c.pending.v)
	eq({ x, y }, { 30, 40 })
end)

test("the entry sits under a small target, clear of its badge", function()
	local r = rig()
	r.c.arm()
	r.click(400, 150, 400, 150)
	local p = r.c.pending.v
	-- (menu-btn: 380,130 90x40 → below it, at its left edge)
	eq({ r.c.entry_at(p, { w = 1000, h = 1000 }) }, { 380, 178 })
	-- No room below: above the badge.
	eq({ r.c.entry_at(p, { w = 1000, h = 200 }) }, { 380, 130 - 22 - 6 - 42 })
	-- Near the right edge: kept inside.
	eq({ r.c.entry_at(p, { w = 500, h = 1000 }) }, { 500 - P.ENTRY_W - 8, 178 })
	-- A Screen (tall): beside the pin.
	r.click(110, 850, 110, 850)
	eq({ r.c.entry_at(r.c.pending.v, { w = 1000, h = 2000 }) }, { 110 + P.PIN / 2 + 6, 850 - P.PIN - 4 })
end)

-- ── zones ────────────────────────────────────────────────────────────────

test("a drag past the threshold draws a zone with a live count", function()
	local r = rig()
	r.c.arm()
	r.c.hook.press(130, 210, 130, 210, false)
	r.c.hook.drag(300, 300, 300, 300)
	eq(r.c.marquee.v, { x = 130, y = 210, w = 170, h = 90, count = 0 })
	r.c.hook.drag(470, 340, 470, 340)
	eq(r.c.marquee.v.count, 2)
	eq(r.c.hover.v, nil)
	r.c.hook.release(470, 340, 470, 340)
	eq(r.c.marquee.v, nil)
	local p = r.c.pending.v
	eq(p.kind, "zone")
	eq(p.count, 2)
	eq(p.rect, { x = 130, y = 210, w = 340, h = 130 })
	eq(p.loc, { screen = "home", x = 370, y = 110, zone = { x = 30, y = 110, w = 340, h = 130 } })
	eq({ p.cx, p.cy }, { 470, 210 }) -- (the pin at the zone's top right)
end)

test("dragging up and left normalises the zone", function()
	local r = rig()
	r.c.arm()
	r.drag(470, 340, 130, 210)
	eq(r.c.pending.v.rect, { x = 130, y = 210, w = 340, h = 130 })
end)

test("Escape during a drag drops the zone and keeps the tool", function()
	local r = rig()
	r.c.arm()
	r.c.hook.press(130, 210, 130, 210, false)
	r.c.hook.drag(300, 300, 300, 300)
	eq(r.c.hook.key({ key = "Escape" }), true)
	eq(r.c.marquee.v, nil)
	eq(r.tool.v, "comment")
	eq(r.c.hook.release(300, 300, 300, 300), false) -- (the late release: nothing)
	eq(r.c.pending.v, nil)
end)

test("a zone off every Screen places nothing", function()
	local r = rig()
	r.c.arm()
	eq(r.drag(510, 10, 590, 90), false)
	eq(r.c.pending.v, nil)
end)

-- ── snapshots are taken at the click ────────────────────────────────────

test("the snapshot is the one at the click, not at the save", function()
	local r = rig({ hold = true, selection = { "para" } })
	r.c.arm()
	r.click(30, 40, 400, 150)
	-- The board changes before Enter: renamed, selection changed.
	r.ix.by["menu-btn"].it.name = "Renamed"
	r.sel = {}
	r.c.post "Bolder"
	local target = r.comments[1].target
	has(target, '"Menu button"')
	has(target, "Selected: ")
	assert(not string.find(target, "Renamed", 1, true), "re-read at save")
end)

-- ── saving and the board ─────────────────────────────────────────────────

test("Enter saves with target, hands the note to board.saved, gives the tool back", function()
	local r = rig({ tool = "rectangle", session = "sess-1" })
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.c.post "  Make this bolder \n"
	local a = r.comments[1]
	eq(
		{ a.action, a.screen, a.x, a.y, a.node, a.nx, a.ny, a.text, a.zone },
		{ "add", "home", 300, 50, "menu-btn", 20, 20, "Make this bolder", nil }
	)
	eq(type(a.target), "string")
	eq(#r.saved, 1)
	local s = r.saved[1]
	eq(s.source, r.source)
	eq(s.sid, "sess-1")
	eq(s.note, {
		id = "c1",
		node = "menu-btn",
		screen = "home",
		text = "Make this bolder",
		x = 300,
		y = 50,
		target = a.target,
		number = 11,
	})
	eq(#r.queued, 0) -- (new comments don't take the add path)
	eq(r.tool.v, "rectangle")
	eq(r.c.pending.v, nil)
	eq(r.focused, 1)
	eq(r.toasts, {})
end)

test("a zone comment sends zone and target; the note keeps them", function()
	local r = rig()
	r.c.arm()
	r.drag(130, 210, 470, 340)
	r.c.post "Tighten this area"
	local a = r.comments[1]
	eq(a.zone, { x = 30, y = 110, w = 340, h = 130 })
	eq({ a.screen, a.x, a.y, a.node }, { "home", 370, 110, nil })
	has(a.target, "Target: zone x=30 y=110 w=340 h=130")
	eq(r.saved[1].note.zone, a.zone)
	eq(r.saved[1].note.target, a.target)
	eq(r.saved[1].sid, nil)
end)

test("the session: an id, a table with one, a function, or none", function()
	for _, case in
		{
			{ "s1", "s1" },
			{ { id = "s2" }, "s2" },
			{
				function()
					return { id = "s3" }
				end,
				"s3",
			},
			{ nil, nil },
			{ "", nil },
		}
	do
		local r = rig({ session = case[1] })
		eq(r.c.session(), case[2])
	end
end)

test("no board.saved: the note falls back to board.add", function()
	local r = rig({ no_saved = true })
	r.c.arm()
	r.click(0, 0, 110, 850)
	r.c.post "Spacing"
	eq(r.comments[1].node, nil)
	eq(r.queued[1].did, "d1")
	eq(r.queued[1].item.screen, "home")
	eq(r.queued[1].item.number, 11)
end)

test("empty words or no draft: nothing sent", function()
	local r = rig()
	r.c.post "hello"
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.c.post "   "
	eq(#r.comments, 0)
	eq(r.tool.v, "comment")
end)

test("one add at a time", function()
	local r = rig({ hold = true })
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.c.post "one"
	r.c.post "one"
	eq(#r.comments, 1)
	r.held[1](true, { id = "c9", n = 4 })
	eq(r.saved[1].note.id, "c9")
	eq(r.saved[1].note.number, 4)
	eq(r.tool.v, "move")
end)

test("a refused add keeps the draft open and hands on nothing", function()
	local r = rig({ reject = true })
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.c.post "hello"
	eq(#r.saved + #r.queued, 0)
	eq(r.tool.v, "comment")
	eq(r.c.pending.v ~= nil, true)
	eq(r.toasts, { "Comment not saved" })
	r.c.post "again" -- (not stuck busy)
	eq(#r.comments, 2)
end)

test("saved while the draft moved: the new draft stays", function()
	local r = rig({ hold = true })
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.c.post "first"
	r.click(5, 5, 700, 150)
	r.held[1](true, { id = "c1" })
	eq(r.saved[1].note.screen, "home")
	eq(r.c.pending.v.loc.screen, "settings")
	eq(r.tool.v, "comment")
end)

test("no board module, no did, or a failing board: saved, said so", function()
	for _, o in { { no_board = true }, { no_did = true, no_source = true }, { board_fails = true } } do
		local r = rig(o)
		r.c.arm()
		r.click(30, 40, 400, 150)
		r.c.post "hi"
		eq(#r.comments, 1)
		eq(#r.saved + #r.queued, 0)
		eq(r.toasts, { "Saved, not queued" })
		eq(r.tool.v, "move")
	end
end)

test("no comment API: told, nothing sent", function()
	local r = rig({ no_comment = true })
	r.c.arm()
	r.click(30, 40, 400, 150)
	r.c.post "hi"
	eq(r.toasts, { "Comments aren't available here" })
end)

test("Queue on an existing thread keeps target, zone and number (from n)", function()
	local r = rig()
	r.c.queue_thread({
		id = "c7",
		n = 7,
		screen = "home",
		node = "card",
		nx = 3,
		ny = 4,
		x = 23,
		y = 104,
		text = "Tighter",
		target = "Target: x",
		zone = { x = 1, y = 2, w = 3, h = 4 },
		replies = { { id = "r1" } },
		resolved = false,
	})
	eq(r.queued, {
		{
			did = "d1",
			item = {
				id = "c7",
				node = "card",
				screen = "home",
				text = "Tighter",
				x = 23,
				y = 104,
				target = "Target: x",
				zone = { x = 1, y = 2, w = 3, h = 4 },
				number = 7,
			},
		},
	})
	eq(#r.saved, 0)
	eq(r.toasts, { "Queued for revision" })
	local r2 = rig({ no_board = true })
	r2.c.queue_thread({ id = "c7", screen = "home", x = 1, y = 2, text = "t" })
	eq(r2.toasts, { "Couldn't queue this comment" })
	eq(r2.c.queue({ screen = "home" }), false)
end)

test("item: number wins over n; non-string target and non-table zone dropped", function()
	eq(P.item({ id = "a", n = 3, number = 5, target = 4, zone = "z" }), { id = "a", number = 5 })
end)

-- ── auto-send menu ───────────────────────────────────────────────────────

test("auto-send: state from board.auto, toggled by board.toggle, per chat", function()
	local r = rig({ session = { id = "chat-9" } })
	eq(r.c.auto(), false)
	eq(r.autos[1], { did = "d1", sid = "chat-9" })
	r.c.toggle_auto()
	eq(r.toggles, { { did = "d1", sid = "chat-9" } })
	eq(r.c.auto(), true)
	eq(r.c.auto_where(), "This chat")
	local r2 = rig()
	eq(r2.c.auto_where(), "Design agent")
	r2.c.toggle_auto()
	eq(r2.toggles[1].sid, nil)
end)

test("auto-send without the board API: off, and told on toggle", function()
	local r = rig({ no_auto = true })
	eq(r.c.auto(), false)
	r.c.toggle_auto()
	eq(r.toasts, { "Auto-send isn't available here" })
end)

test("the rail button's context menu: items and the board's menu panel", function()
	local r = rig()
	eq(type(r.c.menu_items), "function")
	local Kit = {
		pop_style = function(_L)
			return { bg = "pop", w = 200 }
		end,
	}
	eq(r.c.menu_style({}, Kit), { bg = "pop", w = 220 })
end)

print(`{passed} passed, {failed} failed`)
if failed > 0 then
	error "pins_test failed"
end
