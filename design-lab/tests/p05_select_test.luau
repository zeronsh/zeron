--!nonstrict
-- Lane 05 selection rules (overlay/tab/p05_select.luau) on a hand-made
-- Canvas index, including roots of two pages lying on top of each other.
-- Run from an assembled plugin root (tests/p05_selection_test.py copies it):
--   luau p05_select_test.luau

local S = require("./tab/p05_select")

local failures, passed = 0, 0
local function test(name: string, f: () -> ())
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function same(a: { string }, b: { string }, what: string?)
	local x, y = table.clone(a), table.clone(b)
	table.sort(x)
	table.sort(y)
	if table.concat(x, ",") ~= table.concat(y, ",") then
		error(`{what or "ids"}: expected {table.concat(y, ",")}, got {table.concat(x, ",")}`, 2)
	end
end

-- id, parent, type, x, y, w, h, lock?
local function index(rows: { any }): any
	local by, kids = {}, { [""] = {} }
	for _, r in rows do
		local id, parent = r[1], r[2]
		by[id] = { id = id, parent = parent, it = { t = r[3], lock = r[8] }, bounds = { r[4], r[5], r[6], r[7] } }
		kids[parent] = kids[parent] or {}
		table.insert(kids[parent], id)
	end
	return { by = by, kids = kids, order = {} }
end

-- Page one: Screen A (0,0 400x300) with Card (group) holding Title and an
-- Instance Btn with Label inside; page two: Screen B in the same place.
local IX = index({
	{ "A", "", "frame", 0, 0, 400, 300 },
	{ "Card", "A", "frame", 20, 20, 200, 100 },
	{ "Title", "Card", "text", 30, 30, 80, 20 },
	{ "Btn", "Card", "instance", 30, 60, 100, 40 },
	{ "Btn/Label", "Btn", "text", 40, 70, 40, 16 },
	{ "Lock", "A", "frame", 250, 20, 100, 100, true },
	{ "Inside", "Lock", "rectangle", 260, 30, 10, 10 },
	{ "B", "", "frame", 0, 0, 400, 300 },
	{ "Other", "B", "rectangle", 30, 30, 50, 50 },
})
local PAGE = { A = "p1", B = "p2" }
local function on_p1(id: string): boolean
	return PAGE[id] == "p1"
end

test("plain box over a Screen picks its direct children it touches", function()
	same(S.box(IX, { 25, 25, 20, 20 }, false, on_p1), { "Card" })
end)

test("a box covering a group whole picks the group, deep or not", function()
	same(S.box(IX, { 10, 10, 220, 120 }, false, on_p1), { "Card" })
	same(S.box(IX, { 10, 10, 220, 120 }, true, on_p1), { "Card" })
end)

test("deep box goes down to leaves, Instances' insides included", function()
	same(S.box(IX, { 35, 35, 10, 40 }, true, on_p1), { "Title", "Btn/Label" })
	-- the Instance itself when the box covers it whole
	same(S.box(IX, { 25, 25, 110, 80 }, true, on_p1), { "Title", "Btn" })
end)

test("locked layers and their insides are never picked", function()
	same(S.box(IX, { 255, 25, 20, 20 }, true, on_p1), {})
	same(S.box(IX, { 255, 25, 20, 20 }, false, on_p1), {})
end)

test("overlapping roots of another page stay out", function()
	same(S.box(IX, { 0, 0, 500, 500 }, false, on_p1), { "A" })
	same(S.box(IX, { 30, 30, 10, 10 }, true, on_p1), { "Title" })
	-- without a page filter both pages' layers would be taken
	same(S.box(IX, { 30, 30, 10, 10 }, true, nil), { "Title", "Other" })
end)

test("shift toggles against what was selected", function()
	same(S.toggle({ "Title", "Lock" }, { "Title", "Btn" }), { "Lock", "Btn" })
	same(S.click({ "Title" }, "Btn/Label", true), { "Title", "Btn/Label" })
	same(S.click({ "Title" }, "Title", true), {})
	same(S.click({ "Title" }, nil, false), {})
	same(S.click({ "Title" }, "Btn", false), { "Btn" })
end)

