-- Host side of user-enabled, per-board comment delivery. Only the lab's
-- plugin-scoped panel action can reach this module. Never submit or clear
-- the composer: it can have an unrelated draft, attachments or a slash command.
local M = {}
local routes = {}
local dedicated = {}
local seen = {}

function M.bind(read)
    M.plan = read
end

function M.handle(tab, host)
    local d = tab.data
    if tab.plugin ~= "design-lab" or tab.kind ~= "design-feedback" or type(d) ~= "table"
        or type(d.did) ~= "string" or d.did == "" then return end
    local sid = tab.session
    local scope = (sid or "") .. "/" .. d.did
    if d.op == "off" then
        routes[scope] = nil
        return
    end
    if d.op == "on" then
        if sid and host.current() ~= sid then return end
        routes[scope] = {pending={}, session=sid or dedicated[d.did], token=d.token}
        return
    end
    local route = routes[scope]
    local function fail()
        host.notice("Comment saved. Queue it again from Comments to retry.")
    end
    if d.op ~= "send" or type(d.pin) ~= "string" or type(d.text) ~= "string"
        or #d.text < 1 or #d.text > 12000 then return end
    if not route or type(route.token) ~= "string" or d.token ~= route.token then fail() return end
    local key = scope .. "/" .. d.pin
    if seen[key] then return end
    seen[key] = true
    table.insert(route.pending,d)
    local function nextOne()
        if route.sending or not route.pending[1] then return end
        if routes[scope] ~= route or (sid and host.current() ~= sid) then
            table.clear(route.pending)
            fail()
            return
        end
        local pin = table.remove(route.pending,1)
        route.sending = true
        local function done(ok)
            route.sending = false
            if ok then
                host.notice(if sid then "Comment sent to chat" else "Comment sent to design agent")
            else
                fail()
            end
            nextOne()
        end
        local function deliver(id, config)
            if routes[scope] ~= route or type(id) ~= "string" or id == "" then done(false) return end
            local req = config or {}
            req.session = id
            req.text = pin.text
            req.message_id = host.id()
            host.send(req):after(function()
                route.session = id
                if not sid then
                    dedicated[d.did] = id
                    host.link(id, d.did, tab.title)
                end
                done(true)
            end, function() done(false) end)
        end
        if route.session then
            deliver(route.session)
        else
            local plan, req
            if M.plan then plan, req = M.plan() end
            if not plan or not req or plan.cloud then
                route.sending = false
                table.clear(route.pending)
                host.notice("Choose a local project and model in New Chat, then queue your saved comment.")
                return
            end
            req.fresh = true
            req.project, req.device, req.branch = plan.project, plan.device, plan.branch
            req.cwd, req.worktree = plan.cwd, plan.worktree
            host.create({project=plan.project,branch=plan.branch,
                device=if plan.project then nil else plan.device,
                cwd=if plan.worktree then nil else plan.cwd}):after(function(id)
                    deliver(id, req)
                end, function() done(false) end)
        end
    end
    nextOne()
end

return M
