-- Convert legacy agent renders in the viewing scene only. Never change the
-- saved document, its media, or its the file format round-trip data.
local key = require("./live_key")
local images = require("./image_effects")
local serial = 0
local function silver(parent, it)
    if not parent or not parent.clip or not parent.name or parent.name == "" or
        not (it.name or ""):lower():find("chrome pro",1,true) or
        not (it.name or ""):lower():find("silver",1,true) then return end
    -- Older recipes put a 16:9 render behind a clipped line named for
    -- the text. Require both the crop and line label before restoring it.
    if it.box.h <= 2 * parent.box.h or #parent.name > 64 or parent.name:find("%c") then return end
    return key("shader/chrome-pro",{liveText=parent.name,shader={uniforms={
        u_speed=0.55, u_tint="#d1dbeb", u_iris=0.04, u_bevel=8,
        u_dispersion=0.6, u_backdropMix=0, u_shine=0.35, u_refract=28,
    }}})
end
return function(items)
    local by = {}
    for _,it in items do
        by[it.id] = it
        for _,p in it.fill or {} do
            if p.k ~= "image" then continue end
            local parent = by[it.p]
            if p.gif and p.src:sub(1,4) == "img:" then
                p.live = "gif/" .. p.src:sub(5)
            elseif not p.live and p.src:sub(1,4) == "img:" then
                p.live = silver(parent,it)
            end
            local id = p.live and (p.live:match("^shader/([^\n]+)") or p.live:match("^preset/(.+)%-%d+"))
            if id and images[id] then
                -- An image filter samples the board below this paint. Never
                -- paint the bundled example picture, including on cold start.
                serial += 1
                p.inputId = tostring(os.time()) .. "-" .. tostring(serial) .. "-" .. tostring(math.random(1000000000))
                p.live = "filter/" .. p.inputId .. "/" .. p.live
                p.mode = "stretch"
                if parent and parent.clip and id == "frost" and it.box.w > parent.box.w * 3 and
                    (parent.name or ""):lower():find("frost",1,true) and not it.xf then
                    it.box = table.clone(parent.box)
                end
            end
        end
    end
end