test("select parent for every selected layer", function()
	same(S.parents(IX, { "Title", "Btn/Label" }), { "Card", "Btn" })
	same(S.parents(IX, { "Title", "Card" }), { "A" })
	same(S.parents(IX, { "A" }), { "A" }, "a root stays")
end)

test("select children: groups and frames by their children", function()
	same((S.children(IX, { "Card", "Title" })), { "Title", "Btn", "Title" })
	local _, changed = S.children(IX, { "Title" })
	assert(not changed, "a leaf stays")
end)

test("select all: page roots, shared parent's children, mixed parents unchanged", function()
	same(S.all(IX, {}, on_p1) :: any, { "A" })
	same(S.all(IX, { "Title" }, on_p1) :: any, { "Title", "Btn" })
	assert(S.all(IX, { "Title", "Inside" }, on_p1) == nil, "mixed parents")
	same(S.all(IX, { "Card" }, on_p1) :: any, { "Card" }, "locked sibling left out")
end)

local function ctx(sel: { string }): any
	return {
		sel = function()
			return sel
		end,
		ix = function()
			return IX
		end,
		root_ok = on_p1,
		scaling = function()
			return false
		end,
	}
end

test("keys map to the format's actions", function()
	local function act(k, sel)
		return S.action(k, ctx(sel or { "Title", "Btn/Label" }))
	end
	assert(act({ key = "]" }).ops[1].to == "front", "]")
	assert(act({ key = "]", cmd = true }).ops[1].to == "forward", "Ctrl+]")
	assert(act({ key = "[", cmd = true }).ops[1].to == "backward", "Ctrl+[")
	assert(act({ key = "{", code = "BracketLeft" }).ops[1].to == "back", "[ by code")
	assert(act({ key = "g", cmd = true }).ops[1].op == "wrap", "Ctrl+G")
	assert(act({ key = "G", cmd = true, shift = true }).ops[1].op == "ungroup", "Ctrl+Shift+G")
	assert(act({ key = "Backspace", cmd = true }).ops[1].op == "ungroup", "Ctrl+Backspace")
	assert(act({ key = "g", cmd = true, alt = true }).ops[1].as == "frame", "Ctrl+Alt+G")
	assert(act({ key = "R", cmd = true, shift = true }).ops[1].op == "replace", "Ctrl+Shift+R")
	assert(act({ key = "R", shift = true, alt = true }).ops[1].op == "replace_inside", "Shift+Alt+R")
	assert(act({ key = "H", shift = true }).ops[1].axis == "x", "Shift+H")
	assert(act({ key = "V", shift = true }).ops[1].axis == "y", "Shift+V")
	assert(act({ key = "a", alt = true, code = "KeyA" }).ops[1].to == "left", "Alt+A")
	assert(act({ key = "å", alt = true, code = "KeyA" }).ops[1].to == "left", "Alt+A on a Mac layout")
	assert(act({ key = "s", alt = true }).ops[1].to == "bottom", "Alt+S")
	assert(act({ key = "k" }).run == "scale", "K")
	assert(act({ key = "Enter", shift = true }).select[1] == "Card", "Shift+Enter")
	local all = act({ key = "a", cmd = true }, {})
	same(all.select, { "A" }, "Ctrl+A on this page")
	assert(act({ key = "g", cmd = true }, {}) == nil, "nothing selected: not ours")
	assert(act({ key = "x" }) == nil, "other keys pass")
	assert(act({ key = "]", editing = true }) == nil, "typing passes")
	-- the topmost only: a child goes with its parent
	local o = act({ key = "]" }, { "Card", "Title" }).ops[1]
	same(o.ids, { "Card" }, "topmost")
end)

test("Esc leaves the Scale tool first", function()
	local c = ctx({ "Title" })
	c.scaling = function()
		return true
	end
	assert(S.action({ key = "Escape" }, c).run == "scale_done")
	assert(S.action({ key = "Escape" }, ctx({ "Title" })) == nil, "else the Canvas's Esc")
end)

print(`p05_select: {passed} passed, {failures} failed`)
if failures > 0 then
	error("p05_select tests failed")
end
