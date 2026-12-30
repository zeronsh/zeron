local node = require("./shell_fixture")

ui.after(0, function()
	ui.shared("plugin.github.github", {} :: any):set({
		a1 = { number = 413, title = "Fix the build", url = "https://github.com/zeronsh/zeron/pull/412", state = "open" },
		a2 = { number = 414, title = "Write the docs", url = "https://github.com/zeronsh/zeron/pull/412", state = "merged" },
		b1 = { number = 416, title = "Ship the release", url = "https://github.com/zeronsh/zeron/pull/412", state = "closed" },
	})
end)

return node
