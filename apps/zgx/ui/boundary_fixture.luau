ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local boundary = require("@app/screens/shell/boundary")

boundary.on_fail(function(module: string, _why: string): Node?
	if module == "@app/screens/shell/templated" then
		return ui.text { id = "built-in", "The built-in screen" }
	end
	return nil
end)

ui.command {
	id = "rebuild",
	title = "Make the templated screen again",
	run = function()
		boundary.rebuild("@app/screens/shell/templated")
	end,
}

return ui.column {
	w_full = true,
	h_full = true,
	ui.column { id = "missing", h = 200, boundary.screen("Missing", "@app/screens/shell/nowhere", function(m): Node
		return m.View()
	end) },
	ui.column { id = "throws", h = 200, boundary.screen("Throws", "@app/screens/shell/boundary", function(): Node
		error("a template that throws")
	end) },
	ui.column { id = "templated", h = 100, boundary.screen("Templated", "@app/screens/shell/templated", function(m): Node
		return m.View()
	end) },
	ui.text { id = "beside", "Still here" },
}
