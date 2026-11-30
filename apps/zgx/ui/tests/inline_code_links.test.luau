-- Inline code in a reply is a link only when the host finds what it names
-- (plan §5.4): code until the turn is over and the answer is in, one
-- `links.resolve` for the reply's code, a thin dotted underline for what is
-- found, code again for what isn't, asked again when the folder changes; and
-- a Markdown link is a file's chip only when its label says the path
-- (§7.1). On ui/chat_fixture.luau (`nav_turn`, `code_turn`), in a chat whose
-- folder is /work/atlas; the host's answers are its `CODE_RESOLVED`.

local function chat(app: any, turn: string)
	app:resize(900, 760)
	app:command("go_s2")
	app:frames(30)
	app:command(turn)
	app:frames(30)
end

local function calls(app: any): string
	return app:state("calls") :: string
end

-- How many times `needle` is in `text`.
local function times(text: string, needle: string): number
	local _, n = string.gsub(text, needle, "")
	return n
end

test("inline code is code while its reply is written, and asks the host nothing", function()
	local app = mount("chat_fixture.luau")
	chat(app, "nav_turn")
	expect(app:has('#transcript >> role:link "src/parse.rs:12"')).to_be(false)
	expect(app:has('#transcript >> ~"src/parse.rs:12"')).to_be(true)
	expect(calls(app)).never.to_contain("resolve:")
	expect(app:error()).to_be(nil)
end)

test("once the turn is over, the code the host finds is a link, the rest stays code", function()
	local app = mount("chat_fixture.luau")
	chat(app, "nav_turn")
	app:command("nav_end")
	app:frames(30)
	expect(app:has('#transcript >> role:link "src/parse.rs:12"')).to_be(true)
	-- (A name the host says nothing in the folder has, words it says are no path.)
	for _, code in { "Cargo.toml", "self.state", "1.2/3.4" } do
		expect(app:has(`#transcript >> role:link "{code}"`)).to_be(false)
		expect(app:has(`#transcript >> ~"{code}"`)).to_be(true)
	end
	expect(app:error()).to_be(nil)
end)

test("a reply's code is asked about in one call, as code", function()
	local app = mount("chat_fixture.luau")
	chat(app, "nav_turn")
	app:command("nav_end")
	app:frames(30)
	-- (The four in the reply, in one `links.resolve`; its href link isn't asked until
	-- it is clicked.)
	expect(times(calls(app), "resolve_call:")).to_be(1)
	expect(calls(app)).to_contain("resolve_call:4")
	expect(calls(app)).to_contain("source:code:src/parse.rs:12")
	expect(calls(app)).to_contain("source:code:self.state")
	expect(calls(app)).never.to_contain("source:href:")
	expect(app:error()).to_be(nil)
end)

