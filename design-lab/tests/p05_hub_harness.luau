--!nonstrict
-- Lanes 05 and 06 together in the real shell, every host reply frozen.
-- p05_selection_test.py assembles lanes 01,02,04,05,06, makes a copy where
-- each module reading the global `ui` gets tests/pan_ui.luau's fake, puts
-- this file in tab/ and runs it. No Zeron process, window or engine.
--
-- What the host hands the editor is read-only: scene roots, the layer tree,
-- the selection, `node` answers (children stripped) and `edit` replies with
-- their ids and warnings. Lane 06 already copies `node` answers before
-- writing; this checks lane 05 never writes into any of them either, and
-- that the two lanes' palette rows, right-click rows, shortcuts and keys
-- don't clash:
--   the hub loads both extensions and reports no shortcut clash at mount
--   palette rows and combos: none shared between the lanes; every row of
--     both runs on a frame, a rectangle and a note, and on nothing
--   right-click rows on the empty canvas and on a layer: each lane's once,
--     each one clicked; Ungroup selects what its frozen reply lists
--   lane 06's Draft message from note, on a note only: one press drafts
--     once into a mocked message box (ui.invoke recorded, no host), the
--     same words again at once are dropped; no lane 05 row drafts
--   keys: I and N stay lane 06's (Scale not started), K and Esc lane 05's
--     (the UI stays hidden; the next Esc shows it), Ctrl+\ toggles once,
--     lane 05's Ctrl keys still edit
--   the inspector sections of both lanes draw for a frozen selection, in
--     the top slot and below Properties
--   (`-a learn`, the all-lane run: lane 06's Learn sheet, audit 017, is
--     applied and its checks are required) the Learn Design Lab row opens
--     this editor's sheet and the harness closes it again at once, so the
--     checks after it meet a closed sheet; then, with the sheet deliberately
--     open, Escape stops Scale, closes the sheet and shows the UI, one per
--     press. A run without the flag fails if the row is there.
local LANES = table.concat({ ... }, " ")
local LEARN = string.find(LANES, "learn", 1, true) ~= nil
local Fake = require("../pan_ui")
local state = Fake.state
local ui = Fake.ui

ui.show = function(pred, child)
	return { kind = "show", pred = pred, child = child }
end
ui.presence = function(key, render, props)
	return { kind = "presence", key = key, render = render, props = props }
