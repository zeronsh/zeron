--!nonstrict
-- Lane 08 layout: engine/layout.luau after parity/p08_shapes_layout.py.
-- "Include stroke in layout" (layoutIncludeStroke) and the flex edge cases
-- of audit 055-060: directions, fixed / hug / fill, absolute children, gap,
-- four-side padding, start / center / end / space between / space around.
-- Args: "patched" <layout source> "plain" <unpatched layout source>.
-- Run through python3 -B design-lab/tests/p08_patch_test.py.

local args = { ... }
local SRC = {}
for i = 1, #args, 2 do
	SRC[args[i]] = args[i + 1]
end

local TextStub = {
	style = function()
		return {}
	end,
	measure = function()
		return 10, 10
	end,
}
local function load(src)
	local f, err = loadstring(src, "layout")
	assert(f, err)
	setfenv(f, setmetatable({ require = function()
		return TextStub
	end }, { __index = getfenv(1) }))
	return f()
end
local Layout = load(SRC.patched)
local Plain = load(SRC.plain)

local passed, failed = 0, 0
local function check(name, cond, detail)
	if cond then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. (if detail then ": " .. tostring(detail) else ""))
	end
end
local function deep(v)
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		if type(k) ~= "string" or string.sub(k, 1, 2) ~= "__" then
			o[k] = deep(x)
		end
	end
	return o
end
local function run(tree, L)
	local t = deep(tree)
	;(L or Layout).run({ t })
	local by = {}
	local function walk(n)
		by[n.id] = n.__box
		for _, c in n.children or {} do
			walk(c)
		end
	end
	walk(t)
	return by
end
local function box(b)
	return if b then `{b.x},{b.y} {b.w}x{b.h}` else "nil"
end
local function is(b, x, y, w, h)
	return b ~= nil and math.abs(b.x - x) < 1e-6 and math.abs(b.y - y) < 1e-6 and math.abs(b.w - w) < 1e-6 and math.abs(b.h - h) < 1e-6
end
local function stroke(t, align)
	return { fill = "#000000", thickness = t, align = align }
end
local function rect(id, w, h, extra)
	local r = { id = id, type = "rectangle", width = w, height = h }
	for k, v in extra or {} do
		r[k] = v
	end
	return r
end

-- Include stroke in layout ---------------------------------------------------------

