-- A chat link in ds/markdown: drawn as a chip with the words it was written
-- with when the page says nothing of the chat (a plugin's VM has no
-- callbacks), with the title the page gives it (following the title as it
-- changes), and, for a chat the page says isn't there, the words as written
-- in a chip of its own. On ui/markdown_chips_fixture.luau.

test("without a page's callbacks a chat link keeps its own words, nothing breaks", function()
	local app = mount("markdown_chips_fixture.luau")
	app:resize(700, 400)
	app:frames(5)
	-- (Nothing opens it: it reads as words; a web link is still a link.)
	expect(app:has('#plain >> ~"the chat, lost, file"')).to_be(true)
	expect(app:has('#plain >> role:link "web"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a chat's chip says the title the page gives it, following it as it changes", function()
	local app = mount("markdown_chips_fixture.luau")
	app:resize(700, 400)
	app:frames(5)
	expect(app:has('#titled >> role:link "Chat one"')).to_be(true)
	expect(app:has('#titled >> role:link "the chat"')).to_be(false)
	app:command("rename")
	app:frames(5)
	expect(app:has('#titled >> role:link "Renamed"')).to_be(true)
	expect(app:has('#titled >> role:link "Chat one"')).to_be(false)
	-- A chat not there keeps the words it was written with.
	expect(app:has('#titled >> role:link "lost"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("a chat that isn't there is dim, its glyph struck through; a listed one has the chip's own", function()
	local app = mount("markdown_chips_fixture.luau")
	app:frames(2)
	local looks = app:state("chips_looks")
	expect(looks.gone).to_be("$text.tertiary|assets/icons/ui/side-chat-off.svg|$text.tertiary")
	expect(looks.listed).to_be("-|assets/icons/ui/side-chat.svg|$zeron.chip.glyph")
	expect(looks.plain).to_be(looks.listed)
	expect(app:error()).to_be(nil)
end)
