-- Tiny screen footprints for the window only. They are never scene items
-- and cannot be picked, saved, sent to an agent or included in an export.
local function color(fill)
    if type(fill) == "table" then
        if fill[1] then fill = fill[1] end
        if type(fill) == "table" then fill = fill.color end
    end
    if type(fill) == "string" and fill:match("^#%x%x%x%x%x%x$") then return fill end
    return nil
end

local function finite(n)
    return type(n) == "number" and math.abs(n)<1e8
end

return function(children)
    local out = {}
    for _, n in children do
        if #out >= 512 then break end
        if n.enabled == false or not finite(n.width) or not finite(n.height)
            or n.width<=0 or n.height<=0 or not finite(n.x or 0) or not finite(n.y or 0) then continue end
        local blocks = {}
        -- Only trust explicit, local positions. Auto-layout and token
        -- dimensions must wait for the real layout pass.
        if (not n.layout or n.layout == "none") and type(n.children) == "table" then
            for i, ch in n.children do
                if i>20 or #blocks>=6 then break end
                if ch.enabled == false then continue end
                local x,y,w,h = ch.x or 0,ch.y or 0,ch.width,ch.height
                if finite(x) and finite(y) and finite(w) and finite(h)
                    and x>=0 and y>=0 and w>0 and h>0 and x+w<=n.width and y+h<=n.height then
                    local tint = color(ch.fill)
                    if tint then table.insert(blocks, {x,y,w,h,tint}) end
                end
            end
        end
        table.insert(out, {n.id,n.x or 0,n.y or 0,n.width,n.height,color(n.fill) or "#41434b",blocks})
    end
    return out
end
