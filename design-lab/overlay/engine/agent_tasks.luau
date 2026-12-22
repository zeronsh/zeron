-- Tasks with skills, styles, editable plans and worker specs (audit 190),
-- the local counterpart of the format's start_task and spawn_agents. Plans persist
-- in the plugin's key/value store. The person edits them in Agent desk, agents
-- with design_task. Every write checks the revision. Lane 24 launches the
-- workers from the specs returned by split. This module never starts chats.
local M = {}

M.MAX_STEPS = 40
M.MAX_WORKERS = 10
M.STATUSES = { todo = true, doing = true, done = true, skipped = true }
M.WHERE = { new = true, existing = true, browser = true, chat = true }

-- Deliverable words mapped to guides, short names resolved by the guide aliases.
M.SUGGEST = {
    { words = { "landing", "marketing", "promo", "homepage", "website", "site" }, guides = { "landing-page" } },
    { words = { "dashboard", "console", "admin", "tool", "editor", "web app", "webapp", "saas" }, guides = { "web-app", "table" } },
    { words = { "mobile", "ios", "android", "phone", "app screen" }, guides = { "mobile-app" } },
    { words = { "slide", "deck", "presentation", "pitch" }, guides = { "slides" } },
    { words = { "logo", "wordmark", "brand mark", "monogram" }, guides = { "logo" } },
    { words = { "chart", "graph", "plot", "metric" }, guides = { "charts" } },
    { words = { "table", "spreadsheet", "grid of rows" }, guides = { "table" } },
    { words = { "component", "button", "design system", "library", "kit" }, guides = { "components", "design-system" } },
    { words = { "code", "html", "react", "implement", "tailwind" }, guides = { "code", "tailwind" } },
    { words = { "poster", "cover", "headline", "hero" }, guides = { "composition" } },
    { words = { "research", "compare", "comparison", "evaluate", "plan", "brief", "whiteboard" }, guides = { "whiteboard" } },
    { words = { "competitor", "competitive" }, guides = { "competitive-research", "whiteboard" } },
    { words = { "sitemap", "site map", "pages of" }, guides = { "sitemap", "whiteboard" } },
    { words = { "candidate", "recruit", "hiring", "profile" }, guides = { "recruiting", "whiteboard" } },
    { words = { "trip", "travel", "itinerary" }, guides = { "travel", "whiteboard" } },
    { words = { "pull request", "pr review", "review prs", "github pr" }, guides = { "pr-review", "whiteboard" } },
    { words = { "photo", "illustration", "image", "picture", "artwork" }, guides = { "generate" } },
    { words = { "shader", "texture", "material", "glow", "grain", "effect" }, guides = { "goodies" } },
}

local function fail(msg) error("bad_params: " .. msg, 0) end
local function text(v, limit, what)
    if v == nil then return nil end
    if type(v) ~= "string" then fail(what .. " must be text") end
    if #v > limit then fail(`{what} is longer than {limit} characters`) end
    return v
end

function M.suggest(request)
    local hay = string.lower(tostring(request or ""))
    local out, seen = {}, {}
    for _, rule in M.SUGGEST do
        for _, w in rule.words do
            if string.find(hay, w, 1, true) then
                for _, g in rule.guides do
                    if not seen[g] then seen[g] = true table.insert(out, g) end
                end
                break
            end
        end
    end
    return out
end

local function clean_steps(list, old)
    if type(list) ~= "table" then fail("steps must be a list") end
    if #list > M.MAX_STEPS then fail(`A plan has at most {M.MAX_STEPS} steps`) end
    local prior = {}
    for _, s in (old or {}) do prior[s.id] = s end
    local out, ids, n = {}, {}, 0
    for i, s in list do
        if type(s) == "string" then s = { text = s } end
        if type(s) ~= "table" then fail(`Step {i} must be text or \{text, status\}`) end
        local t = text(s.text, 500, `Step {i}`)
        if not t or not string.find(t, "%S") then fail(`Step {i} needs text`) end
        local status = s.status or (s.id and prior[s.id] and prior[s.id].status) or "todo"
        if not M.STATUSES[status] then fail(`Step {i} status must be todo, doing, done or skipped`) end
        local id = s.id
        if type(id) ~= "string" or not string.match(id, "^s%d+$") or ids[id] then
            repeat n += 1 id = "s" .. n until not ids[id] and not prior[id]
        end
        ids[id] = true
        table.insert(out, { id = id, text = t, status = status, node = text(s.node, 120, `Step {i} node`), checkpoint = s.checkpoint == true or nil })
    end
    return out
end

