local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- luau tests/open_command_test.luau -a "$(cat build/ui/screens/chat/zeron_commands.luau)" "$(cat overlay/engine/import_design_file.luau)"
local source, service = ...
local enabled, invocation = false, nil
local db = {["tabs:chat"]={"previous"}}
local modules = {
    ["@ds/locale"] = {s=function(s) return s end},
    ["./saved_names"] = SavedNames,
    ["@app/screens/panel/board"] = {available=function() return enabled end},
    ["./designs"] = {
        kv_get=function(k) return db[k] end,
        kv_set=function(k, v) db[k] = v end,
    },
}
local function load(text)
    local f = assert(loadstring(text))
    setfenv(f, setmetatable({
        require=function(k) return assert(modules[k], k) end,
        ui={invoke=function(action, value)
            assert(action == "app.run_menu_command")
            invocation = value
        end},
    }, {__index=getfenv()}))
    return f()
end
local menu = load(source)
assert(menu.of_text("/zdesign", menu.rows({}, true)) == nil)
enabled = true
for _, chat in {false, true} do
    local rows = menu.rows({}, chat)
    assert(menu.of_text("/zdesign", rows) == "zdesign")
    assert(menu.of_text("/zdesign example", rows) == nil)
    local taken = menu.rows({zdesign=true}, chat)
    assert(menu.of_text("/zdesign", taken) == nil)
    assert(menu.of_text("/zeron:zdesign", taken) == "zdesign")
end
menu.run("zdesign")
assert(invocation == "design-lab/open-file")

local pick, run, ticket
local dialogs, imports, published = 0, 0, 0
local z = {
    sleep=function() return {await=function() end} end,
    tool=function(t) assert(t.name == "design_import_file"); run=t.run end,
}
load(service)(z, function(name, f)
    assert(name == "design_file_picker")
    pick=f
end, function(name, e)
    if name == "design_file_opened" then
        assert(e.chat == "chat" and e.did == "new")
        published += 1
    else
        dialogs += 1
        ticket = e.ticket
        assert(pick({action="claim",ticket=ticket}).accepted)
        assert(not pick({action="claim",ticket=ticket}).accepted)
    end
end, function(args)
    imports += 1
    assert(args.designFileOnly and args.text == "fixture")
    return {did="new",version=0}
end)
local chat = {chat="chat"}
local first = run({}, chat)
assert(first.status == "pending" and first.ticket == ticket)
assert(run({}, chat).ticket == ticket and dialogs == 1)
assert(run({ticket=ticket}, {chat="other"}).error)
assert(run({}, {chat="other"}).error)
local payload = {action="import",ticket=ticket,text="fixture"}
assert(pick(payload).status == "imported")
assert(not pick(payload).accepted)
assert(run({ticket=first.ticket}, chat).did == "new")
assert(table.concat(db["tabs:chat"], ",") == "new,previous")
local second = run({}, chat)
assert(second.ticket ~= first.ticket)
assert(pick({action="cancel",ticket=second.ticket}).accepted)
assert(run({ticket=second.ticket}, chat).status == "cancelled")
assert(dialogs == 2 and imports == 1 and published == 1)
print("/zdesign command, chat isolation, single import, tab order and cancellation passed")
