-- Split chats: chats laid out together in the page, side by side and above one another, one of them focused.

local route = require("@app/screens/shell/route")
local sessions = require("@account/sessions")

local motion = require("@ds/motion")

local M = {}

M.MAX = 6
M.GAP = (ui.theme.get("zeron.inset.gap") :: number?) or 4

export type Node = { kind: string, id: string?, children: { Node }?, shares: { number }?, key: string? }
export type Edge = { p: number, q: number }
export type Box = { left: Edge, right: Edge, top: Edge, bottom: Edge }

local trees = ui.persist("inset_split_trees", {} :: { Node })
do
	local open_tabs: { Node } = {}
	for _, t in trees:peek() do
		if not (t :: any).closed then
			table.insert(open_tabs, t)
		end
	end
	if #open_tabs ~= #trees:peek() then
		trees:set(open_tabs)
	end
end
local old_order = ui.persist("shell_session_tabs", {} :: { string })

M.dragging = ui.shared("split.dragging", false)

M.grouped = ui.shared("split.grouped", {} :: { string })

local function leaf(id: string): Node
	return { kind = "leaf", id = id }
end

local function leaves(node: Node?, out: { string }?): { string }
	local list = out or {}
	if not node then
		return list
	end
	if node.kind == "leaf" then
		table.insert(list, node.id :: string)
	else
		for _, c in node.children or {} do
			leaves(c, list)
		end
	end
	return list
end

