-- A message in Chinese, as the transcript shows it: whole, with no character
-- cut in two (a cut shows as the replacement character).

local TEXT = "现在点击 zeron 的自定义工作树配置会报错, 查一下日志分析下为什么"
local CUT = "\u{FFFD}"

test("a message in Chinese shows whole", function()
	local app = mount("chat_fixture.luau")
	app:resize(1200, 900)
	app:command("go_s2")
	app:frames(20)
	app:type("role:textbox", TEXT)
	app:key("Enter")
	app:frames(20)
	local tree = app:tree()
	expect(tree:find(CUT, 1, true)).to_be_nil()
end)
