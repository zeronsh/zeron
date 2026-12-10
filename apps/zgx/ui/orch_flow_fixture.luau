-- An orchestrator's workflow in its tab (screens/orchestrator/panel_tabs:
-- ds/orch_flow_editor, the panel expanded over the conversation) in the
-- sample world (ui/orchestrator_fixture.luau): the Orchestrators
-- orchestrator's flow, Plan → Build → Review, kept on this device, its
-- Worker selected. For tests/orch_flow_page.test.luau and pictures of the
-- editor. Commands:
--   orch.dark / orch.light      the theme (the page fixture's)
--   flow.none                   no flow yet (its starters offered)
--   flow.default                Plan → Build → Review again

local shell = require("./orchestrator_fixture")
local flow = require("@ds/orch_flow")
local flows = require("@app/screens/orchestrator/flows")
local tabs = require("@app/screens/orchestrator/panel_tabs")

local ID = "orc-orch"

flows.set(ID, flow.initial())
-- (Its one flow, as an engine from before rows has it: by the
-- orchestrator's id.)
tabs.open(ID, "flow", { flow = ID })
require("@ds/orch_flow_editor").selected:set({ node = "3" })

ui.command { id = "flow.none", title = "No flow", run = function()
	flows.forget(ID)
end }
ui.command { id = "flow.default", title = "Plan → Build → Review", run = function()
	flows.set(ID, flow.initial())
end }

return shell
