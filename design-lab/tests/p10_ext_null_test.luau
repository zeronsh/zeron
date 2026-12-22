--!nonstrict
-- Lane 10's window extension (overlay/tab/ext/p10_compositor.luau) with the
-- service's replies as the window gets them: deep-frozen, JSON nulls as
-- userdata (an unset fill, null metadata, a null inside a list). ui.state
-- refuses userdata (zgx withdraws the plugin), so the inspector keeps only a
-- plain summary. Selection changes repeatedly, with edits in between.
--
--   python3 -B design-lab/tests/p10_ext_null_test.py
-- (stages the extension, engine/composite.luau and a stub tab/pointer.luau
-- under $DEVTMP and runs this with the Luau CLI)
local Stub = require("./tab/pointer")
local ui = Stub.ui
local Ext = require("./tab/ext/p10_compositor")
local NULL = Stub.NULL

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

local function deep_freeze(t)
	for _, v in t do
		if type(v) == "table" and not table.isfrozen(v) then
			deep_freeze(v)
		end
	end
	return table.freeze(t)
end

local NODES = {
	r = deep_freeze({ id = "r", type = "rectangle", metadata = NULL, mask = NULL,
		fill = { { type = "color", color = "#FF0000", blendMode = NULL }, NULL, { type = "image", url = NULL, blendMode = "multiply" } },
		effect = { { type = "shadow", shadowType = "inner", blendMode = "screen", offset = { x = NULL, y = 2 }, color = NULL }, NULL,
			{ type = "shadow", blendMode = NULL } } }),
	p = deep_freeze({ id = "p", type = "path", fill = NULL, effect = NULL, metadata = NULL, mask = true }),
	f = deep_freeze({ id = "f", type = "frame", fill = "#FFFFFF", effect = { NULL }, metadata = { a = NULL } }),
	e = deep_freeze({ id = "e", type = "ellipse", fill = { NULL }, effect = { { type = "blur", radius = NULL } } }),
	t = deep_freeze({ id = "t", type = "text", fill = NULL, content = "Hi", metadata = NULL }),
}

local edits = {}
local cur = { "r" }
local roots = ui.use_state(0) -- (a document version the inspector re-reads on)
local ctx = {
	source = {
		roots = roots,
		node = function(id, done)
			local n = NODES[id]
			done(if n then table.freeze({ node = n, meta = NULL }) else nil)
		end,
	},
	edit = function(ops, label)
		table.insert(edits, { ops = ops, label = label })
	end,
	selection = function()
		return cur
	end,
	toast = function() end,
	L = setmetatable({}, { __index = function()
		return "#808080"
	end }),
	Look = { UI = "ui" },
	Kit = Stub.Kit,
}

-- Builds the inspector for each selection in turn, twice, with an edit (a
-- new document version) in between, and records every state value.
local order = { "r", "p", "f", "e", "t", "r", "p", "r", "f", "missing", "r" }
local trees = {}
for round, id in order do
	cur = { id }
	local tree = Ext.inspector(ctx, cur)
	local ok, err = pcall(Stub.build, tree)
	check(ok, `inspector({id}) builds: {err}`)
	if round == 5 then
		roots:set(1)
		local ok2, err2 = pcall(Stub.rerender)
		check(ok2, `re-read after a document change: {err2}`)
	end
	trees[id] = tree
end
check(#Stub.refused == 0, "no state took userdata or a frozen table: " .. table.concat(Stub.refused, "; "))

-- What the inspector shows for the frozen, null-holding rectangle.
cur = { "r" }
local s = Ext.summary(NODES.r)
check(s.type == "rectangle" and s.mask == false, "summary: type and mask")
check(#s.fills == 2 and s.fills[1] == "Normal" and s.fills[2] == "Multiply", "summary: two paints (the null left out), their blend labels")
check(#s.shadows == 2 and s.shadows[1].k == 1 and s.shadows[1].inner and s.shadows[1].label == "Screen" and s.shadows[2].k == 3, "summary: shadows keep their place in the effect list")
check(Ext.summary(NODES.p).mask == true and #Ext.summary(NODES.p).fills == 0, "summary: null fill, mask on")

-- Edits from the window over the frozen reply: nothing raises, the list keeps its nulls in place.
Stub.click(Ext.inspector(ctx, { "r" }), "Multiply", 1)
local e1 = edits[#edits]
check(e1 and e1.label == "Blend mode" and e1.ops[1].props.fill[1].blendMode == "multiply", "fill 1 blend set over a frozen reply")
Stub.click(Ext.inspector(ctx, { "r" }), "Darken", 3) -- (fills 1 and 2, then shadow 1, an inner shadow)
local e2 = edits[#edits]
local eff = e2 and e2.ops[1].props.effect
check(e2 and e2.label == "Shadow blend mode" and eff[1].blendMode == "darken" and eff[2] == NULL and eff[3].type == "shadow", "shadow blend set, the null kept in its place")
local actions = {}
Ext.actions(ctx, function(a)
	actions[a.label] = a
end)
for _, id in { "r", "p", "f", "e", "t" } do
	cur = { id }
	for _, label in { "Use as mask", "Add inner shadow", "Add layer blur", "Fill blend mode Screen" } do
		local ok, err = pcall(actions[label].run)
		check(ok, `{label} on {id}: {err}`)
	end
end
check(#Stub.refused == 0, "still no state took userdata")

print(`{passed} passed, {failed} failed`)
if failed > 0 then
	error("p10 extension null test failed")
end
