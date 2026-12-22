--!nonstrict
-- Lane 24 (agent workspace): the service half of parallel agent runs.
-- Installed by engine/parity_ext.luau with env = { zeron, serve, emit,
-- held, exclusive, tell_changed } (reports/CONTRACT-01.md §3).
--
-- Calls (window): agent_runs, agent_runs_preview, agent_runs_launch,
-- agent_runs_revoke, agent_runs_retry, agent_runs_message, agent_runs_dismiss,
-- agent_runs_undo, agent_runs_keep, agent_runs_merge, agent_runs_variations,
-- agent_runs_discard, agent_runs_compact, agent_runs_prefs, agent_runs_models,
-- agent_runs_locate, agent_runs_thumb.
-- Tool (agents): design_run_progress.
-- Events: agent_runs { did, run? }.
--
-- Board records persist in kv "runs:<did>", per-chat usage in
-- "usage:<chat>", the worker chat → board map in "runchat:<chat>".
-- Leases are enforced where every change is saved (Designs.commit): an
-- agent's change to a root leased to another chat, or revoked from it, is
-- refused before it is written, and the snippet reports why.

local Runs = require("../agent_runs")
local Designs = require("../designs")
local Edit = require("../edit")
local Resolve = require("../resolve")
local Layout = require("../layout")
local Variations = require("../variations")
local U = require("../util")

local M = { id = "24-agent-runs" }
M.Runs = Runs

local env: any = nil
local recs: { [string]: any } = {} -- did → decoded record (cache of kv)
local usage: { [string]: any } = {} -- chat → usage record (cache of kv)

local function now(): number
	return os.time()
end

local function fail(code: string, words: string)
	error(code .. ": " .. words, 0)
end

local function json(v: any): string
	return env.zeron.json.encode(v)
end

local function load(did: string): any
	local r = recs[did]
	if r then
		return r
	end
	local ok, raw = pcall(Designs.kv_get, "runs:" .. did)
	r = Runs.decode(if ok then raw else nil)
	recs[did] = r
	return r
end
M.load = load

local function save(did: string)
	local r = recs[did]
	if not r then
		return
	end
	local ok, e = pcall(Designs.kv_set, "runs:" .. did, r)
	if not ok then
		print("agent runs: saving " .. did .. ": " .. tostring(e))
	end
end

local function tell(did: string, run: string?)
	env.emit("agent_runs", { did = did, run = run })
end

local function usage_of(chat: string): any
	local u = usage[chat]
	if u then
		return u
	end
	local ok, raw = pcall(Designs.kv_get, "usage:" .. chat)
	raw = if ok then Runs.plain(raw) else nil
	if type(raw) == "table" and type(raw.cats) == "table" then
		u = raw
		u.seen = if type(u.seen) == "table" then u.seen else {}
		u.captures = if type(u.captures) == "table" then u.captures else {}
		u.calls = tonumber(u.calls) or 0
		for _, c in Runs.CATEGORIES do
			u.cats[c] = tonumber(u.cats[c]) or 0
		end
	else
		u = Runs.new_usage(now())
	end
	usage[chat] = u
	return u
end

local function save_usage(chat: string)
	local u = usage[chat]
	if u then
		pcall(Designs.kv_set, "usage:" .. chat, u)
	end
end

local function reason(err: any): string
	local z = env.zeron
	local code = if z.reason then z.reason(err) else "failed"
	if code == "not_allowed" then
		return "Allow Design Lab to start chats in Settings, Plugins"
	elseif code == "not_found" then
		return "That model or project is not available"
	elseif code == "loop" then
		return "Zeron stopped a message loop"
	end
	local text = tostring(err)
	return string.sub(text, 1, 200)
end

-- the board --

-- Top-level frames with laid-out boxes: { [id] = { id, name, w, h, x, y, page } }.
-- The page a root sits on, as reports/pages.md has it: its own `page`,
-- else the first page ("page" when the doc has no page list). Linked
-- library roots are document-wide: nil, and refs write "*".
local function page_of_root(doc: any, n: any): string?
	if type(n) ~= "table" or n.linked ~= nil then
		return nil
	end
	if type(n.page) == "string" and n.page ~= "" then
		return n.page
	end
	local first = type(doc.pages) == "table" and doc.pages[1]
	return if type(first) == "table" and type(first.id) == "string" then first.id else "page"
end
M.page_of_root = page_of_root

local function frames_of(d: any): ({ [string]: any }, { string })
	local r = Resolve.new(d.doc, d.view_theme)
	local roots = r:roots(d.doc)
	Layout.run(roots)
	local out, order = {}, {}
	for _, n in roots do
		local b = n.__box or {}
		out[n.id] = { id = n.id, name = n.name, x = b.x or 0, y = b.y or 0, w = b.w or 0, h = b.h or 0 }
		table.insert(order, n.id)
	end
	for _, n in U.list(d.doc.children) do
		if out[n.id] then
			out[n.id].page = page_of_root(d.doc, n)
		end
	end
	return out, order
end

-- The root of any node id.
local function root_of(draft: any, id: string): string?
	local f = draft:find(string.match(id, "^([^/]+)") or id)
	local guard = 0
	while f and f.parent and guard < 256 do
		guard += 1
		f = draft:find(f.parent.id)
	end
	return if f then f.node.id else nil
