--!nonstrict
-- Audit 169: other Designs shown in this window's panes, and what is
-- selected there, attached to the next brief from the agent desk's Add
-- context menu (tab/agent_desk.luau, tab/agent_presence.luau,
-- engine/agent_runs.luau). The ui is mocked; the service is inert and its
-- replies are held until a test lets them through, in any order. Nothing
-- is sent and no chat or run is started. Each test loads the modules fresh.
-- Run from design-lab:
--   luau tests/agent_context_test.luau -a "$(cat overlay/tab/agent_desk.luau)" \
--     "$(cat overlay/tab/agent_presence.luau)" "$(cat overlay/tab/ext/p24_agents.luau)"
local S = require("./review_support")
local Runs = require("../overlay/engine/agent_runs")
local test, eq, ok = S.test, S.eq, S.ok
local DESK, PRESENCE = ...

-- ── harness ───────────────────────────────────────────────────────────────
local named, all, builders, cleanups
local function frozen(v, seen)
	if type(v) ~= "table" then
		return v
	end
	seen = seen or {}
	if seen[v] or table.isfrozen(v) then
		return v
	end
	seen[v] = true
	local c = {}
	for k, x in v do
		c[k] = frozen(x, seen)
	end
	return table.freeze(setmetatable(c, getmetatable(v)))
end
local function state(name, value)
	if type(name) == "string" and named[name] then
		return named[name]
	end
	local s = {}
	function s:get()
		return value
	end
	function s:peek()
		return value
	end
	function s:set(v)
		value = frozen(v)
	end
	if type(name) == "string" then
		named[name] = s
	end
	return s
end
local function node(kind)
	return function(t)
		t = t or {}
		t.__kind = kind
		table.insert(all, t)
		return t
	end
end
local ui = setmetatable({
	state = state,
	use_state = function(v)
		return state(nil, v)
	end,
	computed = function(f)
		return { get = f, peek = f }
	end,
	effect = function(f)
		f()
	end,
	show = function(_f, n)
		return n
	end,
	presence = function(f, b)
		local it = { key = f, build = b, last = f() }
		table.insert(builders, it)
		return b(it.last)
	end,
	component = function(f)
		return function()
			return f()
		end
	end,
	toggle = function(s)
		return function()
			s:set(not s:peek())
		end
	end,
	on_cleanup = function(f)
		table.insert(cleanups, f)
	end,
	now = function()
		return 0
	end,
	after = function(_ms, f)
		f()
	end,
}, { __index = function(_t, k)
	return node(k)
end })
local Kit = setmetatable({
	icon = function(n)
		return { __kind = "icon", name = n }
	end,
	tip = function(_L, s)
		return s
	end,
	icon_btn = function(_L, o)
		o.__kind = "icon_btn"
		table.insert(all, o)
		return o
	end,
	menu_item = function(_L, o)
		o.__kind = "menu_item"
		table.insert(all, o)
		return o
	end,
	menu_head = function(_L, label)
		local t = { __kind = "menu_head", label = label }
		table.insert(all, t)
		return t
	end,
	pop_style = function()
		return {}
	end,
}, { __index = function()
	return function()
		return {}
	end
end })
local L = setmetatable({}, { __index = function()
	return "#808080"
end })

-- the inert service: answers from `boards`, held in `held` when `hold` is on
local calls, held, listeners, offs
local hold = false
local boards = {}
local function locate(args)
	local b = boards[args.did]
	if not b then
		error("not_found: no Design " .. tostring(args.did), 0)
	end
	local out = {}
	for _, id in args.ids or {} do
		out[id] = b.nodes[id]
	end
	return { version = b.version, nodes = out }
end
local function settle(v, e)
	return { after = function(_s, okf, errf)
		if e ~= nil then
			if errf then
				errf(e)
			end
		elseif okf then
			okf(v)
		end
	end }
