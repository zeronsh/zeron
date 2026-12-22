--!nonstrict
-- Work that follows a change, run after it (lab-perf/edit). A commit does the
-- edit itself under the Design's lock (draft, version, steps, save) and
-- leaves its bookkeeping here: the workspace feed's rows, a debounced focus,
-- anything that need not hold up the next edit.
--
--   After.bind(zeron)
--   After.defer(did, key, fn)           -- once per (did, key) while queued
--   After.later(did, key, seconds, fn)  -- at most once per `seconds`
--   After.drain()                       -- runs what is queued now
--
-- Jobs run in the order they were first queued, one at a time, in a task of
-- their own and never inside the caller: the runner first lets the service's
-- loop turn (the edit's reply goes out), then yields between jobs, so a
-- burst of edits interleaves with its follow-ups instead of waiting on them.
-- Queuing a (did, key) that is already queued keeps its place and takes the
-- newest `fn` (a job reads the state it flushes when it runs, so the last
-- one covers every queuing before it). One failing job is printed and the
-- rest still run. A job that needs the Design's lock takes it itself.
--
-- The service has one thread for everything, so a job run between two edits
-- of a burst holds up the second one's reply. A job of a Design that is
-- locked, or waited for (`After.bind(zeron, busy)`, the lock's word), steps
-- aside till the Design is free, for `After.PATIENCE` seconds from when it
-- was queued at most; another Design's job runs meanwhile. One Design's
-- jobs keep their order.
--
-- Without zeron.task (tests' stand-in zeron) jobs run at once, in order,
-- unless `After.hold` is set; `drain()` then runs them.

local M = {}

M.hold = false
M.stats = { queued = 0, coalesced = 0, ran = 0, failed = 0, max_ms = 0, yielded = 0 }

-- How long a job steps aside for edits, and how often it looks (seconds).
M.PATIENCE = 1
M.LOOK = 0.02
M.clock = os.clock -- (tests set their own)

local zeron: any = nil
local busy: ((did: any) -> boolean)? = nil
local pending: { [string]: any } = {}
local order: { string } = {}
local timers: { [string]: any } = {}
local running = false
local draining = false

-- `is_busy(did)`: an edit holds or waits for that Design (nil did: any).
function M.bind(z: any, is_busy: ((did: any) -> boolean)?)
	zeron = z
	busy = is_busy
end

local function key_of(did: any, key: string): string
	return tostring(did or "") .. "\0" .. key
end

local function async(): boolean
	return zeron ~= nil and type(zeron.task) == "function" and type(zeron.sleep) == "function"
end

-- The place in `order` of the next job that may run now; nil: all step aside.
local function next_up(): number?
	if not busy then
		return if #order > 0 then 1 else nil
	end
	local t = M.clock()
	local held: { [string]: boolean } = {}
	for i, k in order do
		local job = pending[k]
		if not job then
			return i
		end
		local at = tostring(job.did or "")
		if not held[at] then
			local ok, is = pcall(busy :: any, job.did)
			if not (ok and is) or t - job.at >= M.PATIENCE then
				return i
			end
			held[at] = true
			M.stats.yielded += 1
		end
	end
	return nil
end

local function run_one(i: number?): boolean
	local k = table.remove(order, i or 1)
	if k == nil then
		return false
	end
	local job = pending[k]
	pending[k] = nil
	if job then
		local t0 = os.clock()
		local ok, err = pcall(job.fn)
		local ms = (os.clock() - t0) * 1000
		if ms > M.stats.max_ms then
			M.stats.max_ms = ms
		end
		M.stats.ran += 1
		if not ok then
			M.stats.failed += 1
			print("after commit " .. job.key .. ": " .. tostring(err))
		end
	end
	return true
end

-- Runs everything queued, including what those jobs queue.
function M.drain()
	if draining then
		return
	end
	draining = true
	local ok, err = pcall(function()
		while run_one() do
		end
	end)
	draining = false
	if not ok then
		error(err, 0)
	end
end

local function start()
	if running then
		return
	end
	running = true
	zeron.task(function()
		local ok, err = pcall(function()
			-- (out of the caller's stack first: zeron.task runs to the first await)
			zeron.sleep(0):await()
			while #order > 0 do
				local i = next_up()
				if i then
					run_one(i)
				end
				if #order > 0 then
					zeron.sleep(if i then 0 else M.LOOK):await()
				end
			end
		end)
		running = false
		if not ok then
			print("after commit: " .. tostring(err))
		end
		if #order > 0 then
			start()
		end
	end)
end

function M.defer(did: any, key: string, fn: () -> ())
	local k = key_of(did, key)
	local job = pending[k]
	if job then
		job.fn = fn
		M.stats.coalesced += 1
		return
	end
	pending[k] = { fn = fn, key = key, did = did, at = M.clock() }
	table.insert(order, k)
	M.stats.queued += 1
	if M.hold then
		return
	end
	if async() then
		start()
	else
		M.drain()
	end
end

-- `fn` runs `seconds` after the first call of a quiet spell, with the newest
-- `fn` given by then (one write for a run of selections, say).
function M.later(did: any, key: string, seconds: number, fn: () -> ())
	local k = key_of(did, key)
	local t = timers[k]
	if t then
		t.fn = fn
		M.stats.coalesced += 1
		return
	end
	if M.hold or not async() then
		M.defer(did, key, fn)
		return
	end
	t = { fn = fn }
	timers[k] = t
	zeron.task(function()
		pcall(function()
			zeron.sleep(seconds):await()
		end)
		timers[k] = nil
		M.defer(did, key, t.fn)
	end)
end

-- Queued (or timed) for (did, key)?
function M.queued(did: any, key: string): boolean
	local k = key_of(did, key)
	return pending[k] ~= nil or timers[k] ~= nil
end

function M.size(): number
	return #order
end

-- Tests: forget everything queued.
function M.reset()
	table.clear(pending)
	table.clear(order)
	table.clear(timers)
	running = false
	draining = false
	M.hold = false
	M.stats = { queued = 0, coalesced = 0, ran = 0, failed = 0, max_ms = 0, yielded = 0 }
end

return M
