-- Opt-in scoped pairing for browser agents (audit 197). The person turns
-- pairing on, then issues a code bound to one design, an access level and an
-- expiry. Only the code's SHA-256 is stored. Every paired call goes through
-- `authorize`, which checks the code, the scope, the access and the expiry
-- and keeps an audit trail. WebMCP descriptors describe the allowed tools for a
-- page that registers them with navigator.modelContext. The transport between
-- that page and this service is the web workspace's.
local M = {}

M.MAX_MINUTES = 24 * 60
M.MAX_ACTIVE = 8
M.AUDIT = 200

-- Tools a paired agent may call, by access level, and the actions allowed
-- for tools that take one.
M.READ = {
    design_state = true, design_guide = true, design_library = { list = true, read = true, preview = true },
    design_search = true, design_pages = { [""] = true }, design_sources = { [""] = true, list = true },
    design_style = true, design_files = { list = true, read = true },
}
M.EDIT = {
    design_execute = true, design_svg = true, design_sources = { refresh = true },
    design_files = { write = true, edit = true }, design_task = true,
}
M.DESCRIPTIONS = {
    design_state = "Read the paired design: version, selection, pages, style and capabilities.",
    design_guide = "Read the Design Lab guide or a topic.",
    design_library = "Search and read local kits, shaders, styles and guides.",
    design_search = "Find layers by name, text, type or id.",
    design_pages = "List the paired design's pages.",
    design_sources = "List source cards (and refresh them with edit access).",
    design_style = "List, inspect and resolve style archetypes.",
    design_files = "List and read the design's project files (write with edit access).",
    design_execute = "Run a Luau edit on the paired design. expectedVersion is required.",
    design_svg = "Insert SVG markup into a frame of the paired design.",
    design_task = "Read and update the design's task plans.",
}

local function fail(msg) error("bad_params: " .. msg, 0) end

