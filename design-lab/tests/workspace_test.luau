--!nonstrict
-- engine/workspace.luau (lane 29): edit lease with fencing tokens, takeover,
-- revoked access, presence, the activity feed, snapshots, conflict-checked
-- browser ops and recovery of refused writes.
-- Run from an assembled copy: luau design-lab/tests/workspace_test.luau

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Edit = require(ENGINE .. "edit")
local Ops = require(ENGINE .. "ops")
local Ws = require(ENGINE .. "workspace")
-- Text needs zgx's shaper in the app: a fixed-width stand-in here.
require(ENGINE .. "text").use(function(s: string, o: any)
	local w = #s * (o.size or 14) * 0.5
	if o.width and w > o.width then
		return o.width, math.ceil(w / o.width) * (o.line_height or 20)
	end
	return w, o.line_height or 20
end)

local zeron = S.zeron
local Steps = require("./workspace_db")
Steps.wrap(zeron)
Designs.init(zeron)
S.Designs = Designs
local test, eq, ok, raises = S.test, S.eq, S.ok, S.raises
local U_NULL = require(ENGINE .. "util").NULL

local clock = 1000
local events = {}
local function bind()
	Ws.bind({ zeron = zeron, Designs = Designs, Edit = Edit, Ops = Ops, now = function()
		return clock
	end, emit = function(name, data)
		table.insert(events, { name = name, data = data })
	end })
end
bind()

local devices = 0
local function fresh(): any
	devices += 1
	S.use("device" .. devices)
	Steps.reset()
	bind()
	table.clear(events)
	clock = 1000
	return Designs.create("Shop", {
		version = "1.0",
		children = {
			{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 844, children = {
				{ id = "title", name = "Title", type = "text", content = "Hello" },
				{ id = "cta", name = "CTA", type = "rectangle", x = 20, y = 700, width = 200, height = 48, fill = "#2563EBFF" },
			} },
		},
	})
end

local function node(d: any, id: string): any
	local f = Edit.draft(d):find(id)
	return f and f.node
end

local A = Ws.who({ session = "win:a", name = "Panel", kind = "window" })
local B = Ws.who({ session = "win:b", name = "Second window", kind = "window" })
local W = Ws.who({ session = "web:g1:t1", name = "Dana (invited)", kind = "web", identity = "web:g1" })
local W2 = Ws.who({ session = "web:g1:t2", name = "Dana (invited)", kind = "web", identity = "web:g1" })
local X = Ws.who({ session = "web:g2:t1", name = "Eli (guest)", kind = "web", identity = "web:g2" })

test("who: windows are the owner, browser sessions are not", function()
	eq(A.owner, true)
	eq(W.owner, false)
	eq(W.identity, "web:g1")
	eq(Ws.who({ session = "bad session!" }), nil)
	-- a browser can't claim to be the owner
	eq(Ws.who({ session = "web:x", kind = "web", owner = true }).owner, false)
end)

test("claim: first session edits, the second views read-only", function()
	local d = fresh()
	local s1 = Ws.claim(d.did, A)
	eq(s1.held, true)
	ok(s1.token, "token")
	local s2 = Ws.claim(d.did, W)
	eq(s2.held, false)
	eq(s2.refused, "held")
	eq(s2.holder.name, "Panel")
	eq(s2.canTakeOver, false, "a browser editor can't take over the owner")
	eq(s2.claimable, false)
	local s3 = Ws.status(d.did, B)
	eq(s3.canTakeOver, true, "the owner's other window may take over")
end)

test("fence: holder writes, others and stale tokens are refused", function()
	local d = fresh()
	local t = Ws.claim(d.did, A).token
	eq(Ws.fence(d.did, A, t), t)
	raises(function()
		Ws.fence(d.did, W, nil)
	end, "edit_locked: Panel is editing")
	raises(function()
		Ws.fence(d.did, A, t + 7)
	end, "edit_locked")
end)

