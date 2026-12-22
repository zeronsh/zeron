--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 13 Components (audit 085-091) on the assembled plugin after
-- parity/p13_components.py: Components on any layer, Instances of them,
-- swap, slots (the format's descendants children form), variant sets with
-- wildcards, their diagnostics and previews, the variant editor's ops, and
-- the file format round trips. Run by tests/p13_test.py (it applies the lane to a
-- private copy under build/design-lab next to this file's tests folder).
local E = "../build/design-lab/engine/"
local _ = E
local Resolve = require("../build/design-lab/engine/resolve")
local Edit = require("../build/design-lab/engine/edit")
local Ops = require("../build/design-lab/engine/ops")
local DesignFile = require("../build/design-lab/engine/design_file")
local Proto = require("../build/design-lab/engine/proto")
local Text = require("../build/design-lab/engine/text")
local U = require("../build/design-lab/engine/util")
local CompV = require("../build/design-lab/engine/comp_variants")
local CompOps = require("../build/design-lab/engine/comp_ops")
local Info = require("../build/design-lab/engine/ext/p13_components")
local J = require("./file_format/json")

Text.use(function(s: string, o: any)
	local w = #s * o.size * 0.55
	return w, o.line_height
end)

local failures, passed = 0, 0
local function test(name: string, f: () -> ())
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. (if type(err) == "table" then tostring(err.draft_error or J.encode(err)) else tostring(err)))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v, what)
	if not v then
		error(what or "expected true", 2)
	end
end
local function fails(f, pattern, what)
	local good, err = pcall(f)
	if good then
		error((what or "call") .. " should fail", 2)
	end
	local msg = if type(err) == "table" then tostring(err.draft_error) else tostring(err)
	if pattern and not string.find(msg, pattern, 1, true) then
		error(`{what or "call"} failed with "{msg}", wanted "{pattern}"`, 2)
	end
end

local function design(children, extra)
	local doc = { version = "1.0", children = children }
	for k, v in (extra or {}) do
		doc[k] = v
	end
	return { did = "d1", name = "T", version = 1, doc = J.decode(J.encode(doc)) }
end
local function run(d, ops)
	local draft = Edit.draft(d)
	local made = Ops.run(draft, ops)
	return made, draft
end
local function drawn(d, id)
	local draft = Edit.draft(d)
	return draft:resolved_find(id, { keep_disabled = true })
end
local function problems(d)
	local r = Resolve.new(d.doc)
	r:roots(d.doc)
	return r.problems
end
local function find(list, id)
	local hit
	local function walk(l)
		for _, n in (l or {}) do
			if type(n) == "table" then
				if n.id == id and not hit then
					hit = n
				end
				walk(n.children)
			end
		end
	end
	walk(list)
	return hit
end

-- ── 086: Components on arbitrary layers ─────────────────────────────────

