-- Search fields' states: each size and shape empty, showing the keys that
-- reach it, typed into (its clear button), and counting what it found.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

-- Each cell its own query, so typing in one leaves the others.
local function query(key: string, v: string): State<string>
	return ui.state(`sg_search_field_{key}`, v)
end

local BRANCHES = { "main", "zeron/primitives", "zeron/composer", "zeron/git-pages", "release/0.3" }

local KINDS: { { label: string, size: string, shape: string?, quiet: boolean? } } = {
	{ label = "sm", size = "sm" },
	{ label = "md", size = "md" },
	{ label = "lg", size = "lg" },
	{ label = "pill", size = "md", shape = "pill" },
	{ label = "quiet", size = "md", quiet = true },
}

return function(): { Child }
	local rows: { any } = {}
	for _, kind in KINDS do
		local function field(key: string, v: string, extra: { [string]: any }): Node
			local value = query(`{kind.label}_{key}`, v)
			local p: { [string]: any } = {
				value = value,
				placeholder = "Filter branches",
				size = kind.size,
				shape = kind.shape,
				quiet = kind.quiet,
				w_full = true,
			}
			for k, x in extra do
				p[k] = x
			end
			if extra.results then
				p.results = function(): number
					local q = string.lower(value:get())
					local n = 0
					for _, b in BRANCHES do
						if string.find(b, q, 1, true) then
							n += 1
						end
					end
					return n
				end
			end
			return ds.SearchField(p :: any)
		end
		table.insert(rows, {
			label = kind.label,
			cells = {
				field("empty", "", {}),
				field("keys", "", { shortcut = "cmd+f" }),
				field("typed", "zeron/", {}),
				field("count", "zeron/", { results = true }),
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix { columns = { "empty", "keys", "typed", "count" }, rows = rows, cell_w = 220 },
		},
	}
end
