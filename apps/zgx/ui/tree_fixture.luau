ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local FileTree = require("@ds/file_tree")

local lines: { string } = {}
for i = 1, 30 do
	table.insert(lines, `alpha/a{string.format("%02d", i)}.txt\t10\t`)
end
for i = 1, 30 do
	table.insert(lines, `alpha/beta/b{string.format("%02d", i)}.txt\t10\t`)
end
table.insert(lines, "zeta.txt\t10\t")
local model = FileTree.lines("fixture", table.concat(lines, "\n"))

return ui.column {
	w_full = true,
	h_full = true,
	FileTree {
		id = "tree",
		model = model,
		active = ui.state("test_tree_active", "alpha/beta/b30.txt" :: string?) :: any,
		offset = ui.state("test_tree_offset", 0) :: any,
		w_full = true,
		grow = 1,
	},
}