test("086 rectangle Component and its Instance", function()
	local d = design({
		{ id = "dot", type = "rectangle", name = "Dot", reusable = true, width = 8, height = 8, fill = "#FF00FF" },
		{ id = "i1", type = "instance", ref = "dot", x = 40, y = 0, fill = "#00FF00", width = 16 },
	})
	local n = drawn(d, "i1")
	eq(n.type, "rectangle", "drawn type")
	eq(n.__inst, "dot", "instance mark")
	eq(n.fill, "#00FF00", "own fill override")
	eq(n.width, 16, "own size")
	eq(n.height, 8, "Component's height")
	eq(#problems(d), 0, "no problems")
end)

test("086 text and icon Components keep their geometry", function()
	local d = design({
		{ id = "lbl", type = "text", name = "Label", reusable = true, content = "Hello", fontSize = 14 },
		{ id = "ic", type = "icon", name = "Star", reusable = true, icon = "star", width = 20, height = 20 },
		{ id = "i1", type = "instance", ref = "lbl", content = "Changed" },
		{ id = "i2", type = "instance", ref = "ic", width = 32, height = 32 },
	})
	local a, b = drawn(d, "i1"), drawn(d, "i2")
	eq(a.type, "text", "text instance")
	eq(a.content, "Changed", "content override")
	eq(a.fontSize, 14, "inherited font size")
	eq(b.type, "icon", "icon instance")
	eq(b.width, 32, "icon size override")
end)

test("086 Create component on a shape is known, Copy makes an Instance", function()
	local d = design({ { id = "r", type = "ellipse", name = "Ball", width = 10, height = 10 } })
	local _, draft = run(d, { { op = "update", id = "r", props = { reusable = true } } })
	eq(#draft.warnings, 0, "no unknown-key warning")
	local draft2 = Edit.draft(d)
	local id = draft2:copy("r", nil, { x = 50 })
	local f = draft2:find(id)
	eq(f.node.type, "instance", "copy of a Component is an Instance")
	eq(f.node.ref, "r", "its ref")
end)

test("086 detach an Instance of a text Component", function()
	local d = design({
		{ id = "lbl", type = "text", reusable = true, content = "Hello" },
		{ id = "i1", type = "instance", ref = "lbl", content = "Bye" },
	})
	run(d, { { op = "detach", id = "i1" } })
	local n = d.doc.children[2]
	eq(n.type, "text", "detached text")
	eq(n.content, "Bye", "keeps override")
	ok(n.reusable == nil, "not a Component")
end)

-- ── 089/090: variant sets with wildcards ────────────────────────────────

local function button_set()
	return {
		{ id = "set", type = "frame", name = "Button", layout = "horizontal", variantSet = "Button",
			variantAxes = { { name = "Size", values = { "S", "L" } }, { name = "State", values = { "Default", "Hover" } } },
			children = {
				{ id = "bS", type = "frame", name = "Small", reusable = true, variant = { set = "Button", props = { Size = "S", State = "Default" } }, width = 40, height = 20 },
				{ id = "bL", type = "frame", name = "Large", reusable = true, variant = { set = "Button", props = { Size = "L", State = "Default" } }, width = 80, height = 40 },
				{ id = "bH", type = "frame", name = "Hover", reusable = true, variant = { set = "Button", props = { State = "Hover" } }, width = 60, height = 30 },
			} },
		{ id = "i1", type = "instance", ref = "bS" },
	}
end

test("089 sets read declared axes and wildcards", function()
	local d = design(button_set())
	local vs = CompV.sets(d.doc)
	local s = vs.by.Button
	ok(s, "set found")
	eq(s.container, "set", "container")
	eq(#s.axes, 2, "two axes")
	eq(s.axes[1].name, "Size", "declared order")
	eq(s.axes[2].values[1], "Default", "default value first")
	eq(CompV.first(s, { Size = "L", State = "Hover" }), "bH", "wildcard member wins a combination")
	eq(CompV.first(s, { Size = "L", State = "Default" }), "bL", "exact member")
	eq(CompV.find(s, { State = "Hover" }, s.props.bS), "bH", "switch State keeps the rest")
	eq(CompV.find(s, { Size = "L" }, s.props.bS), "bL", "switch Size")
end)

test("089 Instance switches variant through the wildcard lookup", function()
	local d = design(button_set())
	run(d, { { op = "update", id = "i1", props = { props = { State = "Hover" } } } })
	eq(d.doc.children[2].ref, "bH", "instance now shows Hover")
	run(d, { { op = "update", id = "i1", props = { props = { State = "Default", Size = "L" } } } })
	eq(d.doc.children[2].ref, "bL", "back to Large Default")
	local vsp = Proto.variant_sets(d.doc)
	eq(Proto.variant_find(vsp, "Button", { Size = "S" }, vsp.sets.Button.props.bH), "bH", "proto lookup honours the wildcard")
end)

test("090 diagnostics: duplicates, unreachable, uncovered", function()
	local d = design({
		{ id = "a", type = "rectangle", reusable = true, variant = { set = "Chip", props = { Tone = "Red", Size = "S" } } },
		{ id = "b", type = "rectangle", reusable = true, variant = { set = "Chip", props = { Tone = "Red", Size = "S" } } },
		{ id = "c", type = "rectangle", reusable = true, variant = { set = "Chip", props = { Tone = "Blue", Size = "L" } } },
		{ id = "w", type = "rectangle", reusable = true, variant = { set = "Chip", props = { Size = "S" } } },
	})
	local reps, vs = CompV.diagnose(d.doc)
	local r = reps.Chip
	eq(#r.duplicates, 1, "one duplicate")
	eq(r.duplicates[1].id, "b", "b repeats a")
	local un = {}
	for _, u in r.unreachable do
		un[u.id] = u.by or true
	end
	eq(un.b, "a", "b shadowed by a")
	ok(un.w == nil, "w wins Blue/S")
	eq(#r.uncovered, 1, "Red/L uncovered")
	ok(string.find(r.uncovered[1], "Tone=Red", 1, true) and string.find(r.uncovered[1], "Size=L", 1, true), "uncovered names the combination")
	ok(not r.ok, "set not ok")
	local lines = CompV.lines(r, vs.by.Chip)
	ok(#lines >= 2, "lines for people")
end)

test("090 preview before a change: removing a property makes duplicates", function()
	local d = design(button_set())
	local s = CompV.sets(d.doc).by.Button
	local res = CompV.remove_property(s, "State")
	local p = CompV.preview(d.doc, "Button", res.over)
	ok(not p.ok, "preview flags it")
	ok(#p.added > 0, "added problems listed")
	-- and the service answers the same, without changing the doc
	local before = J.encode(d.doc)
	local sp = Info.preview(d, { set = "Button", change = { action = "removeProperty", name = "State" } })
	ok(not sp.ok and #sp.added > 0, "service preview")
	eq(J.encode(d.doc), before, "preview changes nothing")
	local fine = Info.preview(d, { set = "Button", change = { action = "renameValue", axis = "Size", from = "L", to = "Large" } })
	ok(fine.ok, "a harmless rename passes")
end)

test("090 lint reports unreachable variants on change", function()
	local d = design({
		{ id = "a", type = "frame", reusable = true, variant = { set = "T", props = { On = "true" } } },
		{ id = "b", type = "frame", reusable = true, variant = { set = "T", props = { On = "true", Size = "S" } } },
	})
	local warnings = {}
	Proto.lint_variants(d.doc, {}, warnings, { b = true })
	local hit = false
	for _, w in warnings do
		if w.rule == "variant-unreachable" or string.find(tostring(w.message), "reaches", 1, true) then
			hit = true
		end
	end
	ok(hit, "variant-unreachable warning: " .. J.encode(warnings))
end)

test("089 combine as variants, then edit the set", function()
	local d = design({
		{ id = "on", type = "frame", name = "Switch", reusable = true, x = 0, y = 0, width = 40, height = 20 },
		{ id = "off", type = "rectangle", name = "Switch off", reusable = true, x = 60, y = 0, width = 40, height = 20 },
	})
	local made = run(d, { { op = "combineVariants", ids = { "on", "off" } } })
	local box = find(d.doc.children, made[1])
	eq(box.variantSet, "Switch", "container names the set")
	eq(#box.children, 2, "members moved inside")
	eq(box.children[1].variant.props["Property 1"], "Default", "first value")
	eq(box.children[2].variant.props["Property 1"], "Variant 2", "second value")
	eq(#d.doc.children, 1, "members left the top level")
	-- rename a value everywhere, add and remove properties, a wildcard
	run(d, { { op = "variantEdit", set = "Switch", action = "renameProperty", from = "Property 1", to = "State" } })
	run(d, { { op = "variantEdit", set = "Switch", action = "renameValue", axis = "State", from = "Variant 2", to = "Off" } })
	run(d, { { op = "variantEdit", set = "Switch", action = "addProperty", name = "Size", value = "M" } })
	eq(box.children[2].variant.props.State, "Off", "renamed value")
	eq(box.children[1].variant.props.Size, "M", "new property on every member")
	eq(#box.variantAxes, 2, "container axes follow")
	eq(box.variantAxes[1].name, "State", "axis renamed")
	eq(box.variantAxes[1].values[2], "Off", "axis value renamed")
	run(d, { { op = "variantEdit", set = "Switch", action = "setValue", id = "off", axis = "Size", value = "__null" } })
	ok(box.children[2].variant.props.Size == nil, "wildcard")
	run(d, { { op = "variantEdit", set = "Switch", action = "makeDefault", axis = "State", value = "Off" } })
	eq(box.variantAxes[1].values[1], "Off", "default moved first")
	run(d, { { op = "variantEdit", set = "Switch", action = "renameSet", to = "Toggle" } })
	eq(box.variantSet, "Toggle", "container renamed")
	eq(box.children[1].variant.set, "Toggle", "members renamed")
	local added = run(d, { { op = "variantEdit", set = "Toggle", action = "addVariant", from = "on" } })
	eq(#box.children, 3, "a third member")
	local nv = find(d.doc.children, added[1])
	eq(nv.variant.props.State, "Variant 3", "unique new value")
	fails(function()
		run(d, { { op = "variantEdit", set = "Toggle", action = "removeProperty", name = "Nope" } })
	end, "has no Nope", "bad property")
	fails(function()
		run(d, { { op = "variantEdit", set = "Toggle", action = "addProperty", name = "A=B", value = "x" } })
	end, "can't hold", "bad name")
end)

test("089 Add variant on a lone Component makes a set", function()
	local d = design({ { id = "c", type = "frame", name = "Card", reusable = true, width = 10, height = 10 } })
	run(d, { { op = "combineVariants", ids = { "c" }, addVariant = true } })
	local vs = CompV.sets(d.doc)
	ok(vs.by.Card, "set made")
	eq(#vs.by.Card.members, 2, "two members")
	local reps = CompV.diagnose(d.doc)
	ok(reps.Card.ok, "no problems")
end)

test("089 combine refuses members of another set or mixed parents", function()
	local d = design(button_set())
	fails(function()
		run(d, { { op = "combineVariants", ids = { "bS", "i1" } } })
	end, "share a parent", "mixed parents")
	fails(function()
		run(d, { { op = "combineVariants", ids = { "bS", "bL" } } })
	end, "already in Button", "already in a set")
end)

-- ── swaps ────────────────────────────────────────────────────────────────

test("swap an Instance keeps reachable overrides", function()
	local d = design({
		{ id = "a", type = "frame", name = "A", reusable = true, children = { { id = "t", type = "text", name = "Title", content = "A" } } },
		{ id = "b", type = "frame", name = "B", reusable = true, children = { { id = "t2", type = "text", name = "Title", content = "B" }, { id = "x", type = "rectangle", name = "Extra" } } },
		{ id = "i", type = "instance", ref = "a", descendants = { t = { content = "Mine" }, gone = { fill = "#000000" } } },
	})
	run(d, { { op = "swap", id = "i", ref = "b" } })
	local inst = d.doc.children[3]
	eq(inst.ref, "b", "ref swapped")
	eq(inst.descendants.Title.content, "Mine", "override carried by name")
	ok(inst.descendants.gone == nil, "unreachable override dropped")
	eq(drawn(d, "i/t2").content, "Mine", "drawn with the override")
	eq(#problems(d), 0, "no problems after swap")
end)

test("swap refuses cycles and non-Components", function()
	local d = design({
		{ id = "outer", type = "frame", reusable = true, children = { { id = "in", type = "instance", ref = "leaf" } } },
		{ id = "leaf", type = "frame", reusable = true },
		{ id = "plain", type = "frame" },
	})
	fails(function()
		run(d, { { op = "swap", id = "in", ref = "outer" } })
	end, "itself", "cycle")
	fails(function()
		run(d, { { op = "swap", id = "in", ref = "plain" } })
	end, "isn't a Component", "plain frame")
end)

test("swap a nested Instance writes the outer override", function()
	local d = design({
		{ id = "icA", type = "rectangle", name = "A", reusable = true, fill = "#FF0000" },
		{ id = "icB", type = "ellipse", name = "B", reusable = true, fill = "#0000FF" },
		{ id = "btn", type = "frame", reusable = true, children = { { id = "ico", type = "instance", ref = "icA" } } },
		{ id = "i", type = "instance", ref = "btn" },
	})
	run(d, { { op = "swap", id = "i/ico", ref = "icB" } })
	local n = drawn(d, "i/ico")
	eq(n.__inst, "icB", "nested shows B")
	eq(n.type, "ellipse", "drawn as B")
end)

-- ── 091: named slots ─────────────────────────────────────────────────────

local function card_doc()
	return {
		{ id = "item", type = "frame", name = "Item", reusable = true, width = 100, height = 20 },
		{ id = "other", type = "frame", name = "Other", reusable = true, width = 10, height = 10 },
		{ id = "card", type = "frame", name = "Card", reusable = true, layout = "vertical", fill = "#FFFFFF", children = {
			{ id = "title", type = "text", name = "Title", content = "Card" },
			{ id = "body", type = "frame", name = "Body", layout = "vertical", gap = 4, slot = { "item" }, children = {
				{ id = "ph", type = "text", name = "Placeholder", content = "Empty" },
			} },
		} },
		{ id = "c1", type = "instance", ref = "card" },
	}
end

test("091 fill a slot with an Instance; parent edits stay live", function()
	local d = design(card_doc())
	local made, draft = run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "instance", ref = "item", name = "Row" } } } })
	eq(#draft.warnings, 0, "recommended component: no warning")
	local slot = drawn(d, "c1/body")
	eq(#slot.children, 2, "default content kept, plus the new one")
	eq(slot.children[1].id, "c1/body/ph", "content ids under the slot (the format's descendant path)")
	ok(string.sub(made[1], 1, 3) == "c1/", "made id is drawn id: " .. made[1])
	local row = drawn(d, made[1])
	eq(row.__inst, "item", "slot child is an Instance")
	-- the Component's slot frame changes: the Instance follows (live inheritance)
	run(d, { { op = "update", id = "body", props = { gap = 12, fill = "#EEEEEE" } } })
	slot = drawn(d, "c1/body")
	eq(slot.gap, 12, "slot frame's own props come from the Component")
	eq(slot.fill, "#EEEEEE", "live fill")
	eq(#slot.children, 2, "content stays")
	run(d, { { op = "update", id = "title", props = { content = "New title" } } })
	eq(drawn(d, "c1/title").content, "New title", "other layers stay live")
	eq(#problems(d), 0, "no problems")
end)

test("091 slot content: edit, move, delete, reset", function()
	local d = design(card_doc())
	local made = run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "text", name = "Note", content = "x" } } } })
	local id = made[1]
	run(d, { { op = "update", id = id, props = { content = "edited" } } })
	eq(drawn(d, id).content, "edited", "update reaches the stored slot node")
	run(d, { { op = "slot", id = "c1/body", action = "move", ids = { id }, index = 0 } })
	eq(drawn(d, "c1/body").children[1].id, id, "moved first")
	run(d, { { op = "delete", ids = { id } } })
	eq(#drawn(d, "c1/body").children, 1, "deleted from the slot")
	run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "instance", ref = "other" } } } })
	local _, draft = run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "instance", ref = "other" } } } })
	ok(#draft.warnings > 0, "not recommended: warned")
	run(d, { { op = "slot", id = "c1/body", action = "reset" } })
	local slot = drawn(d, "c1/body")
	eq(#slot.children, 1, "back to the Component's content")
	eq(slot.children[1].id, "c1/ph", "default child")
	ok(d.doc.children[4].descendants == nil, "no override left")
end)

test("091 slot errors", function()
	local d = design(card_doc())
	fails(function()
		run(d, { { op = "slot", id = "c1/title", action = "insert", nodes = { { type = "text" } } } })
	end, "isn't a slot", "not a slot")
	fails(function()
		run(d, { { op = "slot", id = "body", action = "insert", nodes = { { type = "text" } } } })
	end, "isn't inside an Instance", "not in an instance")
	fails(function()
		run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "instance", ref = "card" } } } })
	end, "its own Component", "self instance")
	fails(function()
		run(d, { { op = "slot", id = "c1/body", action = "remove", ids = { "c1/nope" } } })
	end, "isn't in the slot", "missing child")
