test("footnotes ui: renders superscript markers, appendix bodies, and accessible backlinks without firing open", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(800, 500)
	app:frames(20)
	expect(app:error()).to_be_nil()

	local tree = app:tree("#fn-doc")
	expect(tree).to_contain("¹")
	expect(tree).to_contain("²")
	expect(tree).to_contain("Footnote one body.")
	expect(tree).to_contain("return 42")
	expect(tree).to_contain("↩")
	expect(app:has('#fn-doc >> role:button "Footnote 1"')).to_be(true)
	expect(app:has('#fn-doc >> role:button "Footnote 2"')).to_be(true)
	expect(app:has('#fn-doc >> role:button "Back to reference 1"')).to_be(true)
	expect(app:has('#fn-doc >> role:button "Back to reference 2"')).to_be(true)

	app:click('#fn-doc >> role:button "Footnote 1"')
	app:frames(5)
	expect(#app:state("fn_ui.opened")).to_be(0)
end)

local function find_line(tree: string, needle: string): (string?, number?)
	for line in tree:gmatch("[^\n]+") do
		if line:find(needle, 1, true) then
			local id = line:match("@(%d+)")
			local _, y = line:match(" (%-?[%d.]+),(%-?[%d.]+) ")
			return id, tonumber(y)
		end
	end
	return nil, nil
end

local function long_doc(): string
	local parts = {
		"Start paragraph citing first[^1] and second[^2].",
	}
	for i = 1, 10 do
		table.insert(parts, `Upper filler paragraph {i}: enough words to wrap and push content well past the overscan window when rendered in a compact viewport.`)
	end
	table.insert(parts, "Middle paragraph citing first again[^1].")
	for i = 1, 10 do
		table.insert(parts, `Lower filler paragraph {i}: enough words to wrap and push the footnote appendix far below the visible viewport height.`)
	end
	table.insert(parts, "[^1]: Bottom footnote one text.")
	table.insert(parts, "[^2]: Bottom footnote two text.")
	return table.concat(parts, "\n\n")
end

test("footnotes ui: two-way jump returns to last-clicked citation, falls back to first, preserves nodes, and isolates instances", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(800, 320)
	app:set_state("motion_reduce", true)
	app:set_state("fn_ui.show_other", true)
	app:set_state("fn_ui.doc", long_doc())
	app:frames(25)
	expect(app:error()).to_be_nil()

	local _, fn1_y0 = find_line(app:tree("#fn-doc"), "Bottom footnote one text.")
	expect(fn1_y0).never.to_be_nil()
	expect((fn1_y0 :: number) >= 320).to_be(true)

	-- Scroll down until the second citation (Middle paragraph) is inside the viewport.
	for _ = 1, 12 do
		local _, mid_y = find_line(app:tree("#fn-doc"), "Middle paragraph citing first again")
		if mid_y and mid_y >= 0 and mid_y < 280 then
			break
		end
		app:scroll("#fn-scroll", 120)
		app:frames(5)
	end
	local mid_id_before, mid_y_before = find_line(app:tree("#fn-doc"), "Middle paragraph citing first again")
	expect(mid_id_before).never.to_be_nil()
	expect((mid_y_before :: number) >= 0 and (mid_y_before :: number) < 320).to_be(true)

	-- Click the second citation of footnote 1 in #fn-doc (and verify #fn-other is untouched).
	local _, other_y_before = find_line(app:tree("#fn-other"), "Other document note.")
	app:click('#fn-doc >> role:button "Footnote 1"[2]')
	app:frames(10)

	local _, fn1_y1 = find_line(app:tree("#fn-doc"), "Bottom footnote one text.")
	expect(fn1_y1).never.to_be_nil()
	expect((fn1_y1 :: number) >= 0 and (fn1_y1 :: number) < 320).to_be(true)

	local _, other_y_after = find_line(app:tree("#fn-other"), "Other document note.")
	expect(other_y_after).to_be(other_y_before)

	-- Click backlink on footnote 1: must return to the second citation (Middle paragraph), keeping its node id.
	app:click('#fn-doc >> role:button "Back to reference 1"')
	app:frames(45)

	local mid_id_after, mid_y_after = find_line(app:tree("#fn-doc"), "Middle paragraph citing first again")
	expect(mid_id_after).to_be(mid_id_before)
	expect((mid_y_after :: number) >= 0 and (mid_y_after :: number) < 320).to_be(true)

	-- Scroll manually to bottom and click Back to reference 2 (never clicked from body): must fall back to Start paragraph.
	for _ = 1, 20 do
		local _, fn2_y = find_line(app:tree("#fn-doc"), "Bottom footnote two text.")
		if fn2_y and fn2_y >= 0 and fn2_y < 300 then
			break
		end
		app:scroll("#fn-scroll", 200)
		app:frames(5)
	end
	app:click('#fn-doc >> role:button "Back to reference 2"')
	app:frames(45)

	local _, start_y = find_line(app:tree("#fn-doc"), "Start paragraph citing first")
	expect(start_y).never.to_be_nil()
	expect((start_y :: number) >= 0 and (start_y :: number) < 320).to_be(true)
end)

test("footnotes ui: windowed two-stage jump mounts off-screen chunks and scrolls both ways", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(640, 320)
	app:set_state("motion_reduce", true)
	local parts = { "Start paragraph citing first[^1]." }
	for i = 1, 34 do
		table.insert(parts, `Window filler paragraph {i}: enough text to span multiple lines and ensure distant chunks drop past the overscan margin.`)
	end
	table.insert(parts, "[^1]: Bottom footnote one text.")
	app:set_state("fn_ui.win_doc", table.concat(parts, "\n\n"))
	app:set_state("fn_ui.show_window", true)
	app:frames(30)
	expect(app:error()).to_be_nil()

	-- Chunk 1 is visible at top while the bottom footnote chunk is held off-screen (>600px overscan).
	expect(app:has('#fn-win-doc >> role:button "Footnote 1"')).to_be(true)
	local _, f0 = find_line(app:tree("#fn-win-doc"), "Bottom footnote one text.")
	expect(f0).to_be_nil()

	app:click('#fn-win-doc >> role:button "Footnote 1"')
	app:frames(25)

	local _, fn1_y = find_line(app:tree("#fn-win-doc"), "Bottom footnote one text.")
	expect(fn1_y).never.to_be_nil()
	expect((fn1_y :: number) >= 0 and (fn1_y :: number) < 320).to_be(true)
	-- Chunk 1 is now unmounted (past the 600px overscan above the bottom chunk).
	local _, s1 = find_line(app:tree("#fn-win-doc"), "Start paragraph citing first")
	expect(s1).to_be_nil()

	-- Click backlink to remount Chunk 1 and scroll back without focus-restore yanking scroll.
	app:click('#fn-win-doc >> role:button "Back to reference 1"')
	app:frames(25)

	local _, start_y = find_line(app:tree("#fn-win-doc"), "Start paragraph citing first")
	expect(start_y).never.to_be_nil()
	expect((start_y :: number) >= 0 and (start_y :: number) < 320).to_be(true)
end)

test("footnotes ui: streaming reply promotes footnote live once definition arrives", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(700, 400)
	app:set_state("fn_ui.show_stream", true)
	app:frames(20)
	expect(app:error()).to_be_nil()

	expect(app:tree("#fn-stream-doc")).to_contain("Streaming body[^1].")
	expect(app:has('#fn-stream-doc >> role:button "Footnote 1"')).to_be(false)

	app:set_state("fn_ui.stream_doc", "Streaming body[^1].\n\n[^1]: Streamed note body.")
	app:frames(20)
	expect(app:error()).to_be_nil()

	local tree = app:tree("#fn-stream-doc")
	expect(tree).to_contain("¹")
	expect(tree).to_contain("Streamed note body.")
	expect(tree).never.to_contain("[^1]:")
	expect(app:has('#fn-stream-doc >> role:button "Footnote 1"')).to_be(true)
	expect(app:has('#fn-stream-doc >> role:button "Back to reference 1"')).to_be(true)
end)

test("footnotes ui: FileViewer toggles exact source-order checkboxes when a footnote with tasks precedes a body task", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(800, 500)
	app:set_state("fn_ui.show_viewer", true)
	app:frames(25)
	expect(app:error()).to_be_nil()

	-- Body task renders first (checkbox 1), footnote task renders second (checkbox 2).
	expect(app:has('#fn-viewer >> role:checkbox "Done"[1]')).to_be(true)
	expect(app:has('#fn-viewer >> role:checkbox "Done"[2]')).to_be(true)

	-- Clicking the body task must toggle `- [ ] body task[^1]` in raw source, NOT `- [ ] note task`!
	app:click('#fn-viewer >> role:checkbox "Done"[1]')
	app:frames(15)
	app:click('#fn-viewer >> role:radio "Source"')
	app:frames(15)
	expect(app:text('#fn-viewer >> role:textbox')).to_be("[^1]:\n    - [ ] note task\n\n- [x] body task[^1]\n")

	-- Switch back to Preview and click the footnote task: must toggle `- [ ] note task` in raw source.
	app:click('#fn-viewer >> role:radio "Preview"')
	app:frames(15)
	app:click('#fn-viewer >> role:checkbox "Done"[2]')
	app:frames(15)
	app:click('#fn-viewer >> role:radio "Source"')
	app:frames(15)
	expect(app:text('#fn-viewer >> role:textbox')).to_be("[^1]:\n    - [x] note task\n\n- [x] body task[^1]\n")
end)

test("footnotes ui: partial Find match inside a multi-digit superscript keeps the citation atomic", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(800, 500)
	local refs = {}
	local defs = {}
	for i = 1, 10 do
		table.insert(refs, `Item {i}[^n{i}]`)
		table.insert(defs, `[^n{i}]: Note body {i}.`)
	end
	app:set_state("fn_ui.doc", table.concat(refs, " ") .. "\n\n" .. table.concat(defs, "\n"))
	app:set_state("fn_ui.find_query", "⁰")
	app:frames(25)
	expect(app:error()).to_be_nil()

	local count10 = 0
	for line in app:tree("#fn-doc"):gmatch("[^\n]+") do
		if line:find('button "Footnote 10"', 1, true) then
			count10 += 1
		end
	end
	expect(count10).to_be(1)
end)

test("footnotes ui: drag-selecting across a citation under SelectionMenu copies the prose with its superscript", function()
	local app = mount("markdown_footnotes_ui_fixture.luau")
	app:resize(800, 400)
	app:set_state("fn_ui.doc", "Hello[^1] world.\n\nAfter.\n\n[^1]: Note.")
	app:frames(20)
	expect(app:error()).to_be_nil()

	-- Drag across the paragraph containing the citation into the next paragraph and copy.
	app:drag('#fn-doc >> ~"Hello"', '#fn-doc >> ~"After."')
	app:frames(5)
	app:command("copy")
	app:frames(5)
	expect(app:clipboard()).to_contain("¹ world.")
end)
