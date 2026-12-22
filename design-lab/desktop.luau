-- Lab-only shell integration. Tabs belong to this page, project or chat.
local state = require("@app/screens/panel/state")
local Icon = require("@ds/icon")
local IconButton = require("@ds/icon_button").IconButton
local pages = ui.shared("plugins.pages", {} :: {any})
local M = {}

local function selected(k)
    local s = state.of(k)
    for _,t in s.tabs do
        if t.id == s.active and t.plugin == "design-lab" then return t end
    end
    return nil
end

function M.context(k, tab)
    local result = {tab={kind=tab.plugin_kind, title=tab.title, data=tab.data}}
    if tab.plugin == "design-lab" then
        local sid = string.match(k, "^chat:(.+)$")
        if sid then result.session = sid
        else result.panel = {page={plugin="design-lab",id="workspace"}} end
    end
    return result
end

function M.foreground()
    local route = require("@app/screens/shell/route")
    local view = require("@app/screens/shell/view")
    if not view.files:peek() then return nil end
    local tab = selected(state.key(nil, route.project:peek(), route.page:peek()) or state.NO_PROJECT)
    if tab and tab.plugin_kind == "design" then return tab end
    return nil
end

local function show(k, kind, title, data)
    for _,t in state.of(k).tabs do
        if t.plugin == "design-lab" and t.plugin_kind == kind and t.data and t.data.key == data.key then
            state.activate(k, t.id)
            return
        end
    end
    state.open(k, "plugin", {plugin="design-lab",plugin_kind=kind,icon="palette",title=title,data=data})
end

function M.feedback(tab)
    local route = require("@app/screens/shell/route")
    local store = require("@app/screens/chat/store")
    local sessions = require("@account/sessions")
    local ds = require("@ds")
    require("@app/screens/panel/feedback").handle(tab, {
        current=function()
            local current = route.current:peek()
            return if current.name == "session" then current.session else nil
        end,
        notice=function(message) ds.toast.show {title=message} end,
        id=store.new_id, send=store.send, create=sessions.create,
        link=function(id,did,title)
            show("chat:"..id,"design",title,{key=did,did=did})
        end,
    })
end

function M.follow(tab, id)
    if not tab then return end
    show("chat:"..id, "design", tab.title, tab.data)
    ui.after(1, function()
        require("@app/screens/shell/view").set_files(true)
    end)
end

-- Navigation, draft insertion and opening the tab arrive in one effect.
-- Let the route update before reading the owner of the panel.
function M.alongside(tab)
    ui.after(1, function()
        local route = require("@app/screens/shell/route")
        local view = require("@app/screens/shell/view")
        local k = state.key(route.session:peek(), route.project:peek(), route.page:peek())
        show(k or state.NO_PROJECT, "design", tab.title, tab.data)
        if view.expanded:peek() then view.toggle_expanded() end
        view.set_files(true)
    end)
end

function M.gallery(k)
    show(k,"design-gallery","Designs",{key="all-designs"})
end

function M.available()
        for _,p in pages:get() do if p.plugin == "design-lab" then return true end end
        return false
    end
function M.controls(key, view, size)
    local function icon(name, label, action)
        return IconButton {label=label, tooltip_side="bottom", size="sm", tone="quiet",
            w=size,h=size,rounded="$radius.lg", on_click=action, Icon {name=name,size=16}}
    end
    return ui.show(M.available, ui.row {items="center",shrink=0,gap="$space.1",
        icon("palette","Open designs",function()
            local k = key:peek()
            if k then
                if view.expanded:peek() then view.toggle_expanded() end
                show(k,"design-gallery","Designs",{key="all-designs"})
            end
        end),
        ui.show(function() return selected(key:get()) ~= nil end,
            ui.presence(function() return if view.expanded:get() then "restore" else "expand" end,
                function(mode)
                    local big = mode == "restore"
                    return icon(if big then "collapse-arrows" else "expand-arrows",
                        if big then "Show chat or gallery" else "Expand canvas", view.toggle_expanded)
                end, {shrink=0})),
    })
end

return M
