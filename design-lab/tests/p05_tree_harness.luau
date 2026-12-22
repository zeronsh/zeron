--!nonstrict
-- Lane 05 (031): the real (patched) tab/layers.luau under the fake `ui` of
-- pan_ui.luau. Rows are built as the panel builds them; the harness presses
-- their handlers: Ctrl toggles, Shift adds a range, a selected row drags the
-- whole selection, drops become one `layers_move`, refused drops never
-- start, and the eye and lock set every selected layer in one edit.
-- p05_selection_test.py puts this in tab/ of a private fake-ui copy.

local Fake = require("../pan_ui")
local state = Fake.state
-- (ui.show keeps its child here, so the eye and lock buttons can be found)
Fake.ui.show = function(cond, child)
	return { kind = "show", cond = cond, child = child }
end
Fake.ui.presence = function(_which, f, _opts)
	return { kind = "presence", child = f("show") }
end
Fake.ui.list = function(props)
	return { kind = "list", props = props }
end
-- (a clock that moves: two clicks are never a double click by accident)
local clock = 0
Fake.ui.now = function()
	clock += 1000
	return clock
end

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end

-- S (a Screen) holds A, B, C and the frame F (holding x); T is another root.
local tree = state({
	{ id = "S", t = "frame", name = "Screen" },
	{ id = "A", p = "S", t = "rectangle", name = "A" },
	{ id = "B", p = "S", t = "rectangle", name = "B", hidden = true },
	{ id = "C", p = "S", t = "text", name = "C" },
	{ id = "F", p = "S", t = "frame", name = "F", lock = true },
	{ id = "x", p = "F", t = "rectangle", name = "x" },
	{ id = "T", t = "frame", name = "Other" },
	{ id = "I", t = "instance", name = "Inst", inst = "K" },
	{ id = "I/k", p = "I", t = "rectangle", name = "k" },
})
local selected = state({ "x" }) -- (opens S and F)
local edits = {}
local source = {
	tree = tree,
	selection = selected,
	roots = state({}),
	select = function(_ids) end,
	edit = function(ops, label, opts)
		table.insert(edits, { ops = ops, label = label })
		if opts and opts.done then
			opts.done(true, { ids = {} })
		end
	end,
}
local L = setmetatable({}, { __index = function()
	return "#000000"
end })

local Layers = require("./layers")
local root = Layers.Layers({ L = L, source = source, hover = nil, id = "t" })

local function find_kind(n, kind)
	if type(n) ~= "table" then
		return nil
	end
	if n.kind == kind then
		return n
	end
	for _, c in (if type(n.props) == "table" then n.props else {}) do
		local got = find_kind(c, kind)
		if got then
			return got
		end
	end
	return find_kind(n.child, kind)
end
local list = find_kind(root, "list")
assert(list, "layers list not built")
local function rows()
	return list.props.data:get()
end
local function row_node(id)
	for i, r in rows() do
		if r.id == id then
			local comp = list.props.row(r, i)
			local div = comp.fn(comp.props)
			return div.props[1], r
		end
	end
	return nil
end
local function button(n, label)
	if type(n) ~= "table" then
		return nil
	end
	if n.kind == "button" and n.props and n.props.label == label then
		return n.props
	end
	for _, c in (if type(n.props) == "table" then n.props else {}) do
		local got = button(c, label)
		if got then
			return got
		end
	end
	return button(n.child, label)
end
local function sel_is(want)
	local s = table.clone(selected:peek())
	table.sort(s)
	local w = table.clone(want)
	table.sort(w)
	return table.concat(s, ",") == table.concat(w, ","), table.concat(s, ",")
end
local function click(id, mods)
	local r = row_node(id)
	local e = { shift = false, ctrl = false, cmd = false, meta = false }
	for k, v in mods or {} do
		e[k] = v
	end
	r.props.on_click(e)