end

local function sig(v: any): string
	local ok, s = pcall(json, v)
	if not ok then
		return "?"
	end
	local h = 5381
	for i = 1, #s, math.max(1, math.floor(#s / 4096)) do
		h = (h * 33 + string.byte(s, i)) % 4294967296
	end
	return `{#s}:{string.format("%x", h)}`
end

local function locate(d: any, ids: { string }): any
	local draft = Edit.draft(d)
	local out = {}
	for _, id in ids do
		if type(id) == "string" and #id <= 200 then
			local f = draft:find(id)
			if f then
				local path, p, guard = {}, f, 0
				while p and guard < 256 do
					guard += 1
					table.insert(path, 1, p.node.id)
					p = if p.parent then draft:find(p.parent.id) else nil
				end
				local root = draft:find(path[1])
				out[id] = {
					name = f.node.name, type = f.node.type, path = path, root = path[1],
					page = root and page_of_root(d.doc, root.node) or nil,
					linked = root and root.node.linked ~= nil or nil,
					hidden = f.node.enabled == false or nil, sig = sig(f.node),
				}
			end
		end
	end
	return out
end
M.locate = locate

-- leases at commit --

local function touched_roots(d: any, candidates: { [string]: boolean }): { string }
	local before = d.before and d.before.roots or {}
	local now_roots = {}
	for _, n in U.list(d.doc.children) do
		now_roots[n.id] = n
	end
	local out = {}
	for id in candidates do
		local n = now_roots[id]
		if n == nil then
			if before[id] ~= nil then
				table.insert(out, id) -- deleted
			end
		else
			Designs.tidy(n)
			local ok, s = pcall(json, n)
			if ok and s ~= before[id] then
				table.insert(out, id)
			end
		end
	end
	table.sort(out)
	return out
end

-- Called with the commit's arguments; raises a draft error to refuse it.
function M.guard(d: any, by: string?, chat: string?)
	if by ~= "agent" or type(d) ~= "table" or type(d.did) ~= "string" then
		return
	end
	local rec = recs[d.did]
	if rec == nil then
		local ok, raw = pcall(Designs.kv_get, "runs:" .. d.did)
		if not ok or raw == nil then
			return
		end
		rec = load(d.did)
	end
	local t = now()
	local cands = {}
	local any = false
	for id, l in rec.leases do
		if (l["until"] or 0) > t and l.owner ~= chat then
			cands[id] = true
			any = true
		end
	end
	if chat and rec.revoked[chat] then
		for id in rec.revoked[chat] do
			cands[id] = true
			any = true
		end
	end
	if not any then
		return
	end
	local touched = touched_roots(d, cands)
	if #touched == 0 then
		return
	end
	local bad = Runs.conflicts(rec.leases, rec.revoked, touched, chat, t)
	if #bad == 0 then
		return
	end
	local b = bad[1]
	local who = b.worker
	local run = b.run and Runs.find_run(rec, b.run)
	if run and b.worker then
		local w = Runs.worker(run, b.worker)
		who = if w then w.name else who
	end
	local msg = if b.revoked
		then `"{b.id}" was taken back from you by the person: make no more changes to it`
		else `"{b.id}" is leased to {who or "another worker"} in agent run {b.run or "?"}: change only your own frames`
	error({ draft_error = msg }, 0)
end

-- worker chats --

local function where_of(args: any): any
	local w = if type(args.where) == "table" then args.where else {}
	return {
		project = Runs.str(w.project, 200), device = Runs.str(w.device, 200), cwd = Runs.str(w.cwd, 2000),
	}
end

local function context_of(d: any, run: any): any
	local frames = frames_of(d)
	local names, pages = {}, {}
	for id, f in frames do
		names[id] = f.name
		pages[id] = f.page
	end
	return { name = d.name, names = names, pages = pages }
end

local function start_worker(d: any, run: any, w: any, where: any)
	local z = env.zeron
	local did = d.did
	local rec = load(did)
	if type(z.new_chat) ~= "function" then
		Runs.transition(run, w, "failed", now(), "This Zeron cannot start chats from plugins")
		Runs.release(rec.leases, `pending:{run.id}:{w.id}`)
		return
	end
	Runs.transition(run, w, "starting", now())
	local prompt = Runs.brief(run, w, context_of(d, run))
	local ok, p = pcall(z.new_chat, {
		prompt = prompt, harness = w.harness, model = w.model, effort = w.effort,
		project = where.project, device = if where.project then nil else where.device,
		cwd = if where.project then nil else where.cwd,
	})
	local function failed(err: any)
		local r2 = load(did)
		local run2 = Runs.find_run(r2, run.id)
		local w2 = run2 and Runs.worker(run2, w.id)
		if w2 then
			Runs.transition(run2, w2, "failed", now(), reason(err))
			Runs.release(r2.leases, `pending:{run.id}:{w.id}`)
			if w2.chat then
				Runs.release(r2.leases, w2.chat, run.id)
			end
		end
		save(did)
		tell(did, run.id)
	end
	if not ok or p == nil then
		failed(p)
		return
	end
	local function started(res: any)
		local chat = type(res) == "table" and (res.chat or res.id) or nil
		if type(chat) ~= "string" or chat == "" then
			failed("no chat id came back")
			return
		end
		local r2 = load(did)
		local run2 = Runs.find_run(r2, run.id)
		local w2 = run2 and Runs.worker(run2, w.id)
		if not w2 then
			return
		end
		w2.chat = chat
		Runs.rebind(r2.leases, `pending:{run.id}:{w.id}`, chat)
		if w2.state == "starting" then
			Runs.transition(run2, w2, "working", now())
		end
		pcall(Designs.kv_set, "runchat:" .. chat, { did = did, run = run.id, worker = w.id })
		save(did)
		tell(did, run.id)
	end
	if type(p) == "table" and type(p.after) == "function" then
		p:after(started, failed)
	else
		started(p)
	end
