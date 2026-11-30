-- A Markdown preview's links go by the chat's pipeline, against the
-- document's folder: `[x](../src/a.rs:12)` opens src/a.rs at line 12, a link
-- to a folder shows it in the tree, `#heading` stays the document's, a link
-- to what isn't there says so. Panel.reveal_dir shows a folder in the tree,
-- a file left open or replaced by none. On the panel in ui/panel_fixture.luau,
-- over the made-up disk of ui/files_stub.luau (`disk_md_preview`: docs/x.md).

local function eventually(app: any, ok: () -> boolean, ms: number?): boolean
	local tries = math.ceil((ms or 15000) / 50)
	for _ = 1, tries do
		if ok() then
			return true
		end
		app:wait('"never shown, only waited past"', { timeout_ms = 50 })
	end
	return ok()
end

local function calls(app: any): string
	return app:state("test_files_calls") or ""
end

local function has_call(app: any, what: string): boolean
	return string.find(calls(app), what, 1, true) ~= nil
end

local function tab_titles(app: any): string
	if not app:has("#panel-strip") then
		return ""
	end
	local out: { string } = {}
	for name in app:tree("#panel-strip"):gmatch('tab "([^"]+)"') do
		table.insert(out, name)
	end
	return table.concat(out, ",")
end

-- The panel on its Files tab, docs/x.md open in it as a preview.
local function open_preview(session: any?): any
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:error()).to_be_nil()
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	if session ~= nil then
		-- (`false`: no chat open, the project's panel alone.)
		app:set_state("test_panel_session", if session == false then nil else session)
		app:frames(10)
		expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	end
	app:command("disk_md_preview")
	app:click("#panel-open-files")
	expect(app:wait('role:treeitem "docs"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "docs"')
	expect(app:wait('role:treeitem "x.md"', { timeout_ms = 15000 })).to_be(true)
	-- (Its row is there as the folder starts to open: opened, then clicked.)
	app:frames(30)
	app:click('role:treeitem "x.md"')
	expect(app:wait('"Title"', { timeout_ms = 15000 })).to_be(true)
	-- (The preview fades in: time passes before it takes a click.)
	app:frames(30)
	return app
end

test("a link to a file at a line, written against the document's folder, opens it there", function()
	local app = open_preview()
	app:click('"the source"')
	-- Resolved with the chat's context and the document's folder, as a link.
	expect(eventually(app, function(): boolean
		return has_call(app, "links:href:../src/a.rs:12")
	end)).to_be(true)
	expect(app:state("test_links_ctx")).to_be("chat-1|-|/proj|/proj/docs|preview")
	-- Its file read, shown in the tab the preview was in (a clean file is replaced).
	expect(eventually(app, function(): boolean
		return has_call(app, "read:src/a.rs")
	end)).to_be(true)
	expect(app:wait('role:textbox "a.rs"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("a.rs")
	-- At its line.
	expect(eventually(app, function(): boolean
		return app:has('role:button "Go to Line"') and string.find(app:text('role:button "Go to Line"'), "Ln 12,", 1, true) ~= nil
	end)).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a link to a folder shows it in the tree, its folders opened, and opens no file", function()
	local app = open_preview()
	-- (src is folded: what's in it isn't shown.)
	expect(app:has('role:treeitem "deep"')).to_be(false)
	app:click('"deep"')
	expect(eventually(app, function(): boolean
		return has_call(app, "links:href:../src/deep/")
	end)).to_be(true)
	expect(app:state("test_links_ctx")).to_be("chat-1|-|/proj|/proj/docs|preview")
	-- Its way opened to it, the document still the one open.
	expect(app:wait('role:treeitem "deep"', { timeout_ms = 15000 })).to_be(true)
	expect(has_call(app, "list:src")).to_be(true)
	expect(has_call(app, "read:src")).to_be(false)
	expect(tab_titles(app)).to_be("x.md")
	expect(app:has('"Title"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a link to a note with an anchor opens the note", function()
	local app = open_preview()
	app:click('"the notes"')
	expect(eventually(app, function(): boolean
		return has_call(app, "read:notes.md")
	end)).to_be(true)
	expect(app:wait('"Notes"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("notes.md")
	expect(app:error()).to_be_nil()
end)

test("a link to a place in the document stays in it: nothing resolved, nothing opened", function()
	local app = open_preview()
	local before = calls(app)
	app:click('"up"')
	app:frames(20)
	expect(calls(app)).to_be(before)
	expect(tab_titles(app)).to_be("x.md")
	expect(app:has('"Title"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a link to what isn't there opens nothing and leaves the document as it was", function()
	local app = open_preview()
	app:click('"no such"')
	expect(eventually(app, function(): boolean
		return has_call(app, "links:href:../src/nope.rs")
	end)).to_be(true)
	app:frames(20)
	expect(has_call(app, "read:src/nope.rs")).to_be(false)
	expect(tab_titles(app)).to_be("x.md")
	expect(app:has('"Title"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a link from the preview of one chat opens in that chat's panel, whichever pane on the folder was built last", function()
	local app = open_preview()
	-- Another chat's pane on the same folder is built after this one's.
	app:command("another_chat_pane")
	app:click('"the source"')
	expect(eventually(app, function(): boolean
		return has_call(app, "links:href:../src/a.rs:12")
	end)).to_be(true)
	expect(app:state("test_links_ctx")).to_be("chat-1|-|/proj|/proj/docs|preview")
	-- Opened in this chat's panel, the tab the preview is in.
	expect(app:wait('role:textbox "a.rs"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("a.rs")
	expect(app:error()).to_be_nil()
end)

test("a link out of the folder opens read-only in the owner's panel, beside the preview", function()
	local app = open_preview()
	app:click('"outside"')
	expect(eventually(app, function(): boolean
		return has_call(app, "read_host:")
	end)).to_be(true)
	expect(app:state("test_links_ctx")).to_be("chat-1|-|/proj|/proj/docs|preview")
	expect(app:wait('"A note kept elsewhere."', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("x.md,notes.md")
	expect(app:error()).to_be_nil()
end)

test("a link to the folder's own top shows the pane at its tree, opening nothing", function()
	local app = open_preview()
	app:click('"root"')
	expect(eventually(app, function(): boolean
		return has_call(app, "links:href:../")
	end)).to_be(true)
	app:frames(20)
	expect(has_call(app, "read:notes.md")).to_be(false)
	expect(tab_titles(app)).to_be("x.md")
	expect(app:has('"Title"')).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("a preview of a chat on another device resolves there: its device goes with the context", function()
	local app = open_preview({ id = "chat-1", cwd = "/proj", device = "mac-2" })
	app:click('"the source"')
	expect(eventually(app, function(): boolean
		return has_call(app, "links:href:../src/a.rs:12")
	end)).to_be(true)
	expect(app:state("test_links_ctx")).to_be("chat-1|mac-2|/proj|/proj/docs|preview")
	expect(app:error()).to_be_nil()
end)

test("a pane with no chat of its own follows links to the folder's files by itself, and nothing resolves", function()
	local app = open_preview(false)
	app:click('"the notes"')
	expect(eventually(app, function(): boolean
		return has_call(app, "read:notes.md")
	end)).to_be(true)
	expect(app:wait('"Notes"', { timeout_ms = 15000 })).to_be(true)
	expect(has_call(app, "links:")).to_be(false)
	expect(tab_titles(app)).to_be("notes.md")
	expect(app:error()).to_be_nil()
end)

test("Panel.reveal_dir shows a folder of the chat in its Files pane: its tab, its way opened, no file opened", function()
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	-- No Files tab yet: one is made, the folder shown in it.
	app:set_state("test_reveal_dir", "src/deep")
	app:command("test.reveal_dir")
	expect(app:wait('role:treeitem "deep"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("Files")
	-- Another time: the same tab, another folder (a trailing / as written).
	app:set_state("test_reveal_dir", "docs/")
	app:command("test.reveal_dir")
	app:frames(30)
	expect(app:has('role:treeitem "docs"')).to_be(true)
	expect(tab_titles(app)).to_be("Files")
	expect(has_call(app, "read:")).to_be(false)
	expect(app:error()).to_be_nil()
end)

-- Where the tree stands and how wide it shows (0: put away).
local function tree_shows(app: any): number
	local text = app:tree("#files-tree-beside")
	local x, w = string.match(text, "^@%d+ [^\n]- (%-?%d+),%-?%d+ (%d+)x%d+")
	return math.max(0, (tonumber(x) or 0) + (tonumber(w) or 0))
end

local function reveal_over_hidden_tree(width: number)
	local app = mount("panel_fixture.luau")
	app:resize(width, 640)
	app:frames(10)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-open-files")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "long.txt"')
	expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:frames(60)
	-- The tree out of the way: put away (wide), or never over the file (narrow).
	if tree_shows(app) > 1 and width > 700 then
		app:click('role:button "Toggle File Tree"')
	end
	expect(eventually(app, function(): boolean
		return tree_shows(app) <= 1
	end)).to_be(true)
	app:set_state("test_reveal_dir", "src")
	app:command("test.reveal_dir")
	expect(eventually(app, function(): boolean
		return tree_shows(app) > 1
	end)).to_be(true)
	-- The file is the one in the tab, as it was.
	expect(tab_titles(app)).to_be("long.txt")
	expect(app:error()).to_be_nil()
end

test("Panel.reveal_dir brings the tree back over a put-away one, and leaves the file open", function()
	reveal_over_hidden_tree(900)
end)

test("Panel.reveal_dir puts the tree over a narrow pane's file, and leaves the file open", function()
	reveal_over_hidden_tree(420)
end)

test("Panel.find_in_files puts a name in the Files pane's filter: its tab, the tree filtered by it", function()
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	-- No Files tab yet: one is made, its tree filtered by the name (which
	-- nothing in the folder has, so no row stays).
	app:set_state("test_find_query", "zzz")
	app:command("test.find_in_files")
	expect(eventually(app, function(): boolean
		return app:has("#file-tree") and app:text("role:textbox") == "zzz"
	end)).to_be(true)
	expect(tab_titles(app)).to_be("Files")
	expect(eventually(app, function(): boolean
		return not app:has('role:treeitem "long.txt"')
	end)).to_be(true)
	-- Another name, the same tab: what has it is shown.
	app:set_state("test_find_query", "long")
	app:command("test.find_in_files")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	expect(app:text("role:textbox")).to_be("long")
	expect(tab_titles(app)).to_be("Files")
	expect(app:error()).to_be_nil()
end)

test("Panel.find_in_files over a pane whose tree is put away brings it back", function()
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-open-files")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:click('role:treeitem "long.txt"')
	expect(app:wait('role:textbox "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:frames(60)
	if tree_shows(app) > 1 then
		app:click('role:button "Toggle File Tree"')
	end
	expect(eventually(app, function(): boolean
		return tree_shows(app) <= 1
	end)).to_be(true)
	app:set_state("test_find_query", "long")
	app:command("test.find_in_files")
	expect(eventually(app, function(): boolean
		return tree_shows(app) > 1
	end)).to_be(true)
	-- The file is the one in the tab, as it was.
	expect(tab_titles(app)).to_be("long.txt")
	expect(app:error()).to_be_nil()
end)

test("Panel.reveal_dir with the folder's own top brings the Files pane to the front and places nothing", function()
	local app = mount("panel_fixture.luau")
	app:resize(900, 640)
	app:frames(10)
	expect(app:wait("#panel-empty", { timeout_ms = 15000 })).to_be(true)
	app:click("#panel-open-files")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	app:command("test.show_terminal")
	expect(eventually(app, function(): boolean
		return tab_titles(app) == "Files,Terminal 1"
	end)).to_be(true)
	app:set_state("test_reveal_dir", "")
	app:command("test.reveal_dir")
	expect(app:wait('role:treeitem "long.txt"', { timeout_ms = 15000 })).to_be(true)
	expect(tab_titles(app)).to_be("Files,Terminal 1")
	expect(app:error()).to_be_nil()
end)
