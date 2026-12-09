local mentions = require("@ds/mention_tokens")

local FILES: { mentions.Item } = {
	{ value = "crates/ui/src/queue.rs", label = "queue.rs", file = true },
	{ value = "crates/engine/tests/message_queue.rs", label = "message_queue.rs", file = true },
	{ value = "apps/zgx/ui/ds/init.luau", label = "init.luau", file = true },
	{ value = "apps/zgx/ui/screens/onboarding/init.luau", label = "init.luau", file = true },
}
local COMMANDS: { mentions.Item } = {
	{ value = "commit", label = "/commit" },
	{ value = "compact", label = "/compact" },
}
local SKILLS: { mentions.Item } = {
	{ value = "code-review", label = "Code review" },
	{ value = "release", label = "Release" },
}
local SOURCES: mentions.Sources = { ["@"] = FILES, ["/"] = COMMANDS, ["$"] = SKILLS }
local MESSAGE_QUEUE = FILES[2]

local function picked(text: string, caret: number, item: mentions.Item): string
	local from, to, replacement = mentions.pick(text, caret, item, SOURCES)
	assert(from and to and replacement, "no token at the caret")
	return string.sub(text, 1, from) .. replacement .. string.sub(text, to + 1)
end

test("the token runs from its trigger to its end, past the caret", function()
	local text = "Compare @queue.rs with"
	local t = mentions.token(text, 12)
	expect(t).to_be_truthy()
	assert(t, "no token at the caret")
	expect(t.trigger).to_be("@")
	expect(t.query).to_be("que")
	expect(t.from).to_be(8)
	expect(t.to).to_be(17)
end)

test("a pick replaces the whole token, caret at its end, middle or start", function()
	local text = "Compare @queue.rs with"
	expect(picked(text, 17, MESSAGE_QUEUE)).to_be("Compare @message_queue.rs with")
	expect(picked(text, 12, MESSAGE_QUEUE)).to_be("Compare @message_queue.rs with")
	expect(picked(text, 9, MESSAGE_QUEUE)).to_be("Compare @message_queue.rs with")
end)

test("a pick adds one space, never a second", function()
	expect(picked("Read @que", 9, MESSAGE_QUEUE)).to_be("Read @message_queue.rs ")
	expect(picked("Read @que then", 9, MESSAGE_QUEUE)).to_be("Read @message_queue.rs then")
end)

test("two tokens side by side: only the one the caret is in changes", function()
	local text = "@queue.rs @init.luau"
	expect(picked(text, 4, MESSAGE_QUEUE)).to_be("@message_queue.rs @init.luau")
	expect(picked(text, 14, FILES[1])).to_be("@queue.rs @queue.rs ")
end)

test("commands and skills replace to their end too", function()
	expect(picked("then $code-review it", 9, SKILLS[2])).to_be("then $release it")
	expect(picked("and /commit now", 8, COMMANDS[2])).to_be("and /compact now")
	expect(mentions.token("see /usr/bin", 12)).to_be_nil()
	expect(mentions.token("costs $12", 7)).to_be_nil()
end)

test("a token on a draft's later line, and none in a fence, however long the draft", function()
	local head = string.rep("a line of the draft before it\n", 3000)
	local text = head .. "Compare @queue.rs with"
	local t = mentions.token(text, #head + 12)
	assert(t, "no token at the caret")
	expect(t.query).to_be("que")
	expect(t.from).to_be(#head + 8)
	expect(t.to).to_be(#head + 17)
	expect(picked(text, #head + 12, MESSAGE_QUEUE)).to_be(head .. "Compare @message_queue.rs with")
	local fence = head .. "  ```lua\n@queue"
	expect(mentions.token(fence, #fence)).to_be_nil()
	local closed = fence .. "\nnot a ``` fence\n```\n/com"
	local c = mentions.token(closed, #closed)
	assert(c, "no command after the fence")
	expect(c.trigger).to_be("/")
	expect(c.query).to_be("com")
	expect(c.from).to_be(#closed - 4)
end)

test("a file is named by the shortest end of its path that is its own", function()
	expect(mentions.short(FILES, FILES[1])).to_be("queue.rs")
	expect(mentions.short(FILES, FILES[2])).to_be("message_queue.rs")
	expect(mentions.short(FILES, FILES[3])).to_be("ds/init.luau")
	expect(mentions.short(FILES, FILES[4])).to_be("onboarding/init.luau")
	local edge: { mentions.Item } = {
		{ value = "a//b/init.luau", label = "init.luau", file = true },
		{ value = "c/b/init.luau", label = "init.luau", file = true },
		{ value = "README.md", label = "README.md", file = true },
	}
	expect(mentions.short(edge, edge[1])).to_be("a/b/init.luau")
	expect(mentions.short(edge, edge[2])).to_be("c/b/init.luau")
	expect(mentions.short(edge, edge[3])).to_be("README.md")
	local first = mentions.filter(FILES, "que")
	local second = mentions.filter(FILES, "QUE")
	expect(#first).to_be(2)
	expect(first[1].label).to_be("queue.rs")
	expect(first[2].label).to_be("message_queue.rs")
	expect(#second).to_be(2)
	expect(second[1].label).to_be("queue.rs")
	expect(second[2].label).to_be("message_queue.rs")
end)

test("the draft's highlight styles a token in type alone", function()
	local spans = mentions.highlight("Read @queue.rs and /commit", 0)
	local glyphs, names = 0, 0
	for _, span in spans do
		local s = span :: { [number]: any, weight: number?, bg: string? }
		if s[3] == "$zeron.composer.token.trigger" then
			glyphs += 1
		elseif s.weight == 500 then
			names += 1
			expect(s.bg).to_be_nil()
		end
	end
	expect(glyphs).to_be(2)
	expect(names).to_be(2)
end)

test("mention token helpers handle nil sources, clamped carets, and UTF-8 labels", function()
	expect(mentions.token("hello @abc", 999)).to_be_truthy()
	expect(mentions.token("hello @abc", -5)).to_be_nil()
	local from, to, rep, tok = mentions.pick("see @que", 8, MESSAGE_QUEUE, nil :: any)
	expect(from).to_be(4)
	expect(to).to_be(8)
	expect(rep).to_be("@message_queue.rs ")
	expect(tok).to_be("@message_queue.rs")
	local utf8_items: { mentions.Item } = {
		{ value = "docs/résumé—日本語.md", label = "résumé—日本語.md", file = true },
		{ value = "docs/🔥notes.txt", label = "🔥notes.txt", file = true },
	}
	expect(#mentions.filter(utf8_items, "日本語")).to_be(1)
	expect(#mentions.filter(utf8_items, "🔥")).to_be(1)
	expect(#mentions.filter(nil :: any, "q")).to_be(0)
	expect(mentions.short(utf8_items, utf8_items[1])).to_be("résumé—日本語.md")
end)
