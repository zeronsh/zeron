--!nonstrict
-- Lane 29, window side of the edit lease (engine/workspace.luau). One
-- session per window VM. `fenced(service, did, zeron)` wraps the Canvas's
-- service (tab/service_source.luau) so each write names this window's
-- lease; the service refuses a write when another session edits. A write
-- refused that way is kept for recovery (Apply again, Save as copy,
-- Discard) instead of being lost or replayed behind anyone's back.
--
-- The first window to open a Design edits it; others view it read-only
-- until it is free, then take it without asking (the file format). The owner's windows
-- may take over from anyone.

local M = {}

-- This window VM's session: the service hands it out once (ws_session), so
-- two windows never share one, whatever their clocks or random state. All
-- Canvases of this window, and reopening a Design in it, share it. Nil
-- until the answer comes; calls that need it wait for it (with_session).
M.SESSION = nil :: string?
M.NAME = "Design Lab"
M.BEAT_MS = 10000

M.WRITES = { edit = true, undo = true, redo = true, undo_to = true }

local per: { [string]: any } = {}

local asking = false
local waiting: { { ok: () -> (), bad: (string) -> () } } = {}

local function valid(s: any): boolean
	return type(s) == "string" and #s > 4 and #s <= 160 and string.sub(s, 1, 4) == "win:" and string.match(s, "^[%w_%-%.:]+$") ~= nil
end

local function unavailable(why: any): string
	local s = tostring(why)
	if string.sub(s, 1, 22) == "workspace_unavailable:" then
		return s
	end
	return "workspace_unavailable: " .. s
end

-- Runs `ok` once this window has its session (at once if it has one).
-- `raw`: a service to ask. A failed ask fails what waits; the next call
-- asks again.
local function with_session(raw: any, ok: () -> (), bad: ((string) -> ())?)
	if M.SESSION then
		ok()
		return
	end
	table.insert(waiting, { ok = ok, bad = bad or function() end })
	if asking then
		return
	end
	asking = true
	local function settle(err: string?)
		asking = false
		local list = waiting
		waiting = {}
		for _, w in list do
			if err then
				pcall(w.bad, err)
			else
				w.ok()
			end
		end
	end
	local okCall, promise = pcall(function()
		return raw:call("ws_session", {})
	end)
	if not okCall then
		settle(unavailable(promise))
		return
	end
	promise:after(function(r)
		local s = type(r) == "table" and r.session or nil
		if valid(s) then
			if not M.SESSION then
				M.SESSION = s
			end
			settle(nil)
		else
			settle("workspace_unavailable: no window session")
		end
	end, function(err)
		settle(unavailable(err))
	end)
end

local function blank(): any
	return { lease = nil, here = {}, stash = nil, lost = nil, meta = nil, handoff = nil, feed = {}, head = 0, snapshots = {} }
end

-- The window's view of a Design's workspace: a ui.state the UI reads.
function M.state(did: string): any
	local p = per[did]
	if p then
		return p.state
	end
	return ui.state(`ws29.{did}`, blank())
end

-- In a patch, removes the key: a nil in a table is no key at all, so
-- `{ stash = nil }` would change nothing.
local NONE = table.freeze({})

local function set(did: string, patch: any)
	local p = per[did]
	if not p then
		return
	end
	local cur: any = p.state:peek()
	local v = table.clone(cur)
	for k, x in patch do
		if x == NONE then
			v[k] = nil
		else
			v[k] = x
		end
	end
	if patch.lost ~= nil and patch.lost ~= NONE then
		p.lost_n += 1
	end
	if patch.lease ~= nil and type(patch.lease) == "table" and patch.lease.held then
		p.token = patch.lease.token
		v.lost = nil
	end
	p.state:set(v)
end

function M.lease_arg(did: string): any
	local p = per[did]
	return { session = M.SESSION, token = p and p.token or nil, name = M.NAME }
end

