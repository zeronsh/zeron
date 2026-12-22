-- Source-linked cards for whiteboards and research (audit 193): each card
-- keeps its URL, kind, capture time and refresh interval on the node
-- (`labSource`), so a board can list stale sources and refresh them in a
-- repeatable way. Cards are ordinary editable frames. Pure node building and
-- listing; the service applies updates as undoable edits.
local M = {}

M.KINDS = { web = true, doc = true, repo = true, pr = true, profile = true, place = true, product = true, note = true }
M.DEFAULT_REFRESH = 7 * 24 * 3600

local function fail(msg) error("bad_params: " .. msg, 0) end

local function str(v, limit, what, required)
    if v == nil or v == "" then
        if required then fail(what .. " is required") end
        return nil
    end
    if type(v) ~= "string" then fail(what .. " must be text") end
    if #v > limit then fail(`{what} is longer than {limit} characters`) end
    return v
end

function M.check_url(url)
    url = str(url, 2048, "url", true)
    if not (string.find(url, "^https?://[%w%-%._~%%]+") or string.find(url, "^file:///") or string.find(url, "^design:")) then
        fail("url must be http(s), file:/// or a design: reference")
    end
    if string.find(url, "[%s%c]") then fail("url cannot contain spaces") end
    return url
end

local function host_of(url)
    return string.match(url, "^https?://([^/?#]+)") or string.match(url, "^(%a+):") or url
end

local function fields_of(list)
    if list == nil then return {} end
    if type(list) ~= "table" then fail("fields must be a list of {label, value}") end
    local out = {}
    if #list == 0 and next(list) ~= nil then
        local keys = {}
        for k in list do table.insert(keys, k) end
        table.sort(keys)
        local tmp = {}
        for _, k in keys do table.insert(tmp, { label = k, value = list[k] }) end
        list = tmp
    end
    if #list > 12 then fail("At most 12 fields per card") end
    for i, f in list do
        if type(f) ~= "table" then fail(`Field {i} must be \{label, value\}`) end
        table.insert(out, { label = str(tostring(f.label or ""), 60, `Field {i} label`, true),
            value = str(tostring(f.value or ""), 300, `Field {i} value`, true) })
    end
    return out
end

