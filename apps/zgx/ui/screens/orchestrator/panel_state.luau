-- What a bot's tabs remember, each bot its own, on this device
-- (ui.persist): which of their sections are folded (its Tasks' Needs you,
-- Running, Planned and Done; its Crew's groups). Which tabs are open, which
-- shows and how wide the panel is are the panel's own (screens/panel).
--
--   state.folded(id, key, default)      whether section `key` is folded
--   state.fold(id, key, folded)

local M = {}

-- (`w`, `tab` and `mode`, kept by builds from before: left as they are.)
export type Kept = { folded: { [string]: boolean }? }

-- Every orchestrator's, by id.
M.kept = ui.persist("orch_panel", {} :: { [string]: Kept })

function M.get(id: string?): Kept
	if not id then
		return {}
	end
	return M.kept:get()[id] or {}
end

function M.peek(id: string?): Kept
	if not id then
		return {}
	end
	return M.kept:peek()[id] or {}
end

function M.set(id: string?, field: string, value: any)
	if not id then
		return
	end
	local all = table.clone(M.kept:peek())
	local one = table.clone(all[id] or {}) :: any
	if one[field] == value then
		return
	end
	one[field] = value
	all[id] = one
	M.kept:set(all)
end

function M.folded(id: string?, key: string, default: boolean): boolean
	local f = M.get(id).folded
	local v = f and f[key]
	if v == nil then
		return default
	end
	return v
end

function M.fold(id: string?, key: string, folded: boolean)
	if not id then
		return
	end
	local f = table.clone(M.peek(id).folded or {})
	f[key] = folded
	M.set(id, "folded", f)
end

return M