test("a reply of several texts and a tool asks about all their code in one call", function()
	local app = mount("chat_fixture.luau")
	chat(app, "code_blocks_turn")
	expect(times(calls(app), "resolve_call:")).to_be(1)
	-- (Each distinct word once: four, `src/parse.rs:12` being in both texts.)
	expect(calls(app)).to_contain("resolve_call:4")
	-- (And each text has what is its own: the file in both is a link.)
	expect(app:count('#transcript >> role:link "src/parse.rs:12"')).to_be(2)
	expect(app:has('#transcript >> role:link "Cargo.toml"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("a click on code that is a file asks as code and opens it where the cache already knows it", function()
	local app = mount("chat_fixture.luau")
	chat(app, "nav_turn")
	app:command("nav_end")
	app:frames(30)
	app:click('#transcript >> role:link "src/parse.rs:12"')
	app:frames(5)
	expect(calls(app)).to_contain("open_file:s2:src/parse.rs@12")
	expect(calls(app)).never.to_contain("source:href:src/parse.rs:12")
	-- (Found with the reply; the click asked nothing more.)
	expect(times(calls(app), "resolve:src/parse.rs:12")).to_be(1)
	expect(app:error()).to_be(nil)
end)

test("code made a file by a change in the folder becomes a link, one that goes becomes code", function()
	local app = mount("chat_fixture.luau")
	chat(app, "nav_turn")
	app:command("nav_end")
	app:frames(30)
	expect(app:has('#transcript >> role:link "Cargo.toml"')).to_be(false)
	-- (The folder's frame: the file is there now, and the reply shows it.)
	app:command("cargo_appears")
	app:frames(30)
	expect(app:has('#transcript >> role:link "Cargo.toml"')).to_be(true)
	-- (Asked again, once, for what the reply says.)
	expect(times(calls(app), "resolve_call:")).to_be(2)
	app:command("cargo_goes")
	app:frames(30)
	expect(app:has('#transcript >> role:link "Cargo.toml"')).to_be(false)
	expect(app:has('#transcript >> role:link "src/parse.rs:12"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("what the host can't be asked leaves code as it is", function()
	local app = mount("chat_fixture.luau")
	app:set_state("links_offline", true)
	chat(app, "nav_turn")
	app:command("nav_end")
	app:frames(30)
	expect(app:has('#transcript >> role:link "src/parse.rs:12"')).to_be(false)
	expect(app:has('#transcript >> ~"src/parse.rs:12"')).to_be(true)
	expect(app:error()).to_be(nil)
end)

test("the cache holds its cap: what is put past it drops the oldest", function()
	local app = mount("chat_fixture.luau")
	app:command("cache_fill")
	app:frames(5)
	-- (Its size after 3000 puts, the first still there, the latest there, and
	-- nothing left once its folder is cleared.)
	local size, first, last, left = string.match(app:state("cache_held") :: string, "^(%d+)|(%a+)|(%a+)|(%d+)$")
	expect(tonumber(size) :: number <= 1500).to_be(true)
	expect(tonumber(size) :: number > 0).to_be(true)
	expect(first).to_be("false")
	expect(last).to_be("true")
	expect(left).to_be("0")
	expect(app:error()).to_be(nil)
end)

-- How far the `nth` link labelled `label` in the transcript starts after
-- its paragraph's text: a chip's icon, gap and padding before its name; a
-- link's, nothing (tests/chips). Each of these paragraphs starts with its
-- link.
local function lead(app: any, label: string): number
	local text_x: number? = nil
	for line in app:tree("#transcript"):gmatch("[^\n]+") do
		local tx = line:match("^%s*@%d+ text .- (%-?%d+),%-?%d+ %d+x%d+")
		if tx then
			text_x = tonumber(tx)
		end
		local lx = line:match(`^%s*@%d+ link "{label}" (%-?%d+),`)
		if lx and text_x then
			return (tonumber(lx) :: number) - text_x
		end
	end
	error(`no link "{label}":\n{app:tree("#transcript")}`)
end

local function kind(app: any, label: string): string
	return if lead(app, label) >= 17 then "chip" else "link"
end

test("a link whose label says its file is a file's chip, one whose label says words is a link", function()
	local app = mount("chat_fixture.luau")
	chat(app, "code_turn")
	-- (The label's path, with its line written another way; its file's name.)
	expect(kind(app, "src/parse.rs:12")).to_be("chip")
	expect(kind(app, "parse.rs")).to_be("chip")
	-- (Words, or another file's name: the link as it was written.)
	expect(kind(app, "the parser's way")).to_be("link")
	expect(kind(app, "other.rs")).to_be("link")
	-- (Each still opens the file.)
	app:click('#transcript >> role:link "the parser\'s way"')
	app:frames(5)
	expect(calls(app)).to_contain("open_file:s2:src/parse.rs")
	expect(app:error()).to_be(nil)
end)

-- Frames until `ok()`, at most `n`: time moves with them.
local function until_(app: any, n: number, ok: () -> boolean): boolean
	for _ = 1, n do
		if ok() then
			return true
		end
		app:frames(1)
	end
	return ok()
end

-- (The pinned zgx's tests can't read a cursor: what they can is that the
-- paragraph holding the link a click waits for is built again for it, with
-- its `cursor` set, and again when it is let go, the link still there.)
test("a click waiting on a link builds its paragraph again, and again when it is let go", function()
	local app = mount("chat_fixture.luau")
	chat(app, "links_turn")
	app:set_state("links_hold", true)
	app:click('#transcript >> role:link "dot"')
	expect(until_(app, 120, function(): boolean
		return app:state("chat_links_busy") ~= ""
	end)).to_be(true)
	app:frames(5)
	expect(app:has('#transcript >> role:link "dot"')).to_be(true)
	app:command("links_release")
	app:frames(10)
	expect(app:state("chat_links_busy")).to_be("")
	expect(app:has('#transcript >> role:link "dot"')).to_be(true)
	expect(calls(app)).to_contain("open_file:s2:src/a.rs")
	expect(app:error()).to_be(nil)
end)

-- ds/markdown by itself (ui/markdown_chips_fixture.luau): a page without
-- `code` (a plugin's VM) has code that reads as a path a link as it always
-- had; with it, code is code until the text is written and the host says.
test("without `code`, inline code that reads as a path is a link as before", function()
	local app = mount("markdown_chips_fixture.luau")
	app:resize(700, 600)
	app:frames(5)
	expect(app:has('#code_old >> role:link "src/a.rs:12"')).to_be(true)
	expect(app:has('#code_old >> role:link "Cargo.toml"')).to_be(true)
	expect(app:has('#code_old >> role:link "self.state"')).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("with `code`, inline code is code until its text is written, then one call says which are links", function()
	local app = mount("markdown_chips_fixture.luau")
	app:resize(700, 600)
	app:frames(5)
	expect(app:has('#code_new >> role:link "src/a.rs:12"')).to_be(false)
	expect(app:state("code_calls")).to_be("")
	app:command("code_settle")
	app:frames(10)
	expect(app:state("code_calls")).to_be("[src/a.rs:12,self.state,Cargo.toml]")
	expect(app:has('#code_new >> role:link "src/a.rs:12"')).to_be(true)
	expect(app:has('#code_new >> role:link "Cargo.toml"')).to_be(false)
	expect(app:has('#code_new >> role:link "self.state"')).to_be(false)
	expect(app:error()).to_be(nil)
end)