end

-- The worker a chat is, wherever its run is.
local function worker_of_chat(chat: any): (any?, any?, any?)
	if type(chat) ~= "string" then
		return nil
	end
	local ok, at = pcall(Designs.kv_get, "runchat:" .. chat)
	if not ok or type(at) ~= "table" or type(at.did) ~= "string" then
		return nil
	end
	local rec = load(at.did)
	local run = Runs.find_run(rec, at.run)
	local w = run and Runs.worker(run, at.worker)
	if not w or w.chat ~= chat then
		return nil
	end
	return rec, run, w
end
M.worker_of_chat = worker_of_chat

local function on_turn(kind: string, e: any)
	if type(e) ~= "table" then
		return
	end
	local rec, run, w = worker_of_chat(e.chat)
	if w and w.state == "revoked" then
		-- its frames are back with the person; only what its chat does is noted
		local said = if kind == "turn.started" then "Its chat started another turn."
			elseif kind == "turn.finished" or kind == "turn.errored" then "Its chat's turn ended."
			else nil
		if said then
			w.note = "Frames taken back. " .. said
			save(run.did)
			tell(run.did, run.id)
		end
	end
	if type(e.chat) == "string" and kind == "turn.finished" and type(e.reply) == "string" then
		-- replies count toward every chat that used the board, worker or not
		local u = usage[e.chat]
		if u or rec then
			u = usage_of(e.chat)
			Runs.add_usage(u, "replies", Runs.text_tokens(e.reply))
			save_usage(e.chat)
		end
	end
	if not (rec and run and w) or w.state == "revoked" then
		return
	end
	local t = now()
	if kind == "turn.started" or kind == "chat.input_answered" then
		Runs.transition(run, w, "working", t)
	elseif kind == "chat.awaiting_input" then
		Runs.transition(run, w, "waiting", t, "Waiting for your answer in its chat")
	elseif kind == "turn.finished" then
		local outcome = e.outcome
		if outcome == "completed" then
			if type(e.reply) == "string" then
				w.reply = string.sub(e.reply, 1, 600)
				local refs = {}
				for _, r in Runs.find_refs(e.reply, 12) do
					table.insert(refs, r.ref)
				end
				w.refs = refs
			end
			Runs.transition(run, w, "done", t)
		elseif outcome == "interrupted" then
			Runs.transition(run, w, "stopped", t, "Interrupted in its chat")
		elseif outcome == "limited" then
			Runs.transition(run, w, "failed", t, "Usage limit reached")
		else
			Runs.transition(run, w, "failed", t, "The turn ended with an error")
		end
		if not Runs.ACTIVE[w.state] then
			-- a finished worker keeps its frames from others until the run is
			-- dismissed; a failed or stopped one gives them back
			if w.state ~= "done" then
				Runs.release(rec.leases, w.chat, run.id)
			end
		end
	elseif kind == "turn.errored" then
		Runs.transition(run, w, "failed", t, "The turn ended with an error")
		Runs.release(rec.leases, w.chat, run.id)
	end
	save(run.did)
	tell(run.did, run.id)
end
M.on_turn = on_turn

-- document changes --

-- Runs `f(draft)` as one person's undo step labelled `label`. Called from
-- service calls that `serve` already runs alone on the Design (`exclusive`).

-- The harnesses this device can run, with their models, read from Zeron's
-- own catalogs (zeron.models per harness). Kept for an hour, in memory and
-- in kv, so opening the launcher never asks every harness again.
local catalog: any = nil
local CATALOG_TTL = 60 * 60 * 1000

local function read_catalog(device: string?): any
	local z = env.zeron
	local out = { harnesses = {}, fetched_at = now(), device = device }
	if type(z.models) ~= "function" then
		out.error = "This Zeron cannot list models for plugins"
		return out
	end
	-- start every read first, then wait: harnesses answer in parallel
	local pending = {}
	for _, h in Runs.HARNESSES do
		local ok, p = pcall(z.models, h, { device = device })
		if ok then
			table.insert(pending, { id = h, p = p })
		end
	end
	local mock = nil
	for _, it in pending do
		local got, list = pcall(function()
			return if type(it.p) == "table" and type(it.p.await) == "function" then it.p:await() else it.p
		end)
		if got and type(list) == "table" then
			local models = {}
			for _, m in list do
				if type(m) == "table" and type(m.id) == "string" then
					table.insert(models, { id = m.id, label = Runs.str(m.label, 60) or m.id, efforts = Runs.plain(m.efforts) })
				end
			end
			local row = { id = it.id, label = Runs.HARNESS_LABEL[it.id] or it.id, models = models }
			if it.id == "mock" then
				mock = row
			else
				table.insert(out.harnesses, row)
			end
		end
	end
	-- the mock harness only when nothing real is there (test profiles)
	if #out.harnesses == 0 and mock then
		table.insert(out.harnesses, mock)
	end
	return out
