-- Parameterized style archetypes (audit 189), the local counterpart of
-- the format's get_style: list, required parameters with their options, and the
-- filled brief with resolved reference values. Pure: `data(name)` supplies
-- the decoded JSON of the packed styles files (archetypes, options, imagery).
local M = {}

local ROLE_ORDER = { "headings", "body", "captions", "data", "expression" }
local MAX_PARAM = 120

local function lower(s) return string.lower(tostring(s)) end

local function sorted_keys(t)
    local out = {}
    for k in t do table.insert(out, k) end
    table.sort(out)
    return out
end

local function param_order(params)
    local seen, out = {}, {}
    for _, k in ROLE_ORDER do
        if params[k] then table.insert(out, k) seen[k] = true end
    end
    for _, k in sorted_keys(params) do
        if not seen[k] then table.insert(out, k) end
    end
    return out
end

function M.new(data)
    local self = {}
    local cache = {}
    local function load(name)
        if cache[name] == nil then
            local ok, value = pcall(data, name)
            cache[name] = if ok and type(value) == "table" then value else false
        end
        return cache[name] or nil
    end
    local function archetypes() return load("archetypes") or {} end
    local function options() return load("options") or {} end

    local function find(name)
        if type(name) ~= "string" or name == "" then return nil end
        local all = archetypes()
        if all[name] then return name, all[name] end
        local want = lower(name):gsub("^style/", ""):gsub("[%s_]+", "-")
        for key, row in all do
            if lower(key):gsub("%s+", "-") == want then return key, row end
        end
        return nil
    end

    -- Options a parameter accepts, from its own list or from the shared source.
    local function choices(param)
        if type(param.options) == "table" then return param.options end
        local src = options()[param.source]
        return if type(src) == "table" and type(src.options) == "table" then src.options else {}
    end

    local function match(list, value)
        if type(value) ~= "string" then return nil end
        local v = lower(value)
        for _, option in list do
            if lower(option) == v then return option end
        end
        return nil
    end

    -- Fonts the archetype's own text recommends, in order of mention.
    local function suggested_fonts(row)
        local text = tostring(row.content or "")
        local found = {}
        for _, font in (options().fonts or {}).options or {} do
            local at = string.find(text, font, 1, true)
            if at then table.insert(found, { at = at, font = font }) end
        end
        table.sort(found, function(a, b) return a.at < b.at end)
        local out = {}
        for _, f in found do table.insert(out, f.font) end
        return out
    end

    function self.list(query)
        local q = if type(query) == "string" then lower(query) else ""
        local out = {}
        for _, name in sorted_keys(archetypes()) do
            local row = archetypes()[name]
            local hay = lower(name .. " " .. tostring(row.description or ""))
            if q == "" or string.find(hay, q, 1, true) then
                table.insert(out, { name = name, description = row.description,
                    params = #param_order(row.parameters or {}) })
            end
        end
        return out
    end

    -- Parameters with their options and a suggestion each, for a form or an agent.
    function self.params(name)
        local key, row = find(name)
        if not key then return nil, `Unknown style "{tostring(name)}". Call design_style without a name for the list.` end
        local fonts = suggested_fonts(row)
        local out = {}
        local font_i = 0
        for _, pname in param_order(row.parameters or {}) do
            local p = row.parameters[pname]
            local list = choices(p)
            local suggestion = list[1]
            if p.source == "fonts" then
                font_i += 1
                suggestion = fonts[font_i] or fonts[1] or list[1]
            end
            table.insert(out, { name = pname, source = p.source, keys = p.keys,
                options = list, suggested = suggestion })
        end
        return { name = key, description = row.description, params = out }
    end

    -- Validate and resolve. Returns the style or nil plus the missing and
    -- invalid parameters with their options.
    function self.resolve(name, given)
        local spec, why = self.params(name)
        if not spec then return nil, why end
        given = if type(given) == "table" then given else {}
        local missing, invalid, values = {}, {}, {}
        for _, p in spec.params do
            local raw = given[p.name]
            if raw == nil or raw == "" then
                table.insert(missing, { name = p.name, source = p.source, options = p.options, suggested = p.suggested })
            elseif type(raw) ~= "string" or #raw > MAX_PARAM then
                table.insert(invalid, { name = p.name, value = raw, options = p.options })
            else
                local ok = match(p.options, raw)
                if not ok then
                    table.insert(invalid, { name = p.name, value = raw, options = p.options })
                else
                    values[p.name] = ok
                end
            end
        end
        for k in given do
            local known = false
            for _, p in spec.params do known = known or p.name == k end
            if not known then table.insert(invalid, { name = tostring(k), value = given[k], reason = "not a parameter of this style" }) end
        end
        if #missing > 0 or #invalid > 0 then
            return nil, { name = spec.name, missing = missing, invalid = invalid,
                note = "Call design_style again with every parameter filled from its options." }
        end
        local opts = options()
        local reference = { fonts = {}, colors = {}, roundness = {}, elevation = {}, imagery = {} }
        local tokens = {}
        for _, p in spec.params do
            local v = values[p.name]
            if p.source == "fonts" then
                reference.fonts[p.name] = v
                tokens["font." .. p.name] = { type = "string", value = v }
            elseif p.source == "colors" or p.source == "roundness" or p.source == "elevation" then
                local preset = ((opts[p.source] or {}).presets or {})[v] or {}
                local bucket = reference[if p.source == "colors" then "colors" else p.source]
                for _, key in (p.keys or sorted_keys(preset)) do
                    local value = preset[key]
                    if value ~= nil then
                        bucket[key] = value
                        if p.source == "colors" and type(value) == "string" then
                            tokens[key] = { type = "color", value = value }
                        elseif p.source == "roundness" and type(value) == "number" then
                            tokens[key] = { type = "number", value = value }
                        end
                    end
                end
            elseif p.source == "imagery.decorative" then
                local descr = (load("imagery") or {})[v]
                reference.imagery[p.name] = { name = v, description = descr }
            end
        end
        local lines = { `Style: {spec.name}` }
        for _, p in spec.params do table.insert(lines, `{p.name}: {values[p.name]}`) end
        local row = archetypes()[spec.name]
        return {
            name = spec.name,
            params = values,
            reference = reference,
            tokens = tokens,
            summary = table.concat(lines, "\n"),
            brief = tostring(row.content or ""),
            note = "Reference values only. Apply with design_style apply=true or adapt them; a brand's own colours and type take precedence.",
        }
    end

    -- A compact one-line reference chip for chat drafts.
    function self.chip(resolved)
        local parts = {}
        for _, k in param_order(resolved.params) do
            table.insert(parts, `{k}={resolved.params[k]}`)
        end
        if #parts == 0 then return `[style: {resolved.name}]` end
        return `[style: {resolved.name}; {table.concat(parts, "; ")}]`
    end

    return self
end

-- Parse "[style: Name; a=b; c=d]" back into a name and params (round trip
-- for chips typed or pasted into chat).
function M.parse_chip(text)
    if type(text) ~= "string" then return nil end
    local body = string.match(text, "%[style:%s*(.-)%]")
    if not body then return nil end
    local name, params = nil, {}
    -- "; " separates parts; chips written before used a middle dot.
    body = string.gsub(body, "\u{B7}", ";")
    for part in string.gmatch(body .. ";", "(.-)%s*;") do
        local k, v = string.match(part, "^%s*([%w_]+)=(.-)%s*$")
        if k then params[k] = v elseif not name and string.find(part, "%S") then name = string.match(part, "^%s*(.-)%s*$") end
    end
    return name, params
end

return M
