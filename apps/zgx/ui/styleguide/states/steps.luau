-- Steps' states: a flow of three, four and five steps at its first, a
-- middle and its last step.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local function at(n: number): () -> number
	return function()
		return n
	end
end

return function(): { Child }
	local rows: { any } = {}
	for _, count in { 3, 4, 5 } do
		table.insert(rows, {
			label = `{count} steps`,
			h = 32,
			cells = {
				ds.Steps { count = count, current = at(1) },
				ds.Steps { count = count, current = at(math.max(2, count // 2 + 1)) },
				ds.Steps { count = count, current = at(count) },
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix { columns = { "first", "a middle one", "last" }, rows = rows },
		},
	}
end
