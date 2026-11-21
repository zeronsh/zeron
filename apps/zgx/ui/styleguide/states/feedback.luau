-- Empty states and progress: an empty state at each size with a title
-- alone, a body and actions, then the bar and the ring in each tone and
-- size, empty, part way, full and working (no value).
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local function at(v: number): () -> number?
	return function()
		return v
	end
end

-- Each column's value: none is work of unknown size.
local VALUES: { (() -> number?)? } = { at(0), at(0.42), at(1), nil }
local COLUMNS = { "empty", "42%", "full", "working" }

return function(): { Child }
	local empties: { any } = {}
	for _, size in { "md", "sm" } do
		local s = size :: any
		table.insert(empties, {
			label = size,
			h = if size == "md" then 280 else 230,
			cells = {
				ds.EmptyState { size = s, icon = "pull-request", title = "No pull requests" },
				ds.EmptyState {
					size = s,
					icon = "check-circle",
					title = "Nothing to commit",
					body = "The working tree is clean.",
				},
				ds.EmptyState {
					size = s,
					icon = "search",
					title = "No matches",
					body = "Try another word.",
					action = { label = "Clear filter" },
					secondary = { label = "Learn more" },
				},
			},
		})
	end

	local bars: { any } = {}
	local function bar_row(label: string, props: { [string]: any })
		local cells: { Child } = {}
		for i = 1, #COLUMNS do
			local p = table.clone(props)
			p.value = VALUES[i]
			p.w_full = true
			table.insert(cells, ds.ProgressBar(p :: any))
		end
		table.insert(bars, { label = label, h = 32, cells = cells })
	end
	for _, tone in { "accent", "info", "success", "warning", "danger", "neutral" } do
		bar_row(tone, { tone = tone })
	end
	for _, size in { "thin", "regular", "thick" } do
		bar_row(size, { size = size })
	end

	local rings: { any } = {}
	local function ring_row(label: string, props: { [string]: any })
		local cells: { Child } = {}
		for i = 1, #COLUMNS do
			local p = table.clone(props)
			p.value = VALUES[i]
			table.insert(cells, ds.ProgressRing(p :: any))
		end
		table.insert(rings, { label = label, h = 44, cells = cells })
	end
	for _, tone in { "accent", "info", "success", "warning", "danger", "neutral" } do
		ring_row(tone, { tone = tone })
	end
	for _, size in { 16, 24, 32 } do
		ring_row(`{size}`, { size = size })
	end

	return {
		specimen.Set {
			specimen.Matrix { columns = { "title", "a body", "a body, actions" }, rows = empties, cell_w = 300 },
		},
		specimen.Set {
			specimen.Matrix { columns = COLUMNS, rows = bars, cell_w = 200 },
		},
		specimen.Set {
			specimen.Matrix { columns = COLUMNS, rows = rings },
		},
	}
end
