-- The code editor's own hands (ds/code_editor), driven through real keys
-- on code_editor_fixture: Enter carries the indent, a step more after an
-- opener; ⌘/ comments the line; ⌘F opens find, which counts the matches;
-- ⌥⌘F replaces them; ⌃G goes to a line; ⌥⌘[ and ⌥⌘] fold and open a block.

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

test("⌃G goes to a line; ⌥⌘[ folds the block and ⌥⌘] opens it; ⌥⌘F replaces every match", function()
	local app = mount("code_editor_fixture.luau")
	app:resize(800, 600)
	app:set_state("code_editor_fixture_text", "fn add() {\n    let a = 1;\n    let b = a;\n}\n")
	app:frames(4)
	app:click("#code-editor")
	app:frames(2)
	-- To line 1, where the block opens.
	app:key("ctrl+g")
	app:frames(4)
	app:type('role:textbox "Line"', "1")
	app:key("Enter")
	app:frames(4)
	expect(app:has('"Ln 1, Col 1"')).to_be(true)
	-- Folded, its lines leave the view and the text stays.
	expect(app:has('"    let b = a;"')).to_be(true)
	-- (Its blocks are scanned a moment after the text settles.)
	app:frames(90)
	app:key("cmd+alt+[")
	app:frames(30)
	expect(app:has('"    let b = a;"')).to_be(false)
	expect(text(app)).to_be("fn add() {\n    let a = 1;\n    let b = a;\n}\n")
	app:key("cmd+alt+]")
	app:frames(30)
	expect(app:has('"    let b = a;"')).to_be(true)
	-- Find and replace, through the bar.
	app:key("cmd+alt+f")
	app:frames(4)
	app:type('role:textbox "Find"', "let")
	app:frames(4)
	expect(app:has('"1 of 2"')).to_be(true)
	app:type('role:textbox "Replace"', "var")
	app:frames(2)
	app:click('role:button "All"')
	app:frames(4)
	expect(text(app)).to_be("fn add() {\n    var a = 1;\n    var b = a;\n}\n")
end)
