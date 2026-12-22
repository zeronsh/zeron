--!nonstrict
-- Live frames in the service (overlay/engine/stream.luau, render.luau) under
-- a fake `zeron` with virtual time: refusals, round trips, abandoned
-- requests, late frames, per-stream bounds, the queue limit and the worker's
-- poll. Run from the checkout root:
--   luau design-lab/tests/stream_test.luau

local ENGINE = "../overlay/engine/"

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

-- ── a service under virtual time ─────────────────────────────────────────

local function world()
	local W = { t = 0, tasks = {}, handlers = {} }
	local z = {
		json = { encode = function(v)
			return "json"
		end },
		sleep = function(d)
			return { await = function()
				coroutine.yield(d)
			end }
		end,
		tool = function() end,
	}
	W.z = z
	function W.serve(name, fn, safe)
		W.handlers[name] = fn
	end
	local index = {
		["shader/chrome-pro"] = { id = "shader/chrome-pro", kind = "shader" },
		["shader/silk"] = { id = "shader/silk", kind = "shader" },
		["shader/color-field"] = { id = "shader/color-field", kind = "shader" },
		["shader/soft-shape"] = { id = "shader/soft-shape", kind = "shader" },
		["shader/bad.id"] = { id = "shader/bad.id", kind = "shader" },
		["preset/silk-2"] = { id = "preset/silk-2", kind = "preset" },
		["preset/odd"] = { id = "preset/odd", kind = "preset" },
		["kit/x"] = { id = "kit/x", kind = "kit" },
	}
	function W.lookup(id)
		return assert(index[id], "Unknown library item: " .. tostring(id))
	end
	-- Runs `name(args)` as a call; returns its task ({done, result}).
	function W.call(name, args)
		local task = { co = coroutine.create(W.handlers[name]), wake = W.t }
		task.args = args
		table.insert(W.tasks, task)
		W.step(task)
		return task
	end
	function W.step(task)
		local okr, a = coroutine.resume(task.co, task.args)
		task.args = nil
		if not okr then
			error(a, 0)
		end
		if coroutine.status(task.co) == "dead" then
			task.done, task.result = true, a
			table.remove(W.tasks, table.find(W.tasks, task))
		else
			task.wake = W.t + a
		end
	end
	-- Advances virtual time by `s` seconds, waking calls in order.
	function W.run(s)
		local stop = W.t + s
		while true do
			local best = nil
			for _, task in W.tasks do
				if task.wake <= stop and (best == nil or task.wake < best.wake) then
					best = task
				end
			end
			if not best then
				break
			end
			W.t = math.max(W.t, best.wake)
			W.step(best)
		end
		W.t = stop
	end
	return W
end

local function streamed(state)
	local W = world()
	local s = state or "ok"
	W.state = function()
		return s
	end
	W.set_state = function(x)
		s = x
	end
	W.next, W.complete, W.wanted = require(ENGINE .. "stream")(W.z, W.serve, W.lookup, W.state)
	return W
end

-- ── stream.luau ──────────────────────────────────────────────────────────

test("invalid ids are refused at once, never queued", function()
	local W = streamed()
	for _, id in { "shader/nope", "shader/bad.id", "preset/odd", "kit/x", 42, string.rep("a", 200) } do
		local task = W.call("live_frame", { id = id })
		ok(task.done, "answered at once: " .. tostring(id))
		eq(task.result.kind, "invalid", tostring(id))
		ok(type(task.result.error) == "string", "message")
	end
	eq(W.next(), nil, "nothing queued")
end)

test("no renderer polling: unavailable at once, never queued", function()
	local W = streamed("none")
	local task = W.call("live_frame", { id = "shader/silk" })
	ok(task.done)
	eq(task.result.kind, "unavailable")
	ok(string.find(task.result.error, "worker.cjs", 1, true), "says how to start it")
	eq(W.next(), nil)
	W.set_state("busy")
	local t2 = W.call("live_frame", { id = "shader/silk", wait = 1 })
	ok(not t2.done, "an export rendering: waits")
end)

