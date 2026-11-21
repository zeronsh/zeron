-- The code editor's own hands (ds/code_editor), driven through real keys
-- on code_editor_fixture: Enter carries the indent, a step more after an
-- opener; ⌘/ comments the line; ⌘F opens find, which counts the matches.

local function text(app: any): string
	return app:state("code_editor_fixture_text")
end

test("Enter after an opener indents a step; ⌘/ comments the line; ⌘F finds", function()
	local app = mount("code_editor_fixture.luau")
	app:resize(800, 600)
	app:type("#code-editor", "fn main() {")
	app:key("Enter")
	app:frames(2)
	expect(text(app)).to_be("fn main() {\n    ")
	app:type("#code-editor", "let a = 1;")
	app:key("cmd+/")
	app:frames(2)
	expect(text(app)).to_be("fn main() {\n    // let a = 1;")
	app:key("Enter")
	app:frames(2)
	expect(text(app)).to_be("fn main() {\n    // let a = 1;\n    ")
	app:key("cmd+f")
	app:frames(4)
	app:type('role:textbox "Find"', "a")
	app:frames(4)
	-- "a" in "main" and in "a = 1".
	expect(app:has('"1 of 2"')).to_be(true)
end)
