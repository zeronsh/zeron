--!nonstrict
-- The real tab/canvas.luau under a fake `ui`: the middle button held and
-- dragged pans the board whatever the tool, over a layer or not, and changes
-- no selection, tool or document. Release, a cancel, Escape, blur and a
-- middle aux click each end the pan. Space panning still works.
-- pan_test.py copies this next to a patched canvas.luau, pan_ui.luau to
-- the plugin root, and runs
--   luau tab/pan_harness.luau -a aux|half|none
-- aux: the host has on_aux_press and on_aux_release (the Rust change);
-- half: only on_aux_press; none: neither (ZGX 72036e0, as pinned).

local MODE = ... or "aux"

local Fake = require("../pan_ui")
Fake.mode = MODE
local state = Fake.state
local overlays = Fake.overlays

local edits = {}
local selected = state({ "a" })
local root = { nodes = { { id = "a", box = { x = 0, y = 0, w = 400, h = 300 } } } }
local roots = state({ root })
roots.rev = 1
local source = {
	roots = roots,
	selection = selected,
	dark = state(false),
	flashes = state({}),
	edit = function(...)
		table.insert(edits, { ... })
	end,
	select = function(_ids) end,
	undo = function()
		table.insert(edits, "undo")
	end,
	redo = function()
		table.insert(edits, "redo")
	end,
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

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end

local function at(x, y, extra)
	local e = { x = x, y = y, local_x = x, local_y = y, shift = false, ctrl = false, alt = false, meta = false, cmd = false, clicks = 1 }
	for k, v in extra or {} do
		e[k] = v
	end
	return e
end
local function key(name)
	return { key = name, shift = false, ctrl = false, alt = false, meta = false, cmd = false, repeat_ = false, editing = false }
end
local function view()
	local v = api.view:peek()
	return v.x, v.y
end
local function same_sel()
	local s = selected:peek()
	return #s == 1 and s[1] == "a"
end

api.view:set({ x = 0, y = 0, zoom = 1 })

if MODE ~= "aux" then
	-- No host support: the canvas builds, takes no aux props, and a middle
	-- click still stops at the board without touching anything.
	check(board.on_aux_press == nil and board.on_aux_release == nil, MODE .. ": no aux props without host support")
	check(type(board.on_aux_click) == "function", MODE .. ": on_aux_click kept")
	board.on_aux_click(at(50, 50, { button = "middle" }))
	board.on_pointer_move(at(90, 90))
	local x, y = view()
	check(x == 0 and y == 0, MODE .. ": nothing pans")
	check(same_sel() and #edits == 0, MODE .. ": nothing changes")
	print(string.format("%s: %d checks, %d failures", MODE, checks, failures))
	if failures > 0 then
		error("pan harness failed")
	end
	return
end

local press, release = board.on_aux_press, board.on_aux_release
check(type(press) == "function" and type(release) == "function", "aux props passed to the host")

local function pan_with(t)
	tool:set(t)
	api.view:set({ x = 0, y = 0, zoom = 1 })
	-- (over the layer "a", which is selected)
	press(at(100, 100, { button = "middle" }))
	check(api.cursor:peek() == "grabbing", t .. ": grabbing while held")
	board.on_pointer_move(at(130, 150))
	board.on_pointer_move(at(140, 145))
	local x, y = view()
	check(x == 40 and y == 45, t .. ": board follows the pointer, got " .. x .. "," .. y)
	-- a primary press while the middle button is held does nothing
	board.on_press(at(140, 145))
	board.on_release(at(140, 145))
	release(at(140, 145, { button = "middle" }))
	board.on_pointer_move(at(200, 200))
	x, y = view()
	check(x == 40 and y == 45, t .. ": release ends the pan")
	check(tool:peek() == t, t .. ": tool kept")
	check(same_sel(), t .. ": selection kept")
	check(#edits == 0, t .. ": no document edit")
end
for _, t in { "move", "hand", "frame", "rectangle", "ellipse", "line", "text", "pen" } do
	pan_with(t)
end
tool:set("move")

-- Zoomed: the board moves by screen points.
api.view:set({ x = 0, y = 0, zoom = 3 })
press(at(10, 10, { button = "middle" }))
board.on_pointer_move(at(20, 30))
release(at(20, 30, { button = "middle" }))
do
	local x, y = view()
	check(x == 10 and y == 20 and api.view:peek().zoom == 3, "zoomed pan in screen points, zoom kept")
end
api.view:set({ x = 0, y = 0, zoom = 1 })

-- Another extra button's release leaves the middle pan going.
press(at(0, 0, { button = "middle" }))
release(at(0, 0, { button = 4 }))
board.on_pointer_move(at(5, 5))
do
	local x, y = view()
	check(x == 5 and y == 5, "Back button release keeps the middle pan")
end
-- A host cancel (no button) ends it.
release({ cancel = true })
board.on_pointer_move(at(50, 50))
do
	local x, y = view()
	check(x == 5 and y == 5, "cancel ends the pan")
	check(api.cursor:peek() == "default", "cancel resets the cursor")
end

-- Escape ends a pan, is consumed, and keeps the selection.
api.view:set({ x = 0, y = 0, zoom = 1 })
press(at(0, 0, { button = "middle" }))
check(board.on_key(key("Escape")) == true, "Escape consumed during a pan")
board.on_pointer_move(at(30, 30))
do
	local x, y = view()
	check(x == 0 and y == 0, "Escape ends the pan")
end
check(same_sel(), "Escape during a pan keeps the selection")

-- Blur ends a pan.
press(at(0, 0, { button = "middle" }))
board.on_blur()
board.on_pointer_move(at(30, 30))
do
	local x, y = view()
	check(x == 0 and y == 0, "blur ends the pan")
end

-- A middle aux click (release on the board) ends a pan left behind.
press(at(0, 0, { button = "middle" }))
board.on_aux_click(at(0, 0, { button = "middle" }))
board.on_pointer_move(at(30, 30))
do
	local x, y = view()
	check(x == 0 and y == 0, "middle aux click ends the pan")
end

-- Space during a middle pan keeps "grabbing"; it ends on the release.
press(at(0, 0, { button = "middle" }))
board.on_key(key(" "))
check(api.cursor:peek() == "grabbing", "Space down during a pan keeps grabbing")
board.on_key_up(" ")
check(api.cursor:peek() == "grabbing", "Space up during a pan keeps grabbing")
release(at(0, 0, { button = "middle" }))
check(api.cursor:peek() == "default", "release resets the cursor")

-- Space panning, unchanged.
api.view:set({ x = 0, y = 0, zoom = 1 })
board.on_key(key(" "))
check(api.cursor:peek() == "grab", "Space shows grab")
board.on_press(at(100, 100))
board.on_pointer_move(at(120, 110))
board.on_pointer_move(at(130, 115))
board.on_release(at(130, 115))
board.on_key_up(" ")
do
	local x, y = view()
	check(x == 30 and y == 15, "Space drag pans, got " .. x .. "," .. y)
end
check(api.cursor:peek() == "default", "Space up resets the cursor")
check(same_sel() and #edits == 0, "Space pan changes nothing else")
-- A middle press while Space drags is left alone.
board.on_key(key(" "))
board.on_press(at(0, 0))
press(at(0, 0, { button = "middle" }))
board.on_pointer_move(at(10, 0))
board.on_release(at(10, 0))
release(at(10, 0, { button = "middle" }))
board.on_key_up(" ")
do
	local x, y = view()
	check(x == 40 and y == 15, "middle during a Space drag pans once, got " .. x .. "," .. y)
end

-- With no pan, Escape still clears the selection (the format's behaviour, unchanged).
board.on_key(key("Escape"))
check(#selected:peek() == 0, "Escape outside a pan still clears the selection")

print(string.format("aux: %d checks, %d failures", checks, failures))
if failures > 0 then
	error("pan harness failed")
end