test("a round trip: the worker's request, then the frame", function()
	local W = streamed()
	local task = W.call("live_frame", { id = "shader/silk", time = 90001.5, text = "Lab", uniforms = '{"u_a":1}', wait = 3 })
	ok(not task.done, "waits")
	W.run(0.01)
	local req = W.next()
	eq(req.kind, "live")
	eq(req.id, "silk")
	eq(req.text, "Lab")
	eq(req.uniforms, '{"u_a":1}')
	ok(math.abs(req.time - 3601.5) < 1e-6, "time wraps at a day")
	ok(type(req.ticket) == "string")
	ok(W.complete({ ticket = req.ticket, base64 = "PNG" }))
	W.run(0.01)
	ok(task.done)
	eq(task.result.base64, "PNG")
	ok(W.wanted(), "boards want frames")
	-- presets and the soft-shape alias
	local p = W.call("live_frame", { id = "preset/silk-2" })
	local r = W.next()
	eq(r.id, "silk")
	eq(r.preset, 2)
	W.complete({ ticket = r.ticket, base64 = "P" })
	W.run(0.01)
	eq(p.result.base64, "P")
	W.call("live_frame", { id = "shader/soft-shape" })
	eq(W.next().id, "soft-shape-original")
end)

test("native contour masks require the worker to acknowledge their encoding", function()
	local W = streamed()
	for _, ack in {true, false} do
		local task = W.call("live_frame", { id = "glyph/shader/chrome-pro", field = true, text = "Friday", contour = true })
		local req = W.next()
		ok(req.contour and req.glyph and req.field)
		W.complete({ticket = req.ticket, base64 = "mask", contour = if ack then true else nil})
		W.run(0.01)
		eq(task.result.contour == true, ack)
	end
	local other = W.call("live_frame", { id = "shader/silk", contour = true })
	local req = W.next()
	ok(not req.contour)
	W.complete({ticket = req.ticket, base64 = "image", contour = true})
	W.run(0.01)
	ok(not other.result.contour)
end)

test("frames come back within a few ms of the worker", function()
	local W = streamed()
	local task = W.call("live_frame", { id = "shader/silk" })
	W.run(0.5)
	local req = W.next()
	W.complete({ ticket = req.ticket, base64 = "X" })
	local t0 = W.t
	W.run(0.05)
	ok(task.done, "answered")
	-- (the waiter polls at most every 30 ms, even after waiting a while)
	local task2 = W.call("live_frame", { id = "shader/silk" })
	W.run(2)
	local req2 = W.next()
	W.complete({ ticket = req2.ticket, base64 = "Y" })
	W.run(0.031)
	ok(task2.done, "slow poll still within 30 ms")
	ok(t0 > 0)
end)

test("a waiter that gives up takes its frame off the queue", function()
	local W = streamed()
	local task = W.call("live_frame", { id = "shader/silk", wait = 0.5 })
	W.run(0.6)
	ok(task.done)
	eq(task.result.kind, "timeout")
	eq(W.next(), nil, "the renderer never draws for nobody")
end)

test("a frame rendered after its waiter left serves the next request", function()
	local W = streamed()
	local task = W.call("live_frame", { id = "shader/silk", wait = 0.5 })
	local req = W.next()
	W.run(0.6)
	eq(task.result.kind, "timeout")
	eq(task.result.error, "The renderer is catching up")
	ok(W.complete({ ticket = req.ticket, base64 = "LATE" }), "accepted")
	local again = W.call("live_frame", { id = "shader/silk" })
	ok(again.done, "at once")
	eq(again.result.base64, "LATE")
	-- (only once, and only for the same stream)
	local other = W.call("live_frame", { id = "shader/color-field" })
	ok(not other.done)
	local third = W.call("live_frame", { id = "shader/silk" })
	ok(not third.done, "late frame used up")
end)