test("free lease is claimed for a writer without one (desktop default)", function()
	local d = fresh()
	local t = Ws.fence(d.did, A, nil)
	ok(t, "claimed")
	eq(Ws.status(d.did, A, t).held, true)
	local e = events[#events]
	ok(e.name == "ws_presence" or e.name == "ws_lease", "told windows")
end)

test("takeover: the old token never works again, even once free", function()
	local d = fresh()
	local ta = Ws.claim(d.did, A).token
	local sb = Ws.claim(d.did, B, true)
	eq(sb.held, true)
	eq(sb.taken, true)
	ok(sb.token > ta, "token moves forward")
	raises(function()
		Ws.fence(d.did, A, ta)
	end, "edit_locked: Second window is editing")
	local lost = Ws.beat(d.did, A, ta).lost
	ok(lost and lost.takeover, "A hears it was taken over")
	eq(lost.by, "Second window")
	Ws.release(d.did, B, sb.token)
	eq(Ws.status(d.did, A).claimable, true)
	raises(function()
		Ws.fence(d.did, A, ta)
	end, "claim it again")
	local again = Ws.claim(d.did, A)
	eq(again.held, true)
	ok(again.token > sb.token, "a fresh token")
end)

test("takeover rules: a browser may take over its own other tab, not someone else", function()
	local d = fresh()
	Ws.claim(d.did, W)
	local s = Ws.claim(d.did, X, true)
	eq(s.held, false)
	eq(s.refused, "takeover_not_allowed")
	local s2 = Ws.claim(d.did, W2, true)
	eq(s2.held, true, "same identity elsewhere")
	local s3 = Ws.claim(d.did, A, true)
	eq(s3.held, true, "the owner takes over a browser")
end)

test("expiry: a holder that stopped beating frees the lease", function()
	local d = fresh()
	local t = Ws.claim(d.did, W).token
	clock += Ws.LEASE_TTL - 1
	eq(Ws.beat(d.did, W, t).held, true)
	clock += Ws.LEASE_TTL + 1
	local s = Ws.status(d.did, A)
	eq(s.claimable, true)
	eq(Ws.claim(d.did, A).held, true)
	raises(function()
		Ws.fence(d.did, W, t)
	end, "edit_locked")
end)

test("idle holder shows idle but keeps the lease while beating", function()
	local d = fresh()
	local t = Ws.claim(d.did, W).token
	for _ = 1, 5 do
		clock += 20
		Ws.beat(d.did, W, t)
	end
	local s = Ws.status(d.did, A)
	eq(s.holder.idle, true)
	eq(s.claimable, false)
end)

test("revoked identity loses its lease and presence at once", function()
	local d = fresh()
	local t = Ws.claim(d.did, W).token
	Ws.touch(d.did, X)
	eq(#Ws.presence(d.did), 2)
	eq(Ws.drop_identity(d.did, "web:g1"), 1)
	eq(Ws.status(d.did, A).claimable, true)
	raises(function()
		Ws.fence(d.did, W, t)
	end, "edit_locked")
	eq(#Ws.presence(d.did), 1)
	eq(Ws.beat(d.did, W, t).lost.revoked, true)
end)

test("presence: joins tell windows, stale entries drop, editor first", function()
	local d = fresh()
	Ws.touch(d.did, A)
	Ws.touch(d.did, W)
	Ws.claim(d.did, W)
	local here = Ws.presence(d.did)
	eq(#here, 2)
	eq(here[1].session, W.session)
	eq(here[1].editing, true)
	clock += Ws.PRESENCE_TTL + 1
	Ws.touch(d.did, A)
	eq(#Ws.presence(d.did), 1)
end)

test("feed: records who changed what, filtered by design and capped", function()
	local d = fresh()
	local other = Designs.create("Other")
	Ws.record({ did = d.did, name = d.name, version = 1, who = "Panel", label = "Move" })
	Ws.record({ did = other.did, name = "Other", version = 3, who = "Agent", by = "agent", label = "Add hero" })
	eq(#Ws.feed(0), 2)
	eq(#Ws.feed(0, d.did), 1)
	local head = Ws.feed_head()
	eq(#Ws.feed(head), 0)
	for i = 1, Ws.FEED_MAX + 5 do
		Ws.record({ did = d.did, version = i, label = "x" })
	end
	eq(#Ws.feed(0, nil, 10000), Ws.FEED_MAX)
	-- control characters in labels are cleaned
	local e = Ws.record({ did = d.did, label = "a\nb\0c" })
	eq(e.label, "a b c")
end)

test("apply: browser ops land as one undoable commit", function()
	local d = fresh()
	local v0 = d.version
	local r = Ws.apply(d, W, {
		{ op = "update", id = "title", props = { content = "Welcome" }, was = { content = "Hello" } },
		{ op = "update", id = "cta", props = { x = 40, fill = "#16A34AFF" }, was = { x = 20 } },
	}, "Browser edit")
	Ws.tell(d, r.change, W, "Browser edit")
	eq(#r.applied, 2)
	eq(#r.conflicts, 0)
	eq(d.version, v0 + 1)
	eq(node(d, "title").content, "Welcome")
	eq(node(d, "cta").x, 40)
	local feed = Ws.feed(0, d.did)
	eq(feed[#feed].who, "Dana (invited)", "feed names the browser editor")
	eq(feed[#feed].by, "web")
	ok(Designs.undo(d), "undoable")
	eq(node(d, "title").content, "Hello")
end)

test("apply: conflicting and stale ops are reported, the rest applies", function()
	local d = fresh()
	-- someone else renamed the title meanwhile
	Ws.apply(d, A, { { op = "update", id = "title", props = { content = "Hi there" } } })
	local r = Ws.apply(d, W, {
		{ op = "update", id = "title", props = { content = "Welcome" }, was = { content = "Hello" } },
		{ op = "update", id = "cta", props = { width = 240 }, was = { width = 200 } },
		{ op = "update", id = "gone", props = { name = "x" } },
		{ op = "update", id = "cta", props = { interactions = {} } },
		{ op = "update", id = "cta", props = { opacity = 7 } },
	})
	eq(#r.applied, 1)
	eq(r.applied[1], 2)
	eq(#r.conflicts, 4)
	eq(r.conflicts[1].why, "content changed since")
	eq(r.conflicts[1].now.content, "Hi there")
	eq(r.conflicts[2].why, "deleted since")
	ok(r.conflicts[3].rejected and string.find(r.conflicts[3].why, "cannot change interactions", 1, true), "prop allow-list")
	ok(r.conflicts[4].rejected, "range check")
	eq(node(d, "title").content, "Hi there", "theirs kept")
	eq(node(d, "cta").width, 240)
end)

test("apply: a value already there is no conflict", function()
	local d = fresh()
	Ws.apply(d, A, { { op = "update", id = "title", props = { content = "Welcome" } } })
	local r = Ws.apply(d, W, { { op = "update", id = "title", props = { content = "Welcome" }, was = { content = "Hello" } } })
	eq(#r.conflicts, 0)
end)

test("apply: delete, and nothing to apply leaves the design alone", function()
	local d = fresh()
	local v = d.version
	local r = Ws.apply(d, W, { { op = "update", id = "nope", props = { x = 1 } } })
	eq(#r.applied, 0)
	eq(d.version, v)
	r = Ws.apply(d, W, { { op = "delete", id = "cta", was = { name = "CTA" } } })
	eq(#r.applied, 1)
	eq(node(d, "cta"), nil)
end)

-- An agent edit lands as design_execute commits it: a draft, ops, one commit.
local function agent_edit(d: any, id: string, props: any)
	local draft = Edit.draft(d)
	Ops.run(draft, { { op = "update", id = id, props = props } })
	draft:finish()
	Designs.commit(d, "Agent edit", "agent")
end

test("fill: an agent's newer fill is never overwritten by a stale browser write", function()
	local d = fresh()
	-- the browser loaded the blue button; an agent made it red meanwhile
	agent_edit(d, "cta", { fill = "#DC2626FF" })
	local r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = "#16A34AFF", x = 40 }, was = { fill = "#2563EBFF", x = 20 } } })
	eq(#r.applied, 1, "the move still applies")
	eq(#r.conflicts, 1)
	eq(r.conflicts[1].field, "fill")
	eq(r.conflicts[1].why, "fill changed since")
	eq(r.conflicts[1].now.fill, "#DC2626FF", "theirs is reported")
	eq(node(d, "cta").fill, "#DC2626FF", "the agent's fill kept")
	eq(node(d, "cta").x, 40)
	-- "Use mine": sent again against the value it now knows
	r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = "#16A34AFF" }, was = { fill = r.conflicts[1].now.fill } } })
	eq(#r.conflicts, 0)
	eq(node(d, "cta").fill, "#16A34AFF")
end)

test("two quick changes to one field in one batch: the second is checked against the first", function()
	local d = fresh()
	local r = Ws.apply(d, W, {
		{ op = "update", id = "cta", props = { fill = "#16A34AFF", width = 150 }, was = { fill = "#2563EBFF" } },
		{ op = "update", id = "cta", props = { fill = "#F59E0BFF" }, was = { fill = "#16A34AFF" } },
		{ op = "update", id = "cta", props = { fill = false }, was = { fill = "#F59E0BFF" } },
		{ op = "update", id = "cta", props = { fill = "#111111FF" }, was = { fill = false } },
	})
	eq(#r.conflicts, 0, "no conflict with your own earlier change")
	eq(node(d, "cta").fill, "#111111FF")
	-- and a stale second change in a batch still conflicts with an agent's
	agent_edit(d, "cta", { fill = "#DC2626FF" })
	r = Ws.apply(d, W, {
		{ op = "update", id = "cta", props = { fill = "#00FF00FF" }, was = { fill = "#111111FF" } },
		{ op = "update", id = "cta", props = { fill = "#0000FFFF" }, was = { fill = "#00FF00FF" } },
	})
	eq(#r.conflicts, 2)
	eq(node(d, "cta").fill, "#DC2626FF", "the agent's fill kept")
end)

test("fill: the same paint spelled another way is no conflict", function()
	local d = fresh()
	agent_edit(d, "cta", { fill = { type = "color", color = "#2563eb" } })
	local r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = "#111111FF" }, was = { fill = "#2563EBFF" } } })
	eq(#r.conflicts, 0)
	eq(node(d, "cta").fill, "#111111FF")
	eq(Ws.same(Ws.canon({ "#ABCDEF" }), Ws.canon({ type = "color", color = "#abcdefff" })), true)
	eq(Ws.same(Ws.canon(nil), Ws.canon({})), true, "no fill")
end)

test("fill: no fill seen, someone added one: conflict", function()
	local d = fresh()
	agent_edit(d, "title", { fill = "#FF0000FF" })
	local r = Ws.apply(d, W, { { op = "update", id = "title", props = { fill = "#00FF00FF" }, was = { fill = false } } })
	eq(#r.conflicts, 1)
	eq(r.conflicts[1].now.fill, "#FF0000FF")
	-- and the other way: a fill taken away is reported as false
	agent_edit(d, "cta", { fill = U_NULL })
	r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = "#00FF00FF" }, was = { fill = "#2563EBFF" } } })
	eq(r.conflicts[1].now.fill, false)
end)

test("fill: gradients and pictures, checked; pictures only from the design; false removes", function()
	local d = fresh()
	local grad = { type = "gradient", gradientType = "linear", rotation = 90, colors = {
		{ color = "#2563ebff", position = 0 }, { color = "#9333EAFF", position = 1 } } }
	local r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = grad }, was = { fill = "#2563EBFF" } } })
	eq(#r.conflicts, 0)
	local f = node(d, "cta").fill
	eq(f.type, "gradient")
	eq(f.colors[1].color, "#2563EBFF", "colours normalised")
	eq(f.rotation, 90)
	local bad = {
		{ type = "gradient", colors = { "#FFFFFF" } },
		{ type = "gradient", gradientType = "conic", colors = { "#FFFFFF", "#000000" } },
		{ type = "gradient", colors = { { color = "#FFFFFF", position = 3 }, "#000000" } },
		{ type = "image", url = "https://example.com/x.png" },
		{ type = "color", color = "red" },
		"javascript:alert(1)",
	}
	for i, v in bad do
		r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = v } } })
		ok(r.conflicts[1] and r.conflicts[1].rejected, "bad fill " .. i .. " refused")
	end
	r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = { type = "image", url = "media:k1", mode = "contain" } } } }, "Picture", { urls = { ["media:k1"] = true } })
	eq(#r.conflicts, 0)
	eq(node(d, "cta").fill.url, "media:k1")
	eq(node(d, "cta").fill.mode, "contain")
	r = Ws.apply(d, W, { { op = "update", id = "cta", props = { fill = false } } })
	eq(#r.conflicts, 0)
	eq(node(d, "cta").fill, nil, "fill removed")
	ok(Designs.undo(d), "undoable")
	eq(node(d, "cta").fill.url, "media:k1")
end)

test("snapshots: save, list newest first, restore as a step or a copy", function()
	local d = fresh()
	local s1 = Ws.snapshot(d, A, "Before review")
	eq(s1.n, 1)
	Ws.apply(d, A, { { op = "update", id = "title", props = { content = "Changed" } } })
	Ws.snapshot(d, A)
	local list = Ws.snapshots(d.did)
	eq(list[1].n, 2)
	eq(list[2].label, "Before review")
	local c = Ws.restore(d, 1, true)
	ok(c.copy and c.did ~= d.did, "copy")
	eq(node(Designs.get(c.did), "title").content, "Hello")
	eq(node(d, "title").content, "Changed", "original untouched by a copy restore")
	local r = Ws.restore(d, 1)
	eq(node(d, "title").content, "Hello")
	ok(r.change, "one commit")
	ok(Designs.undo(d), "restore is undoable")
	eq(node(d, "title").content, "Changed")
	raises(function()
		Ws.restore(d, 99)
	end, "not_found")
end)

test("snapshots: capped, oldest dropped with their bytes", function()
	local d = fresh()
	for _ = 1, Ws.SNAP_MAX + 3 do
		Ws.snapshot(d, A)
	end
	local list = Ws.snapshots(d.did)
	eq(#list, Ws.SNAP_MAX)
	eq(Designs.kv_get("ws:snap:" .. d.did .. ":1"), nil)
end)

test("snapshots: an agent's never push out a person's", function()
	local d = fresh()
	local agent = { name = "Agent", kind = "agent" }
	Ws.snapshot(d, A, "Mine")
	for _ = 1, Ws.SNAP_MAX + 5 do
		Ws.snapshot(d, agent)
	end
	local list = Ws.snapshots(d.did)
	eq(#list, Ws.SNAP_MAX)
	eq(list[#list].label, "Mine")
	ok(Designs.kv_get("ws:snap:" .. d.did .. ":1") ~= nil, "with its bytes")
	eq(list[1].n, Ws.SNAP_MAX + 6, "the newest stays")
	eq(Designs.kv_get("ws:snap:" .. d.did .. ":2"), nil, "the agent's oldest went")
end)

test("snapshots: a board over 8 MB is saved and restored, one over the limit says its size", function()
	local d = fresh()
	local long = string.rep("x", 1024 * 1024)
	for i = 1, 9 do
		table.insert(d.doc.children, { id = "big" .. i, name = "Big", type = "text", content = long .. i })
	end
	local s = Ws.snapshot(d, A, "Big board")
	ok(s.bytes > 9 * 1024 * 1024, "over 9 MB: " .. s.bytes)
	d.doc.children[2].content = "gone"
	Ws.restore(d, s.n)
	eq(#node(d, "big1").content, 1024 * 1024 + 1)
	local most = Ws.SNAP_BYTES
	Ws.SNAP_BYTES = 1024 * 1024
	raises(function()
		Ws.snapshot(d, A)
	end, "9.%d MB, a snapshot holds at most 1 MB")
	Ws.SNAP_BYTES = most
	eq(#Ws.snapshots(d.did), 1, "nothing half saved")
end)

test("recover: refused ops kept, then discard, retry or copy", function()
	local d = fresh()
	local ops = { { op = "update", id = "title", props = { content = "Mine" } } }
	Ws.stash(d.did, A, ops, "Edit text", d.version)
	local st = Ws.stashed(d.did, A)
	eq(st.count, 1)
	eq(Ws.stashed(d.did, B), nil, "per session")
	local copy = Ws.recover(d, A, "copy")
	eq(copy.applied, 1)
	eq(node(Designs.get(copy.did), "title").content, "Mine")
	eq(node(d, "title").content, "Hello")
	eq(Ws.stashed(d.did, A), nil)
	Ws.stash(d.did, A, ops, "Edit text")
	local r = Ws.recover(d, A, "retry")
	ok(r.change, "applied")
	eq(node(d, "title").content, "Mine")
	Ws.stash(d.did, A, { { op = "update", id = "missing", props = { x = 1 } } }, "Move")
	raises(function()
		Ws.recover(d, A, "retry")
	end, "conflict")
	ok(Ws.stashed(d.did, A), "kept after a failed retry")
	eq(Ws.recover(d, A, "discard").discarded, 1)
	raises(function()
		Ws.recover(d, A, "discard")
	end, "nothing")
end)

test("handoff files: format checked, credentials refused", function()
	local good = zeron.json.encode({ format = Ws.HANDOFF, did = "dabc", base = 3, name = "Shop", ops = {} })
	local h = Ws.read_handoff(good)
	eq(h.did, "dabc")
	eq(h.base, 3)
	local _, why = Ws.read_handoff(zeron.json.encode({ format = Ws.HANDOFF, ops = {}, token = "x" }))
	ok(string.find(why, "credentials"), why)
	_, why = Ws.read_handoff("{}")
	ok(string.find(why, "not a browser handoff"), why)
	_, why = Ws.read_handoff(nil)
	eq(why, "empty file")
end)

test("workspace: mine and shared with me, with who is editing", function()
	local d = fresh()
	eq(Ws.workspace().shared, nil, "no empty shared list")
	local s = Designs.create("From Ana")
	Ws.set_meta(s.did, { owner = "Ana", role = "editor", origin = "shared", sharedBy = "Ana" })
	Ws.claim(d.did, W)
	local w = Ws.workspace()
	eq(#w.mine, 1)
	eq(#w.shared, 1)
	eq(w.shared[1].owner, "Ana")
	eq(w.mine[1].editing, "Dana (invited)")
end)

S.finish()
