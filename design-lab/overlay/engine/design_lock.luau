--!nonstrict
-- A first-come, first-served lock per key (lab-perf/edit, service.luau's
-- `exclusive`). A call that finds the key held queues; the holder hands the
-- key straight to the oldest waiter when it lets go, so nobody polls and no
-- late arrival jumps the queue. An error in the holder still lets go and
-- goes on to its caller. Not re-entrant (as `exclusive` never was): a holder
-- asking for its own key again waits on itself.
--
--   local Lock = require("./design_lock").new(zeron)
--   Lock:run(key, fn, ...)   -- fn's results, or its error
--   Lock:busy(key)           -- held now?
--   Lock:waiting(key)        -- how many queue behind the holder
--
-- Waking: the service's promises (crates/engine/src/plugins/service/
-- prelude.luau) are tables { state, waiters } with a shared metatable, and
-- `await` parks the running task in `waiters`. A waiter here is such a
-- promise, made with that metatable and settled the way the prelude settles
-- one, so the waiting task resumes through its own task step (its reply
-- still goes out when it finishes). Where that shape isn't there (a test's
-- stand-in zeron), waiters poll every few ms instead: same order, same
-- results.

local M = {}

local Lock = {}
Lock.__index = Lock

M.POLL = 0.005

local function promise_meta(zeron: any): any?
	if type(zeron) ~= "table" or type(zeron.sleep) ~= "function" then
		return nil
	end
	local ok, probe = pcall(zeron.sleep, 0)
	if not ok or type(probe) ~= "table" then
		return nil
	end
	local mt = getmetatable(probe)
	if type(mt) ~= "table" or type(mt.await) ~= "function" then
		return nil
	end
	if rawget(probe, "state") == nil or type(rawget(probe, "waiters")) ~= "table" then
		return nil
	end
	return mt
end

function M.new(zeron: any): any
	return setmetatable({ zeron = zeron, held = {}, meta = false,
		-- (how long calls waited for and held a key, in os.clock seconds,
		-- the holder's own waits on the database included)
		stats = { runs = 0, queued = 0, wait_max = 0, hold_max = 0, hold_total = 0 } }, Lock)
end

-- A waiter: `wait()` returns once `wake()` was called (before or after).
function Lock:waiter(): any
	if self.meta == false then
		self.meta = promise_meta(self.zeron) or nil
	end
	local mt = self.meta
	if mt then
		local p = setmetatable({ state = "pending", waiters = {} }, mt)
		return {
			wait = function()
				p:await()
			end,
			wake = function()
				if p.state ~= "pending" then
					return
				end
				p.state = "done"
				p.value = true
				local list = p.waiters
				p.waiters = {}
				for _, w in list do
					w()
				end
			end,
		}
	end
	local w = { woken = false }
	local z = self.zeron
	function w.wait()
		while not w.woken do
			z.sleep(M.POLL):await()
		end
	end
	function w.wake()
		w.woken = true
	end
	return w
end

local function release(self: any, key: any)
	local q = self.held[key]
	if q == nil then
		return
	end
	local w = table.remove(q, 1)
	if w then
		-- The key stays held: it passes to this waiter. It is woken on the
		-- loop's next turn, not here: waking resumes it at once, and its first
		-- stretch of work would run before this caller's reply goes out.
		local z = self.zeron
		local ok = self.meta ~= nil and pcall(function()
			z.sleep(0):after(function()
				w.wake()
			end)
		end)
		if not ok then
			w.wake()
		end
	else
		self.held[key] = nil
	end
end

function Lock:run(key: any, fn: (...any) -> ...any, ...: any): ...any
	local st = self.stats
	st.runs += 1
	local t0 = os.clock()
	local q = self.held[key]
	if q then
		st.queued += 1
		local w = self:waiter()
		table.insert(q, w)
		local okw, e = pcall(w.wait)
		if not okw then
			-- (a wait that failed: out of the queue, or, handed the key
			-- already, it lets go at once)
			local i = table.find(q, w)
			if i then
				table.remove(q, i)
			elseif self.held[key] == q then
				release(self, key)
			end
			error(e, 0)
		end
	else
		self.held[key] = {}
	end
	local t1 = os.clock()
	if t1 - t0 > st.wait_max then
		st.wait_max = t1 - t0
	end
	local r = table.pack(pcall(fn, ...))
	local held_for = os.clock() - t1
	st.hold_total += held_for
	if held_for > st.hold_max then
		st.hold_max = held_for
	end
	release(self, key)
	if not r[1] then
		error(r[2], 0)
	end
	return table.unpack(r, 2, r.n)
end

function Lock:busy(key: any): boolean
	return self.held[key] ~= nil
end

function Lock:waiting(key: any): number
	local q = self.held[key]
	return if q then #q else 0
end

return M