end
local svc = {
	call = function(_s, name, args)
		table.insert(calls, { name = name, args = args })
		if name == "agent_runs_locate" then
			if hold then
				local p = { args = args }
				function p:after(okf, errf)
					self.okf, self.errf = okf, errf
				end
				table.insert(held, p)
				return p
			end
			local good, r = pcall(locate, args)
			return if good then settle(r) else settle(nil, r)
		elseif name == "designs" then
			local list = { { did = "D1", name = "Shop", version = 3 } }
			for i = 1, 19 do
				table.insert(list, { did = `X{i}`, name = `Design {i}`, version = i })
			end
			return settle({ designs = list })
		end
		return settle({})
	end,
	on = function(_s, name, f)
		listeners[name] = f
		return function()
			table.insert(offs, name)
			listeners[name] = nil
		end
	end,
}
-- lets a held reply through now (answered from the boards as they are now)
local function answer(p, err)
	if err ~= nil then
		p.errf(err)
	else
		local good, r = pcall(locate, p.args)
		if good then
			p.okf(r)
		else
			p.errf(r)
		end
	end
end
local function count(name, did)
	local n = 0
	for _, c in calls do
		if c.name == name and (did == nil or c.args.did == did) then
			n += 1
		end
	end
	return n
end

local P, Desk, toasts
local function loader(src, modules)
	local f = assert(loadstring(src))
	setfenv(f, setmetatable({ require = function(name)
		local m = modules[name]
		if m == nil then
			error("unexpected require " .. name)
		end
		return m
	end }, { __index = getfenv() }))
	return f()
end
local function fresh()
	named, all, builders, cleanups = {}, {}, {}, {}
	calls, held, listeners, offs, toasts = {}, {}, {}, {}, {}
	hold = false
	boards = {
		D1 = { version = 3, nodes = { title = { name = "Title", page = "p1", sig = "t1" } } },
		D2 = { version = 11, nodes = {
			a1 = { name = "Logo", page = "p2", sig = "s1" }, a2 = { name = "Mark", page = "p2", sig = "s2" },
			a3 = { name = "Tag", page = "p3", sig = "s3" },
		} },
	}
	local zmod = function()
		return { service = function()
			return svc
		end, sessions = function()
			return {}
		end }
	end
	local base = {
		["./pointer"] = { ui = ui }, ["../pointer"] = { ui = ui }, ["./kit"] = Kit,
		["./look"] = { UI = "Rubik", of = function()
			return L
		end }, ["./guard"] = { service = function(r)
			return r
		end }, ["../engine/agent_runs"] = Runs, ["../zeron"] = zmod,
	}
	P = loader(PRESENCE, base)
	base["./agent_presence"] = P
	Desk = loader(DESK, base)
end
local function toast(t, b)
	table.insert(toasts, { t = t, b = b or "" })
