--!nonstrict
-- Lane 25: palette entries for the Agent desk and agent workflows.
local Desk = require("../agent_tools_desk")

return {
    id = "25-agent-tools",
    actions = function(ctx, add)
        local src = ctx.source
        local function open(which)
            return function() Desk.open(src.did, src.name, which) end
        end
        add({ section = "Agent", label = "Agent desk", icon = "sparkles", run = open("style") })
        add({ section = "Agent", label = "Choose style for agent", icon = "drop", run = open("style") })
        add({ section = "Agent", label = "Edit agent plan", icon = "rows", run = open("plan") })
        add({ section = "Agent", label = "Review source cards", icon = "link", run = open("sources") })
        add({ section = "Agent", label = "Pair browser agent", icon = "lock", run = open("pairing") })
    end,
}