-- Read-only: someone else holds the lease (and it hasn't lapsed).
function M.read_only(did: string): boolean
	local p = per[did]
	if not p then
		return false
	end
	local l = p.state:peek().lease
	return type(l) == "table" and not l.held and l.holder ~= nil and not l.claimable
end

local function toast(p: any, text: string)
	local now = os.clock()
	if p.last_toast and now - p.last_toast < 2.5 and p.last_text == text then
		return
	end
	p.last_toast, p.last_text = now, text
	if p.zeron and p.zeron.toast then
		pcall(p.zeron.toast, "Design Lab · " .. text)
	end
end

-- A refused write that could not be kept for recovery (too large, too many
-- waiting, storage failed): lost unless redone, so the person is told.
local function not_kept(p: any, err: any)
	local why = tostring(err)
	toast(p, "Not kept for recovery: " .. (string.match(why, "^stash_full: (.+)$") or why))
end

-- A ws_* call, sent once the window has its session. `args` is a table
-- or a function building it then (so it names the session).
-- The unsaved changes a reply names, for set(): the service numbers this
-- window's stash at every change (`stash_rev`), so a reply older than the
-- one shown (a beat or refresh answered late, a Discard overtaken by a newer
-- refused edit) leaves it alone: nil, no key. Otherwise the stash, or NONE
-- when there is none. A service without numbers: every reply counts.
local function stash_of(p: any, r: any, stash: any): any
	local rev = type(r) == "table" and tonumber(r.stash_rev) or nil
	if rev then
		if rev < p.stash_rev then
			return nil
		end
		p.stash_rev = rev
	end
	if type(stash) == "table" then
		return stash
	end
	return NONE
end

-- Once the Design is closed in this window (ws_dispose) nothing more is
-- sent for it, and answers to what was sent before are dropped: the same
-- Design opened again is a new view, with its own lease and stash.
local function call(p: any, name: string, args: any, ok: ((any) -> ())?, bad: ((any) -> ())?)
	with_session(p.raw, function()
		if p.disposed then
			return
		end
		local a = if type(args) == "function" then args() else args
		local promise = p.raw:call(name, a)
		promise:after(function(r)
			if ok and not p.disposed then
				ok(r)
			end
		end, function(err)
			if bad and not p.disposed then
				bad(err)
			end
		end)
	end, function(err)
		if bad and not p.disposed then
			bad(err)
		end
	end)
end

local function args_of(did: string, extra: any?): any
	local a = { did = did, session = M.SESSION, name = M.NAME, token = per[did] and per[did].token or nil }
	for k, v in (extra or {}) do
		a[k] = v
	end
	return a
end

function M.refresh(did: string)
	local p = per[did]
	if not p then
		return
	end
	call(p, "ws_state", function() return args_of(did) end, function(r)
		set(did, { lease = r.lease, here = r.here or {}, stash = stash_of(p, r, r.stash), meta = r.meta, snapshots = r.snapshots or {},
			feed = r.feed or {}, head = r.head or 0, handoff = r.handoff, web = r.web })
	end)
end

function M.claim(did: string, takeover: boolean?, done: ((boolean) -> ())?)
	local p = per[did]
	if not p then
		return
	end
	call(p, "ws_lease", function() return args_of(did, { action = if takeover then "takeover" else "claim" }) end, function(r)
		set(did, { lease = r.lease })
		if done then
			done(r.lease and r.lease.held == true)
		end
	end, function(err)
		toast(p, "Could not take editing: " .. tostring(err))
		if done then
			done(false)
		end
	end)
end

function M.release(did: string)
	local p = per[did]
	if not p then
		return
	end
	call(p, "ws_lease", function() return args_of(did, { action = "release" }) end, function(r)
		p.token = nil
		set(did, { lease = r.lease })
	end)
end

function M.recover(did: string, mode: string, done: ((any) -> ())?)
	local p = per[did]
	if not p then
		return
	end
	-- Exactly the changes shown when asked, by their ids: changes refused
	-- after them stay stashed, and a second click or a late answer for
	-- changes already recovered removes nothing (the reply is `stale`).
	-- Nothing shown, or a stash without ids: ask for the state instead.
	local shown = p.state:peek().stash
	local ids = if type(shown) == "table" and type(shown.ids) == "table" then table.clone(shown.ids) else nil
	if not ids or #ids == 0 then
		M.refresh(did)
		return
	end
	local lostThen = p.lost_n
	local function settled(r: any)
		local patch: any = { stash = stash_of(p, r, r and r.stash) }
		if p.lost_n == lostThen and not (r and r.stale) then
			patch.lost = NONE
		end
		set(did, patch)
	end
	call(p, "ws_recover", function()
		return args_of(did, { mode = mode, ids = ids })
	end, function(r)
		settled(r)
		if r.stale then
			-- already done by an earlier request: nothing more to say
			return
		elseif mode == "copy" then
			toast(p, `Saved your changes as {r.name or "a copy"}`)
		elseif mode == "retry" then
			toast(p, "Your changes are applied")
		end
		if done then
			done(r)
		end
	end, function(err)
		local why = tostring(err)
		if string.sub(why, 1, 8) == "nothing:" then
			-- Already gone (recovered from another view of this window).
			settled(nil)
		else
			-- Nothing was removed: the changes stay for another try.
			toast(p, why)
		end
		M.refresh(did)
	end)
end

function M.snapshot(did: string, label: string?)
	local p = per[did]
	if not p then
		return
	end
	call(p, "ws_snapshot", function() return args_of(did, { label = label }) end, function(r)
		set(did, { snapshots = r.snapshots or {} })
		toast(p, `Saved {r.snapshot and r.snapshot.label or "snapshot"}`)
	end, function(err)
		toast(p, "Snapshot failed: " .. tostring(err))
	end)
end

function M.restore(did: string, n: number, copy: boolean?, opened: ((any) -> ())?)
	local p = per[did]
	if not p then
		return
	end
	call(p, "ws_restore", function() return { did = did, n = n, copy = copy == true, lease = M.lease_arg(did) } end, function(r)
		if copy and opened then
			opened(r)
		end
		toast(p, if copy then `Opened {r.name or "a copy"}` else "Snapshot restored")
	end, function(err)
		toast(p, "Restore failed: " .. tostring(err))
		M.refresh(did)
	end)
end

function M.import_handoff(did: string, text: string, done: ((any) -> ())?)
	local p = per[did]
	if not p then
		return
	end
	call(p, "ws_handoff_import", function() return { text = text, session = M.SESSION, name = M.NAME, token = p.token } end, function(r)
		local n = #(r.conflicts or {})
		toast(p, if n > 0 then `Applied {r.applied} browser changes, {n} conflicted` else `Applied {r.applied} browser changes`)
		if done then
			done(r)
		end
	end, function(err)
		toast(p, "Import failed: " .. tostring(err))
	end)
end

local function beat(did: string)
	local p = per[did]
	if not p or p.disposed then
		return
	end
	call(p, "ws_lease", function() return args_of(did, { action = "beat" }) end, function(r)
		local was = p.state:peek().lease
		local patch: any = { lease = r.lease, here = r.here or {}, stash = stash_of(p, r, r.stash) }
		if r.lease and r.lease.lost and was and was.held then
			patch.lost = r.lease.lost
		end
		set(did, patch)
		-- Free: take it without asking, unless changes wait for a decision.
		if r.lease and not r.lease.held and r.lease.claimable and not r.stash then
			M.claim(did)
		end
	end)
end

-- Keeps a refused write's ops for recovery (all of them or none). Kept:
-- shown, while this view is open (closed: shown when the Design opens
-- again). Not kept, also when the answer comes after closing: said in a
-- toast; what is shown stays as it was.
local function keep(p: any, did: string, args: any)
	with_session(p.raw, function()
		local okSend, promise = pcall(function()
			return p.raw:call("ws_stash", { did = did, session = M.SESSION, name = M.NAME, ops = args.ops, label = args.label })
		end)
		if not okSend then
			not_kept(p, promise)
			return
		end
		promise:after(function(r)
			if not p.disposed then
				set(did, { stash = stash_of(p, r, r.stash) })
			end
		end, function(e)
			not_kept(p, e)
		end)
	end, function(e)
		not_kept(p, e)
	end)
end

local function opened(did: string)
	local p = per[did]
	call(p, "ws_open", function() return args_of(did) end, function(r)
		set(did, { lease = r.lease, here = r.here or {}, stash = stash_of(p, r, r.stash), meta = r.meta, handoff = r.handoff, head = r.feed or 0 })
		M.refresh(did)
	end, function(err)
		print("Design Lab workspace: " .. tostring(err))
	end)
end

local function listen(did: string)
	local p = per[did]
	local raw = p.raw
	table.insert(p.offs, raw:on("ws_lease", function(e: any)
		if type(e) ~= "table" or e.did ~= did then
			return
		end
		local mine = e.holder and e.holder.session == M.SESSION
		local was = p.state:peek().lease
		if e.lost and e.lost.session == M.SESSION then
			set(did, { lost = { by = e.lost.by, takeover = e.lost.takeover, revoked = e.lost.revoked } })
			toast(p, `{e.lost.by or "Someone"} took over editing`)
		end
		if not mine then
			beat(did)
		elseif was and not was.held then
			M.refresh(did)
		end
	end))
	table.insert(p.offs, raw:on("ws_presence", function(e: any)
		if type(e) == "table" and e.did == did then
			set(did, { here = e.here or {} })
		end
	end))
	table.insert(p.offs, raw:on("ws_feed", function(e: any)
		if type(e) ~= "table" or e.did ~= did then
			return
		end
		-- (lab-perf/edit) one event carries every entry since the last one
		-- (`entries`); an older service sends one entry per event
		local batch = if type(e.entries) == "table" and #e.entries > 0 then e.entries else { e }
		local list = table.clone(p.state:peek().feed or {})
		local web = nil
		for _, x in batch do
			if type(x) == "table" then
				table.insert(list, x)
				-- Live change notifications: a browser's or another window's change.
				if x.session ~= M.SESSION and x.by == "web" then
					web = x
				end
			end
		end
		while #list > 40 do
			table.remove(list, 1)
		end
		set(did, { feed = list, head = e.seq })
		if web then
			toast(p, `{web.who} {string.lower(web.label or "edited")}`)
		end
	end))
	table.insert(p.offs, raw:on("ws_snapshots", function(e: any)
		if type(e) == "table" and e.did == did then
			M.refresh(did)
		end
	end))
	table.insert(p.offs, raw:on("ws_handoff", function(e: any)
		if type(e) ~= "table" or e.did ~= did then
			return
		end
		set(did, { handoff = { by = e.by, version = e.version } })
		toast(p, `{e.by or "A browser"} handed editing to Design Lab`)
		M.claim(did)
	end))
end

-- `raw`: the Canvas's service (Guard.service). Returns the same interface.
function M.fenced(raw: any, did: string, zeron: any?): any
	local old = per[did]
	if old and not old.disposed then
		old.users += 1
		return old.proxy
	end
	local p: any = { raw = raw, zeron = zeron, token = nil, offs = {}, users = 1, disposed = false, stash_rev = 0, lost_n = 0,
		state = ui.state(`ws29.{did}`, blank()) }
	per[did] = p
	p.state:set(blank())
	local proxy = {}
	-- (lab-perf/edit) an edit this closed view can't send is kept, as a refused
	-- one is (recovery offers it when the Design opens again); what the
	-- caller is told.
	local function closed(name: string, args: any, why: string): string
		if name ~= "edit" or type(args) ~= "table" or type(args.ops) ~= "table" or #args.ops == 0 then
			return why
		end
		keep(p, did, args)
		return why .. "; the change is kept for when it opens again"
	end
	-- A write before this window has its session (the first moments after
	-- it opens): sent once the session comes, as an ordinary fenced write;
	-- refused if it can't come. Nothing is ever sent without a lease.
	local function pending_write(px: any, name: string, args: any, opts: any?): any
		local real: any, failure: string? = nil, nil
		local queued: { { ok: any, failed: any } } = {}
		-- Settles as failed, once: every waiting callback is told, and the
		-- write is never sent after that.
		local function fail(err: string)
			if real or failure then
				return
			end
			failure = err
			local list = queued
			queued = {}
			for _, q in list do
				if q.failed then
					q.failed(err)
				end
			end
		end
		with_session(raw, function()
			if failure then
				return
			end
			if p.disposed then
				fail(closed(name, args, "workspace_unavailable: the Design was closed before editing opened"))
				return
			end
			real = px:call(name, args, opts)
			local list = queued
			queued = {}
			for _, q in list do
				real:after(q.ok, q.failed)
			end
		end, function(err)
			fail(err)
		end)
		return {
			after = function(_pr: any, ok: any, failed: any)
				if real then
					return real:after(ok, failed)
				elseif failure then
					if failed then
						failed(failure)
					end
				else
					table.insert(queued, { ok = ok, failed = failed })
				end
				return nil
			end,
			-- Can't wait here for the session: the caller is told it failed,
			-- and then it has (it is never sent later).
			await = function(_pr: any)
				if real then
					return real:await()
				end
				fail("workspace_unavailable: Design Lab is still opening editing, try again")
				error(failure, 0)
			end,
		}
	end
	function proxy.on(_self: any, name: string, f: any)
		return raw:on(name, f)
	end
	function proxy.call(_self: any, name: string, args: any, opts: any?): any
		local write = M.WRITES[name] or (name == "copy" and type(args) == "table" and args.cut == true)
		if not write or type(args) ~= "table" then
			return raw:call(name, args, opts)
		end
		if p.disposed then
			-- A closed view never writes (nor under a reopened view's lease).
			local why = closed(name, args, "workspace_unavailable: the Design was closed in this window")
			return {
				after = function(_pr: any, _ok: any, failed: any)
					if failed then
						failed(why)
					end
					return nil
				end,
				await = function(_pr: any)
					error(why, 0)
				end,
			}
		end
		if not M.SESSION then
			return pending_write(proxy, name, args, opts)
		end
		local a = table.clone(args)
		a.lease = M.lease_arg(did)
		local promise = raw:call(name, a, opts)
		return {
			after = function(_pr: any, ok: any, failed: any)
				return promise:after(function(r)
					if p.disposed then
						if ok then
							ok(r)
						end
						return
					end
					if p.state:peek().lease and not p.state:peek().lease.held then
						-- A free lease was claimed for this write.
						beat(did)
					end
					if ok then
						ok(r)
					end
				end, function(err: any)
					local why = tostring(err)
					if p.disposed then
						-- Closed meanwhile: still kept for when it opens again.
						if string.find(why, "edit_locked", 1, true) and name == "edit" and type(args.ops) == "table" and #args.ops > 0 then
							keep(p, did, args)
						end
					elseif string.find(why, "edit_locked", 1, true) then
						if name == "edit" and type(args.ops) == "table" and #args.ops > 0 then
							keep(p, did, args)
						end
						local msg = string.match(why, "edit_locked: (.+)$") or "Someone else is editing"
						toast(p, "Not saved. " .. msg)
						beat(did)
					end
					if failed then
						failed(err)
					end
				end)
			end,
			await = function(_pr: any)
				return promise:await()
			end,
		}
	end
	-- Let go when the Canvas lets go (service_source's dispose).
	function proxy.ws_dispose()
		p.users -= 1
		if p.users > 0 or p.disposed then
			return
		end
		p.disposed = true
		for _, off in p.offs do
			pcall(off)
		end
		if p.stop then
			pcall(p.stop)
		end
		if M.SESSION then
			pcall(function()
				raw:call("ws_lease", args_of(did, { action = "leave" })):after(function() end, function() end)
			end)
		end
		per[did] = nil
	end
	p.proxy = proxy
	listen(did)
	opened(did)
	local okEvery, stop = pcall(ui.every, M.BEAT_MS, function()
		beat(did)
	end)
	if okEvery and type(stop) == "function" then
		p.stop = stop
	end
	return proxy
end

return M