do
	local base = { id = "f", type = "frame", x = 0, y = 0, layout = "horizontal", padding = 10, gap = 10, children = {
		rect("a", 20, 20, { stroke = stroke(4, "outside") }),
		rect("b", 20, 20, { stroke = stroke(4, "outside") }),
	} }
	local off = run(base)
	check("off: hug ignores strokes", is(off.f, 0, 0, 70, 40), box(off.f))
	check("off: b after a and the gap", is(off.b, 40, 10, 20, 20), box(off.b))
	local on = deep(base)
	on.layoutIncludeStroke = true
	local r = run(on)
	check("on: outside strokes take room", is(r.f, 0, 0, 86, 48), box(r.f))
	check("on: a moves past its stroke", is(r.a, 14, 14, 20, 20), box(r.a))
	check("on: b after a's stroke, the gap and its own", is(r.b, 52, 14, 20, 20), box(r.b))

	-- the frame's own inside stroke pads it
	local own = { id = "f", type = "frame", layout = "vertical", layoutIncludeStroke = true, stroke = stroke(3, "inside"), children = { rect("a", 10, 10) } }
	local o = run(own)
	check("frame's inside stroke pads", is(o.f, 0, 0, 16, 16) and is(o.a, 3, 3, 10, 10), box(o.f) .. " " .. box(o.a))
	own.stroke = stroke(3, "outside")
	o = run(own)
	check("frame's outside stroke doesn't pad", is(o.f, 0, 0, 10, 10), box(o.f))
	own.stroke = stroke(4, "center")
	o = run(own)
	check("frame's centre stroke pads half", is(o.f, 0, 0, 14, 14) and is(o.a, 2, 2, 10, 10), box(o.f))
	own.stroke = { fill = "#000000", thickness = { top = 1, right = 2, bottom = 3, left = 4 }, align = "inside" }
	o = run(own)
	check("per-side thickness", is(o.f, 0, 0, 16, 14) and is(o.a, 4, 1, 10, 10), box(o.f) .. " " .. box(o.a))
	own.stroke = { thickness = 5, align = "inside" }
	o = run(own)
	check("a stroke without paint takes no room", is(o.f, 0, 0, 10, 10), box(o.f))
	own.stroke = { fill = {}, thickness = 5 }
	o = run(own)
	check("an empty paint list takes no room", is(o.f, 0, 0, 10, 10), box(o.f))
	own.stroke = { fill = "#000" }
	o = run(own)
	check("a stroke without thickness is 1 inside", is(o.f, 0, 0, 12, 12), box(o.f))

	-- children's centre strokes: half outside
	local centre = { id = "f", type = "frame", layout = "horizontal", layoutIncludeStroke = true, children = {
		rect("a", 10, 10, { stroke = stroke(2, "center") }), rect("b", 10, 10, { stroke = stroke(2, "inside") }) } }
	local c = run(centre)
	check("centre strokes count half, inside none", is(c.f, 0, 0, 22, 12) and is(c.a, 1, 1, 10, 10) and is(c.b, 12, 0, 10, 10), box(c.f) .. " " .. box(c.a) .. " " .. box(c.b))

	-- fill shares exclude strokes
	local fill = { id = "f", type = "frame", layout = "horizontal", layoutIncludeStroke = true, width = 200, height = 100, children = {
		rect("a", 50, 20, { stroke = stroke(5, "outside") }),
		rect("b", "fill_container", "fill_container", { stroke = stroke(5, "outside") }),
	} }
	local fr = run(fill)
	check("fill share after strokes", is(fr.b, 65, 5, 130, 90), box(fr.b))
	check("fixed child placed past its stroke", is(fr.a, 5, 5, 50, 20), box(fr.a))

	-- alignment counts the stroke on the cross axis
	local al = { id = "f", type = "frame", layout = "horizontal", layoutIncludeStroke = true, width = 100, height = 100, alignItems = "center", justifyContent = "end", children = {
		rect("a", 20, 20, { stroke = stroke(10, "outside") }) } }
	local ar = run(al)
	check("centred and end-aligned with the stroke", is(ar.a, 70, 40, 20, 20), box(ar.a))
	al.justifyContent = "space_between"
	al.children[2] = rect("b", 20, 20, { stroke = stroke(10, "outside") })
	ar = run(al)
	check("space between keeps strokes inside", is(ar.a, 10, 40, 20, 20) and is(ar.b, 70, 40, 20, 20), box(ar.a) .. " " .. box(ar.b))

	-- absolute children are untouched, freeform frames ignore the flag
	local abs = deep(base)
	abs.layoutIncludeStroke = true
	abs.children[3] = rect("c", 5, 5, { absolute = true, x = 1, y = 2, stroke = stroke(9, "outside") })
	local ab = run(abs)
	check("absolute child keeps its place", is(ab.c, 1, 2, 5, 5) and is(ab.f, 0, 0, 86, 48), box(ab.c) .. " " .. box(ab.f))
	local free = { id = "f", type = "frame", layout = "none", layoutIncludeStroke = true, stroke = stroke(5, "inside"), children = { rect("a", 10, 10, { x = 0, y = 0, stroke = stroke(4, "outside") }) } }
	local fz = run(free)
	check("freeform ignores the flag", is(fz.f, 0, 0, 10, 10) and is(fz.a, 0, 0, 10, 10), box(fz.f))

	-- nested: an inner hug frame with its own stroke in an including parent
	local nested = { id = "p", type = "frame", layout = "vertical", layoutIncludeStroke = true, gap = 0, children = {
		{ id = "q", type = "frame", layout = "horizontal", stroke = stroke(2, "outside"), children = { rect("a", 10, 10) } },
		rect("b", 10, 10),
	} }
	local nr = run(nested)
	check("nested hug frame's outside stroke", is(nr.q, 2, 2, 10, 10) and is(nr.b, 0, 14, 10, 10) and is(nr.p, 0, 0, 14, 24), box(nr.q) .. " " .. box(nr.b) .. " " .. box(nr.p))
