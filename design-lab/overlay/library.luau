local ui = require("./tab/pointer").ui
local items = require("./catalog")
local Tabs = require("@ds/tabs")
local Button = require("@ds/button")
local Search = require("@ds/search_field")
local Text = require("@ds/text")
local Field = require("@ds/text_field")
local SearchIndex = require("./engine/search")

local function button(label, fn, primary)
    return Button {size="sm", tone=if primary then "primary" else "ghost", label=label,
        on_click=fn, ui.text {label}}
end

local function preview(row, height)
    local bitmap, width = ui.use_state(nil), ui.use_state(0)
    local alive = true
    ui.on_cleanup(function() alive = false end)
    local data = require("./engine/pack/" .. row.picture)
    ui.decode_image(data):after(function(result)
        if alive then bitmap:set(result) end
    end, function() end)
    return ui.canvas {
        w_full=true, h=height,
        on_resize=function(s) width:set(s.w) end,
        draw=function(c)
            local image, w = bitmap:get(), width:get()
            if image and w > 0 then c:image(image, 0, 0, w, height, {fit="cover", radius=8}) end
        end,
    }
end

local sections = {
    {value="kit",label="Kits"}, {value="shader",label="Shaders"},
    {value="script",label="Objects"}, {value="style",label="Styles"}, {value="guide",label="Guides"}, {value="make", label="Generate"},
}
local function kit(row)
    local colors = {}
    for color in string.gmatch(row.colors, "%S+") do
        table.insert(colors, ui.div {grow=1, h=24, bg=color, rounded="$radius.sm"})
    end
    return ui.column {w_full=true, h=124, bg="$zeron.secondary.bg", rounded="$radius.md", justify="center",
        px="$space.4", gap="$space.3",
        ui.text {row.title, text_size="$font.size.md", truncate=true},
        ui.row {w_full=true, gap="$space.1", table.unpack(colors)},
    }
end

local function matches(row, section)
    return row.kind == section or (section == "style" and row.kind == "look")
        or (section == "shader" and (row.kind == "poster" or row.kind == "scene"))
end

