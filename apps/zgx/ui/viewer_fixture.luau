ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local FileViewer = require("@ds/file_viewer")

local doc = ui.state("test_viewer_doc", {
	path = "src/ds/button.luau",
	state = "ready",
	text = "return 1\n",
	status = "modified",
} :: any)

local function viewer(head: string): Node
	return ui.column {
		id = head,
		w_full = true,
		h = 130,
		FileViewer {
			doc = doc,
			root = "zeron",
			readonly = true,
			head = head :: any,
			w_full = true,
			h_full = true,
		},
	}
end

return ui.column {
	w_full = true,
	h_full = true,
	viewer("line"),
	viewer("stack"),
	viewer("path"),
}
