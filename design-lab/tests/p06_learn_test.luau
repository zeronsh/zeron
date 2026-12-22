--!nonstrict
-- Lane 06, audit 017: Learn. The engine (tab/p06_learn.luau) and its view
-- (tab/p06_learn_view.luau) under a fake `ui` and design-system doubles that
-- keep each presence's node until its key moves, as the host does; the
-- view's own callbacks (on_click, on_key, on_press, timers, draw) are the
-- ones driven. Negative controls: a step refuses another step's action, a
-- stale demonstration timer does nothing, modifier keys are never taken in
-- the gallery, the person's editor source is never read or written.
--   luau design-lab/tests/p06_learn_test.luau
local Learn = require("../overlay/tab/p06_learn")
local make_view = require("../overlay/tab/p06_learn_view")

local n = 0
local function check(ok, what)
	if not ok then
		error("FAIL " .. what, 2)
	end
	n += 1
end

-- ── a fake ui ────────────────────────────────────────────────────────────

local timers, focused = {}, nil
local by_id = {} -- (each shown node's props by id, last seen: what focus moves between)
local focus_events = true -- (whether focus() also fires the element's on_focus)
-- Cleanup scopes as the host keeps them: a presence's build is one scope
-- (nested presences are its children); a new key or an unmount runs them.
local building = nil
local function new_scope(parent)
	local sc = { fns = {}, kids = {} }
	if parent then
		table.insert(parent.kids, sc)
	end
	return sc
end
local function teardown(sc)
	for _, k in sc.kids do
		teardown(k)
	end
	sc.kids = {}
	for _, f in sc.fns do
		f()
	end
	sc.fns = {}
end
local roots = setmetatable({}, { __mode = "k" })
local function mount(fn)
	local sc = new_scope(nil)
	local prev = building
	building = sc
	local node = fn()
	building = prev
	roots[node] = sc
	return node, sc
end
local function state(v)
	local s = { v = v, sets = 0 }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
		self.sets += 1
	end
	return s
end
local function el(kind)
	return function(p)
		p = p or {}
		return { kind = kind, props = p }
	end
end
local path_mt = {}
path_mt.__index = function(_t, _k)
	return function(self, ...)
		table.insert(self.ops, { ... })
		return self
	end
end
local ui = setmetatable({
	use_state = state,
	computed = function(f)
		return { get = f, peek = f }
	end,
	component = function(fn)
		return function(p)
			return fn(p)
		end
	end,
	presence = function(key, build)
		return { kind = "presence", key = key, build = build }
	end,
	show = function(cond, node)
		return { kind = "show", cond = cond, node = node }
	end,
	after = function(ms, f)
		table.insert(timers, { ms = ms, f = f })
	end,
	on_cleanup = function(f)
		if building then
			table.insert(building.fns, f)
		end
	end,
	path = function()
		return setmetatable({ ops = {} }, path_mt)
	end,
}, {
	__index = function(_t, k)
		return el(k)
	end,
})
local ds = {
	Tabs = el("Tabs"),
	Button = function(p)
		return { kind = "button", props = p, ds = true }
	end,
	Text = function(p)
		return { kind = "text", props = p }
	end,
	Kbd = el("Kbd"),
	Steps = el("Steps"),
	control = { ring = { outline = "$zeron.focus.width" } },
}

-- Walks what is shown now: a presence builds once per key (kept while the
-- key holds), a show only while its condition holds; on_mount once a node.
local function visit(node, fn, owner)
	if type(node) ~= "table" then
		return
	end
	owner = owner or roots[node]
	if node.kind == "presence" then
		local k = node.key()
		if node.at ~= k then
			if node.scope then
				teardown(node.scope)
			end
			node.scope = new_scope(owner)
			local prev = building
			building = node.scope
			node.node = node.build(k)
			building = prev
			node.at = k
		end
		return visit(node.node, fn, node.scope)
	elseif node.kind == "show" then
		if node.cond() then
			visit(node.node, fn, owner)
		end
		return
	end
	local p = node.props or {}
	if p.id then
		by_id[p.id] = p
	end
	if p.on_mount and not node.mounted then
		node.mounted = true
		p.on_mount({
			focus = function()
				local was = focused and by_id[focused]
				focused = p.id
				if focus_events and was and was ~= p and was.on_blur then
					was.on_blur()
				end
				if focus_events and p.on_focus then
					p.on_focus()
				end
			end,
		})
	end
	fn(node)
	for _, c in ipairs(p) do
		visit(c, fn, owner)
	end
end
local function find(root, id)
	local hit = nil
	visit(root, function(nd)
		if hit == nil and nd.props and nd.props.id == id then
			hit = nd
		end
	end)
	return hit
end
local function all(root, pred)
	local out = {}
	visit(root, function(nd)
		if pred(nd) then
			table.insert(out, nd)
		end
	end)
	return out
end
local function texts(root)
	local out = {}
	visit(root, function(nd)
		if nd.kind == "text" then
			local t = nd.props[1]
			if type(t) == "function" then
				t = t()
			end
			if type(t) == "string" then
				table.insert(out, t)
			end
		end
	end)
	return table.concat(out, "\n")
end
local function has_text(root, s)
	return string.find(texts(root), s, 1, true) ~= nil
end
local function run_timers(limit)
	local ran = 0
	while #timers > 0 and ran < (limit or 1000) do
		local t = table.remove(timers, 1)
		t.f()
		ran += 1
	end
	return ran
end
local function click(root, id)
	local nd = find(root, id)
	assert(nd, "no " .. id)
	nd.props.on_click()
end
local function rec_canvas()
	local c = { calls = {} }
	return setmetatable(c, {
		__index = function(_t, k)
			return function(_self, ...)
				table.insert(c.calls, { k, ... })
			end
		end,
	})
end
local function same(a, b)
	if type(a) ~= type(b) then
		return false
	end
	if type(a) ~= "table" then
		return a == b
	end
	for k, v in a do
		if not same(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

-- ── the engine ───────────────────────────────────────────────────────────

do
	check(#Learn.filter("all") == 5 and #Learn.filter("start") == 1 and #Learn.filter("basics") == 2 and #Learn.filter("systems") == 2,
		"five lessons: getting started, editor basics, design systems")
	check(#Learn.filter("code") == 0, "a category with nothing in it is empty")
	for _, l in Learn.LESSONS do
		check(#l.steps >= 3 and type(l.frame) == "function", `{l.id}: steps and a demonstration`)
		for _, st in l.steps do
			for _, a in st.actions do
				check(Learn.ACT[a.id] ~= nil, `{l.id}: action {a.id} exists`)
				check(a.keys == nil or not string.find(a.keys, "+", 1, true), `{l.id}: {a.id} takes a plain key only`)
			end
		end
	end
end

-- every lesson can be finished by its own actions, and undone to the start
local PLAN = {
	["first-design"] = { { "add_frame" }, { "add_rect" }, { "add_text" } },
	["select-move"] = { { "select" }, { "nudge_right" }, { "duplicate" }, { "undo" } },
	order = { { "select_blue" }, { "front" }, { "group" } },
	tokens = { { "bind" }, { "brand_teal" }, { "detach", "brand_coral" } },
	components = { { "component" }, { "instance", "instance" }, { "main_round" }, { "override", "main_color" } },
}
for id, plan in PLAN do
	local s = Learn.session(id)
	local fresh = Learn.copy(s.sample)
	for i, acts in plan do
		check(s.step == i, `{id}: on step {i}`)
		check(not s.done[i], `{id}: step {i} not done before trying`)
		for _, a in acts do
			if a == "undo" then
				check(Learn.undo(s), `{id}: undo`)
			else
				check(Learn.act(s, a), `{id}: {a} changes the sample`)
			end
		end
		check(s.done[i] == true, `{id}: step {i} done by its actions`)
		Learn.next(s)
	end
	check(Learn.finished(s) and Learn.last(s), `{id}: finished`)
	while Learn.undo(s) do
	end
	check(same(s.sample, fresh), `{id}: undo all the way gives the sample back as it started`)
	check(Learn.redo(s), `{id}: redo`)
	Learn.reset(s)
	check(same(s.sample, fresh) and s.step == 1 and #s.past == 0 and #s.future == 0 and next(s.done) == nil, `{id}: Start over resets sample, history and step`)
end

do -- negative controls and semantics
	local s = Learn.session("tokens")
	local before = Learn.copy(s.sample)
	check(Learn.act(s, "brand_teal") == false and same(s.sample, before) and #s.past == 0, "a step refuses another step's action")
	check(Learn.act(s, "nope") == false, "an unknown action is refused")
	Learn.act(s, "bind")
	check(Learn.act(s, "bind") == false and #s.past == 1, "an action that changes nothing is not an undo step")
	Learn.next(s)
	Learn.act(s, "brand_teal")
	check(Learn.fill(s.sample, Learn.find(s.sample, "b1")) == Learn.COLORS.teal and Learn.fill(s.sample, Learn.find(s.sample, "b2")) == Learn.COLORS.teal,
		"both bound buttons follow Brand")
	Learn.next(s)
	Learn.act(s, "detach")
	Learn.act(s, "brand_coral")
	check(Learn.fill(s.sample, Learn.find(s.sample, "b1")) == Learn.COLORS.coral and Learn.fill(s.sample, Learn.find(s.sample, "b2")) == Learn.COLORS.teal,
		"the detached one keeps its colour, the bound one follows")

	local c = Learn.session("components")
	Learn.act(c, "component")
	Learn.next(c)
	Learn.act(c, "instance")
	Learn.act(c, "instance")
	check(Learn.act(c, "instance") == false, "two instances, no more")
	Learn.next(c)
	Learn.act(c, "main_round")
	local inst = nil
	for _, nd in c.sample.nodes do
		if nd.of then
			inst = nd
		end
	end
	check(Learn.radius(c.sample, inst) == 14, "instances follow the main's corners")
	Learn.next(c)
	Learn.act(c, "override")
	Learn.act(c, "main_color")
	local labels = {}
	for _, nd in c.sample.nodes do
		if nd.of then
			table.insert(labels, Learn.label(c.sample, nd))
			check(Learn.fill(c.sample, nd) == Learn.COLORS.teal, "an instance follows the main's new colour")
		end
	end
	check(table.find(labels, "Sale") and table.find(labels, "Card"), "the override is kept, the other instance shows the main's label")

	local a, b = Learn.session("select-move"), Learn.session("select-move")
	Learn.act(a, "select")
	check(b.sample.sel == nil and Learn.lesson("select-move").sample().sel == nil, "sessions and lesson data are separate")
	local h = Learn.session("select-move")
	Learn.next(h)
	for _ = 1, 80 do
		Learn.act(h, if #h.past % 2 == 0 then "nudge_right" else "nudge_left")
	end
	check(#h.past <= Learn.HISTORY, "the sample's history is capped")

	local k = Learn.session("first-design")
	check(Learn.key_action(k, { key = "f" }) == "add_frame" and Learn.key_action(k, { key = "F" }) == "add_frame", "F adds the frame on step 1")
	check(Learn.key_action(k, { key = "f", ctrl = true }) == nil and Learn.key_action(k, { key = "f", cmd = true }) == nil
		and Learn.key_action(k, { key = "f", alt = true }) == nil, "Ctrl, Cmd or Alt with it is never taken")
	check(Learn.key_action(k, { key = "r" }) == nil, "R belongs to step 2, not step 1")
	check(Learn.key_action(k, { key = "f", editing = true }) == nil, "not while a field is being edited")

	local p = Learn.session("order")
	check(Learn.pick(p, 5, 5) == false, "a click on the empty sample selects nothing")
	check(Learn.pick(p, 120, 60) == false, "the orange square (on top) is not the one this step asks for")
	check(Learn.pick(p, 65, 35) == true and p.sample.sel == "a", "a click on the blue square selects it")
end

do -- demonstrations: drawn frames that move, inside the box
	for _, l in Learn.LESSONS do
		local first, last = Learn.demo(l.id, 0), Learn.demo(l.id, Learn.frames())
		check(#last > 0 and not same(first, last), `{l.id}: the demonstration moves`)
		for f = 0, Learn.frames() do
			for _, sh in Learn.demo(l.id, f) do
				check(sh.x >= 0 and sh.y >= 0 and sh.x + (sh.w or 0) <= Learn.DEMO_W + 1 and sh.y + (sh.h or 0) <= Learn.DEMO_H + 14,
					`{l.id}: frame {f} stays in the box`)
			end
		end
	end
	check(#Learn.demo("missing", 3) == 0, "no lesson: nothing drawn")
end


-- ── layout: the sheet and the sample fit the editor ─────────────────────

do
	for _, w in { 360, 480, 680, 1024 } do
		for _, h in { 300, 800 } do
			local L = Learn.layout(w, h)
			check(L.left >= Learn.MARGIN and L.left + L.sheet_w <= w - Learn.MARGIN, `{w}x{h}: the sheet (its Close at the right end) is inside the editor`)
			check(L.max_h <= h - L.top - Learn.MARGIN and L.max_h > 0, `{w}x{h}: no taller than the room; the body scrolls`)
			check(L.inner == L.sheet_w - 2 * L.pad and Learn.DEMO_W * L.sample_k <= L.inner + 0.01, `{w}x{h}: the sample fits the body`)
			check(Learn.DEMO_W * L.demo_k <= L.inner + 0.01, `{w}x{h}: the demo fits the body`)
		end
	end
	local a, b, c, d = Learn.layout(360, 800), Learn.layout(480, 800), Learn.layout(680, 800), Learn.layout(1024, 800)
	check(a.compact and b.compact and not c.compact and not d.compact, "compact at 360 and 480, not at 680 or 1024")
	check(a.stack and b.stack and not c.stack and not d.stack, "the demo goes under the sample at 360 and 480, beside it from 680")
	check(c.sheet_w == 664 and d.sheet_w == 680 and d.left == 172 and a.sheet_w == 344 and a.left == 8, "680 wide at most, centred; 8 from the sides when narrow")
	check(Learn.layout(1024, 300).top == 8 and Learn.layout(1024, 300).max_h == 284 and d.top == 56 and d.max_h == 640, "short: closer to the top and shorter")
	check(a.sample_k == 4 / 3 and math.abs(Learn.layout(300, 800).sample_k - 260 / 240) < 1e-9, "the sample shrinks only when it has to")
	check(Learn.fit(960).sample_k == 4 / 3 and not Learn.fit(960).compact and Learn.fit(400).compact, "the gallery's column decides the same way")
end

-- ── the view: the gallery's Learn tab ────────────────────────────────────

local V = make_view(ui, ds)
local function pills_of(root)
	return all(root, function(nd)
		return nd.props and nd.props.role == "tab"
	end)
end
local function pill_text(root, v)
	local nd = find(root, "learn-cat-" .. v)
	return nd and nd.props[1] and nd.props[1].props[1]
end
local function pill_count(root, v)
	local nd = find(root, "learn-cat-" .. v)
	return nd and nd.props[2] and nd.props[2].props[1]
end
local function rows_of(root)
	return all(root, function(nd)
		return nd.props and type(nd.props.id) == "string" and string.sub(nd.props.id, 1, 13) == "learn-lesson-"
	end)
end
do
	local ctl = {}
	local gw = 960
	local root = mount(function()
		return V.hub({ host = "gallery", ctl = ctl, inner = function()
			return gw
		end })
	end)
	check(find(root, "learn-hub") and find(root, "learn-list"), "gallery: the hub opens on its list")
	check(find(root, "learn-hub").props.on_key == ctl.hub_key, "gallery: the hub takes its own keys")
	check(has_text(root, "Learn Design Lab") and has_text(root, "Short lessons, from your first frame to reusable components."), "title and description")
	check(not string.find(string.lower(texts(root)), "video", 1, true), "no video wording")
	check(not has_text(root, "Your designs"), "the list does not repeat the sample reassurance")
	local tl = find(root, "learn-categories")
	check(tl and tl.props.role == "tablist" and #pills_of(root) == 4 and pill_text(root, "all") == "All lessons" and pill_count(root, "systems") == "2", "category pills (one tablist) with counts")
	check(#rows_of(root) == 5, "five lesson rows")
	check(focused == nil, "the gallery moves no focus by itself")
	gw = 400
	check(pill_text(root, "all") == "All" and pill_text(root, "systems") == "Systems", "a narrow column: short category labels")
	gw = 960
	-- the gallery's pills: the arrows move along them (the hub's own keys)
	find(root, "learn-cat-all").props.on_focus()
	check(ctl.tab == 1 and ctl.hub_key({ key = "ArrowRight" }) == true and ctl.category:peek() == "start" and focused == "learn-cat-start", "gallery: Right on a pill, the next category")
	check(ctl.hub_key({ key = "ArrowLeft" }) == true and ctl.category:peek() == "all", "gallery: Left back")
	check(ctl.hub_key({ key = "ArrowRight", ctrl = true }) == false and ctl.category:peek() == "all", "gallery: Ctrl+Right is not taken")
	find(root, "learn-cat-all").props.on_blur()
	check(ctl.tab == nil and ctl.hub_key({ key = "ArrowRight" }) == false, "gallery: off the pills, Right is not the hub's")
	ctl.category:set("systems")
	check(#rows_of(root) == 2 and find(root, "learn-lesson-tokens") and not find(root, "learn-lesson-order"), "Design systems: two lessons")
	ctl.category:set("code")
	check(has_text(root, "No lessons in this category yet."), "an empty category says so")
	ctl.category:set("all")
	find(root, "learn-list") -- (the host renders the change)

	check(ctl.hub_key({ key = "ArrowDown" }) == true and focused == "learn-lesson-first-design", "Down: the first lesson")
	ctl.hub_key({ key = "ArrowDown" })
	check(focused == "learn-lesson-select-move", "Down again: the next")
	ctl.hub_key({ key = "ArrowUp" })
	check(focused == "learn-lesson-first-design", "Up: back")
	check(ctl.hub_key({ key = "Escape" }) == false, "gallery list: Escape is not taken")
	check(ctl.hub_key({ key = "Delete" }) == false and ctl.hub_key({ key = "z", ctrl = true }) == false
		and ctl.hub_key({ key = " ", shift = true }) == false, "gallery: other keys go on")
	local thumb = all(find(root, "learn-lesson-tokens"), function(nd)
		return nd.kind == "canvas"
	end)[1]
	local tc = rec_canvas()
	thumb.props.draw(tc)
	check(#tc.calls > 0, "each row shows a small drawn picture")

	-- open a lesson: focus goes from the row (gone) to Back
	timers = {}
	click(root, "learn-lesson-select-move")
	check(ctl.screen:peek() == "select-move" and find(root, "learn-lesson") and not find(root, "learn-list"), "a row opens its lesson")
	run_timers()
	check(focused == "learn-back", "the row that had focus is gone: focus is on Back")
	local s = ctl.lesson.session
	check(has_text(root, "Select the card") and has_text(root, "Step 1 of 4"), "the first step")
	local said = select(2, string.gsub(texts(root), "Your designs stay as they are.", ""))
	check(said == 1, "the sample reassurance, once")
	check(not string.find(string.lower(texts(root)), "video", 1, true), "no video wording in a lesson")
	check(has_text(root, "Play demo") and has_text(root, "Replay demo"), "Play demo and Replay demo")
	check(find(root, "learn-done") == nil, "not done yet")
	local stage = find(root, "learn-sample")
	stage.props.on_press({ local_x = 5, local_y = 5 })
	check(s.sample.sel == nil, "a click beside the card selects nothing")
	stage.props.on_press({ local_x = 60 * 4 / 3, local_y = 60 * 4 / 3 })
	check(s.sample.sel == "card" and find(root, "learn-done") ~= nil, "a click on the card selects it: done")
	local sc = rec_canvas()
	all(stage, function(nd)
		return nd.kind == "canvas"
	end)[1].props.draw(sc)
	check(#sc.calls >= 3, "the sample is drawn with its selection")
	check(ctl.hub_key({ key = "PageDown" }) == true and s.step == 2 and has_text(root, "Nudge it"), "PageDown: next step")
	check(ctl.hub_key({ key = "ArrowRight" }) == true and Learn.find(s.sample, "card").x == 50, "Right moves the card on the sample")
	check(ctl.hub_key({ key = "ArrowRight", ctrl = true }) == false and Learn.find(s.sample, "card").x == 50, "Ctrl+Right is not taken")
	check(ctl.hub_key({ key = "PageDown", shift = true }) == false and s.step == 2, "Shift+PageDown is not taken")
	click(root, "learn-act-nudge_left")
	check(Learn.find(s.sample, "card").x == 40, "the Left button moves it back")
	click(root, "learn-undo")
	check(Learn.find(s.sample, "card").x == 50, "Undo on the sample")
	click(root, "learn-redo")
	check(Learn.find(s.sample, "card").x == 40, "Redo on the sample")
	click(root, "learn-next")
	check(s.step == 3 and has_text(root, "In the editor"), "Duplicate shows the editor's Ctrl+D as a hint")
	check(#all(root, function(nd)
		return nd.kind == "Kbd" and nd.props.keys == "Ctrl+D"
	end) == 1, "one Ctrl+D hint")
	check(ctl.hub_key({ key = "d", ctrl = true }) == false and Learn.count(s.sample, function(x)
		return x.kind == "rect"
	end) == 1, "Ctrl+D itself is left to the app")
	click(root, "learn-act-duplicate")
	click(root, "learn-next")
	check(s.step == 4 and find(root, "learn-replay-lesson") and find(root, "learn-finish") and not find(root, "learn-next"), "last step: Replay lesson and All lessons")
	click(root, "learn-undo")
	check(s.done[4] == true and find(root, "learn-done") ~= nil, "Undo the copy: done")
	click(root, "learn-prev")
	check(s.step == 3, "Previous goes back a step")
	ctl.hub_key({ key = "PageUp" })
	check(s.step == 2, "PageUp too")

	-- the demo: Play, Pause, Replay, a stale timer
	check(ctl.lesson.playing:peek() == false and ctl.lesson.frame:peek() == 0, "the demo waits for Play")
	timers = {}
	click(root, "learn-play")
	check(ctl.lesson.playing:peek() == true and #timers == 1 and timers[1].ms == Learn.TICK_MS, "Play starts it")
	run_timers(5)
	check(ctl.lesson.frame:peek() == 5, "five frames on")
	click(root, "learn-play")
	check(ctl.lesson.playing:peek() == false and has_text(root, "Play demo"), "Pause")
	click(root, "learn-play") -- (Play again at once: the paused timer is still queued)
	check(#timers == 2, "the old timer and the new one")
	local queued = timers
	timers = {}
	for _, t in queued do
		t.f()
	end
	check(ctl.lesson.frame:peek() == 6, "one frame on, not two: the old timer does nothing")
	check(has_text(root, "Pause demo"), "Pause demo while it plays")
	run_timers()
	check(ctl.lesson.frame:peek() == Learn.frames() and ctl.lesson.playing:peek() == false, "plays to the end and stops")
	local dc = rec_canvas()
	all(find(root, "learn-demo"), function(nd)
		return nd.kind == "canvas"
	end)[1].props.draw(dc)
	check(#dc.calls > 0, "the demo is drawn here")
	click(root, "learn-replay-demo")
	check(ctl.lesson.frame:peek() == 0 and ctl.lesson.playing:peek() == true, "Replay demo starts over")
	check(ctl.hub_key({ key = "k" }) == true and ctl.lesson.playing:peek() == false, "K pauses")
	check(ctl.hub_key({ key = "Home" }) == true and ctl.lesson.playing:peek() == true and ctl.lesson.frame:peek() == 0, "Home replays")
	run_timers()

	Learn.go(s, 4)
	ctl.lesson.rev:set(ctl.lesson.rev:peek() + 1)
	click(root, "learn-replay-lesson")
	check(s.step == 1 and same(s.sample, Learn.lesson("select-move").sample()) and #s.past == 0, "Replay lesson: step 1, the sample as new")

	-- Escape: back to the list, focus back on that lesson's row
	timers = {}
	click(root, "learn-play")
	check(ctl.hub_key({ key = "Escape", ["repeat"] = true }) == true and ctl.screen:peek() == "select-move", "gallery: a held Escape's repeat does not go back")
	check(ctl.hub_key({ key = "Escape" }) == true and ctl.screen:peek() == "list" and find(root, "learn-list"), "Escape: back to the lessons")
	local frame_then = ctl.lesson == nil and true
	run_timers()
	check(frame_then and focused == "learn-lesson-select-move", "focus is back on the row of the lesson left")
	check(ctl.hub_key({ key = "ArrowDown" }) == true and focused == "learn-lesson-order", "and Down goes on from there")
	click(root, "learn-lesson-tokens")
	click(root, "learn-back")
	check(ctl.screen:peek() == "list", "Back: the lessons")
	click(root, "learn-lesson-select-move")
	find(root, "learn-lesson")
	check(ctl.lesson.session.step == 1 and ctl.lesson.session.sample.sel == nil, "a lesson opened again starts fresh")
	click(root, "learn-back")
end

-- ── the editor sheet's keys ──────────────────────────────────────────────

do
	local on, off = function()
		return true
	end, function()
		return false
	end
	local function g(k, bf)
		return V.guarded(k, bf or off)
	end
	check(g({ key = " ", shift = true }) and g({ key = "Space", shift = true }), "Shift+Space (the editor's preview) is kept")
	check(g({ key = " ", shift = true }, on) and g({ key = "Enter", shift = true }, on), "even with a button focused (Shift+Space is not a press)")
	check(g({ key = "Enter", ctrl = true, cmd = true }), "Ctrl+Enter (play) is kept")
	check(g({ key = "c", ctrl = true, cmd = true }) and g({ key = "z", cmd = true }) and g({ key = "g", ctrl = true }), "Ctrl+C, Ctrl+Z, Ctrl+G are kept")
	check(g({ key = "Delete" }) and g({ key = "Backspace" }) and g({ key = "?" }) and g({ key = "v" }) and g({ key = "ArrowLeft" }), "Delete, ?, tool letters, arrows are kept")
	check(not g({ key = "Tab" }) and not g({ key = "Tab", shift = true }), "Tab and Shift+Tab move focus")
	check(not g({ key = "Enter" }, on) and not g({ key = " " }, on), "Enter and Space press a focused button")
	check(g({ key = "Enter" }, off) and g({ key = " " }, off), "Enter and Space without a focused button are kept (the canvas would act)")
	check(not g({ key = "p", ctrl = true, cmd = true }) and not g({ key = "f", cmd = true }), "Ctrl+P and Ctrl+F reach the editor")
	check(g({ key = "p", cmd = true, shift = true }) and g({ key = "Tab", ctrl = true }), "their Shift forms and Ctrl+Tab are kept")
	check(not g({ key = "x", editing = true }), "a field being edited keeps its keys")
end

-- ── the editor sheet: one per editor, sized to it, focus kept right ─────

do
	-- two editors on ONE source; any read or write of the source fails
	local touched = {}
	local source = setmetatable({}, {
		__index = function(_t, k)
			table.insert(touched, "read " .. tostring(k))
			return nil
		end,
		__newindex = function(_t, k)
			table.insert(touched, "write " .. tostring(k))
		end,
	})
	local ctxA, ctxB = { name = "A" }, { name = "B" }
	local area = { w = 1024, h = 800 }
	local refocus = { A = 0, B = 0 }
	local base = Learn._attached()
	local function make_sheet(ctx, ctl)
		return mount(function()
			return V.sheet({
				editor = ctx,
				L = { panel_solid = "#111", border = "#222" },
				area = function()
					return area
				end,
				focus = function()
					refocus[ctx.name] += 1
				end,
				button_focused = function()
					return false
				end,
				ctl = ctl,
			})
		end)
	end
	local ca, cb = {}, {}
	local A, scA = make_sheet(ctxA, ca)
	local B, scB = make_sheet(ctxB, cb)
	check(Learn._attached() == base + 2 and Learn.sheet(ctxA) ~= Learn.sheet(ctxB), "each editor attaches its own sheet")
	check(Learn.sheet(source) == nil, "nothing is kept by source")
	check(find(A, "learn-sheet") == nil and find(B, "learn-sheet") == nil, "both start closed")
	timers = {}
	focused = nil
	focus_events = false -- (the sheet itself must know where focus went)
	Learn.sheet(ctxA).open() -- (what A's palette row does)
	check(find(A, "learn-sheet") ~= nil and find(B, "learn-sheet") == nil, "opening A leaves B closed")
	run_timers()
	check(focused == "learn-lesson-first-design", "A's sheet puts focus on its first lesson")
	check(ca.hub_key({ key = "ArrowDown" }) == true and focused == "learn-lesson-select-move", "the first Down after that reaches the second lesson")
	focus_events = true

	-- the sheet takes the keys, around its Close button too
	local sheet = find(A, "learn-sheet")
	check(type(sheet.props.on_key) == "function" and find(sheet, "learn-close") ~= nil, "the key handler is on the sheet, which holds Close")
	check(find(A, "learn-hub-editor").props.on_key == nil, "(not on the hub inside it)")
	check(sheet.props.on_key({ key = " ", shift = true }) == true and sheet.props.on_key({ key = "Enter", ctrl = true, cmd = true }) == true
		and sheet.props.on_key({ key = "c", ctrl = true, cmd = true }) == true, "from the sheet: Shift+Space, Ctrl+Enter, Ctrl+C stop there")
	check(sheet.props.on_key({ key = "Tab" }) == false and sheet.props.on_key({ key = "p", ctrl = true, cmd = true }) == false, "Tab and Ctrl+P go on")

	-- sized to the editor
	check(sheet.props.w() == 680 and sheet.props.left() == 172 and sheet.props.top() == 56 and sheet.props.max_h() == 640, "1024x800: 680 wide, centred")
	area = { w = 360, h = 300 }
	check(sheet.props.w() == 344 and sheet.props.left() == 8 and sheet.props.top() == 8 and sheet.props.max_h() == 284, "360x300: 344 wide at 8, 284 high")
	check(sheet.props.left() + sheet.props.w() <= 360 - 8, "Close stays inside a narrow editor")
	check(pill_text(A, "start") == "Start", "narrow: short category labels")
	area = { w = 300, h = 300 }
	click(A, "learn-lesson-select-move")
	find(A, "learn-lesson")
	local s = ca.lesson.session
	local stage = find(A, "learn-sample")
	local k = Learn.layout(300, 300).sample_k
	check(math.abs(k - 260 / 240) < 1e-9 and stage.props.w() == math.floor(240 * k), "the sample is drawn smaller")
	stage.props.on_press({ local_x = 115 * k, local_y = 60 * k })
	check(s.sample.sel == nil, "and hit at the same scale: beside the card stays empty")
	stage.props.on_press({ local_x = 100 * k, local_y = 60 * k })
	check(s.sample.sel == "card", "the card, at its drawn place")
	area = { w = 1024, h = 800 }

	-- B is untouched by all of it; B's Escape does not reach A
	check(not Learn.sheet(ctxB).is_open() and refocus.B == 0, "B still closed, its canvas untouched")
	Learn.sheet(ctxB).close()
	check(Learn.sheet(ctxA).is_open() and refocus.A == 0, "closing B does nothing to A")

	-- close with a demo playing and a focus pending: neither outlives it
	timers = {}
	click(A, "learn-play")
	run_timers(3)
	local fr = ca.lesson.frame:peek()
	ca.focus_later({ focus = function()
		focused = "stale"
	end })
	focused = nil
	click(A, "learn-close")
	check(not Learn.sheet(ctxA).is_open() and refocus.A == 1, "Close: closed, focus back to A's canvas")
	check(find(A, "learn-sheet") == nil, "closed (its hub unmounted)")
	run_timers()
	check(ca.lesson.frame:peek() == fr and focused == nil, "no demo frame and no focus after close")

	-- reopen, Escape from a lesson goes to the list, then closes
	Learn.sheet(ctxA).open()
	find(A, "learn-sheet")
	timers = {}
	run_timers()
	local sk = function(k)
		return find(A, "learn-sheet").props.on_key(k)
	end
	find(A, "learn-lesson-first-design").props.on_focus()
	check(sk({ key = "Enter" }) == true and ca.screen:peek() == "first-design", "Enter on the focused lesson opens it, in the sheet")
	find(A, "learn-lesson")
	check(ca.btn == nil, "(its row is gone: nothing stale to press)")
	find(A, "learn-next").props.on_focus()
	check(sk({ key = " " }) == true and ca.lesson.session.step == 2, "Space presses the focused Next, once")
	check(sk({ key = "Enter", shift = true }) == true and ca.lesson.session.step == 2, "Shift+Enter presses nothing (and stays in the sheet)")
	find(A, "learn-next").props.on_blur()
	check(sk({ key = "Enter" }) == true and ca.lesson.session.step == 2, "nothing focused: Enter presses nothing and stays in the sheet")
	find(A, "learn-close").props.on_focus()
	check(sk({ key = " ", shift = true }) == true and Learn.sheet(ctxA).is_open(), "on Close: Shift+Space stays in the sheet")
	find(A, "learn-close").props.on_blur()
	Learn.go(ca.lesson.session, 1)
	ca.lesson.rev:set(ca.lesson.rev:peek() + 1)
	check(find(A, "learn-sheet").props.on_key({ key = "f" }) == true and Learn.count(ca.lesson.session.sample, function(x)
		return x.kind == "frame"
	end) == 1, "F adds a frame to the sample, not the design")
	check(find(A, "learn-sheet").props.on_key({ key = "Escape" }) == true and ca.screen:peek() == "list" and Learn.sheet(ctxA).is_open(), "Escape: lesson to list first")
	check(find(A, "learn-sheet").props.on_key({ key = "Escape" }) == true and not Learn.sheet(ctxA).is_open() and refocus.A == 2, "Escape again closes, focus to the canvas")

	-- an editor closed: its sheet detaches; a new one attaches again
	teardown(scA)
	check(Learn.sheet(ctxA) == nil and Learn.sheet(ctxB) ~= nil and Learn._attached() == base + 1, "A unmounted: no reference to it is kept, B's stays")
	local A2 = make_sheet(ctxA, {})
	Learn.sheet(ctxA).open()
	check(find(A2, "learn-sheet") ~= nil and not Learn.sheet(ctxB).is_open(), "A again: opens on its own")
	teardown(roots[A2])
	teardown(scB)
	check(Learn._attached() == base, "both gone: nothing attached")
	check(#touched == 0, "the source was never read or written: " .. table.concat(touched, ", "))
end

-- ── the categories and held keys, with the host's Tab order ─────────────
-- The host's Tab stops inside the sheet, in order: buttons and focusable
-- nodes; a tablist is ONE stop, its chosen tab (compose.rs's focus group).
-- A key the sheet does not take goes, for Tab, to the host (focus moves),
-- and otherwise on to the editor behind (recorded as leaked).

local function stops(root)
	local out, inside = {}, {}
	visit(root, function(nd)
		local p = nd.props or {}
		if p.role == "tablist" then
			local pick = nil
			for _, c in ipairs(p) do
				if type(c) == "table" and c.props then
					inside[c.props] = true
					if c.props.selected and c.props.selected() then
						pick = c.props.id
					end
				end
			end
			table.insert(out, pick)
		elseif inside[p] then
			-- (a tab: not a stop of its own)
		elseif p.id and (nd.kind == "button" or p.focusable) then
			table.insert(out, p.id)
		end
	end)
	return out
end
local function focus_to(id)
	local was = focused and by_id[focused]
	local p = by_id[id]
	focused = id
	if was and was ~= p and was.on_blur then
		was.on_blur()
	end
	if p and p.on_focus then
		p.on_focus()
	end
end
local leaked = {}
local function send(root, k)
	local sheet = find(root, "learn-sheet")
	if sheet and sheet.props.on_key(k) then
		return "sheet"
	end
	if sheet and k.key == "Tab" and not (k.ctrl or k.cmd or k.alt) then
		local list = stops(root)
		local i = table.find(list, focused) or 0
		local j = if k.shift then i - 1 else i + 1
		if list[j] then
			focus_to(list[j])
		end
		return "focus"
	end
	table.insert(leaked, k.key)
	return "editor"
end

local function tab_run(w, h, compact)
	local ctx = { name = "T" }
	local refocus = 0
	local ar = { w = w, h = h }
	local c = {}
	local root, sc = mount(function()
		return V.sheet({
			editor = ctx,
			L = {},
			area = function()
				return ar
			end,
			focus = function()
				refocus += 1
			end,
			button_focused = function()
				return false
			end,
			ctl = c,
		})
	end)
	leaked, timers, focused = {}, {}, nil
	Learn.sheet(ctx).open()
	find(root, "learn-sheet")
	run_timers()
	local tag = if compact then "compact: " else "regular: "
	check(Learn.fit(Learn.layout(w, h).inner).compact == compact, tag .. "the layout asked for")
	check(focused == "learn-lesson-first-design", tag .. "starts on the first lesson")
	check(pill_text(root, "start") == (if compact then "Start" else "Getting started"), tag .. "category labels")
	local list = stops(root)
	local cats = 0
	for _, id in list do
		if string.sub(id, 1, 10) == "learn-cat-" then
			cats += 1
		end
	end
	check(cats == 1 and list[1] == "learn-close" and list[2] == "learn-cat-all" and list[3] == "learn-lesson-first-design", tag .. "Tab order: Close, the categories (one stop), the lessons")
	check(send(root, { key = "Tab", shift = true }) == "focus" and focused == "learn-cat-all" and c.tab == 1, tag .. "Shift+Tab from the first lesson: the chosen pill")
	check(send(root, { key = "ArrowRight" }) == "sheet" and focused == "learn-cat-start" and c.category:peek() == "start" and #rows_of(root) == 1, tag .. "Right: the next category, its lessons shown")
	send(root, { key = "ArrowRight" })
	send(root, { key = "ArrowRight" })
	check(c.category:peek() == "systems" and focused == "learn-cat-systems", tag .. "Right twice more: Design systems")
	check(send(root, { key = "ArrowRight" }) == "sheet" and c.category:peek() == "all" and focused == "learn-cat-all", tag .. "Right on the last: the first")
	check(send(root, { key = "ArrowLeft" }) == "sheet" and c.category:peek() == "systems", tag .. "Left on the first: the last")
	check(send(root, { key = "Home" }) == "sheet" and c.category:peek() == "all" and focused == "learn-cat-all", tag .. "Home: the first")
	check(send(root, { key = "End" }) == "sheet" and c.category:peek() == "systems" and focused == "learn-cat-systems", tag .. "End: the last")
	check(send(root, { key = "ArrowRight", ["repeat"] = true }) == "sheet" and c.category:peek() == "all", tag .. "a held arrow goes on along them")
	send(root, { key = "End" })
	check(send(root, { key = "ArrowRight", shift = true }) == "sheet" and send(root, { key = "ArrowLeft", ctrl = true, cmd = true }) == "sheet"
		and c.category:peek() == "systems", tag .. "Shift or Ctrl with an arrow: kept, nothing moves")
	check(send(root, { key = "Enter" }) == "sheet" and send(root, { key = " " }) == "sheet" and c.screen:peek() == "list" and c.category:peek() == "systems", tag .. "Enter or Space on a pill: kept (it is chosen already)")
	check(send(root, { key = " ", shift = true }) == "sheet" and send(root, { key = "Enter", ctrl = true, cmd = true }) == "sheet"
		and send(root, { key = "Delete" }) == "sheet" and send(root, { key = "z", ctrl = true, cmd = true }) == "sheet", tag .. "on a pill: preview, play, Delete, Ctrl+Z stay in the sheet")
	check(#leaked == 0, tag .. "nothing from the pills reached the editor: " .. table.concat(leaked, ","))
	check(send(root, { key = "p", ctrl = true, cmd = true }) == "editor" and send(root, { key = "f", ctrl = true, cmd = true }) == "editor", tag .. "Ctrl+P and Ctrl+F still reach the editor")
	leaked = {}
	check(send(root, { key = "Tab" }) == "focus" and focused == "learn-lesson-tokens" and c.tab == nil, tag .. "Tab: off the categories, to the first lesson shown")
	check(send(root, { key = "ArrowLeft" }) == "sheet" and c.category:peek() == "systems", tag .. "on a lesson: Left moves no category, stays in the sheet")
	check(send(root, { key = "Tab", shift = true }) == "focus" and focused == "learn-cat-systems", tag .. "Shift+Tab: back to the chosen pill (one stop)")
	check(send(root, { key = "Tab", shift = true }) == "focus" and focused == "learn-close" and c.tab == nil, tag .. "Shift+Tab again: Close")
	check(send(root, { key = "ArrowRight" }) == "sheet" and c.category:peek() == "systems", tag .. "on Close: Right is kept, nothing moves")
	check(send(root, { key = "Tab" }) == "focus" and focused == "learn-cat-systems", tag .. "Tab from Close: the chosen pill")
	check(send(root, { key = "ArrowDown" }) == "sheet" and focused == "learn-lesson-tokens", tag .. "Down from a pill: the first lesson")
	-- held Enter: the lesson opens once; the Back that takes focus is not pressed
	check(send(root, { key = "Enter" }) == "sheet" and c.screen:peek() == "tokens", tag .. "Enter opens the lesson")
	find(root, "learn-lesson")
	run_timers()
	check(focused == "learn-back", tag .. "focus on Back")
	local held = true
	for _ = 1, 3 do
		held = held and send(root, { key = "Enter", ["repeat"] = true }) == "sheet"
	end
	check(held and c.screen:peek() == "tokens" and c.lesson.session.step == 1, tag .. "held Enter: stays in the sheet, Back is not pressed")
	find(root, "learn-next")
	focus_to("learn-next")
	check(send(root, { key = " " }) == "sheet" and c.lesson.session.step == 2, tag .. "Space presses Next")
	held = true
	for _ = 1, 3 do
		held = held and send(root, { key = " ", ["repeat"] = true }) == "sheet"
	end
	check(held and c.lesson.session.step == 2, tag .. "held Space: Next once, not again")
	check(send(root, { key = "Escape" }) == "sheet" and c.screen:peek() == "list", tag .. "Escape: the lessons")
	check(send(root, { key = "Escape", ["repeat"] = true }) == "sheet" and Learn.sheet(ctx).is_open(), tag .. "held Escape: the sheet stays open")
	check(send(root, { key = "Escape" }) == "sheet" and not Learn.sheet(ctx).is_open() and refocus == 1, tag .. "Escape again: closed, the canvas has focus")
	check(#leaked == 0, tag .. "nothing reached the editor: " .. table.concat(leaked, ","))
	check(send(root, { key = "ArrowRight" }) == "editor" and send(root, { key = "Enter", ["repeat"] = true }) == "editor", tag .. "closed: arrows and held keys reach the editor as before")
	teardown(sc)
end
tab_run(1024, 800, false)
tab_run(360, 480, true)

do -- a closed editor sheet loads no design system (the editor builds it on load)
	local bare = make_view(ui)
	local ok, err = pcall(function()
		local sh = mount(function()
			return bare.sheet({ editor = {}, L = {} })
		end)
		return find(sh, "learn-sheet-closed")
	end)
	check(ok and err ~= nil, "closed: built without @ds " .. tostring(err))
	check(pcall(function()
		local h = mount(function()
			return bare.hub({ host = "gallery" })
		end)
		find(h, "learn-list")
	end) == false, "drawn: it does need @ds (here, where there is none)")
end

print(`p06_learn_test: {n} checks passed`)
