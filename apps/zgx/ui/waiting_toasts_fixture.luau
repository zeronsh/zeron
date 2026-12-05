local node = require("./shell_fixture")
local plugins = require("@app/screens/plugins/state")
local templates = require("@app/screens/templates/state")

local calls = ui.state("waiting_calls", {} :: { string })
local function called(what: string)
	local list = table.clone(calls:peek())
	table.insert(list, what)
	calls:set(list)
end
local stub_plugins = plugins :: any
stub_plugins.review = function(id: string)
	called(`review:{id}`)
end
stub_plugins.check_updates = function(): any
	return nil
end
local stub_templates = templates :: any
stub_templates.review = function(name: string)
	called(`template:{name}`)
end

require("@app/screens/plugins")

local function plugin(id: string, name: string, status: string?, hash: string?): any
	local waiting = status == nil or status == "pending"
	return {
		id = id,
		name = name,
		version = "1.0.0",
		description = `What {name} does.`,
		author = { kind = "unknown" },
		status = status or "pending",
		permissions = { "internet" },
		allowed = if waiting then {} else { "internet" },
		ask = if waiting or status == "off" then { "internet" } else {},
		hash = hash or `{id}-1`,
	}
end

local function publish(list: { any })
	plugins.now:set({ state = "ready", list = list })
end
local function pending(list: { any })
	templates.now:set({ state = "ready", active = "zeron", list = {}, pending = list })
end

local function command(id: string, run: () -> ())
	ui.command { id = id, title = id, menu = "Fixture", run = run }
end

command("waiting.two", function()
	publish { plugin("cua", "Cua"), plugin("random-number", "Random Number") }
end)
command("waiting.five", function()
	publish {
		plugin("cua", "Cua"),
		plugin("random-number", "Random Number"),
		plugin("focus", "Focus"),
		plugin("ping", "Ping"),
		plugin("notes", "Notes"),
	}
end)
command("waiting.five_less", function()
	publish {
		plugin("cua", "Cua"),
		plugin("random-number", "Random Number", "on"),
		plugin("focus", "Focus"),
		plugin("ping", "Ping"),
		plugin("notes", "Notes"),
	}
end)
command("waiting.twins", function()
	publish { plugin("cua", "Cua"), plugin("cua-two", "Cua") }
end)
command("waiting.allow_cua", function()
	publish { plugin("cua", "Cua", "on"), plugin("random-number", "Random Number") }
end)
command("waiting.decline_random", function()
	publish { plugin("cua", "Cua"), plugin("random-number", "Random Number", "off") }
end)
command("waiting.change_cua", function()
	publish { plugin("cua", "Cua", nil, "cua-2"), plugin("random-number", "Random Number") }
end)
command("waiting.none", function()
	publish {}
end)
command("waiting.loading", function()
	plugins.now:set({ state = "loading", list = {} })
end)

command("waiting.template", function()
	pending { { pending = "dusk-1", name = "Dusk" } }
end)
command("waiting.template_here", function()
	pending { { pending = "dusk-1", name = "Dusk", here = true } }
end)
command("waiting.template_done", function()
	pending {}
end)

command("waiting.plugins_page", function()
	require("@app/screens/shell/route").settings("plugins")
end)

local toast = require("@ds/toast")
command("waiting.function_toast", function()
	toast.show { title = "Branch deleted", duration = 0, action = { label = "Undo", run = function()
		called("undo")
	end } }
end)
command("waiting.unknown_action", function()
	toast.show { title = "Nowhere", duration = 0, action = { label = "Go", run = "nowhere" } }
end)

return node
