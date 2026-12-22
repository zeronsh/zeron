--!nonstrict
-- tab/speed.luau under a fake `ui`: the corner box equals draw.luau's
-- original to the bit, kept paths are used only while what built them is
-- equal, a leaf's map and a text's options carry what the originals carry,
-- the overlay's in-progress list follows the index, and bursts of fonts and
-- pictures redraw once, in one batch. Run from the repo root:
--   luau design-lab/tests/speed_test.luau -a "$(cat design-lab/overlay/tab/speed.luau)"

local SRC = ...
assert(type(SRC) == "string" and #SRC > 0, "pass speed.luau's source after -a")

local timers, now, batches, in_batch = {}, 0, 0, false
local fake_ui = {
	after = function(ms, f)
		table.insert(timers, { at = now + ms, f = f })
	end,
	batch = function(f)
		batches += 1
		in_batch = true
		f()
		in_batch = false
	end,
}
local function advance(ms)
	now += ms
	local again = true
	while again do
		again = false
		for i, t in timers do
			if t.at <= now then
				table.remove(timers, i)
				t.f()
				again = true
				break
			end
		end
	end
end

local chunk = assert(loadstring(SRC, "=tab/speed.luau"))
setfenv(chunk, setmetatable({ ui = fake_ui }, { __index = getfenv(1) }))
local Speed = chunk()

local passed, failed = 0, 0
local function check(ok, what)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

-- draw.luau's corner box as it was.
local function apply(m, x, y)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
local function canvas_bounds(it, m)
	local w, h = it.box.w, it.box.h
	local x0, y0 = math.huge, math.huge
	local x1, y1 = -math.huge, -math.huge
	for _, p in { { 0, 0 }, { w, 0 }, { w, h }, { 0, h } } do
		local x, y = apply(m, p[1], p[2])
		x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	end
	return x0, y0, x1 - x0, y1 - y0
end
local function same(a, b)
	return a == b or (a ~= a and b ~= b)
end

-- (1) bounds: the same numbers for upright, turned, mirrored, degenerate.
do
	local seed = 12345
	local function rnd()
		seed = (seed * 1103515245 + 12345) % 2147483648
		return seed / 2147483648
	end
	local bad = 0
	local maps = {
		{ a = 1, b = 0, c = 0, d = 1, e = 10, f = -3 },
		{ a = -1, b = 0, c = 0, d = 1, e = 0.1, f = 0.2 },
		{ a = 0, b = 0, c = 0, d = 0, e = 5, f = 5 },
		{ a = 1e-300, b = 1e300, c = -1e300, d = 0, e = 0, f = 0 },
	}
	for _ = 1, 2000 do
		local t = rnd() * 7
		local s = 0.1 + rnd() * 4
		table.insert(maps, { a = math.cos(t) * s, b = math.sin(t) * s, c = -math.sin(t) * s * (rnd() - 0.5), d = math.cos(t) * s, e = rnd() * 2000 - 1000, f = rnd() * 2000 - 1000 })
	end
	for _, m in maps do
		for _, box in { { w = 0, h = 0 }, { w = 120.5, h = 33.25 }, { w = rnd() * 900, h = rnd() * 900 } } do
			local it = { box = box }
			local a1, b1, c1, d1 = canvas_bounds(it, m)
			local a2, b2, c2, d2 = Speed.bounds(it, m)
			if not (same(a1, a2) and same(b1, b2) and same(c1, c2) and same(d1, d2)) then
				bad += 1
			end
		end
	end
	check(bad == 0, `bounds equal draw.luau's ({bad} differ)`)
end

-- (2) outline paths: kept while shape, size, map and growth are equal.
do
	local built = 0
	local function cmds(it, out)
		built += 1
		return if it.shape.k == "none" then nil else { it.shape.k, it.box.w, out }
	end
	local function path_of(c, m)
		return { cmds = c, e = m.e }
	end
	local it = { shape = { k = "path", d = "M0 0L1 1" }, box = { x = 0, y = 0, w = 10, h = 20 } }
	local m = { a = 0.5, b = 0.5, c = -0.5, d = 0.5, e = 3, f = 4 }
	local p1 = Speed.outline(it, m, 0, cmds, path_of)
	local p2 = Speed.outline(it, { a = 0.5, b = 0.5, c = -0.5, d = 0.5, e = 3, f = 4 }, 0, cmds, path_of)
	check(p1 == p2 and built == 1, "same inputs: one path")
	local p3 = Speed.outline(it, m, 1.5, cmds, path_of)
	check(p3 ~= p1 and built == 2, "another growth: built")
	check(Speed.outline(it, m, 0, cmds, path_of) == p1 and Speed.outline(it, m, 1.5, cmds, path_of) == p3 and built == 2, "fill and stroke outlines both kept")
	local moved = { a = 0.5, b = 0.5, c = -0.5, d = 0.5, e = 3.0001, f = 4 }
	check(Speed.outline(it, moved, 0, cmds, path_of) ~= p1 and built == 3, "another map: built")
	local clone = table.clone(it)
	clone.box = { x = 0, y = 0, w = 11, h = 20 }
	check(Speed.outline(clone, moved, 0, cmds, path_of).cmds[2] == 11 and built == 4, "another size (a live resize): built")
	local none = { shape = { k = "none" }, box = { w = 1, h = 1 } }
	check(Speed.outline(none, m, 0, cmds, path_of) == nil and Speed.outline(none, m, 0, cmds, path_of) == nil and built == 6, "no outline: nil, not kept")
	check(Speed.outline(it, m, 0 / 0, cmds, path_of) ~= nil and built == 7, "NaN growth: built, not kept")
end

-- (3) icon paths: per item and part, kept while part, data and map are equal.
do
	local built = 0
	local function parse(d)
		return { d }
	end
	local function path_of(c, f)
		built += 1
		return { c = c, f = f.e }
	end
	local parts = { { d = "M1 1" }, { d = "M2 2" } }
	local ic1, ic2 = { parts = parts }, { parts = parts }
	local f1 = { a = 1, b = 0, c = 0, d = 1, e = 10, f = 0 }
	local f2 = { a = 1, b = 0, c = 0, d = 1, e = 50, f = 0 }
	local a = Speed.icon(ic1, 1, parts[1], f1, path_of, parse)
	local b = Speed.icon(ic2, 1, parts[1], f2, path_of, parse)
	check(built == 2 and a ~= b, "two uses of one icon: two paths")
	check(Speed.icon(ic1, 1, parts[1], f1, path_of, parse) == a and Speed.icon(ic2, 1, parts[1], f2, path_of, parse) == b and built == 2, "both kept (shared parts don't thrash)")
	check(Speed.icon(ic1, 2, parts[2], f1, path_of, parse) ~= a and built == 3, "another part: built")
	check(Speed.icon(ic1, 1, { d = "M1 1" }, f1, path_of, parse) ~= a and built == 4, "a new part table: built")
	check(Speed.icon(ic1, 1, parts[1], f2, path_of, parse).f == 50 and built == 5, "another map: built")
end

-- (4) a leaf's map: the values local_map gives; an item with children: its own table.
do
	local fresh = 0
	local function local_map(it)
		fresh += 1
		local xf = it.xf
		if xf then
			return { a = xf.a, b = xf.b, c = xf.c, d = xf.d, e = xf.e, f = xf.f }
		end
		return { a = 1, b = 0, c = 0, d = 1, e = it.box.x, f = it.box.y }
	end
	local function eq(m, n)
		return m.a == n.a and m.b == n.b and m.c == n.c and m.d == n.d and m.e == n.e and m.f == n.f
	end
	local plain = { box = { x = 7, y = 8, w = 1, h = 1 } }
	local turned = { box = { x = 0, y = 0, w = 1, h = 1 }, xf = { a = 0, b = 1, c = -1, d = 0, e = 5, f = 6 } }
	local parent = { n = 3, box = { x = 1, y = 2, w = 1, h = 1 } }
	local m1 = Speed.map(plain, local_map)
	check(eq(m1, local_map(plain)), "leaf map: its box corner")
	local m2 = Speed.map(turned, local_map)
	check(eq(m2, local_map(turned)), "leaf map: its xf")
	fresh = 0
	local mp = Speed.map(parent, local_map)
	local mp2 = Speed.map(parent, local_map)
	check(fresh == 2 and mp ~= mp2 and eq(mp, local_map(parent)), "an item with children gets a table of its own each time")
end

-- (5) text options: what draw.luau's literal held, no key for a nil.
do
	local function literal(t, color, za, transform)
		return {
			transform = transform,
			font = t.font,
			size = t.size or 14,
			weight = t.weight,
			italic = t.italic,
			color = color,
			line_height = t.lh,
			letter_spacing = if t.ls and t.ls ~= 0 then t.ls else nil,
			width = t.wrap,
			align = za,
			baseline = "top",
		}
	end
	local function keys(o)
		local out = {}
		for k, v in o do
			table.insert(out, k .. "=" .. tostring(v))
		end
		table.sort(out)
		return table.concat(out, ",")
	end
	local full = { font = "Inter", size = 18, weight = 600, italic = true, lh = 22, ls = 0.5, wrap = 200 }
	local bare = { ls = 0 }
	local tr = { 1, 0, 0, 1, 0, 0 }
	check(keys(Speed.text_opts(full, "#112233ff", "center", tr)) == keys(literal(full, "#112233ff", "center", tr)), "text options: every field")
	local o = Speed.text_opts(bare, "#000000ff", "start", nil)
	check(keys(o) == keys(literal(bare, "#000000ff", "start", nil)), "text options: nils leave no key (after a full one)")
	check(o.transform == nil and o.letter_spacing == nil and o.width == nil and o.size == 14, "text options: defaults")
end

-- (6) the overlay's in-progress list: the scan's ids in order, per index.
do
	local function index(flags)
		local i = { by = {}, order = {} }
		for k, wip in flags do
			local id = "n" .. k
			i.by[id] = { it = { wip = wip or nil } }
			table.insert(i.order, id)
		end
		return i
	end
	local i1 = index({ false, true, false, true, true })
	local l1 = Speed.wip_ids(i1)
	check(table.concat(l1, ",") == "n2,n4,n5", "in-progress ids in the index's order")
	check(Speed.wip_ids(i1) == l1, "kept for the same index")
	local i2 = index({ true, false })
	check(table.concat(Speed.wip_ids(i2), ",") == "n1", "a new index: found again")
end

-- (7) which pictures a root shows.
do
	local nodes = {
		{ fill = { { k = "image", src = "img:abc" }, { k = "solid", color = "#fff" } } },
		{},
		{ fill = { { k = "image", src = "missing:x" } } },
		{ fill = { { k = "image", src = "img:def" } } },
	}
	check(Speed.shows(nodes, "abc") and Speed.shows(nodes, "def"), "shows its pictures")
	check(not Speed.shows(nodes, "x") and not Speed.shows(nodes, "missing:x") and not Speed.shows(nil, "abc"), "and none else")
end

-- (8) a burst of fonts: one redraw, in one batch, after the wait.
do
	local calls = {}
	local redrawers = {
		function()
			table.insert(calls, { "a", in_batch })
		end,
		function()
			table.insert(calls, { "b", in_batch })
		end,
	}
	batches = 0
	for _ = 1, 6 do
		Speed.redraw_all(redrawers)
		advance(5)
	end
	check(#calls == 0, "nothing redrawn before the wait")
	advance(Speed.WAIT)
	check(#calls == 2 and calls[1][1] == "a" and calls[2][1] == "b" and calls[1][2] and calls[2][2] and batches == 1, "six faces: each redrawer once, in one batch")
	Speed.redraw_all(redrawers)
	advance(Speed.WAIT)
	check(#calls == 4, "a face after it: redrawn again")
end

-- (9) pictures decoded in a burst: every key to every listener, one batch.
do
	local got = {}
	local listeners = {
		function(k)
			table.insert(got, "1:" .. k .. ":" .. tostring(in_batch))
		end,
		function(k)
			table.insert(got, "2:" .. k .. ":" .. tostring(in_batch))
		end,
	}
	batches = 0
	for _, k in { "p1", "p2", "p3" } do
		Speed.picture(k, listeners)
		advance(3)
	end
	check(#got == 0, "nothing before the wait")
	advance(Speed.WAIT)
	check(table.concat(got, ",") == "1:p1:true,2:p1:true,1:p2:true,2:p2:true,1:p3:true,2:p3:true" and batches == 1, "three pictures: every key, every listener, in order, one batch")
	Speed.picture("p4", listeners)
	advance(Speed.WAIT)
	check(#got == 8 and batches == 2, "a picture after it: its own batch")
end

-- Asset redraws leave the plain board's drag state and revision alone.
do
    local writes, replaced, live = {}, 0, {x=4}
    local list = {
        {nodes={{fill={{src="img:a"}, {src="img:b"}}}}},
        {nodes={{fill={{src="img:c"}}}}},
    }
    local roots = {
        peek=function() return list end,
        items={set_key=function(_, path, v) writes[path[1]]=v end},
        live_at=function() return live end,
        set_key=function(_, i, r) list[i]=r replaced+=1 live=nil end,
        set_live=function(_, i, v) live=v end,
    }
    local listeners = {function(key, batch)
        if key == batch[1] then Speed.refresh(roots, batch, function() return false end) end
    end}
    Speed.picture("a",listeners)
    Speed.picture("b",listeners)
    advance(Speed.WAIT)
    check(writes[1] and not writes[2] and replaced==0, "only the affected paint item is written")
    Speed.refresh(roots, nil, function() return false end)
    check(writes[2] and writes[1]==writes[2], "font update reaches both roots")
    Speed.refresh(roots, {"a","b"}, function() return true end)
    check(replaced==1 and live.x==4, "one shader invalidation, preserving drag")
    local previous = writes[1]
    table.insert(list, {nodes=table.create(1601, {})})
    Speed.refresh(roots, {"a"}, function() return true end)
    check(replaced==1 and writes[1]~=previous and live.x==4, "large mixed boards retain geometry during asset arrivals")
end

print(`speed: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
