--!nonstrict
-- The Canvas's first view, and what follows it, under a reactive fake `ui`:
-- effects really rerun when a state they read changes (pan_ui's effects never
-- run). The real tab/canvas.luau of whatever assembly this copy holds (01
-- alone, as lane 17's build, or with 02, 04, 05) gets:
-- - auto-fit: size and roots in each order, placeholders filled later, a size
--   under 64 points first, a small window, Properties open before the size;
-- - after the fit: Properties toggled, the tab narrowed, the editor stretched
--   past a clipped edge, edits and a reload;
-- - after a manual pan: Properties, a sharp shrink (with a panel over the side
--   the content is kept on), a pan away to empty board, edits;
-- - with lane 02: the window's saved page view restored over the first fit
--   (and not over a pan the person made first), and the old page race.
-- Every line records both how much of the content is in the area the panels
-- leave free and how much is anywhere on the Canvas: content under a panel is
-- not blank and still hidden. FAIL marks:
--   auto-fit: under half in the free area (or, when the free area is under
--     240x160, under half on the Canvas or none free), or a speck;
--   after a change: under a quarter in the free area;
--   a sharp shrink: no 24x24 point piece left in the free area;
--   a pan away, an edit: the person's view moved;
--   an untouched fit back at its first size: not within 10% zoom and 5% centre
--     of the first fit (04's follow-up to 3fc982809).

local Fake = require("../pan_ui")
local ui = Fake.ui
local overlays = Fake.overlays

-- ── a small reactive core ─────────────────────────────────────────────────
local current = nil
local queue, flushing = {}, false
local function run(e)
	for s in e.deps do
		s.subs[e] = nil
	end
	e.deps = {}
	local was = current
	current = e
	local ok, err = pcall(e.f)
	current = was
	if not ok then
		print("effect error: " .. tostring(err))
	end
end
local function flush()
	if flushing then
		return
	end
	flushing = true
	while #queue > 0 do
		local e = table.remove(queue, 1)
		e.queued = false
		if not e.dead then
			run(e)
		end
	end
	flushing = false
end
local function notify(s)
	local subs = s.subs
	s.subs = {}
	for e in subs do
		if not e.queued then
			e.queued = true
			table.insert(queue, e)
		end
	end
	flush()
end
local function rstate(v)
	local s = { v = v, subs = {}, rev = 1 }
	function s:get()
		if current then
			self.subs[current] = true
			current.deps[self] = true
		end
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
		self.rev += 1
		notify(self)
	end
	function s:set_key(i, x)
		local t = table.clone(self.v or {})
		t[i] = x
		self:set(t)
	end
	function s:touch()
		notify(self)
	end
	return s
end
ui.use_state = rstate
ui.state = function(_key, v)
	return rstate(v)
end
ui.computed = function(f)
	return { get = f, peek = function()
		local was = current
		current = nil
		local v = f()
		current = was
		return v
	end }
end
ui.shared = function(_key, v)
	return rstate(v)
end
ui.effect = function(f)
	run({ f = f, deps = {} })
end
ui.batch = function(f)
	f()
end
ui.next_frame = function()
	return false
end
local timers = {}
ui.after = function(_ms, f)
	table.insert(timers, f)
end
local function tick()
	local due = timers
	timers = {}
	for _, f in due do
		pcall(f)
	end
end

-- ── fixtures ──────────────────────────────────────────────────────────────
local function root(id, x, y, w, h)
	return { id = id, v = 1, nodes = { { id = id, t = "frame", box = { x = x, y = y, w = w, h = h } } } }
end
local FULL = { root("a", 0, 0, 1440, 900), root("b", 1600, 0, 400, 800) }
local EXTENT = { 0, 0, 2000, 900 }

local Canvas = require("./canvas")
-- (the runner writes p02_flags.luau: is lane 02 wired into this assembly?)
local okf, flags = pcall(function()
	return require("./p02_flags")
end)
local has_pages = okf and type(flags) == "table" and flags.pages == true

local function mount(opts)
	local roots = rstate(opts.roots or {})
	roots.rev = 1
	local real_set = roots.set
	function roots:set(x)
		real_set(self, x)
		self.rev += 1
	end
	local live = {}
	function roots:set_live(ri, l)
		live[ri] = l or nil
	end
	function roots:live_at(ri)
		return live[ri] ~= nil
	end
	local ins = rstate({ l = 0, t = 0, r = 0, b = 0 })
	local source = {
		did = opts.did, roots = roots, selection = rstate({}), dark = rstate(false), flashes = rstate({}),
		edit = function() end, select = function() end, undo = function() end, redo = function() end, copy = function() end,
	}
	local api
	local n0 = #overlays
	Canvas({ source = source, id = opts.did, tool = rstate("move"), insets = function()
		return ins:get()
	end, expose = function(a)
		api = a
	end })
	local board
	for i = n0 + 1, #overlays do
		if overlays[i].id == "design-canvas-" .. opts.did then
			board = overlays[i]
		end
	end
	assert(board and api, "canvas not built")
	return { roots = roots, ins = ins, api = api, board = board, source = source }
end

-- What the person sees of the content `e` (board points, default the board).
local function measure(m, w, h, extent)
	local v = m.api.view:peek()
	if not v then
		return nil
	end
	local e = extent or EXTENT
	local i = m.ins:peek()
	local x0, y0 = v.x + e[1] * v.zoom, v.y + e[2] * v.zoom
	local x1, y1 = x0 + e[3] * v.zoom, y0 + e[4] * v.zoom
	local area = math.max(1, (x1 - x0) * (y1 - y0))
	local function part(ax0, ay0, ax1, ay1)
		return math.max(0, math.min(x1, ax1) - math.max(x0, ax0)), math.max(0, math.min(y1, ay1) - math.max(y0, ay0))
	end
	local fx, fy = part(i.l, i.t, w - i.r, h - i.b)
	local cx, cy = part(0, 0, w, h)
	return {
		v = v, e = e, w = w, h = h,
		free = fx * fy / area, canvas = cx * cy / area,
		fw = fx, fh = fy, aw = w - i.l - i.r, ah = h - i.t - i.b,
	}
end
local function describe(r)
	if not r then
		return "no view"
	end
	return string.format("view %.0f,%.0f @%.3f; free area %d%% (%.0fx%.0f pt of %.0fx%.0f), whole Canvas %d%%",
		r.v.x, r.v.y, r.v.zoom, math.floor(r.free * 100 + 0.5), r.fw, r.fh, r.aw, r.ah, math.floor(r.canvas * 100 + 0.5))
end
local function cam_text(v)
	return if v then string.format("%.0f,%.0f @%.3f", v.x, v.y, v.zoom) else "none"
end

local bad = 0
local function report(name, ok, detail)
	if not ok then
		bad += 1
	end
	print(string.format("%s %s: %s", if ok then "ok  " else "FAIL", name, detail))
end
-- auto-fit: half the content in the free area, at a real zoom
local function fit(name, m, w, h, extent, note)
	local r = measure(m, w, h, extent)
	local ok = false
	if r then
		local e = r.e
		local speck = r.v.zoom < 0.4 * math.min(w / e[3], h / e[4])
		if r.aw < 240 or r.ah < 160 then
			ok = r.canvas >= 0.5 and r.free > 0 and not speck
		else
			ok = r.free >= 0.5 and not speck
		end
	end
	report(name, ok, describe(r) .. (note or ""))
	return r
end
-- after a change: at least a quarter of the content in the free area
local function kept(name, m, w, h, extent, note)
	local r = measure(m, w, h, extent)
	report(name, r ~= nil and r.free >= 0.25, describe(r) .. (note or ""))
	return r
end
-- after a sharp shrink: a piece to find and grab, not under a panel
local function reachable(name, m, w, h, extent)
	local r = measure(m, w, h, extent)
	local ok = r ~= nil and r.fw >= math.min(24, r.aw) and r.fh >= math.min(24, r.ah)
	report(name, ok, describe(r) .. (if r and ok and r.free < 0.25 then " (a strip only)" else ""))
	return r
end
-- an untouched fit back where it was: zoom within 10% of the first fit's,
-- the content's centre within 5% of where the first fit put it
local function recovered(name, m, w, h, v0, extent)
	local r = measure(m, w, h, extent)
	local ok = false
	local note = ""
	if r and v0 then
		local e = r.e
		local function centre(v)
			return v.x + (e[1] + e[3] / 2) * v.zoom, v.y + (e[2] + e[4] / 2) * v.zoom
		end
		local cx, cy = centre(r.v)
		local c0x, c0y = centre(v0)
		local dz = math.abs(r.v.zoom - v0.zoom) / v0.zoom
		ok = dz <= 0.1 and math.abs(cx - c0x) <= 0.05 * w and math.abs(cy - c0y) <= 0.05 * h and r.free >= 0.5
		note = string.format("; first fit %s, zoom off by %d%%, centre off by %.0f,%.0f pt", cam_text(v0),
			math.floor(dz * 100 + 0.5), cx - c0x, cy - c0y)
	end
	report(name, ok, describe(r) .. note)
	return r
end
-- a view the person chose: kept as it was
local function untouched(name, m, w, h, before)
	local v = m.api.view:peek()
	local same = v ~= nil and before ~= nil and math.abs(v.x - before.x) < 0.5 and math.abs(v.y - before.y) < 0.5
		and math.abs(v.zoom - before.zoom) < 1e-4
	report(name, same, `was {cam_text(before)}; ` .. describe(measure(m, w, h)))
end
-- a pan by the person (through lane 04's camera when present)
local function pan(m, x, y, zoom)
	local c = { x = x, y = y, zoom = zoom }
	if type(m.api.camera) == "table" and m.api.camera.set then
		m.api.camera.set(c)
	else
		m.api.view:set(c)
	end
	return c
end
local function ticks(n)
	for _ = 1, n or 40 do
		tick()
	end
end
local PROPS_L = { l = 290, t = 60, r = 0, b = 0 }
local PROPS_R = { l = 0, t = 0, r = 280, b = 0 }
local NONE = { l = 0, t = 0, r = 0, b = 0 }

print("-- auto-fit")
-- 1. size first, then the opening answer
do
	local m = mount({ did = "s1" })
	m.board.on_resize({ w = 1200, h = 800 })
	report("size, then roots (no view yet)", m.api.view:peek() == nil, "view " .. cam_text(m.api.view:peek()))
	m.roots:set(FULL)
	fit("size, then roots", m, 1200, 800)
end
-- 2. the opening answer first, then the size
do
	local m = mount({ did = "s2", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	fit("roots, then size", m, 1200, 800)
end
-- 3. roots still to come, with the overview's boxes (pending)
do
	local m = mount({ did = "s3" })
	m.board.on_resize({ w = 1200, h = 800 })
	m.roots:set({ { id = "a", nodes = {}, pending = { "a", 0, 0, 1440, 900 } }, { id = "b", nodes = {}, pending = { "b", 1600, 0, 400, 800 } } })
	fit("placeholders with the overview's boxes", m, 1200, 800)
	m.roots:set_key(1, FULL[1])
	m.roots:set_key(2, FULL[2])
	fit("  then their roots by set_key", m, 1200, 800)
end
-- 4. roots still to come, no overview: nothing to fit until set_key fills them
do
	local m = mount({ did = "s4" })
	m.board.on_resize({ w = 1200, h = 800 })
	m.roots:set({ { id = "a", nodes = {} }, { id = "b", nodes = {} } })
	local before = m.api.view:peek()
	m.roots:set_key(1, FULL[1])
	m.roots:set_key(2, FULL[2])
	fit("empty placeholders, then set_key", m, 1200, 800, nil, if before == nil then " (no view before the roots came)" else nil)
end
-- 5. a transient size under 64 points before the real one (a layout pass)
for _, sliver in { { w = 1200, h = 12 }, { w = 40, h = 800 }, { w = 0, h = 0 } } do
	local m = mount({ did = `s5-{sliver.w}x{sliver.h}`, roots = FULL })
	m.board.on_resize(sliver)
	local early = m.api.view:peek()
	m.board.on_resize({ w = 1200, h = 800 })
	fit(`transient {sliver.w}x{sliver.h}, then 1200x800`, m, 1200, 800, nil,
		if early then `; a view was set at the sliver ({cam_text(early)})` else "; no view at the sliver")
end
-- 6. a small window, alone and with Properties open
do
	local m = mount({ did = "s6a", roots = FULL })
	m.board.on_resize({ w = 480, h = 320 })
	fit("small window 480x320", m, 480, 320)
	local m2 = mount({ did = "s6b", roots = FULL })
	m2.ins:set(PROPS_L)
	m2.board.on_resize({ w = 480, h = 320 })
	fit("small window 480x320, Properties open (free 190x260)", m2, 480, 320)
end
-- 7. Properties open before the first size
do
	local m = mount({ did = "s7", roots = FULL })
	m.ins:set(PROPS_L)
	m.board.on_resize({ w = 1200, h = 800 })
	fit("Properties open before the first size", m, 1200, 800)
	local m2 = mount({ did = "s7r", roots = FULL })
	m2.ins:set(PROPS_R)
	m2.board.on_resize({ w = 1200, h = 800 })
	fit("Properties on the right before the first size", m2, 1200, 800)
end

print("-- after the fit")
-- 8. Properties toggled, the tab narrowed and widened, the editor stretched
do
	local m = mount({ did = "s8", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	m.ins:set(PROPS_L)
	kept("Properties shown (insets only)", m, 1200, 800)
	m.board.on_resize({ w = 940, h = 800 })
	kept("a narrower canvas (a panel docked beside it)", m, 940, 800)
	m.board.on_resize({ w = 640, h = 800 })
	kept("a 640 wide tab (free 350)", m, 640, 800)
	m.ins:set(NONE)
	m.board.on_resize({ w = 1200, h = 800 })
	kept("Properties hidden, back to 1200", m, 1200, 800)
	m.board.on_resize({ w = 1200, h = 2400 })
	kept("the editor stretched past a clipped edge (1200x2400, 800 shown)", m, 1200, 800)
	m.board.on_resize({ w = 1200, h = 800 })
	kept("  and back to 1200x800", m, 1200, 800)
	m.board.on_resize({ w = 1440, h = 900 })
	kept("maximised to 1440x900", m, 1440, 900)
	m.board.on_resize({ w = 360, h = 240 })
	kept("shrunk to 360x240", m, 360, 240)
end
-- 8b. (04's follow-up) an untouched first fit through a narrow tab and back:
-- on the way back it is as it was, at once (no tick), in size and centre;
-- a transient overheight still leaves it alone
do
	local m = mount({ did = "s8b", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	local v0 = m.api.view:peek()
	m.ins:set(PROPS_L)
	m.board.on_resize({ w = 640, h = 800 })
	kept("untouched fit, Properties shown, 640 wide", m, 640, 800)
	m.ins:set(NONE)
	m.board.on_resize({ w = 1200, h = 800 })
	recovered("  Properties hidden, back to 1200: the first fit's size and centre", m, 1200, 800, v0)
	m.board.on_resize({ w = 1200, h = 2400 })
	kept("  then a transient overheight (1200x2400, 800 shown)", m, 1200, 800)
	m.board.on_resize({ w = 1200, h = 800 })
	recovered("  and back to 1200x800", m, 1200, 800, v0)
end
-- 9. a document change after the first fit: the roots rewritten, then a whole set
do
	local m = mount({ did = "s9", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	local v0 = m.api.view:peek()
	m.roots:set_key(1, root("a", 0, 0, 1440, 1000))
	untouched("an edit (set_key): view kept", m, 1200, 800, v0)
	m.roots:set({ FULL[1], FULL[2], root("c", 2100, 0, 300, 300) })
	kept("roots added (set)", m, 1200, 800, { 0, 0, 2400, 1000 })
	m.roots:set({})
	m.roots:set(FULL)
	kept("all roots gone and back (a reload)", m, 1200, 800)
end

print("-- after a manual pan")
-- 10. the person pans so the board runs off the right edge, then the layout changes
do
	local m = mount({ did = "s10", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	local z = m.api.view:peek().zoom
	local p = pan(m, 600, 100, z)
	untouched("panned (board from x 600)", m, 1200, 800, p)
	m.ins:set(PROPS_L)
	untouched("  Properties shown over the left: the pan kept", m, 1200, 800, p)
	kept("  so much in the free area", m, 1200, 800)
	m.board.on_resize({ w = 940, h = 800 })
	kept("  the tab narrowed to 940", m, 940, 800)
	m.board.on_resize({ w = 420, h = 800 })
	reachable("  a sharp shrink to 420 (Properties over the left 290)", m, 420, 800)
end
-- 11. the same sharp shrink with Properties over the side the content is kept on
do
	local m = mount({ did = "s11", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	local z = m.api.view:peek().zoom
	pan(m, 600, 100, z)
	m.ins:set(PROPS_R)
	kept("panned to x 600, Properties over the right 280", m, 1200, 800)
	m.board.on_resize({ w = 700, h = 800 })
	reachable("  shrunk to 700 (free 420)", m, 700, 800)
	m.board.on_resize({ w = 420, h = 800 })
	reachable("  shrunk to 420 (free 140)", m, 420, 800)
end
-- 12. a pan away to empty board: no layout change brings the board back
do
	local m = mount({ did = "s12", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	local z = m.api.view:peek().zoom
	local p = pan(m, -3000, 100, z)
	m.board.on_resize({ w = 940, h = 800 })
	untouched("panned away, the tab narrowed", m, 940, 800, p)
	m.ins:set(PROPS_L)
	m.board.on_resize({ w = 1200, h = 800 })
	untouched("  Properties shown, the tab widened", m, 1200, 800, p)
	m.roots:set_key(1, root("a", 0, 0, 1440, 1000))
	untouched("  an edit", m, 1200, 800, p)
end
-- 13. a pan, then roots added: the pan kept
do
	local m = mount({ did = "s13", roots = FULL })
	m.board.on_resize({ w = 1200, h = 800 })
	local p = pan(m, 200, 50, 0.8)
	m.roots:set({ FULL[1], FULL[2], root("c", 2100, 0, 300, 300) })
	untouched("panned and zoomed, then roots added", m, 1200, 800, p)
end

-- 14. lane 02: the window's page restored over the first fit (keep_view)
if has_pages then
	print("-- the window's saved page view")
	local okn, Nav = pcall(function()
		return require("./page_nav")
	end)
	if okn and type(Nav) == "table" and Nav.keep_view then
		local SAVED = { x = -100, y = 40, zoom = 0.3 } -- a place that shows board "a"
		local function restore(name, order)
			local m = mount({ did = name, roots = order.roots_first and FULL or {} })
			m.source.page = rstate("page-1")
			m.source.pages = rstate({ { id = "page-1", name = "Page 1" } })
			local pending = {}
			m.source.call = function(op, args)
				local p = {}
				function p:after(ok, _err)
					if op == "page_view" and next(args) == nil then
						table.insert(pending, ok)
					else
						ok(nil)
					end
				end
				return p
			end
			local function answer()
				for _, f in pending do
					f({ views = { ["page-1"] = { camera = SAVED, selection = {} } } })
				end
				pending = {}
			end
			Nav.keep_view(m.source, function()
				return m.api
			end, { every = 100000 })
			local panned = nil
			for _, step in order.steps do
				if step == "answer" then
					answer()
				elseif step == "roots" then
					m.roots:set(FULL)
				elseif step == "sliver" then
					m.board.on_resize({ w = 1200, h = 20 })
				elseif step == "size" then
					m.board.on_resize({ w = 1200, h = 800 })
				elseif step == "pan" then
					panned = pan(m, 150, 120, 0.45)
				elseif step == "properties" then
					m.ins:set(PROPS_L)
					m.board.on_resize({ w = 940, h = 800 })
				end
				ticks(3)
			end
			ticks(40)
			local w = if order.narrow then 940 else 1200
			if panned then
				untouched(name, m, w, 800, panned)
				return
			end
			local v = m.api.view:peek()
			local same = v ~= nil and math.abs(v.zoom - SAVED.zoom) < 1e-3
			local r = measure(m, w, 800)
			report(name, same and r ~= nil and r.free >= 0.25, `saved {cam_text(SAVED)}; ` .. describe(r))
		end
		restore("restored: roots, size, then the saved view", { roots_first = true, steps = { "size", "answer" } })
		restore("restored: the saved view before the size", { roots_first = true, steps = { "answer", "sliver", "size" } })
		restore("restored: the saved view before the roots", { steps = { "answer", "size", "roots" } })
		restore("restored, then Properties docked (940 wide)", { roots_first = true, narrow = true, steps = { "size", "answer", "properties" } })
		restore("a pan before the saved view came: the pan kept", { roots_first = true, steps = { "size", "pan", "answer" } })
	else
		print("info page_nav.keep_view not in this assembly")
	end
	-- 15. a page shown with another page's saved camera (the race fixed in 0c5ba3dc5)
	local m = mount({ did = "s15", roots = { root("dash", -4206, 2963, 1440, 1907) } })
	m.board.on_resize({ w = 1200, h = 800 })
	m.api.view:set({ x = 2215.9, y = -135.8, zoom = 0.514 })
	print("info lane 02 race before 0c5ba3dc5 (camera of Page 1 over Boards' roots): " .. describe(measure(m, 1200, 800, { -4206, 2963, 1440, 1907 })))
else
	print("info lane 02 not in this assembly: no saved page view, no page race")
end
tick()
print(string.format("first view: %d problem(s)", bad))
if bad > 0 then
	error("first view harness found problems")
end
