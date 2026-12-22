--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Live shader fills (overlay/tab/motion.luau) under a fake clock, service
-- and board: frames, backpressure, fairness, frame rate, visibility, the
-- hidden window, pause, unmount, errors. Then, against an assembled tree with
-- live_patch.py applied, the scene's `live` paint and the board's drawing.
-- Run from the checkout root after assembly:
--   luau design-lab/tests/motion_test.luau -a "$(cat design-lab/build/design-lab/tab/draw.luau)"
-- (design-lab/tests/motion_patch_test.py assembles a scratch copy and runs it.)

local DRAW_SRC = ...
local OVERLAY = "../overlay/tab/"
local BUILD = "../build/design-lab/"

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

-- ── fakes ────────────────────────────────────────────────────────────────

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

local function make_ui()
	local U = { t = 0, timers = {}, decodes = 0 }
	function U.now()
		return U.t
	end
	function U.after(ms, fn)
		table.insert(U.timers, { at = U.t + math.max(0, ms), fn = fn, n = #U.timers })
	end
	function U.batch(fn)
		fn()
	end
	function U.decode_image(b64)
		local p = {}
		function p:after(okf, errf)
			U.decodes += 1
			U.after(2, function()
				if string.find(b64, "BAD", 1, true) then
					errf("decode failed")
				else
					okf({ bitmap = b64 })
				end
			end)
			return p
		end
		return p
	end
	-- Runs timers due within `ms`, in time order.
	function U.advance(ms)
		local stop = U.t + ms
		while true do
			local best, bi = nil, nil
			for i, tm in U.timers do
				if tm.at <= stop and (best == nil or tm.at < best.at) then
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

-- A service whose `live_frame` answers after `delay` ms (or never, when
-- `hold`), with `reply(id, time)` as the answer.
local function make_service(U)
	local S = { calls = {}, delay = 20, hold = false, pending = {}, delays = {} }
	function S.reply(id, time)
		return { base64 = `frame:{id}:{time}` }
	end
	function S.call(_self, method, args, opts)
		table.insert(S.calls, { method = method, id = args.id, time = args.time, at = U.t, opts = opts, wait = args.wait, text = args.text, uniforms = args.uniforms })
		local p = {}
		function p:after(okf, errf)
			if S.throw then
				error("service gone")
			end
			local entry = { ok = okf, err = errf, id = args.id, time = args.time }
			if S.hold then
				table.insert(S.pending, entry)
			else
				U.after(S.delays[args.id] or S.delay, function()
					if S.fail_with then
						errf(S.fail_with)
					else
						okf(S.reply(args.id, args.time))
					end
				end)
			end
			return p
		end
		return p
	end
	return S
end

local function make_roots(list)
	local items = {}
	for i, r in list do
		items[i] = { id = r.id, k = i }
	end
	local R = { list = list, log = {} }
	R.items = {
		peek = function()
			return items
		end,
		set_key = function(_self, path, v)
			items[path[1]][path[2]] = v
			table.insert(R.log, { i = path[1], v = v })
			if R.on_bump then
				R.on_bump(path[1])
			end
		end,
	}
	function R.peek(_self)
		return R.list
	end
	function R.get(_self)
		return R.list
	end
	function R.replace(i, root)
		R.list = table.clone(R.list)
		R.list[i] = root
		items[i] = { id = root.id, k = i + 100 }
	end
	return R
end

local function root(id, x, y, lives)
	local fill = {}
	for _, l in lives do
		table.insert(fill, { k = "image", src = "img:poster-" .. l, mode = "cover", live = l })
	end
	return {
		id = id,
		nodes = {
			{ id = id, t = "frame", box = { x = x, y = y, w = 400, h = 300 }, fill = { { k = "solid", color = "#ffffffff" } } },
			{ id = id .. "-bg", p = id, t = "rect", box = { x = x + 10, y = y + 10, w = 200, h = 100 }, fill = fill },
		},
	}
end

-- zgx's states are userdata, and so may be what they hand out: a proxy
-- that reads through to `t` (newproxy, no `type(x) == "table"`).
local function proxy(t)
	local u = newproxy(true)
	local mt = getmetatable(u)
	mt.__index = function(_, k)
		local v = t[k]
		if type(v) == "table" and k ~= "peek" then
			return proxy(v)
		end
		return v
	end
	mt.__newindex = t
	return u
end
local function udstate(v)
	local s = state(v)
	local u = newproxy(true)
	getmetatable(u).__index = {
		get = function()
			return proxy(s.v)
		end,
		peek = function()
			return proxy(s.v)
		end,
		set = function(_self, x)
			s.v = x
		end,
	}
	return u
end

local function rig(Motion, roots_list, opts)
	opts = opts or {}
	local U = make_ui()
	local S = make_service(U)
	local win = { shown = true, active = true }
	Motion.reset()
	Motion.use({
		ui = U,
		service = function()
			return S
		end,
		window = function()
			return win
		end,
	})
	local R = make_roots(roots_list)
	local mk = if opts.userdata then udstate else state
	local view = mk(opts.view or { x = 0, y = 0, zoom = 1 })
	local size = mk(opts.size or { w = 1200, h = 800 })
	if opts.userdata then
		-- (the board's items: a userdata state whose value is one too)
		local plain = R.items
		local u = newproxy(true)
		getmetatable(u).__index = {
			peek = function()
				return proxy(plain.peek())
			end,
			set_key = function(_self, path, v)
				plain.set_key(plain, path, v)
			end,
		}
		R.items = u
	end
	local rg = { U = U, S = S, R = R, win = win, view = view, size = size, drawing = true, draws = 0 }
	-- (the board draws a bumped item on its next frame, reading its frames)
	R.on_bump = function(i)
		U.after(1, function()
			local r = R.list[i]
			if not rg.drawing or not r then
				return
			end
			rg.draws += 1
			Motion.board(function()
				for _, node in r.nodes do
					for _, p in node.fill or {} do
						if p.live then
							Motion.frame(p.live)
						end
					end
				end
			end)
		end)
	end
	rg.detach = Motion.attach({ roots = R, view = view, size = size })
	return rg
end

local function count(calls, id)
	local n = 0
	for _, c in calls do
		if c.id == id then
			n += 1
		end
	end
	return n
end

-- ── motion.luau, alone ───────────────────────────────────────────────────

local function unit(Motion, label)
	local function t(name, f)
		test(label .. ": " .. name, f)
	end

	t("ids from urls", function()
		eq(Motion.id_of("lab:shader/aurora"), "shader/aurora")
		eq(Motion.id_of("lab:preset/aurora-1"), "preset/aurora-1")
		eq(Motion.id_of("lab:kit/halo-lib"), nil, "kit")
		eq(Motion.id_of("lab:shader/a b"), nil, "space")
		eq(Motion.id_of("lab:shader/../x"), nil, "dots")
		eq(Motion.id_of("x lab:shader/aurora"), nil, "prefix")
		eq(Motion.id_of("/home/a.png"), nil, "file")
		eq(Motion.id_of(nil), nil, "nil")
	end)

	t("static materials draw once for each uniform variant and stay ready", function()
		Motion.stills["shader/paper"] = true
		local a = 'shader/paper\n\n{"u_color":"#000000"}'
		local b = 'shader/paper\n\n{"u_color":"#ffffff"}'
		local r = rig(Motion, {root("s1",0,0,{a,b}), root("s2",120,0,{a})})
		r.U.advance(5000)
		eq(#r.S.calls, 2)
		eq(Motion.stats().streams[a].frames,1)
		eq(Motion.stats().streams[b].frames,1)
		eq(Motion.status().state,"playing")
		r.detach()
	end)

	t("a visible shader gets frames and its item draws again", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.U.advance(100)
		ok(#r.S.calls >= 1, "asked for a frame")
		local c = r.S.calls[1]
		eq(c.method, "live_frame")
		eq(c.id, "shader/aurora")
		eq(type(c.time), "number")
		ok(c.time >= 0 and c.time < 0.05, "time starts near 0")
		local st = Motion.stats().streams["shader/aurora"]
		ok(st and st.frames >= 1, "decoded a frame")
		ok(#r.R.log >= 1, "board item bumped")
		eq(r.R.log[1].i, 1)
		-- the board draws the frame; anything else (screenshots) the poster
		eq(Motion.frame("shader/aurora"), nil, "outside a board")
		local seen
		Motion.board(function(a, b)
			eq(a, "c")
			eq(b, 2)
			seen = Motion.frame("shader/aurora")
		end, "c", 2)
		ok(type(seen) == "table" and string.find(seen.bitmap, "frame:shader/aurora", 1, true), "frame on the board")
		eq(Motion.frame("shader/aurora"), nil, "after the board")
		-- an error in the board's drawing is raised, and the depth restored
		local okb = pcall(Motion.board, function()
			error("boom")
		end)
		eq(okb, false)
		eq(Motion.frame("shader/aurora"), nil, "depth restored")
		r.detach()
	end)

	t("streams only visible layers of a tall screen including repeated fills", function()
        local page = root("page", 0, 0, { "shader/top" })
        page.nodes[1].box.h = 6500
        table.insert(page.nodes, root("a", 0, 2700, { "shader/middle" }).nodes[2])
        table.insert(page.nodes, root("b", 0, 6100, { "shader/top" }).nodes[2])
        local r = rig(Motion, {page})
        r.U.advance(700)
        ok(count(r.S.calls, "shader/top") > 0)
        eq(count(r.S.calls, "shader/middle"), 0)
        r.view:set({x=0,y=-2600,zoom=1})
        r.U.advance(700)
        local n = count(r.S.calls, "shader/top")
        r.U.advance(300)
        eq(count(r.S.calls, "shader/top"), n)
        ok(count(r.S.calls, "shader/middle") > 0)
        r.view:set({x=0,y=-6000,zoom=1})
        r.U.advance(700)
        ok(count(r.S.calls, "shader/top") > n)
        r.detach()
    end)

	t("zgx userdata states: frames and redraws", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }), root("s2", 5000, 0, { "shader/far" }) }, { userdata = true })
		ok(type(r.view) == "userdata" and type(r.R.items) == "userdata", "fakes are userdata")
		r.U.advance(500)
		ok(count(r.S.calls, "shader/aurora") > 0, "asked for frames")
		eq(count(r.S.calls, "shader/far"), 0, "off screen through userdata view")
		ok(#r.R.log > 0, "item redrawn")
		for _, b in r.R.log do
			eq(b.i, 1, "only the visible root redraws")
		end
		r.view:set({ x = -4800, y = 0, zoom = 1 })
		r.U.advance(1000)
		ok(count(r.S.calls, "shader/far") > 0, "panned in through userdata view")
		r.detach()
	end)

	t("only live_frame calls, never an edit", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora", "preset/aurora-1" }) })
		r.U.advance(2000)
		for _, c in r.S.calls do
			eq(c.method, "live_frame")
		end
		ok(count(r.S.calls, "preset/aurora-1") > 0, "presets animate")
		r.detach()
	end)

	t("one request in flight per shader, MAX_INFLIGHT in all", function()
		local lives = { "shader/a", "shader/b", "shader/c", "shader/d", "shader/e" }
		local r = rig(Motion, { root("s1", 0, 0, lives) })
		r.S.hold = true
		r.U.advance(3000)
		eq(#r.S.calls, Motion.MAX_INFLIGHT, "held calls")
		local ids = {}
		for _, c in r.S.calls do
			ok(not ids[c.id], "two at once for " .. c.id)
			ids[c.id] = true
		end
		r.detach()
	end)

	t("fair: every visible shader moves", function()
		local lives = { "shader/a", "shader/b", "shader/c", "shader/d", "shader/e" }
		local r = rig(Motion, { root("s1", 0, 0, lives), root("s2", 500, 0, { "shader/f" }) })
		r.S.delay = 30
		r.U.advance(4000)
		local lo, hi = math.huge, 0
		for _, id in { "shader/a", "shader/b", "shader/c", "shader/d", "shader/e", "shader/f" } do
			local n = count(r.S.calls, id)
			lo, hi = math.min(lo, n), math.max(hi, n)
		end
		ok(lo > 0, "a shader got no frame")
		ok(hi - lo <= 2, `uneven: {lo}..{hi}`)
		r.detach()
	end)

	t("frame rate: at most FPS in front, SLOW_FPS behind", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.delay = 1
		r.U.advance(10000)
		local n = count(r.S.calls, "shader/aurora")
		ok(n <= Motion.FPS * 10 + 2, `too fast: {n} in 10 s`)
		ok(n >= 12 * 10, `too slow: {n} in 10 s`)
		r.win.active = false
		local before = #r.S.calls
		r.U.advance(10000)
		local m = #r.S.calls - before
		ok(m <= Motion.SLOW_FPS * 10 + 2, `inactive too fast: {m}`)
		ok(m >= Motion.SLOW_FPS * 10 * 0.75, `inactive too slow: {m}`)
		r.detach()
	end)

	t("a slow renderer: at most DEPTH frames ahead, pipelined", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.hold = true
		r.U.advance(3000)
		eq(#r.S.calls, Motion.DEPTH, "asked ahead")
		r.detach()
		local r2 = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r2.S.delay = 300
		r2.U.advance(3000)
		local n = count(r2.S.calls, "shader/aurora")
		ok(n <= 22 and n >= 15, `slow renderer: {n}`)
		ok(Motion.stats().streams["shader/aurora"].frames >= 14, "frames keep coming")
		r2.detach()
	end)

	t("off screen: nothing; panned in: frames", function()
		local r = rig(Motion, { root("s1", 5000, 5000, { "shader/aurora" }) })
		r.U.advance(2000)
		eq(#r.S.calls, 0, "off screen")
		r.view:set({ x = -4900, y = -4900, zoom = 1 })
		r.U.advance(1000)
		ok(#r.S.calls > 0, "after panning in")
		-- zoomed far out it is still in view
		r.view:set({ x = 0, y = 0, zoom = 0.05 })
		local before = #r.S.calls
		r.U.advance(1000)
		ok(#r.S.calls > before, "zoomed out")
		r.detach()
	end)

	t("a miniature streamed paint stops repainting and wakes on zoom", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) }, {view={x=0,y=0,zoom=0.02}})
		r.U.advance(1000)
		eq(#r.S.calls, 0)
		r.view:set({x=0,y=0,zoom=1})
		Motion.interact()
		r.U.advance(450)
		ok(#r.S.calls > 0, "zoom resumes playback")
		r.detach()
	end)

	t("roots without shaders: no calls, idle", function()
		local plain = { id = "p", nodes = { { id = "p", t = "frame", box = { x = 0, y = 0, w = 10, h = 10 }, fill = { { k = "image", src = "img:x" } } } } }
		local r = rig(Motion, { plain })
		r.U.advance(3000)
		eq(#r.S.calls, 0)
		eq(Motion.has_live({ plain }), false)
		eq(Motion.has_live({ root("s", 0, 0, { "shader/x" }) }), true)
		r.detach()
	end)

	t("hidden window: no calls; shown again: frames", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.win.shown = false
		r.U.advance(5000)
		eq(#r.S.calls, 0, "hidden")
		ok(#r.U.timers <= 1, "one slow timer while hidden")
		r.win.shown = true
		r.U.advance(1500)
		ok(#r.S.calls > 0, "shown again")
		r.detach()
	end)

	t("pause: no calls, late frames dropped, time frozen; play continues", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.delay = 50
		r.U.advance(1000)
		-- a request is out; pause before it lands
		r.S.hold = true
		r.U.advance(100)
		Motion.set_playing(false)
		local frames = Motion.stats().streams["shader/aurora"].frames
		local paused_time = Motion.elapsed()
		for _, p in r.S.pending do
			p.ok(r.S.reply(p.id, p.time))
		end
		r.S.pending = {}
		r.S.hold = false
		local calls = #r.S.calls
		r.U.advance(5000)
		eq(#r.S.calls, calls, "calls while paused")
		eq(Motion.stats().streams["shader/aurora"].frames, frames, "late frame dropped")
		eq(Motion.elapsed(), paused_time, "time frozen")
		ok(Motion.stats().streams["shader/aurora"].bitmap ~= nil, "keeps its frame")
		Motion.set_playing(true)
		r.U.advance(200)
		ok(#r.S.calls > calls, "plays again")
		local c = r.S.calls[calls + 1]
		ok(math.abs(c.time - paused_time) < 0.05, `continues from {paused_time}, got {c.time}`)
		r.detach()
	end)

	t("unmount: the loop stops, frames go, late answers ignored", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.U.advance(500)
		r.S.hold = true
		r.U.advance(100)
		r.detach()
		eq(Motion.stats().canvases, 0)
		eq(Motion.stats().looping, false)
		eq(next(Motion.stats().streams), nil, "frames let go")
		local bumps = #r.R.log
		for _, p in r.S.pending do
			p.ok(r.S.reply(p.id, p.time))
		end
		local calls = #r.S.calls
		r.U.advance(5000)
		eq(#r.S.calls, calls, "calls after unmount")
		eq(#r.R.log, bumps, "bumps after unmount")
		eq(#r.U.timers, 0, "no timer left")
	end)

	t("two boards: one unmounted, the other goes on", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		local R2 = make_roots({ root("t1", 0, 0, { "shader/aurora" }) })
		local d2 = Motion.attach({ roots = R2, view = state({ x = 0, y = 0, zoom = 1 }), size = state({ w = 800, h = 600 }) })
		r.U.advance(500)
		ok(#R2.log > 0 and #r.R.log > 0, "both boards draw")
		r.detach()
		local calls = #r.S.calls
		r.U.advance(500)
		ok(#r.S.calls > calls, "second board goes on")
		d2()
	end)

	t("errors back off; a good frame resets", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.delay = 1
		function r.S.reply()
			return { error = "no renderer" }
		end
		r.U.advance(10000)
		local n = #r.S.calls
		ok(n >= 3 and n <= 12, `backoff calls: {n}`)
		ok(Motion.stats().streams["shader/aurora"].errors >= 3, "counted")
		function r.S.reply(id, time)
			return { base64 = `frame:{id}:{time}` }
		end
		r.U.advance(40000)
		eq(Motion.stats().streams["shader/aurora"].errors, 0, "reset")
		r.detach()
	end)

	t("rejected calls, decode failures and a throwing service back off", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.fail_with = "offline: no service"
		r.U.advance(3000)
		local n = #r.S.calls
		ok(n >= 2 and n <= 6, `rejections: {n}`)
		r.S.fail_with = nil
		function r.S.reply()
			return { base64 = "BAD" }
		end
		r.U.advance(40000)
		ok(Motion.stats().streams["shader/aurora"].errors >= 1, "decode failure counted")
		r.detach()
		local r2 = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r2.S.throw = true
		r2.U.advance(3000)
		ok(#r2.S.calls <= 6, "throwing service backs off")
		r2.detach()
	end)

	t("a lost request times out and is asked again", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.hold = true
		r.U.advance(Motion.TIMEOUT_MS - 100)
		eq(#r.S.calls, Motion.DEPTH)
		ok(r.S.calls[1].opts.timeout * 1000 == Motion.TIMEOUT_MS, "call timeout")
		ok(r.S.calls[1].wait < Motion.TIMEOUT_MS / 1000, "the service gives up first")
		r.U.advance(2500)
		ok(#r.S.calls > Motion.DEPTH, "asked again after the timeout")
		-- the late answer to the first is ignored
		local first = r.S.pending[1]
		first.ok(r.S.reply(first.id, first.time))
		r.U.advance(10)
		eq(Motion.stats().streams["shader/aurora"].frames, 0, "stale answer ignored")
		r.detach()
	end)

	t("an edited root (a new table) is read again", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.U.advance(500)
		r.R.replace(1, root("s1", 0, 0, { "shader/other" }))
		r.U.advance(1000)
		ok(count(r.S.calls, "shader/other") > 0, "new shader animates")
		local calls = count(r.S.calls, "shader/aurora")
		r.U.advance(1000)
		eq(count(r.S.calls, "shader/aurora"), calls, "old shader stops")
		-- and its last frame is let go after KEEP_MS
		r.U.advance(Motion.KEEP_MS + 1000)
		eq(Motion.stats().streams["shader/aurora"], nil, "let go")
		r.detach()
	end)

	t("paused before mounting: nothing until play", function()
		Motion.reset()
		Motion.set_playing(false)
		local U = make_ui()
		local S = make_service(U)
		Motion.use({ ui = U, service = function()
			return S
		end, window = function()
			return { shown = true, active = true }
		end })
		local R = make_roots({ root("s1", 0, 0, { "shader/aurora" }) })
		local d = Motion.attach({ roots = R, view = state({ x = 0, y = 0, zoom = 1 }), size = state({ w = 800, h = 600 }) })
		U.advance(2000)
		eq(#S.calls, 0)
		Motion.set_playing(true)
		U.advance(200)
		ok(#S.calls > 0)
		ok(S.calls[1].time < 0.05, "starts at 0")
		d()
	end)

	t("no decode_image (older zgx): never asks", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.detach()
		r.U.decode_image = nil
		local d = Motion.attach({ roots = r.R, view = r.view, size = r.size })
		r.U.advance(2000)
		eq(#r.S.calls, 0)
		d()
	end)

	t("a lone fast shader plays near FPS, pipelined", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/silk" }) })
		r.S.delay = 25
		r.U.advance(5000)
		local frames = Motion.stats().streams["shader/silk"].frames
		ok(frames >= 45 * 5, `lone shader: {frames} frames in 5 s`)
		ok(frames <= Motion.FPS * 5 + 4, `over FPS: {frames}`)
		eq(Motion.status().state, "playing")
		r.detach()
	end)

	t("two live fills at once (silk + color-field): neither starves, one slow", function()
		local r = rig(Motion, { root("day", 0, 0, { "shader/silk", "shader/color-field" }) })
		r.S.delays["shader/silk"] = 120
		r.S.delays["shader/color-field"] = 15
		r.U.advance(6000)
		local silk = Motion.stats().streams["shader/silk"].frames
		local field = Motion.stats().streams["shader/color-field"].frames
		ok(silk >= 30, `silk starved: {silk}`)
		ok(field >= 100, `color-field starved: {field}`)
		ok(field <= Motion.MULTI_FPS * 6 + 4, `color-field over MULTI_FPS: {field}`)
		-- and the same with variants of one shader (live_key ids)
		local a = 'shader/silk\nLab\n{"u_a":1}'
		local b = 'shader/silk\n\n{"u_a":2}'
		local r2 = rig(Motion, { root("v", 0, 0, { a, b }) })
		r2.U.advance(3000)
		ok(count(r2.S.calls, "shader/silk") > 20, "variants asked")
		local texts = {}
		for _, c in r2.S.calls do
			texts[tostring(c.text) .. "|" .. tostring(c.uniforms)] = true
		end
		ok(texts['Lab|{"u_a":1}'] and texts['|{"u_a":2}'], "mask and uniforms sent per variant")
		ok(Motion.stats().streams[a].frames > 10 and Motion.stats().streams[b].frames > 10, "both variants move")
		r2.detach()
		r.detach()
	end)

	t("frames landing out of order: the newest stays", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.hold = true
		r.U.advance(100)
		eq(#r.S.pending, 2)
		local first, second = r.S.pending[1], r.S.pending[2]
		second.ok({ base64 = "frame:new" })
		r.U.advance(5)
		first.ok({ base64 = "frame:old" })
		r.U.advance(5)
		eq(Motion.stats().streams["shader/aurora"].bitmap.bitmap, "frame:new")
		r.detach()
	end)

	t("status: loading until the first frame, then playing; paused", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.hold = true
		r.U.advance(50)
		eq(Motion.status().state, "loading")
		eq(Motion.status_word(Motion.status()), "Loading")
		r.S.hold = false
		for _, p in r.S.pending do
			p.ok(r.S.reply(p.id, p.time))
		end
		r.S.pending = {}
		r.U.advance(100)
		eq(Motion.status().state, "playing")
		eq(Motion.status_word(Motion.status()), nil)
		-- the renderer stalls: catching up, not a quiet frozen poster
		r.S.hold = true
		r.U.advance(Motion.STALL_MS + 300)
		eq(Motion.status().state, "loading")
		eq(Motion.status_word(Motion.status()), "Catching up")
		Motion.set_playing(false)
		eq(Motion.status().state, "paused")
		r.detach()
	end)

	t("an invalid shader stops asking and says so; Play retries", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/bad.id" }) })
		r.S.delay = 1
		function r.S.reply()
			return { error = "No live shader for shader/bad.id", kind = "invalid" }
		end
		r.U.advance(5000)
		eq(#r.S.calls, 1, "asked once")
		eq(Motion.status().state, "invalid")
		eq(Motion.status_word(Motion.status()), "Can't play")
		eq(Motion.status().message, "No live shader for shader/bad.id")
		Motion.set_playing(false)
		Motion.set_playing(true)
		r.U.advance(100)
		eq(#r.S.calls, 2, "retried after Play")
		-- a renderer that keeps failing to draw one turns invalid too
		function r.S.reply()
			return { error = "Unable to play this shader", kind = "failed" }
		end
		Motion.set_playing(false)
		Motion.set_playing(true)
		r.U.advance(20000)
		eq(Motion.status().state, "invalid")
		local n = #r.S.calls
		r.U.advance(10000)
		eq(#r.S.calls, n, "stopped")
		r.detach()
	end)

	t("no renderer: says so, looks again cheaply, recovers by itself", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.delay = 1
		function r.S.reply()
			return { error = "Start the local renderer", kind = "unavailable" }
		end
		r.U.advance(10000)
		eq(Motion.status().state, "unavailable")
		eq(Motion.status_word(Motion.status()), "Renderer off")
		local n = #r.S.calls
		ok(n >= 4 and n <= 7, `retries: {n}`)
		function r.S.reply(id, time)
			return { base64 = `frame:{id}:{time}` }
		end
		r.U.advance(Motion.RETRY_MS + 200)
		eq(Motion.status().state, "playing", "recovered")
		r.detach()
	end)

	t("busy, superseded and slow replies are asked again soon, no backoff", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.delay = 1
		local kinds = { "busy", "superseded", "timeout" }
		local k = 0
		function r.S.reply()
			k += 1
			return { error = "later", kind = kinds[k % 3 + 1] }
		end
		r.U.advance(3000)
		ok(#r.S.calls >= 15, `asked again: {#r.S.calls}`)
		eq(Motion.stats().streams["shader/aurora"].errors, 0, "not counted as errors")
		eq(Motion.status().state, "loading")
		r.detach()
	end)

	t("a board that stops drawing (background tab) gets a probe rate; drawn again: full rate", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		r.S.delay = 5
		r.U.advance(1000)
		ok(r.draws > 10, "board drew")
		r.drawing = false
		r.U.advance(Motion.UNSEEN_MS + 500)
		ok(Motion.stats().streams["shader/aurora"].unseen, "unseen")
		local before = #r.S.calls
		r.U.advance(5000)
		local m = #r.S.calls - before
		ok(m <= 5000 / Motion.PROBE_MS + 2, `probe rate: {m}`)
		eq(Motion.status().state, "playing", "no alarm for a tab in the background")
		r.drawing = true
		r.U.advance(Motion.PROBE_MS + 100)
		before = #r.S.calls
		r.U.advance(1000)
		ok(#r.S.calls - before > 30, `full rate again: {#r.S.calls - before}`)
		r.detach()
	end)

	t("speed: 1× default, cycles 1 2 4 8 0.5, time continuous, pause unaffected", function()
		local r = rig(Motion, { root("s1", 0, 0, { "shader/aurora" }) })
		eq(Motion.speed, 1)
		eq(Motion.speed_label(Motion.speed), "1×")
		r.U.advance(1000)
		local t1 = Motion.elapsed()
		ok(math.abs(t1 - 1) < 0.01, `1× after 1 s: {t1}`)
		Motion.cycle_speed()
		eq(Motion.speed, 2)
		ok(math.abs(Motion.elapsed() - t1) < 1e-9, "no jump on a switch")
		r.U.advance(1000)
		ok(math.abs(Motion.elapsed() - 3) < 0.01, `2×: {Motion.elapsed()}`)
		local seen = {}
		for _ = 1, 5 do
			Motion.cycle_speed()
			table.insert(seen, Motion.speed_label(Motion.speed))
		end
		eq(table.concat(seen, " "), "4× 8× 0.5× 1× 2×")
		Motion.set_speed(8)
		local before = Motion.elapsed()
		r.U.advance(500)
		ok(math.abs(Motion.elapsed() - before - 4) < 0.01, "8× runs eight times faster")
		-- frames ask for the scaled time
		local last = r.S.calls[#r.S.calls]
		ok(math.abs(last.time - Motion.elapsed()) < 0.6, "frames carry the shader time")
		-- paused: frozen whatever the speed; play continues from there
		Motion.set_playing(false)
		local frozen = Motion.elapsed()
		Motion.set_speed(0.5)
		r.U.advance(2000)
		eq(Motion.elapsed(), frozen, "paused stays frozen")
		Motion.set_playing(true)
		r.U.advance(1000)
		ok(math.abs(Motion.elapsed() - frozen - 0.5) < 0.01, `0.5× after play: {Motion.elapsed() - frozen}`)
		Motion.set_speed(-1)
		Motion.set_speed(0)
		eq(Motion.speed, 0.5, "ignores non-positive speeds")
		r.detach()
		Motion.reset()
		eq(Motion.speed, 1, "reset: 1×")
	end)

	t("toggle flips playing", function()
		Motion.reset()
		Motion.toggle()
		eq(Motion.playing, false)
		Motion.toggle()
		eq(Motion.playing, true)
	end)
end

unit(require(OVERLAY .. "motion"), "overlay")

-- ── against the assembled tree (live_patch.py applied) ───────────────────

local okScene, Scene = pcall(require, BUILD .. "engine/scene")
local patched = false
if okScene then
	local ps = Scene.paints({ type = "image", url = "lab:shader/aurora", mode = "cover" }, { ["lab:shader/aurora"] = "img:k1" })
	patched = ps ~= nil and ps[1].live ~= nil
end

if not patched then
	print("motion: build not patched with live_patch.py, assembled checks skipped")
else
	local BMotion = require(BUILD .. "tab/motion")
	unit(BMotion, "build")

	test("scene: live ids beside the resolved picture", function()
		local imgs = { ["lab:shader/aurora"] = "img:k1", ["lab:preset/aurora-1"] = "img:k2", ["lab:kit/x"] = "img:k3" }
		local ps = Scene.paints({
			{ type = "image", url = "lab:shader/aurora", mode = "cover" },
			{ type = "image", url = "lab:preset/aurora-1" },
			{ type = "image", url = "lab:kit/x" },
			{ type = "image", url = "lab:shader/missing" },
			{ type = "image", url = "/home/a.png" },
			{ type = "image", url = "lab:shader/a b" },
			{ type = "color", color = "#ff0000" },
		}, imgs)
		eq(ps[1].src, "img:k1")
		eq(ps[1].live, "shader/aurora")
		eq(ps[2].live, "preset/aurora-1")
		eq(ps[3].live, nil, "kit")
		eq(ps[4].live, "shader/missing", "no poster still animates")
		eq(ps[4].src, "missing:lab:shader/missing")
		eq(ps[5].live, nil, "file")
		eq(ps[6].live, nil, "bad id")
	end)

    test("each live variant gets the original picture and a distinct clock key", function()
        local id = "lab:shader/aurora"
        local ps = Scene.paints({
            {type="image", url=id, [SavedNames.KEY]={liveText="Lab", shader={uniforms={u_color="#ff0033", u_a={1,2}}}}},
            {type="image", url=id, [SavedNames.KEY]={shader={uniforms={u_a=0.5}}}},
            {type="image", url=id, [SavedNames.KEY]={shader={uniforms={bogus="untrusted"}}}},
        }, {[id]="img:k"})
        eq(ps[1].src, ps[2].src)
        eq(ps[1].live, 'shader/aurora\nLab\n{"u_a":[1,2],"u_color":"#ff0033"}')
        eq(ps[2].live, 'shader/aurora\n\n{"u_a":0.5}')
        eq(ps[3].live, "shader/aurora")
    end)

    -- draw.luau with a recording canvas
	local calls = {}
	local function recorder()
		local c = {}
		setmetatable(c, { __index = function(_, k)
			return function(_self, ...)
				table.insert(calls, { op = k, args = { ... } })
				return c
			end
		end })
		return c
	end
	local pathobj = setmetatable({}, { __index = function(t)
		return function()
			return t
		end
	end })
	local fake_ui = setmetatable({ path = function()
		return pathobj
	end, linear = function()
		return {}
	end, after = function() end }, { __index = function()
		return function()
			return pathobj
		end
	end })
	-- (draw.luau reads the global `ui`, which a required module can't be
	-- given here: its source comes after -a and runs with one.)
	local Draw = nil
	if type(DRAW_SRC) == "string" and #DRAW_SRC > 0 then
		local chunk = assert(loadstring(DRAW_SRC, "=tab/draw.luau"))
		setfenv(chunk, setmetatable({
			ui = fake_ui,
			require = function(path: string): any
				if path == "./streaming" then return require(BUILD .. "tab/streaming") end
				if path == "./speed" then return require(BUILD .. "tab/speed") end
				assert(path == "./motion", "draw.luau requires " .. path)
				return BMotion
			end,
		}, { __index = getfenv(1) }))
		Draw = chunk()
	else
		print("motion: no draw.luau source after -a, drawing checks skipped")
	end

	if Draw then test("draw: the board shows the live frame, elsewhere the poster", function()
		-- a frame for shader/aurora, through the build's motion module
		local U = make_ui()
		local S = make_service(U)
		BMotion.reset()
		BMotion.use({ ui = U, service = function()
			return S
		end, window = function()
			return { shown = true, active = true }
		end })
		local r = root("s1", 0, 0, { "shader/aurora" })
		local R = make_roots({ r })
		local d = BMotion.attach({ roots = R, view = state({ x = 0, y = 0, zoom = 1 }), size = state({ w = 800, h = 600 }) })
		U.advance(200)
		ok(BMotion.stats().streams["shader/aurora"].frames > 0, "frame decoded")
		Draw.images["poster-shader/aurora"] = { bitmap = "POSTER" }
		local function drawn(on_board: boolean): any
			table.clear(calls)
			local c = recorder()
			if on_board then
				BMotion.board(Draw.draw_root, c, r, false)
			else
				Draw.draw_root(c, r, false)
			end
			for _, call in calls do
				if call.op == "image" then
					return call.args[1]
				end
			end
			return nil
		end
		local live = drawn(true)
		ok(type(live) == "table" and string.find(live.bitmap, "frame:shader/aurora", 1, true), "board draws the frame: " .. tostring(live and live.bitmap))
		local still = drawn(false)
		ok(type(still) == "table" and still.bitmap == "POSTER", "elsewhere the poster")
		BMotion.set_playing(false)
		local paused = drawn(true)
		ok(type(paused) == "table" and string.find(paused.bitmap, "frame:", 1, true), "paused keeps the frame")
		BMotion.set_playing(true)
		d()
		-- unmounted: the poster again
		local after = drawn(true)
		ok(type(after) == "table" and after.bitmap == "POSTER", "unmounted: poster")
	end) end
	print("motion: assembled checks ran")
end

print(`motion: {passed} passed, {failures} failed`)
if failures > 0 then
	error("motion tests failed")
end
