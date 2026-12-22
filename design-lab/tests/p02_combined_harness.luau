--!nonstrict
-- Lanes 02 + 04 + 05 together on the real patched tab/canvas.luau, under
-- the fake `ui` of pan_ui.luau (p02_combined_test.py builds the copy). The
-- real page_source filters the roots, the real page_nav switches pages, lane
-- 04's api.camera glides and lane 05's selection rules pick layers:
-- - a switch in the middle of a momentum glide stops it, saves the page's
--   camera and selection, and the glide never moves the next page;
-- - Select All, Ctrl+click and the marquee only reach the shown page;
-- - coming back restores the camera exactly and the selection;
-- - a second tab opening on a page with a saved view shows that view
--   instead of the first fit (keep_view), and later saves its own.

local Fake = require("../pan_ui")
local state = Fake.state
local overlays = Fake.overlays
local timers = {}
local clock = 0
Fake.ui.after = function(_ms, f)
	table.insert(timers, f)
end
Fake.ui.now = function()
	return clock
end
-- (no window clock here: the glide's frames come from ui.after)
Fake.ui.next_frame = function()
	return false
end
local function tick(ms)
	clock += ms or 16
	local due = timers
	timers = {}
	for _, f in due do
		f()
	end
end
do
	local base = Fake.ui.use_state
	Fake.ui.use_state = function(v)
		local s = base(v)
		function s:set_key(path, x)
			local top = table.clone(self.v or {})
			local at = top
			for k = 1, #path - 1 do
				local nxt = table.clone(at[path[k]] or {})
				at[path[k]] = nxt
				at = nxt
			end
			at[path[#path]] = x
			self.v = top
		end
		return s
	end
end

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	else
		print("ok   " .. what)
	end
end

-- p1: card (0,0 200x200) holding btn; side (300,0). p2: other (0,0 200x200)
-- holding deep, right where btn is on p1.
local ROOTS = {
	card = { id = "card", v = 1, nodes = {
		{ id = "card", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 } },
		{ id = "btn", t = "rect", p = "card", box = { x = 20, y = 20, w = 50, h = 30 } },
		{ id = "label", t = "rect", p = "card", box = { x = 100, y = 120, w = 60, h = 20 } },
	} },
	side = { id = "side", v = 1, nodes = { { id = "side", t = "rect", box = { x = 300, y = 0, w = 100, h = 100 } } } },
	other = { id = "other", v = 1, nodes = {
		{ id = "other", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 } },
		{ id = "deep", t = "rect", p = "other", box = { x = 20, y = 20, w = 50, h = 30 } },
	} },
}
local PAGES = { { id = "p1", name = "One", count = 2 }, { id = "p2", name = "Two", count = 1 } }
local PAGE_OF = { card = "p1", side = "p1", other = "p2" }
local ORDER = { "card", "side", "other" }

local PSM = require("./page_source")
local Nav = require("./page_nav")
local Canvas = require("./canvas")

local function at(x, y, extra)
	local e = { x = x, y = y, local_x = x, local_y = y, shift = false, ctrl = false, alt = false, meta = false, cmd = false, clicks = 1, button = "left" }
	for k, v in extra or {} do
		e[k] = v
	end
	return e
end
local function key(name, extra)
	local k = { key = name, shift = false, ctrl = false, alt = false, meta = false, cmd = false, repeat_ = false, editing = false }
	for a, v in extra or {} do
		k[a] = v
	end
	k.cmd = k.ctrl
	return k
end

-- One Design tab: a page_source on a fake service, the source the Canvas
-- reads, the Canvas, its board overlay and api.
local function tab(did, first_page, saved_views, extra)
	local calls = {}
	local svc = {
		on = function() return function() end end,
		call = function(_s, name, args)
			table.insert(calls, { name = name, args = args })
			return { after = function(_x, ok)
				if name == "page_view" then
					if args.for_page and args.camera then
						saved_views[args.for_page] = { camera = args.camera, selection = args.selection }
					end
					ok({ current = args.page or first_page, views = saved_views })
				end
			end }
		end,
	}
	local roots = state({})
	roots.rev = 1
	local live = {}
	function roots:set_live(ri, l)
		live[ri] = l or nil
	end
	function roots:live_at(ri)
		return live[ri] ~= nil
	end
	local selected = state({})
	local source = {
		did = did, roots = roots, selection = selected, dark = state(false), flashes = state({}),
		edit = function(_ops, _label, opts)
			if opts and opts.done then
				opts.done(true, { version = 1, ids = {}, warnings = {} })
			end
		end,
		select = function(_ids) end, undo = function() end, redo = function() end, copy = function() end,
	}
	local ps = PSM.new(did)
	ps.attach(source, svc, {})
	local function show_page()
		local r = ps.filter({ pages = PAGES, page_of = PAGE_OF, order = ORDER, roots = {} })
		local list = {}
		for _, id in r.order do
			table.insert(list, ROOTS[id])
		end
		roots:set(list)
		roots.rev += 1
	end
	ps.reload = show_page
	ps.filter({ pages = PAGES, page_of = PAGE_OF, page = first_page, order = ORDER, roots = {} }, true)
	show_page()
	local api
	local n0 = #overlays
	local props = { source = source, id = did, tool = state("move"), expose = function(a)
		api = a
	end }
	for k, v in extra or {} do
		props[k] = v
	end
	Canvas(props)
	local board
	for i = n0 + 1, #overlays do
		if overlays[i].id == "design-canvas-" .. did then
			board = overlays[i]
		end
	end
	assert(board, "canvas overlay not built")
	assert(api, "canvas api not exposed")
	return { source = source, api = api, board = board, calls = calls, get = function() return api end }
end

local function sel_is(source, list)
	local s = table.clone(source.selection:peek())
	table.sort(s)
	local want = table.clone(list)
	table.sort(want)
	return table.concat(s, ",") == table.concat(want, ","), table.concat(s, ",")
end
local function cam_of(api)
	local v = api.view:peek()
	return if v then string.format("%.2f,%.2f,%.3f", v.x, v.y, v.zoom) else "nil"
end

-- ── one tab, two pages ────────────────────────────────────────────────────
local saved = {}
local T = tab("dA", "p1", saved)
local api, source, board = T.api, T.source, T.board
check(type(api.camera) == "table" and api.camera.get and api.camera.set and api.camera.cancel, "lane 04's api.camera is on the Canvas")
api.view:set({ x = 0, y = 0, zoom = 1 })

-- lane 05 Select All on page 1: only page 1's roots
source.selection:set({})
board.on_key(key("a", { ctrl = true, code = "KeyA" }))
do
	local ok, got = sel_is(source, { "card", "side" })
	check(ok, "Ctrl+A on page 1 selects page 1's roots, got " .. got)
end

-- a momentum glide: a quick pan, then let go
api.camera.begin()
for i = 1, 5 do
	clock += 16
	api.camera.sample(-40, 0, clock)
end
clock += 8
local flung = api.camera.fling()
check(flung and api.camera.gliding(), "a fling starts a glide")
tick(16)
tick(16)
local moving = cam_of(api)
check(moving ~= "0.00,0.00,1.000", "the glide moves page 1's camera: " .. moving)

-- switch mid-glide
check(Nav.switch(source, T.get, "p2"), "switch to page 2")
check(not api.camera.gliding(), "the glide stopped at the switch")
check(saved.p1 and string.format("%.2f,%.2f,%.3f", saved.p1.camera.x, saved.p1.camera.y, saved.p1.camera.zoom) == moving,
	"page 1's camera saved where the glide was")
check(saved.p1 and #saved.p1.selection == 2, "page 1's selection saved")
check(api.view:peek() == nil, "page 2 first visit: the Canvas fits it")
api.view:set({ x = 60, y = 40, zoom = 1 }) -- (the fit the Canvas's first-sight effect makes in the host)
local fitted = cam_of(api)
for _ = 1, 30 do
	tick(16)
end
check(cam_of(api) == fitted, "no leftover glide moves page 2 (" .. fitted .. " → " .. cam_of(api) .. ")")
check(#source.roots:peek() == 1 and source.roots:peek()[1].id == "other", "the Canvas holds page 2's root only")
do
	local ok, got = sel_is(source, {})
	check(ok, "selection is per page: page 2 starts empty, got " .. got)
end

-- lane 05 on page 2: Ctrl+click at btn's place deep-selects page 2's layer
local function to_screen(x, y)
	local v = api.view:peek()
	return x * v.zoom + v.x, y * v.zoom + v.y
end
local sx, sy = to_screen(30, 30)
board.on_press(at(sx, sy, { ctrl = true }))
board.on_release(at(sx, sy, { ctrl = true }))
do
	local ok, got = sel_is(source, { "deep" })
	check(ok, "Ctrl+click deep-selects page 2's layer, not page 1's btn, got " .. got)
end
source.selection:set({})
board.on_key(key("a", { ctrl = true, code = "KeyA" }))
do
	local ok, got = sel_is(source, { "other" })
	check(ok, "Ctrl+A on page 2 selects page 2's root only, got " .. got)
end
local x0, y0 = to_screen(-50, -50)
local x1, y1 = to_screen(450, 250)
source.selection:set({})
board.on_press(at(x0, y0))
board.on_pointer_move(at((x0 + x1) / 2, (y0 + y1) / 2))
board.on_pointer_move(at(x1, y1))
board.on_release(at(x1, y1))
do
	local ok, got = sel_is(source, { "other" })
	check(ok, "a marquee over both pages' places picks page 2's root only, got " .. got)
end
source.selection:set({ "deep" })

-- back to page 1: exact camera and selection
check(Nav.switch(source, T.get, "p1"), "back to page 1")
check(cam_of(api) == moving, "page 1's camera back exactly: " .. cam_of(api))
do
	local ok, got = sel_is(source, { "card", "side" })
	check(ok, "page 1's selection back, got " .. got)
end
check(saved.p2 and saved.p2.selection[1] == "deep", "page 2's selection saved on the way out")

-- a reveal across pages (Find, an agent link) during a wheel-eased zoom
api.camera.zoom_to(3, 100, 100, true)
Nav.reveal(source, T.get, "other", false)
for _ = 1, 30 do
	tick(16)
end
check(source.page:peek() == "p2", "reveal switched to page 2")
do
	local ok, got = sel_is(source, { "other" })
	check(ok, "reveal selected the layer, got " .. got)
end
check(not api.camera.gliding(), "no glide after reveal")

-- ── a second tab opening on page 2 with a saved view ──────────────────────
local saved2 = { p2 = { camera = { x = -40, y = -30, zoom = 2 }, selection = { "deep", "gone" } } }
local U = tab("dB", "p2", saved2)
local stop = Nav.keep_view(U.source, U.get, { every = 16 })
U.api.view:set({ x = 60, y = 40, zoom = 1 }) -- the host's first fit
tick(16)
check(cam_of(U.api) == "-40.00,-30.00,2.000", "first open shows the page's saved camera, got " .. cam_of(U.api))
do
	local ok, got = sel_is(U.source, { "deep" })
	check(ok, "first open restores the saved selection (layers still there), got " .. got)
end
-- the person pans with lane 04's camera: the view is saved for page 2
U.api.camera.set({ x = 10, y = 20, zoom = 1.5 })
tick(16)
tick(16)
check(saved2.p2.camera.x == 10 and saved2.p2.camera.zoom == 1.5, "the settled view is saved for the page")
local n = #U.calls
tick(16)
tick(16)
check(#U.calls == n, "an unchanged view isn't saved again")
stop()

-- ── the command palette asks for its actions again each time it opens ─────
do
	local body
	Fake.ui.presence = function(key, build)
		body = { key = key, build = build }
		return { kind = "presence" }
	end
	local Palette = require("./palette")
	local L = setmetatable({}, { __index = function()
		return "#000000"
	end })
	local page, asked, ran = "Page 1", 0, nil
	local function actions()
		asked += 1
		local cur = page
		return {
			{ section = "Pages", label = "Rename " .. cur, run = function()
				ran = cur
			end },
			{ section = "Pages", label = "Delete page", run = function() end, why = function()
				return if cur == "Page 1" then "Only page" else nil
			end },
		}
	end
	local open = state(false)
	Palette.Palette { L = L, open = open, actions = actions, left = function()
		return 0
	end }
	local function rows()
		body.key()
		local out = {}
		for _, n in body.build(body.key()).props do
			if type(n) == "table" and n.props and n.props.role == "option" then
				table.insert(out, n.props)
			end
		end
		return out
	end
	open:set(true)
	local first = rows()
	check(first[1] and first[1].label == "Rename Page 1", "palette rows on first open")
	local key1 = body.key()
	open:set(false)
	body.key()
	page = "Dashboards" -- the person switches page with the palette closed
	open:set(true)
	local again = rows()
	check(again[1] and again[1].label == "Rename Dashboards", "reopened palette rows follow the current page, got " .. tostring(again[1] and again[1].label))
	check(body.key() ~= key1, "reopened palette keys its rows anew")
	again[1].on_click()
	check(ran == "Dashboards", "a palette row runs against the page shown now, got " .. tostring(ran))
	check(asked == 3, "actions asked at mount and once per open, got " .. asked)
end

-- ── keyboard focus: the Canvas's keys, a field's, the pages row's ─────────
do
	local found, pal, undos, redos, focused = 0, 0, 0, 0, 0
	local F = tab("dF", "p1", {}, {
		on_find = function() found += 1 end,
		on_palette = function() pal += 1 end,
	})
	F.source.undo = function() undos += 1 end
	F.source.redo = function() redos += 1 end
	F.board.on_mount({ focus = function() focused += 1 end })
	focused = 0
	local function press(name, extra)
		return F.board.on_key(key(name, extra))
	end
	check(press("f", { ctrl = true, code = "KeyF" }) == true and found == 1, "Ctrl+F on the Canvas opens Find once")
	check(press("p", { ctrl = true, code = "KeyP" }) == true and pal == 1, "Ctrl+P on the Canvas opens the palette once")
	press("z", { ctrl = true, code = "KeyZ" })
	press("z", { ctrl = true, shift = true, code = "KeyZ" })
	check(undos == 1 and redos == 1, "Ctrl+Z undoes, Ctrl+Shift+Z redoes on the Canvas")
	-- a text field being edited (a layer name, Find's field, the palette's): the Canvas keeps out
	local before = { found, pal, undos, redos }
	for _, k in { { "f", { ctrl = true } }, { "p", { ctrl = true } }, { "z", { ctrl = true } }, { "Delete", {} }, { "a", { ctrl = true } }, { "v", {} } } do
		local extra = table.clone(k[2])
		extra.editing = true
		check(press(k[1], extra) == nil, "a field being edited keeps " .. k[1] .. (if extra.ctrl then " with Ctrl" else "") .. " from the Canvas")
	end
	check(found == before[1] and pal == before[2] and undos == before[3] and redos == before[4], "no Canvas action ran while a field was edited")
	-- lane 02's editor keys (through the parity hub, before the Canvas)
	local Ext = require("./ext/p02_pages")
	local ctx = { source = F.source, api = function() return F.api end }
	check(F.source.page:peek() == "p1", "page 1 shown")
	check(Ext.key(ctx, key("PageDown", { alt = true })) == true and F.source.page:peek() == "p2", "Alt+PageDown shows the next page")
	check(Ext.key(ctx, key("PageUp", { alt = true })) == true and F.source.page:peek() == "p1", "Alt+PageUp shows the previous page")
	check(Ext.key(ctx, key("PageDown", { alt = true, editing = true })) == false and F.source.page:peek() == "p1", "Alt+PageDown in a field is the field's")
	-- the pages row: F2 renames, Delete deletes and gives keys back to the Canvas
	local reg = {}
	local base_state = Fake.ui.state
	Fake.ui.state = function(k, v)
		if reg[k] == nil then
			reg[k] = state(v)
		end
		return reg[k]
	end
	Fake.ui.show = function(_when, child)
		return { kind = "show", props = { child } }
	end
	Fake.ui.each = function(list, fn)
		local rows = {}
		for _, item in (if type(list) == "table" and list.peek then list:peek() else list) or {} do
			table.insert(rows, fn(item))
		end
		return { kind = "each", rows = rows }
	end
	local deleted
	F.source.call = function(name, args)
		return { after = function(_x, ok)
			if name == "page" and args.action == "delete" then
				deleted = args.id
				ok({ pages = { PAGES[1] } })
			end
		end }
	end
	local panel = Nav.Panel({ L = setmetatable({}, { __index = function() return "#000000" end }), source = F.source, api = F.get })
	local rows = {}
	local function walk(n)
		if type(n) ~= "table" then
			return
		end
		if n.props and type(n.props) == "table" and type(n.props.id) == "string" and string.find(n.props.id, "^page%-row%-") then
			rows[n.props.id] = n.props
		end
		for _, c in n.rows or {} do
			walk(c)
		end
		if n.props and type(n.props) == "table" then
			for _, c in ipairs(n.props) do
				walk(c)
			end
		end
	end
	walk(panel)
	local r2 = rows["page-row-p2"]
	check(r2 ~= nil, "the pages list has a row for page 2")
	if r2 then
		r2.on_key(key("F2"))
		check(Nav.renaming(F.source):peek() == "p2", "F2 on a page row renames it in place")
		Nav.renaming(F.source):set(nil)
		check(r2.on_key(key("Delete", { editing = true })) ~= true and deleted == nil, "Delete inside the rename field is the field's")
		Nav.switch(F.source, F.get, "p2")
		focused = 0
		r2.on_key(key("Delete"))
		check(deleted == "p2", "Delete on the row deletes its page")
		check(F.source.page:peek() == "p1", "the next page is shown")
		check(focused == 1, "the Canvas has the keys again")
		press("z", { ctrl = true, code = "KeyZ" })
		check(undos == 2, "so the next Ctrl+Z undoes the delete")
	end
	Fake.ui.state = base_state
end

print(`p02 combined: {checks - failures} passed, {failures} failed`)
if failures > 0 then
	error("p02 combined harness failed")
end