end)

test("091 a nested Instance's slot fills through the outer Instance", function()
	local docl = card_doc()
	table.insert(docl, { id = "page", type = "frame", reusable = true, children = { { id = "cardIn", type = "instance", ref = "card" } } })
	table.insert(docl, { id = "p1", type = "instance", ref = "page" })
	local d = design(docl)
	local made = run(d, { { op = "slot", id = "p1/cardIn/body", action = "insert", nodes = { { type = "instance", ref = "item" } } } })
	local slot = drawn(d, "p1/cardIn/body")
	eq(#slot.children, 2, "filled in the nested Instance")
	ok(drawn(d, made[1]) ~= nil or drawn(d, "p1/cardIn/" .. string.match(made[1], "([^/]+)$")) ~= nil, "child drawn")
end)

-- ── inspector info ──────────────────────────────────────────────────────

test("info: instance, component, slot, layer kinds", function()
	local d = design(card_doc())
	local r = Info.info(d, { ids = { "c1" } })
	eq(r.sel.kind, "instance", "instance")
	eq(r.sel.main.id, "card", "main")
	eq(#r.sel.slots, 1, "one slot")
	eq(r.sel.slots[1].id, "c1/body", "slot id")
	eq(r.sel.slots[1].recommended[1].id, "item", "recommended")
	local seen = {}
	for _, c in r.sel.choices do
		seen[c.id] = true
	end
	ok(seen.item and not seen.card, "swap choices skip the current Component")
	eq(Info.info(d, { ids = { "card" } }).sel.kind, "component", "component")
	eq(Info.info(d, { ids = { "card" } }).sel.instances, 1, "instance count")
	eq(Info.info(d, { ids = { "c1/body" } }).sel.kind, "slot", "slot")
	eq(Info.info(d, { ids = { "body" } }).sel.kind, "comp_frame", "frame inside a Component")
	local made = run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "text", content = "z" } } } })
	local sc = Info.info(d, { ids = { made[1] } }).sel
	eq(sc.kind, "slotchild", "slot child")
	eq(sc.slot, "c1/body", "its slot")
