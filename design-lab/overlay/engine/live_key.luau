-- Scene items are transported by value. Use one stable stream key for all
-- identical fills, even when two boards use the same shader with different
-- settings. The last field is a flat, bounded JSON object of GLSL uniforms.
local function number(x)
    return type(x) == "number" and math.abs(x) <= 1e9
end

local function encode(x)
    if number(x) then return tostring(x) end
    if type(x) == "string" and (#x == 7 or #x == 9) and x:match("^#%x+$") then
        return '"' .. x .. '"'
    end
    if type(x) == "table" and #x >= 1 and #x <= 4 then
        local parts = {}
        for i=1,#x do
            if not number(x[i]) then return end
            parts[i] = tostring(x[i])
        end
        return "[" .. table.concat(parts, ",") .. "]"
    end
end

return function(id, file_fields, strict)
    if not id or type(file_fields) ~= "table" then return id end
    local text = if type(file_fields.liveText) == "string" then file_fields.liveText else ""
    if #text > 256 or (utf8.len(text) or 65) > 64 or text:find("%c") then
        if strict then error("Use up to 64 printable characters for the mask") end
        text = ""
    end
    local data = if type(file_fields.shader) == "table" then file_fields.shader.uniforms else nil
    local parts = {}
    if type(data) == "table" and not id:match("^preset/") then
        for k,v in data do
            local value = encode(v)
            if #parts >= 48 then
                if strict then error("At most 48 uniforms") end
                return id
            end
            if value and type(k) == "string" and #k <= 66 and k:match("^u_[%w_]+$") then
                table.insert(parts, '"' .. k .. '":' .. value)
            elseif strict then
                error("Use u_ names and numeric, vector or hex colour values")
            end
        end
    end
    if #parts == 0 and text == "" then return id end
    table.sort(parts)
    local json = "{" .. table.concat(parts,",") .. "}"
    if #json > 4096 then
        if strict then error("Uniforms too large") end
        return id
    end
    return id .. "\n" .. text .. "\n" .. json
end
