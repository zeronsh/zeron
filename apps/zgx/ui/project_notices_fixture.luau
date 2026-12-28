local node = require("./shell_fixture")
local sessions = require("@account/sessions")

local NOW = os.time()

local function change(edit: (any) -> ())
	local now = table.clone(sessions.now:peek() :: any)
	now.projects = table.clone(now.projects)
	now.children = table.clone(now.children or {})
	edit(now)
	sessions.now:set(now)
end

local function command(id: string, edit: (any) -> ())
	ui.command {
		id = id,
		title = id,
		menu = "Fixture",
		run = function()
			change(edit)
		end,
	}
end

local function project(name: string, more: { [string]: any }?): any
	local p: any = { id = name, name = name, device = "box", path = `/home/sam/code/{name}`, git = true, created = NOW, by = "b1" }
	for k, v in more or {} do
		p[k] = v
	end
	return p
end

command("notices.ready", function(now)
	now.projects_ready = true
end)
command("notices.already_there", function(now)
	table.insert(now.projects, project("early"))
end)
command("notices.agent", function(now)
	table.insert(now.projects, project("comet"))
end)
command("notices.person", function(now)
	local mine = project("mine")
	mine.by = nil
	table.insert(now.projects, mine)
end)
command("notices.hours_ago", function(now)
	table.insert(now.projects, project("stale", { created = NOW - 7200 }))
end)
command("notices.author_gone", function(now)
	table.insert(now.projects, project("orphan", { by = "nobody" }))
end)
command("notices.session", function(now)
	now.chats = table.clone(now.chats)
	table.insert(now.chats, { id = "c1", title = "Set up the parser", project = "comet", device = "box", updated = NOW, created = NOW, agent = "claude" })
end)
command("notices.subagent", function(now)
	now.children.b1 = { { id = "k1", parent = "b1", title = "Port the parser", project = "comet", device = "box", status = "working", updated = NOW, created = NOW, child_kind = "subagent" } }
end)
command("notices.archived_subagent", function(now)
	now.unlisted = { comet = 1 }
end)
command("notices.removed", function(now)
	for i, p in now.projects do
		if p.id == "comet" then
			table.remove(now.projects, i)
			break
		end
	end
end)

return node
