--!nonstrict
-- Generation jobs, kept per Design so a pending, failed or finished request
-- survives a restart with its brief, its provider and the fill it replaced.
--
--   local Jobs = require("./gen_jobs")({get = Designs.kv_get, set = Designs.kv_set}, os.time)
--
-- Keys: gen:jobs:<did> (a list, oldest first), gen:refs:<did> (reference
-- images), gen:dir:<did> (art direction), gen:prefs (the chosen image model,
-- SVG provider and stock source), gen:attr:<image key> (stock credits).
--
-- A job: { id, did, layer, kind = "image" | "svg" | "stock", provider, providerLabel,
--   route = "local" | "agent", prompt, direction?, refs = {key…}, run, variant, of, seed?,
--   width?, height?, parent?, status, error?, ticket?, prior = {fill} | {children},
--   result? = {url, key, w, h} | {id}, attribution?, svg?, applied?, restored?,
--   created, updated, by, chat? }
-- Status: queued, generating, applying, needs_agent (a chat agent fulfils it),
-- completed, failed, conflict (a result exists but the layer changed), cancelled.

local MAX_JOBS = 64
local MAX_REFS = 8
local ACTIVE = { queued = true, generating = true, applying = true, needs_agent = true }
local LOCAL_ACTIVE = { queued = true, generating = true, applying = true }

return function(kv: any, clock: (() -> number)?)
	local now = clock or os.time
	local M = {}
	M.MAX_JOBS, M.MAX_REFS, M.ACTIVE = MAX_JOBS, MAX_REFS, ACTIVE
	local cache: { [string]: { any } } = {}
	local serial = 0
	-- Tickets the running service handed out. A persisted local job with a
	-- ticket outside this set was interrupted by a restart.
	local live: { [string]: boolean } = {}

	local function key(did: string): string
		return "gen:jobs:" .. did
	end

	local function save(did: string)
		local list = cache[did]
		kv.set(key(did), if list and #list > 0 then list else nil)
	end

	local function load(did: string): { any }
		local list = cache[did]
		if list then
			return list
		end
		local stored = kv.get(key(did))
		list = if type(stored) == "table" then stored else {}
		local changed = false
		for _, job in list do
			if LOCAL_ACTIVE[job.status] and not (job.ticket and live[job.ticket]) then
				job.status, job.error, job.ticket = "failed", "Interrupted when Design Lab restarted. Retry to run it again.", nil
				job.updated = now()
				changed = true
			end
		end
		cache[did] = list
		if changed then
			save(did)
		end
		return list
	end

	function M.list(did: string): { any }
		return load(did)
	end

	function M.get(did: string, id: string): any?
		for _, job in load(did) do
			if job.id == id then
				return job
			end
		end
		return nil
	end

	function M.for_layer(did: string, layer: string): { any }
		local out = {}
		for _, job in load(did) do
			if job.layer == layer then
				table.insert(out, job)
			end
		end
		return out
	end

	function M.new_id(prefix: string): string
		serial += 1
		return string.format("%s-%x-%d-%04x", prefix, now(), serial, math.random(0, 0xffff))
	end

	-- Drops the oldest finished jobs past the limit; active ones stay.
	local function trim(list: { any })
		local i = 1
		while #list > MAX_JOBS and i <= #list do
			if ACTIVE[list[i].status] then
				i += 1
			else
				table.remove(list, i)
			end
		end
	end

	function M.add(did: string, job: any): any
		local list = load(did)
		job.id = job.id or M.new_id("g")
		job.did = did
		job.created = job.created or now()
		job.updated = now()
		table.insert(list, job)
		trim(list)
		save(did)
		return job
	end

	function M.update(did: string, id: string, fields: any): any?
		local job = M.get(did, id)
		if not job then
			return nil
		end
		for k, v in fields do
			if v == M.NONE then
				job[k] = nil
			else
				job[k] = v
			end
		end
		job.updated = now()
		save(did)
		return job
	end
	M.NONE = {} -- (update: clears a field)

	function M.remove(did: string, id: string): boolean
		local list = load(did)
		for i, job in list do
			if job.id == id then
				table.remove(list, i)
				save(did)
				return true
			end
		end
		return false
	end

	function M.track(ticket: string)
		live[ticket] = true
	end

	function M.forget(did: string)
		cache[did] = nil
		kv.set(key(did), nil)
		kv.set("gen:refs:" .. did, nil)
		kv.set("gen:dir:" .. did, nil)
	end

	-- The newest run on a layer that wasn't cancelled: later results of an
	-- older run never paint over it.
	function M.latest_run(did: string, layer: string): string?
		local best, at = nil, -1
		for i, job in load(did) do
			if job.layer == layer and job.status ~= "cancelled" and i > at then
				best, at = job.run, i
			end
		end
		return best
	end

	-- ── references, art direction, preferences, credits ─────────────────

	function M.refs(did: string): { any }
		local r = kv.get("gen:refs:" .. did)
		return if type(r) == "table" then r else {}
	end

	function M.set_refs(did: string, list: { any })
		kv.set("gen:refs:" .. did, if #list > 0 then list else nil)
	end

	function M.add_ref(did: string, ref: any): (boolean, string?)
		local list = M.refs(did)
		for _, r in list do
			if r.key == ref.key then
				return false, "Already a reference"
			end
		end
		if #list >= MAX_REFS then
			return false, `Use at most {MAX_REFS} references`
		end
		table.insert(list, { key = ref.key, name = string.sub(tostring(ref.name or "Reference"), 1, 60), on = true })
		M.set_refs(did, list)
		return true, nil
	end

	function M.direction(did: string): string
		local d = kv.get("gen:dir:" .. did)
		return if type(d) == "string" then d else ""
	end

	function M.set_direction(did: string, text: string)
		kv.set("gen:dir:" .. did, if text ~= "" then text else nil)
	end

	function M.prefs(): any
		local p = kv.get("gen:prefs")
		return if type(p) == "table" then p else {}
	end

	function M.set_pref(kind: string, id: string?)
		local p = table.clone(M.prefs())
		p[kind] = id
		kv.set("gen:prefs", p)
	end

	function M.credit(image_key: string): any?
		local c = kv.get("gen:attr:" .. image_key)
		return if type(c) == "table" then c else nil
	end

	function M.set_credit(image_key: string, attribution: any)
		kv.set("gen:attr:" .. image_key, attribution)
	end

	return M
end
