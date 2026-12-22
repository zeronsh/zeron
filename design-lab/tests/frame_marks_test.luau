--!nonstrict
-- tab/frame_marks.luau on a fake canvas: only rectangles, lines and text (no
-- path, so no curve, ellipse or dash), drawn in Canvas units the same at any
-- pan, scaled by 1/zoom; the badge sits above the frame, right of the
-- Screen's name and left of the working dots, its text inside it, centred by
-- its measured height; long chat names are cut. Run from the repo root:
--   luau design-lab/tests/frame_marks_test.luau -a "$(python3 -B design-lab/frame_patch.py --module)"

local SRC = ...
assert(type(SRC) == "string" and #SRC > 0, "pass frame_marks.luau's source after -a")
local M = (loadstring(SRC, "frame_marks") :: any)()

local function fake()
	local c = { calls = {} }
	local function rec(kind)
		return function(self, ...)
			table.insert(self.calls, { kind = kind, args = { ... } })
		end
	end
	c.rect = rec("rect")
	c.line = rec("line")
	c.text = rec("text")
	c.fill = rec("fill")
	c.stroke = rec("stroke")
	c.clip = rec("clip")
	function c:measure_text(text, opts)
		return (utf8.len(text) or #text) * opts.size * 0.55, opts.size * 1.25
	end
	return c
end

local function ident(x, y)
	return { a = 1, b = 0, c = 0, d = 1, e = x, f = y }
end
local function apply(m, x, y)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
local LOOK = {
	name = "#888888", name_hover = "#AAAAAA", accent = "#0D99FF", accent_fg = "#0D99FF",
	component = "#9747FF", agent = "#F2994A", agent_text = "#F2994A", agent_soft = "#F2994A22",
	on_accent = "#FFFFFF",
}

local function index(frame_w, wip, turned)
	local m = ident(100, 200)
	if turned then
		local cs, sn = math.cos(0.3), math.sin(0.3)
		m = { a = cs, b = sn, c = -sn, d = cs, e = 100, f = 200 }
	end
	local it = { t = "frame", name = "Day Trip / Desktop", wip = wip, by = "chat1", box = { w = frame_w, h = 400 } }
	return {
		kids = { [""] = { "f1" } },
		by = { f1 = { it = it, bounds = { 100, 200, frame_w, 400 }, m = m, parent = "" } },
	}
end

local function opts(i, zoom, who)
	return {
		zoom = zoom, ix = i, wip_ids = { "f1" }, sel = {}, hover = nil, look = LOOK, font = "Inter",
		apply = apply, upright = nil,
		who = function()
			return who
		end,
	}
end

local function badge_of(c)
	for _, k in c.calls do
		if k.kind == "rect" and k.args[5] == LOOK.agent and k.args[6] then
			return k.args
		end
	end
	return nil
end
local function texts(c)
	local out = {}
	for _, k in c.calls do
		if k.kind == "text" then
			table.insert(out, k)
		end
	end
	return out
end

local passed = 0
local function test(name, f)
	f()
	passed += 1
	print("ok " .. name)
end

test("no paths: no curve, ellipse or dash to raster", function()
	for _, turned in { false, true } do
		local c = fake()
		M.draw(c, opts(index(1400, true, turned), 1, "Design Simple Website Request"))
		for _, k in c.calls do
			assert(k.kind ~= "fill" and k.kind ~= "stroke" and k.kind ~= "clip", "drew a path: " .. k.kind)
		end
		assert(#c.calls > 8)
	end
end)

test("turned outline is four lines", function()
	local c = fake()
	M.draw(c, opts(index(800, true, true), 1, nil))
	local lines = 0
	for _, k in c.calls do
		if k.kind == "line" and k.args[5] == LOOK.agent and k.args[6] == 1.5 then
			lines += 1
		end
	end
	assert(lines == 4, `expected 4 outline lines, got {lines}`)
end)

test("upright outline lies on the frame's edges", function()
	local c = fake()
	M.draw(c, opts(index(1400, true), 1, nil))
	local found = 0
	for _, k in c.calls do
		local a = k.args
		if k.kind == "rect" and a[5] == LOOK.agent and not a[6] then
			found += 1
			-- every strip touches the frame's box (100,200)-(1500,600), centred on an edge
			local cx, cy = a[1] + a[3] / 2, a[2] + a[4] / 2
			local on_x = math.abs(cx - 100) < 1 or math.abs(cx - 1500) < 1 or (cx > 99 and cx < 1501)
			local on_y = math.abs(cy - 200) < 1 or math.abs(cy - 600) < 1 or (cy > 199 and cy < 601)
			assert(on_x and on_y, "strip off the frame")
			assert(math.min(a[3], a[4]) <= 1.5 + 1e-9, "strip too thick")
		end
	end
	assert(found == 4, `expected 4 strips, got {found}`)
end)

test("badge: above the frame, before the dots, after the title, text inside", function()
	local c = fake()
	local o = opts(index(1400, true), 1, "Design Simple Website Request")
	M.draw(c, o)
	local b = badge_of(c)
	assert(b, "no badge")
	local left, top, w, h = b[1], b[2], b[3], b[4]
	assert(h == M.BADGE_H)
	assert(math.abs(top + h - (200 - M.GAP)) < 1e-9, "badge bottom not GAP above the frame")
	assert(left + w <= 100 + 1400 - M.DOTS_W - M.GAP + 1e-9, "badge under the working dots")
	local ts = texts(c)
	local title, label = ts[1], ts[2]
	assert(title.args[1] == "Day Trip / Desktop")
	local tw = c:measure_text(title.args[1], title.args[4])
	assert(left >= title.args[2] + tw + M.TITLE_GAP - 1e-9, "badge over the Screen's name")
	assert(label.args[1] == "Design Simple Website Request · In progress", label.args[1])
	local lo = label.args[4]
	assert(lo.baseline == "top" and lo.align == nil, "label placed by its top")
	local lw, lh = c:measure_text(label.args[1], lo)
	assert(label.args[2] >= left and label.args[2] + lw <= left + w + 1e-9, "label out of the badge sideways")
	assert(math.abs((label.args[3] + lh / 2) - (top + h / 2)) < 1e-9, "label not centred in the badge")
end)

test("long chat names are cut, then In progress alone, then the glyph", function()
	local long = string.rep("Design Simple Website Request ", 6)
	local c = fake()
	M.draw(c, opts(index(900, true), 1, long))
	local label = texts(c)[2]
	assert(label and string.find(label.args[1], "… · In progress$"), label and label.args[1])
	local b = badge_of(c)
	assert(b[1] >= 100, "badge left of the frame")

	c = fake()
	M.draw(c, opts(index(300, true), 1, long))
	label = texts(c)[2]
	assert(label and label.args[1] == "In progress", label and label.args[1])

	c = fake()
	M.draw(c, opts(index(250, true), 1, long))
	assert(#texts(c) == 1, "no room: glyph only")
	assert(badge_of(c), "glyph badge kept")
end)

test("cut keeps whole characters", function()
	local function measure(s)
		return utf8.len(s) or error("invalid UTF-8: " .. s)
	end
	assert(M.cut("héllo wörld", 6, measure) == "héllo…")
	assert(M.cut("abc", 3, measure) == "abc")
	assert(M.cut("abcdef", 1, measure) == nil)
end)

test("zoom: Canvas units scale by 1/zoom, no pan input at all", function()
	local c1, c2 = fake(), fake()
	M.draw(c1, opts(index(1400, true), 1, "Chat"))
	M.draw(c2, opts(index(1400, true), 2, "Chat"))
	local b1, b2 = badge_of(c1), badge_of(c2)
	assert(math.abs(b2[4] - b1[4] / 2) < 1e-9, "badge height not halved at zoom 2")
	assert(math.abs(texts(c2)[2].args[4].size - 6) < 1e-9)
	-- the same drawing for the same inputs: nothing depends on the view's x, y
	local c3 = fake()
	M.draw(c3, opts(index(1400, true), 1, "Chat"))
	assert(#c3.calls == #c1.calls)
	for k, call in c1.calls do
		for j, a in call.args do
			if type(a) == "number" then
				assert(a == c3.calls[k].args[j])
			end
		end
	end
end)

test("not at work: title only, no outline or badge", function()
	local c = fake()
	local o = opts(index(1400, false), 1, "Chat")
	M.draw(c, o)
	assert(badge_of(c) == nil)
	assert(#texts(c) == 1)
end)

test("moving a selection preserves a single title and status badge", function()
    local o = opts(index(1400, true), 1, "Chat")
    o.sel.f1 = true
    o.boxes = {f1={bounds={200, 300, 1400, 400}}}
    local still, moving = fake(), fake()
    o.selectedOnly = false
    M.draw(still, o)
    assert(#still.calls == 0)
    o.selectedOnly = true
    M.draw(moving, o)
    assert(#texts(moving)==2 and texts(moving)[1].args[2]==218 and badge_of(moving))
end)

local function stack(gap, name)
	-- f2 above f1, `gap` Canvas units between f2's bottom and f1's top
	local function frame(id, y, nm)
		return { id = id, it = { t = "frame", name = nm, box = { w = 1400, h = 400 } }, bounds = { 100, y, 1400, 400 }, m = ident(100, y), parent = "" }
	end
	return {
		kids = { [""] = { "f1", "f2" } },
		by = { f1 = frame("f1", 1000, name or "Lower screen"), f2 = frame("f2", 1000 - gap - 400, "Upper screen") },
	}
end

local function title_texts(c)
	local out = {}
	for _, k in texts(c) do
		if k.args[4].baseline == "bottom" then
			out[k.args[1]] = k
		end
	end
	return out
end

test("titles: 12 px on screen at any zoom, strong colour, no text measured again", function()
	local name = "Steady title " .. tostring(os.clock())
	local i = stack(4000, name)
	local o = opts(i, 1, nil)
	o.wip_ids = {}
	local counted = 0
	local function counting()
		local c = fake()
		local m = c.measure_text
		function c:measure_text(t, mo)
			counted += 1
			return m(self, t, mo)
		end
		return c
	end
	for _, z in { 0.5, 1, 2, 3.7 } do
		o.zoom = z
		local c = counting()
		M.draw(c, o)
		local t = title_texts(c)[name]
		assert(t, `no title at zoom {z}`)
		assert(math.abs(t.args[4].size * z - M.TITLE_SIZE) < 1e-9, "title not 12 px on screen")
		assert(t.args[4].color == LOOK.name_hover, "title not in the strong text colour")
	end
	local first = counted
	assert(first > 0)
	for _, z in { 0.5, 1, 2, 3.7 } do
		o.zoom = z
		M.draw(counting(), o)
	end
	assert(counted == first, `measured again on zoom: {counted - first}`)
end)

test("titles: a cut changes in steps, not every zoom frame", function()
	local long = string.rep("Checkout flow / Payment step ", 4)
	local seen, last, changes = {}, nil, 0
	-- a slow pinch: the frame from 200 to 440 px wide in 1 px steps
	for px = 200, 440 do
		local o = opts(stack(4000, long), px / 1400, nil)
		o.wip_ids = {}
		local c = fake()
		M.draw(c, o)
		local shown = nil
		for s, _ in title_texts(c) do
			if s ~= "Upper screen" then
				shown = s
			end
		end
		assert(shown and string.find(shown, "…$"), "long name not cut")
		local tw = c:measure_text(shown, { size = M.TITLE_SIZE })
		assert(M.TITLE_LEAD + tw <= px, "cut name wider than its Screen")
		if shown ~= last then
			changes += 1
			last = shown
		end
		seen[shown] = true
	end
	assert(changes <= math.ceil(240 / M.TITLE_STEP) + 1, `cut changed {changes} times`)
	assert(changes >= 2)
end)

test("titles: hidden when a Screen above is in the band, hit region follows", function()
	local i = stack(100) -- 100 Canvas units between them
	local hits = {}
	local o = opts(i, 1, nil)
	o.wip_ids, o.hits = {}, hits
	local c = fake()
	M.draw(c, o)
	local t = title_texts(c)
	assert(t["Lower screen"] and t["Upper screen"], "both names at zoom 1")
	local tw = c:measure_text("Lower screen", { size = M.TITLE_SIZE })
	assert(math.abs(hits.f1 - (M.TITLE_LEAD + tw + 4)) < 1e-9, "hit width not the drawn name's")
	assert(M.hit_w(hits, i.by.f1, 1400) == hits.f1)

	o.zoom = 0.1 -- 10 px between them: the lower name would print over the upper Screen
	c = fake()
	M.draw(c, o)
	t = title_texts(c)
	assert(t["Lower screen"] == nil, "lower name printed over the Screen above")
	assert(t["Upper screen"], "upper name kept")
	assert(hits.f1 == false and M.hit_w(hits, i.by.f1, 140) == nil, "hidden name still hit")
	assert(type(hits.f2) == "number")

	-- dragged (a live box): drawn whatever is above
	o.sel.f1, o.selectedOnly, o.boxes = true, true, { f1 = { bounds = { 100, 1000, 1400, 400 } } }
	c = fake()
	M.draw(c, o)
	assert(title_texts(c)["Lower screen"], "dragged Screen lost its name")
end)

test("titles: none on a narrow Screen, nothing to hit; never drawn falls back", function()
	local hits = {}
	local o = opts(stack(4000), 20 / 1400, nil)
	o.wip_ids, o.hits = {}, hits
	local c = fake()
	M.draw(c, o)
	assert(next(title_texts(c)) == nil and #c.calls == 0, "drew on a 20 px Screen")
	assert(hits.f1 == false and hits.f2 == false)
	local n = { id = "x", it = { name = "abc" } }
	assert(M.hit_w({}, n, 300) == 8 + 6.5 * 3)
	assert(M.hit_w({}, n, 20) == nil)
end)

test("titles: offscreen frames emit no geometry or hit regions", function()
	local o = opts(stack(100), 1, nil)
	o.wip_ids, o.hits = {}, {}
	o.titleClip = {0, 950, 1500, 1100}
	local c = fake()
	M.draw(c, o)
	local t = title_texts(c)
	assert(t["Lower screen"] and not t["Upper screen"] and o.hits.f2 == false)
	o.titleClip = {1600, 0, 2400, 1100}
	c = fake()
	M.draw(c, o)
	assert(#c.calls == 0 and o.hits.f1 == false)
end)

print(`{passed} passed`)
