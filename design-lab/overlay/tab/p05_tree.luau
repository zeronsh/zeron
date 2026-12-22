--!strict
-- Lane 05 (031): the Layers tree's rules, as the format's layer list. Pure (no ui):
-- tab/layers.luau hands its rows (as shown, top to bottom) and the tree's
-- nodes ({ id, p, t, hidden, lock }).
--
-- - click: Ctrl or Cmd toggles a row, Shift adds the rows from the first
--   selected one to this one, a plain click selects the row alone;
-- - drag: a selected row carries the whole selection (its topmost layers,
--   in row order), another row only itself; drops go to one
--   `layers_move` edit (engine/p05_arrange.luau), refused onto the dragged
--   layers or inside them;
-- - the eye and the lock: on a selected row they set every selected layer
--   (shown if any is hidden, else hidden; unlocked if any is locked...), on
--   another row that row alone; one edit, one undo step.

local M = {}

type Row = { id: string, n: any }

local by_cache: { [any]: { [string]: any } } = setmetatable({}, { __mode = "k" }) :: any

-- Tree nodes by id (cached per tree list).
function M.by_id(list: { any }): { [string]: any }
	local got = by_cache[list]
	if got then
		return got
	end
	local out: { [string]: any } = {}
	for _, n in list do
		out[n.id] = n
	end
	by_cache[list] = out
	return out
end

local function has(list: { string }, id: string): boolean
	return table.find(list, id) ~= nil
end

-- The selection after a click on row `id` (`e`: shift, ctrl, cmd, meta).
function M.click(sel: { string }, rows: { Row }, id: string, e: any): { string }
	local toggle = e.ctrl == true or e.cmd == true or e.meta == true
	if toggle then
		local out = table.clone(sel)
		local at = table.find(out, id)
		if at then
			table.remove(out, at)
		else
			table.insert(out, id)
		end
		return out
	end
	if e.shift == true then
		if has(sel, id) then
			return sel
		end
		local first = sel[1]
		local a, b = 0, 0
		for i, r in rows do
			if r.id == id then
				a = i
			end
			if first and r.id == first then
				b = i
			end
		end
		if a == 0 or b == 0 then
			return { id }
		end
		local out = table.clone(sel)
		for i = math.min(a, b), math.max(a, b) do
			local rid = rows[i].id
			if not has(out, rid) then
				table.insert(out, rid)
			end
		end
		return out
	end
	return { id }
end

-- Whether `id` sits under one of `set` (by the tree's parents).
local function under(by: { [string]: any }, id: string, set: { [string]: boolean }): boolean
	local n = by[id]
	local guard = 0
	while n and n.p and guard < 512 do
		if set[n.p] then
			return true
		end
		n = by[n.p]
		guard += 1
	end
	return false
end

-- What a drag from row `id` carries: the selection's topmost layers in row
-- order when the row is selected, else the row alone.
function M.dragged(sel: { string }, rows: { Row }, list: { any }, id: string): { string }
	if not has(sel, id) then
		return { id }
	end
	local by = M.by_id(list)
	local set: { [string]: boolean } = {}
	for _, s in sel do
		set[s] = true
	end
	local out = {}
	local seen: { [string]: boolean } = {}
	for _, r in rows do
		if set[r.id] and not under(by, r.id, set) then
			table.insert(out, r.id)
			seen[r.id] = true
		end
	end
	-- (selected layers in closed rows: after the shown ones)
	for _, s in sel do
		if not seen[s] and by[s] and not under(by, s, set) then
			table.insert(out, s)
		end
	end
	return out
end

-- Only frames hold layers (an Instance's come from its Component).
function M.container(n: any): boolean
	return n ~= nil and n.t == "frame" and not string.find(n.id, "/", 1, true)
end

-- A drop of `payload` on row node `n`: not on a dragged layer or inside one,
-- nor inside an Instance.
function M.can_drop(payload: any, n: any, list: { any }): boolean
	if type(payload) ~= "table" then
		return false
	end
	local ids = if type(payload.layers) == "table" then payload.layers elseif payload.layer then { payload.layer } else nil
	if not ids or #ids == 0 then
		return false
	end
	if string.find(n.id, "/", 1, true) then
		return false
	end
	local set: { [string]: boolean } = {}
	for _, id in ids do
		if type(id) ~= "string" or string.find(id, "/", 1, true) then
			return false
		end
		set[id] = true
	end
	if set[n.id] then
		return false
	end
	return not under(M.by_id(list), n.id, set)
end

-- Where a drag over a row at `y` (of `h`) lands.
function M.where(n: any, y: number, h: number): string
	local where = if y < 8 then "before" elseif y > h - 8 then "after" else "in"
	if where == "in" and not M.container(n) then
		where = if y < h / 2 then "before" else "after"
	end
	return where
end

-- The edit for a drop.
function M.drop_op(payload: any, target: string, where: string): ({ any }, string)
	local ids = if type(payload.layers) == "table" then payload.layers else { payload.layer }
	local many = #ids > 1
	local label = if where == "in" then (if many then `Move {#ids} layers into` else "Move into") else (if many then `Move {#ids} layers` else "Move")
	return { { op = "layers_move", ids = ids, target = target, where = where } }, label
end

-- Whether a layer or one of its parents is locked.
function M.locked_above(list: { any }, n: any): boolean
	local by = M.by_id(list)
	local p = n.p and by[n.p]
	local guard = 0
	while p and guard < 512 do
		if p.lock then
			return true
		end
		p = p.p and by[p.p]
		guard += 1
	end
	return false
end

-- The eye ("hidden") or the lock ("lock") on row node `n`: the selection's
-- topmost layers when the row is selected, else the row; any off turns all
-- on (shown / unlocked), else all off. Returns the ops and the label.
function M.toggle_ops(sel: { string }, rows: { Row }, list: { any }, n: any, what: string): ({ any }, string)
	local ids = M.dragged(sel, rows, list, n.id)
	return M.set_ops(list, ids, what)
end

function M.set_ops(list: { any }, ids: { string }, what: string): ({ any }, string)
	local by = M.by_id(list)
	local any_on = false
	for _, id in ids do
		local m = by[id]
		if m and m[what] then
			any_on = true
		end
	end
	local ops = {}
	for _, id in ids do
		local props: { [string]: any }
		if what == "hidden" then
			props = { enabled = if any_on then "__null" else false }
		else
			props = { locked = if any_on then "__null" else true }
		end
		table.insert(ops, { op = "update", id = id, props = props })
	end
	local count = if #ids > 1 then ` {#ids} layers` else ""
	local label
	if what == "hidden" then
		label = (if any_on then "Show" else "Hide") .. count
	else
		label = (if any_on then "Unlock" else "Lock") .. count
	end
	return ops, label
end

-- The selection's topmost ids in tree order (for the keys: no rows needed).
function M.topmost(list: { any }, sel: { string }): { string }
	local by = M.by_id(list)
	local set: { [string]: boolean } = {}
	for _, s in sel do
		set[s] = true
	end
	local out = {}
	for _, s in sel do
		if by[s] and not under(by, s, set) then
			table.insert(out, s)
		end
	end
	return out
end

return M
