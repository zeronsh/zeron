local ds = require("@ds")
ds.setup()

local light = ui.state("github_fixture.light", false)

return ui.column {
	id = "root",
	w_full = true,
	h_full = true,
	theme = function(): string
		return if light:get() then "zeron-light" else "zeron-dark"
	end,
	bg = "$zeron.window",
	ui.column {
		w_full = true,
		h_full = true,
		provide = { page = { id = "pulls", title = "Pull requests" }, panel = { page = { plugin = "github", id = "pulls" } } },
		ui.column { id = "slot", class = "plugin-page plugin-github", w_full = true, h_full = true, ui.text { "placeholder" } },
	},
}
