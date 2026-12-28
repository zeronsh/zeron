-- A notice for each project an agent adds, on every device with Zeron open: which chat added it, and an Undo.

local toast = require("@ds/toast")
local locale = require("@ds/locale")
local sessions = require("@account/sessions")
local projects = require("@account/projects")
local route = require("@app/screens/shell/route")

local M = {}

local RECENT = 600
local SHOWN = 10000

local seen = ui.state("project_notices_seen", nil :: { [string]: boolean }?)
local notices: { [string]: number } = {}

local function undo(id: string)
	if sessions.in_project(id).count > 0 then
		route.settings("projects")
		require("@app/screens/settings/projects").ask_remove(id)
		return
	end
	if route.chat:peek().project == id then
		route.new_chat()
	end
	projects.delete(id):after(function() end, function(err: any)
		toast.show { title = locale.s("shell.project_notices.couldnt_undo"), body = if type(err) == "string" then err else nil, tone = "danger" }
	end)
end

local function announce(p: sessions.Project, now: sessions.Now)
	local device: string? = nil
	for _, d in now.devices do
		if d.id == p.device then
			device = d.name
		end
	end
	local by: string? = nil
	for _, list in { now.chats, now.archived or {} } do
		for _, c in list do
			if c.id == p.by then
				by = c.title
			end
		end
	end
	notices[p.id] = toast.show {
		key = `project-added:{p.id}`,
		title = if device then locale.s("shell.project_notices.added_on", { name = p.name, device = device }) else locale.s("shell.project_notices.added", { name = p.name }),
		body = if by then locale.s("shell.project_notices.by", { chat = by }) else nil,
		tone = "info",
		duration = SHOWN,
		action = {
			label = locale.s("shell.project_notices.undo"),
			run = function()
				undo(p.id)
			end,
		},
	}
end

ui.effect(function()
	local now = sessions.now:get()
	if not now.projects_ready then
		return
	end
	local before = seen:peek()
	local known = table.clone(before or {})
	local here: { [string]: boolean } = {}
	local added = false
	for _, p in now.projects do
		here[p.id] = true
		if not known[p.id] then
			known[p.id] = true
			added = true
			if before and p.by and os.time() - (p.created or 0) <= RECENT then
				announce(p, now)
			end
		end
	end
	if added or not before then
		seen:set(known)
	end
	for id, notice in notices do
		if not here[id] then
			notices[id] = nil
			toast.dismiss(notice)
		end
	end
end)

return M
