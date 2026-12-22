--!nonstrict
-- Automatic image requests in overlay/engine/render.luau under a fake
-- `zeron` with virtual time: the bounded queue, one image slot shared with
-- direct requests, onDone once per ticket in its own task, terminal
-- snapshots, provider errors and timeouts, and the old shader and manual
-- paths beside it. Run from the checkout root:
--   luau design-lab/tests/queue_test.luau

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
	local W = { t = 1000, tasks = {}, handlers = {}, accepted = {} }
	local z = {
		json = { encode = function()
			return "json"
		end },
		sleep = function(d)
			return { await = function()
				coroutine.yield(d)
			end }
		end,
		test_clock = function()
			return math.floor(W.t)
		end,
	}
	function z.tool(t)
		W.handlers[t.name] = t.run
	end
	function W.serve(name, fn)
		W.handlers[name] = fn
	end
	function W.lookup(id)
		return { id = id, kind = "shader" }
	end
	local function spawn(fn, args)
		local task = { co = coroutine.create(fn), wake = W.t, args = args }
		table.insert(W.tasks, task)
		W.step(task)
		return task
	end
	function z.task(fn)
		W.spawned = (W.spawned or 0) + 1
		spawn(fn)
	end
	W.z = z
	function W.call(name, args)
		return spawn(W.handlers[name], args)
	end
	function W.step(task)
		local okr, a = coroutine.resume(task.co, task.args)
		task.args = nil
		if not okr then
			error(a, 0)
		end
		if coroutine.status(task.co) == "dead" then
			task.done, task.result = true, a
			local i = table.find(W.tasks, task)
			if i then
				table.remove(W.tasks, i)
			end
		else
			task.wake = W.t + a
		end
	end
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
	W.artifact, W.ctl = require(ENGINE .. "render")(z, W.serve, W.lookup, function(row, args, bytes)
		table.insert(W.accepted, bytes)
		return { did = args.did or "new", name = row.title, fill = { type = "image", url = "media:" .. bytes } }
	end, function(args)
		return { live = true, did = args.did }
	end)
	-- The worker polls; returns what it was handed.
	function W.poll(images)
		local p = W.call("render_next", { images = images ~= false, live = true })
		W.run(0.05)
		assert(p.done, "poll answered")
		return p.result
	end
	function W.reply(args)
		local r = W.call("render_result", args)
		assert(r.done, "render_result never waits")
		return r.result
	end
	return W
end

local function has_prompt(t, prompt)
	for k, v in t do
		if k == "prompt" or v == prompt then
			return true
		end
	end
	return false
end

-- A callback that records its calls and answers like the integration does.
local function recorder(fields)
	local rec = { calls = 0 }
	rec.fn = function(b64)
		rec.calls += 1
		rec.bytes = b64
		return fields or { did = "d1", fill = { type = "image", url = "media:" .. b64 } }
	end
	return rec
end

local PROMPT = "a quiet harbour at dawn, secret words"

-- ── availability ─────────────────────────────────────────────────────────

test("no worker, then a worker without images: refused, never queued", function()
	local W = world()
	local s = W.ctl.state()
	eq(s.worker, false)
	eq(s.localImage, false)
	eq(s.busy, false)
	eq(s.queued, false)
	eq(s.count, 0)
	local r = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	ok(r.error and string.find(r.error, "worker.cjs", 1, true), "says how to start it")
	W.poll(false)
	s = W.ctl.state()
	eq(s.worker, true)
	eq(s.localImage, false)
	eq(W.ctl.enqueue({ prompt = PROMPT }, function() end).error, "Image generation is not set up")
	eq(W.ctl.state().count, 0)
end)

test("bad arguments are refused before anything is queued", function()
	local W = world()
	W.poll()
	eq(W.ctl.enqueue({ prompt = "  " }, function() end).error, "Describe the image to generate")
	eq(W.ctl.enqueue({ prompt = PROMPT, width = 100 }, function() end).error,
		"Width and height must be whole numbers from 256 to 2048")
	eq(W.ctl.enqueue({ prompt = PROMPT, did = 5 }, function() end).error, "Expected a design id")
	eq(W.ctl.enqueue({ prompt = PROMPT }, nil).error, "Expected a callback")
	eq(W.ctl.enqueue({ prompt = string.rep("x", 1001) }, function() end).error, "Prompt is longer than 1000 characters")
	eq(W.ctl.state().count, 0)
end)

