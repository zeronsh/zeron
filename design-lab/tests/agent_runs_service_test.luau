--!nonstrict
-- Lane 24 service half (engine/ext/p24_agent_runs.luau) on the real
-- assembled engine (Designs, Edit, Resolve, Layout, Variations) with an
-- in-memory database. Chats are mocks: nothing is sent anywhere.
-- Run from design-lab after assembly (or with build/design-lab pointing at
-- a parity loader output): luau tests/agent_runs_service_test.luau
local S = require("./review_support")
local ROOT = "../build/design-lab/"
local Designs = require(ROOT .. "engine/designs")
local Edit = require(ROOT .. "engine/edit")
local Variations = require(ROOT .. "engine/variations")
local Ext = require(ROOT .. "engine/ext/p24_agent_runs")
local test, eq, ok, raises = S.test, S.eq, S.ok, S.raises

-- text measures as the shaper would, roughly (layout needs one)
require(ROOT .. "engine/text").use(function(str, o)
	return #str * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end)

local device = S.use("pc")
local Z = S.zeron
-- the fake db reads equality only: the undo history's trims need ranges
local exec = Z.db.exec
local function cmp(a, op, b)
	if op == ">" then
		return a > b
	elseif op == ">=" then
		return a >= b
	elseif op == "<" then
		return a < b
	end
	return a <= b
end
-- and it ignores ORDER BY: the undo steps read the newest or oldest one
local query = Z.db.query
Z.db.query = function(sql, params)
	local head, col, dir, lim = string.match(sql, "^(.-)%s+ORDER BY ([%w_]+) (%u+) LIMIT (%d+)$")
	if head then
		local out = query(head, params):await()
		table.sort(out, function(a, b)
			if dir == "DESC" then
				return (a[col] or 0) > (b[col] or 0)
			end
			return (a[col] or 0) < (b[col] or 0)
		end)
		local n = tonumber(lim)
		local cut = table.move(out, 1, math.min(n, #out), 1, {})
		return { await = function() return cut end }
	end
	return query(sql, params)
end
Z.db.exec = function(sql, params)
	if string.find(sql, "OVER (", 1, true) then
		return { await = function() return {} end } -- size trim: nothing to trim here
	end
	local t, col, op = string.match(sql, "^DELETE FROM ([%w_]+) WHERE did = %? AND ([%w_]+) ([<>]=?) %?$")
	if t then
		local keep = {}
		for _, r in device.tables[t] or {} do
			if not (r.did == params[1] and cmp(r[col] or 0, op, params[2])) then
				table.insert(keep, r)
			end
		end
		device.tables[t] = keep
		return { await = function() return {} end }
	end
	return exec(sql, params)
end
Designs.init(Z)
S.Designs = Designs

-- ── mocks ────────────────────────────────────────────────────────────────

local pending = {} -- new_chat promises not yet answered
local chats, sent, listeners, tools, events, changed = {}, {}, {}, {}, {}, {}
local refuse_chats = nil
local function deferred()
	local p = { cbs = {} }
	function p:after(okf, errf)
		self.okf, self.errf = okf, errf
		if self.done then
			if self.err then
				if errf then
					errf(self.value)
				end
			elseif okf then
				okf(self.value)
			end
		end
		return self
	end
	function p:resolve(v)
		self.done, self.value = true, v
		if self.okf then
			self.okf(v)
		end
	end
	function p:reject(v)
		self.done, self.err, self.value = true, true, v
		if self.errf then
			self.errf(v)
		end
	end
	function p:await()
		return self.value
	end
	return p
end
Z.new_chat = function(s)
	table.insert(chats, s)
	local p = deferred()
	if refuse_chats then
		p:reject(refuse_chats)
	else
		table.insert(pending, p)
	end
	return p
end
Z.send_message = function(s)
	table.insert(sent, s)
	local p = deferred()
	p:resolve({ status = "sent", chat = s.chat })
	return p
end
Z.models = function(harness)
	local p = deferred()
	p:resolve({ { id = "claude-opus-5-5", label = "Opus 5.5" }, { id = "claude-haiku-5-5", label = "Haiku 5.5" } })
	return p
end
Z.reason = function(err)
	return string.match(tostring(err), "^([%a_]+):") or "failed"
end
Z.on = function(ev, fn)
	listeners[ev] = fn
	return function() end
end
-- the tool registry the service's own tools go through (wrapped by the lane)
Z.tool = function(t)
	tools[t.name] = t
end

local calls = {}
local env = {
	zeron = Z,
	serve = function(name, fn)
		calls[name] = fn
	end,
	emit = function(name, data)
		table.insert(events, { name = name, data = data })
	end,
	held = function(did)
		local okk, d = pcall(Designs.get, did)
		if not okk then
			error("not_found: no Design " .. tostring(did), 0)
		end
		return d
	end,
	exclusive = function(_did, f, ...)
		return f(...)
	end,
	tell_changed = function(d, c, by, label)
		table.insert(changed, { did = d.did, by = by, label = label, version = c.version })
	end,
}
Ext.install(env)
-- a plugin tool registered after install is wrapped for accounting
Z.tool({ name = "design_guide", run = function(args)
	return { text = string.rep("guide ", 200), topic = args.topic }
end })
Z.tool({ name = "design_execute", run = function(args)
	return { version = 1, imageContent = { { type = "image", data = S.png(1600, 1000) } } }
end })

local function doc()
	return {
		version = "1.0",
		children = {
			{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 844,
				children = {
					{ id = "title", name = "Title", type = "text", content = "Hi" },
					{ id = "cta", name = "CTA", type = "frame", width = 120, height = 40 },
				} },
			{ id = "settings", name = "Settings", type = "frame", x = 500, y = 0, width = 390, height = 844,
				children = { { id = "toggle", name = "Toggle", type = "frame", width = 40, height = 20 } } },
			{ id = "pricing", name = "Pricing", type = "frame", x = 1000, y = 0, width = 800, height = 600 },
		},
	}
end

local function answer_chats(prefix)
	local n = 0
	while #pending > 0 do
		n += 1
		table.remove(pending, 1):resolve({ status = "sent", chat = `{prefix}{n}`, id = "m" .. n })
	end
	return n
end

local function agent_edit(d, chat, f)
	local draft = Edit.draft(d)
	f(draft)
	draft:finish()
	local okk, err = pcall(Designs.commit, d, "agent edit", "agent", chat)
	if not okk then
		Designs.rollback(d)
	end
	return okk, err
end

local function root_ids(d)
	local t = {}
	for _, n in d.doc.children do
		table.insert(t, n.id)
	end
	return t
end

-- ── tests ────────────────────────────────────────────────────────────────

local d = Designs.create("Shop", doc())
local did = d.did

test("preview plans without changing the board or starting chats", function()
	local v = d.version
	local r = calls.agent_runs_preview({ did = did, ids = { "title" }, settings = { mode = "compete", count = 3, explore = "surprise", seed = 9 } })
	eq(#r.errors, 0)
	eq(#r.workers, 3)
	ok(string.find(r.workers[1].brief, "did=" .. did, 1, true), "brief names the board")
	ok(#r.diff > 0, "the exploration change is previewed")
	eq(d.version, v, "no change")
	eq(#chats, 0, "no chat started")
	local bad = calls.agent_runs_preview({ did = did, ids = { "home" }, settings = { mode = "split", count = 3, brief = "x" } })
	ok(#bad.errors > 0, "split with too few frames is refused")
end)

local run
test("launch competing versions: copies side by side, leases, one chat per model", function()
	local before = #d.doc.children
	local r = calls.agent_runs_launch({ did = did, ids = { "cta" }, where = { project = "proj1" }, chips = {},
		settings = { mode = "compete", count = 3, brief = "Make it premium", workers = {
			{ name = "Ada", model = "claude-opus-5-5", harness = "claude-code" },
			{ name = "Bo", model = "claude-haiku-5-5", harness = "claude-code" },
		} } })
	ok(r.run, tostring(r.error))
	run = r.run
	eq(#d.doc.children, before + 3, "three version frames")
	eq(changed[#changed].label, "Prepare 3 versions", "one undo step")
	local names = {}
	for i = before + 1, #d.doc.children do
		table.insert(names, d.doc.children[i].name)
		ok(d.doc.children[i].x >= 390, "placed to the right of the target")
	end
	eq(names[1], "Home Version 1")
	eq(#chats, 3)
	eq(chats[1].model, "claude-opus-5-5")
	eq(chats[2].model, "claude-haiku-5-5")
	eq(chats[3].model, nil, "default model")
	eq(chats[1].project, "proj1")
	ok(string.find(chats[1].prompt, 'worker="w1"', 1, true))
	ok(string.find(chats[2].prompt, 'You are "Bo"', 1, true))
	eq(run.workers[1].state, "starting")
	eq(answer_chats("chat"), 3)
	local rec = Ext.load(did)
	local w1 = rec.runs[1].workers[1]
	eq(w1.chat, "chat1")
	eq(w1.state, "working")
	eq(rec.leases[w1.scope[1]].owner, "chat1", "lease moved to the chat")
	eq(rec.leases[w1.scope[1]].worker, "w1")
end)

test("leases: a worker's change to another worker's frame is refused, its own is saved", function()
	local rec = Ext.load(did)
	local v1, v2 = rec.runs[1].workers[1].scope[1], rec.runs[1].workers[2].scope[1]
	local okk, err = agent_edit(d, "chat2", function(draft)
		draft:update(v1, { name = "Stolen" })
	end)
	ok(not okk, "refused")
	ok(string.find(err.draft_error, "leased to Ada", 1, true), tostring(err and err.draft_error))
	local f = Edit.draft(d):find(v1)
	eq(f.node.name, "Home Version 1", "nothing written")
	local fine = agent_edit(d, "chat2", function(draft)
		draft:update(v2, { name = "Home Version 2" })
		local kids = Edit.draft(d):find(v2).node.children
		draft:update(kids[1].id, { content = "Premium" })
	end)
	ok(fine, "own frame")
	local free, ferr = agent_edit(d, "chat9", function(draft)
		draft:update("pricing", { name = "Plans" })
	end)
	ok(free, "unleased frames stay open: " .. tostring(ferr and (ferr.draft_error or ferr)))
	-- the person is never blocked
	local draft = Edit.draft(d)
	draft:update(v1, { name = "Home Version 1" })
	draft:finish()
	ok(pcall(Designs.commit, d, "person edit", "person", nil))
end)

test("progress tool: only the worker's own chat may report", function()
	local t = tools.design_run_progress
	local wrong = t.run({ did = did, run = run.id, worker = "w1", done = 1, total = 3 }, { chat = "chat2" })
	ok(wrong.error, "another chat is refused")
	local r = t.run({ did = did, run = run.id, worker = "w1", done = 2, total = 3, note = "Hero", focus = "x" }, { chat = "chat1" })
	eq(r.done, 2)
	eq(r.state, "working")
	local missing = t.run({ did = did }, { chat = "chat1" })
	ok(missing.error)
end)

test("turn events move workers; replies carry refs and count as replies", function()
	listeners["chat.awaiting_input"]({ chat = "chat3" })
	eq(Ext.load(did).runs[1].workers[3].state, "waiting")
	listeners["turn.started"]({ chat = "chat3" })
	eq(Ext.load(did).runs[1].workers[3].state, "working")
	listeners["turn.finished"]({ chat = "chat2", outcome = "completed", reply = `Done: design:{did}/*/title updated` })
	local w2 = Ext.load(did).runs[1].workers[2]
	eq(w2.state, "done")
	eq(w2.refs[1], `design:{did}/*/title`)
	local u = calls.agent_runs_usage({ chat = "chat2" })
	ok(u.rows[6].tokens > 0, "reply tokens")
	listeners["turn.finished"]({ chat = "chat3", outcome = "limited" })
	local w3 = Ext.load(did).runs[1].workers[3]
	eq(w3.state, "failed")
	eq(w3.error, "Usage limit reached")
	eq(Ext.load(did).leases[w3.scope[1]], nil, "a failed worker gives its frame back")
	listeners["turn.finished"]({ chat = "stranger", outcome = "completed" })
end)

test("tool accounting: design context per chat with oversized captures", function()
	tools.design_guide.run({ topic = "layout" }, { chat = "chat1" })
	tools.design_guide.run({ topic = "layout" }, { chat = "chat1" })
	tools.design_execute.run({ snippet = "TakeScreenshot()" }, { chat = "chat1" })
	local b = calls.agent_runs_usage({ chat = "chat1", model = "claude-opus-5-5" })
	local by = {}
	for _, r in b.rows do
		by[r.cat] = r.tokens
	end
	ok(by.skills > 0 and by.cache == by.skills, "second identical guide read is a cache read")
	ok(by.captures > 1500, "capture estimated from the PNG header")
	eq(#b.oversized, 1)
	ok(b.compact)
	local all = calls.agent_runs({ did = did })
	ok(all.usage.chat1 and all.total.total > 0)
	eq(all.can_start, true)
end)

test("take back frames: here only, nothing sent, no turn stopped, later edits refused", function()
	local n = #sent
	local asked = {}
	Z.interrupt = function(a)
		table.insert(asked, a)
	end
	-- a caller's claim that the turn was stopped proves nothing
	local r = calls.agent_runs_revoke({ did = did, run = run.id, worker = "w1", interrupted = true })
	Z.interrupt = nil
	eq(r.revoked, 1)
	eq(#sent, n, "nothing is sent to its chat")
	eq(#asked, 0, "no turn is interrupted")
	local w1 = Ext.load(did).runs[1].workers[1]
	eq(w1.state, "revoked")
	ok(string.find(w1.note, "isn't stopped", 1, true), "says its chat goes on: " .. tostring(w1.note))
	eq(w1.stop, nil)
	local rec = Ext.load(did)
	local v1 = rec.runs[1].workers[1].scope[1]
	eq(rec.leases[v1], nil)
	local okk, err = agent_edit(d, "chat1", function(draft)
		draft:update(v1, { name = "After stop" })
	end)
	ok(not okk and string.find(err.draft_error, "taken back", 1, true), "revoked")
	local again = calls.agent_runs_revoke({ did = did, run = run.id, worker = "w1" })
	eq(again.revoked, 0)
	raises(function()
		calls.agent_runs_retry({ did = did, run = run.id, worker = "w1" })
	end, "Only a failed worker")
	raises(function()
		calls.agent_runs_message({ did = did, run = run.id, worker = "w1", text = "go on" })
	end, "taken back")
	eq(#sent, n)
end)

test("after frames are taken back, a replaced, ended or closed turn changes only the note", function()
	local n = #sent
	local function w1()
		return Ext.load(did).runs[1].workers[1]
	end
	-- the person starts another turn in that chat: nothing is adopted
	listeners["turn.started"]({ chat = "chat1" })
	eq(w1().state, "revoked")
	ok(string.find(w1().note, "another turn", 1, true), tostring(w1().note))
	ok(not agent_edit(d, "chat1", function(draft)
		draft:update(w1().scope[1], { name = "From the new turn" })
	end), "its frames stay taken back")
	-- that turn is interrupted in its chat, then the chat is closed
	listeners["turn.finished"]({ chat = "chat1", outcome = "interrupted" })
	eq(w1().state, "revoked", "not reported as a stop of ours")
	ok(string.find(w1().note, "turn ended", 1, true))
	listeners["turn.errored"]({ chat = "chat1" })
	eq(w1().state, "revoked")
	eq(calls.agent_runs_revoke({ did = did, run = run.id }).revoked, 0, "take back all: nothing active left")
	eq(#sent, n, "nothing sent at any point")
end)

test("merge a region from a version into the original, one undo step", function()
	local rec = Ext.load(did)
	local w2 = rec.runs[1].workers[2]
	local vf = Edit.draft(d):find(w2.version_frame).node
	local region = vf.children[1].id
	local r = calls.agent_runs_merge({ did = did, run = run.id, worker = "w2", region = region })
	ok(string.find(r.merged, "Title", 1, true))
	local home = Edit.draft(d):find("home").node
	eq(home.children[1].content, "Premium", "the version's text replaced the original's")
	eq(home.children[1].name, "Title")
	ok(home.children[1].id ~= region, "fresh ids")
	eq(changed[#changed].label, "Merge region from Bo")
	raises(function()
		calls.agent_runs_merge({ did = did, run = run.id, worker = "w2", region = "settings" })
	end, "inside this version")
	Designs.undo(d)
	eq(Edit.draft(d):find("home").node.children[1].content, "Hi", "undo restores")
end)

test("keep a version in the target's place keeps its id and position", function()
	local rec = Ext.load(did)
	local w2 = rec.runs[1].workers[2]
	local vframe = w2.version_frame
	local count = #d.doc.children
	raises(function()
		calls.agent_runs_keep({ did = did, run = run.id, worker = "w9" })
	end, "No such worker")
	local r = calls.agent_runs_keep({ did = did, run = run.id, worker = "w2" })
	eq(r.kept, "Bo")
	eq(#d.doc.children, count - 1, "the version frame moved into place")
	local home = Edit.draft(d):find("home")
	eq(home.node.name, "Home")
	eq(home.node.x, 0)
	eq(home.node.children[1].content, "Premium")
	eq(Edit.draft(d):find(vframe), nil)
	Designs.undo(d)
	ok(Edit.draft(d):find(vframe), "undo brings the version back")
	eq(Edit.draft(d):find("home").node.children[1].content, "Hi")
end)

test("versions become a Variations set; discard and dismiss with undo", function()
	-- finish the remaining workers first
	listeners["turn.finished"]({ chat = "chat1", outcome = "completed", reply = "ok" })
	local r = calls.agent_runs_variations({ did = did, run = run.id })
	ok(r.count >= 1, "versions moved into a set")
	local set = Variations.summary(d.doc)
	ok(set and set.home, "the target now has variations")
	ok(set.home.count == r.count + 1, "original plus versions")
	local rid = run.id
	local dz = calls.agent_runs_dismiss({ did = did, run = rid })
	eq(dz.undo, "Dismiss run")
	eq(#Ext.load(did).runs, 0)
	local u = calls.agent_runs_undo({ did = did })
	eq(u.undone, "Dismiss run")
	eq(Ext.load(did).runs[1].id, rid)
end)

test("split runs share frames; refused chats fail cleanly with a reason", function()
	refuse_chats = "not_allowed: messages.send"
	local r = calls.agent_runs_launch({ did = did, ids = { "settings", "pricing" }, settings = { mode = "split", count = 2, brief = "Tidy spacing" } })
	ok(r.run)
	local rec = Ext.load(did)
	local split = rec.runs[1]
	eq(split.mode, "split")
	eq(split.workers[1].state, "failed")
	ok(string.find(split.workers[1].error, "Allow Design Lab", 1, true), split.workers[1].error)
	eq(rec.leases.settings, nil, "no lease left behind")
	eq(rec.leases.pricing, nil)
	refuse_chats = nil
	local again = calls.agent_runs_retry({ did = did, run = split.id, worker = "w1" })
	ok(again.run)
	eq(answer_chats("split"), 1)
	eq(Ext.load(did).runs[1].workers[1].chat, "split1")
	local busy = calls.agent_runs_preview({ did = did, ids = { "settings", "pricing" }, settings = { mode = "split", count = 2, brief = "x" } })
	ok(#busy.errors > 0, "leased frames cannot be split again")
end)

test("iterations: discard removes the version frames in one undo step", function()
	local count = #d.doc.children
	local r = calls.agent_runs_launch({ did = did, ids = { "toggle" }, settings = { mode = "iterate", count = 2, axis = "style" } })
	ok(r.run, tostring(r.error))
	eq(#d.doc.children, count + 2)
	ok(string.find(chats[#chats].prompt, "iteration along style", 1, true), "axis in the brief")
	answer_chats("it")
	-- Zeron reports one turn interrupted in its chat: that is "stopped"
	listeners["turn.finished"]({ chat = "it1", outcome = "interrupted" })
	local w = Ext.load(did).runs[1].workers[1]
	eq(w.state, "stopped")
	eq(w.note, "Interrupted in its chat")
	local n = #sent
	local back = calls.agent_runs_revoke({ did = did, run = r.run.id })
	eq(back.revoked, 1, "take back all: only the active one")
	eq(#sent, n)
	local gone = calls.agent_runs_discard({ did = did, run = r.run.id })
	eq(gone.removed, 2)
	eq(#d.doc.children, count)
	eq(changed[#changed].label, "Discard versions")
	Designs.undo(d)
	eq(#d.doc.children, count + 2, "undo brings them back")
	Designs.redo(d)
	eq(#d.doc.children, count)
end)

test("records survive a restart; prefs, models, locate and compaction", function()
	local p = calls.agent_runs_prefs({ did = did, prefs = { cursors = false, size = "l", hidden = { split1 = true, bad = 3 }, where = { project = "p" } } })
	eq(p.prefs.size, "l")
	eq(p.prefs.hidden.bad, nil)
	-- drop the memory caches by reloading the module record from kv
	local raw = Designs.kv_get("runs:" .. did)
	ok(raw and #raw.runs >= 2, "persisted")
	local m = calls.agent_runs_models({ harness = "claude-code" })
	eq(#m.models, 2)
	local loc = calls.agent_runs_locate({ did = did, ids = { "toggle", "nope" } })
	eq(loc.nodes.toggle.root, "settings")
	eq(loc.nodes.toggle.page, "page", "a board without pages is on the implicit page, not linked (*)")
	eq(Ext.page_of_root({ pages = { { id = "p7" } } }, { id = "x" }), "p7", "first page for a root without one")
	eq(Ext.page_of_root({}, { id = "x", page = "p2" }), "p2")
	eq(Ext.page_of_root({}, { id = "lib~a", linked = { lib = "a" } }), nil, "linked roots are document-wide")
	eq(loc.nodes.toggle.path[1], "settings")
	eq(loc.nodes.toggle.path[2], "toggle")
	eq(loc.nodes.nope, nil)
	ok(type(loc.nodes.toggle.sig) == "string")
	local c = calls.agent_runs_compact({ chat = "chat1", board = did })
	ok(c.compacted)
	ok(string.find(sent[#sent].text, "^/compact"))
	local fresh = calls.agent_runs_usage({ chat = "chat1" })
	eq(fresh.total, 0, "a new accounting period")
	local thumb = calls.agent_runs_thumb({ did = did, id = "home" })
	ok(thumb.error, "no renderer in tests")
	local _ = root_ids
end)

test("harnesses: Zeron's catalogs per harness, cached, mock only when alone", function()
	local asked = {}
	local saved = Z.models
	Z.models = function(h)
		table.insert(asked, h)
		local p = deferred()
		if h == "claude-code" then
			p:resolve({ { id = "claude-opus-5-5", label = "Opus 5.5" } })
		elseif h == "codex" then
			p:resolve({ { id = "gpt-6", label = "GPT-6" }, { bad = true } })
		elseif h == "mock" then
			p:resolve({ { id = "mock-1" } })
		else
			p:reject("failed: not installed")
		end
		return p
	end
	local r = calls.agent_runs_harnesses({ refresh = true })
	eq(#r.harnesses, 2, "installed harnesses only, mock left out")
	eq(r.harnesses[1].id, "claude-code")
	eq(r.harnesses[1].label, "Claude Code")
	eq(r.harnesses[2].id, "codex")
	eq(#r.harnesses[2].models, 1, "malformed rows dropped")
	local n = #asked
	ok(n >= 3, "every known harness asked")
	local again = calls.agent_runs_harnesses({})
	eq(#asked, n, "cached: nobody asked again")
	eq(#again.harnesses, 2)
	ok(Designs.kv_get("harnesses"), "kept across restarts")
	Z.models = function(h)
		local p = deferred()
		if h == "mock" then
			p:resolve({ { id = "mock-1" } })
		else
			p:reject("failed: not installed")
		end
		return p
	end
	local only = calls.agent_runs_harnesses({ refresh = true })
	eq(#only.harnesses, 1)
	eq(only.harnesses[1].id, "mock", "a test profile with only the mock harness")
	Z.models = nil
	local none = calls.agent_runs_harnesses({ refresh = true })
	ok(none.error, "no models API")
	eq(Designs.kv_get("harnesses").harnesses[1].id, "mock", "a failed read keeps the last good catalog")
	Z.models = saved
end)

test("merge asks which layer when the counterpart is ambiguous", function()
	local d2 = Designs.create("Cards", { version = "1.0", children = {
		{ id = "card", name = "Card", type = "frame", x = 0, y = 0, width = 300, height = 400, children = {
			{ id = "g1", name = "Top", type = "frame", width = 300, height = 100, children = {
				{ id = "l1", name = "Label", type = "text", content = "A" } } },
			{ id = "g2", name = "Bottom", type = "frame", width = 300, height = 100, children = {
				{ id = "l2", name = "Label", type = "text", content = "B" } } },
			{ id = "body", name = "Body", type = "text", content = "C" },
		} },
	} })
	local r = calls.agent_runs_launch({ did = d2.did, ids = { "card" }, chips = {},
		settings = { mode = "compete", count = 1, brief = "x" } })
	ok(r.run, tostring(r.error))
	answer_chats("m")
	local w = r.run.workers[1]
	local vf = Edit.draft(d2):find(w.version_frame).node
	local v_label2 = vf.children[2].children[1].id
	local before = d2.version
	local ask = calls.agent_runs_merge({ did = d2.did, run = r.run.id, worker = w.id, region = v_label2 })
	ok(ask.choose, "two Labels: the person picks")
	eq(d2.version, before, "nothing changed while asking")
	eq(#ask.choose, 2)
	eq(ask.choose[1].id, "l2", "the same position comes first")
	ok(ask.choose[1].likely)
	eq(ask.choose[1].path, "Bottom")
	eq(ask.region, v_label2)
	raises(function()
		calls.agent_runs_merge({ did = d2.did, run = r.run.id, worker = w.id, region = v_label2, into = "card" })
	end, "inside the original")
	raises(function()
		calls.agent_runs_merge({ did = d2.did, run = r.run.id, worker = w.id, region = v_label2, into = w.version_frame })
	end, "inside the original")
	local done = calls.agent_runs_merge({ did = d2.did, run = r.run.id, worker = w.id, region = v_label2, into = "l1" })
	ok(string.find(done.merged, "Label", 1, true))
	local card = Edit.draft(d2):find("card").node
	eq(card.children[1].children[1].content, "B", "merged where the person chose")
	eq(Edit.draft(d2):find("l1"), nil)
	Designs.undo(d2)
	eq(Edit.draft(d2):find("card").node.children[1].children[1].content, "A", "one undo step")
	-- a unique name still merges at once
	local v_body = vf.children[3].id
	local direct = calls.agent_runs_merge({ did = d2.did, run = r.run.id, worker = w.id, region = v_body })
	ok(direct.merged, "unique match needs no choice")
end)

-- (169) a selection in another Design, located by the real service, then
-- edited there: the brief keeps only what survives, at its page now.
test("another Design's selection in a brief follows deletes and page moves", function()
	local Runs = Ext.Runs
	local d3 = Designs.create("Brand", { version = "1.0", pages = { { id = "p1" }, { id = "p2" } }, children = {
		{ id = "a", name = "A", type = "frame", page = "p1", x = 0, y = 0, width = 300, height = 300, children = {
			{ id = "logo", name = "Logo", type = "frame", width = 40, height = 40 },
			{ id = "mark", name = "Mark", type = "frame", width = 40, height = 40 },
			{ id = "tag", name = "Tag", type = "text", content = "T" },
		} },
		{ id = "b", name = "B", type = "frame", page = "p2", x = 400, y = 0, width = 300, height = 300 },
	} })
	local board = Designs.create("Board", doc()).did
	local ids = { "logo", "mark", "tag" }
	local r = calls.agent_runs_locate({ did = d3.did, ids = ids })
	local nodes = {}
	for _, id in ids do
		table.insert(nodes, { id = id, page = r.nodes[id].page, sig = r.nodes[id].sig })
	end
	local chip = Runs.chip("editor", { did = d3.did, label = "Brand", version = r.version, nodes = nodes })
	eq(chip.nodes[1].ref, `design:{d3.did}/p1/logo`)
	local okk, err = agent_edit(d3, "outside", function(draft)
		draft:delete({ "mark" })
		draft:move("tag", "b")
	end)
	ok(okk, tostring(err))
	local again = calls.agent_runs_locate({ did = d3.did, ids = ids })
	ok(again.version > r.version)
	local fresh = Runs.refresh_chips({ chip }, function(c)
		return Runs.open_now(c, again)
	end)
	eq(fresh[1].status, "changed")
	local p = calls.agent_runs_preview({ did = board, ids = { "home" }, chips = fresh,
		settings = { mode = "compete", count = 1, brief = "x" } })
	local brief = p.workers[1].brief
	local want = `design:{d3.did}/p1/logo design:{d3.did}/p2/tag (1 of 3 deleted since attached)`
	ok(string.find(brief, want, 1, true), brief)
	ok(not string.find(brief, "/mark", 1, true), "the deleted layer is not referenced")
	ok(not string.find(brief, `{d3.did}/p1/tag`, 1, true), "nor the old page")
	local n_chats = #chats
	-- all of it deleted: nothing about it in the brief
	agent_edit(d3, "outside", function(draft)
		draft:delete({ "logo", "tag" })
	end)
	local gone = Runs.refresh_chips(fresh, function(c)
		return Runs.open_now(c, calls.agent_runs_locate({ did = d3.did, ids = ids }))
	end)
	eq(gone[1].status, "missing")
	p = calls.agent_runs_preview({ did = board, ids = { "home" }, chips = gone, settings = { mode = "compete", count = 1, brief = "x" } })
	ok(not string.find(p.workers[1].brief, d3.did, 1, true), "omitted")
	eq(#chats, n_chats, "previews start no chat")
end)

S.finish()