test("one stream can't fill the queue: the oldest is replaced", function()
	local W = streamed()
	local a1 = W.call("live_frame", { id = "shader/silk", time = 1 })
	local f1 = W.call("live_frame", { id = "shader/color-field", time = 1 })
	local a2 = W.call("live_frame", { id = "shader/silk", time = 2 })
	local a3 = W.call("live_frame", { id = "shader/silk", time = 3 })
	W.run(0.01)
	ok(a1.done, "oldest replaced")
	eq(a1.result.kind, "superseded")
	ok(not f1.done and not a2.done and not a3.done)
	local order = {}
	for _ = 1, 3 do
		local r = W.next()
		table.insert(order, r.id .. "@" .. r.time)
	end
	eq(table.concat(order, " "), "color-field@1 silk@2 silk@3", "first come, first served")
	-- variants of one shader are separate streams
	local W2 = streamed()
	for i = 1, 4 do
		W2.call("live_frame", { id = "shader/silk", uniforms = `\{"u_a":{i}\}` })
	end
	local n = 0
	while W2.next() do
		n += 1
	end
	eq(n, 4, "four variants queued")
end)

test("the queue limit answers busy", function()
	local W = streamed()
	local last
	for i = 1, 13 do
		last = W.call("live_frame", { id = "shader/silk", text = "v" .. i })
	end
	ok(last.done)
	eq(last.result.kind, "busy")
end)

test("a renderer error: failed, with its detail", function()
	local W = streamed()
	local task = W.call("live_frame", { id = "shader/silk" })
	local req = W.next()
	W.complete({ ticket = req.ticket, error = "WebGL context lost" })
	W.run(0.01)
	eq(task.result.kind, "failed")
	eq(task.result.error, "Unable to play this shader")
	eq(task.result.detail, "WebGL context lost")
	eq(W.complete({ ticket = req.ticket, base64 = "again" }), false, "a ticket completes once")
	eq(W.complete({ ticket = "nope", base64 = "x" }), false)
end)

-- ── render.luau: the worker's poll ───────────────────────────────────────

local function rendered()
	local W = world()
	require(ENGINE .. "render")(W.z, W.serve, W.lookup, function()
		return { did = "d" }
	end)
	return W
end

test("render: no worker yet, live frames are unavailable; once it polls, queued", function()
	local W = rendered()
	local t1 = W.call("live_frame", { id = "shader/silk" })
	eq(t1.result.kind, "unavailable")
	-- (a board asked: the poll holds briefly, then idles)
	local poll = W.call("render_next", { live = true })
	W.run(0.05)
	ok(poll.done)
	eq(poll.result.idle, true, "idle with nothing queued")
	local t2 = W.call("live_frame", { id = "shader/silk", wait = 2 })
	ok(not t2.done, "queued")
	local poll2 = W.call("render_next", { live = true })
	eq(poll2.result.kind, "live")
	local res = W.call("render_result", { ticket = poll2.result.ticket, base64 = "F" })
	eq(res.result.accepted, true)
	W.run(0.01)
	eq(t2.result.base64, "F")
end)

test("render: while boards play, the poll waits briefly for the next frame", function()
	local W = rendered()
	W.call("render_next", { live = true })
	local t1 = W.call("live_frame", { id = "shader/silk", wait = 2 })
	local p1 = W.call("render_next", { live = true })
	W.call("render_result", { ticket = p1.result.ticket, base64 = "F" })
	W.run(0.01)
	ok(t1.done)
	-- the next poll comes before the board's next request
	local p2 = W.call("render_next", { live = true })
	ok(not p2.done, "held")
	W.run(0.01)
	W.call("live_frame", { id = "shader/silk", wait = 2 })
	W.run(0.005)
	ok(p2.done, "handed the frame that arrived")
	eq(p2.result.kind, "live")
	-- nothing comes: idle after the hold
	local p3 = W.call("render_next", { live = true })
	W.run(0.05)
	ok(p3.done)
	eq(p3.result.idle, true)
	-- a poll without live never waits
	local p4 = W.call("render_next", {})
	ok(p4.done)
end)

print(`stream: {passed} passed, {failures} failed`)
if failures > 0 then
	error("stream tests failed")
end
