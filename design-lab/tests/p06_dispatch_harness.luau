--!nonstrict
-- Shared shortcut and context-menu dispatch, offline. p06_dispatch_test.py
-- puts this in tab/ of a copy where every module reads tests/pan_ui.luau's
-- fake `ui`, with the lanes it names applied (default 01,02,04,05,06).
--
-- The real, patched tab/shell.luau is mounted with a scripted source. A key
-- goes where the host sends it: to the focused element first, then up its
-- ancestors until one returns true (canvas focused: the canvas overlay, then
-- the editor overlay; a panel button: the editor overlay; a text field: the
-- field, with `editing` set for everyone else).
--
-- Checked:
--   lane 04  Ctrl+- / Ctrl+= / Ctrl+0 zoom one step from the canvas, from a
--            panel and from the numpad; never from a text field
--   lane 02  Ctrl+F opens Find, Ctrl+P the palette, by both routes, once
--   lane 06  Ctrl+\ hides the UI and shows it again (a toggle run twice would
--            undo itself), N picks the note tool, ? toggles the sheet once
--   lane 06  (017) focus inside the Learn sheet: the editor's keys (Delete,
--            Shift+Space, Ctrl+Enter, Ctrl+C/Z/G, ?) stay out of the design,
--            Tab moves on, Ctrl+P still opens the palette, the arrows on a
--            category pill move along the pills (the selection not nudged),
--            held Enter/Space press nothing, Escape goes back then closes;
--            from the canvas the editor works as before
--   lane 05  the baseline context menu rows on empty canvas and on a layer,
--            in order, with every extension row after them, each once
-- Reported (not failed): keys the canvas handler sees twice in one press
-- (the canvas overlay returns nothing, the editor hands the key to api.key).
local lanes, appkeys, browserkeys = ...
lanes = lanes or ""
local Fake = require("../pan_ui")
local state = Fake.state
local ui = Fake.ui

-- (the harness needs what `show` and `presence` wrap, which the fake drops)
ui.show = function(pred, child)
	return { kind = "show", pred = pred, child = child }
end
ui.presence = function(key, render, props)
	return { kind = "presence", key = key, render = render, props = props }
end
local timers = {}
ui.after = function(_ms, f)
	table.insert(timers, f)
end
local function tick(n)
	for _ = 1, n or 1 do
		local due = timers
		timers = {}
		for _, f in due do
			pcall(f)
		end
	end
end

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end

-- p1: card (0,0 200x200) holding btn; side (300,0 100x100)
local root1 = {
	id = "card",
	v = 1,
	nodes = {
		{ id = "card", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 } },
		{ id = "btn", t = "rect", p = "card", box = { x = 20, y = 20, w = 50, h = 30 } },
	},
}
local root3 = { id = "side", v = 1, nodes = { { id = "side", t = "rect", box = { x = 300, y = 0, w = 100, h = 100 } } } }
local roots = state({ root1, root3 })
roots.rev = 1
function roots:set_live(_ri, _l) end
function roots:live_at(_ri)
	return false