end)

test("info: an Instance whose main Component is gone can be swapped", function()
	local docl = card_doc()
	table.insert(docl, { id = "gone", type = "instance", ref = "kit:PLACE", x = 400, y = 0 })
	local d = design(docl)
	local r = Info.info(d, { ids = { "gone" } }).sel
	eq(r.kind, "instance", "still an Instance")
	ok(r.broken == true and r.main.missing == true, "main reported missing")
	eq(r.main.id, "kit:PLACE", "the missing reference")
	local seen = {}
	for _, c in r.choices do
		seen[c.id] = true
	end
	ok(seen.card and seen.item, "every Component is a swap choice")
	run(d, { { op = "swap", id = "gone", ref = "item" } })
	local after = Info.info(d, { ids = { "gone" } }).sel
	eq(after.kind, "instance", "swapped")
	eq(after.main.id, "item", "now points at item")
	ok(not after.broken, "no longer broken")
end)

test("info: linked library Components (lane 14 roots)", function()
	local d = design({
		{ id = "lib~ui", type = "frame", name = "Library · UI", enabled = false, locked = true, linked = { lid = "L1", rev = 1 }, children = {
			{ id = "ui:btn", type = "frame", name = "Button", reusable = true, width = 10, height = 10 },
		} },
		{ id = "i", type = "instance", ref = "ui:btn" },
	}, { libraries = { L1 = { name = "UI Kit", prefix = "ui" } } })
	local r = Info.info(d, { ids = { "i" } })
	eq(r.sel.main.library, "UI Kit", "library named")
	eq(drawn(d, "i").__inst, "ui:btn", "resolves through the hidden root")
end)

