--!nonstrict
-- Keyframe timeline (overlay/tab/timeline.luau) under a fake clock, board and
-- database: keys, easing, poses, the JSON codec, playback / seek / pause /
-- loop / reset, redraws of changed roots only, persistence without per-tick
-- writes. With the patched draw.luau source after -a, the pose as drawn.
--   luau design-lab/tests/timeline_test.luau -a "$(cat <patched>/tab/draw.luau)"
-- (design-lab/tests/timeline_patch_test.py patches a scratch copy and runs it.)

local DRAW_SRC, SPEED_SRC = ...
local T = require("../overlay/tab/timeline")

local failures, passed = 0, 0
local function test(name: string, f: () -> ())
	T.reset()
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function near(a, b, what, tol)
	if type(a) ~= "number" or math.abs(a - b) > (tol or 1e-6) then
		error(`{what or "value"}: expected ~{tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v, what)
	if not v then
		error(what or "expected true", 2)
	end
end

-- ── fakes ────────────────────────────────────────────────────────────────

local function state(v)
	local s = { v = v, sets = 0 }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
		self.sets += 1
	end
	return s
end

local function make_ui()
	local U = { t = 1000, timers = {}, states = {} }
	function U.now()
		return U.t
	end
	function U.after(ms, fn)
		table.insert(U.timers, { at = U.t + math.max(0, ms), fn = fn, n = #U.timers })
	end
	function U.batch(fn)
		fn()
	end
	function U.state(key, default)
		if not U.states[key] then
			U.states[key] = state(default)
		end
		return U.states[key]
	end
	function U.advance(ms)
		local stop = U.t + ms
		while true do
			local best, bi = nil, nil
			for i, tm in U.timers do
				if tm.at <= stop and (not best or tm.at < best.at or (tm.at == best.at and tm.n < best.n)) then
					best, bi = tm, i
				end
			end
			if not best then
				break
			end
			table.remove(U.timers, bi)
			U.t = math.max(U.t, best.at)
			best.fn()
		end
		U.t = stop
	end
	return U
end

local function promise(U, value, fail)
	local p = {}
	function p:after(okf, errf)
		U.after(1, function()
			if fail then
				if errf then
					errf(fail)
				end
			else
				okf(value)
			end
		end)
		return p
	end
	return p
end

-- The plugin database: the timeline table only, SQL read loosely.
local function make_db(U)
	local D = { rows = {}, writes = 0, made = 0, fail = nil }
	function D.exec(sql, params)
		if string.find(sql, "CREATE TABLE", 1, true) then
			D.made += 1
			ok(string.find(sql, "design_timeline", 1, true), "table name")
			return promise(U, { changes = 0 })
		end
		ok(string.find(sql, "INSERT INTO design_timeline (did, data, updated)", 1, true) and string.find(sql, "ON CONFLICT(did) DO UPDATE", 1, true), "upsert: " .. sql)
		D.writes += 1
		D.rows[params[1]] = { did = params[1], data = params[2], updated = params[3] }
		return promise(U, { changes = 1 }, D.fail)
	end
	function D.query(sql, params)
		ok(string.find(sql, "FROM design_timeline WHERE did = ?", 1, true), "select: " .. sql)
		local r = D.rows[params[1]]
		return promise(U, if r then { { data = r.data } } else {})
	end
	return D
end

-- A minimal Draw for pose maps (the real one in the assembled checks).
local FakeDraw = {}
function FakeDraw.translate(x, y)
	return { a = 1, b = 0, c = 0, d = 1, e = x, f = y }
end
function FakeDraw.compose(b, a)
	return {
		a = b.a * a.a + b.c * a.b, b = b.b * a.a + b.d * a.b,
		c = b.a * a.c + b.c * a.d, d = b.b * a.c + b.d * a.d,
		e = b.a * a.e + b.c * a.f + b.e, f = b.b * a.e + b.d * a.f + b.f,
	}
end
function FakeDraw.apply(m, x, y)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
function FakeDraw.rotation(deg, ox, oy)
	local r = -math.rad(deg)
	local cs, sn = math.cos(r), math.sin(r)
	return FakeDraw.compose(FakeDraw.translate(ox, oy), FakeDraw.compose({ a = cs, b = sn, c = -sn, d = cs, e = 0, f = 0 }, FakeDraw.translate(-ox, -oy)))
end
function FakeDraw.local_map(it)
	return FakeDraw.translate(it.box.x, it.box.y)
end
FakeDraw.drawn = {}
function FakeDraw.draw_root(c, root, live)
	table.insert(FakeDraw.drawn, { root = root, live = live })
end

local function node(id, x, y, w, h, extra)
	local it = { id = id, t = "rect", box = { x = x, y = y, w = w, h = h }, shape = { k = "rect" }, fill = { { k = "solid", color = "#ff0000" } }, n = 0 }
	for k, v in extra or {} do
		it[k] = v
	end
	return it
end
local function root(id, nodes, v)
	return { id = id, v = v or 1, nodes = nodes }
end

-- tab/roots.luau's shape: peek() the roots, `items` the light list state.
local function make_roots(list)
	local items = state({})
	items.keys = {}
	function items:set_key(path, v)
		table.insert(self.keys, { i = path[1], k = path[2], v = v })
	end
	local light = {}
	for i, r in list do
		light[i] = { id = r.id, v = r.v, k = i }
	end
	items.v = light
	return {
		items = items,
		peek = function()
			return list
		end,
	}
end

-- The plugin service: `on(event, fn)` handlers, `emit` as zeron.emit.
local function make_service()
	local Sv = { handlers = {}, ons = 0 }
	function Sv:on(event, fn)
		Sv.ons += 1
		Sv.handlers[event] = Sv.handlers[event] or {}
		table.insert(Sv.handlers[event], fn)
		return function() end
	end
	function Sv.emit(event, data)
		for _, fn in Sv.handlers[event] or {} do
			fn(data)
		end
	end
	return Sv
end

local function setup()
	local U = make_ui()
	local D = make_db(U)
	local Sv = make_service()
	T.use({ ui = U, db = D, draw = FakeDraw, service = function()
		return Sv
	end })
	return U, D, Sv
end

local function open(U, did)
	local done = false
	T.open(did, function()
		done = true
	end)
	U.advance(5)
	ok(done, "opened")
end

-- ── keys and values ──────────────────────────────────────────────────────

test("keys: add, replace, sort, remove", function()
	local d = T.blank()
	T.set_key(d, "a", "x", 600, 0)
	T.set_key(d, "a", "x", 0, -40)
	T.set_key(d, "a", "x", 300, -10)
	eq(#d.tracks.a.x, 3, "three keys")
	eq(d.tracks.a.x[1].t, 0, "sorted")
	eq(d.tracks.a.x[3].t, 600, "sorted")
	T.set_key(d, "a", "x", 300.2, -20)
	eq(#d.tracks.a.x, 3, "same time replaces")
	eq(d.tracks.a.x[2].v, -20)
	ok(T.remove_key(d, "a", "x", 300), "removed")
	eq(#d.tracks.a.x, 2)
	ok(not T.remove_key(d, "a", "x", 300), "nothing left there")
	T.remove_key(d, "a", "x", 0)
	T.remove_key(d, "a", "x", 600)
	eq(d.tracks.a, nil, "empty track goes")
	T.set_key(d, "a", "opacity", 0, 4)
	eq(d.tracks.a.opacity[1].v, 1, "opacity clamped")
	T.set_key(d, "a", "x", 99999, 1)
	eq(d.tracks.a.x[1].t, d.duration, "time clamped to duration")
	ok(not pcall(T.set_key, d, "a", "skew", 0, 1), "unknown property refused")
end)

test("values: hold before and after, interpolate between", function()
	local keys = { { t = 100, v = 10, ease = "linear" }, { t = 300, v = 30, ease = "linear" }, { t = 500, v = 0 } }
	eq(T.value(keys, 0), 10, "before first")
	eq(T.value(keys, 900), 0, "after last")
	near(T.value(keys, 200), 20, "linear mid")
	near(T.value(keys, 400), 15, "second segment")
	eq(T.value(nil, 10), nil, "no keys")
	eq(T.value({ { t = 0, v = 5, ease = "step" }, { t = 10, v = 9 } }, 9.9), 5, "step holds")
end)

test("easing: ends fixed, shapes differ, custom bezier", function()
	for _, e in T.EASES do
		near(T.ease(e, 0), 0, e .. " at 0", 1e-4)
		near(T.ease(e, 1), 1, e .. " at 1", 1e-4)
	end
	ok(T.ease("in", 0.5) < 0.5, "in starts slow")
	ok(T.ease("out", 0.5) > 0.5, "out starts fast")
	near(T.ease("inOut", 0.5), 0.5, "inOut symmetric", 1e-3)
	local over = false
	for k = 1, 99 do
		if T.ease("back", k / 100) > 1 then
			over = true
		end
	end
	ok(over, "back overshoots")
	near(T.ease({ 0, 0, 1, 1 }, 0.3), 0.3, "linear bezier", 1e-3)
end)

test("pose: rest defaults, multi-property", function()
	local d = T.blank()
	T.set_key(d, "a", "y", 0, 24, "linear")
	T.set_key(d, "a", "y", 1000, 0)
	T.set_key(d, "a", "opacity", 0, 0, "linear")
	T.set_key(d, "a", "opacity", 1000, 1)
	local p = T.pose(d, "a", 500)
	near(p.y, 12, "y")
	near(p.opacity, 0.5, "opacity")
	eq(p.x, 0, "x rests")
	eq(p.scale, 1, "scale rests")
	eq(T.pose(d, "zzz", 0), nil, "no track")
	ok(T.is_rest(T.pose(d, "a", 1000)), "end is rest")
end)

test("presets and duration", function()
	local d = T.blank()
	d.duration = 400
	T.preset(d, "a", "fade_up", 0)
	eq(d.duration, 600, "grows to fit")
	eq(T.pose(d, "a", 0).opacity, 0)
	eq(T.pose(d, "a", 0).y, 24)
	ok(T.is_rest(T.pose(d, "a", 600)), "lands at rest")
	T.preset(d, "b", "pop", 0)
	near(T.pose(d, "b", 0).scale, 0.6, "pop scale")
	T.set_duration(d, 1200, true)
	eq(d.tracks.a.y[2].t, 1200, "scaled")
	T.set_duration(d, 300, false)
	eq(d.tracks.a.y[2].t, 300, "clamped")
	eq(#T.times(d, "a"), 2, "times")
	ok(not pcall(T.preset, d, "a", "nope", 0), "unknown preset refused")
end)

-- ── JSON and normalizing ─────────────────────────────────────────────────

test("json: round trip and agent-written input", function()
	local d = T.blank()
	T.preset(d, "layer \"1\"", "spin", 0)
	d.tracks["layer \"1\""].x = { { t = 10, v = 1.5, ease = { 0.1, 0.2, 0.3, 1.4 } } }
	local text = T.encode(d)
	local back = T.normalize(T.decode(text))
	eq(T.encode(back), text, "stable")
	local agent = T.normalize(T.decode([[ { "v": 1, "duration": 2000, "loop": false, "ease": "inOut",
		"tracks": { "n1": { "x": [ {"t": 500, "v": 0}, {"t": 0, "v": -100, "ease": "back"} ],
		                    "opacity": [ {"t": 0, "v": -3} ], "bogus": [ {"t": 1, "v": 1} ] },
		            "n2": "nonsense" }, "extra": [1, 2, {"a": null}] } ]]))
	eq(agent.duration, 2000)
	eq(agent.loop, false)
	eq(agent.ease, "inOut")
	eq(agent.tracks.n1.x[1].t, 0, "sorted")
	eq(agent.tracks.n1.x[1].ease, "back")
	eq(agent.tracks.n1.opacity[1].v, 0, "clamped")
	eq(agent.tracks.n1.bogus, nil, "unknown property dropped")
	eq(agent.tracks.n2, nil, "bad track dropped")
	eq(T.normalize({ duration = 5 }).duration, T.MIN_DURATION, "duration floor")
	ok(not pcall(T.decode, "{bad"), "bad json raises")
	eq(T.decode('"a\\u00e9\\n"'), "aé\n", "escapes")
end)

-- ── playback ─────────────────────────────────────────────────────────────

local function animated_doc(did)
	local d = T.blank()
	d.duration = 1000
	d.loop = false
	T.set_key(d, "a", "x", 0, 0, "linear")
	T.set_key(d, "a", "x", 1000, 100)
	return d
end

test("playback: monotonic clock, seek, pause, end, rewind", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	open(U, "d1")
	eq(T.stats().pos, 0)
	T.play()
	U.advance(250)
	near(T.stats().pos, 250, "elapsed", 17)
	T.pause()
	local at = T.stats().pos
	U.advance(500)
	eq(T.stats().pos, at, "paused holds")
	T.play()
	U.advance(100)
	near(T.stats().pos, at + 100, "resumes from place", 17)
	U.advance(2000)
	eq(T.stats().pos, 1000, "stops at end without loop")
	eq(T.stats().playing, false)
	T.seek(400)
	eq(T.stats().pos, 400, "seek")
	near(U.states["design-lab.timeline.pos"].v, 400, "pos published")
	T.rewind()
	eq(T.stats().pos, 0, "rewind")
	T.seek(5000)
	eq(T.stats().pos, 1000, "seek clamps")
	T.play()
	U.advance(50)
	ok(T.stats().pos < 100, "play at end restarts")
	eq(D.writes, 0, "no writes from playback")
end)

test("playback: loop wraps, survives a slow frame", function()
	local U, D = setup()
	local d = animated_doc()
	d.loop = true
	D.rows.d1 = { data = T.encode(d) }
	open(U, "d1")
	T.play()
	U.advance(1250)
	near(T.stats().pos, 250, "wrapped", 17)
	ok(T.stats().playing, "still playing")
	-- a stall: the next tick reads the clock, it doesn't count ticks
	U.t += 600
	U.advance(1)
	near(T.stats().pos, 851, "clock, not tick count", 17)
end)

test("compositor clock follows playback without canvas item redraws", function()
    local U,D=setup()
    D.rows.d1={data=T.encode(animated_doc())}
    local r=make_roots({root("moving",{node("a",0,0,20,20)})})
    local gpu={retained=true}
    T.attach({roots=r,did="d1",gpu=gpu})
    local active,rev,pos=T.signals()
    open(U,"d1")
    eq(active:get(),"d1")
    T.play()
    U.advance(100)
    ok(T.stats().ticks>=10)
    eq(pos:get(),T.stats().pos)
    eq(#r.items.keys,0)
    gpu.retained=false
    U.advance(50)
    ok(#r.items.keys>0)
    T.close()
    eq(active:get(),false)
end)

test("board: only roots with changed poses redraw; close restores", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local still = root("still", { node("s", 0, 0, 10, 10) })
	local moving = root("moving", { node("frame", 0, 0, 200, 200, { n = 1 }), node("a", 10, 10, 20, 20) })
	local R = make_roots({ still, moving })
	local other = make_roots({ moving })
	local detach = T.attach({ roots = R, did = "d1" })
	T.attach({ roots = other, did = "d2" })
	open(U, "d1")
	-- at 0 the pose is rest (x = 0): nothing to redraw
	eq(#R.items.keys, 0, "rest: no redraw")
	T.seek(500)
	eq(#R.items.keys, 1, "one root redrawn")
	eq(R.items.keys[1].i, 2, "the moving root")
	eq(R.items.keys[1].k, "timeline")
	eq(#other.items.keys, 0, "another Design's board untouched")
	T.seek(500)
	eq(#R.items.keys, 1, "same pose: no redraw")
	T.play()
	U.advance(100)
	local n = #R.items.keys
	ok(n >= 5, "redraws while playing: " .. n)
	for _, k in R.items.keys do
		eq(k.i, 2, "only the moving root")
	end
	T.pause()
	-- the drawer hands draw_root a live map for the moving node only
	table.clear(FakeDraw.drawn)
	T.drawer("d1")({}, moving, false)
	local live = FakeDraw.drawn[1].live
	ok(type(live) == "table" and live.maps and live.maps.a, "map for a")
	eq(live.maps.frame, nil, "parent untouched")
	near(live.maps.a.e, T.stats().pos / 10, "translated by x", 1e-6)
	table.clear(FakeDraw.drawn)
	T.drawer("d1")({}, still, false)
	eq(FakeDraw.drawn[1].live, false, "still root: base live as is")
	T.drawer("d2")({}, moving, false)
	eq(FakeDraw.drawn[2].live, false, "other Design: no pose")
	-- close: the moving root redraws at rest
	local before = #R.items.keys
	T.close()
	eq(#R.items.keys, before + 1, "redrawn once at rest")
	table.clear(FakeDraw.drawn)
	T.drawer("d1")({}, moving, false)
	eq(FakeDraw.drawn[1].live, false, "closed: rest")
	eq(D.writes, 0, "no writes from playback or close")
	detach()
end)

test("board: a drag's live state keeps its fields, stale one dropped", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local r = root("r", { node("a", 0, 0, 20, 20), node("b", 50, 0, 20, 20) }, 7)
	open(U, "d1")
	T.seek(1000)
	local drag = { v = 7, maps = { b = FakeDraw.translate(5, 0) }, hide = { z = true } }
	local live = T.live_for(r, drag, "d1")
	ok(live ~= drag, "copied")
	ok(live.maps.a and live.maps.b, "both maps")
	eq(live.hide.z, true, "other fields kept")
	eq(drag.maps.a, nil, "drag's table untouched")
	local stale = T.live_for(r, { v = 3, maps = { b = FakeDraw.translate(5, 0) } }, "d1")
	eq(stale.maps.b, nil, "stale drag dropped")
	eq(stale.v, nil)
	ok(stale.maps.a, "pose kept")
end)

test("pose map: rotation and scale about the centre, opacity as ops", function()
	local U, D = setup()
	local d = T.blank()
	T.set_key(d, "a", "rotate", 0, 90)
	T.set_key(d, "a", "scale", 0, 2)
	T.set_key(d, "a", "opacity", 0, 0.25)
	D.rows.d1 = { data = T.encode(d) }
	open(U, "d1")
	local it = node("a", 100, 100, 20, 20)
	local live = T.live_for(root("r", { it }), false, "d1")
	local m = live.maps.a
	local cx, cy = FakeDraw.apply(m, 110, 110)
	near(cx, 110, "centre fixed x")
	near(cy, 110, "centre fixed y")
	-- top-left corner (100,100): 2x away from the centre, turned clockwise
	local x, y = FakeDraw.apply(m, 100, 100)
	near(x, 130, "corner x after clockwise 90 and 2x")
	near(y, 90, "corner y")
	eq(live.ops.a, 0.25, "opacity")
end)

test("reset: closing mid-play stops the loop and leaves nothing scheduled", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	open(U, "d1")
	T.play()
	U.advance(100)
	local ticks = T.stats().ticks
	T.close()
	U.advance(500)
	eq(T.stats().ticks, ticks, "no ticks after close")
	eq(T.stats().active, false)
	eq(T.stats().pos, 0)
	eq(U.states["design-lab.timeline.active"].v, false, "button state cleared")
	-- reopen: back at 0, paused
	open(U, "d1")
	eq(T.stats().pos, 0)
	eq(T.stats().playing, false)
end)

test("board unmount: closes after a grace period, remount keeps it open", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local R = make_roots({})
	local detach = T.attach({ roots = R, did = "d1" })
	open(U, "d1")
	detach()
	local again = T.attach({ roots = make_roots({}), did = "d1" })
	U.advance(T.CLOSE_GRACE_MS + 10)
	ok(T.is_open("d1"), "remount: open")
	again()
	U.advance(T.CLOSE_GRACE_MS + 10)
	ok(not T.is_open("d1"), "gone: closed")
end)

-- ── persistence ──────────────────────────────────────────────────────────

test("persistence: edits saved once settled, per Design, loaded back", function()
	local U, D = setup()
	open(U, "d1")
	T.edit(function(d)
		T.preset(d, "a", "fade_up", 0)
	end)
	for k = 1, 10 do
		T.edit(function(d)
			T.set_key(d, "a", "x", 100, k)
		end)
		U.advance(50)
	end
	eq(D.writes, 0, "debounced while editing")
	U.advance(T.SAVE_MS + 10)
	eq(D.writes, 1, "one write")
	eq(D.made, 1, "table made once")
	T.play()
	U.advance(2000)
	eq(D.writes, 1, "playback writes nothing")
	-- another Design keeps its own
	T.close()
	open(U, "d2")
	eq(next(T.session.doc.tracks), nil, "d2 empty")
	T.edit(function(d)
		T.set_key(d, "b", "rotate", 0, 45)
	end)
	T.close() -- (a pending edit is written on close)
	U.advance(5)
	eq(D.writes, 2)
	-- a fresh session (plugin restart) reads them back
	local rows = D.rows
	T.reset()
	local U2 = make_ui()
	local D2 = make_db(U2)
	D2.rows = rows
	T.use({ ui = U2, db = D2, draw = FakeDraw, service = make_service })
	open(U2, "d1")
	eq(T.session.doc.tracks.a.x[1].v, 10, "last edit kept")
	eq(T.session.doc.tracks.a.opacity[1].v, 0, "preset kept")
	T.close()
	open(U2, "d2")
	eq(T.session.doc.tracks.b.rotate[1].v, 45, "d2 kept")
	eq(T.session.doc.tracks.a, nil, "d1's tracks not in d2")
end)

test("persistence: replace (agent-written) normalizes and saves", function()
	local U, D = setup()
	open(U, "d1")
	T.replace("d1", { duration = 800, tracks = { n = { scale = { { t = 0, v = 0.5 }, { t = 800, v = 1 } } } } })
	U.advance(T.SAVE_MS + 10)
	eq(D.writes, 1)
	local saved = T.decode(D.rows.d1.data)
	eq(saved.v, 1, "schema version")
	eq(saved.duration, 800)
	eq(saved.tracks.n.scale[1].v, 0.5)
	T.replace("other", { tracks = {} })
	U.advance(5)
	eq(D.writes, 2, "a closed Design saved now")
end)

test("persistence: unreadable row and failing database fall back", function()
	local U, D = setup()
	D.rows.d1 = { data = "{oops" }
	open(U, "d1")
	ok(T.session.doc and next(T.session.doc.tracks) == nil, "blank on bad row")
	D.fail = "disk full"
	T.edit(function(d)
		T.set_key(d, "a", "x", 0, 1)
	end)
	U.advance(T.SAVE_MS + 10)
	ok(T.session.doc.tracks.a, "edit still in memory")
end)

test("service event: registered once, open timeline reloads", function()
	local U, D, Sv = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local moving = root("moving", { node("a", 10, 10, 20, 20) })
	local R = make_roots({ moving })
	T.attach({ roots = R, did = "d1" })
	open(U, "d1")
	T.close()
	open(U, "d2")
	T.close()
	open(U, "d1")
	eq(Sv.ons, 1, "one listener")
	T.seek(900)
	local keys = #R.items.keys
	-- an agent rewrites d1: a shorter timeline moving y instead
	local agent = T.blank()
	agent.duration = 500
	T.set_key(agent, "a", "y", 0, 40)
	D.rows.d1 = { data = T.encode(agent) }
	Sv.emit("timeline", { did = "d1", data = T.encode(agent) })
	eq(T.session.doc.duration, 500, "reloaded")
	eq(T.stats().pos, 500, "position clamped")
	eq(T.session.doc.tracks.a.x, nil, "old track gone")
	ok(#R.items.keys > keys, "board redrawn")
	ok(U.states["design-lab.timeline.rev"].v > 0, "panel rebuilt")
	eq(D.writes, 0, "nothing written back")
	-- a table works too; junk is refused
	eq(T.external({ did = "d1", data = { duration = 700 } }), "open")
	eq(T.session.doc.duration, 700)
	eq(T.external({ did = "d1", data = "{nope" }), "bad")
	eq(T.session.doc.duration, 700, "bad data ignored")
	eq(T.external({ data = "{}" }), "ignored")
end)

test("service event: unsaved local edits win", function()
	local U, D, Sv = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	open(U, "d1")
	T.edit(function(d)
		T.set_key(d, "a", "rotate", 0, 30)
	end)
	local agent = T.blank()
	T.set_key(agent, "a", "scale", 0, 3)
	Sv.emit("timeline", { did = "d1", data = T.encode(agent) })
	eq(T.session.doc.tracks.a.rotate[1].v, 30, "local kept")
	eq(T.session.doc.tracks.a.scale, nil, "agent's not applied over it")
	U.advance(T.SAVE_MS + 10)
	ok(string.find(D.rows.d1.data, "rotate", 1, true), "local saved")
	-- once saved, the next agent write applies
	eq(T.external({ did = "d1", data = T.encode(agent) }), "open")
	eq(T.session.doc.tracks.a.scale[1].v, 3)
end)

test("service event: closed timeline caches refreshed", function()
	local U, D, Sv = setup()
	D.rows.d2 = { data = T.encode(animated_doc()) }
	open(U, "d2")
	T.close()
	open(U, "d1")
	local agent = T.blank()
	T.set_key(agent, "z", "opacity", 0, 0.5)
	-- (the event alone: the cache must not need the database)
	Sv.emit("timeline", { did = "d2", data = T.encode(agent) })
	eq(T.session.doc.tracks.z, nil, "open d1 untouched")
	T.close()
	open(U, "d2")
	eq(T.session.doc.tracks.z.opacity[1].v, 0.5, "cache refreshed")
	eq(T.session.doc.tracks.a, nil)
	eq(T.external({ did = "never-opened", data = "{}" }), "ignored", "uncached: read from the database on open")
end)

test("service event: arriving while the row loads wins", function()
	local U, D, Sv = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	T.open("d1")
	local agent = T.blank()
	agent.duration = 333
	Sv.emit("timeline", { did = "d1", data = T.encode(agent) })
	U.advance(5)
	eq(T.session.doc.duration, 333, "event beats the stale read")
end)

-- ── frame pacing, per-tick work, time fixes ─────────────────────────────

test("pacing: the native frame clock replaces the timer and ignores a late callback after pause", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	open(U, "d1")
	local pending
	U.next_frame = function(f)
		assert(not pending)
		pending = f
		return true
	end
	T.play()
	local t = T.stats().ticks
	U.advance(50)
	eq(T.stats().ticks, t, "no concurrent timer")
	local f = pending
	pending = nil
	f(1, 1000 / 120)
	eq(T.stats().ticks, t + 1, "one tick for a late frame")
	T.pause()
	pending(2, 1000 / 120)
	eq(T.stats().ticks, t + 1, "no tick when paused")
end)

test("pacing: ticks land on the 120 Hz grid of the run, whatever a tick costs", function()
	near(T.next_delay(1000, 1000), T.FRAME_MS, "first frame")
	near(T.next_delay(1003, 1000), T.FRAME_MS - 3, "remainder of the frame")
	near(T.next_delay(1000 + T.FRAME_MS - 0.5, 1000), T.FRAME_MS + 0.5, "late timer waits a whole frame")
	ok(T.next_delay(1000, 2000) >= 1, "clock before the anchor")
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	open(U, "d1")
	T.play()
	local t0 = T.session.t0
	local seen = {}
	for _ = 1, 30 do
		local before = T.stats().ticks
		while T.stats().ticks == before do
			U.advance(1)
		end
		table.insert(seen, T.stats().pos)
	end
	local n = T.stats().ticks
	ok(n == 30, "ticks " .. n)
	-- even steps: every tick one frame (timers in whole ms: within 1 ms)
	for i = 2, #seen do
		local step = seen[i] - seen[i - 1]
		ok(math.abs(step - T.FRAME_MS) <= 1.01, "step " .. i .. ": " .. step)
	end
	near(seen[30], 30 * T.FRAME_MS, "no drift over 30 frames", 1.01)
	ok(t0 == T.session.t0, "anchor kept")
	T.pause()
	local count = 0
	for _ = 1, 100 do
		U.advance(T.FRAME_MS)
	end
	eq(T.stats().ticks, n, "paused: no ticks")
	_ = count
end)

test("pacing: about 120 ticks a second, playing state set once per run", function()
	local U, D = setup()
	local d = animated_doc()
	d.loop = true
	D.rows.d1 = { data = T.encode(d) }
	open(U, "d1")
	local playing = U.states["design-lab.timeline.playing"]
	local before = playing.sets
	T.play()
	U.advance(1000)
	local ticks = T.stats().ticks
	ok(ticks >= 115 and ticks <= 121, "ticks in a second: " .. ticks)
	eq(playing.sets - before, 1, "playing published once, not per tick")
	T.pause()
	eq(playing.sets - before, 2, "and once on pause")
	local pos = U.states["design-lab.timeline.pos"]
	local sets = pos.sets
	T.seek(T.stats().pos)
	eq(pos.sets, sets, "same place: no publish")
end)

test("per tick: each layer's pose computed once per frame for every board", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local a1 = root("r1", { node("a", 0, 0, 10, 10) })
	local a2 = root("r2", { node("a", 0, 0, 10, 10) })
	local R1, R2 = make_roots({ a1, a2 }), make_roots({ a1 })
	T.attach({ roots = R1, did = "d1" })
	T.attach({ roots = R2, did = "d1" })
	open(U, "d1")
	local real = T.pose
	local calls = 0
	T.pose = function(...)
		calls += 1
		return real(...)
	end
	T.seek(300)
	-- (and the draws of that frame reuse it too)
	T.drawer("d1")({}, a1, false)
	T.drawer("d1")({}, a2, false)
	T.pose = real
	eq(calls, 1, "one pose for layer a")
	eq(#R1.items.keys, 2, "both roots of board 1")
	eq(#R2.items.keys, 1, "board 2")
	local m1 = FakeDraw.drawn[#FakeDraw.drawn - 1].live.maps.a
	near(m1.e, 30, "posed")
end)

test("per tick: a value edit at the same place redraws (no stale pose)", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local r = root("r", { node("a", 0, 0, 10, 10) })
	local R = make_roots({ r })
	T.attach({ roots = R, did = "d1" })
	open(U, "d1")
	T.seek(500)
	local n = #R.items.keys
	T.edit(function(d)
		T.set_key(d, "a", "x", 500, 7)
	end)
	eq(#R.items.keys, n + 1, "redrawn after the edit")
	table.clear(FakeDraw.drawn)
	T.drawer("d1")({}, r, false)
	near(FakeDraw.drawn[1].live.maps.a.e, 7, "new value drawn")
	-- an in-place change announced through refresh is seen too
	T.session.doc.tracks.a.x[2].v = 9
	T.refresh()
	table.clear(FakeDraw.drawn)
	T.drawer("d1")({}, r, false)
	near(FakeDraw.drawn[1].live.maps.a.e, 9, "refresh recomputes")
end)

test("per tick: another Design's board does no work", function()
	local U, D = setup()
	D.rows.d1 = { data = T.encode(animated_doc()) }
	local peeks = 0
	local other = make_roots({ root("o", { node("a", 0, 0, 10, 10) }) })
	local peek = other.peek
	other.peek = function(...)
		peeks += 1
		return peek(...)
	end
	T.attach({ roots = other, did = "d2" })
	open(U, "d1")
	T.play()
	U.advance(200)
	eq(peeks, 0, "never read")
	eq(#other.items.keys, 0)
end)

test("time: an edit or reload under a running playhead keeps its place", function()
	local U, D, Sv = setup()
	local d = animated_doc()
	d.loop = true
	d.duration = 1000
	D.rows.d1 = { data = T.encode(d) }
	open(U, "d1")
	T.play()
	U.advance(2400) -- (third cycle, at ~400)
	local at = T.stats().pos
	near(at, 400, "third cycle", 10)
	-- loop off mid-run: the old clock is 2400 ms in, past the end; the place stays
	T.edit(function(doc)
		doc.loop = false
	end)
	U.advance(20)
	ok(T.stats().playing, "still playing")
	near(T.stats().pos, at + 20, "continues from its place", 10)
	-- an agent's rewrite with the same duration: no jump
	local agent = T.decode(T.encode(T.session.doc))
	agent.loop = true
	local before = T.stats().pos
	Sv.emit("timeline", { did = "d1", data = T.encode(agent) })
	U.advance(20)
	near(T.stats().pos, before + 20, "reload continues", 10)
	-- replace with a shorter duration: clamped, wrapped from there
	T.replace("d1", { duration = 300, loop = false, tracks = agent.tracks })
	ok(T.stats().pos <= 300, "clamped")
	U.advance(50)
	eq(T.stats().pos, 300, "ended at the new end")
	eq(T.stats().playing, false)
end)

test("time: playing from the end draws the start at once", function()
	local U, D = setup()
	local d = T.blank()
	d.duration = 1000
	d.loop = false
	T.set_key(d, "a", "x", 0, 50, "linear")
	T.set_key(d, "a", "x", 1000, 0)
	D.rows.d1 = { data = T.encode(d) }
	local r = root("r", { node("a", 0, 0, 10, 10) })
	local R = make_roots({ r })
	T.attach({ roots = R, did = "d1" })
	open(U, "d1")
	T.seek(1000)
	local n = #R.items.keys
	T.play()
	eq(#R.items.keys, n + 1, "start pose shown before the first tick")
end)

test("easing: Newton solve matches the reference bisection", function()
	local function reference(p, x)
		local x1, y1, x2, y2 = p[1], p[2], p[3], p[4]
		local function bx(u)
			return 3 * (1 - u) ^ 2 * u * x1 + 3 * (1 - u) * u ^ 2 * x2 + u ^ 3
		end
		local function by(u)
			return 3 * (1 - u) ^ 2 * u * y1 + 3 * (1 - u) * u ^ 2 * y2 + u ^ 3
		end
		local lo, hi, u = 0, 1, x
		for _ = 1, 60 do
			local v = bx(u)
			if v < x then
				lo = u
			else
				hi = u
			end
			u = (lo + hi) / 2
		end
		return by(u)
	end
	local curves = { { 0.25, 0.1, 0.25, 1 }, { 0.42, 0, 1, 1 }, { 0, 0, 0.58, 1 }, { 0.34, 1.56, 0.64, 1 },
		{ 1, 0, 0, 1 }, { 0, 1, 1, 0 }, { 0.9, -0.5, 0.1, 1.5 }, { 0, 0, 0, 0 }, { 1, 1, 1, 1 } }
	for ci, c in curves do
		for k = 0, 200 do
			local x = k / 200
			near(T.ease(c, x), reference(c, x), `curve {ci} at {x}`, 2e-4)
		end
	end
	local e = { 0.1, 0.2, 0.3, 1.4 }
	eq(T.ease(e, 0.5), T.ease(e, 0.5), "cached curve stable")
end)

-- ── assembled draw.luau (timeline_patch applied) ─────────────────────────

if type(DRAW_SRC) == "string" and #DRAW_SRC > 0 then
	local calls = {}
	local function recorder()
		return setmetatable({}, { __index = function(c, k)
			return function(_self, ...)
				table.insert(calls, { op = k, args = { ... } })
				return c
			end
		end })
	end
	local function new_path()
		local p = { pts = {} }
		local function add(self, ...)
			for _, v in { ... } do
				table.insert(self.pts, v)
			end
			return self
		end
		p.move, p.line, p.cubic, p.quad, p.rect, p.ellipse = add, add, add, add, add, add
		p.close = function(self)
			return self
		end
		return p
	end
	local fake_ui = setmetatable({ path = new_path, linear = function()
		return {}
	end, after = function() end }, { __index = function()
		return function()
			return new_path()
		end
	end })
	local chunk = assert(loadstring(DRAW_SRC, "=tab/draw.luau"))
	local Speed = nil
	setfenv(chunk, setmetatable({
		ui = fake_ui,
		require = function(path: string): any
			if path == "./speed" then
				if not Speed then
					local sc = assert(loadstring(assert(SPEED_SRC, "speed source"), "=tab/speed.luau"))
					Speed = sc()
				end
				return Speed
			end
			if path == "./streaming" then
				-- (board streaming: idle in these checks)
				return setmetatable({ queue = function()
					return function() end
				end }, { __index = function()
					return function() end
				end })
			end
			assert(path == "./motion", "draw.luau requires " .. path)
			return setmetatable({ frame = function() end, board = function(f, ...) f(...) end }, { __index = function()
				return function() end
			end })
		end,
	}, { __index = getfenv(1) }))
	local ok_d, Draw = pcall(chunk)
	if not ok_d then
		failures += 1
		print("FAIL assembled draw.luau did not load: " .. tostring(Draw))
	else
		local function fills(r, live)
			table.clear(calls)
			Draw.draw_root(recorder(), r, live)
			local out = {}
			for _, c in calls do
				if c.op == "fill" then
					table.insert(out, { pts = c.args[1].pts, paint = c.args[2] })
				end
			end
			return out
		end
		local function run(name, f)
			T.reset()
			local U, D, Sv = setup()
			T.use({ ui = U, db = D, draw = Draw, service = function()
				return Sv
			end })
			local okf, err = pcall(f, U, D)
			if okf then
				passed += 1
			else
				failures += 1
				print("FAIL " .. name .. ": " .. tostring(err))
			end
		end
		run("assembled draw: opacity fades the node and its children", function(U, D)
			local d = T.blank()
			T.set_key(d, "frame", "opacity", 0, 0.5)
			D.rows.d1 = { data = T.encode(d) }
			open(U, "d1")
			local r = root("r", { node("frame", 0, 0, 100, 100, { n = 1 }), node("kid", 10, 10, 10, 10) })
			local rest = fills(r, false)
			local posed = fills(r, T.live_for(r, false, "d1"))
			eq(#rest, 2, "two fills")
			eq(#posed, 2, "two fills posed")
			eq(rest[1].paint, "#ff0000", "rest colour")
			ok(posed[1].paint ~= rest[1].paint, "parent faded: " .. tostring(posed[1].paint))
			eq(posed[1].paint, posed[2].paint, "child faded alike")
			eq(r.nodes[1].op, nil, "Design's node untouched")
		end)
		run("assembled draw: x/y move the node and its children", function(U, D)
			local d = T.blank()
			T.set_key(d, "frame", "x", 0, 30)
			T.set_key(d, "frame", "y", 0, -5)
			D.rows.d1 = { data = T.encode(d) }
			open(U, "d1")
			local r = root("r", { node("frame", 0, 0, 100, 100, { n = 1 }), node("kid", 10, 10, 10, 10) })
			local rest = fills(r, false)
			local posed = fills(r, T.live_for(r, false, "d1"))
			near(posed[1].pts[1] - rest[1].pts[1], 30, "parent x")
			near(posed[1].pts[2] - rest[1].pts[2], -5, "parent y")
			near(posed[2].pts[1] - rest[2].pts[1], 30, "child carried x")
		end)
		print("timeline: assembled checks ran")
	end
else
	print("timeline: no draw.luau source after -a, assembled checks skipped")
end

print(`timeline: {passed} passed, {failures} failed`)
if failures > 0 then
	error("timeline tests failed")
end
