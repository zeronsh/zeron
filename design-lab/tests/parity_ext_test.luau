-- luau design-lab/tests/parity_ext_test.luau -a "$(cat design-lab/overlay/tab/parity_ext.luau)" "$(cat design-lab/overlay/engine/parity_ext.luau)"
local tab_src, engine_src = ...
local made = {}
local ui = {
    component = function(fn) return function() return fn() end end,
    div = function(p) p.kind = "div" return p end,
    column = function(p) p.kind = "column" return p end,
}
local Kit = {
    menu_item = function(_L, o) table.insert(made, o) return {kind="item", o=o} end,
    menu_sep = function() return {kind="sep"} end,
}
local function load(src, index)
    local mod = assert(loadstring(src))
    setfenv(mod, setmetatable({require=function(name)
        if name == "./pointer" then return {ui=ui} end
        if name == "./kit" then return Kit end
        if name == "./look" then return {UI="Inter"} end
        if name == "./parity_ext_index" then return index end
        error("unexpected require " .. name)
    end, print=function() end}, {__index=getfenv()}))
    return mod()
end

local toasts = {}
local selection = {}
local ctx = {L={line="#333"}, source={selection={get=function() return selection end}},
    toast=function(t) table.insert(toasts, t) end}

-- an index that fails to load leaves an empty registry, no crash
local Bad = load(tab_src, nil)
local okLoad = pcall(function() return Bad.list() end)
assert(okLoad)

local Ext = load(tab_src, {})
local ran = {}
Ext._set({
    {id="05-sel", actions=function(_c, add)
        add({section="Select", label="Select same fill", keys={"Alt", "S"}, run=function() table.insert(ran, "fill") end})
        add({section="Bogus", label="Unsectioned", run=function() error("boom") end})
    end,
     context_menu=function(_c, ids, add, sep)
        if #ids > 0 then add("Rename…", "F2", function() table.insert(ran, "rename") end) sep() add("Broken", nil, function() error("x") end) end
     end,
     key=function(_c, k) return k.key == "F2" end,
     inspector=function(_c, ids) if #ids == 1 then return {kind="section", id=ids[1]} end return nil end,
     inspector_top=function(_c, ids) if #ids == 1 then return {kind="section", id="top-" .. ids[1]} end return nil end},
    {id="07-pen", actions=function() error("lane crashed") end,
     key=function() error("key crashed") end,
     inspector=function() error("inspector crashed") end},
    "not a table",
})

-- palette
local acts = {}
Ext.actions(ctx, acts)
assert(#acts == 2, "two actions from the working lane")
assert(acts[1].section == "Select" and acts[1].icon == "palette" and acts[1].keys[2] == "S")
assert(acts[2].section == "Design Lab", "unknown sections fall back")
acts[1].run()
assert(ran[1] == "fill")
acts[2].run() -- errors are caught
assert(toasts[#toasts] == "Unsectioned failed")
assert(#Ext.errors >= 2, "crashing lane reported")
local before = #Ext.errors
Ext.actions(ctx, {})
assert(#Ext.errors == before + 0, "a crash is reported once")

-- context menu: nothing on empty canvas from this lane
local items = {}
Ext.context_menu(ctx, {}, items)
assert(#items == 0)
items = {{kind="builtin"}}
Ext.context_menu(ctx, {"a"}, items)
assert(items[2].kind == "sep" and items[3].o.label == "Rename…" and items[4].kind == "sep" and items[5].o.label == "Broken")
items[3].o.on_click()
assert(ran[2] == "rename")
items[5].o.on_click()
assert(string.find(toasts[#toasts], "Broken failed", 1, true))

-- keys
assert(Ext.key(ctx, {key="F2"}) == true)
assert(Ext.key(ctx, {key="F3"}) == nil)

-- inspector
selection = {}
local node = Ext.inspector(ctx)
assert(node.kind == "div" and node.h == 0)
selection = {"n1"}
node = Ext.inspector(ctx)
assert(node.kind == "column" and node.id == "parity-inspector" and #node == 1 and node[1].id == "n1"
    and node.max_h == nil and node.overflow_y == nil)
-- the top slot (before Props) takes only inspector_top sections
node = Ext.inspector(ctx, "top")
assert(node.kind == "column" and node.id == "parity-inspector-top" and #node == 1 and node[1].id == "top-n1")
selection = {}
assert(Ext.inspector(ctx, "top").h == 0)

-- shortcuts sheet
local groups = {{name="App", sections={{title="General", rows={{label="Command palette", keys={"Ctrl", "P"}}}}}}}
Ext._set({
    {id="a", actions=function(_c, add) add({section="Select", label="Select same fill", keys={"Alt", "S"}, run=function() end}) end,
     shortcuts={{section="Text", label="Bold", keys={"Ctrl", "B"}}}},
    {id="b", actions=function(_c, add) add({section="View", label="Open picker", keys={"P", "Ctrl"}, run=function() end}) end},
})
local sheet = Ext.shortcuts(ctx, groups)
assert(#groups == 1, "input untouched")
assert(#sheet == 2 and sheet[2].name == "Extensions")
assert(sheet[2].sections[1].title == "Select" and sheet[2].sections[2].title == "Text" and sheet[2].sections[3].title == "View")
assert(#Ext.errors == 1 and string.find(Ext.errors[1], "Open picker reuses", 1, true), Ext.errors[1])
-- a toggle whose keys the sheet already lists under its own name: no clash, no second row
local g2 = {{name="Canvas", sections={{title="Canvas", rows={{label="Pixel grid", keys={"⇧", "'"}}}}}}}
Ext._set({{id="04", actions=function(_c, add) add({section="View", label="Hide pixel grid", keys={"⇧", "'"}, run=function() end}) end}})
assert(Ext.shortcuts(ctx, g2) == g2 and #Ext.errors == 0, Ext.errors[1])
Ext._set({{id="c"}})
assert(Ext.shortcuts(ctx, groups) == groups, "no extension keys: the same table")

-- service hub
local Svc = load(engine_src, {})
local served = {}
local env = {serve=function(name, fn) served[name] = fn end}
local n = Svc.install({
    {id="16", install=function(e) e.serve("code_run", function() return 1 end) end},
    {id="17", install=function() error("bad") end},
    {id="18"},
}, env)
assert(n == 1 and served.code_run and #Svc.errors == 1)
print("parity_ext_test ok")