end
local function last()
	local e = edits[#edits]
	return e and e.ops, e and e.label
end

-- rows in the format's order: a free parent's children topmost first
do
	local ids = {}
	for _, r in rows() do
		table.insert(ids, r.id)
	end
	check(table.concat(ids, ",") == "I,T,S,F,x,C,B,A", "rows topmost first, got " .. table.concat(ids, ","))
end

-- clicks
click("A")
check(sel_is({ "A" }), "a click selects the row alone")
click("C", { ctrl = true })
check(sel_is({ "A", "C" }), "Ctrl adds")
click("A", { cmd = true })
check(sel_is({ "C" }), "Cmd removes")
click("A", { shift = true })
do
	local ok, got = sel_is({ "C", "B", "A" })
	check(ok, "Shift adds the range from the first selected row, got " .. got)
end
click("B", { shift = true })
check(sel_is({ "C", "B", "A" }), "Shift on a selected row keeps the selection")
click("B")
check(sel_is({ "B" }), "a plain click on a selected row keeps it alone")

-- a drag from a selected row carries the selection; from another, itself
selected:set({ "A", "C", "x" })
do
	local r = row_node("C")
	local p = r.props.on_drag()
	check(p.layer == "C" and #p.layers == 3, "the whole selection is dragged")
	check(table.concat(p.layers, ",") == "x,C,A", "in row order, got " .. table.concat(p.layers, ","))
	local t = row_node("T")
	check(t.props.drop_when(p), "droppable on another root")
	check(not row_node("A").props.drop_when(p), "not on a dragged layer")
	selected:set({ "A", "C", "x", "I/k" }) -- (opens the Instance's row)
	check(not row_node("I/k").props.drop_when(p), "not inside an Instance")
	selected:set({ "A", "C", "x" })
	-- onto T's middle: into it
	t.props.on_drag_over(p, { local_y = 14 })
	t = row_node("T")
	local n0 = #edits
	t.props.on_drop(p)
	local ops, label = last()
	check(#edits == n0 + 1, "one edit for the drop")
	check(ops and ops[1].op == "layers_move" and ops[1].target == "T" and ops[1].where == "in", "into T")
	check(ops and #ops[1].ids == 3, "all three move")
	check(label == "Move 3 layers into", "label names the count, got " .. tostring(label))
	-- onto A's top edge: before it (a non-frame has no middle)
	local a = row_node("B")
	a.props.on_drag_over(p, { local_y = 12 })
	row_node("B").props.on_drop(p)
	ops = last()
	check(ops[1].target == "B" and ops[1].where == "before", "before B, got " .. tostring(ops[1].where))
end
do
	selected:set({ "A" })
	local p = row_node("S").props.on_drag()
	check(p.layers[1] == "S" and #p.layers == 1, "an unselected row drags itself")
	check(sel_is({ "S" }), "and becomes the selection")
	selected:set({ "S", "x" }) -- (opens S and F)
	check(not row_node("x").props.drop_when(p), "never into itself")
end

-- the eye and the lock: the selection when the row is selected, else the row
selected:set({ "A", "B" })
do
	local eye = button(row_node("A"), "Hide")
	check(eye ~= nil, "the eye")
	eye.on_click()
	local ops, label = last()
	check(#ops == 2 and label == "Show 2 layers", "one hidden among them: show both, got " .. tostring(label))
	check(ops[1].props.enabled == "__null", "shown")
	local lock = button(row_node("C"), "Lock")
	lock.on_click()
	ops, label = last()
	check(#ops == 1 and ops[1].id == "C" and ops[1].props.locked == true and label == "Lock", "an unselected row: itself")
end
-- a locked frame's children show its lock
do
	selected:set({ "x" }) -- (opens F)
	local x = button(row_node("x"), "Lock")
	check(x ~= nil, "x's lock button")
	local shown = row_node("x")
	local pinned = false
	local function walk(n)
		if type(n) ~= "table" then
			return
		end
		if n.kind == "show" and n.child and n.child.props and n.child.props.label == "Lock" then
			pinned = n.cond() == true
		end
		for _, c in (if type(n.props) == "table" then n.props else {}) do
			walk(c)
		end
		walk(n.child)
	end
	walk(shown)
	check(pinned, "inside a locked frame the lock shows")
end

print(string.format("p05 tree: %d checks, %d failures", checks, failures))
if failures > 0 then
	error("p05 tree harness failed")
end
