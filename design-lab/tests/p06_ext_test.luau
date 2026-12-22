--!nonstrict
-- Lane 06: the editor-controls extension, with a stub `ui` that keeps one
-- component across selections the way the host can.
--   luau design-lab/tests/p06_ext_test.luau -a "$(cat design-lab/overlay/tab/ext/p06_editor_controls.luau)" \
--     "$(cat design-lab/overlay/tab/p06_controls.luau)" "$(cat design-lab/overlay/tab/p06_calc.luau)" \
--     "$(cat design-lab/tests/fixtures/p06_metadata.luau)" "$(cat design-lab/tests/file_format/json.luau)" \
--     "$(cat design-lab/overlay/tab/p06_learn.luau)"
-- (the last, Learn's engine, is optional: a root without audit 017 has none)
-- Covers lane 01's top slot (inspector_top; nothing in the bottom slot), the
-- Note section on a note and on its text, Draft message (the message box,
-- once per press), the palette and context menu rows, and the Metadata
-- section from the metadata fixture.
local ext_src, ctl_src, calc_src, fixture_src, json_src, learn_src = ...
assert(ext_src and ctl_src and calc_src and fixture_src and json_src, "pass the extension, controls, calc, fixture and json sources")

local n = 0
local function check(ok, what)
	assert(ok, what)
	n += 1
end

local effects = {}
local clock_ms = 0
local clipboard = {}
local function state(v)
	local s = { v = v }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
	end
	return s
end
local function el(kind)
	return function(p)
		p = p or {}
		p.kind = kind
		return p
	end
end
local ui = {
	component = function(fn)
		return function()
			return { kind = "component", render = fn }
		end
	end,
	use_state = function(v)
		return state(v)
	end,
	effect = function(fn)
		table.insert(effects, fn)
		fn()
	end,
	presence = function(key, render)
		return { kind = "presence", key = key, render = render }
	end,
	div = el("div"),
	row = el("row"),
	column = el("column"),
	button = el("button"),
	text = el("text"),
	now = function()
		return clock_ms
	end,
	clipboard = {
		write = function(t)
			table.insert(clipboard, t)
		end,
	},
}
local Kit = {
	section = function(_L, title, actions, body)
		return { kind = "section", title = title, actions = actions, body = body }
	end,
	field = function(_L, o)
		return { kind = "field", o = o }
	end,
	button = function(_L, o)
		return { kind = "kbutton", o = o }
	end,
	swatch = function(_L, f)
		return { kind = "swatch", c = f() }
	end,
	icon_btn = function(_L, o)
		return { kind = "icon_btn", o = o }
	end,
	text = function(_L, s)
		return { kind = "ktext", s = s }
	end,
	icon = function()
		return { kind = "icon" }
	end,
}
local function load(src, req)
	local f = assert(loadstring(src))
	setfenv(f, setmetatable({ require = req }, { __index = getfenv() }))
	return f()
end
local Calc = load(calc_src, function(name)
	error("calc requires " .. name)
end)
local C = load(ctl_src, function(name)
	if name == "./p06_calc" then
		return Calc
	end
	error("controls requires " .. name)
end)
local Learn = if learn_src then load(learn_src, function(name)
	error("learn requires " .. name)
end) else nil
local on_compose = function(_t) end
local M = load(ext_src, function(name)
	if name == "../../zeron" then
		return function()
			return {
				compose = function(t)
					on_compose(t)
				end,
			}
		end
	end
	if name == "../pointer" then
		return { ui = ui }
	end
	if name == "../p06_controls" then
		return C
	end
	if name == "../p06_calc" then
		return Calc
	end
	if name == "../p06_learn" and Learn then
		return Learn
	end
	error("extension requires " .. name)
end)
local J = load(json_src, function(name)
	error("json requires " .. name)
end)
local FIX = J.decode(load(fixture_src, function(name)
	error("fixture requires " .. name)
end))

-- (as the service sends them: without children; the tree links them)
local note = { id = "eqiuq", type = "frame", name = "Note", note = true, fill = "#FEE484", width = 250, height = 219 }
local text = { id = "miu26", type = "text", name = "content", content = "" }
local plain = { id = "r1", type = "rectangle", name = "Box" }
local by = { [note.id] = note, [text.id] = text, [plain.id] = plain }
local pending = {}
local selection = state({ text.id })
local edits, toasts = {}, {}
local ctx = {
	L = { line = "#333", accent = "#00f", pre = "#888", val = "#ccc" },
	Kit = Kit,
	Look = { UI = "Inter" },
	source = {
		roots = state({}),
		-- (rows as the patched service sends them: every row says `note`)
		tree = state({
			{ id = note.id, t = "frame", name = "Note", note = true },
			{ id = text.id, p = note.id, t = "text", name = "content", note = false },
			{ id = plain.id, t = "rectangle", note = false },
		}),
		selection = selection,
		node = function(id, done)
			table.insert(pending, function()
				-- (the host's replies are read-only)
				done(if by[id] then table.freeze({ node = table.freeze(table.clone(by[id])) }) else nil)
			end)
		end,
	},
	selection = function()
		return selection:peek()
	end,
	toast = function(title, body, tone)
		table.insert(toasts, { title = title, body = body, tone = tone })
	end,
	edit = function(ops, label)
		table.insert(edits, { ops = ops, label = label })
	end,
	tool = state("select"),
	api = function()
		return nil
	end,
}
local function flush()
	while #pending > 0 do
		local now = pending
		pending = {}
		for _, f in now do
			f()
		end
	end
end
local function rerun()
	for _, e in effects do
		e()
	end
end

-- lane 01's slots: the sections go before Props, nothing after
check(M.inspector == nil and type(M.inspector_top) == "function", "sections use the top slot only")
check(M.inspector_top(ctx, {}) == nil, "nothing selected: no section")
check(M.inspector_top(ctx, { note.id, plain.id }) == nil, "two layers: no section")

-- made while the note's text is selected (as the note tool leaves it): the
-- section is there for the note at once
local comp = M.inspector_top(ctx, { text.id })
local tree = comp.render()
flush()
local key = tree.key()
check(key ~= "none", "the note's text selected shows the note's section")
local out = tree.render(key)
check(out.id == "p06-inspector" and out[1].title == "Note", "the Note section")
local body = out[1].body[1]
check(body.id == "note-section", "the note section has its id")
local swatches = body[1]
check(swatches.id == "note-colors" and #swatches == 8, "eight colour swatches")
check(swatches.flex_wrap == true and swatches.wrap == nil, "swatches wrap with flex_wrap")
check(swatches[1].role == "radio" and swatches[1].label == "Yellow, current" and swatches[6].label == "Blue", "swatches say which is current")
swatches[6].on_click()
check(#edits == 1 and edits[1].ops[1].id == note.id and edits[1].ops[1].props.fill == "#AEDEFF" and edits[1].label == "Note color", "a swatch recolours the note, not its text")
local wrap = body[3]
check(wrap.tooltip ~= nil and string.find(wrap.tooltip, "You send it", 1, true) ~= nil, "the button says the person sends it")
local draft = wrap[1]
check(draft.o.id == "note-draft-message" and draft.o.label == "Draft message" and draft.o.disabled == true, "Draft message waits for words")

-- the same component, now on the note itself
selection:set({ note.id })
rerun()
flush()
check(tree.key() ~= "none", "the kept component shows the note")

-- words typed into the note's text layer reach the section and the draft
text.content = "Tighten the empty state copy"
rerun()
flush()
key = tree.key()
out = tree.render(key)
draft = out[1].body[1][3][1]
check(draft.o.disabled == false, "Draft message once the note has words")
local composed = {}
on_compose = function(t)
	table.insert(composed, t)
end
draft.o.on_click()
check(#composed == 1 and string.find(composed[1], "Tighten the empty state copy", 1, true) ~= nil, "the note's words go to the message box")
check(toasts[#toasts].title == "Note is in the message box" and string.find(toasts[#toasts].body, "send it yourself", 1, true) ~= nil, "the toast says nothing was sent")

-- one press, one draft: a second trigger right after (Enter in the palette,
-- then a click) does nothing; later it drafts again
local acts = {}
M.actions(ctx, function(a)
	table.insert(acts, a)
end)
local function act(label)
	for _, a in acts do
		if a.label == label then
			return a
		end
	end
	return nil
end
local row = act("Draft message from note")
check(row ~= nil and row.section == "Agent" and act("Send note to agent") == nil, "palette row: Draft message from note")
row.run()
flush()
check(#composed == 1, "the same words again at once: no second draft")
clock_ms += 2000
row.run()
flush()
check(#composed == 2, "later: drafted again")
check(act("Hide or show UI") ~= nil and act("Hide UI") == nil, "one Hide UI row that reads right both ways")

-- the row's reason, by selection
selection:set({})
check(row.why() == "Nothing selected", "no selection: Nothing selected")
selection:set({ plain.id })
check(row.why() == "Not a sticky note", "a rectangle: not a sticky note")
selection:set({ text.id })
check(row.why() == nil, "the note's text stands for the note")
selection:set({ note.id, plain.id })
check(row.why() == "Select one note", "two layers: select one")

-- context menu rows (lane 01's hub calls add for each)
local function menu(ids)
	local rows = {}
	M.context_menu(ctx, ids, function(label, shortcut, fn)
		table.insert(rows, { label = label, shortcut = shortcut, fn = fn })
	end, function() end)
	return rows
end
local m0 = menu({})
check(#m0 == 2 and m0[1].label == "Add sticky note" and m0[1].shortcut == "N" and m0[2].label == "Hide UI" and m0[2].shortcut == "Ctrl \\", "empty canvas: Add sticky note, Hide UI")
m0[1].fn()
check(ctx.tool:peek() == "note", "Add sticky note picks the note tool")
local mr = menu({ plain.id })
check(#mr == 1 and mr[1].label == "Eyedropper", "a rectangle: Eyedropper only")
local mn = menu({ note.id })
check(#mn == 2 and mn[2].label == "Draft message from note", "a note: Draft message from note")
check(#menu({ text.id }) == 2, "the note's text: the note's row too")
selection:set({ note.id })
clock_ms += 2000
mn[2].fn()
flush()
check(#composed == 3, "the menu row drafts")

-- a reply that lands after the selection moved on is dropped
flush()
selection:set({ note.id })
rerun()
local stale = table.remove(pending, 1)
selection:set({ plain.id })
rerun()
flush()
stale()
check(tree.key() == "none", "a late reply for the note does not come back")

-- metadata from the fixture: the inspector shows what the reference editor wrote
local function walk(l, f)
	for _, x in l or {} do
		f(x)
		walk(x.children, f)
	end
end
local fixture_rows = {}
walk(FIX.children, function(x)
	by[x.id] = { id = x.id, type = x.type, name = x.name, metadata = x.metadata }
	table.insert(fixture_rows, { id = x.id, t = x.type, note = false })
end)
ctx.source.tree:set(fixture_rows)
local function meta_for(id)
	selection:set({ id })
	rerun()
	flush()
	local k = tree.key()
	if k == "none" then
		return nil
	end
	for _, sec in tree.render(k) do
		if type(sec) == "table" and sec.title == "Metadata" then
			return sec
		end
	end
	return nil
end
local function cells(sec)
	local got = {}
	for _, r in sec.body[1] do
		if type(r) == "table" and type(r.id) == "string" and string.sub(r.id, 1, 9) == "meta-row-" then
			table.insert(got, { label = r[1][1].s, value = r[2][1].s, tip = r[2].tooltip })
		end
	end
	return got
end
local function button(sec, id)
	for _, b in sec.actions or {} do
		if b.o.id == id then
			return b
		end
	end
	return nil
end
local hero = meta_for("hero")
check(hero ~= nil, "fixture hero: a Metadata section")
local hc = cells(hero)
check(#hc == 5, "hero: Source, Tag, Link and two data rows")
check(hc[1].label == "Source" and hc[1].value == "example.com" and hc[1].tip == "https://example.com/docs/start.html", "Source shows the host, the full address on hover")
check(hc[2].label == "Tag" and hc[2].value == "h1 #top", "Tag with its id")
check(hc[3].label == "Link" and hc[3].value == "../pricing", "Link as written")
check(hc[4].label == "data-data-testid" and hc[4].value == "hero-title" and hc[5].label == "data-data-track" and hc[5].value == "landing", "data keys as file labels them, sorted")
local copy, remove = button(hero, "meta-copy-link"), button(hero, "meta-remove")
check(copy ~= nil and remove ~= nil, "Copy source link and Remove metadata")
copy.o.on_click()
check(clipboard[#clipboard] == "https://example.com/docs/start.html", "Copy source link copies the source page")
local before = #edits
remove.o.on_click()
local last = edits[#edits]
check(#edits == before + 1 and last.ops[1].op == "set" and last.ops[1].id == "hero" and last.ops[1].prop == "metadata" and last.ops[1].value == nil and last.label == "Remove metadata", "Remove metadata is one undoable edit")
local trap = meta_for("trap")
local link_row = nil
for _, c in cells(trap) do
	if c.label == "Link" then
		link_row = c
	end
end
check(link_row ~= nil and link_row.value == "javascript:alert(1)", "a script link shows as text")
local tcopy = button(trap, "meta-copy-link")
check(tcopy ~= nil, "its page still gives a link")
tcopy.o.on_click()
check(clipboard[#clipboard] == "https://example.com/", "Copy source link copies the page, never the script")
local photo = meta_for("photo")
local pc = cells(photo)
check(#pc == 1 and pc[1].label == "Photo" and pc[1].value == "Ada Example on Unsplash", "the photo credit")
check(meta_for("bare") == nil, "no metadata: no section")
check(meta_for("memo") ~= nil, "a note's source shows too")

-- (017) Help, Learn Design Lab: opens THIS editor's Learn sheet (the handle
-- the shell attaches to its ext_ctx), not another editor's on the same
-- source; Escape closes it before anything else; nothing is edited
if Learn then
	local learn = act("Learn Design Lab")
	check(learn ~= nil and learn.section == "Help" and learn.keys == nil, "palette row: Help, Learn Design Lab, no new shortcut")
	local function handle()
		local h = { open_n = 0, close_n = 0, on = false }
		h.is_open = function()
			return h.on
		end
		h.open = function()
			h.on, h.open_n = true, h.open_n + 1
		end
		h.close = function()
			h.on, h.close_n = false, h.close_n + 1
		end
		return h
	end
	check(Learn.sheet(ctx) == nil and pcall(learn.run), "no sheet attached: the row does nothing (and does not fail)")
	local ctx2 = table.clone(ctx) -- (a second editor on the same source)
	check(ctx2.source == ctx.source, "two editors, one source")
	local mine, other = handle(), handle()
	local detach = Learn.attach(ctx, mine)
	local detach2 = Learn.attach(ctx2, other)
	local edits_before, tool_before = #edits, ctx.tool:peek()
	learn.run()
	check(mine.on and not other.on, "the row opens this editor's sheet only")
	selection:set({ plain.id })
	check(M.key(ctx2, { key = "Escape" }) == false and mine.on, "the other editor's Escape does not close it")
	check(M.key(ctx, { key = "Escape" }) == true and not mine.on and mine.close_n == 1, "Escape closes the sheet first")
	check(selection:peek()[1] == plain.id, "and leaves the selection alone")
	check(M.key(ctx, { key = "Escape" }) == false, "closed: Escape goes on to the canvas (clears the selection there)")
	learn.run()
	check(M.key(ctx, { key = "Escape", cmd = true }) == false and mine.on, "Ctrl+Escape is not Learn's")
	mine.close()
	detach()
	check(Learn.sheet(ctx) == nil and Learn.sheet(ctx2) == other, "an editor's sheet detached: the other's stays")
	check(M.key(ctx, { key = "Escape" }) == false, "detached: Escape is the canvas's")
	detach2()
	check(#edits == edits_before and ctx.tool:peek() == tool_before, "opening and closing Learn edits nothing")
	selection:set({ text.id })
end

print(`p06_ext_test: {n} checks passed`)