-- store = { get(key), set(key, value) }; now() seconds; random(nbytes) -> hex; sha(text) -> hex
function M.new(store, now, random, sha)
    local self = {}

    local function all() return store.get("pair:list") or {} end
    local function save(list) store.set("pair:list", list) end
    local function audit(entry)
        local log = store.get("pair:audit") or {}
        entry.at = now()
        table.insert(log, 1, entry)
        while #log > M.AUDIT do table.remove(log) end
        store.set("pair:audit", log)
    end

    function self.enabled() return store.get("pair:enabled") == true end

    function self.set_enabled(on)
        store.set("pair:enabled", on == true)
        if on ~= true then
            -- Turning pairing off revokes every pairing.
            local list = all()
            for _, p in list do if not p.revoked then p.revoked = now() end end
            save(list)
            audit({ event = "disabled" })
        else
            audit({ event = "enabled" })
        end
        return self.enabled()
    end

    local function active(p, t) return not p.revoked and p.expires > t end

    function self.create(args)
        if not self.enabled() then fail("Turn on browser pairing in Agent desk first") end
        if type(args.did) ~= "string" or args.did == "" then fail("Pairing needs a design") end
        local access = args.access or "read"
        if access ~= "read" and access ~= "edit" then fail("access must be read or edit") end
        local minutes = math.floor(tonumber(args.minutes) or 60)
        if minutes < 1 or minutes > M.MAX_MINUTES then fail("minutes must be between 1 and 1440") end
        local label = if type(args.label) == "string" and args.label ~= "" then string.sub(args.label, 1, 60) else "Browser agent"
        local t = now()
        local list, live = all(), 0
        local kept = {}
        for _, p in list do
            if active(p, t) then live += 1 end
            -- Expired and revoked pairings drop out after a day.
            if active(p, t) or t - (p.revoked or p.expires) < 24 * 3600 then table.insert(kept, p) end
        end
        if live >= M.MAX_ACTIVE then fail(`At most {M.MAX_ACTIVE} active pairings. Revoke one first.`) end
        local code = "dlp_" .. random(20)
        local id = "p" .. string.sub(random(6), 1, 10)
        table.insert(kept, { id = id, hash = sha(code), did = args.did, access = access, label = label,
            created = t, expires = t + minutes * 60, calls = 0 })
        save(kept)
        audit({ event = "created", id = id, did = args.did, access = access })
        return { id = id, code = code, did = args.did, access = access, label = label, expires = t + minutes * 60 }
    end

    function self.list()
        local t, out = now(), {}
        for _, p in all() do
            table.insert(out, { id = p.id, did = p.did, access = p.access, label = p.label, created = p.created,
                expires = p.expires, revoked = p.revoked, active = active(p, t), calls = p.calls, last = p.last })
        end
        return { enabled = self.enabled(), pairings = out }
    end

    function self.revoke(id)
        local list = all()
        for _, p in list do
            if p.id == id then
                p.revoked = p.revoked or now()
                save(list)
                audit({ event = "revoked", id = id })
                return true
            end
        end
        fail("No pairing " .. tostring(id))
    end

    local function allowed(table_, tool, action)
        local rule = table_[tool]
        if rule == true then return true end
        if type(rule) == "table" then return rule[action or ""] == true end
        return false
    end

    -- The pairing for a code, or an error. Checks scope and access for tool.
    function self.authorize(code, tool, args)
        if not self.enabled() then return nil, "Browser pairing is off" end
        if type(code) ~= "string" or not string.match(code, "^dlp_%x+$") then return nil, "Invalid pairing code" end
        local hash, t, list = sha(code), now(), all()
        for _, p in list do
            if p.hash == hash then
                if p.revoked then audit({ event = "denied", id = p.id, tool = tool, why = "revoked" }) return nil, "This pairing was revoked" end
                if p.expires <= t then audit({ event = "denied", id = p.id, tool = tool, why = "expired" }) return nil, "This pairing expired" end
                args = if type(args) == "table" then args else {}
                local action = if type(args.action) == "string" then args.action else nil
                if tool == "design_library" and action == nil then action = if args.id then "read" else "list" end
                local ok = allowed(M.READ, tool, action) or (p.access == "edit" and allowed(M.EDIT, tool, action))
                if not ok then
                    audit({ event = "denied", id = p.id, tool = tool, why = "access" })
                    return nil, `This pairing does not allow {tool}{if action then " " .. action else ""}`
                end
                if args.did ~= nil and args.did ~= p.did then
                    audit({ event = "denied", id = p.id, tool = tool, why = "scope" })
                    return nil, "This pairing is limited to another design"
                end
                if tool == "design_execute" and type(args.expectedVersion) ~= "number" then
                    return nil, "Paired edits need expectedVersion from design_state"
                end
                if tool == "design_execute" and (args.name ~= nil or args.path ~= nil or args.editId ~= nil) then
                    return nil, "Paired edits only target the paired design"
                end
                p.calls = (p.calls or 0) + 1
                p.last = t
                save(list)
                audit({ event = "call", id = p.id, tool = tool })
                local scoped = table.clone(args)
                scoped.did = p.did
                return p, scoped
            end
        end
        audit({ event = "denied", tool = tool, why = "unknown code" })
        return nil, "Unknown pairing code"
    end

    function self.audit() return store.get("pair:audit") or {} end

    -- WebMCP descriptors for a pairing: the tools its access allows, with
    -- input schemas taken from the plugin manifest.
    function self.webmcp(code, manifest_tools)
        local p, why = self.authorize(code, "design_state", {})
        if not p then return nil, why end
        local tools = {}
        for _, t in manifest_tools or {} do
            local ok = M.READ[t.name] ~= nil or (p.access == "edit" and M.EDIT[t.name] ~= nil)
            if ok then
                local schema = table.clone(t.input or { type = "object", properties = {} })
                schema.properties = table.clone(schema.properties or {})
                schema.properties.did = nil
                table.insert(tools, { name = t.name, description = M.DESCRIPTIONS[t.name] or t.description, inputSchema = schema })
            end
        end
        table.sort(tools, function(a, b) return a.name < b.name end)
        return { did = p.did, access = p.access, expires = p.expires, tools = tools, shim = M.SHIM }
    end

    return self
end

-- Registers the tools with WebMCP in a page. The page supplies
-- window.DesignLabBridge.call(tool, args) -> Promise (the paired transport)
-- and passes the descriptors returned by pair_webmcp.
M.SHIM = [[
(function (descriptors) {
  const mc = navigator.modelContext;
  const bridge = window.DesignLabBridge;
  if (!mc || !bridge || typeof bridge.call !== "function") return false;
  const tools = descriptors.tools.map((t) => ({
    name: t.name,
    description: t.description,
    inputSchema: t.inputSchema,
    async execute(args) {
      const result = await bridge.call(t.name, args || {});
      return { content: [{ type: "text", text: JSON.stringify(result) }] };
    },
  }));
  if (typeof mc.provideContext === "function") mc.provideContext({ tools });
  else for (const tool of tools) mc.registerTool(tool);
  return true;
})
]]

return M
