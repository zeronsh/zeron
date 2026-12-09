test("a streaming reply's links and inline code fade in and settle without an error", function()
	local parts = {}
	for i = 1, 30 do
		table.insert(parts, `The plan costs $5 and $10 a seat, or \\$3 with the discount; the bound is $O(n \\log n)$ for part {i}, and **the rest** follows from it. A [link](https://example.com/{i}) and \`inline code\` too.\n\n`)
	end
	local text = table.concat(parts)
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:frames(2)
	app:command("go_s2")
	app:frames(30)
	app:command("start_block_reply")
	app:frames(5)
	for n = 24, #text + 23, 24 do
		local now = string.sub(text, 1, math.min(n, #text))
		app:set_state("chat.draft", { id = "live", text = now, part = "t", part_text = now })
		app:frames(1)
		expect(app:error()).to_be(nil)
	end
	app:frames(30)
	expect(app:error()).to_be(nil)
	expect(app:has('~"for part 30,"')).to_be(true)
end)

test("streaming markdown with multi-byte UTF-8 and shifting syntax never splits a character", function()
	local steps = {
		"Start — **alpha",
		"Start — **alpha** — *café",
		"Start — **alpha** — *café* — “日本語",
		"Start — **alpha** — *café* — “日本語” and **🚀em—dash",
		"Start — **alpha** — *café* — “日本語” and **🚀em—dash** plus `code—日本語`",
		"Start — **alpha** — *café* — “日本語” and **🚀em—dash** plus `code—日本語` and **x*y—z*w** end!\n\n```lua\nlocal s = \"日本語—🚀\"\n```",
	}
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:frames(2)
	app:command("go_s2")
	app:frames(30)
	app:command("start_block_reply")
	app:frames(5)
	for _, now in steps do
		app:set_state("chat.draft", { id = "live", text = now, part = "t", part_text = now })
		app:frames(1)
		expect(app:error()).to_be(nil)
	end
	local final = steps[#steps]
	local pos = 1
	while pos <= #final do
		local next_pos = utf8.offset(final, 2, pos)
		pos = if next_pos then next_pos else #final + 1
		local slice = string.sub(final, 1, pos - 1)
		app:set_state("chat.draft", { id = "live", text = slice, part = "t", part_text = slice })
		app:frames(1)
		expect(app:error()).to_be(nil)
	end
	app:frames(30)
	expect(app:error()).to_be(nil)
	expect(app:has('~"日本語"')).to_be(true)
end)

test("fenced code with backslash before multi-byte UTF-8 keeps every character intact", function()
	local body = table.concat({
		"```python",
		'path = "C:\\日本語"',
		"```",
		"",
		"```bash",
		'echo "C:\\日本語" $\'\\🚀\'',
		"```",
		"",
		"```javascript",
		'const re = /\\日本語/g; const s = "\\café"',
		"```",
	}, "\n")
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:frames(2)
	app:command("go_s2")
	app:frames(30)
	app:command("start_block_reply")
	app:frames(5)
	local pos = 1
	while pos <= #body do
		local next_pos = utf8.offset(body, 2, pos)
		pos = if next_pos then next_pos else #body + 1
		local slice = string.sub(body, 1, pos - 1)
		app:set_state("chat.draft", { id = "live", text = slice, part = "t", part_text = slice })
		app:frames(1)
		expect(app:error()).to_be(nil)
	end
	app:frames(30)
	expect(app:error()).to_be(nil)
	expect(app:has('~"日本語"')).to_be(true)
	expect(app:has('~"café"')).to_be(true)
end)