end

function M.catalog(device: string?, refresh: boolean?): any
	if not catalog then
		local ok, raw = pcall(Designs.kv_get, "harnesses")
		catalog = if ok and type(raw) == "table" and type(raw.harnesses) == "table" then raw else nil
	end
	local fresh = catalog and catalog.device == device and type(catalog.fetched_at) == "number"
		and now() - catalog.fetched_at < CATALOG_TTL and catalog.fetched_at <= now()
	if refresh or not fresh then
		catalog = read_catalog(device)
		if not catalog.error then
			pcall(Designs.kv_set, "harnesses", catalog)
		end
	end
	return catalog
end

-- Where a version's layer `rf` lands in the target frame `tf`:
-- { match? = id, choices = { { id, name, type, path, likely? } } }.
-- One layer with the same name and type matches. Otherwise the layer at the
-- same index path, if it has the same type, is the likely choice, and every
-- other layer with that name and type (or that type, without one) joins the
-- choices, up to 12.
function M.merge_targets(draft: any, tf: any, rf: any, version_root: string): any
	local path, p = {}, rf
	while p and p.node.id ~= version_root do
		table.insert(path, 1, p.index)
		p = if p.parent then draft:find(p.parent.id) else nil
	end
	local by_path = tf.node
	for _, k in path do
		by_path = by_path and type(by_path.children) == "table" and by_path.children[k] or nil
	end
	if by_path and by_path.type ~= rf.node.type then
		by_path = nil
	end
	local named, typed = {}, {}
	local trail: { string } = {}
	local function walk(n: any, depth: number)
		if depth > 0 then
			local row = { id = n.id, name = n.name or n.type, type = n.type, path = table.concat(trail, " / ") }
			if n.type == rf.node.type then
				if n.name == rf.node.name then
					table.insert(named, row)
				else
					table.insert(typed, row)
				end
			end
		end
		if type(n.children) == "table" and depth < 32 then
			if depth > 0 then
				table.insert(trail, n.name or n.type)
			end
			for _, c in n.children do
				if type(c) == "table" then
					walk(c, depth + 1)
				end
			end
			if depth > 0 then
				table.remove(trail)
			end
		end
	end
	walk(tf.node, 0)
	if #named == 1 then
		return { match = named[1].id, choices = {} }
	end
	local pool = if #named > 1 then named else typed
	local out = {}
	if by_path then
		for _, r in pool do
			if r.id == by_path.id then
				r.likely = true
				table.insert(out, r)
			end
		end
		if #out == 0 then
			table.insert(out, { id = by_path.id, name = by_path.name or by_path.type, type = by_path.type, path = "", likely = true })
		end
	end
	for _, r in pool do
		if #out >= 12 then
			break
		end
		if not by_path or r.id ~= by_path.id then
			table.insert(out, r)
		end
	end
	-- no name match and only the same-path layer: that is the counterpart
	if #named == 0 and by_path and #out == 1 then
		return { match = by_path.id, choices = {} }
	end
	return { choices = out }
end

local function person_edit(d: any, label: string, f: (any) -> ()): any
	local draft = Edit.draft(d)
	local ok, err = pcall(f, draft)
	if ok then
		ok, err = pcall(draft.finish, draft)
	end
	if not ok then
		Designs.rollback(d)
		local msg = if type(err) == "table" and err.draft_error then err.draft_error else tostring(err)
		fail("bad_params", msg)
	end
	local committed = Designs.commit(d, label, "person", nil)
	if committed then
		env.tell_changed(d, committed, "person", label, nil, nil, nil)
	end
	return committed
end
M.person_edit = person_edit

local function need_run(args: any): (any, any, any)
	if type(args.did) ~= "string" then
		fail("bad_params", "needs a did")
	end
	local d = env.held(args.did)
	local rec = load(d.did)
	local run = Runs.find_run(rec, args.run)
	if not run then
		fail("not_found", "That agent run is no longer on this board")
	end
	return d, rec, run
end

local function need_worker(run: any, key: any): any
	local w = type(key) == "string" and Runs.worker(run, key) or nil
	if not w then
		fail("not_found", "No such worker in this run")
	end
	return w
end

-- install --

