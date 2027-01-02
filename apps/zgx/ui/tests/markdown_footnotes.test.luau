local function parse_case(text: string, opts: any?, query: string?): { [string]: any }
	local app = mount("markdown_footnotes_fixture.luau")
	app:set_state("fn.req", { text = text, opts = opts, query = query })
	app:command("parse")
	expect(app:error()).to_be_nil()
	return app:state("fn.res")
end

test("footnotes: parses a basic GFM reference and definition into a typed citation and appendix block", function()
	local r = parse_case("Hello[^1].\n\n[^1]: First note.")
	local blocks = r.blocks
	expect(#blocks).to_be(2)

	local p = blocks[1]
	expect(p.t).to_be("p")
	expect(#p.s).to_be(3)
	expect(p.s[1].x).to_be("Hello")
	expect(p.s[2].x).to_be("¹")
	expect(p.s[2].a).to_be_nil()
	expect(p.s[2].fn).never.to_be_nil()
	expect(p.s[2].fn.n).to_be(1)
	expect(p.s[2].fn.occ).to_be(1)
	expect(p.s[3].x).to_be(".")

	local fn = blocks[2]
	expect(fn.t).to_be("footnote")
	expect(fn.n).to_be(1)
	expect(fn.label).to_be("1")
	expect(fn.first).to_be(true)
	expect(fn.refs).to_be(1)
	expect(#fn.blocks).to_be(1)
	expect(fn.blocks[1].t).to_be("p")
	expect(fn.blocks[1].s[1].x).to_be("First note.")
end)

test("footnotes: numbers by first reference, handles repeated refs, named and case-variant labels, and def-before-ref", function()
	local src = table.concat({
		"[^a]: Defined first.",
		"",
		"Body cites [^Note], then [^a], then [^NOTE] again.",
		"",
		"[^note]: Defined second.",
	}, "\n")
	local blocks = parse_case(src).blocks
	expect(#blocks).to_be(3)

	local p = blocks[1]
	expect(p.t).to_be("p")
	local cites = {}
	for _, r in p.s do
		if r.fn then
			table.insert(cites, { x = r.x, n = r.fn.n, occ = r.fn.occ })
		end
	end
	expect(#cites).to_be(3)
	expect(cites[1].x).to_be("¹")
	expect(cites[1].n).to_be(1)
	expect(cites[1].occ).to_be(1)
	expect(cites[2].x).to_be("²")
	expect(cites[2].n).to_be(2)
	expect(cites[2].occ).to_be(1)
	expect(cites[3].x).to_be("¹")
	expect(cites[3].n).to_be(1)
	expect(cites[3].occ).to_be(2)

	expect(blocks[2].t).to_be("footnote")
	expect(blocks[2].n).to_be(1)
	expect(blocks[2].first).to_be(true)
	expect(blocks[2].refs).to_be(2)
	expect(blocks[2].blocks[1].s[1].x).to_be("Defined second.")

	expect(blocks[3].t).to_be("footnote")
	expect(blocks[3].n).to_be(2)
	expect(blocks[3].first).to_be(false)
	expect(blocks[3].refs).to_be(1)
	expect(blocks[3].blocks[1].s[1].x).to_be("Defined first.")
end)

test("footnotes: parses multi-line, multi-paragraph, CRLF, tab-indented, nested lists/quotes, and stops at unindented prose after blank line", function()
	local src = table.concat({
		"First paragraph[^1].",
		"[^1]: Line one",
		"lazy line two.",
		"",
		"    Second paragraph.",
		"",
		"\t- nested item",
		"\t> nested quote",
		"",
		"Trailing prose after definition.",
	}, "\r\n")
	local blocks = parse_case(src).blocks
	expect(#blocks).to_be(3)
	expect(blocks[1].t).to_be("p")
	expect(blocks[2].t).to_be("p")
	expect(blocks[2].s[1].x).to_be("Trailing prose after definition.")

	local fn = blocks[3]
	expect(fn.t).to_be("footnote")
	expect(#fn.blocks).to_be(4)
	expect(fn.blocks[1].t).to_be("p")
	expect(fn.blocks[1].s[1].x).to_be("Line one lazy line two.")
	expect(fn.blocks[2].t).to_be("p")
	expect(fn.blocks[2].s[1].x).to_be("Second paragraph.")
	expect(fn.blocks[3].t).to_be("ul")
	expect(fn.blocks[4].t).to_be("quote")
end)

test("footnotes: preserves block boundary when stripping a definition between two lists", function()
	local src = table.concat({
		"- first[^1]",
		"[^1]: note",
		"- second",
	}, "\n")
	local blocks = parse_case(src).blocks
	expect(#blocks).to_be(3)
	expect(blocks[1].t).to_be("ul")
	expect(#blocks[1].items).to_be(1)
	expect(blocks[2].t).to_be("ul")
	expect(#blocks[2].items).to_be(1)
	expect(blocks[3].t).to_be("footnote")
end)

test("footnotes: keeps unreferenced single-word definitions visible and leaves undefined refs literal", function()
	local only_orphan = parse_case("Intro.\n\n[^draft]: TODO").blocks
	expect(#only_orphan).to_be(2)
	expect(only_orphan[2].t).to_be("p")
	expect(only_orphan[2].s[1].x).to_be("[^draft]: TODO")

	local mixed = parse_case("Used[^1] and [^missing].\n\n[^1]: Real note.\n\n[^orphan]: TODO").blocks
	expect(#mixed).to_be(3)
	expect(mixed[1].t).to_be("p")
	local body_text = ""
	for _, r in mixed[1].s do
		body_text ..= r.x
	end
	expect(body_text).to_be("Used¹ and [^missing].")
	expect(mixed[2].t).to_be("p")
	expect(mixed[2].s[1].x).to_be("[^orphan]: TODO")
	expect(mixed[3].t).to_be("footnote")
	expect(mixed[3].n).to_be(1)
end)

test("footnotes: resolves document-wide link reference definitions inside footnote bodies", function()
	local src = table.concat({
		"Read the note[^1].",
		"",
		"[guide]: /docs/guide",
		"",
		"[^1]: See the [manual][guide] for details.",
	}, "\n")
	local blocks = parse_case(src).blocks
	expect(#blocks).to_be(2)
	local fn = blocks[2]
	expect(fn.t).to_be("footnote")
	local found_link = nil
	for _, r in fn.blocks[1].s do
		if r.x == "manual" then
			found_link = r.a
		end
	end
	expect(found_link).to_be("/docs/guide")
end)

test("footnotes: ignores fenced/indented code, inline code, escaped brackets, link destinations, math, and authored fake links", function()
	local src = table.concat({
		"Real[^1], escaped \\[^1], double \\\\[^1], triple \\\\\\[^1], code `[^1]` and ``a ` [^1]``.",
		"",
		"Link [text](https://ex.com/[^1]), link-text [^1](https://ex.com), fake [¹](zeron-footnote:1:1).",
		"",
		"Math $x[^a]$ stays math.",
		"",
		"$$",
		"y[^a] = 1",
		"[^b]: not a def",
		"$$",
		"",
		"```md",
		"Inside fence[^1].",
		"[^f]: fenced def",
		"```",
		"",
		"    indented[^1]",
		"    [^ind]: indented def",
		"",
		"[^1]: Actual note.",
		"[^a]: Should stay orphan because only in math.",
	}, "\n")
	local blocks = parse_case(src).blocks

	-- Only [^1] should become a footnote block (with 2 occurrences: Real[^1] and double \\[^1]).
	local fn_blocks = {}
	for _, b in blocks do
		if b.t == "footnote" then
			table.insert(fn_blocks, b)
		end
	end
	expect(#fn_blocks).to_be(1)
	expect(fn_blocks[1].n).to_be(1)
	expect(fn_blocks[1].label).to_be("1")
	expect(fn_blocks[1].refs).to_be(2)

	-- Paragraph 1 has exactly 2 footnote runs (Real[^1] and \\[^1]), and code spans keep literal [^1].
	local p1_cites = 0
	for _, r in blocks[1].s do
		if r.fn then
			p1_cites += 1
		end
	end
	expect(p1_cites).to_be(2)

	-- Paragraph 2 keeps all 3 links as normal links (no r.fn).
	local p2_links = {}
	for _, r in blocks[2].s do
		expect(r.fn).to_be_nil()
		if r.a then
			table.insert(p2_links, r.a)
		end
	end
	expect(#p2_links).to_be(3)
	expect(p2_links[3]).to_be("zeron-footnote:1:1")

	-- Paragraph 3 keeps $x[^a]$ as a math code run, not a footnote.
	local math_run = nil
	for _, r in blocks[3].s do
		expect(r.fn).to_be_nil()
		if r.c then
			math_run = r.x
		end
	end
	expect(math_run).to_be("$x[^a]$")

	-- Orphan [^a] stays visible as plain text paragraph before the footnote block.
	local saw_orphan_a = false
	for _, b in blocks do
		if b.t == "p" and b.s[1] and b.s[1].x == "[^a]: Should stay orphan because only in math." then
			saw_orphan_a = true
		end
	end
	expect(saw_orphan_a).to_be(true)
end)

test("footnotes: first definition wins on duplicates, supports nested refs with breadth-first numbering and cycle protection", function()
	local src = table.concat({
		"Body cites [^a], then [^b], and reachable cycle [^p].",
		"",
		"[^a]: First a with nested [^c] and `[^b]` in code.",
		"[^a]: Duplicate a should be ignored.",
		"[^b]: Note b.",
		"[^c]: Nested note c.",
		"[^p]: Ping [^q].",
		"[^q]: Pong [^p].",
		"[^x]: Unreferenced cycle [^y].",
		"[^y]: Unreferenced cycle [^x].",
	}, "\n")
	local blocks = parse_case(src).blocks

	local fns = {}
	local body_ps = {}
	for _, b in blocks do
		if b.t == "footnote" then
			table.insert(fns, b)
		elseif b.t == "p" then
			table.insert(body_ps, b)
		end
	end

	-- Reachable notes in BFS order: 1=a, 2=b, 3=p, 4=c, 5=q.
	expect(#fns).to_be(5)
	expect(fns[1].n).to_be(1)
	expect(fns[1].label).to_be("a")
	expect(fns[2].n).to_be(2)
	expect(fns[2].label).to_be("b")
	expect(fns[3].n).to_be(3)
	expect(fns[3].label).to_be("p")
	expect(fns[4].n).to_be(4)
	expect(fns[4].label).to_be("c")
	expect(fns[5].n).to_be(5)
	expect(fns[5].label).to_be("q")

	-- First definition won for [^a], and nested [^c] became typed citation ⁴ while `[^b]` stayed code.
	local a_cite = nil
	local a_code = nil
	for _, r in fns[1].blocks[1].s do
		if r.fn then
			a_cite = r
		elseif r.c then
			a_code = r.x
		end
	end
	expect(a_cite).never.to_be_nil()
	expect(a_cite.x).to_be("⁴")
	expect(a_cite.fn.n).to_be(4)
	expect(a_cite.fn.occ).to_be(1)
	expect(a_code).to_be("[^b]")

	-- Reachable cycle: note 3 (p) cites 5 (q), note 5 (q) cites 3 (p) as occ=2.
	expect(fns[3].refs).to_be(2)
	local q_cite = nil
	for _, r in fns[5].blocks[1].s do
		if r.fn then
			q_cite = r
		end
	end
	expect(q_cite).never.to_be_nil()
	expect(q_cite.fn.n).to_be(3)
	expect(q_cite.fn.occ).to_be(2)

	-- Unreferenced cycle [^x] <-> [^y] stays visible as plain text in the body, not footnotes.
	local saw_x, saw_y = false, false
	for _, p in body_ps do
		local txt = ""
		for _, r in p.s do
			txt ..= r.x
		end
		if string.find(txt, "[^x]: Unreferenced cycle [^y].", 1, true) then
			saw_x = true
		end
		if string.find(txt, "[^y]: Unreferenced cycle [^x].", 1, true) then
			saw_y = true
		end
	end
	expect(saw_x).to_be(true)
	expect(saw_y).to_be(true)
end)

test("footnotes: Find counts matches inside footnote bodies", function()
	local r = parse_case("Alpha[^1].\n\n[^1]: Contains alpha and Alpha again.", nil, "alpha")
	expect(r.count).to_be(3)
end)

test("footnotes: streaming promotes live when definition arrives, resets settled, and demotes on deletion", function()
	local app = mount("markdown_footnotes_fixture.luau")
	local function run(text: string, opts: any?)
		app:set_state("fn.req", { text = text, opts = opts })
		app:command("parse")
		expect(app:error()).to_be_nil()
		return app:state("fn.res")
	end

	local key = "stream:fn-live"
	local p1 = run("First para.\n\nSecond with [", { key = key })
	expect(#p1.blocks).to_be(2)

	-- `^` arrives in a separate chunk from `[`
	local p2 = run("First para.\n\nSecond with [^1].", { key = key })
	expect(#p2.blocks).to_be(2)
	expect(p2.blocks[2].s[1].x).to_be("Second with [^1].")

	-- Definition arrives: must promote and reset settled to 0
	local full = "First para.\n\nSecond with [^1].\n\n[^1]: Note arrived."
	local p3 = run(full, { key = key })
	expect(p3.settled).to_be(0)
	expect(#p3.blocks).to_be(3)
	expect(p3.blocks[3].t).to_be("footnote")
	expect(p3.blocks[2].s[2].fn.n).to_be(1)

	-- Matches fresh whole parse
	local whole = run(full)
	expect(#p3.blocks).to_be(#whole.blocks)
	expect(p3.blocks[3].blocks[1].s[1].x).to_be(whole.blocks[3].blocks[1].s[1].x)

	-- Deletion on the same key demotes cleanly back to literal text
	local p4 = run("First para.\n\nSecond with [^1].", { key = key })
	expect(p4.settled).to_be(0)
	expect(#p4.blocks).to_be(2)
	expect(p4.blocks[2].s[1].x).to_be("Second with [^1].")
end)

test("footnotes: carries raw source-order task indices when a footnote with tasks precedes body tasks", function()
	local src = table.concat({
		"[^1]:",
		"    - [ ] note task",
		"",
		"[^1]:",
		"    - [ ] duplicate ignored task",
		"",
		"- [ ] body task[^1]",
	}, "\n")
	local r = parse_case(src)
	expect(#r.blocks).to_be(2)
	expect(r.blocks[1].t).to_be("ul")
	expect(r.blocks[2].t).to_be("footnote")
	expect(r.task_map).never.to_be_nil()
	expect(r.task_map[1]).to_be(3)
	expect(r.blocks[2].tasks).never.to_be_nil()
	expect(r.blocks[2].tasks[1]).to_be(1)
end)

test("footnotes: chunk-by-chunk streaming matches fresh footnote-aware parse at every prefix including lazy mode", function()
	local app = mount("markdown_footnotes_fixture.luau")
	local doc = "Lead[^a] and [^b].\n\nMiddle paragraph.\n\n[^a]: First with $x^2$.\n\n[^b]: Second[^a]."
	local key = "stream:prefix-eq"
	for at = 1, #doc, 3 do
		local prefix = string.sub(doc, 1, at)
		app:set_state("fn.req", { text = prefix, opts = { key = key, lazy = true } })
		app:command("parse")
		expect(app:error()).to_be_nil()
		local got = app:state("fn.res").blocks

		app:set_state("fn.req", { text = prefix })
		app:command("parse")
		expect(app:error()).to_be_nil()
		local want = app:state("fn.res").blocks

		expect(#got).to_be(#want)
		for i = 1, #want do
			expect(got[i].t).to_be(want[i].t)
		end
	end
end)

test("footnotes: supports adjacent citations, citations before a colon, link-def URLs, header-line task safety, and post-promotion stability", function()
	local adjacent = parse_case("Adjacent[^a][^b] and colon[^a]: done.\n\n[^a]: First.\n[^b]: Second.").blocks
	expect(#adjacent).to_be(3)
	local cites = {}
	for _, r in adjacent[1].s do
		if r.fn then
			table.insert(cites, { x = r.x, n = r.fn.n, occ = r.fn.occ })
		end
	end
	expect(#cites).to_be(3)
	expect(cites[1].n).to_be(1)
	expect(cites[2].n).to_be(2)
	expect(cites[3].n).to_be(1)
	expect(cites[3].occ).to_be(2)

	-- Reference link definition URL containing [^a] must not be rewritten or promote a phantom note.
	local ref_url = parse_case("See [docs][guide].\n\n[guide]: /docs/[^a]\n\n[^a]: Orphan.").blocks
	local guide_href = nil
	for _, r in ref_url[1].s do
		if r.x == "docs" then
			guide_href = r.a
		end
	end
	expect(guide_href).to_be("/docs/[^a]")
	for _, b in ref_url do
		expect(b.t).never.to_be("footnote")
	end

	-- Task directly on definition header line is marked 0 (uneditable), while body task keeps raw index 1.
	local hdr_task = parse_case("[^a]: - [ ] header task\n\n- [ ] body task[^a]")
	expect(hdr_task.task_map[1]).to_be(1)
	expect(hdr_task.blocks[2].tasks[1]).to_be(0)

	-- After promotion, subsequent appends keep unchanged leading blocks settled.
	local app = mount("markdown_footnotes_fixture.luau")
	local key = "stream:post-promo-stable"
	app:set_state("fn.req", { text = "First.\n\nBody[^1].\n\n[^1]: Note.", opts = { key = key } })
	app:command("parse")
	expect(app:state("fn.res").settled).to_be(0)

	app:set_state("fn.req", { text = "First.\n\nBody[^1].\n\n[^1]: Note grows.", opts = { key = key } })
	app:command("parse")
	expect(app:state("fn.res").settled).to_be(2)
end)
