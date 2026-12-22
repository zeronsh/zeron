--!nonstrict
-- Lane 11: the editor extension (overlay/tab/ext/p11_paints.luau) against a
-- stand-in Design source. Run: luau tests/p11_ext_test.luau
local Clip = require("../overlay/tab/paint_clipboard")
local Handles = require("../overlay/tab/paint_handles")
local Ext = require("../overlay/tab/ext/p11_paints")

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

local states = {}
local timers = {}
local fake = {
	state = function(name, init)
		if not states[name] then
			local v = init
			states[name] = { get = function() return v end, peek = function() return v end, set = function(_, x) v = x end }
		end
		return states[name]
	end,
	after = function(_ms, f)
		table.insert(timers, f)
	end,
}
Clip.use_ui(fake)
Handles.use_ui(fake)

-- Two Designs' layers and variables.
local nodes = {
	a = { type = "rectangle", fill = { "$brand", "#FF000080" }, stroke = { fill = "#000000", thickness = 2, align = "inside" }, effect = { { type = "shadow", shadowType = "outer", offset = { x = 0, y = 2 }, blur = 4, spread = 0, color = "#00000040" } } },
	b = { type = "frame", fill = "#FFFFFF" },
	c = { type = "instance" },
	t = { type = "text", fill = "#000000" },
}
local resolved = { c = { fill = "#00FF00", effect = nil } }
local tokens = { brand = { type = "color", value = "#3355FF" } }
local edits, toasts = {}, {}
local answer_tokens = true
local ctx
ctx = {
	source = {
		did = "d1",
		node = function(id, done)
			local n = nodes[id]
			done(if n then { node = n, resolved = resolved[id] } else nil)
		end,
		tokens = function(done)
			if answer_tokens then
				done({ tokens = tokens })
			end
		end,
	},
	edit = function(ops, label)
		table.insert(edits, { ops = ops, label = label })
	end,
	sel = { "a" },
	selection = function()
		return ctx.sel
	end,
	toast = function(title, body)
		table.insert(toasts, { title = title, body = body })
	end,
}

check(Ext.id == "11-gradients", "id")

-- palette rows
local acts = {}
Ext.actions(ctx, function(a)
	table.insert(acts, a)
end)
local by = {}
for _, a in acts do
	by[a.label] = a
	assert(a.section == "Paint", "Paint section")
end
check(#acts == 8, "eight Paint rows")
check(by["Copy paints and effects"].keys[1] == "Ctrl" and by["Copy paints and effects"].keys[2] == "Alt" and by["Paste paints and effects"].keys[3] == "V", "Ctrl Alt C and V shown")
check(by["Paste fills"].why() == "No fills copied", "paste waits for a copy")

-- copy all from a
by["Copy paints and effects"].run()
local held = Clip.held()
check(held and #held.fill == 2 and held.stroke.thickness == 2 and #held.effect == 1, "copied all three")
check(toasts[#toasts].title == "Copied 2 fills, stroke, 1 effect", "said what was copied")
check(by["Paste fills"].why() == nil, "paste is ready")

-- paste onto b and the instance c (inherits its fill), in a Design without brand
tokens = {}
ctx.sel = { "b", "c" }
by["Paste paints and effects"].run()
local e = edits[#edits]
check(e and e.label == "Paste paints and effects" and #e.ops == 2, "one undo step for both layers")
local ob, oc = e.ops[1], e.ops[2]
check(ob.id == "b" and ob.props.fill[1] == "#FFFFFF" and ob.props.fill[2] == "#3355FF" and ob.props.fill[3] == "#FF000080", "fills added; the missing variable became its value")
check(oc.id == "c" and oc.props.fill[1] == "#00FF00" and #oc.props.fill == 3, "an instance keeps its component's fill under the pasted ones")
check(ob.props.stroke.thickness == 2 and #ob.props.effect == 1, "stroke and effect pasted")
check(toasts[#toasts].body == "1 variable this Design lacks became its value", "said a variable was replaced")

-- only effects, by key; the text layer gets no stroke
ctx.sel = { "t" }
check(Ext.key(ctx, { key = "v", cmd = true, alt = true }) == true, "Ctrl Alt V is taken")
local et = edits[#edits]
check(et.ops[1].id == "t" and et.ops[1].props.stroke == nil and #et.ops[1].props.fill == 3, "text: fills and effects, no stroke")
check(Ext.key(ctx, { key = "v", cmd = true }) == false, "Ctrl V is left to the canvas")
check(Ext.key(ctx, { key = "c", cmd = true, alt = true, editing = true }) == false, "typing is left alone")

-- nothing to copy; nothing selected
ctx.sel = { "b" }
nodes.b = { type = "frame" }
Ext.copy(ctx, "effect")
check(toasts[#toasts].title == "No effects to copy", "no effects to copy")
ctx.sel = {}
Ext.copy(ctx, "fill")
check(toasts[#toasts].title == "Select a layer to copy from", "nothing selected")
check(by["Copy fills"].why() == "Nothing selected", "rows say so")

-- tokens that never answer: the paste still happens after the wait
answer_tokens = false
ctx.sel = { "b" }
local n0 = #edits
Ext.paste(ctx, "fill")
check(#edits == n0, "waiting for the variables")
for _, f in timers do
	f()
end
check(#edits == n0 + 1 and edits[#edits].label == "Paste fills", "then pastes without them")

-- context menu rows
local rows = {}
Ext.context_menu(ctx, { "b" }, function(label, shortcut, fn, o)
	table.insert(rows, { label = label, shortcut = shortcut, disabled = o and o.disabled })
end, function() end)
check(#rows == 2 and rows[1].shortcut == "Ctrl Alt C" and rows[2].label == "Paste paints and effects" and not rows[2].disabled, "right-click rows")
local none = {}
Ext.context_menu(ctx, {}, function(label)
	table.insert(none, label)
end, function() end)
check(#none == 0, "none on the empty canvas")

-- Delete reaches the handles (a picked stop)
local committed
Handles.open({ ids = { "a" }, slot = "paint-fill-1" }, { type = "gradient", gradientType = "linear", colors = { { color = "#000", position = 0 }, { color = "#888", position = 0.5 }, { color = "#fff", position = 1 } } }, function(v)
	return v
end, function(np, live)
	committed = { np = np, live = live }
end)
Handles.select_stop(2)
check(Ext.key(ctx, { key = "Backspace" }) == true and committed and #committed.np.colors == 2, "Backspace removes the picked stop")

print(`lane 11 extension: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures")
end