-- ── 088: navigation back stack ───────────────────────────────────────────

test("088 back stack across boards", function()
	-- comp_nav needs no ui: drive it with a fake source and service
	local Nav = require("../build/design-lab/tab/comp_nav")
	Nav.clear()
	local selected = {}
	-- with lane 02: its page_nav switches page and shows the layer
	local revealed = {}
	local src = { did = "d1", page_source = {} }
	Nav.api = function()
		return {}
	end
	Nav._set_page_nav({
		reveal = function(source, get_api, id)
			table.insert(revealed, id)
			selected = { id }
		end,
	})
	Nav.go(src, "c1", "card", function()
		error("page_nav selects")
	end)
	eq(selected[1], "card", "shows the main component")
	eq(Nav.size("d1"), 1, "one entry")
	eq(revealed[1], "card", "through lane 02's page navigation")
	-- without pages: select and fit the layer at most 100%
	Nav._set_page_nav(false)
	local fitted = nil
	Nav.api = function()
		return { zoom_to_node = function(id) fitted = id end, zoom_to_selection = function() error("not the max zoom") end }
	end
	src = { did = "d1" }
	Nav.go(src, "card/inner", "item", function(ids)
		selected = ids
	end)
	eq(Nav.size("d1"), 2, "two entries")
	Nav.back(src, function(ids)
		selected = ids
	end)
	eq(selected[1], "card/inner", "back to the nested instance")
	eq(fitted, "card/inner", "fitted, not zoomed to the maximum")
	Nav.back(src, function(ids)
		selected = ids
	end)
	eq(selected[1], "c1", "back to the first instance")
	eq(Nav.size("d1"), 0, "empty")
	eq(Nav.back(src, function() end), nil, "nothing more")
	local told = nil
	Nav.on_linked = function(id)
		told = id
	end
	ok(not Nav.go(src, "i", "ui:btn", function() error("must not select") end), "library component not selected")
	eq(told, "ui:btn", "told instead")
	eq(Nav.size("d1"), 0, "no entry for a library jump")
	for _ = 1, 40 do
		Nav.push("d1", { id = tostring(math.random()) })
	end
	eq(Nav.size("d1"), Nav.MAX, "capped")
	Nav.clear()
	Nav.service = nil
	Nav.api = nil
	Nav._set_page_nav(nil)
	-- outside Zeron there is no plugin service: nil, never an error (the tab
	-- once crashed calling a global `zeron.service()` that isn't there)
	local okc, s = pcall(Nav.svc)
	ok(okc and s == nil, "no service outside Zeron, no error")
end)

test("088 two Design tabs share the module: each jump uses its own tab", function()
	local Nav = require("../build/design-lab/tab/comp_nav")
	Nav.clear()
	Nav._set_page_nav(false)
	Nav.on_linked = nil
	local fit = {}
	local function canvas(tab)
		return function()
			return { zoom_to_node = function(id) table.insert(fit, tab .. ":" .. id) end }
		end
	end
	local a, b = { did = "dA" }, { did = "dB" }
	Nav.bind(a, canvas("A"))
	Nav.bind(b, canvas("B")) -- the second tab mounted after the first
	Nav.api = canvas("last") -- (the old window-wide fallback)
	-- a caller with no api of its own (the props header): the tab bound to its source
	Nav.go(a, "iA", "mA", function() end)
	Nav.go(b, "iB", "mB", function() end)
	eq(fit[1], "A:mA", "tab A's canvas for A")
	eq(fit[2], "B:mB", "tab B's canvas for B")
	-- an explicit api wins (the inspector passes its ctx.api)
	Nav.go(a, "iA2", "mA2", function() end, canvas("A2"))
	eq(fit[3], "A2:mA2", "explicit api")
	Nav.back(a, function() end, canvas("A2"))
	eq(fit[4], "A2:iA2", "back through the same tab")
	-- an unbound source falls back to Nav.api
	Nav.go({ did = "dC" }, "iC", "mC", function() end)
	eq(fit[5], "last:mC", "fallback")
	-- library mains: each tab's own handler, newest claim first, released on close
	local got = {}
	local relA = Nav.claim_linked(a, function(id, o) table.insert(got, "A:" .. id .. ":" .. tostring(o.source == a) .. ":" .. o.from) end)
	local relB = Nav.claim_linked(b, function(id, o) table.insert(got, "B:" .. id .. ":" .. tostring(o.source == b)) end)
	local seen = nil
	Nav.on_linked = function(id, o) seen = { id = id, o = o } end
	ok(not Nav.go(a, "ia", "ui:btn", function() error("no select") end), "A: not selected")
	ok(not Nav.go(b, "ib", "ui:btn", function() error("no select") end), "B: not selected")
	eq(got[1], "A:ui:btn:true:ia", "A's handler with its origin")
	eq(got[2], "B:ui:btn:true", "B's handler")
	relB() -- tab B closed
	Nav.go(a, "ia", "ui:btn", function() end)
	eq(got[3], "A:ui:btn:true:ia", "A unaffected by B closing")
	Nav.go(b, "ib", "ui:btn", function() end)
	eq(#got, 3, "B's released handler not called")
	eq(seen and seen.id, "ui:btn", "an unclaimed source reaches on_linked")
	eq(seen.o.source, b, "with the origin (backwards-compatible second argument)")
	eq(seen.o.from, "ib", "and the layer it left")
	-- two tabs on one Design: the newer claim, then the older once it closes
	local relA2 = Nav.claim_linked(a, function(id) table.insert(got, "A2:" .. id) end)
	Nav.go(a, "ia", "ui:x", function() end)
	eq(got[#got], "A2:ui:x", "newest tab on the Design")
	relA2()
	Nav.go(a, "ia", "ui:y", function() end)
	eq(got[#got], "A:ui:y:true:ia", "the older tab again")
	relA()
	-- lane 02 pushes one entry carrying its did
	Nav.clear()
	Nav.push({ did = "dA", id = "layer", page = "p1" })
	eq(Nav.size("dA"), 1, "page_nav's push form")
	Nav.push({ did = "dA", page = "p2" })
	eq(Nav.size("dA"), 1, "no layer to come back to: ignored")
	Nav.clear()
	Nav.api = nil
	Nav.on_linked = nil
	Nav._set_page_nav(nil)
end)

test("088 one Design in two tabs: one source, two editors, each its own", function()
	local Nav = require("../build/design-lab/tab/comp_nav")
	Nav.clear()
	Nav._set_page_nav(false)
	Nav.on_linked = nil
	local fit = {}
	local src = { did = "dS" } -- init.luau's one source for the Design
	local function editor(tab)
		return { source = src, api = function()
			return { zoom_to_node = function(id) table.insert(fit, tab .. ":" .. id) end }
		end }
	end
	local A, B = editor("A"), editor("B")
	local sel = function() end
	Nav.go(src, "i1", "m1", sel, A)
	Nav.go(src, "i2", "m2", sel, B)
	eq(fit[1], "A:m1", "A's canvas")
	eq(fit[2], "B:m2", "B's canvas")
	eq(Nav.depth(src, A), 1, "A's own stack")
	eq(Nav.depth(src, B), 1, "B's own stack")
	Nav.back(src, sel, A)
	eq(fit[3], "A:i1", "A back to A's instance, on A")
	eq(Nav.depth(src, B), 1, "B's stack untouched")
	-- library mains: each editor's claim, whatever the order or the source's claims
	local got = {}
	local relB = Nav.claim_linked(B, function(id, o) table.insert(got, "B:" .. id .. ":" .. tostring(o.editor == B)) end)
	local relA = Nav.claim_linked(A, function(id, o) table.insert(got, "A:" .. id .. ":" .. tostring(o.editor == A)) end)
	local relS = Nav.claim_linked(src, function(id) table.insert(got, "S:" .. id) end)
	Nav.go(src, "x", "ui:a", sel, B)
	Nav.go(src, "x", "ui:a", sel, A)
	eq(got[1], "B:ui:a:true", "B's own")
	eq(got[2], "A:ui:a:true", "A's own")
	Nav.go(src, "x", "ui:a", sel) -- no editor (an old caller): the Design's claim
	eq(got[3], "S:ui:a", "no editor: the source's claim")
	-- B closes: its stack and claim go, and late calls for B do nothing
	Nav.forget(B)
	ok(not Nav.is_open(B), "B forgotten")
	eq(Nav.depth(src, B), 0, "B's stack gone")
	local n = #fit
	Nav.go(src, "i9", "m9", sel, B)
	Nav.back(src, sel, B)
	eq(#fit, n, "nothing reaches a closed editor's canvas")
	local late = Nav.api_for(src, B)
	eq(late(), nil, "a closed editor's canvas getter answers nil (page_nav's waits give up)")
	Nav.go(src, "x", "ui:b", sel, A)
	eq(got[#got], "A:ui:b:true", "A unaffected")
	relA()
	Nav.go(src, "x", "ui:c", sel, A)
	eq(got[#got], "S:ui:c", "A released: the Design's claim")
	relS()
	relB()
	Nav.clear()
	Nav._set_page_nav(nil)
end)

-- ── the file format round trips ──────────────────────────────────────────────────────

local DESIGN_FILE = [==[
{
  "version": "2.26",
  "children": [
    { "type": "variants", "id": "button", "name": "Button", "reusable": { "size": ["small", "large"], "tone": ["primary", "ghost"] }, "children": [
      { "type": "frame", "id": "bsp", "reusable": { "size": "small", "tone": "primary" }, "width": 40, "height": 20 },
      { "type": "frame", "id": "blp", "reusable": { "size": "large", "tone": "primary" }, "width": 80, "height": 40 },
      { "type": "frame", "id": "bg", "reusable": { "tone": "ghost" }, "width": 60, "height": 30 }
    ] },
    { "type": "rectangle", "id": "dot", "reusable": true, "width": 8, "height": 8, "fill": "#FF00FF" },
    { "type": "text", "id": "tag", "reusable": true, "content": "Tag", "fontSize": 12 },
    { "type": "frame", "id": "card", "reusable": true, "layout": "vertical", "width": 200, "children": [
      { "type": "frame", "id": "body", "layout": "vertical", "slot": ["dot"], "children": [] }
    ] },
    { "type": "frame", "id": "screen", "layout": "vertical", "width": 400, "height": 400, "children": [
      { "type": "ref", "id": "r1", "ref": "button", "variant": { "size": "large" } },
      { "type": "ref", "id": "r2", "ref": "button", "variant": { "tone": "ghost", "size": "large" } },
      { "type": "ref", "id": "d1", "ref": "dot", "fill": "#00FF00" },
      { "type": "ref", "id": "t1", "ref": "tag", "content": "Hi" },
      { "type": "ref", "id": "c1", "ref": "card", "descendants": { "body": { "children": [
        { "type": "ref", "id": "fill1", "ref": "dot" },
        { "type": "text", "id": "fill2", "content": "slot text" }
      ] } } }
    ] }
  ]
}
]==]

local function stored(v)
	return J.decode(J.encode(v))
end

test("the file format: multi-axis variants import with axes and wildcards", function()
	local vu = stored((DesignFile.fromDesignFile(J.decode(DESIGN_FILE))))
	local box = find(vu.children, "button")
	eq(box.variantSet, "Button", "container set name")
	eq(#box.variantAxes, 2, "two axes")
	eq(box.variantAxes[1].name, "size", "axis")
	eq(box.variantAxes[1].values[1], "small", "default first")
	local bg = find(vu.children, "bg")
	ok(bg.variant.props.size == nil and bg.variant.props.tone == "ghost", "wildcard member keeps its missing axis")
	local reps = CompV.diagnose(vu)
	ok(reps.Button.ok, "set ok: " .. table.concat(CompV.lines(reps.Button, CompV.sets(vu).by.Button), "; "))
	eq(find(vu.children, "r2").ref, "bg", "ref picks the wildcard member as the reference editor does")
end)

test("the file format: shapes and text Components are not wrapped", function()
	local vu = stored((DesignFile.fromDesignFile(J.decode(DESIGN_FILE))))
	local dot = find(vu.children, "dot")
	eq(dot.type, "rectangle", "rectangle stays a rectangle")
	eq(dot.reusable, true, "reusable")
	ok(dot[SavedNames.KEY] == nil or dot[SavedNames.KEY].wrap == nil, "no wrapper")
	local d = { did = "x", version = 1, doc = vu }
	eq(drawn(d, "d1").fill, "#00FF00", "instance override")
	eq(drawn(d, "t1").content, "Hi", "text instance content")
	eq(drawn(d, "t1").type, "text", "text instance type")
end)

test("the file format: slot content stays a live override", function()
	local vu = stored((DesignFile.fromDesignFile(J.decode(DESIGN_FILE))))
	local c1 = find(vu.children, "c1")
	eq(c1.type, "instance", "c1 is an instance")
	local o = c1.descendants and c1.descendants.body
	ok(type(o) == "table" and o.type == nil and type(o.children) == "table", "children override, not a replaced frame")
	eq(#o.children, 2, "two slot children")
	local d = { did = "x", version = 1, doc = vu }
	local slot = drawn(d, "c1/body")
	eq(#slot.children, 2, "drawn in the slot")
	eq(slot.children[1].__inst, "dot", "slot child Instance")
	eq(slot.layout, "vertical", "slot frame props from the Component")
	eq(#problems(d), 0, "no problems: " .. J.encode(problems(d)))
end)

test("the file format: unchanged round trip", function()
	local src = J.decode(DESIGN_FILE)
	local vu = stored((DesignFile.fromDesignFile(J.decode(DESIGN_FILE))))
	local back = stored((DesignFile.toDesignFile(vu)))
	local function same(a, b, path)
		if type(a) ~= type(b) then
			error(`{path}: {J.encode(a)} vs {J.encode(b)}`)
		end
		if type(a) == "table" then
			for k, v in a do
				same(v, b[k], path .. "." .. tostring(k))
			end
			for k, v in b do
				if a[k] == nil then
					error(`{path}.{tostring(k)} added: {J.encode(v)}`)
				end
			end
		elseif a ~= b then
			error(`{path}: {tostring(a)} vs {tostring(b)}`)
		end
	end
	same(src, back, "")
end)

test("the file format: edits in the Lab go back as the reference editor variants, refs and slots", function()
	local vu = stored((DesignFile.fromDesignFile(J.decode(DESIGN_FILE))))
	local d = { did = "x", version = 1, doc = vu }
	run(d, { { op = "variantEdit", set = "Button", action = "renameValue", axis = "size", from = "large", to = "xl" } })
	run(d, { { op = "update", id = "r1", props = { props = { tone = "ghost" } } } })
	run(d, { { op = "slot", id = "c1/body", action = "insert", nodes = { { type = "instance", ref = "dot", name = "Third" } } } })
	local back = stored((DesignFile.toDesignFile(stored(d.doc))))
	local button = find(back.children, "button")
	eq(button.type, "variants", "variants node")
	ok(table.find(button.reusable.size, "xl") and not table.find(button.reusable.size, "large"), "axis values renamed: " .. J.encode(button.reusable))
	eq(find(back.children, "blp").reusable.size, "xl", "member value renamed")
	local r1 = find(back.children, "r1")
	eq(r1.ref, "button", "switched ref points at the variants node")
	eq(r1.variant.tone, "ghost", "with the variant")
	local c1 = find(back.children, "c1")
	local kids = c1.descendants.body.children
	eq(#kids, 3, "slot content back as the reference editor children")
	eq(kids[3].type, "ref", "new child is a ref")
	eq(kids[3].ref, "dot", "to dot")
	-- and it reads again the same way
	local again = stored((DesignFile.fromDesignFile(back)))
	eq(#find(again.children, "c1").descendants.body.children, 3, "re-import keeps the slot content")
end)

test("the file format: a set made in the Lab exports as a variants node", function()
	local d = design({
		{ id = "a", type = "frame", name = "Size=S", reusable = true, width = 10, height = 10 },
		{ id = "b", type = "frame", name = "Size=L", reusable = true, width = 20, height = 20 },
		{ id = "i", type = "instance", ref = "a" },
	})
	local made = run(d, { { op = "combineVariants", ids = { "a", "b" } } })
	run(d, { { op = "update", id = "i", props = { props = { Size = "L" } } } })
	local back = stored((DesignFile.toDesignFile(stored(d.doc))))
	local box = find(back.children, made[1])
	eq(box.type, "variants", "variants node")
	eq(box.reusable.Size[1], "S", "axes from member names")
	eq(find(back.children, "b").reusable.Size, "L", "member axes")
	local ref = find(back.children, "i")
	eq(ref.ref, made[1], "ref to the set")
	eq(ref.variant.Size, "L", "variant")
	ok(box.variantSet == nil and box.variantAxes == nil, "no Lab keys in the file format")
end)

-- ── agent calls ──────────────────────────────────────────────────────────

test("agent: SwapComponent, FillSlot, ClearSlot, CombineVariants, EditVariants, VariantReport", function()
	local d = design(card_doc())
	local draft = Edit.draft(d)
	local env, made = {}, {}
	local function api(_, f)
		return f
	end
	local function id_of(x)
		return if type(x) == "table" then x.id else x
	end
	CompOps.agent(env, api, draft, id_of, function(id)
		table.insert(made, id)
		return id
	end)
	local ids = env.FillSlot("c1/body", { type = "instance", ref = "item" }, { replace = true })
	eq(#ids, 1, "filled")
	eq(#draft:resolved_find("c1/body").children, 1, "replace dropped the default content")
	env.ClearSlot("c1/body")
	eq(draft:resolved_find("c1/body").children[1].id, "c1/ph", "cleared")
	local set = env.CombineVariants({ "item", "other" }, "Rows")
	ok(type(set) == "string", "container id")
	env.EditVariants("Rows", { action = "renameProperty", from = "Property 1", to = "Kind" })
	local rep = env.VariantReport("Rows")
	ok(rep.Rows and rep.Rows.ok, "report ok")
	env.SwapComponent("c1", "item")
	eq(find(d.doc.children, "c1").ref, "item", "swapped")
end)

print(`components: {passed} passed, {failures} failed`)
if failures > 0 then
	error("failures", 0)
end