local function normalize(node: Node?): Node?
	if not node then
		return nil
	end
	if node.kind == "leaf" then
		return node
	end
	local kids: { Node } = {}
	for _, c in node.children or {} do
		local n = normalize(c)
		if n then
			if n.kind == node.kind then
				for _, g in n.children or {} do
					table.insert(kids, g)
				end
			else
				table.insert(kids, n)
			end
		end
	end
	if #kids == 0 then
		return nil
	elseif #kids == 1 then
		return kids[1]
	end
	local shares = node.shares
	return { kind = node.kind, children = kids, shares = if shares and #shares == #kids then shares else nil }
end

local function without(node: Node?, id: string): Node?
	if not node then
		return nil
	end
	if node.kind == "leaf" then
		return if node.id == id then nil else node
	end
	local kids: { Node } = {}
	for _, c in node.children or {} do
		local n = without(c, id)
		if n then
			table.insert(kids, n)
		end
	end
	return normalize({ kind = node.kind, children = kids, shares = node.shares })
end

local function insert(node: Node, target: string, id: string, side: string): Node?
	local want = if side == "left" or side == "right" then "row" else "col"
	local before = side == "left" or side == "top"
	local function walk(n: Node): Node
		if n.kind == "leaf" then
			if n.id == target then
				return { kind = want, children = if before then { leaf(id), n } else { n, leaf(id) } }
			end
			return n
		end
		if n.kind == want then
			for i, c in n.children or {} do
				if c.kind == "leaf" and c.id == target then
					local kids = table.clone(n.children :: { Node })
					table.insert(kids, if before then i else i + 1, leaf(id))
					return { kind = n.kind, children = kids }
				end
			end
		end
		local kids: { Node } = {}
		for _, c in n.children or {} do
			table.insert(kids, walk(c))
		end
		return { kind = n.kind, children = kids, shares = n.shares }
	end
	return normalize(walk(node))
end

local function same(a: any, b: any): boolean
	if type(a) ~= "table" or type(b) ~= "table" then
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

local function steady<T>(f: () -> T): any
	local last: any = nil
	return ui.computed(function(): T
		local next = f()
		if last ~= nil and same(last, next) then
			return last
		end
		last = next
		return next
	end)
end

local function edge(p: number, q: number): Edge
	return { p = p, q = q }
end
M.WHOLE = { left = edge(0, 0), right = edge(1, 0), top = edge(0, 0), bottom = edge(1, 0) } :: Box

export type Divider = Box & { id: string, axis: string, length: Edge, path: { number }, at: number }

local function arrange(tree: Node?, gap: number): ({ [string]: Box }, { Divider })
	local out: { [string]: Box } = {}
	local dividers: { Divider } = {}
	local function place(n: Node, box: Box, path: { number })
		if n.kind == "leaf" then
			out[n.id :: string] = box
			return
		end
		local kids = n.children or {}
		local count = #kids
		local row = n.kind == "row"
		local first = if row then box.left else box.top
		local last = if row then box.right else box.bottom
		local p = last.p - first.p
		local q = last.q - first.q - (count - 1) * gap
		local function along(from: Edge, to: Edge): Box
			return if row
				then { left = from, right = to, top = box.top, bottom = box.bottom }
				else { left = box.left, right = box.right, top = from, bottom = to }
		end
		local shares = n.shares
		local so_far = 0
		for i, c in kids do
			local share = if shares and #shares == count then shares[i] else 1 / count
			local from = edge(first.p + p * so_far, first.q + q * so_far + gap * (i - 1))
			so_far += share
			local to = edge(first.p + p * so_far, first.q + q * so_far + gap * (i - 1))
			local deeper = table.clone(path)
			table.insert(deeper, i)
			place(c, along(from, to), deeper)
			if i < count then
				local d: any = along(to, edge(to.p, to.q + gap))
				d.id = `{n.kind}:{table.concat(path, ".")}/{i}`
				d.axis = if row then "row" else "col"
				d.length = edge(p, q)
				d.path = path
				d.at = i
				table.insert(dividers, d)
			end
		end
	end
	if tree then
		place(tree, M.WHOLE, {})
	end
	return out, dividers
end
local function frames_of(tree: Node?, gap: number): { [string]: Box }
	local out = arrange(tree, gap)
	return out
end

local WHY = "a split's edge: a share of the page, plus points"
function M.place(props: { [any]: any }, box: () -> Box)
	local function percent(p: number): string
		return `{p * 100}%`
	end
	props.absolute = true
	props.snap = true
	props.left = function(): string
		return percent(box().left.p)
	end
	props.ml = function(): number
		return ui.raw(box().left.q, WHY)
	end
	props.right = function(): string
		return percent(1 - box().right.p)
	end
	props.mr = function(): number
		return ui.raw(-box().right.q, WHY)
	end
	props.top = function(): string
		return percent(box().top.p)
	end
	props.mt = function(): number
		return ui.raw(box().top.q, WHY)
	end
	props.bottom = function(): string
		return percent(1 - box().bottom.p)
	end
	props.mb = function(): number
		return ui.raw(-box().bottom.q, WHY)
	end
end

function M.top_left(box: Box): boolean
	return box.top.p == 0 and box.top.q == 0 and box.left.p == 0 and box.left.q == 0
end
function M.top_right(box: Box): boolean
	return box.top.p == 0 and box.top.q == 0 and box.right.p == 1 and box.right.q == 0
end

local function across_of(node: Node?): number
	if not node or node.kind == "leaf" then
		return 1
	end
	local most = 1
	for _, c in node.children or {} do
		most = math.max(most, across_of(c))
	end
	return if node.kind == "row" then most * #(node.children or {}) else most
end

M.tree = { leaf = leaf, leaves = leaves, normalize = normalize, without = without, insert = insert, frames = frames_of, steady = steady }

local known = steady(function(): { [string]: boolean }?
	local now = sessions.now:get()
	if now.state ~= "ready" then
		return nil
	end
	local out: { [string]: boolean } = {}
	for _, c in now.chats do
		out[c.id] = true
	end
	for _, c in now.archived or {} do
		out[c.id] = true
	end
	return out
end)

local function key_of(t: Node): string
	return t.key or leaves(t)[1] or ""
end

local function holds(t: Node, id: string): boolean
	return table.find(leaves(t), id) ~= nil
end

local function tab_with_key(list: { Node }, key: string?): Node?
	for _, t in list do
		if key_of(t) == key then
			return t
		end
	end
	return nil
end

local function fresh_key(first: string, list: { Node }): string
	local key, n = first, 1
	while tab_with_key(list, key) do
		n += 1
		key = `{first}~{n}`
	end
	return key
end

local function keyed(tree: Node, key: string): Node
	local out = table.clone(tree)
	out.key = key
	return out
end

M.focused = ui.computed(function(): string?
	local c = route.chat:get()
	return if c.name == "session" then c.session else nil
end)

M.current = steady(function(): Node?
	local id = M.focused:get()
	if not id then
		return nil
	end
	for _, t in trees:get() do
		if holds(t, id) then
			return t
		end
	end
	return nil
end)

local function taken_out(list: { Node }, id: string, except: string?): { Node }
	local out: { Node } = {}
	for _, t in list do
		local key = key_of(t)
		if key == except or not holds(t, id) then
			table.insert(out, t)
		else
			local rest = without(t, id)
			if rest then
				table.insert(out, keyed(rest, key))
			end
		end
	end
	return out
end

ui.effect(function()
	local old = old_order:get()
	if #old == 0 then
		return
	end
	local kept = trees:peek()
	local list: { Node } = {}
	local placed: { [string]: boolean } = {}
	for _, id in old do
		local inside: Node? = nil
		for _, t in kept do
			if holds(t, id) then
				inside = t
				break
			end
		end
		if not inside then
			table.insert(list, leaf(id))
		elseif not placed[key_of(inside)] then
			placed[key_of(inside)] = true
			table.insert(list, inside)
		end
	end
	for _, t in kept do
		if not placed[key_of(t)] then
			table.insert(list, t)
		end
	end
	trees:set(list)
	old_order:set({})
end)
ui.effect(function()
	local list = trees:get()
	local owner: { [string]: string } = {}
	for _, t in list do
		for _, id in leaves(t) do
			owner[id] = owner[id] or key_of(t)
		end
	end
	local out = list
	local changed = false
	for id, key in owner do
		local count = 0
		for _, t in out do
			if holds(t, id) then
				count += 1
			end
		end
		if count > 1 then
			out = taken_out(out, id, key)
			changed = true
		end
	end
	if changed then
		trees:set(out)
	end
end)
ui.effect(function()
	local id = M.focused:get()
	if not id then
		return
	end
	local list = trees:peek()
	local t = M.current:peek()
	if not t then
		local tab = leaf(id)
		tab.key = fresh_key(id, list)
		local more: { Node } = {}
		local placed = false
		for _, other in list do
			if #leaves(other) >= 2 then
				table.insert(more, other)
			elseif not placed then
				table.insert(more, tab)
				placed = true
			end
		end
		if not placed then
			table.insert(more, tab)
		end
		trees:set(more)
	end
end)
ui.effect(function()
	local list = trees:get()
	local focused = M.focused:peek()
	local keep: Node? = nil
	local alone = 0
	for _, t in list do
		if #leaves(t) == 1 then
			alone += 1
			if not (keep and focused and holds(keep, focused)) then
				keep = t
			end
		end
	end
	if alone <= 1 then
		return
	end
	local out: { Node } = {}
	for _, t in list do
		if #leaves(t) >= 2 or t == keep then
			table.insert(out, t)
		end
	end
	trees:set(out)
end)

M.tabs = steady(function(): { string }
	local out: { string } = {}
	local seen: { [string]: boolean } = {}
	for _, t in trees:get() do
		local k = key_of(t)
		if k ~= "" and not seen[k] then
			seen[k] = true
			table.insert(out, k)
		end
	end
	return out
end)

function M.panes(key: string): { string }
	local t = tab_with_key(trees:get(), key)
	return if t then leaves(t) else {}
end

function M.current_key(): string?
	local t = M.current:get()
	return if t then key_of(t) else nil
end

function M.close_tabs(keys: { string })
	local list: { Node } = {}
	for _, t in trees:peek() do
		if not table.find(keys, key_of(t)) then
			table.insert(list, t)
		end
	end
	trees:set(list)
end

function M.move_tab(key: string, onto: string)
	local list = table.clone(trees:peek())
	local from, to
	for i, t in list do
		local k = key_of(t)
		if k == key then
			from = i
		elseif k == onto then
			to = i
		end
	end
	if not from or not to then
		return
	end
	local moved = table.remove(list, from)
	table.insert(list, to, moved :: Node)
	trees:set(list)
end

M.shown = steady(function(): Node?
	local id = M.focused:get()
	local current = M.current:get()
	if not id or not current then
		return nil
	end
	local t: Node? = current
	local there = known:get()
	if there then
		for _, member in leaves(t) do
			if member ~= id and not there[member] then
				t = without(t, member)
			end
		end
	end
	return if t and #leaves(t) >= 2 then t else nil
end)

M.members = steady(function(): { string }
	return leaves(M.shown:get())
end)

M.frames = ui.computed(function(): { [string]: Box }
	return frames_of(M.shown:get(), M.GAP)
end)
M.dividers = ui.computed(function(): { Divider }
	local _, list = arrange(M.shown:get(), M.GAP)
	return list
end)

local function at_path(node: Node, path: { number }, depth: number, change: (n: Node) -> Node): Node
	if depth > #path then
		return change(node)
	end
	local kids = table.clone(node.children or {})
	kids[path[depth]] = at_path(kids[path[depth]], path, depth + 1, change)
	return { kind = node.kind, children = kids, shares = node.shares }
end

local function set_shares(path: { number }, change: (n: Node) -> { number })
	local current = M.current:peek()
	if not current then
		return
	end
	local key = key_of(current)
	local tree = at_path(current, path, 1, function(n: Node): Node
		return { kind = n.kind, children = n.children, shares = change(n) }
	end)
	local list: { Node } = {}
	for _, t in trees:peek() do
		table.insert(list, if key_of(t) == key then keyed(tree, key) else t)
	end
	trees:set(list)
end
function M.bounds(start: { number }, at: number, least: number): (number, number)
	local both = start[at] + start[at + 1]
	return math.min(least, both / 2), math.max(both - least, both / 2)
end
function M.resize(path: { number }, at: number, start: { number }, moved: number, least: number, over: number?)
	set_shares(path, function(): { number }
		local shares = table.clone(start)
		local both = shares[at] + shares[at + 1]
		local lo, hi = M.bounds(start, at, least)
		local first = math.clamp(shares[at] + moved, lo, hi) + (over or 0)
		shares[at], shares[at + 1] = first, both - first
		return shares
	end)
end
function M.shares_at(path: { number }): { number }
	local current = M.current:peek()
	local n = current
	for _, i in path do
		n = if n and n.children then n.children[i] else nil
	end
	local count = if n and n.children then #n.children else 0
	if n and n.shares and #n.shares == count then
		return table.clone(n.shares)
	end
	local out: { number } = {}
	for _ = 1, count do
		table.insert(out, 1 / count)
	end
	return out
end

local function shape_of(t: Node?): string
	if not t then
		return ""
	end
	if t.kind == "leaf" then
		return t.id or ""
	end
	local parts: { string } = {}
	for _, c in t.children or {} do
		table.insert(parts, shape_of(c))
	end
	return `{t.kind}({table.concat(parts, ",")})`
end
M.shape = ui.computed(function(): string
	local current = M.current:get()
	return `{if current then key_of(current) else ""}#{shape_of(M.shown:get())}`
end)
local area_element: any = nil
function M.set_area(element: any)
	area_element = element
end
function M.area(): { w: number, h: number }
	local el = area_element
	return { w = if el then el.width or 0 else 0, h = if el then el.height or 0 else 0 }
end
local settle = ui.state("split.settle", 1)
local SETTLE_MS, SETTLE_EASE = 280, "outQuint"
local settle_from: { [string]: Box } = {}
local settle_new: { [string]: boolean } = {}
local settling: any = nil
local function mix(a: Box, b: Box, t: number): Box
	local function at(x: Edge, y: Edge): Edge
		return edge(x.p + (y.p - x.p) * t, x.q + (y.q - x.q) * t)
	end
	return { left = at(a.left, b.left), right = at(a.right, b.right), top = at(a.top, b.top), bottom = at(a.bottom, b.bottom) }
end
local function with_new_shut(node: Node, old: { [string]: Box }): (Node, boolean)
	if node.kind == "leaf" then
		return node, old[node.id :: string] == nil
	end
	local kids: { Node } = {}
	local shut: { boolean } = {}
	local all_new = true
	local kept = 0
	local count = #(node.children or {})
	for i, c in node.children or {} do
		local kid, new = with_new_shut(c, old)
		kids[i], shut[i] = kid, new
		all_new = all_new and new
		if not new then
			kept += if node.shares and #node.shares == count then node.shares[i] else 1 / count
		end
	end
	local shares: { number } = {}
	for i = 1, count do
		local share = if node.shares and #node.shares == count then node.shares[i] else 1 / count
		shares[i] = if shut[i] or kept <= 0 then 0 else share / kept
	end
	return { kind = node.kind, children = kids, shares = shares }, all_new
end
M.shown_frames = ui.computed(function(): { [string]: Box }
	local to = M.frames:get()
	local t = settle:get()
	if t >= 1 then
		return to
	end
	local out: { [string]: Box } = {}
	for id, b in to do
		local from = settle_from[id]
		out[id] = if from then mix(from, b, t) else b
	end
	return out
end)
local seen_frames = M.frames:peek()
local seen_shape = M.shape:peek()
local function lone_of(tree: Node?): string?
	local ids = leaves(tree)
	return if #ids == 1 then ids[1] else nil
end
local seen_lone = lone_of(M.current:peek())
ui.effect(function()
	local to, shape = M.frames:get(), M.shape:get()
	local was, was_shape, was_lone = seen_frames, seen_shape, seen_lone
	seen_frames, seen_shape, seen_lone = to, shape, lone_of(M.current:peek())
	if was_shape == shape then
		return
	end
	if next(was) == nil and was_lone then
		was = frames_of(leaf(was_lone), M.GAP)
	end
	if settling then
		settling:cancel()
		settling = nil
	end
	local any_stays = false
	for id in to do
		any_stays = any_stays or was[id] ~= nil
	end
	if string.match(was_shape, "^[^#]*") ~= string.match(shape, "^[^#]*") or motion.reduced_now() or (next(to) ~= nil and not any_stays) then
		settle:set(1)
		return
	end
	local t = settle:peek()
	local from: { [string]: Box } = {}
	for id, b in was do
		local start = settle_from[id]
		from[id] = if t < 1 and start then mix(start, b, t) else b
	end
	local tree = M.shown:peek()
	local shut = if tree then frames_of((with_new_shut(tree, was)), M.GAP) else {}
	settle_new = {}
	for id in to do
		if not from[id] then
			from[id] = shut[id]
			settle_new[id] = true
		end
	end
	settle_from = from
	settle:set(0)
	settling = anime.animate(settle, { value = 1, duration = SETTLE_MS, ease = SETTLE_EASE })
end)

function M.even(path: { number })
	local count = #M.shares_at(path)
	if count < 2 then
		return
	end
	local from = M.shown_frames:peek()
	set_shares(path, function(): { number }
		local shares: { number } = {}
		for i = 1, count do
			shares[i] = 1 / count
		end
		return shares
	end)
	if motion.reduced_now() then
		return
	end
	if settling then
		settling:cancel()
	end
	settle_from, settle_new = from, {}
	settle:set(0)
	settling = anime.animate(settle, { value = 1, duration = SETTLE_MS, ease = SETTLE_EASE })
end

function M.opening_size(id: string): { w: number, h: number }?
	if settle:get() >= 1 or not settle_new[id] then
		return nil
	end
	local b = M.frames:peek()[id]
	local area = M.area()
	if not b then
		return nil
	end
	return {
		w = (b.right.p - b.left.p) * area.w + b.right.q - b.left.q,
		h = (b.bottom.p - b.top.p) * area.h + b.bottom.q - b.top.q,
	}
end

function M.just_added(id: string): boolean
	return settle:peek() < 1 and settle_new[id] == true and settle_from[id] ~= nil
end

M.across = ui.computed(function(): number
	return across_of(M.shown:get())
end)

ui.effect(function()
	local shown = M.members:get()
	if not same(shown, M.grouped:peek()) then
		M.grouped:set(table.clone(shown))
	end
end)

function M.can_take(id: string): boolean
	local focused = M.focused:peek()
	if not focused then
		return false
	end
	local members = M.members:peek()
	if #members == 0 then
		members = { focused }
	end
	return table.find(members, id) ~= nil or #members < M.MAX
end

function M.drop(id: string, target: string, side: string, focus: boolean)
	if id == target then
		return
	end
	local focused = M.focused:peek()
	if not focused or not M.can_take(id) then
		return
	end
	local base = without(M.shown:peek() or leaf(focused), id)
	if not base or not table.find(leaves(base), target) then
		return
	end
	local tree = insert(base, target, id, side)
	if not tree then
		return
	end
	local current = M.current:peek()
	local key = if current then key_of(current) else focused
	local list: { Node } = {}
	local replaced = false
	for _, t in taken_out(trees:peek(), id, key) do
		if key_of(t) == key then
			table.insert(list, keyed(tree, key))
			replaced = true
		else
			table.insert(list, t)
		end
	end
	if not replaced then
		table.insert(list, keyed(tree, key))
	end
	trees:set(list)
	if focus then
		route.open_session(id)
	end
end

function M.can_join(id: string, key: string): boolean
	local t = tab_with_key(trees:peek(), key)
	return t ~= nil and not holds(t, id) and #leaves(t) < M.MAX
end

function M.join_tab(id: string, key: string)
	if not M.can_join(id, key) then
		return
	end
	local list = taken_out(trees:peek(), id, key)
	local out: { Node } = {}
	for _, t in list do
		if key_of(t) == key then
			local panes = leaves(t)
			local tree = insert(t, panes[#panes], id, "right")
			table.insert(out, keyed(tree or t, key))
		else
			table.insert(out, t)
		end
	end
	trees:set(out)
	route.open_session(id)
end

function M.close(id: string)
	local shown = M.shown:peek()
	if not shown then
		return
	end
	local order = leaves(shown)
	local at = table.find(order, id)
	if not at then
		return
	end
	local focused = M.focused:peek()
	local current = M.current:peek()
	local key = if current then key_of(current) else ""
	local rest = without(shown, id)
	local list: { Node } = {}
	for _, t in trees:peek() do
		if key_of(t) ~= key then
			table.insert(list, t)
		elseif rest then
			table.insert(list, keyed(rest, key))
		end
	end
	trees:set(list)
	if focused == id then
		local next_id = order[at + 1] or order[at - 1]
		if next_id then
			route.open_session(next_id)
		end
	end
end

function M.focus(id: string)
	route.open_session(id)
end

function M.chat(id: string): any
	return steady(function(): { title: string, agent: string? }
		local now = sessions.now:get()
		for _, list in { now.chats, now.archived or {} } do
			for _, c in list do
				if c.id == id then
					return { title = c.title, agent = c.agent }
				end
			end
		end
		return { title = "", agent = nil }
	end)
end

function M.dragged(payload: any): string?
	if type(payload) ~= "table" then
		return nil
	end
	if type(payload.split_pane) == "string" then
		return payload.split_pane
	end
	if type(payload.session) == "string" then
		return payload.session
	end
	return nil
end

return M
