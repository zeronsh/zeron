-- Lane 25: agent tools (design_style, design_task, design_files,
-- design_sources, design_export) and the pairing calls. See engine/agent_kit.
return { id = "25-agent-tools", install = function(env)
    require("../agent_kit").install(env)
end }
