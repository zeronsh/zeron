ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()

local EXAMPLES: { [string]: string } = {
	appearance = "@demos/example_appearance",
	orgs = "@demos/example_orgs",
	members = "@demos/example_members",
	plugins = "@demos/example_plugins",
}
local which = ui.state("test_demo", "appearance")

return ui.presence(which, function(name: string): Node
	return (require :: any)(EXAMPLES[name]).demo()
end, { w_full = true, h_full = true })
