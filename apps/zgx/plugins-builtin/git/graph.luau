--!strict

export type Line = {
	a: number,
	b: number,
	from: number,
	to: number,
	color: number,
}

export type Row = { col: number, color: number, lines: { Line }, lanes: number }

local M = {}

function M.layout(commits: { { sha: string, parents: { string } } }): ({ Row }, number)
	local lanes: { string | false } = {}
	local colors: { number } = {}
	local next_color = 0
	local rows: { Row } = {}
	local widest = 1
	local function free_slot(avoid: number?): number
		for j = 1, #lanes + 1 do
			if not lanes[j] and j ~= avoid then
				return j
			end
		end
		return #lanes + 1
	end
	local function new_color(): number
		local c = next_color
		next_color += 1
		return c
	end
	for _, c in commits do
		local lines: { Line } = {}
		local col: number? = nil
		local n = #lanes
		for j = 1, n do
			if lanes[j] == c.sha then
				col = j
				break
			end
		end
		if col == nil then
			col = free_slot()
			colors[col :: number] = new_color()
		end
		local here = col :: number
		for j = 1, math.max(n, here) do
			local w = lanes[j]
			if w then
				if w == c.sha then
					table.insert(lines, { a = j, b = here, from = 0, to = 0.5, color = colors[j] })
				end
			end
		end
		for j = 1, n do
			if lanes[j] == c.sha then
				lanes[j] = false
			end
		end
		local color = colors[here]
		local parents = c.parents
		local opened: { [number]: boolean } = {}
		if #parents == 0 then
			lanes[here] = false
		else
			lanes[here] = parents[1]
			table.insert(lines, { a = here, b = here, from = 0.5, to = 1, color = colors[here] })
			for k = 2, #parents do
				local p = parents[k]
				local into: number? = nil
				for j = 1, #lanes do
					if j ~= here and lanes[j] == p then
						into = j
						break
					end
				end
				if into == nil then
					into = free_slot(here)
					lanes[into :: number] = p
					colors[into :: number] = new_color()
					opened[into :: number] = true
				end
				table.insert(lines, { a = here, b = into :: number, from = 0.5, to = 1, color = colors[into :: number] })
			end
		end
		for j = 1, #lanes do
			local w = lanes[j]
			if w and j ~= here and not opened[j] then
				table.insert(lines, 1, { a = j, b = j, from = 0, to = 1, color = colors[j] })
			end
		end
		while #lanes > 0 and not lanes[#lanes] do
			table.remove(lanes)
		end
		local width = math.max(#lanes, here)
		for _, l in lines do
			width = math.max(width, l.a, l.b)
		end
		widest = math.max(widest, width)
		table.insert(rows, { col = here, color = color, lines = lines, lanes = width })
	end
	return rows, widest
end

return M