-- ── the round trip ───────────────────────────────────────────────────────

test("queued, handed to the worker, applied once, terminal for every lookup", function()
	local W = world()
	W.poll()
	ok(W.ctl.state().localImage)
	local rec = recorder()
	local q = W.ctl.enqueue({ did = "d1", prompt = PROMPT, width = 512, height = 512 }, rec.fn)
	eq(q.status, "queued")
	ok(type(q.ticket) == "string")
	local s = W.ctl.state()
	ok(s.queued and s.count == 1 and not s.busy, "queued, not yet generating")
	local st = W.ctl.status(q.ticket)
	eq(st.status, "queued")
	ok(not has_prompt(st, PROMPT), "no prompt in status")
	-- the worker takes it: the only place the prompt goes
	local job = W.poll()
	eq(job.kind, "image")
	eq(job.ticket, q.ticket)
	eq(job.prompt, PROMPT)
	eq(job.width, 512)
	s = W.ctl.state()
	ok(s.busy and not s.queued and s.count == 1, "generating")
	eq(W.ctl.status(q.ticket).status, "generating")
	-- the result arrives: onDone runs without anyone polling
	eq(W.reply({ ticket = q.ticket, base64 = "PNG1" }).accepted, true)
	W.run(0.01)
	eq(rec.calls, 1)
	eq(rec.bytes, "PNG1")
	local fin = W.ctl.status(q.ticket)
	eq(fin.status, "completed")
	eq(fin.ticket, q.ticket)
	eq(fin.did, "d1")
	eq(fin.fill.url, "media:PNG1")
	ok(not has_prompt(fin, PROMPT))
	ok(not W.ctl.state().busy and W.ctl.state().count == 0)
	-- repeated lookups, the tool included, answer the same at once
	for _ = 1, 3 do
		local g = W.call("design_generate", { ticket = q.ticket })
		ok(g.done, "terminal tickets answer at once")
		eq(g.result.status, "completed")
		eq(g.result.did, "d1")
		ok(not has_prompt(g.result, PROMPT))
	end
	eq(W.ctl.status(q.ticket).status, "completed")
	-- snapshots are copies
	W.ctl.status(q.ticket).status = "tampered"
	eq(W.ctl.status(q.ticket).status, "completed")
	-- a duplicate result: expired, no second callback
	eq(W.reply({ ticket = q.ticket, base64 = "PNG1" }).expired, true)
	W.run(0.01)
	eq(rec.calls, 1)
	eq(#W.accepted, 0, "the direct accept path is not used")
end)

test("design_generate({ticket}) waits for an automatic ticket like a direct one", function()
	local W = world()
	W.poll()
	local rec = recorder()
	local q = W.ctl.enqueue({ prompt = PROMPT }, rec.fn)
	local g = W.call("design_generate", { ticket = q.ticket })
	ok(not g.done, "waits")
	local job = W.poll()
	W.run(3)
	W.reply({ ticket = job.ticket, base64 = "B" })
	W.run(0.2)
	ok(g.done, "answered once applied")
	eq(g.result.status, "completed")
	-- a ticket still generating after 20 s replies its status
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, rec.fn)
	W.poll()
	local g2 = W.call("design_generate", { ticket = q2.ticket })
	W.run(21)
	ok(g2.done)
	eq(g2.result.status, "generating")
	eq(g2.result.ticket, q2.ticket)
	ok(not has_prompt(g2.result, PROMPT))
end)

