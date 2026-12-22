--!nonstrict
-- Design Lab: what a comment points at. Pure functions over the Canvas
-- index (model.luau's `{ by, kids }`, each node `{ id, it, bounds }`), used
-- by pin_tool.luau for hover, click and zone comments:
--
--   pick(ix, x, y, o)        the layer a click at Canvas point (x, y) means:
--                            a meaningful ancestor (a button, not its label
--                            glyph), the deepest layer with `o.deep` (Alt)
--   zone(ix, rect, o)        a dragged rectangle: its Screen, the rectangle
--                            in that Screen's units and the layers inside
--   snapshot_point/_zone     everything an agent needs about the target,
--                            taken at the moment of the click or the drag
--   text(snap)               that snapshot as readable lines, at most
--                            M.MAX_TEXT bytes of valid UTF-8
--   badge(n)                 the compact type and name shown on hover
--
-- Coordinates in snapshots are frame-local: design units from the top
-- left of the target's Screen (the root frame), as comments store them.

local M = {}

M.MAX_TEXT = 2200
-- How many layers a zone lists, and how far a walk goes on large boards.
M.ZONE_LIST = 12
M.WALK_LIMIT = 6000

-- ── small helpers ────────────────────────────────────────────────────────

local function round1(v: number): number
	return math.floor(v * 10 + 0.5) / 10
end

local function fmt(v: number): string
	local r = round1(v)
	if r == math.floor(r) then
		return tostring(math.floor(r))
	end
	return tostring(r)
end

-- Upright Canvas-box hit test (model.luau's `inside` is passed in by the
-- shell for turned layers; tests use this one).
local function box_inside(n: any, x: number, y: number): boolean
	local b = n.bounds
	return b ~= nil and x >= b[1] and y >= b[2] and x <= b[1] + b[3] and y <= b[2] + b[4]
end

local function shown(n: any): boolean
	return n ~= nil and n.it ~= nil and not n.it.lock and not n.it.hidden
end

local function has_area(n: any): boolean
	local b = n.bounds
	return b ~= nil and b[3] >= 1 and b[4] >= 1
end

-- Replace every byte that is not part of a valid UTF-8 sequence with "?".
function M.valid_utf8(s: string): string
	local out = s
	for _ = 1, #s do
		local ok, bad = utf8.len(out)
		if ok then
			return out
		end
		out = string.sub(out, 1, bad - 1) .. "?" .. string.sub(out, bad + 1)
	end
	return out
end

-- At most `max` bytes, cut on a character boundary.
function M.clip_bytes(s: string, max: number): string
	if #s <= max then
		return s
	end
	local cut = string.sub(s, 1, max)
	while #cut > 0 and not utf8.len(cut) do
		cut = string.sub(cut, 1, -2)
	end
	return cut
end

-- One line of user content: whitespace folded, quotes kept readable, short.
local function snippet(s: any, max: number?): string?
	if type(s) ~= "string" then
		return nil
	end
	local one = string.gsub(string.gsub(M.valid_utf8(s), "%s+", " "), "^ ", "")
	one = string.gsub(one, " $", "")
	if one == "" then
		return nil
	end
	local limit = max or 80
	if utf8.len(one) and (utf8.len(one) :: number) > limit then
		one = string.sub(one, 1, (utf8.offset(one, limit + 1) or (#one + 1)) - 1) .. "…"
	end
	return one
end
M.snippet = snippet

-- ── what a layer is ──────────────────────────────────────────────────────

-- Names that say "this is one control", matched on the lowercased name.
local CONTROL_WORDS = {
	{ "button", "Button" },
	{ "btn", "Button" },
	{ "cta", "Button" },
	{ "link", "Link" },
	{ "tab", "Tab" },
	{ "chip", "Chip" },
	{ "pill", "Chip" },
	{ "badge", "Badge" },
	{ "tag", "Tag" },
	{ "toggle", "Toggle" },
	{ "switch", "Toggle" },
	{ "checkbox", "Checkbox" },
	{ "radio", "Radio" },
	{ "input", "Input" },
	{ "field", "Input" },
	{ "search", "Search" },
	{ "select", "Select" },
	{ "dropdown", "Select" },
	{ "menu", "Menu item" },
	{ "avatar", "Avatar" },
	{ "icon button", "Button" },
}

local function word_kind(name: any): string?
	if type(name) ~= "string" then
		return nil
	end
	local low = string.lower(name)
	-- The last control word wins: names end in their head noun ("Search
	-- field" is an input, "menu-btn" a button, "Icon button" a button).
	local best, best_at = nil, 0
	for _, w in CONTROL_WORDS do
		-- (a whole word or a camelCase part: "Button/Primary", "menu-btn",
		-- "tabBar", "searchButton"; not "table" for "tab" or "stage" for "tag")
		local word = w[1]
		local s = string.find(low, word, 1, true)
		while s do
			local before = if s > 1 then string.sub(low, s - 1, s - 1) else " "
			local after = string.sub(low, s + #word, s + #word)
			local after2 = string.sub(low, s + #word + 1, s + #word + 1)
			local starts = not string.match(before, "%a") or string.match(string.sub(name, s, s), "%u") ~= nil
			local ends = after == ""
				or not string.match(after, "%l")
				or string.match(string.sub(name, s + #word, s + #word), "%u") ~= nil
				or (after == "s" and not string.match(after2, "%l")) -- (plurals: "Tabs")
			if starts and ends and s >= best_at then
				best, best_at = w[2], s
			end
			s = string.find(low, word, s + 1, true)
		end
	end
	return best
end
M.word_kind = word_kind

local BASE_TYPES = {
	text = "Text",
	icon = "Icon",
	image = "Image",
	rectangle = "Rectangle",
	ellipse = "Ellipse",
	path = "Path",
	line = "Line",
	polygon = "Polygon",
	frame = "Frame",
	group = "Group",
	instance = "Instance",
}

local function size_of(n: any): (number, number)
	local b = n.bounds or { 0, 0, 0, 0 }
	return b[3], b[4]
end

local function visible_paint(it: any): boolean
	if type(it.fill) == "table" and #it.fill > 0 then
		return true
	end
	return type(it.stroke) == "table" and it.stroke.fill ~= nil
end

local function kid_count(ix: any, id: string): number
	return #(ix.kids[id] or {})
end

-- Whether a layer's name only repeats the words it shows ("See the menu"
-- on the frame around that label): such a name says nothing about what the
-- layer is, so its words ("menu") are not read as a control's.
function M.name_is_label(ix: any, n: any): boolean
	local name = snippet(n.it.name, 200)
	if not name then
		return false
	end
	local label = M.label_text(ix, n)
	return label ~= nil and string.lower(name) == string.lower(label)
end

-- The control word of a layer's own name, nil for glyphs (a text's name is
-- usually its words, an icon's its glyph) and names that repeat the label.
function M.named_kind(ix: any, n: any): string?
	local it = n.it
	if it.t == "text" or it.t == "icon" or it.t == "path" or it.t == "line" or it.t == "polygon" then
		return nil
	end
	if M.name_is_label(ix, n) then
		return nil
	end
	return word_kind(it.name)
end

-- Why a layer counts as one meaningful thing to comment on (nil: it doesn't).
function M.control_kind(ix: any, n: any): string?
	local it = n.it
	local w, h = size_of(n)
	-- (Glyphs are controls only as instances or with interactions.)
	local named = M.named_kind(ix, n)
	if it.comp then
		return named or "Component"
	end
	if it.inst or it.t == "instance" then
		if h <= 240 and w <= 800 then
			return named or "Instance"
		end
	end
	if type(it.ia) == "table" and #it.ia > 0 and h <= 400 and w <= 800 then
		return named or "Interactive"
	end
	if named and h <= 160 and w <= 640 then
		return named
	end
	-- A small painted frame around a few children: a button drawn by hand.
	if (it.t == "frame" or it.t == "group" or it.t == nil) and visible_paint(it) and h <= 96 and w <= 480 then
		local k = kid_count(ix, n.id)
		if k >= 1 and k <= 4 then
			return "Button"
		end
	end
	return nil
end

-- The compact type a badge or a snapshot shows.
function M.kind(ix: any, n: any): string
	local it = n.it
	local c = M.control_kind(ix, n)
	if c and c ~= "Instance" and c ~= "Component" and c ~= "Interactive" then
		return c
	end
	if it.comp then
		return "Component"
	end
	if it.inst or it.t == "instance" then
		return "Instance"
	end
	if it.t == "frame" and (it.lay == "vertical" or it.lay == "horizontal") then
		return "Auto layout"
	end
	return BASE_TYPES[it.t or "frame"] or (if type(it.t) == "string" then it.t else "Layer")
end

-- The first text inside a layer (depth-first, a few levels), its label.
function M.label_text(ix: any, n: any, depth: number?): string?
	if n.it.text and type(n.it.text.s) == "string" then
		return snippet(n.it.text.s, 60)
	end
	if (depth or 0) >= 4 then
		return nil
	end
	for _, id in ix.kids[n.id] or {} do
		local k = ix.by[id]
		if shown(k) then
			local s = M.label_text(ix, k, (depth or 0) + 1)
			if s then
				return s
			end
		end
	end
	return nil
end

-- Names an editor gives by default say nothing ("Frame 12", "Text").
local function generic_name(name: any): boolean
	if type(name) ~= "string" or name == "" then
		return true
	end
	local low = string.lower(name)
	local base = string.match(low, "^(%a+)%s*%d*$")
	return base ~= nil
		and (BASE_TYPES[base] ~= nil or base == "button" or base == "container" or base == "layer" or base == "vector")
end

-- What to call a layer: its label for a control with a generic name, its
-- name, its text, then its id.
function M.name(ix: any, n: any): string
	local it = n.it
	local label = M.label_text(ix, n)
	if generic_name(it.name) and label then
		return label
	end
	return snippet(it.name, 60) or label or n.id
end

-- `{ kind, name }` for the hover badge.
function M.badge(ix: any, n: any): any
	return { kind = M.kind(ix, n), name = M.name(ix, n) }
end

-- ── picking ──────────────────────────────────────────────────────────────

-- Every visible, unlocked layer under (x, y), Screen first, the topmost
-- sibling at each depth, into Instances too.
function M.stack(ix: any, x: number, y: number, inside: any?): { any }
	local hit = inside or box_inside
	local out = {}
	local parent = ""
	if type(ix) ~= "table" or type(ix.kids) ~= "table" or type(ix.by) ~= "table" then
		return out
	end
	while true do
		local best = nil
		for _, id in ix.kids[parent] or {} do
			local n = ix.by[id]
			if shown(n) and hit(n, x, y) then
				best = n
			end
		end
		if not best then
			return out
		end
		table.insert(out, best)
		parent = best.id
	end
end

-- Whether `outer` is a small control holding `inner` and nothing else but
-- glyphs (an icon beside the label): a row of buttons is not one button.
function M.wraps_alone(ix: any, outer: any, inner: any): boolean
	local w, h = size_of(outer)
	if h > 120 or w > 560 or not M.control_kind(ix, outer) then
		return false
	end
	for _, id in ix.kids[outer.id] or {} do
		local k = ix.by[id]
		if k and k ~= inner and shown(k) then
			local t = k.it.t
			local glyph = t == "text"
				or t == "icon"
				or t == "path"
				or t == "line"
				or t == "polygon"
				or t == "ellipse"
				or t == "rectangle"
			if not glyph then
				return false -- (another frame beside it: a group of controls)
			end
		end
	end
	return true
end

-- From a stack (Screen first), the index of the layer a click means.
-- o = { deep (Alt: the deepest), selected = { ids } }. 1 means the Screen.
function M.choose(ix: any, s: { any }, o: any?): number
	o = o or {}
	if #s <= 1 then
		return #s
	end
	-- The deepest layer with an area (a hairline hangs on its parent).
	local leaf = 1
	for i = #s, 2, -1 do
		if has_area(s[i]) then
			leaf = i
			break
		end
	end
	if leaf == 1 or o.deep then
		return leaf
	end
	-- The nearest meaningful ancestor: named or instanced controls up to four
	-- levels above the leaf, hand-drawn ones (painted frames) up to two.
	local pick = leaf
	for i = leaf, math.max(2, leaf - 4), -1 do
		local c = M.control_kind(ix, s[i])
		if c then
			local generic = c == "Button" and not M.named_kind(ix, s[i]) and not s[i].it.inst and not s[i].it.comp
			if not generic or leaf - i <= 2 then
				pick = i
				break
			end
		end
	end
	-- Then outward to the small control that wraps it alone: a painted
	-- button around a named content frame around the label, so a click
	-- anywhere on the button targets the button.
	if pick < leaf or M.control_kind(ix, s[pick]) then
		while pick > 2 and leaf - (pick - 1) <= 4 and M.wraps_alone(ix, s[pick - 1], s[pick]) do
			pick -= 1
		end
	end
	-- A layer the person selected deeper than that is what they mean.
	local selected = {}
	for _, id in o.selected or {} do
		selected[id] = true
	end
	for i = #s, pick + 1, -1 do
		if selected[s[i].id] and has_area(s[i]) then
			return i
		end
	end
	return pick
end

-- A click at Canvas (x, y): `{ node, screen, leaf, stack, index }` or nil
-- off every Screen. `node` is the Screen itself where nothing else is hit.
function M.pick(ix: any, x: number, y: number, o: any?): any?
	o = o or {}
	local s = M.stack(ix, x, y, o.inside)
	if #s == 0 then
		return nil
	end
	local i = M.choose(ix, s, o)
	local leaf = s[#s]
	for j = #s, 1, -1 do
		if has_area(s[j]) then
			leaf = s[j]
			break
		end
	end
	return { node = s[i], screen = s[1], leaf = leaf, stack = s, index = i }
end

-- ── zones ────────────────────────────────────────────────────────────────

local function overlap(a: { number }, b: { number }): number
	local w = math.min(a[1] + a[3], b[1] + b[3]) - math.max(a[1], b[1])
	local h = math.min(a[2] + a[4], b[2] + b[4]) - math.max(a[2], b[2])
	if w <= 0 or h <= 0 then
		return 0
	end
	return w * h
end
M.overlap = overlap

local function contains(a: { number }, b: { number }): boolean
	return b[1] >= a[1] and b[2] >= a[2] and b[1] + b[3] <= a[1] + a[3] and b[2] + b[4] <= a[2] + a[4]
end

-- A rectangle on the Canvas `{ x, y, w, h }` → `{ screen, rect, layers,
-- count }` or nil when it touches no Screen. `screen`: the Screen it
-- overlaps most; `rect`: Canvas units, clipped to that Screen; `layers`:
-- the outermost visible layers wholly inside (at most M.ZONE_LIST, largest
-- first), or, with none inside, the deepest ones it crosses; `count`: how
-- many outermost layers are inside in all.
function M.zone(ix: any, r: any, _o: any?): any?
	if type(ix) ~= "table" or type(ix.kids) ~= "table" then
		return nil
	end
	local box = { r.x, r.y, r.w, r.h }
	local screen, best = nil, 0
	for _, id in ix.kids[""] or {} do
		local n = ix.by[id]
		if shown(n) and n.bounds then
			local a = overlap(box, n.bounds)
			if a > best then
				screen, best = n, a
			end
		end
	end
	if not screen then
		return nil
	end
	local sb = screen.bounds
	local x0, y0 = math.max(box[1], sb[1]), math.max(box[2], sb[2])
	local x1, y1 = math.min(box[1] + box[3], sb[1] + sb[3]), math.min(box[2] + box[4], sb[2] + sb[4])
	local clip = { x0, y0, x1 - x0, y1 - y0 }
	local inside, crossing = {}, {}
	local visited = 0
	local function walk(id: string, depth: number)
		for _, kid in ix.kids[id] or {} do
			visited += 1
			if visited > M.WALK_LIMIT then
				return
			end
			local n = ix.by[kid]
			if shown(n) and n.bounds and overlap(clip, n.bounds) > 0 then
				if has_area(n) and contains(clip, n.bounds) then
					table.insert(inside, n)
				else
					if has_area(n) then
						table.insert(crossing, { n = n, depth = depth })
					end
					walk(kid, depth + 1)
				end
			end
		end
	end
	walk(screen.id, 1)
	local list = inside
	if #inside == 0 then
		-- (none wholly inside: the deepest layers the zone crosses)
		table.sort(crossing, function(a, b)
			if a.depth ~= b.depth then
				return a.depth > b.depth
			end
			return a.n.id < b.n.id
		end)
		list = {}
		for i = 1, math.min(6, #crossing) do
			table.insert(list, crossing[i].n)
		end
	else
		table.sort(list, function(a, b)
			local aa, ba = a.bounds[3] * a.bounds[4], b.bounds[3] * b.bounds[4]
			if aa ~= ba then
				return aa > ba
			end
			return a.id < b.id
		end)
	end
	local shown_list = {}
	for i = 1, math.min(M.ZONE_LIST, #list) do
		table.insert(shown_list, list[i])
	end
	return { screen = screen, rect = clip, layers = shown_list, count = #inside, crossing = #inside == 0 }
end

-- ── snapshots ────────────────────────────────────────────────────────────

local function local_rect(screen: any, b: { number }): any
	local sb = screen.bounds
	return { x = round1(b[1] - sb[1]), y = round1(b[2] - sb[2]), w = round1(b[3]), h = round1(b[4]) }
end

-- One layer as a snapshot keeps it.
function M.layer_info(ix: any, n: any, screen: any): any
	local it = n.it
	local info: any = {
		id = n.id,
		name = snippet(it.name, 80),
		label = M.name(ix, n),
		kind = M.kind(ix, n),
		type = it.t or "frame",
		text = if it.text then snippet(it.text.s, 160) else M.label_text(ix, n),
		rect = local_rect(screen, n.bounds),
	}
	if it.inst then
		info.instance = if type(it.inst) == "string" then it.inst else true
	end
	if it.comp then
		info.component = true
	end
	return info
end

-- Names from the Screen to the node: "Home / Header / Menu button".
function M.path(ix: any, n: any): string
	local parts = {}
	local cur = n
	local guard = 0
	while cur and guard < 64 do
		table.insert(parts, 1, M.name(ix, cur))
		cur = if cur.parent and cur.parent ~= "" then ix.by[cur.parent] else nil
		guard += 1
	end
	return table.concat(parts, " / ")
end

local function selection_info(ix: any, ids: { string }?, screen: any): { any }
	local out = {}
	local list: { string } = ids or {}
	for _, id in list do
		local n = ix.by[id]
		if n and #out < 8 then
			local entry: any = { id = id, label = M.name(ix, n), kind = M.kind(ix, n) }
			if screen and n.bounds then
				entry.rect = local_rect(screen, n.bounds)
			end
			table.insert(out, entry)
		end
	end
	return out
end

-- A click's snapshot: `p` from M.pick, (cx, cy) the Canvas point,
-- `selected` the board's selection at that moment.
function M.snapshot_point(ix: any, p: any, cx: number, cy: number, selected: { string }?): any
	local screen = p.screen
	local snap: any = {
		kind = if p.index > 1 then "layer" else "screen",
		screen = {
			id = screen.id,
			name = M.name(ix, screen),
			w = round1(screen.bounds[3]),
			h = round1(screen.bounds[4]),
		},
		point = { x = round1(cx - screen.bounds[1]), y = round1(cy - screen.bounds[2]) },
		selection = selection_info(ix, selected, screen),
	}
	if p.index > 1 then
		local n = p.node
		snap.layer = M.layer_info(ix, n, screen)
		snap.path = M.path(ix, n)
		if p.leaf and p.leaf ~= n then
			snap.under = M.layer_info(ix, p.leaf, screen)
		end
		-- What it holds (the first few children), for context.
		local kids = {}
		for _, id in ix.kids[n.id] or {} do
			local k = ix.by[id]
			if shown(k) and #kids < 6 then
				table.insert(kids, { id = id, label = M.name(ix, k), kind = M.kind(ix, k) })
			end
		end
		if #kids > 0 then
			snap.children = kids
		end
		-- Its parent, when that is not the Screen.
		if n.parent and n.parent ~= "" and n.parent ~= screen.id then
			local parent = ix.by[n.parent]
			if parent then
				snap.parent = { id = parent.id, label = M.name(ix, parent), kind = M.kind(ix, parent) }
			end
		end
	end
	return snap
end

-- A zone's snapshot: `z` from M.zone.
function M.snapshot_zone(ix: any, z: any, selected: { string }?): any
	local screen = z.screen
	local layers = {}
	for _, n in z.layers do
		local info = M.layer_info(ix, n, screen)
		info.path = M.path(ix, n)
		table.insert(layers, info)
	end
	return {
		kind = "zone",
		screen = {
			id = screen.id,
			name = M.name(ix, screen),
			w = round1(screen.bounds[3]),
			h = round1(screen.bounds[4]),
		},
		zone = local_rect(screen, z.rect),
		layers = layers,
		count = z.count,
		crossing = z.crossing,
		selection = selection_info(ix, selected, screen),
	}
end

-- ── text ─────────────────────────────────────────────────────────────────

local function rect_text(r: any): string
	return `x={fmt(r.x)} y={fmt(r.y)} w={fmt(r.w)} h={fmt(r.h)}`
end

local function layer_line(l: any): string
	local bits = { `{l.kind} "{l.label}"`, `id={l.id}`, `type={l.type}` }
	if l.name and l.name ~= l.label then
		table.insert(bits, `name="{l.name}"`)
	end
	if l.text and l.text ~= l.label then
		table.insert(bits, `text="{l.text}"`)
	end
	if l.instance then
		table.insert(bits, if type(l.instance) == "string" then `instance of {l.instance}` else "instance")
	end
	table.insert(bits, rect_text(l.rect))
	return table.concat(bits, ", ")
end

-- The snapshot as lines for the agent and the board note: frame-local
-- coordinates, at most M.MAX_TEXT bytes, valid UTF-8, never empty.
function M.text(snap: any): string
	if type(snap) ~= "table" or type(snap.screen) ~= "table" then
		return ""
	end
	local lines = {}
	local sc = snap.screen
	local screen_line =
		`Screen "{sc.name}" id={sc.id}, {fmt(sc.w)}x{fmt(sc.h)}; coordinates are design units from its top left`
	if snap.kind == "zone" then
		local count = snap.count or 0
		table.insert(lines, `Target: zone {rect_text(snap.zone)}`)
		table.insert(lines, screen_line)
		if snap.crossing then
			table.insert(lines, "No layer lies wholly inside; layers it crosses:")
		else
			table.insert(
				lines,
				`Layers inside ({count}{if count > #snap.layers then `, first {#snap.layers}` else ""}):`
			)
		end
		for _, l in snap.layers do
			table.insert(lines, "- " .. layer_line(l) .. `, path {l.path}`)
		end
	elseif snap.kind == "layer" then
		local l = snap.layer
		table.insert(lines, `Target: {l.kind} "{l.label}" id={l.id}`)
		table.insert(lines, screen_line)
		table.insert(lines, "Layer: " .. layer_line(l))
		table.insert(lines, "Path: " .. snap.path)
		table.insert(lines, `Pin at x={fmt(snap.point.x)} y={fmt(snap.point.y)}`)
		if snap.under then
			table.insert(lines, "Under the pointer: " .. layer_line(snap.under))
		end
		if snap.parent then
			table.insert(lines, `Parent: {snap.parent.kind} "{snap.parent.label}" id={snap.parent.id}`)
		end
		if snap.children then
			local kids = {}
			for _, k in snap.children do
				table.insert(kids, `{k.kind} "{k.label}" ({k.id})`)
			end
			table.insert(lines, "Contains: " .. table.concat(kids, "; "))
		end
	else
		table.insert(lines, `Target: screen "{sc.name}" id={sc.id}`)
		table.insert(lines, screen_line)
		table.insert(lines, `Pin at x={fmt(snap.point.x)} y={fmt(snap.point.y)}`)
	end
	if snap.selection and #snap.selection > 0 then
		local sel = {}
		for _, s in snap.selection do
			local where = if s.rect then " " .. rect_text(s.rect) else ""
			table.insert(sel, `{s.kind} "{s.label}" ({s.id}{where})`)
		end
		table.insert(lines, "Selected: " .. table.concat(sel, "; "))
	end
	-- Whole lines while they fit, then a clipped last one.
	local out = ""
	for i, line in lines do
		local add = if i == 1 then line else "\n" .. line
		if #out + #add > M.MAX_TEXT then
			out ..= M.clip_bytes(add, M.MAX_TEXT - #out)
			break
		end
		out ..= add
	end
	return M.valid_utf8(M.clip_bytes(out, M.MAX_TEXT))
end

return M