-- The card's meta and the node to Insert.
function M.card(spec, now)
    if type(spec) ~= "table" then fail("SourceCard takes {url, title, summary?, fields?, kind?, refresh?}") end
    local url = M.check_url(spec.url)
    local title = str(spec.title, 200, "title", true)
    local summary = str(spec.summary, 2000, "summary", false)
    local kind = spec.kind or "web"
    if not M.KINDS[kind] then fail("kind must be web, doc, repo, pr, profile, place, product or note") end
    local refresh = spec.refresh
    if refresh ~= nil and (type(refresh) ~= "number" or refresh < 0 or refresh > 365 * 24 * 3600) then
        fail("refresh is seconds between 0 and one year (0 = never)")
    end
    local fields = fields_of(spec.fields)
    local width = if type(spec.width) == "number" then math.clamp(spec.width, 200, 960) else 360
    local meta = { url = url, kind = kind, captured = now, refresh = refresh or M.DEFAULT_REFRESH,
        fields = if #fields > 0 then fields else nil }
    local children = {
        { type = "text", name = "Source title", content = title, fontSize = 16, fontWeight = 600, fill = "#18181B", width = "fill_container" },
        { type = "text", name = "Source link", content = host_of(url), fontSize = 12, fill = "#71717A", width = "fill_container" },
    }
    if summary then
        table.insert(children, { type = "text", name = "Source summary", content = summary, fontSize = 13, lineHeight = 1.45, fill = "#27272A", width = "fill_container" })
    end
    for i, f in fields do
        table.insert(children, { type = "frame", name = "Source field " .. i, layout = "horizontal", gap = 8, width = "fill_container",
            children = {
                { type = "text", name = "Label", content = f.label, fontSize = 12, fill = "#71717A", width = 96 },
                { type = "text", name = "Value", content = f.value, fontSize = 12, fill = "#18181B", width = "fill_container" },
            } })
    end
    table.insert(children, { type = "text", name = "Source captured", content = "Captured " .. os.date("!%Y-%m-%d %H:%M UTC", now), fontSize = 11, fill = "#A1A1AA", width = "fill_container" })
    return {
        type = "frame", name = title, layout = "vertical", gap = 8, padding = 16, width = width,
        cornerRadius = 10, fill = "#FFFFFF", stroke = { fill = "#E4E4E7", thickness = 1 },
        labSource = meta, children = children,
    }, meta
end

-- Every card in a document: id, title, url, age and whether it is stale.
function M.list(doc, now)
    local out = {}
    local function walk(n, page)
        if type(n) ~= "table" then return end
        if type(n.labSource) == "table" and type(n.labSource.url) == "string" then
            local m = n.labSource
            local age = now - (tonumber(m.captured) or 0)
            local every = tonumber(m.refresh) or M.DEFAULT_REFRESH
            table.insert(out, { id = n.id, title = n.name, url = m.url, kind = m.kind, page = page,
                captured = m.captured, age = age, refresh = every, stale = every > 0 and age >= every })
        end
        for _, c in (n.children or {}) do walk(c, page) end
    end
    for _, root in (doc.children or {}) do walk(root, root.page) end
    table.sort(out, function(a, b)
        if a.stale ~= b.stale then return a.stale end
        return (a.captured or 0) < (b.captured or 0)
    end)
    return out
end

-- Edit ops that refresh one card: summary text, fields and capture time.
-- `node` is the card as stored. Returns ops for the service's Ops.run.
function M.refresh_ops(node, args, now)
    if type(node) ~= "table" or type(node.labSource) ~= "table" then fail("Not a source card") end
    local meta = table.clone(node.labSource)
    meta.captured = now
    if args.url ~= nil then meta.url = M.check_url(args.url) end
    if args.refresh ~= nil then
        if type(args.refresh) ~= "number" or args.refresh < 0 or args.refresh > 365 * 24 * 3600 then
            fail("refresh is seconds between 0 and one year (0 = never)")
        end
        meta.refresh = args.refresh
    end
    local ops = {}
    local summary = str(args.summary, 2000, "summary", false)
    local title = str(args.title, 200, "title", false)
    local fields = if args.fields ~= nil then fields_of(args.fields) else nil
    if fields then meta.fields = if #fields > 0 then fields else nil end
    local props = { labSource = meta }
    if title then props.name = title end
    table.insert(ops, { op = "update", id = node.id, props = props })
    local has_summary = false
    for _, c in (node.children or {}) do
        if c.name == "Source summary" then
            has_summary = true
            if summary then table.insert(ops, { op = "update", id = c.id, props = { content = summary } }) end
        elseif c.name == "Source captured" then
            table.insert(ops, { op = "update", id = c.id, props = { content = "Captured " .. os.date("!%Y-%m-%d %H:%M UTC", now) } })
        elseif c.name == "Source title" and title then
            table.insert(ops, { op = "update", id = c.id, props = { content = title } })
        elseif c.name == "Source link" and args.url ~= nil then
            table.insert(ops, { op = "update", id = c.id, props = { content = host_of(meta.url) } })
        elseif fields and type(c.name) == "string" and string.match(c.name, "^Source field %d+$") then
            table.insert(ops, { op = "delete", ids = { c.id } })
        end
    end
    if summary and not has_summary then
        table.insert(ops, { op = "insert", parent = node.id, index = 2,
            node = { type = "text", name = "Source summary", content = summary, fontSize = 13, lineHeight = 1.45, fill = "#27272A", width = "fill_container" } })
    end
    if fields then
        -- New rows go where the old ones were: before the capture line.
        local kept = {}
        for _, c in (node.children or {}) do
            if not (type(c.name) == "string" and string.match(c.name, "^Source field %d+$")) then table.insert(kept, c.name) end
        end
        if summary and not has_summary then table.insert(kept, math.min(3, #kept + 1), "Source summary") end
        local at = table.find(kept, "Source captured")
        local base = if at then at - 1 else #kept
        for i, f in fields do
            table.insert(ops, { op = "insert", parent = node.id, index = base + i - 1, node = { type = "frame", name = "Source field " .. i, layout = "horizontal", gap = 8, width = "fill_container",
                children = {
                    { type = "text", name = "Label", content = f.label, fontSize = 12, fill = "#71717A", width = 96 },
                    { type = "text", name = "Value", content = f.value, fontSize = 12, fill = "#18181B", width = "fill_container" },
                } } })
        end
    end
    return ops, meta
end

return M
