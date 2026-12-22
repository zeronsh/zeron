--!nonstrict
-- Learn (lane 06, audit 017): short lessons on editor basics and design
-- systems, practised on a sample that lives only in this module's memory.
-- Nothing here reads or writes a person's design, project or prefs: a
-- session owns a private sample (plain tables, no source, no edit), its own
-- undo and redo, and a reset that brings the sample back as it started.
-- Kept free of UI so tests run it under plain luau; tab/p06_learn_view.luau
-- draws it (the gallery's Learn tab and the editor's Help sheet).
--
-- version 2.0.2's Learn section ("Learn the reference editor") lists
-- YouTube videos fetched from the reference editor and opens them in the browser. Here
-- every lesson is local: the demonstrations are animations drawn from the
-- frames below, there is no video player, no network and no external link.

local M = {}

M.CATEGORIES = {
	{ value = "all", label = "All lessons" },
	{ value = "start", label = "Getting started" },
	{ value = "basics", label = "Editor basics" },
	{ value = "systems", label = "Design systems" },
}

M.DEMO_MS = 3000 -- one demonstration, start to end
M.TICK_MS = 100 -- one frame of it
M.HISTORY = 50 -- undo steps kept for a sample

local BLUE, ORANGE, TEAL, CORAL, VIOLET = "#5B6CFF", "#F59E0B", "#14B8A6", "#F97362", "#8B5CF6"
local INK, PAPER, CARD = "#1F2937", "#FFFFFF", "#E5E7EB"
M.COLORS = { blue = BLUE, orange = ORANGE, teal = TEAL, coral = CORAL, violet = VIOLET, ink = INK, paper = PAPER, card = CARD }

-- ── the sample ───────────────────────────────────────────────────────────

local function copy(t: any): any
	if type(t) ~= "table" then
		return t
	end
	local out = {}
	for k, v in t do
		out[k] = copy(v)
	end
	return out
end
M.copy = copy

local function find(sample: any, id: string?): any
	if id == nil then
		return nil
	end
	for _, n in sample.nodes do
		if n.id == id then
			return n
		end
	end
	return nil
end
M.find = find

local function index_of(sample: any, id: string): number?
	for i, n in sample.nodes do
		if n.id == id then
			return i
		end
	end
	return nil
end

local function count(sample: any, pred: (any) -> boolean): number
	local c = 0
	for _, n in sample.nodes do
		if pred(n) then
			c += 1
		end
	end
	return c
end
M.count = count

local function new_id(sample: any, base: string): string
	sample.seq = (sample.seq or 0) + 1
	return `{base}{sample.seq}`
end

local function add(sample: any, n: any): any
	n.id = n.id or new_id(sample, n.kind)
	table.insert(sample.nodes, n)
	return n
end

-- A node's colour as drawn: its token's value when bound, its main
-- component's when it is an instance (an override of its own wins).
function M.fill(sample: any, n: any): string
	if n.token and sample.tokens and sample.tokens[n.token] then
		return sample.tokens[n.token]
	end
	if n.of then
		local main = find(sample, n.of)
		if main then
			return M.fill(sample, main)
		end
	end
	return n.fill or CARD
end

-- A node's label as drawn: an instance shows its main's unless overridden.
function M.label(sample: any, n: any): string?
	if n.over_label then
		return n.over_label
	end
	if n.of then
		local main = find(sample, n.of)
		if main then
			return main.label
		end
	end
	return n.label
end

function M.radius(sample: any, n: any): number
	if n.of then
		local main = find(sample, n.of)
		if main then
			return main.radius or 0
		end
	end
	return n.radius or 0
end