-- kv = { get(key), set(key, value) }; now() -> seconds; uid() -> unique token
function M.new(kv, now, uid)
    local self = {}

    local function index_key(scope) return "tasks:" .. scope end
    local function load(id)
        if type(id) ~= "string" or not string.match(id, "^t[%w]+$") then fail("Unknown task id") end
        local t = kv.get("task:" .. id)
        if type(t) ~= "table" then fail("Unknown task " .. id) end
        return t
    end

    function self.start(args, chat, did)
        local where = args.where or (if did then "existing" else "new")
        if not M.WHERE[where] then fail("where must be new, existing, browser or chat") end
        if where == "existing" and not did then fail("where=existing needs did") end
        local request = text(args.request, 4000, "request") or ""
        local direction = text(args.direction, 2000, "direction") or ""
        local outline = args.outline or {}
        if type(outline) ~= "table" then fail("outline must be a list of strings") end
        local skills = {}
        for _, s in (if type(args.skills) == "table" then args.skills else {}) do
            if type(s) == "string" and #s <= 120 then table.insert(skills, s) end
        end
        for _, g in M.suggest(request .. " " .. direction) do
            if not table.find(skills, g) then table.insert(skills, g) end
        end
        local id = "t" .. uid()
        local task = {
            id = id, did = did, chat = chat, where = where, request = request, direction = direction,
            skills = skills, style = nil, revision = 1, created = now(), updated = now(),
            steps = clean_steps(outline, nil), workers = {},
        }
        kv.set("task:" .. id, task)
        local scope = did or ("chat:" .. tostring(chat))
        local list = kv.get(index_key(scope)) or {}
        table.insert(list, 1, id)
        while #list > 20 do kv.set("task:" .. table.remove(list), nil) end
        kv.set(index_key(scope), list)
        return task
    end

    function self.get(id) return load(id) end

    function self.list(scope)
        local out = {}
        for _, id in (kv.get(index_key(scope)) or {}) do
            local t = kv.get("task:" .. id)
            if type(t) == "table" then
                local done = 0
                for _, s in t.steps do if s.status == "done" or s.status == "skipped" then done += 1 end end
                table.insert(out, { id = t.id, request = t.request, where = t.where, steps = #t.steps, done = done,
                    revision = t.revision, updated = t.updated, workers = #t.workers })
            end
        end
        return out
    end

    -- Change the plan, direction, skills or style. expected must equal the
    -- current revision, so the person's edits and the agent's never race.
    function self.update(id, args)
        -- A copy: a refused change leaves the stored plan as it was.
        local t = table.clone(load(id))
        if tonumber(args.expected) ~= t.revision then
            return nil, { error = "Plan changed. Read it again and reapply your change.", task = t }
        end
        if args.steps ~= nil then t.steps = clean_steps(args.steps, t.steps) end
        if args.direction ~= nil then t.direction = text(args.direction, 2000, "direction") end
        if args.request ~= nil then t.request = text(args.request, 4000, "request") end
        if args.skills ~= nil then
            if type(args.skills) ~= "table" then fail("skills must be a list") end
            local list = {}
            for _, s in args.skills do if type(s) == "string" and #s <= 120 then table.insert(list, s) end end
            t.skills = list
        end
        if args.style ~= nil then
            if args.style == false or (type(args.style) == "table" and next(args.style) == nil) then
                t.style = nil
            elseif type(args.style) == "table" and type(args.style.name) == "string" then
                t.style = { name = args.style.name, params = if type(args.style.params) == "table" then args.style.params else {} }
            else
                fail("style must be {name, params}")
            end
        end
        t.revision += 1
        t.updated = now()
        kv.set("task:" .. id, t)
        return t
    end

    -- Worker specs for parallel launch. exists(did, nodeId) checks scope;
    -- overlaps(did, a, b) reports nested scopes.
    function self.split(id, workers, exists, overlaps)
        local t = load(id)
        if not t.did then fail("Split needs a task on a design (start it with did)") end
        if type(workers) ~= "table" or #workers == 0 then fail("Give workers as a list of {title, prompt, nodes}") end
        if #workers > M.MAX_WORKERS then fail(`At most {M.MAX_WORKERS} workers at once`) end
        local taken, specs = {}, {}
        for i, w in workers do
            if type(w) ~= "table" then fail(`Worker {i} must be \{title, prompt, nodes\}`) end
            local prompt = text(w.prompt, 4000, `Worker {i} prompt`)
            if not prompt or not string.find(prompt, "%S") then fail(`Worker {i} needs a prompt`) end
            local title = text(w.title, 120, `Worker {i} title`) or `Worker {i}`
            if type(w.nodes) ~= "table" or #w.nodes == 0 then fail(`Worker {i} needs at least one node to work in`) end
            for _, n in w.nodes do
                if type(n) ~= "string" or not exists(t.did, n) then fail(`Worker {i}: no node {tostring(n)} in this design`) end
                for other, owner in taken do
                    if other == n or (overlaps and overlaps(t.did, other, n)) then
                        fail(`Worker {i} and worker {owner} share node {n}. Give each worker its own container.`)
                    end
                end
                taken[n] = i
            end
            table.insert(specs, { id = `{t.id}-w{i}`, title = title, prompt = prompt, nodes = table.clone(w.nodes) })
        end
        for _, s in specs do s.brief = M.brief(t, s) s.did = t.did s.style = t.style s.skills = t.skills end
        t.workers = specs
        t.revision += 1
        t.updated = now()
        kv.set("task:" .. id, t)
        return { task = t, workers = specs, launch = "lane24" }
    end

    return self
end

-- A self-contained prompt for a worker chat: it inherits nothing.
function M.brief(task, spec)
    local lines = {
        `Design Lab worker: {spec.title}.`,
        `Design did={task.did}. Work only inside node{if #spec.nodes > 1 then "s" else ""} {table.concat(spec.nodes, ", ")}. Do not change nodes outside them.`,
        "Call design_state with that did first and pass its version as expectedVersion on every design_execute. On a conflict, re-read and reapply only your change.",
    }
    if task.style then
        local parts = {}
        for k, v in task.style.params or {} do table.insert(parts, `{k}={v}`) end
        table.sort(parts)
        table.insert(lines, `Load the style with design_style name="{task.style.name}" and params {table.concat(parts, ", ")}.`)
    end
    if #task.skills > 0 then
        table.insert(lines, "Read these guides with design_guide first: " .. table.concat(task.skills, ", ") .. ".")
    end
    if task.direction and task.direction ~= "" then table.insert(lines, "Direction: " .. task.direction) end
    table.insert(lines, "Task: " .. spec.prompt)
    table.insert(lines, `When done, mark your step in design_task id={task.id} with the latest revision.`)
    return table.concat(lines, "\n")
end

return M