return function(ctx, panel)
    local section = ui.use_state("shader")
    local query, page, selected = ui.use_state(""), ui.use_state(1), ui.use_state("")
    local busy = ui.use_state(false)
    local function create(row, index, mask, values)
        if busy:peek() then return end
        busy:set(true)
        ctx.service:call("library", {action="create", id=row.id, index=index, text=mask, uniforms=values}):after(function(d)
            busy:set(false)
            if d.warnings and #d.warnings > 0 then ctx.zeron.toast(tostring(d.warnings[1])) end
            ctx.open(d.did, d.name, panel)
        end, function(why)
            busy:set(false)
            ctx.zeron.toast(tostring(why))
        end)
    end
    local function detail(row)
        local nodes = {
            ui.row {w_full=true, items="center", gap="$space.2",
                button("Back", function() selected:set("") end),
                Text {row.title, style="title", grow=1, min_w=0},
            },
        }
        if row.picture then table.insert(nodes, preview(row, 280)) end
        if row.summary then table.insert(nodes, kit(row)) table.insert(nodes, ui.text {row.summary}) end
        if row.warning then table.insert(nodes, ui.text {"Preview · " .. row.warning, w_full=true, color="$text.tertiary"}) end
        local text, time, uniforms = ui.use_state(""), ui.use_state(""), ui.use_state("")
        local actions = {}
        if row.kind == "kit" or row.count then
            table.insert(actions, button(if row.count and row.count>1 then "Open all scenes" else "Open copy",
                function() create(row, -1) end, true))
        end
        if row.picture then table.insert(actions, button(if row.kind == "shader" then "Use live fill" else "Use image", function() create(row, 0, text:peek(), uniforms:peek()) end, not row.count)) end
        table.insert(actions, button("Ask agent", function()
            ctx.zeron.compose("Use design_library with id '" .. row.id ..
                "' as a visual reference. Read its local source and inspect its preview if present. Apply it to the active design. ")
        end))
        table.insert(nodes, ui.row {w_full=true, gap="$space.2", table.unpack(actions)})
        if row.kind == "shader" then
            local function render(gif)
                if busy:peek() then return end
                busy:set(true)
                ctx.service:call("render_shader", {id=row.id, gif=gif, text=text:peek(),
                    time=tonumber(time:peek()), uniforms=uniforms:peek()}, {timeout=30}):after(function(r)
                    busy:set(false)
                    if r.error then ctx.zeron.toast(r.error) else ctx.open(r.did,r.name,panel) end
                end, function(why) busy:set(false) ctx.zeron.toast(tostring(why)) end)
            end
            table.insert(nodes, ui.row {w_full=true, gap="$space.2",
                ui.div {grow=1, min_w=0, Field {value=text,placeholder="Text mask",name="Text mask",size="sm",w_full=true}},
                ui.div {w=104, Field {value=time,placeholder="Time (s)",name="Time",size="sm",w_full=true}},
            })
            table.insert(nodes, Field {value=uniforms,placeholder='Uniforms · {"u_speed":0.5}',name="Uniforms JSON",size="sm",w_full=true})
            if require("./engine/image_effects")[row.id:sub(8)] then
                table.insert(nodes, ui.text {"Samples the artwork underneath. Add the live fill above your layers.",w_full=true})
            else
                table.insert(nodes, ui.row {w_full=true, items="center",gap="$space.2",
                    button("Render PNG",function() render(false) end,true),
                    button("Render GIF",function() render(true) end),
                    ui.text {function() return if busy:get() then "Working…" else "Local renderer" end,color="$text.tertiary"},
                })
            end
        end
        if row.count and row.count > 1 then
            local choices = {}
            for i=1,row.count do table.insert(choices, button("Scene "..i, function() create(row, i) end)) end
            table.insert(nodes, ui.row {w_full=true, gap="$space.1", table.unpack(choices)})
        end
        table.insert(nodes, ui.text {row.path, text_size="$font.size.sm", color="$text.tertiary", truncate=true})
        if row.kind ~= "kit" and row.kind ~= "poster" then
            local text = require("./engine/pack/" .. row.body)
            table.insert(nodes, ui.text {text, w_full=true, text_size="$font.size.sm"})
        end
        return ui.column {w_full=true, gap="$space.3", table.unpack(nodes)}
    end

    local function generator()
        local prompt = ui.use_state("")
        local ratio = ui.use_state("square")
        local sizes = {square={1024,1024}, landscape={1344,768}, portrait={768,1344}}
        local localStatus = ui.use_state("checking")
        local models = ui.use_state({} :: any)
        local model = ui.use_state("")
        local alive = true
        ui.on_cleanup(function() alive = false end)
        local function check()
            localStatus:set("checking")
            ctx.service:call("generation", {action="list", did=""}):after(function(r)
                if not alive or type(r) ~= "table" or not r.providers then return end
                local list = {}
                for _, p in r.providers.image or {} do
                    if p.route == "local" then table.insert(list, p) end
                end
                models:set(list)
                local chosen = r.selected and r.selected.image
                model:set(if chosen and chosen ~= "agent" then chosen elseif list[1] then list[1].id else "")
            end, function() end)
            ctx.service:call("generation_status", {}):after(function(info)
                if alive then
                    localStatus:set(if info.localImage then (if info.busy then "busy" else "ready")
                        elseif info.worker then "unconfigured" else "offline")
                end
            end, function() if alive then localStatus:set("offline") end end)
        end
        check()
        local function submit()
            if busy:peek() then return end
            if not string.find(prompt:peek(), "%S") then ctx.zeron.toast("Describe the image first") return end
            local size = sizes[ratio:peek()]
            busy:set(true)
            ctx.service:call("generate_image",{prompt=prompt:peek(),width=size[1],height=size[2],
                provider=if model:peek() ~= "" then model:peek() else nil},
                {timeout=120}):after(function(result)
                busy:set(false)
                if result.error then ctx.zeron.toast(result.error) if alive then check() end else ctx.open(result.did,result.name,panel) end
            end, function(why) busy:set(false) ctx.zeron.toast(tostring(why)) end)
        end
        local function draft(kind)
            local size = sizes[ratio:peek()]
            local how = if kind == "SVG" then "Create original SVG markup and import it with design_svg as editable layers."
                else "Use GPT Image in this chat for this prompt only. If available, create a frame with design_execute and apply the result with design_media using did, target, expectedVersion and base64. If unavailable, ask before using another provider."
            ctx.zeron.compose(how .. " Target " .. size[1] .. " × " .. size[2] .. ". " .. prompt:peek())
        end
        return ui.column {w_full=true, gap="$space.4",
            Text {"Create an image",style="title"},
            Field {value=prompt,name="Prompt",placeholder="Describe the subject, light and composition",w_full=true},
            Tabs {value=ratio,size="sm",label="Aspect ratio",options={
                {value="square",label="Square"}, {value="landscape",label="Landscape"}, {value="portrait",label="Portrait"}}},
            ui.presence(function()
                local n = #models:get()
                return tostring(n) .. model:get()
            end, function()
                local list = models:peek()
                if #list < 2 then return ui.div {} end
                local options = {}
                for _, p in list do
                    table.insert(options, {value=p.id, label=p.label .. (if p.hint == "fast" then " (Fast)" elseif p.hint == "detailed" then " (Detailed)" else "")})
                end
                return Tabs {value=model, size="sm", label="Image model", options=options,
                    on_change=function(v)
                        ctx.service:call("generation", {action="prefs", kind="image", model=v}):after(function() end, function() end)
                    end}
            end, {w_full=true}),
            ui.presence(function() return localStatus:get() end, function(state)
                if state == "checking" then return ui.text {"Checking local model…", color="$text.tertiary"} end
                local ready = state == "ready"
                local message = if state == "offline" then "Image worker offline"
                    elseif state == "unconfigured" then "No local image model configured"
                    elseif state == "busy" then "Local model busy" else "Runs on this computer"
                return ui.row {w_full=true,gap="$space.2",items="center",
                    button(if ready then "Run local model" else "Check again", if ready then submit else check, ready),
                    ui.text {function() return if busy:get() then "Generating…" else message end,color="$text.tertiary"},
                }
            end, {w_full=true}),
            ui.row {w_full=true,gap="$space.2",
                button("Draft GPT Image request",function() draft("image") end),
                button("Draft SVG request",function() draft("SVG") end),
            },
            ui.text {"Drafts open in chat for you to review and send.",color="$text.tertiary",w_full=true},
        }
    end

    local function card(row)
        local function pick() selected:set(row.id) end
        return ui.column {role="button", label=row.title, focusable=true, cursor="pointer",
            grow=1, basis=0, min_w=0, gap="$space.1", on_click=pick,
            on_key=function(e)
                if e.key == "Enter" or e.key == " " then pick() return true end
            end,
            if row.picture then preview(row, 124) elseif row.summary then kit(row) else
                ui.column {bg="$zeron.secondary.bg", rounded="$radius.md", w_full=true,
                    h=88, px="$space.3", justify="center",
                    ui.text {row.title, text_size="$font.size.md", truncate=true}},
            ui.text {if row.picture then row.title else row.summary or row.path, truncate=true, w_full=true,
                color=if row.picture then "$text.primary" else "$text.tertiary", text_size="$font.size.sm"},
        }
    end

    return function(width)
        local function cols() return math.clamp(math.floor((width:get()+12)/206), 1, 4) end
        local function listing()
            local list, q = {}, string.lower(query:get())
            for _, row in SearchIndex.find(items, q) do
                if matches(row,section:get()) then
                    table.insert(list,row)
                end
            end
            local n = cols()
            local size = n*3
            local total = math.max(1, math.ceil(#list/size))
            local p = math.min(total,page:get())
            local rows = {}
            for i=(p-1)*size+1,math.min(p*size,#list),n do
                local cells = {}
                for j=i,i+n-1 do
                    table.insert(cells, if list[j] then card(list[j]) else ui.div {grow=1,basis=0})
                end
                table.insert(rows,ui.row {w_full=true, gap="$space.3", table.unpack(cells)})
            end
            table.insert(rows,ui.row {w_full=true, items="center", gap="$space.2",
                ui.text {if #list == 0 then "No matches" else tostring(#list).." items", grow=1,color="$text.tertiary"},
                button("Previous",function() page:set(math.max(1,p-1)) end),
                ui.text {tostring(p).." / "..total},
                button("Next",function() page:set(math.min(total,p+1)) end),
            })
            return ui.column {w_full=true,gap="$space.4",table.unpack(rows)}
        end
        return ui.presence(function() return selected:get() end, function(id)
            for _,row in items do if row.id == id then return detail(row) end end
            return ui.column {w_full=true, gap="$space.3",
                Tabs {value=section, size="sm", label="Library", options=sections,
                    on_change=function() query:set("") page:set(1) end},
                ui.presence(function() return section:get() end, function(which)
                    if which == "make" then return generator() end
                    return ui.column {w_full=true,gap="$space.3",
                        Search {value=query,placeholder="Search this collection",name="Search library",size="sm",w_full=true},
                        ui.presence(function()
                            return section:get().."|"..page:get().."|"..cols().."|"..query:get()
                        end, listing, {w_full=true}),
                    }
                end, {w_full=true}),
            }
        end, {w_full=true})
    end
end