test("onDone fields: conflict and failed are terminal; ticket, status and prompt cannot be overwritten", function()
	local W = world()
	W.poll()
	local q = W.ctl.enqueue({ prompt = PROMPT }, function()
		return { status = "conflict", expectedVersion = 3, version = 4, ticket = "forged", prompt = PROMPT }
	end)
	W.reply({ ticket = W.poll().ticket, base64 = "X" })
	W.run(0.01)
	local st = W.ctl.status(q.ticket)
	eq(st.status, "conflict")
	eq(st.version, 4)
	eq(st.ticket, q.ticket)
	ok(not has_prompt(st, PROMPT))
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, function()
		return { status = "weird" }
	end)
	W.reply({ ticket = W.poll().ticket, base64 = "X" })
	W.run(0.01)
	eq(W.ctl.status(q2.ticket).status, "completed", "unknown statuses read as completed")
	local q3 = W.ctl.enqueue({ prompt = PROMPT }, function()
		error("Design was deleted")
	end)
	W.reply({ ticket = W.poll().ticket, base64 = "X" })
	W.run(0.01)
	local f = W.ctl.status(q3.ticket)
	eq(f.status, "failed")
	eq(f.error, "Design was deleted", "location prefix dropped")
	local q4 = W.ctl.enqueue({ prompt = PROMPT }, function()
		error({ code = "not_found", message = "no Design x" })
	end)
	W.reply({ ticket = W.poll().ticket, base64 = "X" })
	W.run(0.01)
	eq(W.ctl.status(q4.ticket).error, "no Design x")
	eq(W.ctl.state().count, 0)
end)

-- ── many requests ────────────────────────────────────────────────────────

test("ten requests run one at a time in order; the queue is bounded", function()
	local W = world()
	W.poll()
	local order, tickets = {}, {}
	for i = 1, 12 do
		local q = W.ctl.enqueue({ prompt = PROMPT .. i }, function(b64)
			table.insert(order, b64)
			return { n = i }
		end)
		eq(q.status, "queued", "request " .. i)
		tickets[i] = q.ticket
	end
	local full = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	ok(full.error and string.find(full.error, "queued", 1, true), "13th refused")
	eq(W.ctl.state().count, 12)
	-- a direct request meanwhile still gets the free slot first
	local d = W.call("design_generate", { prompt = "direct" })
	eq(d.result.status, "queued")
	local dj = W.poll()
	eq(dj.prompt, "direct", "the direct job was waiting in the slot")
	eq(W.poll().idle, true, "one image at a time")
	W.reply({ ticket = dj.ticket, base64 = "D" })
	local dr = W.call("design_generate", { ticket = d.result.ticket })
	ok(dr.done)
	eq(dr.result.fill.url, "media:D", "direct result accepted as before")
	for i = 1, 12 do
		local job = W.poll()
		eq(job.ticket, tickets[i], "order " .. i)
		eq(job.prompt, PROMPT .. i)
		eq(W.poll().idle, true, "no second image while one generates")
		W.run(5)
		W.reply({ ticket = job.ticket, base64 = "P" .. i })
		W.run(0.01)
		eq(W.ctl.status(tickets[i]).n, i)
	end
	eq(#order, 12)
	for i = 1, 12 do
		eq(order[i], "P" .. i)
	end
	local s = W.ctl.state()
	ok(not s.busy and not s.queued and s.count == 0, "drained")
	-- room again
	eq(W.ctl.enqueue({ prompt = PROMPT }, function() end).status, "queued")
end)

test("the next image starts while the previous one is still being applied", function()
	local W = world()
	W.poll()
	local release = false
	local q1 = W.ctl.enqueue({ prompt = PROMPT }, function()
		-- (waits for a Design lock held elsewhere)
		while not release do
			W.z.sleep(0.01):await()
		end
		return { did = "a" }
	end)
	local rec = recorder()
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, rec.fn)
	local j1 = W.poll()
	eq(W.reply({ ticket = j1.ticket, base64 = "1" }).accepted, true, "the reply does not wait for the lock")
	ok(W.ctl.state().busy, "applying counts as busy")
	eq(W.ctl.status(q1.ticket).status, "generating")
	local j2 = W.poll()
	eq(j2.ticket, q2.ticket, "slot already free")
	W.reply({ ticket = j2.ticket, base64 = "2" })
	W.run(0.05)
	eq(W.ctl.status(q2.ticket).status, "completed")
	eq(W.ctl.status(q1.ticket).status, "generating")
	release = true
	W.run(0.05)
	eq(W.ctl.status(q1.ticket).status, "completed")
	eq(W.ctl.state().count, 0)
end)

