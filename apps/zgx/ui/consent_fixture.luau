ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local consent = require("@screens/plugins/consent")

local shown = ui.shared("consent", { busy = false } :: any)

local PLUGINS: { [string]: any } = {
	focus = {
		id = "focus",
		name = "Focus",
		version = "1.2.0",
		hash = "focus-1",
		status = "pending",
		author = { kind = "verified", username = "ada" },
		permissions = { "files", "internet", "programs" },
		allowed = {},
		ask = { "files", "internet", "programs" },
		ui = { change = { "#sidebar-actions" }, replace = { "@app/screens/shell/sidebar" } },
	},
	ping = {
		id = "ping",
		name = "Ping",
		version = "0.1.0",
		hash = "ping-1",
		status = "pending",
		author = { kind = "unknown" },
		permissions = { "programs" },
		allowed = {},
		ask = { "programs" },
	},
	more = {
		id = "more",
		name = "Notes tool",
		version = "2.0.0",
		hash = "more-2",
		status = "pending",
		author = { kind = "you" },
		permissions = { "files", "internet" },
		allowed = { "files" },
		ask = { "internet" },
		digest_diff = { permissions_added = { "internet" } },
	},
	sync = {
		id = "sync",
		name = "Checkout sync",
		version = "0.3.0",
		hash = "sync-1",
		status = "pending",
		author = { kind = "unknown" },
		permissions = { "internet", "programs" },
		allowed = {},
		ask = { "internet", "programs" },
	},
	old = {
		id = "old",
		name = "Old names",
		version = "0.9.0",
		hash = "old-1",
		status = "pending",
		author = { kind = "verified", username = "ada" },
		permissions = { "commands", "github", "network", "sessions.read", "ui.add" },
		allowed = {},
		ask = { "network", "github", "ui.add", "commands", "sessions.read" },
	},
	long = {
		id = "long",
		name = "Everything, all at once, with a name long enough to wrap",
		version = "9.0.0",
		hash = "long-1",
		status = "pending",
		author = {
			kind = "unknown",
			reason = "Zeron can't confirm who made this. It came as a file someone sent, with no signature and no link back to where it was made, so there's nothing to check it against. Allow it only if you trust whoever sent it to you, and only if you meant to install it.",
		},
		permissions = { "files", "internet", "programs" },
		allowed = {},
		ask = { "files", "internet", "programs" },
	},
}

local said: { string } = {}
local calls = ui.state("calls", "")
local function note(what: string)
	table.insert(said, what)
	calls:set(table.concat(said, ","))
end

local function show(id: string?, on: string?)
	shown:set({ busy = false, item = if id then table.clone(PLUGINS[id]) else nil, device_name = on } :: any)
end

ui.actions {
	["plugins.decide"] = function(arg: any)
		note(`decide:{arg.id}:{tostring(arg.allow)}:{arg.hash}`)
		show(nil)
	end,
	["plugins.remove_tampered"] = function(arg: any)
		note(`remove:{arg.id}:{arg.hash}`)
		show(nil)
	end,
	["plugins.reinstall"] = function(arg: any)
		note(`reinstall:{arg.id}:{arg.hash}`)
		shown:set({ busy = false, item = table.clone(PLUGINS[arg.id]), error = "rate_limited: GitHub is turning away requests from this device for now" } :: any)
	end,
	["plugins.sign"] = function(arg: any)
		note(`sign:{arg.id}`)
		PLUGINS[arg.id].author = { kind = "you" }
		show(arg.id)
	end,
}

ui.command { id = "focus", title = "Show Focus", run = function() show("focus") end }
ui.command { id = "ping", title = "Show Ping", run = function() show("ping") end }
ui.command { id = "more", title = "Show Notes tool asking more", run = function() show("more") end }
ui.command { id = "old", title = "Show one named the old way, from an older Zeron", run = function() show("old") end }
ui.command { id = "sync", title = "Show Checkout sync, here", run = function() show("sync") end }
ui.command {
	id = "ping_github",
	title = "Show Ping, from GitHub",
	run = function()
		PLUGINS.ping.source = { kind = "git", url = "https://github.com/eve/ping.git" }
		PLUGINS.ping.hash = "ping-github"
		show("ping")
	end,
}
ui.command { id = "long", title = "Show Everything", run = function() show("long") end }
ui.command { id = "sync_devbox", title = "Show Checkout sync, on Devbox", run = function() show("sync", "Devbox") end }
ui.command {
	id = "tamper",
	title = "Ping, edited after it was allowed",
	run = function()
		PLUGINS.ping.status = "tampered"
		PLUGINS.ping.hash = "ping-2"
		show("ping")
	end,
}
ui.command {
	id = "tamper_github",
	title = "Ping from GitHub, edited after it was allowed",
	run = function()
		PLUGINS.ping.status = "tampered"
		PLUGINS.ping.hash = "ping-2"
		PLUGINS.ping.source = { kind = "git", url = "https://github.com/eve/ping.git" }
		show("ping")
	end,
}

show("focus")

ui.command { id = "theme_light", title = "Light theme", run = function() ui.theme.follow_system(false); ui.theme.current:set("zeron-light") end }

return ui.column {
	w = 460,
	h = 540,
	bg = "$background",
	consent.View(),
}
