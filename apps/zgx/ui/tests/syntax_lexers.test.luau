-- The lexers' own checks (demos/syntax_tests: each language's samples
-- coloured, the states a line leaves, lines giving back their text), run
-- on every test run rather than only when the gallery's Syntax page loads.

test("every lexer check passes", function()
	local app = mount("syntax_checks_fixture.luau")
	expect(app:state("syntax_checks_failed")).to_be("")
	expect((app:state("syntax_checks_passed") :: number) > 0).to_be(true)
end)