test("a worker still finishing the last image refuses the next: requeued, not failed", function()
	local W = world()
	W.poll()
	local rec = recorder()
	local q = W.ctl.enqueue({ prompt = PROMPT }, rec.fn)
	local j = W.poll()
	W.reply({ ticket = j.ticket, error = "An image is generating. Try again shortly." })
	eq(W.ctl.status(q.ticket).status, "queued")
	local j2 = W.poll()
	eq(j2.ticket, q.ticket, "handed again")
	W.reply({ ticket = j2.ticket, base64 = "ok" })
	W.run(0.01)
	eq(W.ctl.status(q.ticket).status, "completed")
	eq(rec.calls, 1)
	-- a worker that keeps refusing: failed after a few tries
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, rec.fn)
	for _ = 1, 6 do
		local jj = W.poll()
		if not jj.ticket then
			break
		end
		W.reply({ ticket = jj.ticket, error = "An image is generating. Try again shortly." })
	end
	eq(W.ctl.status(q2.ticket).status, "failed")
	eq(rec.calls, 1)
end)

-- ── failures and timeouts ────────────────────────────────────────────────

test("provider errors: failed with detail, no callback, the queue moves on", function()
	local W = world()
	W.poll()
	local bad, good = recorder(), recorder()
	local q1 = W.ctl.enqueue({ prompt = PROMPT }, bad.fn)
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, good.fn)
	W.reply({ ticket = W.poll().ticket, error = "Image generation is off" })
	W.run(0.01)
	local f = W.ctl.status(q1.ticket)
	eq(f.status, "failed")
	eq(f.error, "Image generation is off")
	eq(bad.calls, 0)
	W.reply({ ticket = W.poll().ticket, base64 = "" })
	W.run(0.01)
	eq(W.ctl.status(q2.ticket).status, "failed", "empty bytes")
	eq(W.ctl.status(q2.ticket).error, "Could not generate this image")
	eq(good.calls, 0)
	eq(W.ctl.state().count, 0)
end)

test("a hung generator times out by itself; its late result is dropped", function()
	local W = world()
	W.poll()
	local rec = recorder()
	local q = W.ctl.enqueue({ prompt = PROMPT }, rec.fn)
	local job = W.poll()
	-- the worker keeps polling while it generates; nothing else asks
	for _ = 1, 21 do
		W.run(5)
		eq(W.poll().idle, true)
	end
	local f = W.ctl.status(q.ticket)
	eq(f.status, "failed")
	eq(f.error, "Image generation timed out")
	eq(W.reply({ ticket = job.ticket, base64 = "late" }).expired, true)
	W.run(0.01)
	eq(rec.calls, 0, "never applied")
	eq(W.ctl.state().count, 0)
end)

