--!nonstrict
-- Provider routing, svg and stock jobs, references and cancellation in the
-- generation slot of overlay/engine/render.luau, under the same virtual-time
-- service as queue_test.luau. Run from the checkout root:
--   luau design-lab/tests/gen_controller_test.luau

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
	function W.poll(images, providers)
		local p = W.call("render_next", { images = images ~= false, live = true, providers = providers })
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


local PROVIDERS = {
	{ id = "flux-schnell", label = "FLUX schnell", kind = "image", hint = "fast", references = true, bin = "/secret/path" },
	{ id = "sdxl", label = "SDXL", kind = "image", hint = "detailed" },
	{ id = "starvector", label = "StarVector", kind = "svg" },
	{ id = "studio", label = "Studio library", kind = "stock" },
	{ id = "bad id!", label = "x", kind = "image" },
	{ id = "cloud", label = "Cloud", kind = "remote" },
}

test("worker-advertised providers are kept without paths and gate each kind", function()
	local W = world()
	W.poll(true, { { id = "flux-schnell", label = "FLUX", kind = "image" } })
	local s = W.ctl.state()
	eq(s.localImage, true)
	eq(s.localSvg, false)
	eq(s.stock, false)
	eq(W.ctl.enqueue({ kind = "svg", prompt = "emblem", width = 512, height = 512 }, function() end).error, "SVG generation is not set up")
	eq(W.ctl.enqueue({ kind = "stock", prompt = "fern" }, function() end).error, "No stock source is set up")
	eq(W.ctl.enqueue({ kind = "video", prompt = "fern" }, function() end).error, "Expected image, svg or stock")
	W.poll(true, PROVIDERS)
	local list = W.ctl.providers()
	eq(#list, 4)
	eq(list[1].id, "flux-schnell")
	eq(list[1].hint, "fast")
	eq(list[1].references, true)
	eq(list[1].bin, nil)
	eq(list[2].hint, "detailed")
	s = W.ctl.state()
	ok(s.localSvg and s.stock, "svg and stock offered")
	eq(#s.providers, 4)
end)

test("an svg job carries its provider and hands the SVG text to onDone", function()
	local W = world()
	W.poll(true, PROVIDERS)
	local got
	local q = W.ctl.enqueue({ kind = "svg", provider = "starvector", prompt = "a heron emblem", width = 400, height = 400 }, function(text)
		got = text
		return { id = "wrap" }
	end)
	eq(q.status, "queued")
	local job = W.poll(true, PROVIDERS)
	eq(job.kind, "svg")
	eq(job.provider, "starvector")
	eq(job.ticket, q.ticket)
	eq(W.reply({ ticket = q.ticket, svg = "<svg></svg>" }).accepted, true)
	W.run(0.1)
	eq(got, "<svg></svg>")
	local st = W.ctl.status(q.ticket)
	eq(st.status, "completed")
	eq(st.id, "wrap")
end)

test("an svg reply without svg text fails the job", function()
	local W = world()
	W.poll(true, PROVIDERS)
	local called = false
	local q = W.ctl.enqueue({ kind = "svg", prompt = "x", width = 400, height = 400 }, function() called = true end)
	W.poll(true, PROVIDERS)
	W.reply({ ticket = q.ticket, base64 = "AAAA" })
	W.run(0.1)
	eq(called, false)
	eq(W.ctl.status(q.ticket).status, "failed")
end)

test("a stock job sends only the query and passes the attribution along", function()
	local W = world()
	W.poll(true, PROVIDERS)
	local extra
	local q = W.ctl.enqueue({ kind = "stock", provider = "studio", prompt = "fern", width = 512, height = 512, seed = 3 }, function(b64, e)
		extra = e
		return {}
	end)
	local job = W.poll(true, PROVIDERS)
	eq(job.kind, "stock")
	eq(job.width, nil)
	eq(job.seed, nil)
	eq(job.prompt, "fern")
	W.reply({ ticket = q.ticket, base64 = "iVBOR", attribution = { photographer = "Kai", license = "CC BY 4.0" } })
	W.run(0.1)
	eq(extra.attribution.photographer, "Kai")
	eq(W.ctl.enqueue({ kind = "stock", prompt = string.rep("a", 101) }, function() end).error, "Stock searches are limited to 100 characters")
end)

test("references are bounded", function()
	local W = world()
	W.poll(true, PROVIDERS)
	eq(W.ctl.enqueue({ prompt = "x", references = { "a", "b", "c", "d", "e" } }, function() end).error, "Use at most 4 reference images")
	eq(W.ctl.enqueue({ prompt = "x", references = { 5 } }, function() end).error, "Reference images must be up to 3 MiB")
	local q = W.ctl.enqueue({ prompt = "x", provider = "flux-schnell", references = { "iVBORw0KGgo=" } }, function() return {} end)
	local job = W.poll(true, PROVIDERS)
	eq(job.ticket, q.ticket)
	eq(job.references[1], "iVBORw0KGgo=")
end)

test("cancelling a queued job: terminal at once, never reaches the worker", function()
	local W = world()
	W.poll(true, PROVIDERS)
	local busy = W.ctl.enqueue({ prompt = "first" }, function() return {} end)
	local q = W.ctl.enqueue({ prompt = "second" }, function() error("must not run") end)
	eq(W.poll(true, PROVIDERS).ticket, busy.ticket)
	local c = W.ctl.cancel(q.ticket)
	eq(c.status, "cancelled")
	eq(W.ctl.state().count, 1)
	W.reply({ ticket = busy.ticket, base64 = "AAAA" })
	W.run(0.1)
	local next = W.poll(true, PROVIDERS)
	eq(next.idle, true)
	eq(next.cancel, nil, "nothing to stop: it never started")
	eq(W.ctl.cancel(q.ticket).status, "cancelled", "repeat cancels answer the snapshot")
	ok(W.ctl.cancel("nope").error, "unknown ticket")
end)

test("cancelling a generating job tells the worker and drops its answer", function()
	local W = world()
	W.poll(true, PROVIDERS)
	local called = false
	local q = W.ctl.enqueue({ prompt = "slow" }, function() called = true end)
	eq(W.poll(true, PROVIDERS).ticket, q.ticket)
	eq(W.ctl.cancel(q.ticket).status, "cancelled")
	local poll = W.poll(true, PROVIDERS)
	eq(poll.idle, true)
	eq(poll.cancel[1], q.ticket)
	eq(W.poll(true, PROVIDERS).cancel, nil, "sent once")
	eq(W.reply({ ticket = q.ticket, error = "Generation was cancelled" }).expired, true)
	W.run(0.1)
	eq(called, false)
	eq(W.ctl.state().count, 0)
	-- the slot is free for the next job
	local n = W.ctl.enqueue({ prompt = "next" }, function() return {} end)
	eq(W.poll(true, PROVIDERS).ticket, n.ticket)
end)

test("onEnd hears a failed, cancelled or timed-out job; never a delivered one", function()
	local W = world()
	W.poll(true, PROVIDERS)
	-- (lane 18 background: kind image, no provider, no seed, two callbacks)
	local ends = {}
	local delivered = 0
	local function done() delivered += 1 return { status = "completed" } end
	local function ended(s) table.insert(ends, s) end
	local a = W.ctl.enqueue({ kind = "image", prompt = "backdrop", width = 1024, height = 768 }, done, ended)
	eq(W.poll(true, PROVIDERS).provider, nil, "the worker picks the first image model")
	W.reply({ ticket = a.ticket, error = "Model crashed" })
	W.run(0.1)
	eq(#ends, 1)
	eq(ends[1].status, "failed")
	eq(ends[1].error, "Model crashed")
	eq(ends[1].ticket, a.ticket)
	-- delivered: onDone only
	local b = W.ctl.enqueue({ prompt = "ok" }, done, ended)
	W.poll(true, PROVIDERS)
	W.reply({ ticket = b.ticket, base64 = "AAAA" })
	W.run(0.1)
	eq(delivered, 1)
	eq(#ends, 1)
	-- cancelled while generating
	local c = W.ctl.enqueue({ prompt = "slow" }, done, ended)
	W.poll(true, PROVIDERS)
	W.ctl.cancel(c.ticket)
	W.run(0.1)
	eq(#ends, 2)
	eq(ends[2].status, "cancelled")
	-- the worker goes away: a queued job fails and onEnd hears it once
	local d = W.ctl.enqueue({ prompt = "never" }, done, ended)
	W.run(120)
	W.ctl.state()
	W.run(0.1)
	eq(W.ctl.status(d.ticket).status, "failed")
	eq(#ends, 3)
	eq(ends[3].ticket, d.ticket)
	eq(W.ctl.enqueue({ prompt = "x" }, done, 5).error, "Expected a callback")
end)

print(`{passed} passed, {failures} failed`)
if failures > 0 then
	error("failures")
end
