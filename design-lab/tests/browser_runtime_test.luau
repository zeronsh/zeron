local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- luau design-lab/tests/browser_runtime_test.luau (from the repo root)
-- Lane 19 runtime: independent pages in a bounded pool, focus and input,
-- per-session scope, the agent policy (present/Play closed, consent epochs),
-- frozen previews (permissions, sensitive fields, opt-in keep), the
-- browser_lab service and Play, all with mocked web handles. No UI, no
-- network, no engine.
local B = require("../overlay/engine/browser_model")
local Live = require("../overlay/tab/browser_live")
local Preview = require("../overlay/tab/browser_preview")
local Ext = require("../overlay/engine/ext/p19_browser")

local passed, failed = 0, 0
local function check(name, cond, detail)
	if cond then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. (if detail ~= nil then ": " .. tostring(detail) else ""))
	end
end
local function eq(name, got, want)
	check(name, got == want, `got {tostring(got)} want {tostring(want)}`)
end

-- A web handle: evals wait until `flush` unless `auto` answers them.
local function web(url)
	local w = { url = url, evals = {}, runs = {}, loads = {}, closed = false, auto = nil }
	function w:eval(js, cb)
		if self.closed then
			error("closed")
		end
		if self.auto then
			cb(self.auto(js))
		else
			table.insert(self.evals, { js = js, cb = cb })
		end
	end
	function w:flush(v, e)
		local list = self.evals
		self.evals = {}
		for _, x in list do
			x.cb(v, e)
		end
	end
	function w:run(js)
		table.insert(self.runs, js)
	end
	function w:close()
		self.closed = true
	end
	function w:load(u)
		table.insert(self.loads, u)
		self.url = u
	end
	return w
end

local froze = {}
local function sess(key, url, place, extra)
	local s = { key = key, did = "d1", node_id = string.match(key, ":(.+)$"), place = place or "board", url = url, web = web(url),
		device = { id = "phone" }, title = "" }
	s.on_freeze = function(was)
		table.insert(froze, was.key)
		was.web:close()
	end
	for k, v in extra or {} do
		s[k] = v
	end
	return s
end

------------------------------------------------------------------------------
-- The pool: bounded, least recently focused freezes first
Live._reset()
froze = {}
local a = Live.activate(sess("d1:a", "http://localhost:4000/"))
local b = Live.activate(sess("d1:b", "http://localhost:5000/"))
local c = Live.activate(sess("d1:c", "https://example.com/"))
eq("three run", Live.count(), 3)
eq("last activated has the focus", Live.current(), c)
Live.focus("d1:a")
eq("focus moves", Live.current(), a)
local d = Live.activate(sess("d1:d", "https://example.org/"))
eq("still three", Live.count(), 3)
eq("least recently focused (b) froze", froze[1], "d1:b")
check("its web view closed", b.web.closed)
check("a kept running", Live.get("d1:a") == a and not a.web.closed)
eq("focus on the new page", Live.current(), d)
-- background activation keeps the focus where it is
Live.MAX = 4
local e = Live.activate(sess("d1:e", "https://example.net/"), { background = true })
eq("background: focus unchanged", Live.current(), d)
check("background: running", Live.get("d1:e") == e)
-- the same key again replaces (the old page freezes)
froze = {}
local a2 = Live.activate(sess("d1:a", "http://localhost:4000/x"))
eq("replace froze the old one", froze[1], "d1:a")
check("old web closed", a.web.closed and not a2.web.closed)
eq("one per key", #Live.list(function(s)
	return s.key == "d1:a"
end), 1)
-- freeze one / all of a place / all of a Design
Live.freeze("d1:e")
check("freeze key", Live.get("d1:e") == nil)
Live.update("d1:d", { place = "play" })
Live.freeze_all(nil, "play")
check("freeze_all play", Live.get("d1:d") == nil and Live.get("d1:a") ~= nil)
Live.freeze_all("d1")
eq("freeze_all Design", Live.count(), 0)
eq("no focus left", Live.current(), nil)
check("evict none under bound", B.evict({ "a", "b" }, 3, "a") == nil)
eq("evict last but keep", B.evict({ "a", "b", "c", "d" }, 3, "d"), "c")

