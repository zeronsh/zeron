--!strict

local state = require("@app/screens/panel/state")

local M = {}

local CAP = 500
M.store = ui.persist("panel_lanes_seen", {} :: { [string]: number })

local function keep(next: { [string]: number })
	local n = 0
	for _ in next do
		n += 1
	end
	if n > CAP then
		local order: { { id: string, at: number } } = {}
		for k, v in next do
			table.insert(order, { id = k, at = v })
		end
		table.sort(order, function(a, b): boolean
			return a.at < b.at
		end)
		for i = 1, n - CAP do
			next[order[i].id] = nil
		end
	end
	M.store:set(next)
end

function M.mark(id: string, at: number?)
	local now = at or os.time()
	local all = M.store:peek()
	if all[id] == now then
		return
	end
	local next = table.clone(all)
	next[id] = now
	keep(next)
end

function M.mark_all(lanes: { { id: string, at: number? } })
	local now = os.time()
	local all = M.store:peek()
	local next = table.clone(all)
	local changed = false
	for _, l in lanes do
		local at = math.max(now, l.at or 0)
		if all[l.id] ~= at then
			next[l.id] = at
			changed = true
		end
	end
	if changed then
		keep(next)
	end
end

function M.unseen(lane: { id: string, status: string?, at: number? }): boolean
	local k = lane.status
	if k ~= "done" and k ~= "failed" then
		return false
	end
	local at = M.store:get()[lane.id]
	return at == nil or at < (lane.at or 0)
end

local front: { [string]: boolean } = {}
ui.effect(function()
	local now: { [string]: boolean } = {}
	for _, s in state.sessions:get() do
		local active = s.active
		if active then
			for _, t in s.tabs do
				if t.id == active and (t.kind == "side_chat" or t.kind == "subagent") and t.chat then
					now[t.chat] = true
				end
			end
		end
	end
	for id in now do
		if not front[id] then
			M.mark(id)
		end
	end
	for id in front do
		if not now[id] then
			M.mark(id)
		end
	end
	front = now
end)

return M