function M.install(e: any)
	env = e
	local z = e.zeron
	local serve = e.serve

	-- Lease enforcement where every change is saved.
	if not Designs.__p24_guard then
		local commit = Designs.commit
		Designs.__p24_guard = true
		Designs.commit = function(d: any, label: string, by: string, chat: string?, ...: any): any
			M.guard(d, by, chat)
			return commit(d, label, by, chat, ...)
		end
	end

	-- Design context accounting for every tool this plugin answers.
	if type(z.tool) == "function" and not z.__p24_tool then
		local tool = z.tool
		z.__p24_tool = true
		z.tool = function(t: any)
			if type(t) == "table" and type(t.run) == "function" and type(t.name) == "string" then
				local run, name = t.run, t.name
				t.run = function(args: any, call: any): any
					local r = run(args, call)
					local chat = call and call.chat
					if type(chat) == "string" and name ~= "design_run_progress" then
						pcall(function()
							local u = usage_of(chat)
							Runs.account(u, name, args, r, json, now())
							save_usage(chat)
						end)
					end
					return r
				end
			end
			return tool(t)
		end
	end

	for _, ev in { "turn.started", "turn.finished", "turn.errored", "chat.awaiting_input", "chat.input_answered" } do
		if type(z.on) == "function" then
			pcall(z.on, ev, function(data: any)
				local ok, err = pcall(on_turn, ev, data)
				if not ok then
					print("agent runs: " .. ev .. ": " .. tostring(err))
				end
			end)
		end
	end

	serve("agent_runs", function(args)
		local d = e.held(args.did)
		local rec = load(d.did)
		if Runs.expire(rec.leases, now()) > 0 then
			save(d.did)
		end
		local by_chat, all = {}, {}
		for _, r in rec.runs do
			for _, w in r.workers do
				if w.chat then
					local u = usage_of(w.chat)
					by_chat[w.chat] = Runs.breakdown(u, w.model)
					table.insert(all, u)
				end
			end
		end
		return {
			did = d.did, version = d.version, runs = rec.runs, leases = rec.leases, prefs = rec.prefs,
			usage = by_chat, total = Runs.breakdown(Runs.sum_usage(all), nil),
			can_start = type(z.new_chat) == "function", undo = rec.undo[#rec.undo] and rec.undo[#rec.undo].label or nil,
		}
	end, true)

	-- A chat's usage (any chat that used this board's tools).
	serve("agent_runs_usage", function(args)
		if type(args.chat) ~= "string" then
			fail("bad_params", "needs a chat")
		end
		return Runs.breakdown(usage_of(args.chat), args.model)
	end, true)

	local function plan_for(d: any, args: any): (any, any, any, any)
		local s, errors = Runs.settings(args.settings)
		local frames = frames_of(d)
		local ids = if type(args.ids) == "table" then args.ids else ((Designs.kv_get("sel:" .. d.did) or {}).ids or {})
		local draft = Edit.draft(d)
		local seen, picked = {}, {}
		for _, id in ids do
			local r = type(id) == "string" and root_of(draft, id) or nil
			if r and frames[r] and not seen[r] then
				seen[r] = true
				table.insert(picked, frames[r])
			end
		end
		local workers, why = Runs.plan(picked, s)
		if not workers then
			table.insert(errors, why)
		end
		local rec = load(d.did)
		if workers and s.mode == "split" then
			local t = now()
			for _, w in workers do
				for _, id in w.scope do
					local l = rec.leases[id]
					if l and (l["until"] or 0) > t then
						table.insert(errors, `"{frames[id].name or id}" is already leased to another run`)
					end
				end
			end
		end
		return s, errors, workers, picked
	end

	serve("agent_runs_preview", function(args)
		local d = e.held(args.did)
		local s, errors, workers, picked = plan_for(d, args)
		local out = { settings = s, errors = errors, frames = picked }
		if workers then
			local run = Runs.new_run("preview", d.did, s, workers, now(), args.chips, picked[1] and picked[1].id)
			local ctx = context_of(d, run)
			for _, w in workers do
				if w.copy_of then
					w.scope = { w.copy_of }
				end
				w.brief = Runs.brief(run, w, ctx)
			end
			out.workers = workers
			out.diff = Runs.preview(run, context_of(d, run), if s.explore == "balanced" then "faithful" else "balanced")
		end
		return out
	end, true)

	serve("agent_runs_launch", function(args)
		local d = e.held(args.did)
		local s, errors, workers, picked = plan_for(d, args)
		if #errors > 0 or not workers then
			return { error = errors[1] or "Nothing to run", errors = errors }
		end
		local rec = load(d.did)
		rec.seq += 1
		local id = `r{rec.seq}`
		local target = picked[1]
		-- compete and iterate: one copy of the target per worker, side by side
		if s.mode ~= "split" then
			local spots = Runs.placements(target, #workers)
			local made = {}
			person_edit(d, `Prepare {#workers} {if s.mode == "iterate" then "iterations" else "versions"}`, function(draft)
				for i, w in workers do
					local nid = draft:copy(target.id, nil, { name = w.version_name, x = spots[i].x, y = spots[i].y })
					made[i] = nid
				end
			end)
			for i, w in workers do
				w.scope = { made[i] }
				w.version_frame = made[i]
				w.copy_of = nil
			end
		end
		local run = Runs.new_run(id, d.did, s, workers, now(), if type(args.chips) == "table" then args.chips else {}, target.id)
		local t = now()
		for _, w in workers do
			local ok, bad = Runs.lease(rec.leases, w.scope, `pending:{id}:{w.id}`, id, w.id, t)
			if not ok then
				return { error = `"{bad[1]}" is leased to another run` }
			end
		end
		Runs.add_run(rec, run)
		save(d.did)
		tell(d.did, id)
		local where = where_of(args)
		for _, w in run.workers do
			start_worker(d, run, w, where)
		end
		save(d.did)
		tell(d.did, id)
		return { run = run }
	end)

	-- Takes frames back from one worker or all active ones, here only: their
	-- later edits are refused. Nothing is sent to their chats and no turn is
	-- stopped (Zeron can't yet stop one exact turn for a plugin).
	serve("agent_runs_revoke", function(args)
		local d, rec, run = need_run(args)
		local list = if args.worker then { need_worker(run, args.worker) } else run.workers
		local revoked = 0
		for _, w in list do
			if Runs.ACTIVE[w.state] then
				Runs.transition(run, w, "revoked", now(), "Frames taken back. Its chat isn't stopped: stop it in Zeron.")
				revoked += 1
				Runs.release(rec.leases, `pending:{run.id}:{w.id}`)
				if w.chat then
					Runs.release(rec.leases, w.chat, run.id)
					rec.revoked[w.chat] = rec.revoked[w.chat] or {}
					for _, id in w.scope do
						rec.revoked[w.chat][id] = true
					end
				end
			end
		end
		save(d.did)
		tell(d.did, run.id)
		return { revoked = revoked, run = run }
	end)

	serve("agent_runs_retry", function(args)
		local d, rec, run = need_run(args)
		local w = need_worker(run, args.worker)
		if w.state ~= "failed" then
			fail("bad_params", "Only a failed worker can be retried")
		end
		local ok, bad = Runs.lease(rec.leases, w.scope, w.chat or `pending:{run.id}:{w.id}`, run.id, w.id, now())
		if not ok then
			fail("conflict", `"{bad[1]}" is leased to another run now`)
		end
		if w.chat then
			-- the same chat goes on: a follow-up message
			Runs.transition(run, w, "starting", now())
			if rec.revoked[w.chat] then
				rec.revoked[w.chat] = nil
			end
			local sent = pcall(z.send_message, { chat = w.chat, text = "Please try again: " .. Runs.brief(run, w, context_of(d, run)) })
			if not sent then
				Runs.transition(run, w, "failed", now(), "Could not message its chat")
			end
		else
			start_worker(d, run, w, where_of(args))
		end
		save(d.did)
		tell(d.did, run.id)
		return { run = run }
	end)

	serve("agent_runs_message", function(args)
		local d, rec, run = need_run(args)
		local w = need_worker(run, args.worker)
		local text = Runs.str(args.text, 8000)
		if not text then
			fail("bad_params", "Type a message")
		end
		if not w.chat then
			fail("bad_params", "This worker has no chat yet")
		end
		if w.state == "stopped" or w.state == "revoked" then
			fail("bad_params", if w.state == "revoked" then "Its frames were taken back" else "Its turn was stopped")
		end
		if type(z.send_message) ~= "function" then
			fail("not_allowed", "This Zeron cannot message chats from plugins")
		end
		local did, rid, wid = d.did, run.id, w.id
		local p = z.send_message({ chat = w.chat, text = text })
		if type(p) == "table" and type(p.after) == "function" then
			p:after(function() end, function(err)
				local r2 = load(did)
				local run2 = Runs.find_run(r2, rid)
				local w2 = run2 and Runs.worker(run2, wid)
				if w2 then
					w2.note = "Message not sent: " .. reason(err)
					save(did)
					tell(did, rid)
				end
			end)
		end
		if w.state == "done" then
			Runs.transition(run, w, "working", now())
			Runs.lease(rec.leases, w.scope, w.chat, run.id, w.id, now())
		end
		save(d.did)
		tell(d.did, run.id)
		return { run = run }
	end)

	serve("agent_runs_dismiss", function(args)
		local d, rec, run = need_run(args)
		if Runs.ACTIVE[run.state] or run.state == "starting" or run.state == "working" then
			fail("bad_params", "Take back its frames before dismissing it")
		end
		local _, i = Runs.find_run(rec, run.id)
		Runs.push_undo(rec, "Dismiss run", run, i)
		table.remove(rec.runs, i)
		Runs.release(rec.leases, nil, run.id)
		save(d.did)
		tell(d.did)
		return { undo = "Dismiss run" }
	end)

	serve("agent_runs_undo", function(args)
		local d = e.held(args.did)
		local rec = load(d.did)
		local label = Runs.undo(rec)
		save(d.did)
		tell(d.did)
		return { undone = label }
	end)

	-- Keep one version in the target's place (one undo step). The target
	-- keeps its id, name and position, so links to it keep working.
	serve("agent_runs_keep", function(args)
		local d, rec, run = need_run(args)
		local w = need_worker(run, args.worker)
		if run.mode == "split" or not w.version_frame then
			fail("bad_params", "Only competing versions and iterations can be kept")
		end
		if Runs.ACTIVE[w.state] then
			fail("bad_params", "Wait for this worker to finish, or stop it")
		end
		person_edit(d, `Keep {w.name}`, function(draft)
			local tf = draft:find(run.target)
			local vf = draft:find(w.version_frame)
			if not tf then
				draft:fail("The original frame was deleted")
			end
			if not vf then
				draft:fail("This version's frame was deleted")
			end
			local live = tf.node
			local node = table.remove(vf.list, vf.index)
			draft:stale()
			tf = draft:find(run.target)
			node.id = run.target
			node.name = live.name
			node.x, node.y = live.x, live.y
			if live.page ~= nil then
				node.page = live.page
			end
			tf.list[tf.index] = node
			draft:stale()
			draft:changed_id(run.target)
		end)
		w.kept = true
		w.version_frame = nil
		Runs.release(rec.leases, nil, run.id)
		save(d.did)
		tell(d.did, run.id)
		return { kept = w.name }
	end)

	-- Replace one region of the target with the same region of a version.
	-- `region` is a layer inside the version frame. Its counterpart in the
	-- target is the one layer with the same name and type. With several, or
	-- none and no same-type layer at the same index path, nothing changes:
	-- the answer is `choose`, the candidates for the person to pick from,
	-- and the call is made again with `into`.
	serve("agent_runs_merge", function(args)
		local d, _rec, run = need_run(args)
		local w = need_worker(run, args.worker)
		if run.mode == "split" or not w.version_frame then
			fail("bad_params", "Merge needs a version frame")
		end
		if type(args.region) ~= "string" then
			fail("bad_params", "Pick a region inside the version")
		end
		local into = if type(args.into) == "string" then args.into else nil
		local label = "Merge region"
		local choices: any = nil
		local ok, err = pcall(person_edit, d, `Merge region from {w.name}`, function(draft)
			local rf = draft:find(args.region)
			if not rf or root_of(draft, args.region) ~= w.version_frame or args.region == w.version_frame then
				draft:fail("Pick a layer inside this version's frame")
			end
			local tf = draft:find(run.target)
			if not tf then
				draft:fail("The original frame was deleted")
			end
			local plan = M.merge_targets(draft, tf, rf, w.version_frame)
			local match = nil
			if into then
				if into == run.target or root_of(draft, into) ~= run.target then
					draft:fail("Pick a layer inside the original frame")
				end
				match = into
			elseif plan.match then
				match = plan.match
			elseif #plan.choices > 0 then
				choices = plan.choices
				draft:fail("choose")
			else
				draft:fail(`"{rf.node.name}" has no counterpart in the original`)
			end
			local mf = draft:find(match)
			local parent = mf.parent and mf.parent.id or nil
			local index = mf.index
			local props = {}
			if mf.node.x ~= nil then
				props.x = mf.node.x
			end
			if mf.node.y ~= nil then
				props.y = mf.node.y
			end
			local nid = draft:copy(args.region, parent, props)
			draft:move(nid, parent, index - 1)
			draft:delete({ match })
			label = `Merged "{rf.node.name}"`
		end)
		if not ok then
			if choices then
				return { choose = choices, region = args.region }
			end
			error(err, 0)
		end
		save(d.did)
		tell(d.did, run.id)
		return { merged = label }
	end)

	-- Every finished version becomes a Variations set on the target (the
	-- Variations bar flips between them), and the version frames go.
	serve("agent_runs_variations", function(args)
		local d, rec, run = need_run(args)
		if run.mode == "split" then
			fail("bad_params", "Split runs have no versions")
		end
		local entries = {}
		person_edit(d, "Versions to variations", function(draft)
			local frames = {}
			for _, w in run.workers do
				if w.version_frame and not Runs.ACTIVE[w.state] then
					local vf = draft:find(w.version_frame)
					if vf then
						local node = U.deep_copy(vf.node)
						table.insert(entries, { name = string.sub(`{w.name} {Runs.short_model(w.model)}`, 1, 40), node = node })
						table.insert(frames, w.version_frame)
					end
				end
			end
			if #entries == 0 then
				draft:fail("No finished versions to compare")
			end
			draft:delete(frames)
			Variations.make(draft, run.target, entries, {}, nil)
		end)
		for _, w in run.workers do
			if w.version_frame and not Runs.ACTIVE[w.state] then
				w.version_frame = nil
				w.kept = "variation"
			end
		end
		Runs.release(rec.leases, nil, run.id)
		save(d.did)
		tell(d.did, run.id)
		return { count = #entries }
	end)

	-- Remove the remaining version frames of a finished run (one undo step).
	serve("agent_runs_discard", function(args)
		local d, rec, run = need_run(args)
		local ids = {}
		for _, w in run.workers do
			if w.version_frame and not Runs.ACTIVE[w.state] then
				table.insert(ids, w.version_frame)
			end
		end
		if #ids == 0 then
			return { removed = 0 }
		end
		person_edit(d, "Discard versions", function(draft)
			local live = {}
			for _, id in ids do
				if draft:find(id) then
					table.insert(live, id)
				end
			end
			if #live > 0 then
				draft:delete(live)
			end
		end)
		for _, w in run.workers do
			if w.version_frame and not Runs.ACTIVE[w.state] then
				w.version_frame = nil
			end
		end
		Runs.release(rec.leases, nil, run.id)
		save(d.did)
		tell(d.did, run.id)
		return { removed = #ids }
	end)

	-- Compaction: asks the chat to compact its context, and starts a new
	-- accounting period (the old totals are kept as `previous`).
	serve("agent_runs_compact", function(args)
		if type(args.chat) ~= "string" then
			fail("bad_params", "needs a chat")
		end
		if type(z.send_message) ~= "function" then
			fail("not_allowed", "This Zeron cannot message chats from plugins")
		end
		-- (no `did` in args: this call must not hold the Design while it waits)
		local p = z.send_message({ chat = args.chat, text = "/compact Keep the design did, leased frames, layer refs and open requests. Drop old screenshots and design_state dumps." })
		if type(p) == "table" and type(p.await) == "function" then
			p:await()
		end
		local old = usage_of(args.chat)
		local fresh = Runs.new_usage(now())
		fresh.previous = { cats = old.cats, calls = old.calls, since = old.since, until_ = now() }
		usage[args.chat] = fresh
		save_usage(args.chat)
		if type(args.board) == "string" then
			tell(args.board)
		end
		return { compacted = true }
	end)

	serve("agent_runs_prefs", function(args)
		local d = e.held(args.did)
		local rec = load(d.did)
		local p = if type(args.prefs) == "table" then args.prefs else {}
		local out = table.clone(rec.prefs)
		if type(p.cursors) == "boolean" then
			out.cursors = p.cursors
		end
		if type(p.labels) == "boolean" then
			out.labels = p.labels
		end
		if p.size == "s" or p.size == "m" or p.size == "l" then
			out.size = p.size
		end
		if type(p.hidden) == "table" then
			local h = {}
			for k, v in p.hidden do
				if type(k) == "string" and v == true then
					h[k] = true
				end
			end
			out.hidden = h
		end
		if type(p.where) == "table" then
			out.where = where_of({ where = p.where })
		end
		if type(p.defaults) == "table" then
			out.defaults = { harness = Runs.str(p.defaults.harness, 64), model = Runs.str(p.defaults.model, 120), effort = Runs.str(p.defaults.effort, 32) }
		end
		rec.prefs = out
		save(d.did)
		tell(d.did)
		return { prefs = out }
	end)

	serve("agent_runs_models", function(args)
		if type(z.models) ~= "function" then
			return { models = {}, error = "This Zeron cannot list models for plugins" }
		end
		local harness = Runs.str(args.harness, 64) or "claude-code"
		local ok, p = pcall(z.models, harness, { device = Runs.str(args.device, 200) })
		if not ok then
			return { models = {}, error = reason(p) }
		end
		local got, list = pcall(function()
			return if type(p) == "table" and type(p.await) == "function" then p:await() else p
		end)
		if not got then
			return { models = {}, error = reason(list) }
		end
		local out = {}
		for _, m in (if type(list) == "table" then list else {}) do
			if type(m) == "table" and type(m.id) == "string" then
				table.insert(out, { id = m.id, label = Runs.str(m.label, 60) or m.id, efforts = Runs.plain(m.efforts) })
			end
		end
		return { harness = harness, models = out }
	end, true)

	serve("agent_runs_harnesses", function(args)
		local c = M.catalog(Runs.str(args.device, 200), args.refresh == true)
		return { harnesses = c.harnesses, fetched_at = c.fetched_at, error = c.error }
	end, true)

	serve("agent_runs_locate", function(args)
		local d = e.held(args.did)
		local ids = if type(args.ids) == "table" then args.ids else {}
		if #ids > 64 then
			ids = table.move(ids, 1, 64, 1, {})
		end
		return { version = d.version, nodes = locate(d, ids) }
	end, true)

	-- A small PNG of a frame for result cards and chips (needs a Design
	-- window to render; nil when none answers).
	serve("agent_runs_thumb", function(args)
		local d = e.held(args.did)
		if type(args.id) ~= "string" then
			fail("bad_params", "needs an id")
		end
		local render = M.render_png
		if type(render) ~= "function" then
			return { error = "Previews are unavailable in this build" }
		end
		local scale = math.clamp(tonumber(args.scale) or 0.2, 0.05, 1)
		local png, why = render(d, args.id, scale)
		return { png = png, error = why }
	end, true)

	-- A worker reports progress (it may only report for itself).
	z.tool({
		name = "design_run_progress",
		run = function(args: any, call: any): any
			local chat = call and call.chat
			if type(args.did) ~= "string" or type(args.run) ~= "string" or type(args.worker) ~= "string" then
				return { error = "Pass did, run and worker from your brief" }
			end
			local ok, d = pcall(e.held, args.did)
			if not ok then
				return { error = "No such design" }
			end
			local rec = load(d.did)
			local run = Runs.find_run(rec, args.run)
			local w = run and Runs.worker(run, args.worker)
			if not w then
				return { error = "No such run or worker on this design" }
			end
			if w.chat ~= chat then
				return { error = "Report progress only for your own worker" }
			end
			local fine, why = Runs.progress(run, w, args, now())
			if not fine then
				return { error = why }
			end
			if w.state == "done" and rec.leases then
				-- keep the frames leased until the person keeps or dismisses
				for _, id in w.scope do
					if rec.leases[id] then
						rec.leases[id]["until"] = now() + Runs.LEASE_TTL
					end
				end
			end
			save(d.did)
			tell(d.did, run.id)
			return { ok = true, state = w.state, run = run.state, done = w.done, total = w.total }
		end,
	})
end

return M