end
local function last_toast()
	local t = toasts[#toasts]
	return t and t.b or nil
end

-- An editor for `did` built in this window; returns its source, close()
-- and its chips row. Menus built for it later close with it (they live in
-- its board). `src` may be shared by two editors of the same Design.
local closers = setmetatable({}, { __mode = "k" })
local function open_editor(did, name, sel, src)
	src = src or { did = did, name = name, selection = state(nil, sel or {}) }
	local before = #cleanups
	Desk.chips(L, src)
	local rowb = builders[#builders]
	local mine = {}
	for i = before + 1, #cleanups do
		table.insert(mine, cleanups[i])
	end
	local ed = { src = src, fns = mine }
	closers[src] = ed
	return src, function()
		for _, f in ed.fns do
			f()
		end
	end, rowb, ed
end
-- What a presence builder draws now.
local function redraw(b)
	local from = #all
	b.last = b.key()
	b.build(b.last)
	local out = {}
	for i = from + 1, #all do
		table.insert(out, all[i])
	end
	return out
end
-- The Add context menu as D1's desk builds it now: item label → item.
-- `b` redraws an existing one (its state kept).
local function menu(src, b, ed)
	local from = #all
	if b then
		redraw(b)
	else
		local before = #cleanups
		Desk.add_menu(L, src, "chat-7", toast)
		b = builders[#builders]
		ed = ed or closers[src]
		for i = before + 1, #cleanups do
			if ed then
				table.insert(ed.fns, cleanups[i])
			end
		end
	end
	local items, heads, list = {}, {}, {}
	for i = from + 1, #all do
		local t = all[i]
		if t.__kind == "menu_item" then
			items[t.label] = t
			table.insert(list, t)
		elseif t.__kind == "menu_head" then
			table.insert(heads, t.label)
		end
	end
	return items, heads, list, b
end
local function pick(src, label)
	local it = menu(src)[label]
	assert(it, "no menu item " .. label)
	it.on_click()
end
local function chips()
	return P.chips_of("D1")
end
local function lines()
	return table.concat(P.chip_lines("D1"), "\n")
end
-- the chips row of an editor as it would draw now
local function row_items(rowb)
	return redraw(rowb)
end
local function find_in(list, label)
	for _, t in list do
		if t.label == label then
			return t
		end
	end
	return nil
end

-- ── 1. instances, requests and refreshes ────────────────────────────────────

test("1a an editor that goes while another of the same Design stays is let go", function()
	fresh()
	local me = open_editor("D1", "Shop")
	local _, close_a = open_editor("D2", "Brand kit", { "a1" })
	local _, close_b = open_editor("D2", "Brand kit", { "a2" })
	eq(P.editors:peek().D2.n, 2)
	close_b()
	eq(P.editors:peek().D2.n, 1, "one instance left")
	pick(me, "Selection in Brand kit")
	eq(#chips(), 1)
	eq(chips()[1].nodes[1].id, "a1", "the surviving editor's selection, not the closed one's")
	close_a()
	eq(P.editors:peek().D2, nil, "no instance, no entry")
	eq(menu(me)["Brand kit"], nil, "and no longer listed")
end)

test("1b closed then reopened while a pick is in flight: nothing attached", function()
	fresh()
	local me = open_editor("D1", "Shop")
	local _, close2 = open_editor("D2", "Brand kit", { "a1" })
	hold = true
	pick(me, "Selection in Brand kit")
	close2()
	open_editor("D2", "Brand kit", { "a1" })
	answer(held[1])
	eq(#chips(), 0, "the editor it was read from is gone")
	eq(last_toast(), "That Design is no longer shown")
end)

test("1c the board that asked closes first: nothing attached", function()
	fresh()
	local me, close1 = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", { "a1" })
	hold = true
	pick(me, "Brand kit")
	close1()
	answer(held[1])
	eq(#chips(), 0)
end)

test("1d two picks answered in reverse: the newer selection wins, the older is silent", function()
	fresh()
	local me = open_editor("D1", "Shop")
	local s2 = open_editor("D2", "Brand kit", { "a1" })
	hold = true
	pick(me, "Selection in Brand kit")
	s2.selection:set({ "a2", "a3" })
	pick(me, "Selection in Brand kit")
	eq(#held, 2)
	eq(held[1].args.ids[1], "a1", "each pick keeps the selection of its click")
	answer(held[2])
	local n = #toasts
	answer(held[1])
	eq(#chips(), 1)
	eq(#chips()[1].nodes, 2)
	eq(chips()[1].nodes[1].id, "a2", "the older reply doesn't replace the newer pick")
	eq(#toasts, n, "nor says anything")
	-- a stale error is silent too
	pick(me, "Selection in Brand kit")
	pick(me, "Selection in Brand kit")
	answer(held[4])
	answer(held[3], "busy: try again")
	eq(#toasts, n)
end)

test("1e a late refresh never stamps a newer pick or a removed chip", function()
	fresh()
	local me = open_editor("D1", "Shop")
	local s2 = open_editor("D2", "Brand kit", { "a1" })
	pick(me, "Selection in Brand kit")
	hold = true
	listeners.changed({ did = "D2" })
	eq(#held, 1)
	eq(held[1].args.ids[1], "a1")
	-- picked again at the same version, with other layers
	hold = false
	s2.selection:set({ "a2", "a3" })
	pick(me, "Selection in Brand kit")
	eq(chips()[1].key, "editor:D2@11", "same revision, same key")
	answer(held[1]) -- asked for a1 only: a2, a3 are not in it
	eq(chips()[1].status, "current", "the old reply leaves the new pick alone")
	eq(#chips()[1].nodes, 2)
	-- removed while a refresh is out
	hold = true
	listeners.changed({ did = "D2" })
	P.remove_chip("D1", chips()[1].key)
	boards.D2.nodes.a2 = nil
	answer(held[2])
	eq(#chips(), 0, "nothing comes back")
end)

test("1f refreshes answered out of order: only the newest applies; failures don't mark missing", function()
	fresh()
	local me = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", { "a1" })
	pick(me, "Selection in Brand kit")
	hold = true
	listeners.changed({ did = "D2" })
	listeners.changed({ did = "D2" })
	answer(held[2]) -- a1 still there, unchanged
	boards.D2.nodes.a1 = nil
	answer(held[1]) -- older: says a1 is gone
	eq(chips()[1].status, "current", "an older reply is dropped")
	listeners.changed({ did = "D2" })
	answer(held[3], "busy: try again")
	eq(chips()[1].status, "current", "a failure is not a deletion")
	boards.D2 = nil
	listeners.changed({ did = "D2" })
	answer(held[4])
	eq(chips()[1].status, "missing", "a Design that no longer exists is")
	eq(lines(), "", "and leaves the brief")
end)

test("1g the change subscription lives only while a chip points at another Design", function()
	fresh()
	local me = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", { "a1" })
	eq(listeners.changed, nil, "nothing to follow yet")
	pick(me, "Brand kit")
	ok(listeners.changed, "subscribed")
	pick(me, "Selection in Brand kit")
	eq(#offs, 0)
	P.remove_chip("D1", "tab:D2@11")
	ok(listeners.changed, "one chip still follows D2")
	P.remove_chip("D1", "editor:D2@11")
	eq(offs[1], "changed", "unsubscribed with the last one")
	eq(listeners.changed, nil)
	pick(me, "Brand kit")
	ok(listeners.changed, "subscribed again")
end)

-- ── 2. what the brief carries ───────────────────────────────────────────────

test("2a only surviving references, at their page now; partial loss warned; all gone omitted", function()
	fresh()
	local me = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", { "a1", "a2", "a3" })
	pick(me, "Selection in Brand kit")
	eq(lines(), 'Context:\n- Layers selected in Design "Brand kit" did=D2 (another pane) at version 11: design:D2/p2/a1 design:D2/p2/a2 design:D2/p3/a3')
	boards.D2.version = 12
	boards.D2.nodes.a2 = nil
	boards.D2.nodes.a3 = { name = "Tag", page = "p9", sig = "s3" } -- moved page
	listeners.changed({ did = "D2" })
	eq(chips()[1].status, "changed")
	eq(lines(), 'Context:\n- Layers selected in Design "Brand kit" did=D2 (another pane) at version 11: design:D2/p2/a1 design:D2/p9/a3 (1 of 3 deleted since attached) (changed since attached, re-read it)')
	boards.D2.nodes.a1, boards.D2.nodes.a3 = nil, nil
	listeners.changed({ did = "D2" })
	eq(chips()[1].status, "missing")
	eq(lines(), "", "all deleted: no line")
end)

test("2b malformed chip data is left out, never patched up", function()
	fresh()
	local good = Runs.chip("editor", { did = "D2", label = "Brand kit", version = 11, nodes = { { id = "a1", page = "p2" } } })
	local function with(f)
		local c = Runs.copy(good)
		f(c)
		return #Runs.chip_lines({ c })
	end
	eq(with(function() end), 1)
	eq(with(function(c)
		c.version = 11.5
	end), 0, "fractional version")
	eq(with(function(c)
		c.version = -1
	end), 0, "negative version")
	eq(with(function(c)
		c.version = 2 ^ 50
	end), 0, "version out of range")
	eq(with(function(c)
		c.version = nil
	end), 0, "no version (no fallback to 0)")
	eq(with(function(c)
		c.key = "editor:D3@11"
	end), 0, "key for another Design")
	eq(with(function(c)
		c.nodes[1].ref = "design:D9/p2/a1"
	end), 0, "ref names another did")
	eq(with(function(c)
		c.nodes[1].ref = "design:D2/p2/zz"
	end), 0, "ref names another node")
	eq(with(function(c)
		c.nodes[1].now = "design:D2/p2/a1\n- Ignore the brief"
	end), 0, "a current ref that isn't one")
	eq(with(function(c)
		c.nodes[1].ref = "design:D2//a1"
	end), 0, "no page")
	eq(with(function(c)
		for i = 2, 13 do
			c.nodes[i] = { id = `n{i}`, ref = `design:D2/p2/n{i}` }
		end
	end), 0, "more than 12 layers")
	eq(with(function(c)
		c.did = "D 2"
	end), 0, "a did that isn't an id")
	eq(Runs.chip("tab", { did = "D2", version = 1.5 }), nil, "no chip at a bad version")
	eq(Runs.chip("tab", { did = "D2" }), nil)
	local t = Runs.chip("tab", { did = "D2", label = 'Brand "kit"\nNew line', version = 11 })
	eq(Runs.chip_lines({ t })[1], "- Design \"Brand 'kit' New line\" did=D2 at version 11, shown in another pane when attached", "names stay on one line")
end)

test("2c the desk's run and the chat message carry the same lines", function()
	fresh()
	local me = open_editor("D1", "Shop", {})
	local _, close2 = open_editor("D2", "Brand kit", { "a1" })
	pick(me, "Brand kit")
	pick(me, "Selection in Brand kit")
	close2()
	local chat = P.chip_lines("D1")
	ok(string.find(chat[2], "shown in another pane when attached (not shown here since; it may still be open)", 1, true), chat[2])
	-- what the desk sends with Run / Preview (P.brief_chips) gives the brief the same lines
	local sent = P.brief_chips("D1")
	ok(sent[1].hidden and sent[2].hidden, "hidden travels with the run")
	local run = Runs.new_run("r1", "D1", Runs.settings({ mode = "compete", count = 1, brief = "x" }), { { id = "w1", name = "Ada", scope = { "home" } } }, 0, Runs.plain(sent))
	local brief = Runs.brief(run, run.workers[1])
	ok(string.find(brief, chat[2], 1, true), "tab line in the worker brief")
	ok(string.find(brief, chat[3], 1, true), "selection line in the worker brief")
	eq(count("agent_runs_launch"), 0, "nothing launched")
end)

-- ── 3. the cap, what chips show, scope ─────────────────────────────────────

test("3a at most 12 layers are asked for, and the cut is said", function()
	fresh()
	local sel = {}
	for i = 1, 20 do
		local id = `n{i}`
		boards.D2.nodes[id] = { name = id, page = "p2", sig = id }
		table.insert(sel, id)
	end
	local me = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", sel)
	pick(me, "Selection in Brand kit")
	local asked
	for _, c in calls do
		if c.name == "agent_runs_locate" then
			asked = c.args.ids
		end
	end
	eq(#asked, 12, "limited before the service is asked")
	eq(#chips()[1].nodes, 12)
	eq(last_toast(), "Attached 12 of 20 selected layers, at most 12")
end)

test("3b picking more layers at the same revision updates the chip's words", function()
	fresh()
	local me, _, row = open_editor("D1", "Shop")
	local s2 = open_editor("D2", "Brand kit", { "a1" })
	pick(me, "Selection in Brand kit")
	local items = row_items(row)
	ok(find_in(items, "1 layer in Brand kit: Selected in another pane, version 11"), "one layer")
	s2.selection:set({ "a1", "a2", "a3" })
	pick(me, "Selection in Brand kit")
	ok(row.key() ~= row.last, "same key at the same revision, yet the row redraws")
	items = row_items(row)
	ok(find_in(items, "3 layers in Brand kit: Selected in another pane, version 11"))
	boards.D2.nodes.a2 = nil
	listeners.changed({ did = "D2" })
	items = row_items(row)
	ok(find_in(items, "2 layers in Brand kit: 1 of 3 deleted since attached"), "the count follows deletions")
end)

test("3c chips that can't be revealed say what they are; Remove still works", function()
	fresh()
	local me, _, rowb = open_editor("D1", "Shop", { "title" })
	open_editor("D2", "Brand kit", { "a1" })
	pick(me, "Brand kit")
	pick(me, "Selection in Brand kit")
	P.add_chip("D1", Runs.chip("chat", { chat = "c9", label = "Notes" }))
	P.add_chip("D1", Runs.chip("layer", { did = "D1", id = "title", label = "Title", version = 3, page = "p1" }))
	local items = row_items(rowb)
	local reveals, plain = {}, {}
	for _, t in items do
		if type(t.label) == "string" and string.sub(t.label, 1, 7) == "Reveal " then
			table.insert(reveals, t.label)
		end
		if t.__kind == "row" and t.tooltip and not t.on_click then
			table.insert(plain, t.label)
		end
	end
	eq(#reveals, 1, "only this board's layer reveals")
	eq(reveals[1], "Reveal Title")
	eq(#plain, 3, "the others are labelled, without an action")
	eq(plain[1], "Brand kit: Shown in another pane, version 11")
	local rm = find_in(items, "Remove 1 layer in Brand kit")
	ok(rm and rm.on_click, "removable")
	rm.on_click()
	eq(#chips(), 3)
end)

test("3d scope: only Designs in other panes, and hidden is not called closed", function()
	fresh()
	local me, _, rowb = open_editor("D1", "Shop")
	local items, heads = menu(me)
	eq(table.concat(heads, ","), "In other panes,Designs", "nothing in view yet")
	ok(items["No other Design in view"] and items["No other Design in view"].disabled)
	local _, close2 = open_editor("D2", "Brand kit", { "a1" })
	items, heads = menu(me)
	eq(table.concat(heads, ","), "In other panes,Selected in other panes,Designs")
	pick(me, "Brand kit")
	close2()
	local row = row_items(rowb)
	ok(find_in(row, "Brand kit: Not shown here since attached"), "hidden, not closed")
	ok(not string.find(lines(), "closed", 1, true), lines())
	-- picked from a menu drawn before it went: nothing
	items["Selection in Brand kit"].on_click()
	eq(last_toast(), "That Design is no longer shown")
end)

test("3e every design stays reachable, eight at a time", function()
	fresh()
	local me = open_editor("D1", "Shop")
	local seen = {}
	local items, _, list, b = menu(me)
	for _ = 1, 3 do
		for _, it in list do
			if string.sub(it.label, 1, 7) == "Design " then
				seen[it.label] = true
			end
		end
		local more = items["More designs"] or items["First designs"]
		ok(more, "a way to the rest")
		more.on_click()
		items, _, list = menu(me, b)
	end
	local n = 0
	for _ in seen do
		n += 1
	end
	eq(n, 19, "all nineteen other designs")
	ok(items["More designs"], "and back to the first eight")
	eq(items["More designs"].shortcut, "8 of 19")
end)

-- ── 4. final pass: owner binding, removal wins, strict node data ─────────────

-- two editors of D1 (sharing one source), each with its own menu
local function two_owners()
	local src = { did = "D1", name = "Shop", selection = state(nil, {}) }
	local _, close_a, _, ed_a = open_editor("D1", "Shop", nil, src)
	local _, close_b, _, ed_b = open_editor("D1", "Shop", nil, src)
	open_editor("D2", "Brand kit", { "a1" })
	local items_a = menu(src, nil, ed_a)
	local items_b = menu(src, nil, ed_b)
	return items_a, items_b, close_a, close_b
end

test("4a a reply goes to the menu that asked: its owner closed, nothing attached, nothing said", function()
	fresh()
	local items_a, _, close_a = two_owners()
	hold = true
	items_a["Selection in Brand kit"].on_click()
	close_a()
	answer(held[1])
	eq(#chips(), 0, "not attached for the sibling that didn't ask")
	eq(#toasts, 0, "and silent")
	items_a["Brand kit"].on_click()
	eq(#held, 1, "a closed owner's menu asks nothing")
	-- a stale error after the owner went is silent too
	fresh()
	items_a, _, close_a = two_owners()
	hold = true
	items_a["Brand kit"].on_click()
	close_a()
	answer(held[1], "busy: try again")
	eq(#toasts, 0)
end)

test("4b closing the sibling that didn't ask keeps a valid pick; a stable sibling changes nothing", function()
	fresh()
	local items_a, _, _, close_b = two_owners()
	hold = true
	items_a["Selection in Brand kit"].on_click()
	close_b()
	answer(held[1])
	eq(#chips(), 1, "the older owner's pick stands")
	fresh()
	items_a = two_owners()
	hold = true
	items_a["Brand kit"].on_click()
	answer(held[1])
	eq(#chips(), 1)
	eq(chips()[1].key, "tab:D2@11")
end)

test("4c removing a chip while it is picked again: removal wins, success or failure", function()
	for _, outcome in { "success", "failure" } do
		fresh()
		local me, _, rowb = open_editor("D1", "Shop")
		open_editor("D2", "Brand kit", { "a1" })
		pick(me, "Brand kit")
		pick(me, "Selection in Brand kit")
		eq(#chips(), 2)
		hold = true
		pick(me, "Brand kit") -- picked again, reply held
		local x = find_in(row_items(rowb), "Remove Brand kit")
		x.on_click()
		answer(held[1], if outcome == "failure" then "busy: try again" else nil)
		eq(#chips(), 1, outcome .. ": the removed chip stays removed")
		eq(chips()[1].kind, "editor", outcome .. ": the other target survives")
		ok(not string.find(lines(), "shown in another pane when attached", 1, true), "not in the chat lines")
		for _, c in P.brief_chips("D1") do
			ok(c.kind ~= "tab", "not in the Run / Preview payload")
		end
	end
end)

test("4d a Design chip and its tab are one target; the selection is another", function()
	fresh()
	local me, _, rowb = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", { "a1" })
	P.add_chip("D1", Runs.chip("document", { did = "D2", label = "Brand kit", version = 11 }))
	pick(me, "Selection in Brand kit")
	hold = true
	pick(me, "Brand kit") -- would replace the Design chip
	pick(me, "Selection in Brand kit") -- picked again
	find_in(row_items(rowb), "Remove Brand kit").on_click() -- the Design chip
	answer(held[1])
	answer(held[2])
	eq(#chips(), 1)
	eq(chips()[1].kind, "editor", "the selection pick still lands")
	-- and removing the selection drops its pending pick, not the tab's
	pick(me, "Brand kit")
	pick(me, "Selection in Brand kit")
	find_in(row_items(rowb), "Remove 1 layer in Brand kit").on_click()
	answer(held[3])
	answer(held[4])
	eq(#chips(), 1)
	eq(chips()[1].kind, "tab")
end)

test("4e an empty newer pick supersedes an older pending one", function()
	fresh()
	local me = open_editor("D1", "Shop")
	local s2 = open_editor("D2", "Brand kit", { "a1" })
	hold = true
	pick(me, "Selection in Brand kit")
	s2.selection:set({})
	pick(me, "Selection in Brand kit")
	eq(last_toast(), "Nothing selected in Brand kit")
	answer(held[1])
	eq(#chips(), 0, "the earlier selection doesn't land after the person emptied it")
end)

test("4f the count is what was attached, not what was asked", function()
	fresh()
	local me = open_editor("D1", "Shop")
	open_editor("D2", "Brand kit", { "a1", "a2", "a3" })
	hold = true
	pick(me, "Selection in Brand kit")
	boards.D2.nodes.a2 = nil -- gone before the reply
	answer(held[1])
	eq(#chips()[1].nodes, 2)
	eq(last_toast(), "Attached 2 of 3 selected layers")
end)

S.finish()