test("timeouts fire with nobody polling (the watchdog task)", function()
	local W = world()
	W.poll()
	local q = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	W.poll()
	W.run(102)
	-- read the stored snapshot without sweeping through status()
	eq(W.ctl.state().count, 0, "count dropped by the watchdog")
	eq(W.ctl.status(q.ticket).status, "failed")
	-- and the watchdog ends once nothing is open
	W.run(5)
	eq(#W.tasks, 0, "no task left running")
end)

test("the worker goes away: queued jobs fail instead of waiting forever", function()
	local W = world()
	W.poll()
	local q = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	W.run(27)
	local f = W.ctl.status(q.ticket)
	eq(f.status, "failed")
	ok(string.find(f.error, "worker.cjs", 1, true), "says how to start it")
end)

test("jobs queued behind a long generation do not time out while the worker generates", function()
	local W = world()
	W.poll()
	local q1 = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	local j1 = W.poll()
	-- (no polls for 80 s: the worker is busy)
	W.run(80)
	eq(W.ctl.status(q2.ticket).status, "queued")
	W.reply({ ticket = j1.ticket, base64 = "1" })
	W.run(0.01)
	eq(W.ctl.status(q1.ticket).status, "completed")
	eq(W.poll().ticket, q2.ticket)
end)

test("an onDone that never returns fails the ticket; its late answer is ignored", function()
	local W = world()
	W.poll()
	local q = W.ctl.enqueue({ prompt = PROMPT }, function()
		W.z.sleep(500):await()
		return { did = "late" }
	end)
	W.reply({ ticket = W.poll().ticket, base64 = "x" })
	W.run(125)
	local f = W.ctl.status(q.ticket)
	eq(f.status, "failed")
	eq(f.error, "Applying the image timed out")
	W.run(400)
	eq(W.ctl.status(q.ticket).status, "failed", "stays failed")
	eq(W.ctl.state().count, 0)
end)

-- ── bounded memory ───────────────────────────────────────────────────────

test("terminal snapshots are capped and expire; unknown tickets are refused", function()
	local W = world()
	W.poll()
	local tickets = {}
	for i = 1, 40 do
		local q = W.ctl.enqueue({ prompt = PROMPT }, function()
			return { n = i }
		end)
		tickets[i] = q.ticket
		W.reply({ ticket = W.poll().ticket, base64 = "x" })
		W.run(1)
	end
	eq(W.ctl.status(tickets[1]).error, "Unknown or expired ticket", "oldest dropped past the cap")
	eq(W.ctl.status(tickets[40]).n, 40)
	eq(W.ctl.status(tickets[9]).n, 9, "32 kept")
	W.run(901)
	eq(W.ctl.status(tickets[40]).error, "Unknown or expired ticket", "expired")
	eq(W.ctl.status("nope").error, "Unknown or expired ticket")
	eq(W.ctl.status(nil).error, "Unknown or expired ticket")
	local g = W.call("design_generate", { ticket = "nope" })
	eq(g.result.error, "Unknown or expired ticket")
end)

-- ── old paths beside the queue ───────────────────────────────────────────

test("live fills, shader exports and the window's generate_image still work", function()
	local W = world()
	W.poll()
	-- live render goes to the live callback
	eq(W.call("design_render", { id = "shader/silk", did = "d" }).result.live, true)
	-- the export slot (artifact import here; shader stills share it, and
	-- render_shader needs the generated image_effects module)
	W.handlers.artifact = function()
		return W.artifact("bytes", false)
	end
	local exp = W.call("artifact", nil)
	local req = W.poll()
	eq(req.kind, "artifact")
	W.reply({ ticket = req.ticket, artifact = { pages = 1 } })
	W.run(0.2)
	ok(exp.done)
	eq(exp.result.pages, 1)
	-- the window's one-call generation
	local ui = W.call("generate_image", { prompt = "window" })
	local ij = W.poll()
	eq(ij.prompt, "window")
	-- an automatic request queues behind it and is not refused
	local q = W.ctl.enqueue({ prompt = PROMPT }, function()
		return { did = "auto" }
	end)
	eq(q.status, "queued")
	W.reply({ ticket = ij.ticket, base64 = "W" })
	W.run(0.2)
	ok(ui.done)
	eq(ui.result.fill.url, "media:W")
	W.reply({ ticket = W.poll().ticket, base64 = "A" })
	W.run(0.01)
	eq(W.ctl.status(q.ticket).did, "auto")
	-- a direct agent request while an automatic one generates is refused as before
	local q2 = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	W.poll()
	eq(W.call("design_generate", { prompt = "direct" }).result.error, "An image is generating. Try again shortly.")
	eq(W.ctl.status(q2.ticket).status, "generating")
end)

test("a busy live stream does not starve a queued image", function()
	local W = world()
	W.poll()
	W.call("live_frame", { id = "shader/silk", wait = 2 })
	local frame = W.poll()
	eq(frame.kind, "live")
	local q = W.ctl.enqueue({ prompt = PROMPT }, function() end)
	W.call("live_frame", { id = "shader/silk", wait = 2 })
	-- the worker replies with more=true: no live frame instead of the poll
	local r = W.reply({ ticket = frame.ticket, base64 = "F", more = true })
	eq(r.accepted, true, "back to the poll")
	eq(W.poll().ticket, q.ticket)
end)

print(`{passed} passed, {failures} failed`)
if failures > 0 then
	error("queue tests failed")
end