end
local edits = {}
local page = state("p1")
local source = {
	did = "d1",
	name = "Demo",
	roots = roots,
	selection = state({}),
	tree = state({
		{ id = "card", t = "frame", name = "Card", note = false },
		{ id = "btn", p = "card", t = "rectangle", name = "Button", note = false },
		{ id = "side", t = "rectangle", name = "Side", note = false },
	}),
	dark = state(true),
	flashes = state({}),
	page = page,
	page_source = {
		on_page = function(_id)
			return true
		end,
		page_of = function(_id)
			return "p1"
		end,
		paged = function()
			return false
		end,
	},
	edit = function(ops, label, opts)
		table.insert(edits, { ops = ops, label = label })
		if opts and opts.done then
			opts.done(true, { version = #edits, ids = {}, warnings = {} })
		end
	end,
	node = function(_id, done)
		done(nil)
	end,
	select = function(_ids) end,
	undo = function() end,
	redo = function() end,
	copy = function() end,
}

local Shell = require("./shell")
local api
local mounted = Shell.Shell({ source = source, id = "d1", dark = true, expose = function(a)
	api = a
end })

local canvas, editor
for _, o in Fake.overlays do
	if o.id == "design-canvas-d1" then
		canvas = o
	elseif o.id == "design-editor-d1" then
		editor = o
	end
end
check(canvas ~= nil and editor ~= nil, "the editor and canvas overlays are built")
check(api ~= nil and api.view ~= nil and api.key ~= nil, "the canvas api reaches the shell")
if not (canvas and editor and api) then
	print(`p06_dispatch_harness: {checks - failures}/{checks} checks, {failures} failed`)
	error("failures", 0)
end
api.view:set({ x = 0, y = 0, zoom = 1 })

-- (what a `show` around an element with this id says now)
local function find_shown(id)
	local seen = {}
	local hit = nil
	local function has(n)
		if type(n) ~= "table" or seen[n] then
			return false
		end
		seen[n] = true
		local p = n.props
		if type(p) == "table" and p.id == id then
			return true
		end
		if n.kind == "show" then
			return has(n.child)
		end
		if type(p) == "table" then
			for _, c in ipairs(p) do
				if has(c) then
					return true
				end
			end
		end
		return false
	end
	local function walk(n, depth)
		if hit ~= nil or type(n) ~= "table" or depth > 60 then
			return
		end
		if n.kind == "show" then
			seen = {}
			if has(n.child) then
				hit = n
				return
			end
			walk(n.child, depth + 1)
			return
		end
		local p = n.props
		if type(p) == "table" then
			for _, c in ipairs(p) do
				walk(c, depth + 1)
			end
		end
	end
	walk(mounted, 0)
	if not hit then
		return nil
	end
	local v = hit.pred
	if type(v) == "function" then
		v = v()
	end
	return v == true
end

-- the host's routing; `api.key` calls counted (the canvas handler run again
-- from the editor)
local canvas_again = 0
do
	local inner = api.key
	api.key = function(k)
		canvas_again += 1
		return inner(k)
	end
end
local function press(key, mods, focus)
	local k = { key = key, cmd = false, ctrl = false, shift = false, alt = false, editing = false }
	for m, v in mods or {} do
		k[m] = v
	end
	if k.ctrl then
		k.cmd = true
	end
	canvas_again = 0
	local by = nil
	if focus == "field" then
		k.editing = true
		if editor.on_key(k) then
			by = "editor"
		end
	elseif focus == "panel" then
		if editor.on_key(k) then
			by = "editor"
		end
	else
		if canvas.on_key(k) then
			by = "canvas"
		elseif editor.on_key(k) then
			by = "editor"
		end
	end
	tick(3)
	return by, canvas_again
end
local function zoom()
	return api.view:peek().zoom
end
local function reset_view()
	api.view:set({ x = 0, y = 0, zoom = 1 })
end

-- ── lane 04: zoom keys ──────────────────────────────────────────────────
reset_view()
local by, again = press("-", { ctrl = true })
local out1 = zoom()
check(by == "canvas" and again == 0, `Ctrl+- is the canvas's, once (by {tostring(by)}, again {again})`)
check(out1 < 1, `Ctrl+- zooms out (1 -> {out1})`)
reset_view()
by = press("-", { ctrl = true }, "panel")
check(by == "editor" and math.abs(zoom() - out1) < 1e-9, "Ctrl+- from a panel button: the same one step, through the editor")
reset_view()
press("-", { ctrl = true, code = "NumpadSubtract" })
check(math.abs(zoom() - out1) < 1e-9, "numpad Ctrl+- zooms out the same step")
reset_view()
by = press("-", { ctrl = true }, "field")
check(by == nil and zoom() == 1, "Ctrl+- while typing in a field: no zoom")
reset_view()
press("-", {})
check(zoom() == 1, "minus alone does not zoom (it stays a character and a field's)")
reset_view()
press("=", { ctrl = true })
local in1 = zoom()
check(in1 > 1, `Ctrl+= zooms in (1 -> {in1})`)
press("-", { ctrl = true })
check(math.abs(zoom() - 1) < 1e-6, `Ctrl+= then Ctrl+- comes back to 100% ({zoom()})`)
api.view:set({ x = 0, y = 0, zoom = 3 })
press("0", { ctrl = true })
check(math.abs(zoom() - 1) < 1e-9, "Ctrl+0 is 100%")

-- ── the host's order (zgx Ui::route and InputDispatcher::dispatch_impl) ──
-- 1. the menus' key bindings, bound at the window's root, resolve before
--    any node hears the key; an enabled menu action always prevents it
--    (zgx-desktop application.rs menu listener), whatever `run` returns
-- 2. the focused node, then its ancestors, until an on_key returns true
-- 3. only a key nothing took: find in page, then the window's zoom keys
--    (zgx zoom.rs after_dispatch, is_zoom_key: Ctrl with = + - _ or 0)
-- Linux and Windows. macOS offers keys to the native menu bar first, where
-- zgx adds Zoom In / Out / Actual Size (not modelled here).
local app = {}
for pair in string.gmatch(appkeys or "", "[^\t]+") do
	local c, id = string.match(pair, "^(%S+) (%S+)$")
	if c then
		app[c] = id
	end
end
local function combo_of(key, k)
	local parts = {}
	if k.cmd then
		table.insert(parts, "cmd")
	end
	if k.shift then
		table.insert(parts, "shift")
	end
	if k.alt then
		table.insert(parts, "alt")
	end
	table.insert(parts, string.lower(key))
	return table.concat(parts, "+")
end
local function is_zoom_key(key, k)
	return k.cmd and not k.alt and (key == "=" or key == "+" or key == "-" or key == "_" or (key == "0" and not k.shift))
end
local function host(key, mods, focus)
	local k = { cmd = false, shift = false, alt = false }
	for m, v in mods or {} do
		k[m] = v
	end
	if k.ctrl then
		k.cmd = true
	end
	local owner = app[combo_of(key, k)]
	if owner then
		return "app:" .. owner
	end
	local by = press(key, mods, focus)
	if by then
		return by
	end
	if is_zoom_key(key, k) then
		return "window zoom"
	end
	return "nobody"
end
check(app["cmd+d"] ~= nil and app["cmd+f"] ~= nil, "the app keymap was read (cmd+d, cmd+f bound)")
-- panel/browser.luau, loaded with the panel, binds cmd+= cmd+- cmd+0 too
-- (zoom_command: the page's zoom when it has the keyboard, else the
-- window's); modelled both absent (below) and loaded (after)
local browser = {}
for pair in string.gmatch(browserkeys or "", "[^\t]+") do
	local c, id = string.match(pair, "^(%S+) (%S+)$")
	if c then
		browser[c] = id
	end
end
check(browser["cmd+="] ~= nil and browser["cmd+-"] ~= nil and browser["cmd+0"] ~= nil, "panel/browser.luau's zoom bindings were read")
local order_rows = {}
for _, case in
	{
		{ "-", { ctrl = true }, nil },
		{ "=", { ctrl = true }, nil },
		{ "+", { ctrl = true, shift = true }, nil },
		{ "0", { ctrl = true }, nil },
		{ "-", { ctrl = true }, "panel" },
		{ "=", { ctrl = true }, "panel" },
		{ "0", { ctrl = true }, "panel" },
	}
do
	reset_view()
	if case[1] == "0" then
		api.view:set({ x = 0, y = 0, zoom = 2 })
	end
	local who = host(case[1], case[2], case[3])
	local z = zoom()
	local where = case[3] or "canvas"
	check(who ~= "window zoom" and who ~= "nobody" and string.sub(who, 1, 4) ~= "app:" and z ~= (if case[1] == "0" then 2 else 1),
		`browser module absent, Ctrl+{case[1]} from the {where}: the editor zooms the canvas and takes the key, so the window doesn't zoom too ({who}, zoom {z})`)
end
-- the browser module loaded (the panel requires it as it loads): its zoom
-- bindings resolve before any node, so the canvas never hears them
for c, id in browser do
	app[c] = id
end
for _, case in { { "=", { ctrl = true } }, { "-", { ctrl = true } }, { "0", { ctrl = true } } } do
	reset_view()
	local who = host(case[1], case[2], nil)
	table.insert(order_rows, `  Ctrl+{case[1]} on the canvas, browser module loaded: {who} (canvas zoom {zoom()})`)
	check(string.sub(who, 1, 10) == "app:panel." and zoom() == 1,
		`with panel/browser.luau loaded, Ctrl+{case[1]} is the app's before the canvas (host gap, reported: {who})`)
end
for c in browser do
	app[c] = nil
end
for _, case in
	{
		{ "-", { ctrl = true }, "field", "Ctrl+- in a text field" },
		{ "_", { ctrl = true, shift = true }, nil, "Ctrl+Shift+- (_) on the canvas" },
		{ "d", { ctrl = true }, nil, "Ctrl+D on the canvas" },
		{ "f", { ctrl = true }, nil, "Ctrl+F on the canvas" },
		{ "r", { ctrl = true, shift = true }, nil, "Ctrl+Shift+R on the canvas" },
	}
do
	reset_view()
	table.insert(order_rows, `  {case[4]}: {host(case[1], case[2], case[3])}`)
end
reset_view()

-- ── lane 02's Ctrl+F and the palette ────────────────────────────────────
check(find_shown("layers-find") == false, "Find starts closed")
by, again = press("f", { ctrl = true })
check(find_shown("layers-find") == true, `Ctrl+F from the canvas opens Find (by {tostring(by)})`)
check(by ~= nil and again == 0, "Ctrl+F handled once")
local find_island = nil
do
	-- (closing it the way its Escape does: the state behind the show)
	local function close_find()
		-- the editor's Escape doesn't close Find; its input does. Reopen test
		-- from a fresh state by toggling through the palette's state instead.
	end
	find_island = close_find
end
check(find_shown("command-palette") == false, "the palette starts closed")
by = press("p", { ctrl = true })
check(find_shown("command-palette") == true and by ~= nil, `Ctrl+P from the canvas opens the palette (by {tostring(by)})`)
by = press("f", { ctrl = true }, "field")
check(by == nil, "Ctrl+F while typing in a field stays the field's")

-- ── lane 06: Hide UI toggles once, N, ? ──────────────────────────────────
local function title_shown()
	return find_shown("titlebar")
end
check(title_shown() == true, "the title shows")
by, again = press("\\", { ctrl = true })
check(title_shown() == false, `Ctrl+\\ hides the UI (by {tostring(by)}, canvas again {again})`)
by = press("\\", { ctrl = true }, "panel")
check(title_shown() == true, "Ctrl+\\ again from a panel shows it")
by, again = press("n", {})
check(api.tool:peek() == "note", `N picks the sticky note tool (by {tostring(by)}, canvas again {again})`)
local sheet0 = find_shown("shortcuts-sheet")
by = press("?", { shift = true })
check(sheet0 == false and find_shown("shortcuts-sheet") == true, `? opens the shortcuts sheet once (by {tostring(by)})`)
press("?", { shift = true })
check(find_shown("shortcuts-sheet") == false, "? again closes it")

-- Escape with the UI hidden (lane 05's report): it shows the UI again once
-- nothing is selected, from the canvas or a panel, handled once; whatever
-- Escape did before (a tool, a selection, Play) still comes first
if string.find(lanes, "06", 1, true) then
	api.tool:set("move")
	api.select({})
	tick(3)
	by, again = press("Escape", {})
	check(title_shown() == true, `Escape with the UI showing doesn't hide it (by {tostring(by)})`)
	press("\\", { ctrl = true })
	check(title_shown() == false, "hidden again for the Escape checks")
	by, again = press("Escape", {})
	check(title_shown() == true and by == "editor" and again == 0,
		`Escape on the canvas, nothing selected: the UI shows, once (by {tostring(by)}, canvas again {again})`)
	press("\\", { ctrl = true })
	by, again = press("Escape", {}, "panel")
	check(title_shown() == true and by == "editor" and again == 0,
		`Escape from a panel, nothing selected: the UI shows, once (by {tostring(by)}, canvas again {again})`)
	press("\\", { ctrl = true })
	by = press("Escape", {}, "field")
	check(title_shown() == false and by == nil, "Escape while typing in a field stays the field's")
	api.select({ "side" })
	tick(3)
	by = press("Escape", {})
	check(title_shown() == false and by == "canvas", `with a layer selected, Escape clears it first and the UI stays hidden (by {tostring(by)})`)
	by = press("Escape", {})
	check(title_shown() == true, "a second Escape then shows the UI")
	press("\\", { ctrl = true })
	api.tool:set("rectangle")
	by = press("Escape", {})
	check(title_shown() == false and api.tool:peek() == "move", "with a tool picked, Escape puts the tool back first")
	local was_playing = api.p06_playing
	api.p06_playing = function()
		return true
	end
	by = press("Escape", {}, "panel")
	check(title_shown() == false, "while Play is on the editor leaves Escape to Play's")
	api.p06_playing = was_playing
	press("Escape", {})
	check(title_shown() == true, "and back from Play, Escape shows the UI")
end

-- ── lane 06: Return in the palette runs the highlighted row once, and the
-- keys go back to the canvas ──────────────────────────────────────────────
local function find_node(id)
	local seen = {}
	local hit = nil
	local function walk(n, depth)
		if hit or type(n) ~= "table" or seen[n] or depth > 80 then
			return
		end
		seen[n] = true
		local p = n.props
		if type(p) == "table" and p.id == id then
			hit = n
			return
		end
		if n.kind == "show" then
			walk(n.child, depth + 1)
		end
		if type(p) == "table" then
			for _, c in ipairs(p) do
				walk(c, depth + 1)
			end
		end
	end
	walk(mounted, 0)
	return hit
end
local focused = 0
do
	local inner = api.focus
	api.focus = function(...)
		focused += 1
		if inner then
			return inner(...)
		end
	end
end
if string.find(lanes, "06", 1, true) then
	press("p", { ctrl = true })
	local search = find_node("palette-search")
	check(search ~= nil and search.props.on_key ~= nil, "the palette's search field")
	if search then
		check(title_shown() == true, "UI shown before the palette row")
		search.props.on_change("hide or show")
		focused = 0
		local took = search.props.on_key({ key = "Enter", cmd = false, shift = false, alt = false, ctrl = false, editing = true })
		tick(3)
		check(took == true, "Return is the palette's")
		check(title_shown() == false, "Return ran the highlighted Hide or show UI row exactly once (a second run would show it again)")
		check(find_shown("command-palette") == false, "the palette closed")
		check(focused >= 1, `the keys went back to the canvas (focus {focused})`)
		-- and from the pill (the UI hidden), the same way back
		local pill = find_node("show-ui")
		check(pill ~= nil, "the Show UI pill is there while hidden")
		if pill then
			focused = 0
			pill.props.on_click()
			tick(2)
			check(title_shown() == true and focused >= 1, "Show UI shows it and gives the canvas the keys")
		end
	end
end

-- ── lane 06 (017): keys with focus inside the Learn sheet ───────────────
-- Opened by its palette row (Help, Learn Design Lab). A key goes where the
-- host sends it: the app keymap first, then the sheet (focus is in it),
-- then the editor overlay that holds it. The same keys sent to the editor
-- overlay alone (no sheet on the way) are the red control: they are taken
-- there, so the sheet is what keeps them from the design.
local has_learn = false
pcall(function()
	has_learn = require("./p06_learn").sheet ~= nil
end)
if string.find(lanes, "06", 1, true) and has_learn then
	-- what is shown now, presences built once per key as the host keeps them
	local function find_live(id)
		local hit = nil
		local function walk(nd, depth)
			if hit or type(nd) ~= "table" or depth > 160 then
				return
			end
			if nd.kind == "component" then
				if nd._node == nil then
					nd._node = nd.fn(nd.props)
				end
				return walk(nd._node, depth + 1)
			end
			if nd.kind == "presence" then
				local key = nd.key
				if type(key) == "function" then
					key = key()
				elseif type(key) == "table" and key.get then
					key = key:get()
				end
				if nd._at ~= key then
					nd._at = key
					nd._node = nd.render(key)
				end
				return walk(nd._node, depth + 1)
			elseif nd.kind == "show" then
				local v = nd.pred
				if type(v) == "function" then
					v = v()
				end
				if v then
					walk(nd.child, depth + 1)
				end
				return
			end
			local p = nd.props
			if nd.kind == nil and nd.id ~= nil then
				p = nd -- (an overlay's own props)
			end
			if type(p) == "table" then
				if p.id == id then
					hit = nd
					return
				end
				for _, c in ipairs(p) do
					walk(c, depth + 1)
				end
			end
		end
		walk(editor, 0)
		return hit
	end
	local copies, undos = 0, 0
	local copy0, undo0 = source.copy, source.undo
	source.copy = function(...)
		copies += 1
		return copy0(...)
	end
	source.undo = function(...)
		undos += 1
		return undo0(...)
	end
	press("Escape", {})
	press("p", { ctrl = true })
	local search = find_node("palette-search")
	if search then
		search.props.on_change("learn design")
		search.props.on_key({ key = "Enter", cmd = false, shift = false, alt = false, ctrl = false, editing = true })
		tick(3)
	end
	local sheet = find_live("learn-sheet")
	check(sheet ~= nil and type(sheet.props.on_key) == "function", "Help, Learn Design Lab opens this editor's Learn sheet")
	if sheet then
		check(find_live("learn-close") ~= nil, "its Close is inside the element that takes the keys")
		local function in_sheet(key, mods)
			local k = { key = key, cmd = false, ctrl = false, shift = false, alt = false, editing = false }
			for m, v in mods or {} do
				k[m] = v
			end
			if k.ctrl then
				k.cmd = true
			end
			local owner = app[combo_of(key, k)]
			if owner then
				return "app:" .. owner
			end
			local by = "nobody"
			local sh = find_live("learn-sheet")
			if not sh then
				return "no sheet"
			end
			if sh.props.on_key(k) then
				by = "sheet"
			elseif editor.on_key(k) then
				by = "editor"
			end
			tick(3)
			return by
		end
		source.selection:set({ "card" })
		local e0, c0, u0 = #edits, copies, undos
		for _, case in {
			{ "Delete", {} }, { "Backspace", {} }, { "v", {} }, { "?", {} }, { " ", { shift = true } },
			{ "Enter", { ctrl = true } }, { "c", { ctrl = true } }, { "z", { ctrl = true } }, { "g", { ctrl = true } },
			{ "]", { ctrl = true } }, { "a", { ctrl = true } }, { "ArrowLeft", {} }, { "Enter", {} }, { " ", {} },
		} do
			local by = in_sheet(case[1], case[2])
			check(by == "sheet" or string.sub(by, 1, 4) == "app:", `focus in Learn: {case[1]} {next(case[2]) or ""} stays out of the editor ({by})`)
		end
		check(#edits == e0 and copies == c0 and undos == u0, `no edit, copy or undo of the design from inside Learn (edits {#edits - e0}, copies {copies - c0}, undos {undos - u0})`)
		check(source.selection:peek()[1] == "card", "the design's selection is untouched")
		check(in_sheet("Tab", {}) == "nobody" and in_sheet("Tab", { shift = true }) == "nobody", "Tab and Shift+Tab go on (the host moves focus)")
		check(find_live("learn-sheet") ~= nil, "still open")
		-- red control: without the sheet on the way, the editor takes them
		local took = 0
		for _, case in { { " ", { shift = true } }, { "Enter", { cmd = true, ctrl = true } }, { "Delete", {} } } do
			local k = { key = case[1], cmd = false, ctrl = false, shift = false, alt = false, editing = false }
			for m, v in case[2] do
				k[m] = v
			end
			if editor.on_key(k) then
				took += 1
			end
			tick(3)
		end
		check(took == 3, `red control: the editor alone takes Shift+Space, Ctrl+Enter and Delete ({took} of 3)`)
		-- (undo what the red control did: Preview and Play off again)
		for _, case in { { " ", { shift = true } }, { "Enter", { cmd = true, ctrl = true } } } do
			local k = { key = case[1], cmd = false, ctrl = false, shift = false, alt = false, editing = false }
			for m, v in case[2] do
				k[m] = v
			end
			editor.on_key(k)
			tick(3)
		end
		local s2 = find_live("learn-sheet")
		if not s2 then
			press("p", { ctrl = true })
			local sr = find_node("palette-search")
			if sr then
				sr.props.on_change("learn design")
				sr.props.on_key({ key = "Enter", cmd = false, shift = false, alt = false, ctrl = false, editing = true })
				tick(3)
			end
		end
		check(find_live("learn-sheet") ~= nil, "the sheet is open for the rest")
		-- the editor's palette and Find still answer from inside
		check(in_sheet("p", { ctrl = true }) == "editor" and find_shown("command-palette") == true, "Ctrl+P from inside Learn: the editor's palette")
		local ps = find_node("palette-search")
		if ps then -- (the palette's own Escape closes it)
			ps.props.on_key({ key = "Escape", cmd = false, shift = false, alt = false, ctrl = false, editing = true })
			tick(3)
		end
		check(find_shown("command-palette") == false and find_live("learn-sheet") ~= nil, "the palette closed, Learn still open")
		-- a category pill focused: the arrows move along the pills in the
		-- sheet; none reaches the editor (its selection is not nudged)
		local pill = find_live("learn-cat-all")
		check(pill ~= nil and pill.props.role == "tab", "the category pills are the sheet's own tabs")
		if pill then
			pill.props.on_focus()
			source.selection:set({ "card" })
			local e1 = #edits
			local function chosen(v)
				local nd = find_live("learn-cat-" .. v)
				return nd ~= nil and nd.props.selected() == true
			end
			check(in_sheet("ArrowRight", {}) == "sheet" and chosen("start"), "on a pill: Right, the next category, in the sheet")
			check(in_sheet("End", {}) == "sheet" and chosen("systems") and in_sheet("ArrowLeft", {}) == "sheet" and chosen("basics"), "End and Left move along them too")
			check(in_sheet("Home", {}) == "sheet" and chosen("all"), "Home: the first")
			check(in_sheet("Enter", { ["repeat"] = true }) == "sheet" and in_sheet(" ", {}) == "sheet" and chosen("all"), "Enter and Space on a pill stay in the sheet")
			check(#edits == e1 and source.selection:peek()[1] == "card", `no arrow reached the editor: nothing nudged (edits {#edits - e1})`)
			local nd = find_live("learn-cat-all")
			if nd then
				nd.props.on_blur()
			end
			-- red control: the same Right given to the editor nudges the selection
			local k = { key = "ArrowRight", cmd = false, ctrl = false, shift = false, alt = false, editing = false }
			local took = editor.on_key(k)
			tick(3)
			check(took == true, "red control: the editor alone takes Right with a selection")
			editor.on_key({ key = "ArrowLeft", cmd = false, ctrl = false, shift = false, alt = false, editing = false })
			tick(3)
		end
		-- Escape: a lesson goes back to the list, then the sheet closes and the canvas has the keys
		local row = find_live("learn-lesson-first-design")
		check(row ~= nil, "the first lesson's row")
		if row then
			row.props.on_click()
			tick(2)
			check(find_live("learn-lesson") ~= nil, "a lesson opens in the sheet")
			check(in_sheet("f", {}) == "sheet" and api.tool:peek() ~= "frame", "F adds a frame to the sample, not the editor's frame tool")
			local back = find_live("learn-back")
			if back then -- (a held Enter: its repeats press nothing, Back included)
				back.props.on_focus()
				local e2 = #edits
				check(in_sheet("Enter", { ["repeat"] = true }) == "sheet" and in_sheet(" ", { ["repeat"] = true }) == "sheet"
					and find_live("learn-lesson") ~= nil and #edits == e2, "a held Enter or Space: Back is not pressed, nothing reaches the editor")
				back.props.on_blur()
			end
			focused = 0
			check(in_sheet("Escape", {}) == "sheet" and find_live("learn-list") ~= nil and find_live("learn-sheet") ~= nil, "Escape: back to the lessons")
			check(in_sheet("Escape", {}) == "sheet" and find_live("learn-sheet") == nil and focused >= 1, "Escape again: closed, keys back to the canvas")
		end
		-- focus outside the sheet: the canvas works as before; Escape closes the sheet first
		press("p", { ctrl = true })
		local sr = find_node("palette-search")
		if sr then
			sr.props.on_change("learn design")
			sr.props.on_key({ key = "Enter", cmd = false, shift = false, alt = false, ctrl = false, editing = true })
			tick(3)
		end
		check(find_live("learn-sheet") ~= nil, "opened again")
		api.tool:set("move")
		press("n", {})
		check(api.tool:peek() == "note", "canvas focused, sheet open: N still picks the note tool")
		api.tool:set("move")
		source.selection:set({ "card" })
		press("Escape", {})
		check(find_live("learn-sheet") ~= nil and #(source.selection:peek() or {}) == 0, "canvas focused: Escape clears the selection there, as before")
		focused = 0
		local esc_by = press("Escape", {})
		check(find_live("learn-sheet") == nil, `nothing selected: the next Escape closes Learn (taken by {esc_by}, selection {#(source.selection:peek() or {})}, tool {tostring(api.tool:peek())})`)
		press("Escape", {}, "panel")
		check(find_live("learn-sheet") == nil, "(closed stays closed)")
	end
	source.copy, source.undo = copy0, undo0
end

-- ── keys the canvas handler sees twice in one press ─────────────────────
local twice = {}
local KEYS = { "a", "b", "c", "e", "g", "h", "i", "j", "k", "l", "m", "o", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "1", "2", "3", "[", "]", ",", ".", "/", ";", "'" }
for _, key in KEYS do
	api.tool:set("move")
	source.selection:set({})
	local _, n2 = press(key, {})
	if n2 > 0 then
		table.insert(twice, key)
	end
	-- (let go of held tools: Z and space)
	pcall(canvas.on_key_up or function() end, { key = key })
	tick(2)
end
print("canvas handler run twice in one press (canvas returned nothing, editor passed it on): " .. (if #twice > 0 then table.concat(twice, " ") else "none"))

-- ── lane 05: the baseline context menus ─────────────────────────────────
local function labels(items)
	local out = {}
	for _, it in items or {} do
		if type(it) == "table" then
			if it.kind == "menu_item" and type(it.props) == "table" then
				table.insert(out, it.props.label)
			elseif it.kind == "div" and type(it.props) == "table" and it.props.h == 1 then
				table.insert(out, "|")
			elseif it.kind == "submenu" then
				table.insert(out, "submenu:" .. tostring(it.props and it.props.label))
			end
		end
	end
	return out
end
local function index_of(list, label, from)
	for i = from or 1, #list do
		if list[i] == label then
			return i
		end
	end
	return nil
end
local function count(list, label)
	local c = 0
	for _, l in list do
		if l == label then
			c += 1
		end
	end
	return c
end
local function in_order(list, want)
	local at = 0
	for _, w in want do
		local i = index_of(list, w, at + 1)
		if not i then
			return false, w
		end
		at = i
	end
	return true, nil
end
reset_view()
check(type(canvas.context_menu) == "function", "the canvas has a context menu")
source.selection:set({})
local empty = labels(canvas.context_menu({ local_x = 900, local_y = 700, x = 900, y = 700 }))
print("empty canvas menu: " .. table.concat(empty, ", "))
local ok, missing = in_order(empty, { "Paste here", "|", "Zoom to fit" })
check(ok, `empty canvas: baseline rows first ({tostring(missing)} missing)`)
for _, l in empty do
	if l ~= "|" then
		check(count(empty, l) == 1, `empty canvas: "{l}" once`)
	end
end
check(source.selection:peek()[1] == nil, "right-click on empty canvas selects nothing")
if string.find(lanes, "06", 1, true) then
	local a, b = index_of(empty, "Add sticky note"), index_of(empty, "Zoom to fit")
	check(a ~= nil and b ~= nil and a > b, "lane 06's rows come after the baseline's")
end

-- on a layer: what's under the pointer is selected first, then its menu
local on_layer = labels(canvas.context_menu({ local_x = 330, local_y = 30, x = 330, y = 30 }))
print("layer menu: " .. table.concat(on_layer, ", "))
check(source.selection:peek()[1] == "side", `right-click on a layer selects it ({tostring(source.selection:peek()[1])})`)
ok, missing = in_order(on_layer, { "Copy", "Paste here", "Paste to replace", "|", "Bring to front", "Send to back", "|", "Group selection", "Frame selection", "Add flex layout", "|", "Create component", "|", "Flip horizontal", "Flip vertical", "|", "Delete" })
check(ok, `layer: the baseline rows in order ({tostring(missing)} missing)`)
for _, l in on_layer do
	if l ~= "|" then
		check(count(on_layer, l) == 1, `layer: "{l}" once`)
	end
end
local del = index_of(on_layer, "Delete")
if string.find(lanes, "06", 1, true) then
	local e = index_of(on_layer, "Eyedropper")
	check(e ~= nil and del ~= nil and e > del, "lane 06's Eyedropper after the baseline's Delete")
	check(index_of(on_layer, "Draft message from note") == nil, "no note row for a rectangle")
end
-- a baseline row still works from the menu: Delete sends one edit
local items = canvas.context_menu({ local_x = 330, local_y = 30, x = 330, y = 30 })
local before = #edits
for _, it in items do
	if type(it) == "table" and it.kind == "menu_item" and it.props.label == "Delete" then
		it.props.on_click()
	end
end
check(#edits == before + 1, "the menu's Delete sends one edit")

-- Ctrl+D: the editor's own handler duplicates the selection, but on the
-- real app the menu keymap gives the key to shell.dictate first
canvas.context_menu({ local_x = 330, local_y = 30, x = 330, y = 30 })
api.view:set({ x = 0, y = 0, zoom = 1 })
do
	before = #edits
	local direct = press("d", { ctrl = true })
	local direct_edits = #edits - before
	before = #edits
	local via_host = host("d", { ctrl = true })
	table.insert(order_rows, `  Ctrl+D with a layer selected: editor alone {tostring(direct)} ({direct_edits} edit), real order {via_host} ({#edits - before} edit)`)
	check(direct ~= nil and direct_edits == 1, "Ctrl+D alone in the editor duplicates the selected layer once")
	check(via_host == "app:shell.dictate" and #edits == before, "Ctrl+D reaches the app's dictation before the editor (host gap, reported)")
end
print("who takes each key in the host's order (Linux/Windows):")
print(table.concat(order_rows, "\n"))

print(`p06_dispatch_harness: {checks - failures}/{checks} checks, {failures} failed (lanes {lanes})`)
if failures > 0 then
	error("failures", 0)
end
