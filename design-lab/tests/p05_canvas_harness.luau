--!nonstrict
-- Lane 05: the real (patched) tab/canvas.luau under the fake `ui` of
-- pan_ui.luau. Two roots on two pages overlap at the same place. As lane 02
-- delivers it, the Canvas gets the current page's roots; with a stale list
-- that still holds the other page's roots, no hit, box or Select All picks
-- a layer of another page either.
-- Ctrl+drag deep-box-selects (a container fully inside is picked itself,
-- else its layers), Ctrl+click deep-selects, the arrange keys send one
-- edit, Ctrl+V pastes onto the current page, and a corner drag in Scale
-- mode sends one recursive `scale` edit with the opposite corner as anchor.
-- p05_selection_test.py puts this in tab/ of a private copy and runs it.

-- (`-a lane04`: p05_selection_test.py found lane 04's hooks in the
-- assembled canvas; a cam_prefs module alone, copied by an overlay with
-- lane 04 not applied, doesn't count)
local LANES = table.concat({ ... }, " ")
local LANE04 = string.find(LANES, "lane04", 1, true) ~= nil
local Fake = require("../pan_ui")
local state = Fake.state
local overlays = Fake.overlays
-- Timers wait until the harness lets time pass (`tick()`).
local timers = {}
Fake.ui.after = function(_ms, f)
	table.insert(timers, f)
end
local function tick()
	local due = timers
	timers = {}
	for _, f in due do
		f()
	end
end
-- (zgx states also take `set_key(path, v)`: one key deep inside)
do
	local base = Fake.ui.use_state
	Fake.ui.use_state = function(v)
		local s = base(v)
		function s:set_key(path, x)
			Fake.last_set_key = { path = path, v = x }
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

local edits = {}
local next_warnings = {} -- what the next edit's answer notes
-- Toasts shown (the real tab/toast module, its `show` replaced)
local toasts = {}
require("./toast").show = function(t)
	table.insert(toasts, t)
end
local selected = state({})
-- p1: card (0,0 200x200) with btn (20,20 50x30) and label (100,120 60x20)
-- p2: other (0,0 200x200) with deep (20,20 50x30), right under p1's
local root1 = {
	id = "card",
	v = 1,
	nodes = {
		{ id = "card", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 } },
		{ id = "btn", t = "rect", p = "card", box = { x = 20, y = 20, w = 50, h = 30 } },
		{ id = "label", t = "rect", p = "card", box = { x = 100, y = 120, w = 60, h = 20 } },
	},
}
local root2 = {
	id = "other",
	v = 1,
	nodes = {
		{ id = "other", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 } },
		{ id = "deep", t = "rect", p = "other", box = { x = 20, y = 20, w = 50, h = 30 } },
	},
}
local root3 = { id = "side", v = 1, nodes = { { id = "side", t = "rect", box = { x = 300, y = 0, w = 100, h = 100 } } } }
-- lane 02's page filter: the current page's roots only
local roots = state({ root1, root3 })
roots.rev = 1
-- (the host's live maps for drags, as the Rust roots state has them)
local live = {}
function roots:set_live(ri, l)
	live[ri] = l or nil
end
function roots:live_at(ri)
	return live[ri] ~= nil
end
local function show(list)
	roots:set(list)
	roots.rev += 1
end
local page_of = { card = "p1", btn = "p1", label = "p1", side = "p1", other = "p2", deep = "p2" }
local page = state("p1")
local source = {
	roots = roots,
	selection = selected,
	dark = state(false),
	flashes = state({}),
	page = page,
	tree = state({
		{ id = "card", t = "frame" },
		{ id = "btn", p = "card", t = "rectangle" },
		{ id = "label", p = "card", t = "rectangle", hidden = true },
		{ id = "side", t = "rectangle", lock = true },
	}),
	page_source = {
		on_page = function(id)
			return page_of[id] == page:peek()
		end,
		page_of = function(id)
			return page_of[id]
		end,
		paged = function()
			return true
		end,
	},
	edit = function(ops, label, opts)
		table.insert(edits, { ops = ops, label = label })
		if opts and opts.done then
			local w = next_warnings
			next_warnings = {}
			opts.done(true, { version = #edits, ids = {}, warnings = w })
		end
	end,
	select = function(_ids) end,
	undo = function() end,
	redo = function() end,
	copy = function() end,
}

local api
local tool = state("move")
local Canvas = require("./canvas")
Canvas({ source = source, id = "t", tool = tool, expose = function(a)
	api = a
end })

local board
for _, p in overlays do
	if p.id == "design-canvas-t" then
		board = p
	end
end
assert(board, "canvas overlay not built")
assert(api, "canvas api not exposed")
api.view:set({ x = 0, y = 0, zoom = 1 })

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end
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
	-- (the host's platform modifier: Ctrl here)
	k.cmd = k.ctrl
	return k
end
local function sel_is(list)
	local s = table.clone(selected:peek())
	table.sort(s)
	local want = table.clone(list)
	table.sort(want)
	return table.concat(s, ",") == table.concat(want, ","), table.concat(s, ",")
end
local function drag(x0, y0, x1, y1, extra)
	board.on_press(at(x0, y0, extra))
	board.on_pointer_move(at((x0 + x1) / 2, (y0 + y1) / 2, extra))
	board.on_pointer_move(at(x1, y1, extra))
	board.on_release(at(x1, y1, extra))
end
local function last_op()
	local e = edits[#edits]
	return e and e.ops[1], e and e.label
end

-- Ctrl+drag over btn only: deep box picks the nested layer, never p2's "deep"
selected:set({})
drag(10, 10, 80, 60, { ctrl = true })
do
	local ok, got = sel_is({ "btn" })
	check(ok, "Ctrl+drag deep-selects the nested layer on this page, got " .. got)
end
-- Ctrl+drag around all of card: the container is picked itself
drag(-10, -10, 250, 250, { ctrl = true })
do
	local ok, got = sel_is({ "card" })
	check(ok, "Ctrl+drag around a whole container picks it, got " .. got)
end
-- Shift+Ctrl+drag toggles into the selection
selected:set({ "label" })
drag(10, 10, 80, 60, { ctrl = true, shift = true })
do
	local ok, got = sel_is({ "label", "btn" })
	check(ok, "Shift+Ctrl+drag adds, got " .. got)
end
-- Ctrl+click deep-selects the layer under the pointer
selected:set({})
board.on_press(at(30, 30, { ctrl = true }))
board.on_release(at(30, 30, { ctrl = true }))
do
	local ok, got = sel_is({ "btn" })
	check(ok, "Ctrl+click deep-selects, got " .. got)
end
check(#edits == 0, "selection gestures change no document")

-- Plain marquee from empty board: only this page's roots
selected:set({})
drag(-20, -20, 450, 250)
do
	local ok, got = sel_is({ "card", "side" })
	check(ok, "marquee picks this page's roots only, got " .. got)
end

-- Ctrl+A: siblings when they share a parent, else this page's roots
selected:set({ "btn" })
board.on_key(key("a", { ctrl = true, code = "KeyA" }))
do
	local ok, got = sel_is({ "btn", "label" })
	check(ok, "Ctrl+A selects the siblings, got " .. got)
end
selected:set({})
board.on_key(key("a", { ctrl = true, code = "KeyA" }))
do
	local ok, got = sel_is({ "card", "side" })
	check(ok, "Ctrl+A on nothing picks this page's roots, got " .. got)
end
-- A stale root list (both pages, page 2's drawn on top): still page 1 only
show({ root1, root2, root3 })
selected:set({})
drag(10, 10, 80, 60, { ctrl = true })
do
	local ok, got = sel_is({ "btn" })
	check(ok, "stale roots: Ctrl+drag never picks page 2's layer, got " .. got)
end
drag(-20, -20, 450, 250)
do
	local ok, got = sel_is({ "card", "side" })
	check(ok, "stale roots: marquee never picks page 2's root, got " .. got)
end
selected:set({})
board.on_key(key("a", { ctrl = true, code = "KeyA" }))
do
	local ok, got = sel_is({ "card", "side" })
	check(ok, "stale roots: Ctrl+A never picks page 2's root, got " .. got)
end
selected:set({})
board.on_press(at(30, 30, { ctrl = true }))
board.on_release(at(30, 30, { ctrl = true }))
check(not table.find(selected:peek(), "deep"), "stale roots: Ctrl+click never picks page 2's layer drawn on top")
-- a plain click hits through page 2's root drawn on top, to this page's
board.on_press(at(30, 31))
board.on_release(at(30, 31))
do
	local ok, got = sel_is({ "btn" })
	check(ok, "stale roots: a plain click picks this page's layer under page 2's, got " .. got)
end
-- Page 2, as lane 02 switches it: its roots, its picks
page:set("p2")
show({ root2 })
selected:set({})
board.on_key(key("a", { ctrl = true, code = "KeyA" }))
do
	local ok, got = sel_is({ "other" })
	check(ok, "page 2: Ctrl+A picks page 2's roots, got " .. got)
end
board.on_press(at(30, 30, { ctrl = true }))
board.on_release(at(30, 30, { ctrl = true }))
do
	local ok, got = sel_is({ "deep" })
	check(ok, "page 2: Ctrl+click deep-selects page 2's layer, got " .. got)
end
page:set("p1")
show({ root1, root3 })

-- Shift+Enter: the parents of every selected layer
selected:set({ "btn", "label" })
board.on_key(key("Enter", { shift = true }))
do
	local ok, got = sel_is({ "card" })
	check(ok, "Shift+Enter selects the parent, got " .. got)
end
-- Enter: the children
board.on_key(key("Enter"))
do
	local ok, got = sel_is({ "btn", "label" })
	check(ok, "Enter selects the children, got " .. got)
end

-- Arrange keys: one edit each
local n0 = #edits
selected:set({ "btn" })
board.on_key(key("]", { ctrl = true, code = "BracketRight" }))
do
	local op, label = last_op()
	check(#edits == n0 + 1 and op.op == "order" and op.to == "forward" and label == "Bring forward", "Ctrl+] brings forward")
end
board.on_key(key("[", { code = "BracketLeft" }))
do
	local op = last_op()
	check(op.op == "order" and op.to == "back", "[ sends to back")
end
board.on_key(key("g", { ctrl = true, code = "KeyG" }))
do
	local op, label = last_op()
	check(op.op == "wrap" and op.as == "group" and label == "Group", "Ctrl+G groups")
end
selected:set({ "card" })
board.on_key(key("Backspace", { ctrl = true }))
do
	local op = last_op()
	check(op.op == "ungroup" and op.ids[1] == "card", "Ctrl+Backspace ungroups, does not delete")
end
board.on_key(key("h", { shift = true, code = "KeyH" }))
do
	local op = last_op()
	check(op.op == "flip" and op.axis == "x", "Shift+H flips horizontally")
end
board.on_key(key("a", { alt = true, code = "KeyA" }))
do
	local op = last_op()
	check(op.op == "align", "Alt+A aligns")
end
board.on_key(key("r", { ctrl = true, shift = true, code = "KeyR" }))
do
	local op = last_op()
	check(op.op == "replace", "Ctrl+Shift+R pastes to replace")
end

-- Ctrl+Shift+H / L: show or hide, lock or unlock the selection (one edit)
selected:set({ "btn", "label" })
board.on_key(key("h", { ctrl = true, shift = true, code = "KeyH" }))
do
	local e = edits[#edits]
	check(e and e.label == "Show 2 layers" and #e.ops == 2 and e.ops[1].props.enabled == "__null", "Ctrl+Shift+H: one hidden, so both shown")
end
selected:set({ "btn" })
toasts = {}
next_warnings = { { message = "64 texts under 12 px: metric1Badge6 (10 px)" } }
board.on_key(key("l", { ctrl = true, shift = true, code = "KeyL" }))
do
	local e = edits[#edits]
	check(e and e.label == "Lock" and e.ops[1].id == "btn" and e.ops[1].props.locked == true, "Ctrl+Shift+L locks")
	check(#toasts == 0, "the document's own notes (small text) make no toast after Lock")
end
-- An op's own note shows under the action's label
do
	local Sc = require("./p05_scale")
	toasts = {}
	Sc.say_warnings({ warnings = { { message = "low contrast" }, { message = "Scaled the layers inside Instance “Card” as overrides" } } }, "Scale")
	check(#toasts == 1 and toasts[1].title == "Scale" and string.find(toasts[1].body, "^Scaled the layers") ~= nil, "Scale's own note shows, titled by the action")
end

-- Ctrl+V pastes onto the current page
selected:set({})
board.on_key(key("v", { ctrl = true, code = "KeyV" }))
do
	local op = last_op()
	check(op and op.op == "paste" and op.page == "p1", "Ctrl+V pastes onto the current page")
end

-- K: the Scale tool; a corner drag keeps the ratio and sends one scale edit
local Scale = require("./p05_scale")
selected:set({ "card" })
board.on_key(key("k", { code = "KeyK" }))
check(Scale.on(), "K turns the Scale tool on")
local before = #edits
Fake.last_set_key = nil
board.on_press(at(200, 200))
board.on_pointer_move(at(250, 230))
board.on_pointer_move(at(300, 260))
do
	-- the preview: the lifted layer drawn scaled about the fixed corner, no resized box
	local sk = Fake.last_set_key
	local live = sk and sk.v
	local m = live and live.maps and live.maps.card
	check(m ~= nil and math.abs(m.a - 1.5) < 1e-6 and math.abs(m.d - 1.5) < 1e-6, "Scale previews contents scaled by 1.5")
	check(m ~= nil and math.abs(m.e) < 1e-6 and math.abs(m.f) < 1e-6, "about the top left corner")
	check(live ~= nil and live.boxes == nil, "no resized box: the contents themselves scale")
end
board.on_release(at(300, 260))
do
	local op, label = last_op()
	check(#edits == before + 1, "one edit for a scale drag, got " .. (#edits - before))
	if op then
		check(op.op == "scale" and label == "Scale", "scale drag sends `scale`, got " .. tostring(op.op))
		check(op.ids and op.ids[1] == "card", "scale drag scales the selection")
		check(op.factor and math.abs(op.factor - 1.5) < 1e-6, "ratio kept, factor from the longer side: " .. tostring(op.factor))
		check(op.anchor and op.anchor[1] == 0 and op.anchor[2] == 0, "the opposite corner is the anchor")
		check(op.at and op.at[1] == 0 and op.at[2] == 0, "the fixed point on the board, as previewed")
	end
end
check(math.abs(Scale.factor({ "card" }) - 1.5) < 1e-6, "the factor so far is remembered")
board.on_key(key("Escape"))
check(not Scale.on(), "Esc leaves the Scale tool")
do
	local ok = sel_is({ "card" })
	check(ok, "Esc in Scale mode keeps the selection")
end
-- Out of Scale mode, the same drag is a plain resize (a Shift click on the
-- empty board first: the fake clock stands still, so a second press on the
-- same spot would count as a double click)
board.on_press(at(600, 600, { shift = true }))
board.on_release(at(600, 600, { shift = true }))
before = #edits
drag(200, 200, 300, 260)
do
	local op = last_op()
	check(#edits == before + 1 and op.op ~= "scale", "out of Scale mode a corner drag resizes")
end

-- With lane 04's canvas patch applied (its camera preferences reach the
-- Canvas): the scale factor comes from the size after object and pixel
-- snapping, and move and nudge still send plain moves with snapping on or
-- off. Without it these checks don't run, whatever tab/cam_prefs is there.
local has_prefs, Prefs = false, nil
if LANE04 then
	has_prefs, Prefs = pcall(require, "./cam_prefs")
	check(has_prefs and type(Prefs) == "table" and Prefs.set ~= nil, "lane 04 applied: its camera preferences load (" .. tostring(if has_prefs then "" else Prefs) .. ")")
else
	print("p05 canvas: lane 04's canvas patch not applied, its preferences not checked")
end
if LANE04 and has_prefs and type(Prefs) == "table" and Prefs.set then
	local function reset_press()
		board.on_press(at(600, 600, { shift = true }))
		board.on_release(at(600, 600, { shift = true }))
	end
	local function scale_drag(x, y)
		reset_press()
		selected:set({ "card" })
		if not Scale.on() then
			board.on_key(key("k", { code = "KeyK" }))
		end
		local n = #edits
		drag(200, 200, x, y)
		local op = last_op()
		board.on_key(key("Escape"))
		return if #edits == n + 1 and op and op.op == "scale" then op.factor else nil
	end
	-- side's left edge (x 300) is 3 points from the drop: object snapping
	Prefs.set("snap_objects", true)
	Prefs.set("snap_pixels", true)
	local f = scale_drag(297.4, 250)
	check(f ~= nil and math.abs(f - 1.5) < 1e-6, "snap on: the factor follows the snapped edge, got " .. tostring(f))
	Prefs.set("snap_objects", false)
	f = scale_drag(297.4, 250)
	check(f ~= nil and math.abs(f - 297 / 200) < 1e-6, "object snap off, pixel snap on: whole points, got " .. tostring(f))
	Prefs.set("snap_pixels", false)
	f = scale_drag(297.4, 250)
	check(f ~= nil and math.abs(f - 297.4 / 200) < 1e-6, "both snaps off: the exact drag, got " .. tostring(f))
	-- move and nudge are lane 04's; lane 05 leaves them as they were
	for _, snap in { true, false } do
		Prefs.set("snap_objects", snap)
		Prefs.set("snap_pixels", snap)
		reset_press()
		selected:set({ "label" })
		local n = #edits
		drag(120, 130, 137.3, 141.6)
		local op = last_op()
		check(#edits == n + 1 and op and op.op == "move" and op.id == "label", "snap " .. tostring(snap) .. ": a drag still moves")
		n = #edits
		board.on_key(key("ArrowRight", { shift = true }))
		tick()
		op = last_op()
		check(#edits == n + 1 and op and op.op == "move" and op.dx == 10 and op.dy == 0, "snap " .. tostring(snap) .. ": Shift+Arrow still nudges by the big step")
	end
	Prefs.reset()
	print("p05 canvas: lane 04 camera preferences checked")
end

print(string.format("p05 canvas: %d checks, %d failures", checks, failures))
if failures > 0 then
	error("p05 canvas harness failed")
end