-- ── lessons ──────────────────────────────────────────────────────────────
-- A lesson: id, category, title, summary, minutes, sample() (a fresh
-- sample), steps and a demonstration (frame(t) for t in 0..1, a list of
-- shapes in a 240x140 box). A step: title, body, actions (each id, label,
-- keys: a plain key the Learn view takes while it has focus, or nil; hint:
-- the editor's own shortcut, shown, never taken here) and done(sample, s).

local function board(nodes: { any }, tokens: any?): any
	return { nodes = nodes, sel = nil, seq = #nodes, tokens = tokens or {} }
end

local function lerp(a: number, b: number, t: number): number
	return a + (b - a) * math.clamp(t, 0, 1)
end

local function phase(t: number, a: number, b: number): number
	return math.clamp((t - a) / (b - a), 0, 1)
end

local ACT = {}

-- Getting started -----------------------------------------------------------

ACT.add_frame = function(sample: any)
	local n = add(sample, { kind = "frame", x = 20, y = 14, w = 200, h = 112, fill = PAPER, label = "Frame" })
	sample.sel = n.id
end
ACT.add_rect = function(sample: any)
	local parent = find(sample, sample.sel)
	local inside = parent and parent.kind == "frame"
	local n = add(sample, {
		kind = "rect", x = if inside then parent.x + 16 else 30, y = if inside then parent.y + 16 else 30,
		w = 72, h = 48, fill = BLUE, radius = 6, parent = if inside then parent.id else nil,
	})
	sample.sel = n.id
end
ACT.add_text = function(sample: any)
	local frame
	for _, n in sample.nodes do
		if n.kind == "frame" then
			frame = n
		end
	end
	local n = add(sample, {
		kind = "text", x = if frame then frame.x + 104 else 120, y = if frame then frame.y + 30 else 40,
		w = 80, h = 20, label = "Hello", fill = INK, parent = frame and frame.id,
	})
	sample.sel = n.id
end

-- Editor basics -------------------------------------------------------------

ACT.select = function(sample: any)
	sample.sel = "card"
end
-- (Moving or copying with nothing selected takes the card, as if picked.)
local function picked(sample: any, fallback: string): any
	local n = find(sample, sample.sel) or find(sample, fallback)
	if n then
		sample.sel = n.id
	end
	return n
end
local function nudge(dx: number)
	return function(sample: any)
		local n = picked(sample, "card")
		if n then
			n.x = math.clamp(n.x + dx, 0, M.DEMO_W - n.w)
		end
	end
end
ACT.nudge_left = nudge(-10)
ACT.nudge_right = nudge(10)
ACT.duplicate = function(sample: any)
	local n = picked(sample, "card")
	if not n then
		return
	end
	local d = copy(n)
	d.id = nil
	d.x += 16
	d.y += 16
	d.label = (n.label or "Layer") .. " copy"
	d = add(sample, d)
	sample.sel = d.id
end
ACT.select_blue = function(sample: any)
	sample.sel = "a"
end
ACT.front = function(sample: any)
	local n = picked(sample, "a")
	local i = n and index_of(sample, n.id)
	if i then
		table.insert(sample.nodes, table.remove(sample.nodes, i))
	end
end
ACT.group = function(sample: any)
	if find(sample, "g") then
		return
	end
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, n in sample.nodes do
		if n.kind == "rect" then
			x0, y0 = math.min(x0, n.x), math.min(y0, n.y)
			x1, y1 = math.max(x1, n.x + n.w), math.max(y1, n.y + n.h)
			n.parent = "g"
		end
	end
	add(sample, { id = "g", kind = "group", x = x0, y = y0, w = x1 - x0, h = y1 - y0, label = "Group" })
	sample.sel = "g"
end

-- Design systems ------------------------------------------------------------

ACT.bind = function(sample: any)
	for _, n in sample.nodes do
		if n.kind == "button" then
			n.token = "brand"
		end
	end
end
local function brand(color: string)
	return function(sample: any)
		sample.tokens.brand = color
	end
end
ACT.brand_teal = brand(TEAL)
ACT.brand_coral = brand(CORAL)
ACT.brand_violet = brand(VIOLET)
ACT.detach = function(sample: any)
	local n = find(sample, "b2")
	if n and n.token then
		n.fill = M.fill(sample, n)
		n.token = nil
	end
end
ACT.component = function(sample: any)
	local n = find(sample, "card")
	if n then
		n.main = true
		n.label = "Card"
		sample.sel = n.id
	end
end
ACT.instance = function(sample: any)
	local main = find(sample, "card")
	if not (main and main.main) then
		return
	end
	local k = count(sample, function(x)
		return x.of ~= nil
	end)
	if k >= 2 then
		return
	end
	local n = add(sample, { kind = "card", of = "card", x = main.x + (k + 1) * 76, y = main.y, w = main.w, h = main.h })
	sample.sel = n.id
end
ACT.main_round = function(sample: any)
	local main = find(sample, "card")
	if main then
		main.radius = if (main.radius or 0) >= 12 then 2 else 14
	end
end
ACT.main_color = function(sample: any)
	local main = find(sample, "card")
	if main then
		main.fill = if main.fill == TEAL then CORAL else TEAL
	end
end
ACT.override = function(sample: any)
	for _, n in sample.nodes do
		if n.of then
			n.over_label = "Sale"
			sample.sel = n.id
			return
		end
	end
end
M.ACT = ACT

local function frame_of(sample: any): any
	for _, n in sample.nodes do
		if n.kind == "frame" then
			return n
		end
	end
	return nil
end

M.LESSONS = {
	{
		id = "first-design",
		category = "start",
		title = "Your first design",
		summary = "Add a frame, a shape inside it and some text.",
		minutes = 2,
		sample = function()
			return board({})
		end,
		steps = {
			{
				title = "Add a frame",
				body = "A frame holds a screen, a card or a section. In the editor it is the F tool.",
				actions = { { id = "add_frame", label = "Add frame", keys = "F" } },
				done = function(s)
					return frame_of(s) ~= nil
				end,
			},
			{
				title = "Add a shape inside it",
				body = "With the frame selected, a new rectangle goes inside it. In the editor it is the R tool.",
				actions = { { id = "add_rect", label = "Add rectangle", keys = "R" } },
				done = function(s)
					return count(s, function(n)
						return n.kind == "rect" and n.parent ~= nil
					end) > 0
				end,
			},
			{
				title = "Add some text",
				body = "Text is a layer too: click to place it, then type. In the editor it is the T tool.",
				actions = { { id = "add_text", label = "Add text", keys = "T" } },
				done = function(s)
					return count(s, function(n)
						return n.kind == "text"
					end) > 0
				end,
			},
		},
		frame = function(t: number): { any }
			local g = phase(t, 0.05, 0.45)
			local out = {
				{ kind = "rect", x = 30, y = 18, w = lerp(0, 180, g), h = lerp(0, 104, g), fill = PAPER, stroke = BLUE },
				{ kind = "cursor", x = 30 + lerp(0, 180, g), y = 18 + lerp(0, 104, g) },
			}
			if t >= 0.5 then
				table.insert(out, { kind = "rect", x = 46, y = 34, w = lerp(0, 64, phase(t, 0.5, 0.7)), h = 44, fill = BLUE, radius = 6 })
			end
			if t >= 0.75 then
				table.insert(out, { kind = "text", x = 126, y = 50, label = string.sub("Hello", 1, math.ceil(5 * phase(t, 0.75, 0.95))), fill = INK })
			end
			return out
		end,
	},
	{
		id = "select-move",
		category = "basics",
		title = "Select, move and duplicate",
		summary = "Pick a layer, nudge it, copy it and undo the copy.",
		minutes = 2,
		sample = function()
			return board({
				{ id = "screen", kind = "frame", x = 20, y = 14, w = 200, h = 112, fill = PAPER, label = "Screen" },
				{ id = "card", kind = "rect", x = 40, y = 40, w = 70, h = 50, fill = BLUE, radius = 8, label = "Card", parent = "screen" },
			})
		end,
		steps = {
			{
				title = "Select the card",
				body = "Click a layer to select it. Shift-click adds to the selection.",
				actions = { { id = "select", label = "Select card" } },
				done = function(s)
					return s.sel == "card"
				end,
			},
			{
				title = "Nudge it",
				body = "Arrow keys move a selection by 1 px in the editor, by 10 with Shift. Here each press moves it 10.",
				actions = { { id = "nudge_left", label = "Left", keys = "ArrowLeft" }, { id = "nudge_right", label = "Right", keys = "ArrowRight" } },
				done = function(s)
					local n = find(s, "card")
					return n ~= nil and n.x ~= 40
				end,
			},
			{
				title = "Duplicate it",
				body = "A copy lands next to the original and becomes the selection.",
				actions = { { id = "duplicate", label = "Duplicate", hint = "Ctrl+D" } },
				done = function(s)
					return count(s, function(n)
						return n.kind == "rect"
					end) >= 2
				end,
			},
			{
				title = "Undo the copy",
				body = "Every change can be undone, one step at a time. Use Undo under the sample.",
				actions = {},
				hint = "Ctrl+Z",
				done = function(s, session)
					return session ~= nil and session.undid == true and count(s, function(n)
						return n.kind == "rect"
					end) == 1
				end,
			},
		},
		frame = function(t: number): { any }
			local x = lerp(50, 110, phase(t, 0.25, 0.55))
			local out = {
				{ kind = "rect", x = 20, y = 14, w = 200, h = 112, fill = PAPER },
				{ kind = "rect", x = x, y = 40, w = 60, h = 44, fill = BLUE, radius = 8 },
			}
			if t >= 0.15 then
				table.insert(out, { kind = "select", x = x, y = 40, w = 60, h = 44 })
			end
			if t >= 0.65 then
				table.insert(out, { kind = "rect", x = x + 14, y = 54, w = 60, h = 44, fill = BLUE, radius = 8, opacity = phase(t, 0.65, 0.8) })
				table.insert(out, { kind = "select", x = x + 14, y = 54, w = 60, h = 44 })
			end
			table.insert(out, { kind = "cursor", x = x + 30, y = 62 })
			return out
		end,
	},
	{
		id = "order",
		category = "basics",
		title = "Layers and order",
		summary = "Bring a layer to the front and group two layers.",
		minutes = 2,
		sample = function()
			return board({
				{ id = "a", kind = "rect", x = 60, y = 30, w = 70, h = 70, fill = BLUE, radius = 6, label = "Blue" },
				{ id = "b", kind = "rect", x = 100, y = 50, w = 70, h = 70, fill = ORANGE, radius = 6, label = "Orange" },
			})
		end,
		steps = {
			{
				title = "Select the blue square",
				body = "Layers lower in the list are drawn first: blue is under orange.",
				actions = { { id = "select_blue", label = "Select blue" } },
				done = function(s)
					return s.sel == "a"
				end,
			},
			{
				title = "Bring it to the front",
				body = "] brings a layer to the front, [ sends it to the back.",
				actions = { { id = "front", label = "Bring to front", keys = "]" } },
				done = function(s)
					return s.nodes[#s.nodes].id == "a"
				end,
			},
			{
				title = "Group both",
				body = "A group moves and hides as one layer, and keeps its layers' order.",
				actions = { { id = "group", label = "Group", hint = "Ctrl+G" } },
				done = function(s)
					return find(s, "g") ~= nil
				end,
			},
		},
		frame = function(t: number): { any }
			local swapped = t >= 0.45
			local a = { kind = "rect", x = 60, y = 30, w = 70, h = 70, fill = BLUE, radius = 6 }
			local b = { kind = "rect", x = 100, y = 50, w = 70, h = 70, fill = ORANGE, radius = 6 }
			local out = if swapped then { b, a } else { a, b }
			if t >= 0.2 and t < 0.75 then
				table.insert(out, { kind = "select", x = 60, y = 30, w = 70, h = 70 })
			end
			if t >= 0.75 then
				table.insert(out, { kind = "select", x = 60, y = 30, w = 110, h = 90 })
				table.insert(out, { kind = "text", x = 60, y = 22, label = "Group", fill = BLUE, size = 9 })
			end
			return out
		end,
	},
	{
		id = "tokens",
		category = "systems",
		title = "Colour tokens",
		summary = "Bind two buttons to one colour, change it once, detach one.",
		minutes = 3,
		sample = function()
			return board({
				{ id = "b1", kind = "button", x = 30, y = 50, w = 84, h = 32, fill = BLUE, radius = 8, label = "Buy" },
				{ id = "b2", kind = "button", x = 126, y = 50, w = 84, h = 32, fill = BLUE, radius = 8, label = "Save" },
			}, { brand = BLUE })
		end,
		steps = {
			{
				title = "Bind both to Brand",
				body = "A token names a value. Layers bound to it follow it instead of keeping their own colour.",
				actions = { { id = "bind", label = "Bind to Brand" } },
				done = function(s)
					return count(s, function(n)
						return n.token == "brand"
					end) == 2
				end,
			},
			{
				title = "Change Brand",
				body = "Change the token once: every bound layer changes with it.",
				actions = {
					{ id = "brand_teal", label = "Teal", swatch = TEAL },
					{ id = "brand_coral", label = "Coral", swatch = CORAL },
					{ id = "brand_violet", label = "Violet", swatch = VIOLET },
				},
				done = function(s)
					return s.tokens.brand ~= BLUE
				end,
			},
			{
				title = "Detach one",
				body = "A detached layer keeps the colour it had and stops following. Change Brand again to see it.",
				actions = {
					{ id = "detach", label = "Detach Save" },
					{ id = "brand_teal", label = "Teal", swatch = TEAL },
					{ id = "brand_coral", label = "Coral", swatch = CORAL },
					{ id = "brand_violet", label = "Violet", swatch = VIOLET },
				},
				done = function(s)
					local a, b = find(s, "b1"), find(s, "b2")
					return a ~= nil and b ~= nil and a.token == "brand" and b.token == nil
				end,
			},
		},
		frame = function(t: number): { any }
			local c = if t < 0.5 then BLUE else TEAL
			local out = {
				{ kind = "rect", x = 30, y = 56, w = 84, h = 30, fill = c, radius = 8 },
				{ kind = "rect", x = 126, y = 56, w = 84, h = 30, fill = c, radius = 8 },
				{ kind = "ellipse", x = 30, y = 18, w = 22, h = 22, fill = c },
				{ kind = "text", x = 58, y = 30, label = "Brand", fill = INK, size = 10 },
			}
			if t >= 0.4 and t < 0.6 then
				table.insert(out, { kind = "select", x = 28, y = 16, w = 26, h = 26 })
			end
			return out
		end,
	},
	{
		id = "components",
		category = "systems",
		title = "Components and instances",
		summary = "Make a component, place instances, edit the main, override one.",
		minutes = 3,
		sample = function()
			return board({
				{ id = "card", kind = "card", x = 14, y = 34, w = 64, h = 72, fill = BLUE, radius = 4, label = "Card" },
			})
		end,
		steps = {
			{
				title = "Make a component",
				body = "A component is a main layer you reuse. Its copies are instances.",
				actions = { { id = "component", label = "Create component", hint = "Ctrl+Alt+K" } },
				done = function(s)
					local n = find(s, "card")
					return n ~= nil and n.main == true
				end,
			},
			{
				title = "Place two instances",
				body = "Instances look like the main and follow it.",
				actions = { { id = "instance", label = "Add instance" } },
				done = function(s)
					return count(s, function(n)
						return n.of ~= nil
					end) >= 2
				end,
			},
			{
				title = "Edit the main",
				body = "Round its corners or change its colour: every instance follows.",
				actions = { { id = "main_round", label = "Round corners" }, { id = "main_color", label = "Change colour" } },
				done = function(s)
					local n = find(s, "card")
					return n ~= nil and ((n.radius or 0) ~= 4 or n.fill ~= BLUE)
				end,
			},
			{
				title = "Override one",
				body = "An instance can change its own text and keep following the rest. Edit the main again to see it.",
				actions = { { id = "override", label = "Relabel an instance" }, { id = "main_color", label = "Change colour" } },
				done = function(s)
					return count(s, function(n)
						return n.over_label ~= nil
					end) > 0
				end,
			},
		},
		frame = function(t: number): { any }
			local c = if t < 0.6 then BLUE else TEAL
			local r = if t < 0.6 then 4 else 12
			local out = { { kind = "rect", x = 14, y = 34, w = 64, h = 72, fill = c, radius = r, stroke = VIOLET } }
			for i = 1, 2 do
				if t >= 0.15 * i then
					table.insert(out, { kind = "rect", x = 14 + i * 76, y = 34, w = 64, h = 72, fill = c, radius = r, opacity = phase(t, 0.15 * i, 0.15 * i + 0.1) })
				end
			end
			if t >= 0.5 and t < 0.7 then
				table.insert(out, { kind = "select", x = 14, y = 34, w = 64, h = 72 })
			end
			return out
		end,
	},
}

local by_id = {}
for _, l in M.LESSONS do
	by_id[l.id] = l
end

function M.lesson(id: string): any
	return by_id[id]
end

function M.filter(category: string?): { any }
	local out = {}
	for _, l in M.LESSONS do
		if category == nil or category == "all" or l.category == category then
			table.insert(out, l)
		end
	end
	return out
end

function M.category_label(value: string): string
	for _, c in M.CATEGORIES do
		if c.value == value then
			return c.label
		end
	end
	return value
end

-- ── a session ────────────────────────────────────────────────────────────

function M.session(id: string): any
	local l = by_id[id]
	assert(l, `no lesson {id}`)
	return { lesson = l, step = 1, sample = l.sample(), past = {}, future = {}, done = {}, undid = false }
end

local function check_done(s: any)
	local st = s.lesson.steps[s.step]
	if st and st.done(s.sample, s) then
		s.done[s.step] = true
	end
end

function M.step(s: any): any
	return s.lesson.steps[s.step]
end

-- The step's action with this id (an action of another step is refused).
function M.action(s: any, id: string): any
	local st = M.step(s)
	for _, a in (st and st.actions or {}) do
		if a.id == id then
			return a
		end
	end
	return nil
end

-- Applies one of the step's actions to the sample. False when the step has
-- no such action or it changed nothing.
function M.act(s: any, id: string): boolean
	if not M.action(s, id) or not ACT[id] then
		return false
	end
	local before = copy(s.sample)
	ACT[id](s.sample)
	local function same(a, b): boolean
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
	if same(before, s.sample) then
		return false
	end
	table.insert(s.past, before)
	if #s.past > M.HISTORY then
		table.remove(s.past, 1)
	end
	s.future = {}
	check_done(s)
	return true
end

-- A click on the sample: selects what is under (x, y), topmost first, when
-- the step teaches selecting (its action is a select one); otherwise false.
function M.pick(s: any, x: number, y: number): boolean
	for i = #s.sample.nodes, 1, -1 do
		local n = s.sample.nodes[i]
		if x >= n.x and x <= n.x + n.w and y >= n.y and y <= n.y + n.h then
			if n.kind == "group" or n.kind == "frame" then
				continue -- (the frame behind and a group's outline are not picked)
			end
			if n.id == "card" and M.action(s, "select") then
				return M.act(s, "select")
			elseif n.id == "a" and M.action(s, "select_blue") then
				return M.act(s, "select_blue")
			end
			return false -- the topmost layer here is not the one asked for
		end
	end
	return false
end

function M.undo(s: any): boolean
	local prev = table.remove(s.past)
	if not prev then
		return false
	end
	table.insert(s.future, s.sample)
	s.sample = prev
	s.undid = true
	check_done(s)
	return true
end

function M.redo(s: any): boolean
	local nxt = table.remove(s.future)
	if not nxt then
		return false
	end
	table.insert(s.past, s.sample)
	s.sample = nxt
	check_done(s)
	return true
end

-- The lesson from its first step on a fresh sample (Replay lesson).
function M.reset(s: any)
	s.sample = s.lesson.sample()
	s.past, s.future, s.done = {}, {}, {}
	s.step = 1
	s.undid = false
end

function M.go(s: any, i: number): boolean
	local n = #s.lesson.steps
	i = math.clamp(i, 1, n)
	if i == s.step then
		return false
	end
	s.step = i
	check_done(s)
	return true
end

function M.next(s: any): boolean
	return M.go(s, s.step + 1)
end

function M.prev(s: any): boolean
	return M.go(s, s.step - 1)
end

function M.last(s: any): boolean
	return s.step == #s.lesson.steps
end

function M.finished(s: any): boolean
	for i = 1, #s.lesson.steps do
		if not s.done[i] then
			return false
		end
	end
	return true
end

-- The step action a plain key stands for while the Learn view has focus.
-- Keys with Ctrl, Alt or Cmd are never taken: the app and the editor keep
-- theirs (Ctrl+D, Ctrl+Z and the rest are shown as hints only).
function M.key_action(s: any, k: any): string?
	if k.cmd or k.ctrl or k.alt or k.editing then
		return nil
	end
	local st = M.step(s)
	for _, a in (st and st.actions or {}) do
		if a.keys and (k.key == a.keys or string.upper(k.key or "") == a.keys) then
			return a.id
		end
	end
	return nil
end

-- ── the demonstration ────────────────────────────────────────────────────

M.DEMO_W, M.DEMO_H = 240, 140

function M.frames(): number
	return math.floor(M.DEMO_MS / M.TICK_MS)
end

-- The shapes at frame f (0..frames()) of a lesson's demonstration.
function M.demo(id: string, f: number): { any }
	local l = by_id[id]
	if not l or not l.frame then
		return {}
	end
	return l.frame(math.clamp(f / M.frames(), 0, 1))
end

-- ── each editor's Learn sheet ────────────────────────────────────────────
-- A sheet attaches a handle ({ is_open, open, close }) to its own editor:
-- the shell's ext_ctx, one per mounted editor even when two editors show the
-- same source. The palette row and Escape reach that editor's handle only.
-- Weak keys, and the sheet detaches as it unmounts: nothing keeps a closed
-- editor alive.

local sheets = setmetatable({}, { __mode = "k" })

function M.attach(editor: any, handle: any): () -> ()
	sheets[editor] = handle
	return function()
		if sheets[editor] == handle then
			sheets[editor] = nil
		end
	end
end

function M.sheet(editor: any): any
	return if editor ~= nil then sheets[editor] else nil
end

function M._attached(): number
	local c = 0
	for _ in sheets do
		c += 1
	end
	return c
end

-- ── fitting the sheet and the sample to the room there is ────────────────
-- layout(w, h): the editor sheet in an editor of that size: its width (at
-- most 680, 8 from each side), left, top, most height (the body scrolls),
-- padding, and fit() of its body.

M.SHEET_W = 680
M.MARGIN = 8

-- What fits in `inner` px of content (the gallery's column, the sheet's
-- body): the sample's scale (drawn and hit with it), the demo's, compact
-- (short category labels) and stack (the demo goes under the sample).
function M.fit(inner: number): any
	inner = math.max(0, inner or 0)
	local sample_k = math.clamp(inner / M.DEMO_W, 0.5, 4 / 3)
	local stack = inner < M.DEMO_W * sample_k + 16 + M.DEMO_W
	return {
		inner = inner,
		sample_k = sample_k,
		demo_k = if stack then math.clamp(inner / M.DEMO_W, 0.5, 1) else 1,
		stack = stack,
		compact = inner < 480,
	}
end

function M.layout(w: number, h: number?): any
	w = math.max(0, w or 0)
	local hh = h or math.huge
	local sheet_w = math.clamp(w - 2 * M.MARGIN, 0, M.SHEET_W)
	local pad = if sheet_w < 520 then 12 else 20
	local top = if hh < 480 then M.MARGIN else 56
	local out = M.fit(math.max(0, sheet_w - 2 * pad))
	out.sheet_w = sheet_w
	out.left = math.max(M.MARGIN, math.floor((w - sheet_w) / 2))
	out.top = top
	out.max_h = if hh == math.huge then math.huge else math.max(0, math.min(640, hh - top - M.MARGIN))
	out.pad = pad
	return out
end

M.SHORT = { all = "All", start = "Start", basics = "Basics", systems = "Systems" }

return M