end
-- (zeron.store's shared box, which the fake leaves out)
ui.shared = function(_key, v)
	return state(v)
end
-- the host, mocked: every ui.invoke is recorded and goes nowhere (lane 06's
-- zeron.compose is "zeron.compose.insert"); the clock is the harness's
local invokes = {}
ui.invoke = function(name, args)
	table.insert(invokes, { name = name, args = args })
	return nil
end
local now_ms = 1000000
ui.now = function()
	return now_ms
end
local function drafts(): { any }
	local out = {}
	for _, iv in invokes do
		if iv.name == "zeron.compose.insert" then
			table.insert(out, iv.args)
		end
	end
	return out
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

local function deep_freeze(t)
	if type(t) ~= "table" or table.isfrozen(t) then
		return t
	end
	for _, v in t do
		deep_freeze(v)
	end
	return table.freeze(t)
end
local function copy(t)
	if type(t) ~= "table" then
		return t
	end
	local o = {}
	for k, v in t do
		o[k] = copy(v)
	end
	return o
end

-- the page: card (a frame holding btn and inner), side, note (a sticky
-- note frame whose words are in its text layer)
local roots = state(deep_freeze({
	{ id = "card", v = 1, nodes = {
		{ id = "card", t = "frame", box = { x = 0, y = 0, w = 200, h = 200 } },
		{ id = "btn", t = "rect", p = "card", box = { x = 20, y = 20, w = 50, h = 30 } },
		{ id = "inner", t = "rect", p = "card", box = { x = 100, y = 20, w = 50, h = 30 } },
	} },
	{ id = "side", v = 1, nodes = { { id = "side", t = "rect", box = { x = 300, y = 0, w = 100, h = 100 } } } },
	{ id = "note", v = 1, nodes = {
		{ id = "note", t = "frame", box = { x = 500, y = 0, w = 160, h = 120 } },
		{ id = "note_t", t = "text", p = "note", box = { x = 510, y = 10, w = 140, h = 20 } },
	} },
}))
roots.rev = 1
function roots:set_live(_ri, _l) end
function roots:live_at(_ri)
	return false
end
local NODES = {
	card = { id = "card", type = "frame", name = "Card", x = 0, y = 0, width = 200, height = 200, fill = "#ffffff" },
	btn = { id = "btn", type = "rectangle", name = "Button", x = 20, y = 20, width = 50, height = 30, fill = "#3366ff" },
	inner = { id = "inner", type = "rectangle", name = "Inner", x = 100, y = 20, width = 50, height = 30 },
	side = { id = "side", type = "rectangle", name = "Side", x = 300, y = 0, width = 100, height = 100,
		metadata = { type = "unknown", source = "https://example.invalid/side" } },
	note = { id = "note", type = "frame", name = "Note", note = true, x = 500, y = 0, width = 160, height = 120, fill = "#FFE58F" },
	note_t = { id = "note_t", type = "text", name = "Words", content = "Make the button blue" },
}
deep_freeze(NODES)

local edits = {}
local selection = state(table.freeze({}))
do
	-- (the host's selection is read-only too: whatever is set is frozen)
	local set = selection.set
	function selection:set(v)
		set(self, deep_freeze(copy(v)))
	end
end
local REPLY_IDS = { ungroup = { "btn", "inner" } }
local source = {
	name = "Demo",
	did = "design-canvas-d1", -- (lanes that key their state by design id)
	roots = roots,
	selection = selection,
	tree = state(deep_freeze({
		{ id = "card", t = "frame", name = "Card", note = false },
		{ id = "btn", p = "card", t = "rectangle", name = "Button", note = false },
		{ id = "inner", p = "card", t = "rectangle", name = "Inner", note = false },
		{ id = "side", t = "rectangle", name = "Side", note = false },
		{ id = "note", t = "frame", name = "Note", note = true },
		{ id = "note_t", p = "note", t = "text", name = "Words", note = false },
	})),
	dark = state(true),
	flashes = state(table.freeze({})),
	page = state("p1"),
	page_source = table.freeze({
		on_page = function(_id)
			return true
		end,
		page_of = function(_id)
			return "p1"
		end,
		paged = function()
			return false
		end,
	}),
	edit = function(ops, label, opts)
		table.insert(edits, { ops = ops, label = label })
		if opts and opts.done then
			local op = type(ops) == "table" and ops[1] and ops[1].op
			opts.done(true, deep_freeze({
				version = #edits,
				ids = copy(REPLY_IDS[op] or {}),
				warnings = { "Some text is too small to read", { text = "frozen warning record" } },
			}))
		end
	end,
	node = function(id, done)
		local n = NODES[id]
		done(if n then table.freeze({ node = n }) else nil)
	end,
	select = function(ids)
		selection:set(ids)
	end,
	undo = function() end,
	redo = function() end,
	copy = function() end,
}

-- what the shell gives the hub, and what each toast says
local Toast = require("./toast")
local toasts = {}
Toast.show = function(t)
	table.insert(toasts, t)
end
local Ext = require("./parity_ext")
local ctx, sheet
do
	local shortcuts, actions = Ext.shortcuts, Ext.actions
	Ext.shortcuts = function(c, groups)
		ctx = c
		sheet = shortcuts(c, groups)
		return sheet
	end
	Ext.actions = function(c, acts)
		ctx = ctx or c
		return actions(c, acts)
	end
end
local Scale = require("./p05_scale")
local C06 = require("./p06_controls")
local Learn = if LEARN then require("./p06_learn") else nil
local LEARN_ROW = "Learn Design Lab"
local learn_checks = 0
local function learn_check(ok, what)
	learn_checks += 1
	check(ok, "Learn sheet: " .. what)
end
-- this editor's sheet (the shell attaches it to the ext_ctx the hub hands
-- lane 06), and whether it is open
local function learn_sheet()
	return if Learn then Learn.sheet(ctx) else nil
end
local function learn_open()
	local s = learn_sheet()
	return s ~= nil and s.is_open() == true
end

local Shell = require("./shell")
local api
Shell.Shell({ source = source, id = "d1", dark = true, expose = function(a)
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
check(canvas ~= nil and editor ~= nil and api ~= nil and ctx ~= nil, "the shell mounts: overlays, the canvas api and the hub's context")
if not (canvas and editor and api and ctx) then
	print(`p05_hub_harness: {checks - failures}/{checks} checks, {failures} failed`)
	error("failures", 0)
end
api.view:set({ x = 0, y = 0, zoom = 1 })

-- every error lane 05 or 06 raised, and every toast that says one failed;
-- other lanes' are printed, not failed (this checks 05 with 06)
local others = {}
local function lane_trouble(): { string }
	local out = {}
	for _, e in Ext.errors do
		if string.find(e, "05-selection", 1, true) or string.find(e, "06-editor-controls", 1, true) then
			table.insert(out, e)
		elseif not others[e] then
			others[e] = true
			print("note (another lane): " .. e)
		end
	end
	for _, t in toasts do
		local s = `{t.title or ""} {t.body or ""}`
		if string.find(s, "failed", 1, true) or string.find(s, "readonly", 1, true) or string.find(s, "read-only", 1, true) then
			table.insert(out, "toast: " .. s)
		end
	end
	return out
end
local function clean(what)
	local t = lane_trouble()
	check(#t == 0, `{what}: no extension error ({table.concat(t, " | ")})`)
	table.clear(Ext.errors)
	table.clear(toasts)
end

-- ── the hub ─────────────────────────────────────────────────────────────
local ids = {}
for _, e in Ext.list() do
	ids[e.id] = true
end
check(ids["05-selection"] and ids["06-editor-controls"], "the hub loads lanes 05 and 06")
local has_ext = false
for _, g in sheet or {} do
	if g.name == "Extensions" then
		has_ext = true
	end
end
check(has_ext, "the shortcuts sheet has the extensions' group")
clean("mount (no shortcut clash, no row failing to list)")

-- ── palette rows: none shared, every one runs ───────────────────────────
local function rows_of(id)
	for _, e in Ext.list() do
		if e.id == id then
			local out = {}
			e.actions(ctx, function(a)
				table.insert(out, a)
			end)
			return out
		end
	end
	return {}
end
local function combo(keys)
	local p = table.clone(keys)
	for i, k in p do
		p[i] = string.lower(k)
	end
	table.sort(p)
	return table.concat(p, "+")
end
local r05, r06 = rows_of("05-selection"), rows_of("06-editor-controls")
check(#r05 >= 20 and #r06 >= 5, `both lanes list palette rows ({#r05}, {#r06})`)
local labels05, combos05 = {}, {}
for _, a in r05 do
	labels05[a.label] = true
	if a.keys then
		combos05[combo(a.keys)] = a.label
	end
end
for _, a in r06 do
	check(not labels05[a.label], `palette: "{a.label}" is not both lanes'`)
	if a.keys then
		local c = combo(a.keys)
		check(combos05[c] == nil, `palette: {table.concat(a.keys, "+")} ({a.label}) isn't lane 05's {tostring(combos05[c])}`)
	end
end
local SKIP = { ["Paste to replace"] = "reads the clipboard", ["Scale tool"] = "checked with K below" }
local learn_row = false
for _, a in r06 do
	learn_row = learn_row or a.label == LEARN_ROW
end
if LEARN then
	learn_check(learn_row, `lane 06 lists the "{LEARN_ROW}" row`)
	learn_check(learn_sheet() ~= nil and Learn._attached() == 1, `the shell attached one sheet, this editor's ({Learn._attached()})`)
	learn_check(Learn.sheet({}) == nil, "another editor has no sheet")
elseif learn_row then
	check(false, `"{LEARN_ROW}" is listed but this run wasn't given -a learn (only pre-Learn builds run without it)`)
end
for _, sel in { {}, { "card" }, { "btn" }, { "note" }, { "card", "side" }, { "card/btn" } } do
	for _, list in { r05, r06 } do
		for _, a in list do
			if not SKIP[a.label] then
				source.select(sel)
				local why = if a.why then a.why() else nil
				if why == nil then
					local learn = LEARN and a.label == LEARN_ROW
					if learn then
						learn_check(not learn_open(), `closed before the row on [{table.concat(sel, ",")}]`)
					end
					local ok, err = pcall(a.run)
					check(ok, `palette "{a.label}" on {table.concat(sel, ",")}: {tostring(err)}`)
					tick(3)
					if learn then
						-- the row opens its own sheet; close it before anything else
						-- runs (an open sheet takes a free Escape first)
						learn_check(learn_open(), `the row opens this editor's sheet on [{table.concat(sel, ",")}]`)
						local s = learn_sheet()
						if s then
							s.close()
						end
						tick(3)
						learn_check(not learn_open(), `... and it is closed again before the next row`)
					end
				end
			end
		end
	end
	clean(`palette rows on [{table.concat(sel, ",")}]`)
end
-- the hub's own wrap (what the palette runs)
local acts = {}
Ext.actions(ctx, acts)
local wrapped = 0
for _, a in acts do
	if labels05[a.label] and not SKIP[a.label] then
		source.select({ "side" })
		a.run()
		wrapped += 1
	end
end
check(wrapped >= 15, `the hub's palette rows for lane 05 run ({wrapped})`)
clean("the hub's palette rows")

-- ── right-click rows ────────────────────────────────────────────────────
local function menu(x, y)
	local out, by = {}, {}
	for _, it in canvas.context_menu({ local_x = x, local_y = y, x = x, y = y }) or {} do
		if type(it) == "table" and it.kind == "menu_item" and type(it.props) == "table" then
			table.insert(out, it.props.label)
			by[it.props.label] = (by[it.props.label] or 0) + 1
		end
	end
	return out, by
end
local function click(x, y, label)
	for _, it in canvas.context_menu({ local_x = x, local_y = y, x = x, y = y }) or {} do
		if type(it) == "table" and it.kind == "menu_item" and type(it.props) == "table" and it.props.label == label then
			local ok, err = pcall(it.props.on_click)
			check(ok, `menu "{label}": {tostring(err)}`)
			tick(3)
			return true
		end
	end
	return false
end

source.select({})
local _, empty = menu(900, 700)
for _, l in { "Select all", "Add sticky note", "Hide UI" } do
	check(empty[l] == 1, `empty canvas: "{l}" once ({tostring(empty[l])})`)
end
source.select({})
check(click(900, 700, "Select all"), "empty canvas: Select all is there to click")
local all = source.selection:peek()
check(#all == 3, `Select all picks the page's three roots ({table.concat(all, ",")})`)
source.select({})
click(900, 700, "Add sticky note")
check(api.tool:peek() == "note", "empty canvas: Add sticky note picks the note tool")
api.tool:set("move")
clean("empty canvas rows")

-- on the card (a frame): what's under the pointer is selected first
source.select({})
local list, on_card = menu(10, 190)
check(source.selection:peek()[1] == "card", `right-click on the card selects it ({tostring(source.selection:peek()[1])})`)
for _, l in { "Select parent", "Ungroup", "Bring forward", "Send backward", "Scale", "Rotate 90° right", "Eyedropper" } do
	check(on_card[l] == 1, `card menu: "{l}" once ({tostring(on_card[l])})`)
end
print("card menu: " .. table.concat(list, ", "))
check(on_card["Draft message from note"] == nil and on_card["Send note to agent"] == nil, "card menu: no note row for a frame that isn't a note")
for _, l in { "Select parent", "Bring forward", "Send backward", "Rotate 90° right", "Eyedropper" } do
	source.select({ "card" })
	local n = #edits
	click(10, 190, l)
	if l == "Bring forward" or l == "Send backward" or l == "Rotate 90° right" then
		check(#edits == n + 1, `card menu "{l}" sends one edit`)
	end
end
source.select({ "card" })
click(10, 190, "Ungroup")
local last = edits[#edits]
check(last and last.ops[1].op == "ungroup", "card menu: Ungroup sends an ungroup")
local after = source.selection:peek()
check(#after == 2 and after[1] == "btn" and after[2] == "inner", `Ungroup selects the layers its frozen reply lists ({table.concat(after, ",")})`)
source.select({ "card" })
click(10, 190, "Scale")
check(Scale.on(), "card menu: Scale starts the Scale tool")
Scale.stop()
clean("layer rows")

-- a note through lane 06's row: offered once, on the note only; one press
-- drafts once into the (mocked) message box with the note's words, from a
-- frozen answer it copies; a second press of the same words at once is
-- dropped, a later one drafts again
now_ms += 60000
source.select({})
local note_menu, on_note = menu(520, 100)
check(source.selection:peek()[1] == "note", `right-click on the note selects it ({tostring(source.selection:peek()[1])})`)
check(on_note["Draft message from note"] == 1, `note menu: "Draft message from note" once ({tostring(on_note["Draft message from note"])})`)
check(on_note["Send note to agent"] == nil, "note menu: no old \"Send note to agent\" row")
print("note menu: " .. table.concat(note_menu, ", "))
local d0, e0 = #drafts(), #edits
source.select({ "note" })
click(520, 100, "Draft message from note")
local d = drafts()
check(#d == d0 + 1, `one press, one draft ({#d - d0})`)
local last_draft = d[#d]
check(last_draft and type(last_draft.text) == "string" and string.find(last_draft.text, "Make the button blue", 1, true) ~= nil,
	`the draft carries the note's words ({tostring(last_draft and last_draft.text)})`)
check(last_draft and last_draft.newDraft == true, "a new draft, not appended to the person's text")
check(#edits == e0, "drafting changes nothing in the Design")
click(520, 100, "Draft message from note")
check(#drafts() == d0 + 1, "the same words pressed again at once: no second draft")
now_ms += 5000
click(520, 100, "Draft message from note")
check(#drafts() == d0 + 2, "pressed again later: one more draft")
-- the palette's row: the same single draft, and only for a note
local draft_row = nil
for _, a in r06 do
	if a.label == "Draft message from note" then
		draft_row = a
	end
end
check(draft_row ~= nil, "palette: lane 06 lists Draft message from note")
if draft_row then
	source.select({ "side" })
	check(draft_row.why ~= nil and draft_row.why() ~= nil, "palette: greyed out on a rectangle")
	now_ms += 60000
	source.select({ "note" })
	local n0 = #drafts()
	check(draft_row.why == nil or draft_row.why() == nil, "palette: offered on the note")
	draft_row.run()
	tick(3)
	check(#drafts() == n0 + 1, "palette: one run, one draft")
end
-- lane 05's rows never draft
local before05 = #drafts()
for _, a in r05 do
	if not SKIP[a.label] then
		source.select({ "note" })
		if a.why == nil or a.why() == nil then
			pcall(a.run)
		end
	end
end
check(#drafts() == before05, "no lane 05 row drafts a message")
clean("Draft message from note")

-- ── keys ────────────────────────────────────────────────────────────────
local function press(key, mods, focus)
	local k = { key = key, cmd = false, ctrl = false, shift = false, alt = false, editing = false }
	for m, v in mods or {} do
		k[m] = v
	end
	if k.ctrl then
		k.cmd = true
	end
	local by = nil
	if focus == "panel" then
		if editor.on_key(k) then
			by = "editor"
		end
	elseif canvas.on_key(k) then
		by = "canvas"
	elseif editor.on_key(k) then
		by = "editor"
	end
	tick(3)
	return by
end
local function ui_hidden()
	return C06.focus(source):peek() == true
end
if LEARN then
	learn_check(not learn_open(), "closed before the key checks: their Escapes meet no sheet")
end

source.select({ "side" })
api.tool:set("move")
press("n", {})
check(api.tool:peek() == "note" and not Scale.on(), "N: lane 06's note tool, Scale not started")
api.tool:set("move")
press("i", {})
check(not Scale.on() and api.tool:peek() ~= "note", "I: lane 06's eyedropper, nothing of lane 05")
pcall(press, "Escape", {})
api.tool:set("move")
source.select({ "side" })
press("k", {})
check(Scale.on(), "K starts lane 05's Scale tool")
press("Escape", {})
check(not Scale.on() and not ui_hidden(), "Esc with Scale on: Scale stops, the UI stays")
press("\\", { ctrl = true })
check(ui_hidden(), "Ctrl+\\ hides the UI")
source.select({ "side" })
press("k", {})
press("Escape", {})
check(not Scale.on() and ui_hidden(), "UI hidden, a layer selected: Esc stops Scale and leaves the UI hidden")
press("\\", { ctrl = true })
check(not ui_hidden(), "Ctrl+\\ again shows the UI")
-- UI hidden and nothing selected, Esc is both lanes': from the canvas the
-- first stops Scale and leaves the UI hidden, the next shows the UI (lane
-- 06), each once
source.select({})
press("\\", { ctrl = true })
press("k", {})
check(Scale.on() and ui_hidden(), "UI hidden, nothing selected: K starts Scale")
press("Escape", {})
check(not Scale.on() and ui_hidden(), "... the first Esc stops Scale, the UI stays hidden")
press("Escape", {})
check(not ui_hidden(), "... the next Esc from the canvas shows the UI (lane 06)")
press("Escape", {})
check(not ui_hidden(), "... and one more leaves it shown (not toggled back)")
-- the same with this editor's Learn sheet deliberately open (lane 06, 017):
-- from the canvas the first Esc stops Scale, the next closes the sheet, the
-- next shows the UI, one each; a fourth leaves the UI shown
if LEARN then
	source.select({})
	local s = learn_sheet()
	if s then
		s.open()
	end
	tick(3)
	press("\\", { ctrl = true })
	press("k", {})
	learn_check(learn_open() and Scale.on() and ui_hidden() and #source.selection:peek() == 0,
		"open, UI hidden, nothing selected: K starts Scale")
	local by = press("Escape", {})
	learn_check(by ~= nil and not Scale.on() and learn_open() and ui_hidden(),
		`Esc 1 stops Scale only: the sheet stays open, the UI hidden (by {tostring(by)})`)
	by = press("Escape", {})
	learn_check(by ~= nil and not learn_open() and ui_hidden() and not Scale.on(),
		`Esc 2 closes the sheet only: the UI stays hidden (by {tostring(by)})`)
	by = press("Escape", {})
	learn_check(by ~= nil and not ui_hidden() and not learn_open() and not Scale.on(),
		`Esc 3 shows the UI (by {tostring(by)})`)
	press("Escape", {})
	learn_check(not ui_hidden() and not learn_open() and not Scale.on(),
		"Esc 4 leaves the UI shown, the sheet closed and Scale off")
	learn_check(#source.selection:peek() == 0, "... and nothing selected")
end
source.select({})
press("\\", { ctrl = true })
press("Escape", {}, "panel")
check(not ui_hidden(), "UI hidden, nothing selected: Esc from a panel shows it too")
for _, kk in { { "]", { ctrl = true }, "order" }, { "h", { ctrl = true, shift = true }, nil }, { "a", { alt = true }, "align" } } do
	source.select({ "btn", "inner" })
	local n = #edits
	press(kk[1], kk[2])
	check(#edits == n + 1, `lane 05's {kk[1]} with {next(kk[2])} still edits from the canvas`)
	if kk[3] and edits[#edits] then
		check(edits[#edits].ops[1].op == kk[3], `... as {kk[3]} ({tostring(edits[#edits].ops[1].op)})`)
	end
end
clean("keys")

-- ── the inspector ───────────────────────────────────────────────────────
for _, sel in { { "card" }, { "note" }, { "card", "side" } } do
	source.select(sel)
	local top_node, node = Ext.inspector(ctx, "top"), Ext.inspector(ctx)
	local ok, err = pcall(function()
		local function draw(n, depth)
			if type(n) ~= "table" or depth > 30 then
				return
			end
			if n.kind == "component" and type(n.fn) == "function" then
				draw(n.fn(n.props), depth + 1)
			elseif type(n.props) == "table" then
				for _, c in ipairs(n.props) do
					draw(c, depth + 1)
				end
			end
		end
		draw(top_node, 0)
		draw(node, 0)
	end)
	check(ok, `inspector on [{table.concat(sel, ",")}]: {tostring(err)}`)
	clean(`inspector on [{table.concat(sel, ",")}]`)
end

if LEARN then
	print(`p05_hub_harness: Learn sheet checks {learn_checks}`)
end
print(`p05_hub_harness: {checks - failures}/{checks} checks, {failures} failed`)
if failures > 0 then
	error("failures", 0)
end