end

-- Unchanged without the flag (055-058 edge cases) --------------------------------------

do
	local trees = {
		{ id = "f", type = "frame", layout = "vertical", padding = { 4, 8 }, gap = 6, alignItems = "end", children = {
			rect("a", 30, 10, { stroke = stroke(3, "outside") }), rect("b", "fill_container", 12), rect("c", 10, "fill_container") } },
		{ id = "f", type = "frame", layout = "horizontal", width = 300, height = 80, padding = { 1, 2, 3, 4 }, justifyContent = "space_around", children = {
			rect("a", 30, 10), rect("b", 40, 20), { id = "g", type = "frame", layout = "vertical", children = { rect("c", 5, 5) } } } },
		{ id = "f", type = "frame", layout = "horizontal", width = 50, justifyContent = "space_around", children = { rect("a", 40, 10), rect("b", 40, 10) } },
		{ id = "f", type = "frame", layout = "horizontal", width = 50, justifyContent = "space_between", children = { rect("a", 10, 10) } },
		{ id = "f", type = "frame", layout = "horizontal", width = 100, justifyContent = "center", gap = 5, children = { rect("a", 10, 10), rect("b", "fill_container", 10), rect("c", "fill_container", 10) } },
		{ id = "f", type = "frame", layout = "vertical", height = 40, justifyContent = "end", children = { rect("a", 10, 10, { absolute = true, x = 3, y = 4 }), rect("b", 10, 10) } },
		{ id = "f", type = "frame", layout = "horizontal", children = { rect("a", "fill_container", "fill_container") } },
		{ id = "f", type = "frame", layout = "none", width = 100, height = 100, children = { rect("a", "fill_container", 10, { x = 20 }) } },
	}
	for k, t in trees do
		local a, b = run(t), run(t, Plain)
		local same = true
		local why = ""
		for id, bb in b do
			if box(a[id]) ~= box(bb) then
				same = false
				why = `{id}: {box(a[id])} vs {box(bb)}`
			end
		end
		check(`tree {k} lays out as before without the flag`, same, why)
	end
	-- the edge cases themselves
	local r = run(trees[3])
	check("space around overflow centres", is(r.a, -15, 0, 40, 10) and is(r.b, 25, 0, 40, 10), box(r.a) .. " " .. box(r.b))
	r = run(trees[4])
	check("space between with one child starts", is(r.a, 0, 0, 10, 10), box(r.a))
	r = run(trees[5])
	check("fills split what's left", is(r.b, 15, 0, 40, 10) and is(r.c, 60, 0, 40, 10), box(r.b) .. " " .. box(r.c))
	r = run(trees[6])
	check("absolute child out of the flow", is(r.a, 3, 4, 10, 10) and is(r.b, 0, 30, 10, 10), box(r.a) .. " " .. box(r.b))
	local pad = run({ id = "f", type = "frame", layout = "vertical", padding = { 1, 2, 3, 4 }, children = { rect("a", 10, 10) } })
	check("padding top right bottom left", is(pad.f, 0, 0, 16, 14) and is(pad.a, 4, 1, 10, 10), box(pad.f) .. " " .. box(pad.a))
	local pair = run({ id = "f", type = "frame", layout = "vertical", padding = { 5, 7 }, children = { rect("a", 10, 10) } })
	check("paired padding (vertical, horizontal)", is(pair.f, 0, 0, 24, 20) and is(pair.a, 7, 5, 10, 10), box(pair.f))
end

print(`p08 layout: {passed} passed, {failed} failed`)
if failed > 0 then
	error("p08 layout test failed")
end
