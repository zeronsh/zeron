-- The lexers' checks (demos/syntax_tests), run in the app's own Luau for
-- tests/syntax_lexers.test.luau: what they came to is a state and a line.

local ds = require("@ds")
ds.setup()
local checks = require("@demos/syntax_tests")

local result = checks.run()
local failed = ui.state("syntax_checks_failed", table.concat(result.failed, "\n"))
local passed = ui.state("syntax_checks_passed", result.passed)

return ui.column {
	ui.text {
		function(): string
			return `{passed:get()} passed`
		end,
	},
	ui.text {
		function(): string
			return failed:get()
		end,
	},
}
