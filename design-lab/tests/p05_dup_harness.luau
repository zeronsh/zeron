--!nonstrict
-- Lane 05, rows 025 and 027: Duplicate and Shift on press, through the real
-- (patched) shell and Canvas callbacks under tests/pan_ui.luau's fake `ui`.
-- p05_selection_test.py puts this in tab/ of a private loader-built copy.
--
-- The source is a small document of its own: `edit` applies duplicate,
-- delete and move and answers with the ids it made (frozen), `undo` and
-- `redo` step whole edits. An answer comes at once, later (`flush()`), or
-- is refused. Running the cleanups the shell and Canvas registered closes
-- the tab.
--
-- 027 (the format's duplicateSelectedNodes and createDuplicates select the copies):
--   Ctrl+D, Alt-drag and the palette's Duplicate select the new top-level
--   copies only, by the ids the answer gives, for one, several and nested
--   layers; a Delete right after removes the copies, never the originals,
--   also while the answer is still on its way; one undo per edit; a refusal
--   changes nothing and gives the originals back; a late answer doesn't take
--   a newer selection, and none is applied after the tab closed; a plain
--   drag still moves; Ctrl+D with nothing selected does nothing.
--   The palette's Duplicate asks for the layers Ctrl+D asks for: one inside
--   another selected layer goes with it (parent and child in either order,
--   nested, an unrelated sibling).
--   An answer selects (refused: restores) only while its own empty
--   selection is the last write: not after a pick and a clear, nor once a
--   newer Duplicate (palette or Canvas, either order, A refused) took it,
--   nor for a second tab on the same Design; the selection reads as a fresh
--   table each time, as the runtime's keyed state does.
-- 025 (the file format defers Shift's toggle to a release without a drag): Shift
--   pressed on a selected layer keeps the selection, the drag moves it with
--   the axis locked from the press; a Shift-click without a drag still
--   takes the layer out; Shift after the press, Shift on an unselected
--   layer and box selections work as before.
local Fake = require("../pan_ui")
local state = Fake.state
local ui = Fake.ui

ui.show = function(pred, child)
	return { kind = "show", pred = pred, child = child }
end
ui.presence = function(key, render, props)
	return { kind = "presence", key = key, render = render, props = props }
end
ui.shared = function(_key, v)
	return state(v)
end
ui.invoke = function(_name, _args)
	return nil
end
-- (a clock a second apart per gesture: no two presses read as a double-click)
local clock_ms = 0
ui.now = function()
	return clock_ms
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
-- the cleanups mounted components registered: running them closes the tab
local cleanups = {}
ui.on_cleanup = function(f)
	if type(f) == "function" then
		table.insert(cleanups, f)
	end
end
do
	local base = ui.use_state
	ui.use_state = function(v)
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
	end
end

local function deep_copy(t)
	if type(t) ~= "table" then
		return t
	end
	local o = {}
	for k, v in t do
		o[k] = deep_copy(v)
	end
	return o
end
local function deep_freeze(t)
	if type(t) ~= "table" or table.isfrozen(t) then
		return t
	end
	for _, v in t do
		deep_freeze(v)
	end
	return table.freeze(t)
end

-- ── the document ────────────────────────────────────────────────────────
-- card (a frame at 0,0 with btn and inner, positions absolute), side
local function fresh(): { any }
	return {
		{ id = "card", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 }, kids = {
			{ id = "btn", t = "rect", box = { x = 20, y = 20, w = 50, h = 30 }, kids = {} },
			{ id = "inner", t = "rect", box = { x = 100, y = 120, w = 60, h = 20 }, kids = {} },
		} },
		{ id = "side", t = "rect", box = { x = 300, y = 0, w = 100, h = 100 }, kids = {} },
	}
end
local doc = fresh()
local undo_stack, redo_stack = {}, {}
local version, made_n = 1, 0
local roots = state({})
roots.rev = 1
function roots:set_live(_ri, _l) end
function roots:live_at(_ri)
	return false
end
local tree = state({})

local function find(id, list, parent)
	for i, n in list or doc do
		if n.id == id then
			return n, list or doc, i, parent
		end
		local f, l, k, p = find(id, n.kids, n)
		if f then
			return f, l, k, p
		end
	end
	return nil
end
local function shift_box(n, dx, dy)
	n.box.x += dx
	n.box.y += dy
	for _, c in n.kids do
		shift_box(c, dx, dy)
	end
end
local function publish()
	local entries, rows = {}, {}
	for _, r in doc do
		local nodes = {}
		local function walk(n, p)
			table.insert(nodes, { id = n.id, t = n.t, p = p, box = table.clone(n.box) })
			table.insert(rows, { id = n.id, p = p, t = if n.t == "frame" then "frame" else "rectangle", name = n.id, note = false })
			for _, c in n.kids do
				walk(c, n.id)
			end
		end
		walk(r, nil)
		table.insert(entries, { id = r.id, v = version, nodes = nodes })
	end
	roots:set(entries)
	roots.rev += 1
	tree:set(rows)
end
publish()

local function rename(n)
	made_n += 1
	n.id = `{n.id}_c{made_n}`
	for _, c in n.kids do
		rename(c)
	end
end
local function apply(ops): { string }
	local made = {}
	for _, op in ops do
		if op.op == "duplicate" then
			for _, id in op.ids do
				local n, list, i, parent = find(id)
				assert(n, "duplicate: no node " .. tostring(id))
				local c = deep_copy(n)
				rename(c)
				local dx, dy = op.dx or 0, op.dy or 0
				if parent == nil and op.dx == nil and op.dy == nil then
					dx = n.box.w + 40
				end
				shift_box(c, dx, dy)
				table.insert(list, i + 1, c)
				table.insert(made, c.id)
			end
		elseif op.op == "delete" then
			for _, id in op.ids do
				local n, list, i = find(id)
				if n then
					table.remove(list, i)
				end
			end
		elseif op.op == "move" then
			local n = find(op.id)
			if n then
				shift_box(n, op.dx or 0, op.dy or 0)
			end
		end
	end
	return made
end

-- ── the source ──────────────────────────────────────────────────────────
local edits, pending = {}, {}
local mode = "sync" -- sync | delay | refuse | delay_refuse
local selects_after_close = 0
local closed = false
-- The selection as the real runtime holds it: one keyed state per Design
-- (`design.<did>.selection`) that each tab's `ui.state` call gets its own
-- handle to, every read a fresh table (zgx-script value.rs `read`: a short
-- list is converted again at each `get`/`peek`), so neither the handle nor
-- the table read tells one write from another. Wrapped as service_source
-- wraps it where lane 05's `tracked` exists.
local SEL_KEY = "design.design-canvas-d1.selection"
local sel_store = table.freeze({})
local function sel_handle()
	local h = {}
	function h:get()
		return table.clone(sel_store)
	end
	function h:peek()
		return table.clone(sel_store)
	end
	function h:set(v)
		sel_store = deep_freeze(deep_copy(v))
	end
	return h
end
local Sel = require("./p05_select")
local function tracked(h)
	return if Sel.tracked then Sel.tracked(h, SEL_KEY) else h
end
local selection = tracked(sel_handle())
local function answer(ops, label, opts, refuse)
	if refuse then
		if opts and opts.done then
			opts.done(false, deep_freeze({ error = "refused" }))
		end
		return
	end
	table.insert(undo_stack, deep_copy(doc))
	redo_stack = {}
	local made = apply(ops)
	version += 1
	publish()
	if opts and opts.done then
		opts.done(true, deep_freeze({ version = version, ids = made }))
	end
end
local source = {
	name = "Dup",
	did = "design-canvas-d1", -- (lanes that key their state by design id)
	roots = roots,
	selection = selection,
	tree = tree,
	dark = state(true),
	flashes = state(table.freeze({})),
	page = state("p1"),
	edit = function(ops, label, opts)
		table.insert(edits, { ops = ops, label = label })
		if mode == "sync" then
			answer(ops, label, opts, false)
		elseif mode == "refuse" then
			answer(ops, label, opts, true)
		else
			local refuse = mode == "delay_refuse"
			table.insert(pending, function()
				answer(ops, label, opts, refuse)
			end)
		end
	end,
	node = function(_id, done)
		done(nil)
	end,
	select = function(ids)
		if closed then
			selects_after_close += 1
		end
		selection:set(ids)
	end,
	undo = function()
		local s = table.remove(undo_stack)
		if s then
			table.insert(redo_stack, deep_copy(doc))
			doc = s
			version += 1
			publish()
		end
	end,
	redo = function()
		local s = table.remove(redo_stack)
		if s then
			table.insert(undo_stack, deep_copy(doc))
			doc = s
			version += 1
			publish()
		end
	end,
	copy = function() end,
}
local function flush()
	local due = pending
	pending = {}
	for _, f in due do
		f()
	end
	tick(3)
end

-- each mounted shell's palette rows (the `actions` it hands tab/palette)
local function settle(order)
	local due = pending
	pending = {}
	for _, k in order do
		due[k]()
	end
	tick(3)
end

local palette_by, mounting = {}, 1
do
	local Palette = require("./palette")
	local make = Palette.Palette
	Palette.Palette = function(props)
		palette_by[mounting] = palette_by[mounting] or props.actions
		return make(props)
	end
end
local Shell = require("./shell")
local api
local mounted = Shell.Shell({ source = source, id = "d1", dark = true, expose = function(a)
	api = a
end })
local board, editor
for _, o in Fake.overlays do
	if o.id == "design-canvas-d1" then
		board = o
	elseif o.id == "design-editor-d1" then
		editor = o
	end
end
check(board ~= nil and editor ~= nil and api ~= nil, "the shell mounts its Canvas")
if not (board and editor and api) then
	print(`p05_dup_harness: {checks - failures}/{checks} checks, {failures} failed`)
	error("failures", 0)
end
api.view:set({ x = 0, y = 0, zoom = 1 })

-- the palette's own rows: the `actions` the shell hands tab/palette
local tab = 1
local function palette_rows()
	local actions = palette_by[tab]
	return if actions then actions() else {}
end
local function palette_run(label)
	for _, a in palette_rows() do
		if a.label == label then
			a.run()
			tick(3)
			return true
		end
	end
	return false
end

-- ── input ───────────────────────────────────────────────────────────────
local held = ui.modifiers
local function at(x, y, extra)
	local e = { x = x, y = y, local_x = x, local_y = y, shift = false, ctrl = false, alt = false, meta = false, cmd = false, clicks = 1, button = "left" }
	for k, v in extra or {} do
		e[k] = v
	end
	return e
end
local function hold(mods)
	held.shift:set(mods.shift == true)
	held.alt:set(mods.alt == true)
	held.control:set(mods.ctrl == true)
end
local function drag(x0, y0, x1, y1, press_mods, move_mods)
	clock_ms += 1000
	press_mods = press_mods or {}
	move_mods = move_mods or press_mods
	hold(press_mods)
	board.on_press(at(x0, y0, press_mods))
	hold(move_mods)
	board.on_pointer_move(at((x0 + x1) / 2, (y0 + y1) / 2, move_mods))
	board.on_pointer_move(at(x1, y1, move_mods))
	board.on_release(at(x1, y1, move_mods))
	hold({})
	tick(3)
end
local function click(x, y, mods)
	clock_ms += 1000
	mods = mods or {}
	hold(mods)
	board.on_press(at(x, y, mods))
	board.on_release(at(x, y, mods))
	hold({})
	tick(3)
end
local function press(name, mods)
	clock_ms += 1000
	local k = { key = name, shift = false, ctrl = false, alt = false, meta = false, cmd = false, editing = false }
	for m, v in mods or {} do
		k[m] = v
	end
	k.cmd = k.ctrl
	if not board.on_key(k) then
		editor.on_key(k)
	end
	tick(3)
end

local function sel(): { string }
	return selection:peek() or {}
end
local function sel_str(): string
	local s = table.clone(sel())
	table.sort(s)
	return table.concat(s, ",")
end
local function exists(id): boolean
	return find(id) ~= nil
end
local function ids_of_kind(prefix): { string }
	local out = {}
	local function walk(list)
		for _, n in list do
			if string.sub(n.id, 1, #prefix + 2) == prefix .. "_c" then
				table.insert(out, n.id)
			end
			walk(n.kids)
		end
	end
	walk(doc)
	return out
end
local function reset()
	mode = "sync"
	flush()
	doc = fresh()
	undo_stack, redo_stack = {}, {}
	version += 1
	publish()
	selection:set({})
	table.clear(edits)
	tick(3)
end
local function last_ops()
	local e = edits[#edits]
	return e and e.ops or {}, e and e.label
end

-- ── 027: Ctrl+D ─────────────────────────────────────────────────────────
reset()
source.select({ "side" })
press("d", { ctrl = true })
local copies = ids_of_kind("side")
check(#edits == 1 and last_ops()[1].op == "duplicate", "Ctrl+D sends one duplicate")
check(#copies == 1, `Ctrl+D made one copy ({#copies})`)
check(#copies == 1 and sel_str() == copies[1], `Ctrl+D selects the copy only (selected: {sel_str()})`)
press("Delete", {})
check(exists("side"), "Delete right after Ctrl+D leaves the original")
check(#copies == 1 and not exists(copies[1]), "... and removes the copy")
check(#edits == 2, `one edit each for Duplicate and Delete ({#edits})`)
source.undo()
check(#copies == 1 and exists(copies[1]) and exists("side"), "undo brings the copy back")
source.undo()
check(#ids_of_kind("side") == 0 and exists("side"), "a second undo removes the copy, the original stays")
source.redo()
check(#copies == 1 and exists(copies[1]), "redo makes the copy again")

-- several: both copies selected, neither original
reset()
source.select({ "card", "side" })
press("d", { ctrl = true })
local cc, sc = ids_of_kind("card"), ids_of_kind("side")
local want = {}
for _, id in cc do
	if find(id) and select(4, find(id)) == nil then
		table.insert(want, id)
	end
end
for _, id in sc do
	table.insert(want, id)
end
table.sort(want)
check(#edits == 1, "several layers: one duplicate edit")
check(sel_str() == table.concat(want, ","), `several: the two top-level copies selected ({sel_str()} vs {table.concat(want, ",")})`)
check(not table.find(sel(), "card") and not table.find(sel(), "side"), "several: no original stays selected")
press("Delete", {})
check(exists("card") and exists("side") and exists("btn"), "several: Delete after duplicate keeps every original")
source.undo()
source.undo()
check(#ids_of_kind("card") == 0 and #ids_of_kind("side") == 0, "several: two undos, no copies left")

-- nested: the copy of a layer inside a frame, beside it
reset()
source.select({ "btn" })
press("d", { ctrl = true })
local bc = ids_of_kind("btn")
check(#bc == 1 and sel_str() == bc[1], `nested: the inner copy selected ({sel_str()})`)
local _, _, _, parent = find(bc[1] or "")
check(parent ~= nil and parent.id == "card", "nested: the copy stays in its frame")
press("Delete", {})
check(exists("btn") and #ids_of_kind("btn") == 0, "nested: Delete removes the copy, not btn")

-- nothing selected: nothing happens
reset()
press("d", { ctrl = true })
check(#edits == 0, "Ctrl+D with nothing selected sends nothing")

-- ── 027: answers that come later ────────────────────────────────────────
reset()
source.select({ "side" })
mode = "delay"
press("d", { ctrl = true })
check(not table.find(sel(), "side"), `while the answer is on its way the original isn't selected ({sel_str()})`)
press("Delete", {})
check(#edits == 1, `a Delete while the answer is on its way sends nothing ({#edits} edits)`)
flush()
check(exists("side"), "delayed: the original is still there")
copies = ids_of_kind("side")
check(#copies == 1 and sel_str() == copies[1], `delayed: the copy is selected when the answer comes ({sel_str()})`)
mode = "sync"
press("Delete", {})
check(exists("side") and #ids_of_kind("side") == 0, "delayed: Delete afterwards removes the copy only")

-- a newer selection made meanwhile is kept
reset()
source.select({ "side" })
mode = "delay"
press("d", { ctrl = true })
click(150, 180) -- the card's empty part: the card
local picked = sel_str()
check(picked == "card", `a click while waiting selects the card ({picked})`)
flush()
check(sel_str() == picked, `the late answer doesn't take the newer selection ({sel_str()})`)

-- refused, at once or later: nothing changes, the originals come back
reset()
source.select({ "side" })
mode = "refuse"
local v0 = version
press("d", { ctrl = true })
check(version == v0 and #ids_of_kind("side") == 0, "refused: no copy, no new version")
check(sel_str() == "side", `refused: the original stays selected ({sel_str()})`)
check(#undo_stack == 0, "refused: nothing to undo")
reset()
source.select({ "side" })
mode = "delay_refuse"
press("d", { ctrl = true })
flush()
check(#ids_of_kind("side") == 0 and sel_str() == "side", `refused later: nothing made, the original selected again ({sel_str()})`)

-- ── 027: which Duplicate owns the selection ─────────────────────────────
-- An answer selects its copies (refused: restores the selection) only while
-- the empty selection it set is still the last write to the selection.
-- picked, then cleared, while waiting: the late answer leaves it empty
reset()
source.select({ "side" })
mode = "delay"
press("d", { ctrl = true })
click(150, 180) -- the card
click(600, 600) -- the empty board: nothing
check(sel_str() == "", `picked then cleared while waiting ({sel_str()})`)
flush()
check(sel_str() == "", `the late answer doesn't select after a pick and a clear ({sel_str()})`)
mode = "sync"
local n0 = #edits
press("Delete", {})
check(#edits == n0 and exists("side") and #ids_of_kind("side") == 1, "... and a Delete afterwards deletes nothing")
-- the same, refused: the original isn't selected again
reset()
source.select({ "side" })
mode = "delay_refuse"
press("d", { ctrl = true })
click(150, 180)
click(600, 600)
flush()
check(sel_str() == "", `a late refusal after a pick and a clear restores nothing ({sel_str()})`)

-- A (side) waiting; B (the card) picked and duplicated; answers in either order
local function ab(a_mode, b_mode, order, a_by_palette)
	reset()
	source.select({ "side" })
	mode = a_mode
	if a_by_palette then
		palette_run("Duplicate")
	else
		press("d", { ctrl = true })
	end
	click(150, 180)
	mode = b_mode
	press("d", { ctrl = true })
	local waiting = #pending
	settle(order)
	mode = "sync"
	return waiting
end
local function card_copy(): string
	local c = ids_of_kind("card")
	return if #c == 1 then c[1] else `({#c} card copies)`
end
for _, case in {
	{ "delay", "delay", { 1, 2 }, false, "A then B" },
	{ "delay", "delay", { 2, 1 }, false, "B then A" },
	{ "delay_refuse", "delay", { 1, 2 }, false, "A refused, then B" },
	{ "delay_refuse", "delay", { 2, 1 }, false, "B, then A refused" },
	{ "delay", "delay", { 1, 2 }, true, "A from the palette, then B" },
} do
	local what = case[5]
	local waiting = ab(case[1], case[2], case[3], case[4])
	local want = card_copy()
	check(waiting == 2, `{what}: two answers waiting ({waiting})`)
	check(sel_str() == want, `{what}: B's copy selected, nothing of A's ({sel_str()} vs {want})`)
	check(#ids_of_kind("side") == (if case[1] == "delay" then 1 else 0), `{what}: A's edit itself as answered`)
	press("Delete", {})
	check(exists("card") and exists("side") and exists("btn") and #ids_of_kind("card") == 0,
		`{what}: Delete afterwards removes B's copy, no original`)
end
-- B refused while A succeeded: B's own selection back, A's copy unselected
ab("delay", "delay_refuse", { 1, 2 }, false)
check(sel_str() == "card" and #ids_of_kind("side") == 1, `B refused after A: the card selected again ({sel_str()})`)

-- ── 027: Alt-drag ───────────────────────────────────────────────────────
reset()
source.select({ "side" })
drag(350, 50, 350 + 60, 50 + 20, { alt = true })
copies = ids_of_kind("side")
local ops = last_ops()
check(#edits == 1 and ops[1] and ops[1].op == "duplicate", `Alt-drag sends one duplicate ({ops[1] and ops[1].op})`)
check(#copies == 1, "Alt-drag made one copy")
local orig = find("side")
check(orig and orig.box.x == 300 and orig.box.y == 0, "Alt-drag leaves the original where it was")
local cp = copies[1] and find(copies[1])
check(cp and cp.box.x == 360 and cp.box.y == 20, `the copy lands where released ({cp and cp.box.x},{cp and cp.box.y})`)
check(#copies == 1 and sel_str() == copies[1], `Alt-drag selects the copy only ({sel_str()})`)
press("Delete", {})
check(exists("side") and #ids_of_kind("side") == 0, "Delete after Alt-drag removes the copy, not the original")
source.undo()
source.undo()
check(#ids_of_kind("side") == 0 and exists("side"), "two undos: back to the original alone")
-- delayed Alt-drag: Delete while waiting does nothing
reset()
source.select({ "side" })
mode = "delay"
drag(350, 50, 410, 70, { alt = true })
press("Delete", {})
check(#edits == 1, "Alt-drag answered later: a Delete meanwhile sends nothing")
flush()
copies = ids_of_kind("side")
check(exists("side") and #copies == 1 and sel_str() == copies[1], `Alt-drag answered later: the copy selected ({sel_str()})`)

-- the plain drag is unchanged: it moves, copies nothing, keeps the selection
reset()
source.select({ "side" })
drag(350, 50, 410, 70)
ops = last_ops()
check(#edits == 1 and ops[1] and ops[1].op == "move" and ops[1].dx == 60 and ops[1].dy == 20, "a plain drag moves")
check(#ids_of_kind("side") == 0 and sel_str() == "side", "a plain drag copies nothing and keeps the selection")

-- ── 027: the palette's Duplicate ────────────────────────────────────────
reset()
source.select({ "side" })
check(palette_run("Duplicate"), "the palette lists Duplicate")
copies = ids_of_kind("side")
check(#copies == 1 and sel_str() == copies[1], `the palette's Duplicate selects the copy ({sel_str()})`)
press("Delete", {})
check(exists("side") and #ids_of_kind("side") == 0, "Delete after the palette's Duplicate keeps the original")
reset()
source.select({ "side" })
mode = "delay"
palette_run("Duplicate")
press("Delete", {})
check(#edits == 1 and exists("side"), "palette, answered later: a Delete meanwhile sends nothing")
flush()

-- ── 027: the palette's Duplicate filters as Ctrl+D does ─────────────────
-- a layer inside another selected one is copied with it, not again
local function request(how, ids): string
	reset()
	source.select(ids)
	if how == "palette" then
		palette_run("Duplicate")
	else
		press("d", { ctrl = true })
	end
	local o = last_ops()
	return if #edits == 1 and o[1] and o[1].op == "duplicate" then table.concat(o[1].ids, ",") else `({#edits} edits)`
end
for _, case in {
	{ { "card", "btn" }, "card" },
	{ { "btn", "card" }, "card" },
	{ { "btn", "side" }, "btn,side" },
	{ { "card", "btn", "side" }, "card,side" },
	{ { "btn", "inner" }, "btn,inner" },
} do
	local name = table.concat(case[1], "+")
	local ctrl = request("ctrl", case[1])
	local got = request("palette", case[1])
	check(got == case[2], `palette Duplicate of {name} asks for {case[2]} ({got})`)
	check(got == ctrl, `... as Ctrl+D does ({ctrl})`)
	local want = {}
	for _, id in string.split(case[2], ",") do
		local c = ids_of_kind(id)
		table.insert(want, c[1] or "?")
	end
	table.sort(want)
	check(sel_str() == table.concat(want, ","), `... and selects the new top-level copies only ({sel_str()})`)
	check(#undo_stack == 1, `... one undo step ({#undo_stack})`)
	press("Delete", {})
	check(exists("card") and exists("btn") and exists("inner") and exists("side"), `... Delete afterwards keeps every original`)
	source.undo()
	source.undo()
	local left = #ids_of_kind("card") + #ids_of_kind("btn") + #ids_of_kind("inner") + #ids_of_kind("side")
	check(left == 0, `... two undos: no copies left ({left})`)
end

-- ── 025: Shift on press ─────────────────────────────────────────────────
reset()
source.select({ "side" })
drag(350, 50, 410, 60, { shift = true })
ops = last_ops()
check(sel_str() == "side", `Shift-press on the selected layer keeps it selected ({sel_str()})`)
check(#edits == 1 and ops[1] and ops[1].op == "move", `Shift-drag on the selected layer moves it ({ops[1] and ops[1].op or "nothing"})`)
check(ops[1] and ops[1].dx == 60 and ops[1].dy == 0, `... locked to the larger axis from the press ({ops[1] and ops[1].dx},{ops[1] and ops[1].dy})`)
-- several selected: the drag moves them all
reset()
source.select({ "side", "card" })
drag(350, 50, 350, 90, { shift = true })
local moved = {}
for _, op in last_ops() do
	if op.op == "move" then
		moved[op.id] = op
	end
end
check(moved.side and moved.card and moved.side.dx == 0 and moved.side.dy == 40, "Shift-drag with two selected moves both, axis locked")
check(sel_str() == "card,side", `... and keeps both selected ({sel_str()})`)
-- a nested selected layer: the Shift-drag moves it, not its frame
reset()
source.select({ "btn" })
drag(40, 30, 40, 80, { shift = true })
ops = last_ops()
check(sel_str() == "btn" and ops[1] and ops[1].op == "move" and ops[1].id == "btn" and ops[1].dx == 0 and ops[1].dy == 50,
	`Shift-drag on a selected nested layer moves it, axis locked ({sel_str()} {ops[1] and ops[1].id} {ops[1] and ops[1].dx},{ops[1] and ops[1].dy})`)
-- a Shift-click without a drag still takes the layer out, on release
reset()
source.select({ "side", "card" })
click(350, 50, { shift = true })
check(sel_str() == "card", `Shift-click on a selected layer takes it out ({sel_str()})`)
check(#edits == 0, "... and edits nothing")
-- Shift after the press: the axis lock as before
reset()
source.select({ "side" })
drag(350, 50, 410, 60, {}, { shift = true })
ops = last_ops()
check(ops[1] and ops[1].op == "move" and ops[1].dx == 60 and ops[1].dy == 0, "Shift pressed after the press locks the axis")
-- Shift on an unselected layer adds it
reset()
source.select({ "card" })
click(350, 50, { shift = true })
check(sel_str() == "card,side", `Shift-click on an unselected layer adds it ({sel_str()})`)
-- an ordinary click still selects one, a box from the empty board selects what it touches
reset()
source.select({ "card" })
click(350, 50)
check(sel_str() == "side", `a plain click selects the layer ({sel_str()})`)
reset()
drag(250, -20, 450, 150)
check(sel_str() == "side", `a box from the empty board selects what it touches ({sel_str()})`)
reset()
source.select({ "card" })
drag(250, -20, 450, 150, { shift = true })
check(sel_str() == "card,side", `a Shift box adds what it touches ({sel_str()})`)
reset()
drag(10, 10, 80, 60, { ctrl = true })
check(sel_str() == "btn", `Ctrl box still deep-selects ({sel_str()})`)

-- ── 027: two tabs on one Design ─────────────────────────────────────────
-- a second shell on the same source: its own handle on the same selection
local first_cleanups = #cleanups
local board1, editor1 = board, editor
local board2, editor2, api2
local source2 = table.clone(source)
source2.selection = tracked(sel_handle())
source2.select = function(ids)
	source2.selection:set(ids)
end
mounting = 2
Shell.Shell({ source = source2, id = "d2", dark = true, expose = function(a)
	api2 = a
end })
mounting = 1
for _, o in Fake.overlays do
	if o.id == "design-canvas-d2" then
		board2 = o
	elseif o.id == "design-editor-d2" then
		editor2 = o
	end
end
check(board2 ~= nil and editor2 ~= nil and api2 ~= nil, "a second tab on the same Design mounts")
local function use_tab(n)
	tab = n
	if n == 2 then
		board, editor = board2, editor2
	else
		board, editor = board1, editor1
	end
end
if board2 and editor2 and api2 then
	api2.view:set({ x = 0, y = 0, zoom = 1 })
	-- tab 2's answer comes after tab 1 picked and cleared: nothing selected
	reset()
	source.select({ "side" })
	use_tab(2)
	mode = "delay"
	press("d", { ctrl = true })
	use_tab(1)
	click(150, 180)
	click(600, 600)
	flush()
	check(sel_str() == "", `two tabs: the other tab's pick and clear wins over the late answer ({sel_str()})`)
	-- tab 1's Ctrl+D waiting; tab 2 picks the card and duplicates it from its palette
	reset()
	source.select({ "side" })
	mode = "delay"
	press("d", { ctrl = true })
	use_tab(2)
	click(150, 180)
	palette_run("Duplicate")
	settle({ 1, 2 })
	mode = "sync"
	local want = ids_of_kind("card")
	check(#want == 1 and sel_str() == want[1], `two tabs: tab 2's copy selected, not tab 1's older one ({sel_str()})`)
	press("Delete", {})
	check(exists("card") and exists("side") and #ids_of_kind("card") == 0, "two tabs: Delete in tab 2 removes its copy only")
	use_tab(1)
end

-- ── 027: the tab closes before the answer ───────────────────────────────
reset()
source.select({ "side" })
mode = "delay"
press("d", { ctrl = true })
source.select({ "card" })
palette_run("Duplicate") -- the palette's, also waiting
check(#pending == 2, `two answers on their way ({#pending})`)
local before_close = sel_str()
closed = true
for k = 1, first_cleanups do -- tab 1's only
	pcall(cleanups[k])
end
flush()
check(selects_after_close == 0, `after the tab closed nothing is selected for it ({selects_after_close})`)
check(sel_str() == before_close, `after the tab closed the selection isn't changed ({sel_str()})`)
check(#ids_of_kind("side") == 1 and #ids_of_kind("card") >= 1, "the edits themselves still land")
closed = false

-- tab 2, still open on the same Design, keeps working
if board2 and editor2 then
	use_tab(2)
	reset()
	source2.select({ "side" })
	press("d", { ctrl = true })
	copies = ids_of_kind("side")
	check(#copies == 1 and sel_str() == copies[1], `after tab 1 closed, tab 2's Ctrl+D selects its copy ({sel_str()})`)
	press("Delete", {})
	check(exists("side") and #ids_of_kind("side") == 0, "... and Delete there removes the copy only")
end

print(`p05_dup_harness: {checks - failures}/{checks} checks, {failures} failed`)
if failures > 0 then
	error("failures", 0)
end
