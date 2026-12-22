--!nonstrict
-- Lane 28: the owner's review link panel (tab/review_link.luau) and its
-- palette rows (tab/ext/p28_review.luau), built with the real Kit against a
-- fake zgx ui and a scripted service. Run from an assembled copy:
--   T=build/design-lab/tab; luau design-lab/tests/review_link_ui_test.luau -a \
--     "$(cat $T/review_link.luau)" "$(cat $T/kit.luau)" "$(cat $T/look.luau)" \
--     "$(cat $T/icon_paths.luau)" "$(cat $T/ext/p28_review.luau)"
local SRC = { review_link = select(1, ...), kit = select(2, ...), look = select(3, ...), icon_paths = select(4, ...), ext = select(5, ...) }
for k, v in SRC do
	assert(type(v) == "string" and #v > 0, "missing source " .. k)
end

-- ── a fake ui: nodes are tables, presences expand at render ──────────────
local tickers, clip, toasts, calls = {}, {}, {}, {}
local function state(v)
	local s = { v = v }
	function s:get() return self.v end
	function s:peek() return self.v end
	function s:set(x) self.v = x end
	return s
end
local function node(kind)
	return function(props)
		props = props or {}
		return { kind = kind, props = props }
	end
end
local ui = setmetatable({
	use_state = state,
	component = function(fn)
		return function(_props) return fn() end
	end,
	presence = function(key, build, _o)
		return { kind = "presence", key = key, build = build, props = {} }
	end,
	every = function(_ms, fn) table.insert(tickers, fn) end,
	after = function(_ms, fn) fn() end,
	clipboard = { write = function(t) table.insert(clip, t) end },
}, { __index = function(t, k)
	local f = node(k)
	rawset(t, k, f)
	return f
end })

local script: { [string]: any } = {}
local zeron = {
	service = function()
		return {
			call = function(_self, method, args)
				table.insert(calls, { method = method, args = args })
				local r = script[method]
				if type(r) == "function" then
					r = r(args)
				end
				return { after = function(_p, ok, fail)
					if type(r) == "table" and r.__fail then
						fail(r.__fail)
					else
						ok(r)
					end
				end }
			end,
		}
	end,
}
local Toast = { show = function(o) table.insert(toasts, o) end }

local loaded = {}
local function load(name)
	if loaded[name] then
		return loaded[name]
	end
	local mod = assert(loadstring(SRC[name], name))
	setfenv(mod, setmetatable({ require = function(path)
		if path == "./pointer" or path == "../pointer" then return { ui = ui } end
		if path == "../zeron" or path == "../../zeron" then return function() return zeron end end
		if path == "./toast" or path == "../toast" then return Toast end
		if path == "./kit" then return load("kit") end
		if path == "./look" then return load("look") end
		if path == "./icon_paths" then return load("icon_paths") end
		if path == "../review_link" then return load("review_link") end
		error("unexpected require " .. path)
	end }, { __index = getfenv() }))
	loaded[name] = mod()
	return loaded[name]
end
local Panel = load("review_link")
local Ext = load("ext")
local L = setmetatable({}, { __index = function() return "#000000" end })

-- render: expand presences; collect by id
local function render(n, ids)
	ids = ids or {}
	if type(n) ~= "table" then
		return ids
	end
	if n.kind == "presence" then
		n.expanded = n.build(n.key())
		return render(n.expanded, ids)
	end
	local p = n.props or {}
	if type(p.id) == "string" then
		ids[p.id] = n
	end
	for _, c in p do
		if type(c) == "table" and (c.kind or c.props) then
			render(c, ids)
		end
	end
	return ids
end
local function texts(n, out)
	out = out or {}
	if type(n) ~= "table" then return out end
	if n.kind == "presence" then return texts(n.expanded, out) end
	local p = n.props or {}
	if n.kind == "text" and type(p[1]) == "string" then table.insert(out, p[1]) end
	if type(p.label) == "string" then table.insert(out, p.label) end
	for _, c in p do
		if type(c) == "table" then texts(c, out) end
	end
	return out
end
local function has_text(root, s)
	for _, t in texts(root) do
		if string.find(t, s, 1, true) then return true end
	end
	return false
end
local function click(ids, id)
	local n = assert(ids[id], "no element " .. id)
	assert(n.props.on_click, id .. " is not clickable")
	n.props.on_click()
end
local function last(method)
	for i = #calls, 1, -1 do
		if calls[i].method == method then return calls[i].args end
	end
	return nil
end
local function tick()
	for _, f in tickers do f() end
end

-- ── server off, nothing shared ───────────────────────────────────────────
script.share_state = { server = { running = false, seeded = false } }
local root = Panel.Panel({ L = L, source = { did = "d1" } })
local ids = render(root)
assert(ids["review-link"], "panel root id")
assert(ids["review-copy-start"] and ids["review-publish"], "server hint and publish")
assert(has_text(root, "Server off"), "server state chip")
assert(has_text(root, "Not published"), "unpublished state")
click(ids, "review-copy-start")
assert(clip[#clip] == "zeron plugin design-review", "server command copied")
assert(#tickers == 1, "one refresh ticker")

-- ── publish: missing resources ask first, then force ─────────────────────
script.share_publish = function(a)
	if a.force then return { n = 1, sid = "ab12" } end
	return { needsConfirm = true, deps = { missing = 2, items = {
		{ kind = "image", ref = "https://x.test/a.png", status = "remote" },
		{ kind = "font", ref = "Brand Sans", status = "fallback" },
		{ kind = "image", ref = "media:p1-1", status = "ok", sha256 = string.rep("a", 64) },
	} } }
end
click(ids, "review-publish")
ids = render(root)
assert(last("share_publish").force == false, "first publish is not forced")
assert(ids["review-confirm"] and ids["review-deps"], "confirm and checklist shown")
assert(has_text(root, "2 missing") and has_text(root, "Brand Sans"), "checklist rows")
click(ids, "review-publish-anyway")
assert(last("share_publish").force == true, "publish anyway forces")
assert(toasts[#toasts].title == "Revision 1 published", "success toast")

-- ── shared state: progress, links, requests, revisions ───────────────────
local share = {
	sid = "ab12", policy = "link", rules = {}, latest = 1, address = "http://127.0.0.1:4/r/ab12", undo = "Change rights",
	links = {
		{ id = "l1", kind = "anyone", rights = { view = true, comment = true, download = false, live = false, edit = false }, sessions = 2 },
		{ id = "l2", kind = "invite", email = "bo@example.org", rights = { view = true, comment = true, download = false, live = false, edit = false }, sessions = 0 },
		{ id = "l3", kind = "anyone", revoked = 10, rights = { view = true }, sessions = 0 },
	},
	requests = { { id = "q1", name = "Cy", email = "cy@example.org", status = "pending", matches = false } },
	revisions = { { n = 1, at = 1800000000, screens = 2, withdrawn = false, missing = 0 } },
}
script.share_state = { server = { running = true, seeded = true, origin = "http://127.0.0.1:4" }, share = share,
	job = { state = "running", stage = "upload", done = 3, total = 8 } }
tick()
ids = render(root)
assert(has_text(root, "Server on") and has_text(root, "Uploading 3 of 8"), "running server and progress")
assert(ids["review-progress"], "progress bar")
assert(ids["review-undo"], "undo shown")
assert(has_text(root, "Revoked"), "revoked link marked")
assert(ids["review-l2-edit"] and not ids["review-l1-edit"], "edit only on invites")
assert(has_text(root, "Outside rules") and has_text(root, "Unverified"), "request flags")
-- an identical poll keeps the tree (fields keep focus)
local before = root.expanded
tick()
assert(root.expanded == before, "no rebuild without a change")

ids["review-l2-edit"].props.on_click()
local u = last("share_link")
assert(u.action == "update" and u.id == "l2" and u.rights.edit == true and u.rights.live == true, "edit implies live")
click(ids, "review-l1-revoke")
assert(last("share_link").action == "revoke" and last("share_link").id == "l1", "revoke")
click(ids, "review-q1-approve")
local a = last("share_request")
assert(a.decision == "approve" and a.rights.comment == true and not a.rights.edit, "approve with comment only")
click(ids, "review-rev-1")
assert(last("share_withdraw").n == 1 and last("share_withdraw").withdrawn == true, "withdraw")
script.share_undo = { undone = true, label = "Change rights" }
ids["review-undo"].props.on_click()
assert(last("share_undo"), "undo called")

-- ── new link: shown once, copied ─────────────────────────────────────────
script.share_link = function(args)
	if args.action == "create" then
		return { token = string.rep("c", 32), url = "http://127.0.0.1:4/r/ab12#k=" .. string.rep("c", 32), link = { id = "l9" } }
	end
	return {}
end
click(ids, "review-new-link")
ids = render(root)
assert(ids["review-reveal"], "token shown once")
assert(string.find(clip[#clip], "#k=", 1, true), "link copied")
assert(has_text(root, "Shown once"), "shown once label")
click(ids, "review-reveal-close")
ids = render(root)
assert(not ids["review-reveal"], "hidden after closing")
-- invite by email through the field
local invite = ids["review-invite"]
assert(invite, "invite field")
local function find_input(n)
	if type(n) ~= "table" then return nil end
	if n.kind == "input" then return n end
	for _, c in n.props or {} do
		local r = type(c) == "table" and find_input(c)
		if r then return r end
	end
	return nil
end
find_input(invite).props.on_commit("dee@example.org")
local inv = last("share_link")
assert(inv.action == "create" and inv.kind == "invite" and inv.email == "dee@example.org", "invite created")

-- ── errors become toasts ─────────────────────────────────────────────────
script.share_policy = { __fail = "bad_params: Access is link or restricted" }
Panel.call("share_policy", { did = "d1", policy = "x" }, nil, "Access")
local t = toasts[#toasts]
assert(t.tone == "danger" and t.title == "Access failed" and t.body == "Access is link or restricted", "error toast")

-- ── palette rows and inspector ───────────────────────────────────────────
local acts = {}
local ctx_toasts = {}
local ctx = { source = { did = "d1" }, L = L, Kit = load("kit"), toast = function(title) table.insert(ctx_toasts, title) end }
Ext.actions(ctx, function(row) table.insert(acts, row) end)
local labels = {}
for _, row in acts do
	labels[row.label] = row
	assert(row.section == "Review", "Review section")
end
for _, l in { "Publish review revision", "Copy review server command", "Undo review access change", "Stop sharing review link" } do
	assert(labels[l], "palette row " .. l)
end
script.share_publish = function() return { needsConfirm = true, deps = { missing = 1, items = {} } } end
labels["Publish review revision"].run()
assert(toasts[#toasts].action and toasts[#toasts].action.label == "Publish anyway", "palette publish asks first")
toasts[#toasts].action.run()
assert(last("share_publish").force == true, "toast action forces")
assert(Ext.inspector(ctx, { "layer" }) == nil, "no inspector with a selection")
assert(Ext.inspector(ctx, {}) ~= nil, "inspector on an empty selection")
print("review_link_ui_test: ok")
