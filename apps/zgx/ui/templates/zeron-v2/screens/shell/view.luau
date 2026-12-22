local route = require("@app/screens/shell/route")

local M = {}

M.rail = false

M.collapsed = ui.persist("shell_collapsed", false)
M.panels = ui.state("shell_panel_open", {} :: { [string]: boolean })
M.expanded_panels = ui.state("shell_panel_expanded", {} :: { [string]: boolean })
local function owner(c: any): string?
	if c.name == "plugin" and c.plugin and c.page then
		return `page:{c.plugin}/{c.page}`
	end
	if c.name == "orchestrator" and c.orchestrator then
		return `orchestrator:{c.orchestrator}`
	end
	return if c.name == "session" then c.session else nil
end
local function session(): string?
	return owner(route.chat:get())
end
M.files = ui.computed(function(): boolean
	local id = session()
	return id ~= nil and M.panels:get()[id] == true
end)
function M.set_files(on: boolean)
	local id = owner(route.chat:peek())
	if not id then
		return
	end
	local now = table.clone(M.panels:peek())
	now[id] = if on then true else nil
	M.panels:set(now)
	if not on and M.expanded_panels:peek()[id] then
		M.expanded_panels:set_key(id, nil)
	end
end
function M.toggle_files()
	M.set_files(not M.files:peek())
end
M.expanded = ui.computed(function(): boolean
	local id = session()
	return id ~= nil and M.panels:get()[id] == true and M.expanded_panels:get()[id] == true
end)
function M.toggle_expanded()
	local id = owner(route.chat:peek())
	if not id or not M.files:peek() then
		return
	end
	M.expanded_panels:set_key(id, if M.expanded:peek() then nil else true)
end
M.sidebar_shown = ui.state("shell_sidebar_shown", 0)
M.seam_reset = ui.state("shell_seam_reset", 0)
M.palette = ui.state("shell_palette_open", false)
M.add_project = ui.state("shell_add_project_open", false)

return M
