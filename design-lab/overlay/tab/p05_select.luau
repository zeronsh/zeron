--!strict
-- Lane 05 (parity 023-032): the Canvas's selection rules that the reference editor has
-- and the Lab missed, and the arrange keys. Pure (no ui): the Canvas hands
-- its index (model.luau) and a small context.
--
-- - deep box select (Ctrl+drag, the format's findNodesInRectRecursive): a group or
--   frame the box covers whole is picked itself, else its insides, down to
--   leaves, Instances' insides included, locked layers and their insides
--   left out;
-- - Select parent (Shift+Enter) and Edit selection (Enter) for every
--   selected layer, Select all as the reference editor (siblings when they share a parent,
--   else the page's roots);
-- - every pick from the board stays on the current page (`root_ok`, lane
--   02's page_source.on_page) even when roots of other pages overlap;
-- - the arrange keys (Ctrl+G, Ctrl+Alt+G, Ctrl+Shift+G / Ctrl+Backspace,
--   [ ] and with Ctrl, Shift+H/V, Alt+A/H/D/W/V/S, Ctrl+Shift+R,
--   Shift+Alt+R, K, Shift+A, Ctrl+Shift+H show or hide, Ctrl+Shift+L lock
--   or unlock);
-- - Duplicate (Ctrl+D, Alt-drag, the palette) selects the copies (`duplicate`).

local Tree = require("./p05_tree")

local M = {}

type Ix = { by: { [string]: any }, kids: { [string]: { string } }, order: { string }? }

local function meets(a: { number }, b: { number }): boolean
	return a[1] <= b[1] + b[3] and b[1] <= a[1] + a[3] and a[2] <= b[2] + b[4] and b[2] <= a[2] + a[4]
end
local function contains(a: { number }, b: { number }): boolean
	return b[1] >= a[1] and b[2] >= a[2] and b[1] + b[3] <= a[1] + a[3] and b[2] + b[4] <= a[2] + a[4]
end
M.meets, M.contains = meets, contains

local function container(n: any): boolean
	local t = n.it.t
	return t == "frame" or t == "instance" or t == "group"
end

-- the format's box select from the page down. `deep`: Ctrl held.
function M.box(ix: Ix, rect: { number }, deep: boolean, root_ok: ((id: string) -> boolean)?): { string }
	local out: { string } = {}
	local function on_page(id: string): boolean
		return if root_ok then root_ok(id) else true
	end
	local function walk(parent: string)
		for _, id in ix.kids[parent] or {} do
			local n = ix.by[id]
			if not n or n.it.lock or n.it.hidden then
				continue
			end
			if parent == "" and not on_page(id) then
				continue
			end
			if not meets(n.bounds, rect) then
				continue
			end
			local kids = ix.kids[id]
			local has_kids = kids ~= nil and #kids > 0
			if container(n) and contains(rect, n.bounds) then
				table.insert(out, id)
			elseif deep then
				if container(n) and has_kids then
					walk(id)
				else
					table.insert(out, id)
				end
			elseif parent == "" and n.it.t == "frame" and has_kids then
				walk(id)
			else
				table.insert(out, id)
			end
		end
	end
	walk("")
	return out
end

-- Shift: what was selected, with the box's picks toggled (the format's XOR).
function M.toggle(start: { string }, found: { string }): { string }
	local inside: { [string]: boolean } = {}
	for _, id in found do
		inside[id] = true
	end
	local was: { [string]: boolean } = {}
	local out = {}
	for _, id in start do
		was[id] = true
		if not inside[id] then
			table.insert(out, id)
		end
	end
	for _, id in found do
		if not was[id] then
			table.insert(out, id)
		end
	end
	return out
end

-- A Ctrl click (no drag): the innermost layer under the pointer, toggled
-- with Shift.
function M.click(start: { string }, hit: string?, shift: boolean): { string }
	if not hit then
		return if shift then start else {}
	end
	if shift then
		return M.toggle(start, { hit })
	end
	return { hit }
end

-- A hit only when its root is on the current page (`root_ok`): with a root
-- list that still holds other pages' roots, a layer drawn on top from
-- another page is never picked.
function M.on_page(ix: Ix, id: string?, root_ok: ((id: string) -> boolean)?): string?
	if not id or not root_ok then
		return id
	end
	local at: string = id
	for _ = 1, 256 do
		local n = ix.by[at]
		local p = n and n.parent
		if not p or p == "" or not ix.by[p] then
			break
		end
		at = p
	end
	return if root_ok(at) then id else nil
end

-- Select parent: each selected layer by its parent (a root stays).
function M.parents(ix: Ix, sel: { string }): { string }
	-- the format's set walk, in selection order: add the parent, drop the layer.
	local order: { string } = table.clone(sel)
	local in_set: { [string]: boolean } = {}
	for _, id in sel do
		in_set[id] = true
	end
	for _, id in sel do
		local n = ix.by[id]
		local p = if n and n.parent ~= "" and ix.by[n.parent] then n.parent else nil
		if p then
			if not in_set[p] then
				in_set[p] = true
				table.insert(order, p)
			end
			in_set[id] = false
		end
	end
	local out = {}
	for _, id in order do
		if in_set[id] then
			in_set[id] = nil
			table.insert(out, id)
		end
	end
	return out
end

-- Edit selection: groups and frames with children by their children.
function M.children(ix: Ix, sel: { string }): ({ string }, boolean)
	local out, changed = {}, false
	for _, id in sel do
		local n = ix.by[id]
		local kids = ix.kids[id]
		if n and container(n) and kids and #kids > 0 then
			for _, c in kids do
				table.insert(out, c)
			end
			changed = true
		else
			table.insert(out, id)
		end
	end
	return out, changed
end

-- Select all (the file format): nothing selected, the page's roots; one shared parent,
-- its children; mixed parents, unchanged (nil).
function M.all(ix: Ix, sel: { string }, root_ok: ((id: string) -> boolean)?): { string }?
	local parent: string? = nil
	if #sel > 0 then
		for _, id in sel do
			local n = ix.by[id]
			local p = if n then n.parent else nil
			if p == nil then
				continue
			end
			if parent == nil then
				parent = p
			elseif parent ~= p then
				return nil
			end
		end
	end
	local from = parent or ""
	local out = {}
	for _, id in ix.kids[from] or {} do
		local n = ix.by[id]
		if n and not n.it.lock and (from ~= "" or not root_ok or root_ok(id)) then
			table.insert(out, id)
		end
	end
	return out
end

-- The outermost of `ids` (a child goes with its parent).
function M.topmost(ix: Ix, ids: { string }): { string }
	local set = {}
	for _, id in ids do
		set[id] = true
	end
	local out = {}
	for _, id in ids do
		local n = ix.by[id]
		local inner = false
		while n and n.parent ~= "" do
			if set[n.parent] then
				inner = true
				break
			end
			n = ix.by[n.parent]
		end
		if not inner then
			table.insert(out, id)
		end
	end
	return out
end

-- ── keys ─────────────────────────────────────────────────────────────────

local ALIGN = { a = "left", h = "hcenter", d = "right", w = "top", v = "vcenter", s = "bottom" }
M.ALIGN = ALIGN

local function letter(k: any): string
	local code = if type(k.code) == "string" then string.match(k.code, "^Key(%a)$") else nil
	return string.lower(code or tostring(k.key or ""))
end

local function bracket(k: any): string?
	if k.key == "]" or k.key == "}" or k.code == "BracketRight" then
		return "]"
	elseif k.key == "[" or k.key == "{" or k.code == "BracketLeft" then
		return "["
	end
	return nil
end

-- What a key does here: { ops, label } to send, or { select = ids }, or
-- { run = name } for the context, or nil (not ours).
-- ctx: { sel: () -> {string}, ix: () -> Ix, root_ok: ((id) -> boolean)?,
--        scaling: () -> boolean }
function M.action(k: any, ctx: any): any?
	if k.editing then
		return nil
	end
	local cmd = k.cmd == true or k.ctrl == true
	local shift, alt = k.shift == true, k.alt == true
	local sel: { string } = ctx.sel()
	local ix: Ix = ctx.ix()
	local any = #sel > 0
	local l = letter(k)
	local top = if any then M.topmost(ix, sel) else {}
	local b = bracket(k)
	if b and any and not alt then
		local to = if b == "]" then (if cmd then "forward" else "front") else (if cmd then "backward" else "back")
		local label = ({ front = "Bring to front", forward = "Bring forward", backward = "Send backward", back = "Send to back" })[to]
		return { ops = { { op = "order", ids = top, to = to } }, label = label }
	end
	if cmd and not alt and l == "g" and any then
		if shift then
			return { ops = { { op = "ungroup", ids = top } }, label = "Ungroup", select_made = true }
		end
		return { ops = { { op = "wrap", ids = top, as = "group" } }, label = "Group", select_made = true }
	end
	if cmd and alt and not shift and l == "g" and any then
		return { ops = { { op = "wrap", ids = top, as = "frame" } }, label = "Frame selection", select_made = true }
	end
	if cmd and not shift and not alt and k.key == "Backspace" and any then
		return { ops = { { op = "ungroup", ids = top } }, label = "Ungroup", select_made = true }
	end
	-- Show or hide / lock or unlock the selection (the tree's eye and lock)
	local tree_of: () -> any = ctx.tree or function(): any
		return nil
	end
	if cmd and shift and not alt and (l == "h" or l == "l") and any then
		local list = tree_of()
		if type(list) == "table" then
			local ops, label = Tree.set_ops(list, Tree.topmost(list, sel), if l == "h" then "hidden" else "lock")
			if #ops > 0 then
				return { ops = ops, label = label }
			end
		end
	end
	if cmd and shift and not alt and l == "r" and any then
		return { ops = { { op = "replace", ids = top } }, label = "Paste to replace", select_made = true }
	end
	if shift and alt and l == "r" and any then
		return { ops = { { op = "replace_inside", ids = sel } }, label = "Replace inside instance", select_made = true }
	end
	if shift and not cmd and not alt and (l == "h" or l == "v") and any then
		return { ops = { { op = "flip", ids = top, axis = if l == "h" then "x" else "y" } }, label = "Flip" }
	end
	if shift and not cmd and not alt and l == "a" and any then
		return { ops = { { op = "wrap", ids = top, as = "frame", layout = "vertical" } }, label = "Add flex layout", select_made = true }
	end
	if alt and not cmd and not shift and ALIGN[l] and any then
		return { ops = { { op = "align", ids = top, to = ALIGN[l] } }, label = "Align" }
	end
	if not cmd and not alt and not shift and l == "k" and k.key ~= nil and string.lower(tostring(k.key)) == "k" then
		return { run = "scale" }
	end
	local scaling: () -> boolean = ctx.scaling or function()
		return false
	end
	if k.key == "Escape" and scaling() then
		return { run = "scale_done" }
	end
	if k.key == "Enter" and shift and not cmd and any then
		return { select = M.parents(ix, sel) }
	end
	if cmd and not shift and not alt and l == "a" then
		local all = M.all(ix, sel, ctx.root_ok)
		return if all then { select = all } else { select = sel }
	end
	return nil
end

-- ── who wrote the selection last ─────────────────────────────────────────
-- A Design's selection is one keyed state (`design.<did>.selection`) that
-- each tab's and panel's `ui.state` call gets its own handle to, and each
-- read of it is a fresh table (zgx-script value.rs `read`): neither the
-- handle nor the table it reads tells one write from the next. `tracked`
-- wraps a handle (service_source does, where the state is made) so every
-- write through it counts, per key: the count moving is "someone wrote".
local WRITES = {
	set = true, update = true, set_key = true, append = true, patch = true,
	toggle = true, add = true, push = true, insert = true, remove = true,
}
local writes: { [string]: number } = {}
local keys: { [any]: string } = setmetatable({}, { __mode = "k" }) :: any
local owners: { [any]: any } = setmetatable({}, { __mode = "k" }) :: any
local UNTRACKED = {} -- the owner key of a selection given without its handle

function M.tracked(state: any, key: string): any
	local proxy = {}
	setmetatable(proxy, {
		__index = function(_t: any, name: any): any
			local f: any = state[name]
			if type(f) ~= "function" then
				return f
			end
			local call
			if WRITES[name] then
				call = function(_self: any, ...: any): ...any
					writes[key] = (writes[key] or 0) + 1
					return (f :: any)(state, ...)
				end
			else
				call = function(_self: any, ...: any): ...any
					return (f :: any)(state, ...)
				end
			end
			rawset(proxy, name, call)
			return call
		end,
	})
	keys[proxy] = key
	return proxy
end

-- Duplicate as the format's duplicateSelectedNodes (Ctrl+D) and createDuplicates
-- (Alt-drag): afterwards the new top-level copies are selected, by the ids
-- the answer lists (the duplicate op answers one per layer it copied).
-- While the answer is on its way nothing is selected, so a Delete right
-- after can't reach the originals; a refusal selects them again. Either
-- happens only while this Duplicate still owns that empty selection: no
-- newer Duplicate took it (palette or Canvas, any tab on the Design) and,
-- for a tracked selection, nothing wrote it since (a pick, a clear, an
-- agent); and only while the tab is open (`alive`).
--   o.ops, o.label   the edit (one, one undo step)
--   o.send(ops, label, opts)   the editor's edit call (opts.done(ok, res))
--   o.get(), o.set(ids)   the selection; o.state its handle (`tracked`)
function M.duplicate(o: any): boolean
	local before = table.clone(o.get() or {})
	if #before == 0 then
		return false
	end
	local key: any = keys[o.state] or o.state or UNTRACKED
	local token = {}
	o.set({})
	owners[key] = token
	local mark = if type(key) == "string" then writes[key] else nil
	local function owns(): boolean
		if owners[key] ~= token then
			return false -- a newer Duplicate took it
		end
		if type(key) == "string" then
			return writes[key] == mark -- nothing else wrote it since
		end
		return #(o.get() or {}) == 0 -- untracked: still the empty selection
	end
	local settled = false
	local function done(ok: boolean, res: any)
		if settled then
			return
		end
		settled = true
		local alive: (() -> boolean)? = o.alive
		local mine = owns()
		if owners[key] == token then
			owners[key] = nil
		end
		if not mine or (alive and not alive()) then
			return
		end
		if not ok then
			o.set(before)
			return
		end
		local ids = {}
		if type(res) == "table" and type(res.ids) == "table" then
			for _, id in res.ids do
				if type(id) == "string" then
					table.insert(ids, id)
				end
			end
		end
		o.set(ids)
	end
	local ok, err = pcall(o.send, o.ops, o.label, { done = done })
	if not ok then
		done(false, nil)
		error(err, 0)
	end
	return true
end

return M
