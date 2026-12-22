-- Scoped project files (audit 187): the text files a design uses, such as
-- shaders and scripts, under the same rules as the format's ReadAsset, WriteAsset
-- and EditAsset. Files live in the design's project record (`design_projects`
-- sources), so a design project export carries them. Nothing touches disk.
local M = {}

M.LIMIT = 1024 * 1024
M.TOTAL = 8 * 1024 * 1024
M.COUNT = 256
M.EXTENSIONS = { glsl = true, frag = true, js = true, mjs = true, json = true, svg = true, txt = true, md = true, css = true }

local function fail(msg) error("bad_params: " .. msg, 0) end

-- A clean relative path, or an error naming the rule it broke.
function M.check(path)
    if type(path) ~= "string" or path == "" then fail("Give a relative file path such as shaders/glow.glsl") end
    local p = string.gsub(path, "^%./", "")
    if #p > 256 then fail("Path is longer than 256 characters") end
    if string.find(p, "^%a[%w+.-]*:") then fail("Use a path relative to the document, without a scheme") end
    if string.sub(p, 1, 1) == "/" or string.find(p, "\\", 1, true) then fail("Use forward slashes and no leading /") end
    if string.find(p, "%c") then fail("Path contains control characters") end
    for part in string.gmatch(p, "[^/]+") do
        if part == ".." or part == "." then fail("Paths cannot contain . or .. segments") end
        if string.sub(part, 1, 1) == "." then fail("Files in hidden folders or hidden files are not allowed") end
    end
    if string.find(p, "//", 1, true) or string.sub(p, -1) == "/" then fail("Name a file, not a folder") end
    local ext = string.lower(string.match(p, "%.([%w]+)$") or "")
    if not M.EXTENSIONS[ext] then
        fail("Only text files: .glsl, .frag, .js, .mjs, .json, .svg, .txt, .md and .css")
    end
    return p
end

local function lookup(map, p)
    if map[p] ~= nil then return p end
    if map["./" .. p] ~= nil then return "./" .. p end
    return nil
end

local function size_of(map)
    local n, bytes = 0, 0
    for _, text in map do
        n += 1
        bytes += #text
    end
    return n, bytes
end

-- store = { load(did) -> {[path]=text}, save(did, map) }
-- library(id) -> text or nil, read-only `library://<id>` sources.
function M.new(store, library)
    local self = {}

    function self.list(did)
        local map, out = store.load(did), {}
        for path, text in map do
            table.insert(out, { path = string.gsub(path, "^%./", ""), size = #text })
        end
        table.sort(out, function(a, b) return a.path < b.path end)
        local n, bytes = size_of(map)
        return { files = out, count = n, bytes = bytes, limits = { file = M.LIMIT, total = M.TOTAL, count = M.COUNT } }
    end

    function self.read(did, path)
        if type(path) == "string" and string.sub(path, 1, 10) == "library://" then
            local text = library and library(string.sub(path, 11))
            if type(text) ~= "string" then fail("No library source at " .. path .. ". List ids with design_library.") end
            return text
        end
        local p = M.check(path)
        local map = store.load(did)
        local key = lookup(map, p)
        if not key then fail("No file at " .. p .. ". List files with design_files action=list.") end
        return map[key]
    end

    local function put(did, p, text)
        if type(text) ~= "string" then fail("File content must be text") end
        if #text > M.LIMIT then fail("Files are limited to 1 MiB") end
        if not utf8.len(text) then fail("File content must be UTF-8 text") end
        local map = store.load(did)
        local key = lookup(map, p) or p
        local old = map[key]
        -- Limits are checked before the map changes: the store may hand out
        -- its live map (design_execute does), and a refused write must leave
        -- nothing behind.
        local n, bytes = size_of(map)
        if old == nil then n += 1 end
        bytes += #text - (if old then #old else 0)
        if n > M.COUNT then fail(`A design keeps at most {M.COUNT} files`) end
        if bytes > M.TOTAL then fail("A design keeps at most 8 MiB of files") end
        map[key] = text
        store.save(did, map)
        return { path = p, size = #text, created = old == nil }
    end

    function self.write(did, path, text)
        if type(path) == "string" and string.sub(path, 1, 10) == "library://" then
            fail("Library sources are read-only. Copy one with WriteAsset(\"shaders/name.glsl\", ReadAsset(\"library://...\")).")
        end
        return put(did, M.check(path), text)
    end

    -- edits = { {find, replace, all?} }, applied in order; nothing is written
    -- unless every edit applies.
    function self.edit(did, path, edits)
        local p = M.check(path)
        if type(edits) ~= "table" or #edits == 0 then fail("Give a list of {find, replace} edits") end
        local text = self.read(did, p)
        for i, e in edits do
            if type(e) ~= "table" or type(e.find) ~= "string" or e.find == "" or type(e.replace) ~= "string" then
                fail(`Edit {i} needs find and replace text`)
            end
            local count, at = 0, 1
            while true do
                local s, f = string.find(text, e.find, at, true)
                if not s then break end
                count += 1
                at = f + 1
            end
            if count == 0 then fail(`Edit {i}: find text not found`) end
            if count > 1 and not e.all then fail(`Edit {i}: find text occurs {count} times. Add context or set all = true.`) end
            local parts, pos = {}, 1
            while true do
                local s, f = string.find(text, e.find, pos, true)
                if not s or (not e.all and #parts > 0) then break end
                table.insert(parts, string.sub(text, pos, s - 1))
                table.insert(parts, e.replace)
                pos = f + 1
            end
            table.insert(parts, string.sub(text, pos))
            text = table.concat(parts)
        end
        return put(did, p, text)
    end

    function self.delete(did, path)
        local p = M.check(path)
        local map = store.load(did)
        local key = lookup(map, p)
        if not key then fail("No file at " .. p) end
        map[key] = nil
        store.save(did, map)
        return { path = p, deleted = true }
    end

    return self
end

return M