------------------------------------------------------------------------------
-- No shared input: only the focused page gets run/eval/messages
Live._reset()
local p1 = Live.activate(sess("d1:p1", "http://localhost:4000/"))
local p2 = Live.activate(sess("d1:p2", "http://localhost:5000/"))
check("p2 focused", Live.current() == p2)
Live.run("1+1")
eq("run reached the focused page", #p2.web.runs, 1)
eq("run never reached the other", #p1.web.runs, 0)
local got = {}
Live.on_message(function(s, v)
	table.insert(got, s.key)
end)
check("message from unfocused dropped", not Live.deliver("d1:p1", { x = 1 }, "http://localhost:4000", true))
check("message from focused delivered", Live.deliver("d1:p2", { x = 1 }, "http://localhost:5000", true))
check("message from focused page's other origin dropped", not Live.deliver("d1:p2", { x = 1 }, "https://evil.example", true))
eq("listeners saw only the focused page", #got, 1)
Live.eval("document.title", function() end)
eq("eval only on the focused page", #p2.web.evals, 1)
eq("unfocused page got no eval", #p1.web.evals, 0)

-- Per-session scope
Live.allow("https://cdn.example.com/", "d1:p1")
check("allow is per session", Live.in_scope("https://cdn.example.com/x", "d1:p1"))
check("other session unaffected", not Live.in_scope("https://cdn.example.com/x", "d1:p2"))
check("in_scope default is the focused one", not Live.in_scope("https://cdn.example.com/x"))
local r1
Live.eval_in("d1:p1", "1", function(v, e)
	r1 = { v, e }
end)
eq("eval_in reaches its own page", #p1.web.evals, 1)
p1.web:flush(7)
eq("eval_in result", r1[1], 7)
-- a page that left its scope is refused
p1.web.url = "https://elsewhere.example/"
local r2
Live.eval_in("d1:p1", "1", function(v, e)
	r2 = { v, e }
end)
eq("out of scope refused", r2[2], "out of scope")

------------------------------------------------------------------------------
-- Stale results: focus swap, place change, replacement, freeze
Live._reset()
local f1 = Live.activate(sess("d1:f1", "http://localhost:4000/"))
local f2 = Live.activate(sess("d1:f2", "http://localhost:5000/"))
local res
Live.eval("x", function(v, e)
	res = { v, e }
end)
Live.focus("d1:f1")
f2.web:flush("secret")
eq("focus swap: result withheld", res[1], nil)
eq("focus swap: reason", res[2], "page changed")
Live.eval("x", function(v, e)
	res = { v, e }
end)
Live.update("d1:f1", { place = "present" })
f1.web:flush("v")
eq("place change mid-eval: withheld", res[2], "page changed")
Live.update("d1:f1", { place = "board" })
Live.eval("x", function(v, e)
	res = { v, e }
end)
local f1b = Live.activate(sess("d1:f1", "http://localhost:4000/"))
f1.web:flush("old")
eq("replaced page's result withheld", res[2], "page changed")
Live.eval("x", function(v, e)
	res = { v, e }
end)
f1b.web:flush("fresh")
eq("same page, same epoch: result given", res[1], "fresh")
Live.eval("x", function(v, e)
	res = { v, e }
end)
Live.freeze("d1:f1")
check("frozen page closed", f1b.web.closed)
local okflush = pcall(function()
	f1b.web.closed = false
	f1b.web:flush("late")
end)
check("late flush ran", okflush)
eq("frozen page's result withheld", res[2], "no live page")

------------------------------------------------------------------------------
-- Agent policy: present and Play closed, consent epochs, revoke hooks
Live._reset()
-- lane 20's grants, as its dom_session keeps them: origin -> session key
local grants = {}
local revoked = {}
Live.on_revoke(function(s, url)
	table.insert(revoked, { key = s.key, url = url })
	for origin, who in table.clone(grants) do
		if who == s.key then
			grants[origin] = nil
		end
	end
end)
local g = Live.activate(sess("d1:g", "http://localhost:4000/"))
eq("board page open to agents", g.agents, nil)
check("activation revoked", #revoked >= 1)
grants["http://localhost:4000"] = "d1:g"
Live.update("d1:g", { title = "t" })
eq("unrelated update keeps consent", grants["http://localhost:4000"], "d1:g")
Live.update("d1:g", { place = "present" })
eq("present closed", g.agents, false)
eq("present drops consent", grants["http://localhost:4000"], nil)
Live.update("d1:g", { agents = true })
eq("a caller can't open present", g.agents, false)
grants["http://localhost:4000"] = "d1:g" -- (a grant arriving meanwhile)
Live.update("d1:g", { place = "board" })
eq("back on the board: open", g.agents, nil)
eq("no consent carried back", grants["http://localhost:4000"], nil)
-- a place set on the table before update still counts as a move
grants["http://localhost:4000"] = "d1:g"
g.place = "play"
Live.update("d1:g", { zoom = 1 })
eq("pre-set place: closed", g.agents, false)
eq("pre-set place: consent dropped", grants["http://localhost:4000"], nil)
Live.update("d1:g", { place = "board" })
-- explicit restriction sticks across unrelated updates and places
Live.update("d1:g", { agents = false })
eq("explicit close", g.agents, false)
Live.update("d1:g", { title = "x" })
eq("sticks on unrelated update", g.agents, false)
Live.update("d1:g", { place = "present" })
Live.update("d1:g", { place = "board" })
eq("sticks across present and back", g.agents, false)
Live.update("d1:g", { agents = true })
eq("explicit open lifts it", g.agents, nil)
local closed = Live.activate(sess("d1:h", "http://localhost:6000/", "board", { agents = false }))
eq("closed at activation", closed.agents, false)
Live.update("d1:h", { url = "http://localhost:6000/2" })
eq("closed after navigation", closed.agents, false)
-- focus loss and origin change end consent
grants["http://localhost:6000"] = "d1:h"
Live.focus("d1:g")
eq("focus loss drops consent", grants["http://localhost:6000"], nil)
grants["http://localhost:4000"] = "d1:g"
Live.update("d1:g", { url = "http://127.0.0.1:9999/" })
eq("origin change drops consent", grants["http://localhost:4000"], nil)
eq("revoke names the url left", revoked[#revoked - 0].url ~= nil, true)
-- a page restored under the same key starts without consent
grants["http://127.0.0.1:9999"] = "d1:g"
Live.freeze("d1:g")
eq("freeze drops consent", grants["http://127.0.0.1:9999"], nil)
grants["http://localhost:4000"] = "d1:g" -- (stale grant left by someone else)
local g2 = Live.activate(sess("d1:g", "http://localhost:4000/"))
eq("restored session: stale grant dropped", grants["http://localhost:4000"], nil)
check("restored session open (board)", g2.agents == nil)
local before = g2.epoch
Live.update("d1:g", { place = "play" })
check("epoch moves on place change", g2.epoch > before)
check("closed_to_agents", Live.closed_to_agents("present") and Live.closed_to_agents("play") and not Live.closed_to_agents("board"))

------------------------------------------------------------------------------
-- Previews: explicit capture through a mocked lane 20 session
Live._reset()
local calls = {}
local shot_for = nil
local DomMock = {
	new = function(w, key, deps)
		local o = { web = w, key = key, deps = deps }
		function o:call(args, cb)
			table.insert(calls, { key = key, args = args })
			-- the bridge's script runs through the gated eval it was given
			self.deps.eval("bridge()", function(v, e)
				if e then
					cb(nil, e)
					return
				end
				cb(shot_for(w), nil)
			end)
		end
		return o
	end,
}
local svc_calls = {}
local svc_answer = { did = "d1", id = "pv" }
local Svc = {
	call = function(_, name, args)
		table.insert(svc_calls, { name = name, args = args })
		return {
			after = function(_, ok, _err)
				ok(svc_answer)
			end,
		}
	end,
}
Preview._set_deps({ dom = DomMock, service = Svc, signal = false, decode = false, now = function()
	return 1700000000
end })
check("previews available with the bridge", Preview.available())
local PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg=="
local pv = Live.activate(sess("d1:pv", "http://localhost:4000/app"))
local probe = 0
pv.web.auto = function(js)
	if string.find(js, "querySelectorAll", 1, true) then
		return probe
	end
	return true
end
shot_for = function(w)
	return { dataUrl = PNG, width = 390, height = 844, url = w.url .. "?token=abc&x=1", title = "App", tainted = false,
		unsupported = { { kind = "embedded" }, { kind = "video" } }, redacted = 2 }
end
local cap
Preview.capture("d1:pv", function(p, why)
	cap = { p, why }
end)
check("capture ok", cap[1] ~= nil, cap[2])
eq("asked for the viewport screenshot", calls[1].args.fn, "screenshot")
eq("viewport", calls[1].args.scope, "viewport")
eq("editable text redacted", calls[1].args.redactEditable, true)
eq("own bridge session key", calls[1].key, "preview-d1:pv")
eq("secret query stripped", cap[1].url, "http://localhost:4000/app?x=1")
eq("unsupported regions counted", cap[1].unsupported, 2)
eq("redacted values counted", cap[1].redacted, 2)
eq("in memory", Preview.get("d1:pv"), cap[1])
eq("listed for its Design", #Preview.list("d1"), 1)
eq("nothing saved without asking", #svc_calls, 0)
-- refused: a filled sensitive field
probe = 1
Preview.capture("d1:pv", function(p, why)
	cap = { p, why }
end)
check("sensitive field refuses", cap[1] == nil and string.find(cap[2], "password", 1, true) ~= nil, cap[2])
probe = 0
-- refused: the picture is of another origin (the page moved)
shot_for = function(w)
	return { dataUrl = PNG, width = 10, height = 10, url = "https://other.example/" }
end
Preview.capture("d1:pv", function(p, why)
	cap = { p, why }
end)
check("other origin refused", cap[1] == nil, cap[2])
-- refused: not a PNG, tainted, too large, empty
for name, shot in {
	jpeg = { dataUrl = "data:image/jpeg;base64,AAAA", width = 1, height = 1, url = "http://localhost:4000/" },
	tainted = { dataUrl = PNG, width = 1, height = 1, url = "http://localhost:4000/", tainted = true },
	empty = { dataUrl = PNG, width = 0, height = 1, url = "http://localhost:4000/" },
	script = { dataUrl = "data:image/png;base64,<script>", width = 1, height = 1, url = "http://localhost:4000/" },
} do
	local p, why = B.preview_check(shot, pv.scope, "http://localhost:4000/")
	check("refused " .. name, p == nil and why ~= nil)
end
local big = "data:image/png;base64," .. string.rep("A", B.PREVIEW_MAX_B64 + 4)
check("refused too large", B.preview_check({ dataUrl = big, width = 1, height = 1, url = "http://localhost:4000/" }, pv.scope, "http://localhost:4000/") == nil)
-- refused: the page froze before the picture came back
shot_for = function(w)
	Live.freeze("d1:pv")
	return { dataUrl = PNG, width = 1, height = 1, url = "http://localhost:4000/" }
end
Preview.capture("d1:pv", function(p, why)
	cap = { p, why }
end)
check("frozen mid-capture refused", cap[1] == nil, cap[2])
-- refused: not live, artifact, no bridge
Preview.capture("d1:none", function(p, why)
	cap = { p, why }
end)
check("not live refused", cap[1] == nil and string.find(cap[2], "Go live", 1, true) ~= nil)
local art = Live.activate(sess("d1:art", "about:blank", "sidebar", { artifact = true }))
Preview.capture("d1:art", function(p, why)
	cap = { p, why }
end)
check("artifact refused", cap[1] == nil)
local _ = art
-- keep: only through the service, which enforces the opt-in
svc_answer = { error = "Keep preview is off for this layer: turn it on to save previews into the Design" }
local kept
Preview.keep("d1:pv", "d1", "pv", function(ok, why)
	kept = { ok, why }
end)
check("keep refused by the service without opt-in", kept[1] == false and string.find(kept[2], "off", 1, true) ~= nil)
eq("memory copy stays when refused", Preview.get("d1:pv") ~= nil, true)
eq("keep sent the picture", svc_calls[#svc_calls].args.keep.base64, "iVBORw0KGgoAAAANSUhEUg==")
svc_answer = { did = "d1", id = "pv", preview = "media:p1-x" }
Preview.keep("d1:pv", "d1", "pv", function(ok, why)
	kept = { ok, why }
end)
check("keep ok", kept[1] == true)
eq("memory copy dropped once kept", Preview.get("d1:pv"), nil)
Preview.set_lab("d1", "pv", { playLive = true }, function(ok)
	kept = { ok }
end)
eq("set_lab call", svc_calls[#svc_calls].args.set.playLive, true)
Preview.drop_kept("d1", "pv", function(ok)
	kept = { ok }
end)
eq("drop_kept call", svc_calls[#svc_calls].args.drop, true)
Preview._set_deps({ dom = false, service = Svc, signal = false })
check("no bridge: unavailable", not Preview.available())
Live._reset()
local nb = Live.activate(sess("d1:nb", "http://localhost:4000/"))
nb.web.auto = function()
	return 0
end
Preview.capture("d1:nb", function(p, why)
	cap = { p, why }
end)
check("no bridge: refused with reason", cap[1] == nil and string.find(cap[2], "inspector", 1, true) ~= nil)

-- the memory cache is bounded by count and bytes
local cache = B.preview_cache()
for i = 1, 5 do
	B.preview_put(cache, "k" .. i, { bytes = 100 }, 3, 10000)
end
eq("count bound", #cache.order, 3)
eq("newest first", cache.order[1], "k5")
check("oldest gone", cache.by.k1 == nil and cache.by.k2 == nil)
B.preview_put(cache, "big", { bytes = 9950 }, 3, 10000)
check("byte bound keeps the newest", cache.by.big ~= nil and cache.bytes <= 10000, cache.bytes)
B.preview_drop(cache, "big")
eq("drop frees bytes", cache.bytes, 0)

------------------------------------------------------------------------------
-- browser_lab: settings and kept previews, one commit, opt-in enforced
local NULL = {}
local function layer_node()
	return {
		id = "L",
		type = "frame",
		name = "localhost",
		[SavedNames.KEY] = { node = { type = "browser", url = "http://localhost:4000/" } },
		children = {
			{ id = "bar", type = "frame", name = "bar" },
			{ id = "page", type = "frame", name = "page", children = { { id = "t1", type = "text" }, { id = "t2", type = "text" } } },
		},
	}
end
local function world(node, opts)
	local o = opts or {}
	local log = { updates = {}, commits = {}, puts = {}, links = {}, rollbacks = 0, told = 0 }
	local index = {}
	local function walk(n)
		index[n.id] = { node = n }
		for _, c in n.children or {} do
			walk(c)
		end
	end
	walk(node)
	local draft = {}
	function draft:find(id)
		return index[id]
	end
	function draft:update(id, props)
		if o.fail_update then
			error("boom")
		end
		table.insert(log.updates, { id = id, props = props })
		local f = index[id] or { node = {} }
		for k, v in props do
			f.node[k] = if v == NULL then nil else v
		end
	end
	function draft:finish() end
	local deps = {
		NULL = NULL,
		Edit = { draft = function()
			return draft
		end },
		Designs = {
			commit = function(_, label, by)
				table.insert(log.commits, { label = label, by = by })
				return { v = #log.commits }
			end,
			rollback = function()
				log.rollbacks += 1
			end,
		},
		Images = {
			put = function(b64)
				table.insert(log.puts, b64)
				return { key = "p1-abc", mime = o.mime or "image/png", w = 390, h = 844 }
			end,
			link = function(did, url, key)
				table.insert(log.links, { did, url, key })
			end,
		},
	}
	local d = { did = "d1", version = 3 }
	local tell = function()
		log.told += 1
	end
	return d, deps, log, tell
end
local node = layer_node()
local d0, deps0, log0, tell0 = world(node)
local r = Ext.lab(d0, { id = "L", keep = { base64 = "iVBORw0K", w = 390, h = 844, url = "http://localhost:4000/?token=1", at = 5 } }, tell0, deps0)
check("keep without opt-in refused", r.error ~= nil and string.find(r.error, "off", 1, true) ~= nil, r.error)
eq("nothing stored without opt-in", #log0.puts, 0)
eq("no commit without opt-in", #log0.commits, 0)
r = Ext.lab(d0, { id = "L", set = { keepPreview = true } }, tell0, deps0)
check("opt in", r.error == nil, r.error)
eq("one commit", #log0.commits, 1)
eq("opt-in label", log0.commits[1].label, "Browser settings")
eq("flag in the lab stash", node[SavedNames.KEY].lab.keepPreview, true)
eq("the format's node untouched", node[SavedNames.KEY].node.url, "http://localhost:4000/")
r = Ext.lab(d0, { id = "L", keep = { base64 = "iVBORw0K", w = 390, h = 844, url = "http://localhost:4000/?token=1", at = 5 } }, tell0, deps0)
check("keep with opt-in", r.error == nil, r.error)
eq("picture stored", log0.puts[1], "iVBORw0K")
eq("picture linked", log0.links[1][2], "media:p1-abc")
eq("page shows it", node.children[2].fill and node.children[2].fill.url, "media:p1-abc")
eq("stand-in text hidden 1", node.children[2].children[1].enabled, false)
eq("stand-in text hidden 2", node.children[2].children[2].enabled, false)
eq("kept preview recorded", node[SavedNames.KEY].lab.preview.url, "media:p1-abc")
eq("kept preview address stripped", node[SavedNames.KEY].lab.preview.page, "http://localhost:4000/")
eq("keep label", log0.commits[#log0.commits].label, "Browser preview")
check("window told", log0.told >= 2)
local n_commits = #log0.commits
r = Ext.lab(d0, { id = "L", set = { keepPreview = false } }, tell0, deps0)
check("opt out", r.error == nil, r.error)
eq("opt out is one commit", #log0.commits, n_commits + 1)
eq("picture removed", node.children[2].fill, nil)
eq("stand-in text back", node.children[2].children[1].enabled, nil)
eq("record gone", node[SavedNames.KEY].lab and node[SavedNames.KEY].lab.preview, nil)
eq("flag gone", node[SavedNames.KEY].lab and node[SavedNames.KEY].lab.keepPreview, nil)
r = Ext.lab(d0, { id = "L", set = { playLive = true } }, tell0, deps0)
eq("play flag", node[SavedNames.KEY].lab.playLive, true)
r = Ext.lab(d0, { id = "L", set = { playLive = true } }, tell0, deps0)
eq("no change, no commit", r.unchanged, true)
r = Ext.lab(d0, { id = "bar" }, tell0, deps0)
check("not a browser layer", r.error ~= nil)
Ext.lab(d0, { id = "L", set = { keepPreview = true } }, tell0, deps0)
r = Ext.lab(d0, { id = "L", keep = { base64 = "not base64!" } }, tell0, deps0)
check("bad picture refused", r.error ~= nil)
local dj, depsj, logj, tellj = world(layer_node(), { mime = "image/jpeg" })
Ext.lab(dj, { id = "L", set = { keepPreview = true } }, tellj, depsj)
r = Ext.lab(dj, { id = "L", keep = { base64 = "AAAA" } }, tellj, depsj)
check("only PNG kept", r.error ~= nil)
local df, depsf, logf, tellf = world(layer_node(), { fail_update = true })
r = Ext.lab(df, { id = "L", set = { playLive = true } }, tellf, depsf)
check("failed edit reported", r.error ~= nil)
eq("failed edit rolled back", logf.rollbacks, 1)
eq("lab_of on a plain node", next(B.lab_of({})), nil)
check("lab_change on a non-browser node", B.lab_change({ id = "x" }, { playLive = true }) == nil)
local ops = B.preview_ops({ id = "L", [SavedNames.KEY] = { node = { type = "browser" } }, children = {} }, "media:x", {}, NULL)
check("no page part: refused", ops == nil)

------------------------------------------------------------------------------
-- Play
check("play off by default", not B.play_allowed("https://example.com/", {}))
check("play allowed web", B.play_allowed("https://example.com/", { playLive = true }))
check("play allowed localhost", B.play_allowed("localhost:3000", { playLive = true }))
check("play refuses javascript", not B.play_allowed("javascript:alert(1)", { playLive = true }))
check("play refuses empty", not B.play_allowed("", { playLive = true }))
local nodes = {
	{ id = "root", n = 6 },
	{ id = "br1", n = 2 },
	{ id = "bar1", n = 0 },
	{ id = "page1", n = 0 },
	{ id = "hid", n = 1, hidden = true },
	{ id = "br2", n = 0 },
	{ id = "br3", n = 0 },
}
local layers = { br1 = { id = "br1" }, br2 = { id = "br2" }, br3 = { id = "br3" }, page1 = { id = "page1" } }
local boxes = { br1 = { 10, 20, 390, 844 }, br3 = { 0, 0, 0, 0 } }
local entries = B.play_entries(nodes, { br2 = false }, function(id)
	return layers[id]
end, function(it)
	local bx = boxes[it.id] or { 1, 2, 3, 4 }
	return bx[1], bx[2], bx[3], bx[4]
end)
eq("browser layers found", #entries, 1)
eq("first is br1", entries[1] and entries[1].id, "br1")
eq("box", entries[1] and entries[1].box[3], 390)
-- (br1's own parts are skipped; br2 is inside the hidden node; br3 is empty)
local entries2 = B.play_entries(nodes, { br1 = true }, function(id)
	return layers[id]
end, function(it)
	return 0, 0, 10, 10
end)
check("hidden by Play's hide map", entries2[1] == nil or entries2[1].id ~= "br1")
local capped = B.play_entries({ { id = "a", n = 0 }, { id = "b", n = 0 }, { id = "c", n = 0 } }, nil, function(id)
	return { id = id }
end, function()
	return 0, 0, 1, 1
end, 2)
eq("play cap", #capped, 2)
-- a Play page drawn at its CSS viewport inside the Play layer's box
local fr = B.board_frame({ 100, 50, 390, 844 }, { x = -100 * 2, y = -50 * 2, zoom = 2 }, "phone", 1)
eq("play frame x at the layer origin", fr.x, 0)
eq("play frame w scaled", fr.w, 780)
eq("play viewport stays the device's", fr.vw, 390)
-- Play sessions are closed to agents from the first moment
Live._reset()
local pl = Live.activate(sess("play:d1:br1", "https://example.com/", "play"))
eq("play session closed", pl.agents, false)
Live.update("play:d1:br1", { url = "https://example.com/next" })
eq("play stays closed after navigation", pl.agents, false)

print(`browser_runtime: {passed} passed, {failed} failed`)
if failed > 0 then
	error("browser_runtime failed")
end
