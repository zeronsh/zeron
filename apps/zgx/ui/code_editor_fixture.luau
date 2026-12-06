-- The code editor (ds/code_editor) on its own, for
-- tests/code_editor_keys.test.luau: a Rust file's text in a state, so a
-- test types and presses keys through the real editor and reads what they
-- made.

local ds = require("@ds")
ds.setup()
local CodeEditor = require("@ds/code_editor")

local text = ui.state("code_editor_fixture_text", "")

return ui.column {
	w_full = true,
	h_full = true,
	CodeEditor { value = text, language = "rust", label = "Code", grow = 1, w_full = true },
}
