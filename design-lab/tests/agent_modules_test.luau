-- Unit tests for lane 25's pure engine modules (styles, files, tasks, sources,
-- pairing, SHA-256). Run by agent_modules_test.py, which copies the modules
-- and a fixture of the real style data beside this file.
local Styles = require("./agent_styles")
local Files = require("./agent_files")
local Tasks = require("./agent_tasks")
local Sources = require("./agent_sources")
local Pair = require("./agent_pair")
local sha = require("./agent_sha")
local styledata = require("./styles_fixture")

local passed, failed = 0, 0
local function check(name, cond, detail)
    if cond then
        passed += 1
    else
        failed += 1
        print("FAIL " .. name .. (if detail ~= nil then ": " .. tostring(detail) else ""))
    end
end
local function errs(f, ...)
    local ok, e = pcall(f, ...)
    return if ok then nil else tostring(e)
end
local function has(s, part) return type(s) == "string" and string.find(s, part, 1, true) ~= nil end

local function deep(v)
    if type(v) ~= "table" then return v end
    local o = {}
    for k, x in v do o[k] = deep(x) end
    return o
end
-- A store that copies on the way in and out, like the database does.
local function kv()
    local data = {}
    return {
        get = function(k) return deep(data[k]) end,
        set = function(k, v) data[k] = deep(v) end,
        raw = data,
    }
end

-- SHA-256 -------------------------------------------------------------------
check("sha empty", sha("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
check("sha abc", sha("abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
check("sha 2 blocks", sha("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq") == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")

-- Styles --------------------------------------------------------------------
local S = Styles.new(function(name) return styledata[name] end)
local all = S.list()
check("styles all listed", #all == 63, #all)
check("styles query", #S.list("aerial") >= 1 and S.list("aerial")[1].name == "Aerial Gravitas")
local spec = S.params("style/aerial-gravitas")
check("styles slug lookup", spec and spec.name == "Aerial Gravitas")
check("styles role order", spec.params[1].name == "headings" and spec.params[2].name == "body")
local missing_name, why = S.params("Nope")
check("styles unknown", missing_name == nil and has(why, "Unknown style"))
for _, p in spec.params do
    check("styles option list " .. p.name, #p.options > 0 and table.find(p.options, p.suggested) ~= nil, p.suggested)
end
local r, bad = S.resolve("Aerial Gravitas", { headings = spec.params[1].suggested })
check("styles missing reported", r == nil and #bad.missing == #spec.params - 1)
local given = {}
for _, p in spec.params do given[p.name] = string.upper(p.suggested) end
given.bogus = "x"
r, bad = S.resolve("Aerial Gravitas", given)
check("styles unknown param refused", r == nil and bad.invalid[1].name == "bogus")
given.bogus = nil
given.headings = "Comic Sans"
r, bad = S.resolve("Aerial Gravitas", given)
check("styles bad option refused", r == nil and bad.invalid[1].name == "headings" and #bad.invalid[1].options > 0)
given.headings = spec.params[1].suggested
r = S.resolve("Aerial Gravitas", given)
check("styles resolved case-insensitively", r ~= nil and r.params.body == spec.params[2].suggested)
check("styles font token", r.tokens["font.headings"].type == "string")
local colors = 0
for _, t in r.tokens do if t.type == "color" then colors += 1 end end
check("styles colour tokens", colors > 0, colors)
check("styles brief", has(r.brief, "Aerial Gravitas"))
local chip = S.chip(r)
check("styles chip has no middle dot", not has(chip, "\u{B7}") and has(chip, "[style: Aerial Gravitas; headings="), chip)
local cname, cparams = Styles.parse_chip(chip)
check("styles chip round trip", cname == "Aerial Gravitas" and cparams.headings == r.params.headings, cname)
local oname, oparams = Styles.parse_chip("[style: Playful \u{B7} headings=Inter \u{B7} body=Geist]")
check("styles old chip parses", oname == "Playful" and oparams.body == "Geist")
check("styles broken data degrades", #Styles.new(function() error("gone") end).list() == 0)

-- Files ---------------------------------------------------------------------
for _, bad in { "", "/abs.txt", "../up.txt", "a/../b.txt", ".env.txt", "a/.git/x.txt", "http://x.txt", "c:x.txt", "a\\b.txt", "x.exe", "dir/", "a//b.txt", "a\nb.txt", string.rep("a", 260) .. ".txt" } do
    check("files refuse " .. string.sub(bad, 1, 20), errs(Files.check, bad) ~= nil)
end
check("files accept nested", Files.check("./shaders/glow.GLSL") == "shaders/glow.GLSL")
local maps = {}
local store = { load = function(did) return maps[did] or {} end, save = function(did, m) maps[did] = m end }
local F = Files.new(store, function(id) return if id == "shader/a" then "void main(){}" else nil end)
check("files write", F.write("d1", "a.txt", "hello").created == true)
check("files overwrite", F.write("d1", "a.txt", "hello world").created == false)
check("files read", F.read("d1", "./a.txt") == "hello world")
check("files library read", F.read("d1", "library://shader/a") == "void main(){}")
check("files library missing", has(errs(F.read, "d1", "library://none"), "No library source"))
check("files library read-only", has(errs(F.write, "d1", "library://shader/a", "x"), "read-only"))
check("files utf8 only", has(errs(F.write, "d1", "b.txt", "\255\254"), "UTF-8"))
check("files size", has(errs(F.write, "d1", "big.txt", string.rep("x", Files.LIMIT + 1)), "1 MiB"))
F.write("d1", "e.txt", "one two one")
check("files ambiguous edit refused", has(errs(F.edit, "d1", "e.txt", { { find = "one", replace = "1" } }), "2 times"))
check("files edit all", F.edit("d1", "e.txt", { { find = "one", replace = "1", all = true } }) and F.read("d1", "e.txt") == "1 two 1")
check("files edits atomic", errs(F.edit, "d1", "e.txt", { { find = "two", replace = "2" }, { find = "zzz", replace = "" } }) ~= nil and F.read("d1", "e.txt") == "1 two 1")
check("files delete", F.delete("d1", "e.txt").deleted and has(errs(F.read, "d1", "e.txt"), "No file"))
check("files list", #F.list("d1").files == 1 and F.list("d1").files[1].path == "a.txt")
-- A live map (design_execute's): a refused write leaves it unchanged.
local live = {}
local LF = Files.new({ load = function() return live end, save = function(_, m) live = m end }, nil)
local saved = Files.COUNT
Files.COUNT = 2
LF.write("x", "1.txt", "a")
LF.write("x", "2.txt", "b")
check("files count limit", has(errs(LF.write, "x", "3.txt", "c"), "at most 2 files"))
check("files refused write leaves live map", live["3.txt"] == nil)
check("files overwrite at the limit allowed", LF.write("x", "2.txt", "bb").created == false)
Files.COUNT = saved

-- Tasks ---------------------------------------------------------------------
local store_t = kv()
local n = 0
local T = Tasks.new(store_t, function() return 1000 end, function() n += 1 return "id" .. n end)
check("tasks suggest", table.find(Tasks.suggest("A landing page with a pricing table"), "landing-page") ~= nil)
check("tasks where checked", has(errs(T.start, { where = "moon" }, "c1", nil), "where must be"))
check("tasks existing needs did", has(errs(T.start, { where = "existing" }, "c1", nil), "needs did"))
local task = T.start({ request = "Marketing site", outline = { "Hero", { text = "Pricing", status = "doing" } } }, "c1", "d1")
check("tasks started", task.revision == 1 and #task.steps == 2 and task.steps[2].status == "doing" and task.where == "existing")
check("tasks skills suggested", table.find(task.skills, "landing-page") ~= nil)
check("tasks listed", #T.list("d1") == 1 and T.list("d1")[1].steps == 2)
local stale, conflict = T.update(task.id, { expected = 5, steps = { "x" } })
check("tasks stale revision", stale == nil and has(conflict.error, "Plan changed") and conflict.task.revision == 1)
check("tasks bad status refused", errs(T.update, task.id, { expected = 1, steps = { { text = "a", status = "lost" } } }) ~= nil)
check("tasks refused update keeps plan", T.get(task.id).revision == 1 and #T.get(task.id).steps == 2)
local up = T.update(task.id, { expected = 1, steps = { { id = task.steps[2].id, text = "Pricing" }, "Footer" }, style = { name = "Playful", params = { headings = "Inter" } } })
check("tasks update keeps status by id", up.revision == 2 and up.steps[1].status == "doing" and up.steps[2].status == "todo")
check("tasks style set", up.style.name == "Playful")
check("tasks steps capped", has(errs(T.update, task.id, { expected = 2, steps = table.create(Tasks.MAX_STEPS + 1, "s") }), "at most"))
local exists = function(_, id) return id == "a" or id == "b" or id == "a1" end
local overlaps = function(_, x, y) return (x == "a" and y == "a1") or (x == "a1" and y == "a") end
check("tasks split nodes must exist", has(errs(T.split, task.id, { { prompt = "p", nodes = { "zz" } } }, exists, overlaps), "no node zz"))
check("tasks split shared nodes", has(errs(T.split, task.id, { { prompt = "p", nodes = { "a" } }, { prompt = "q", nodes = { "a" } } }, exists, overlaps), "share node"))
check("tasks split nested nodes", has(errs(T.split, task.id, { { prompt = "p", nodes = { "a" } }, { prompt = "q", nodes = { "a1" } } }, exists, overlaps), "share node"))
check("tasks split cap", has(errs(T.split, task.id, table.create(Tasks.MAX_WORKERS + 1, { prompt = "p", nodes = { "b" } }), exists, overlaps), "At most"))
local sp = T.split(task.id, { { title = "Hero", prompt = "Make the hero", nodes = { "a" } }, { prompt = "Pricing", nodes = { "b" } } }, exists, overlaps)
check("tasks split specs", #sp.workers == 2 and sp.launch == "lane24" and sp.workers[2].title == "Worker 2")
check("tasks brief self-contained", has(sp.workers[1].brief, "did=d1") and has(sp.workers[1].brief, "expectedVersion") and has(sp.workers[1].brief, "Playful"))
check("tasks split bumps revision", T.get(task.id).revision == 3)
local chat_task = T.start({}, "c9", nil)
check("tasks chat scope", chat_task.where == "new" and #T.list("chat:c9") == 1)
check("tasks split needs a design", has(errs(T.split, chat_task.id, { { prompt = "p", nodes = { "a" } } }, exists), "needs a task on a design"))
for _ = 1, 21 do T.start({}, "c9", nil) end
check("tasks index capped at 20", #T.list("chat:c9") == 20 and store_t.raw["task:" .. chat_task.id] == nil)
check("tasks unknown id", has(errs(T.get, "../x"), "Unknown task"))

-- Sources -------------------------------------------------------------------
local node, meta = Sources.card({ url = "https://example.com/a?b", title = "Example", summary = "S", fields = { price = "9", plan = "Pro" } }, 1000)
check("sources card meta", meta.url == "https://example.com/a?b" and meta.refresh == Sources.DEFAULT_REFRESH and #meta.fields == 2)
check("sources fields sorted", meta.fields[1].label == "plan")
check("sources card children", node.children[2].content == "example.com" and node.children[#node.children].name == "Source captured")
check("sources url schemes", errs(Sources.check_url, "javascript:alert(1)") ~= nil and errs(Sources.check_url, "https://a b") ~= nil
    and Sources.check_url("file:///x") == "file:///x" and Sources.check_url("design:d1/n1") == "design:d1/n1")
check("sources kind checked", has(errs(Sources.card, { url = "https://a.b", title = "t", kind = "tweet" }), "kind must be"))
check("sources field cap", errs(Sources.card, { url = "https://a.b", title = "t", fields = table.create(13, { label = "a", value = "b" }) }) ~= nil)
local function ids(n0, prefix)
    n0.id = prefix
    for i, c in (n0.children or {}) do ids(c, prefix .. "." .. i) end
    return n0
end
local old = ids(Sources.card({ url = "https://a.b", title = "Old", fields = { { label = "x", value = "1" } } }, 0), "c1")
local fresh = ids(Sources.card({ url = "https://b.c", title = "Fresh", refresh = 0 }, 0), "c2")
local list = Sources.list({ children = { { id = "f", page = "p1", children = { fresh, old } } } }, 30 * 24 * 3600)
check("sources stale first", #list == 2 and list[1].id == "c1" and list[1].stale and not list[2].stale and list[1].page == "p1")
local ops, newmeta = Sources.refresh_ops(old, { summary = "New summary", fields = { { label = "y", value = "2" }, { label = "z", value = "3" } } }, 5000)
check("sources refresh meta", newmeta.captured == 5000 and newmeta.fields[1].label == "y" and newmeta.url == "https://a.b")
local inserted_summary, field_index, deleted = nil, {}, 0
for _, op in ops do
    if op.op == "insert" and op.node.name == "Source summary" then inserted_summary = op.index end
    if op.op == "insert" and string.match(op.node.name, "^Source field") then table.insert(field_index, op.index) end
    if op.op == "delete" then deleted += 1 end
end
-- Old: title, link, field 1, captured. After: title, link, summary, y, z, captured.
check("sources summary inserted", inserted_summary == 2)
check("sources old fields deleted", deleted == 1)
check("sources new fields before captured", field_index[1] == 3 and field_index[2] == 4, table.concat(field_index, ","))
local ops2, meta2 = Sources.refresh_ops(old, { refresh = 3600 }, 6000)
check("sources refresh sets interval", meta2.refresh == 3600 and #ops2 >= 1)
check("sources refresh interval checked", errs(Sources.refresh_ops, old, { refresh = -1 }, 0) ~= nil)
check("sources refresh needs a card", errs(Sources.refresh_ops, { id = "x" }, {}, 0) ~= nil)

-- Pairing -------------------------------------------------------------------
local ps = kv()
local clock = 1000
local counter = 0
local P = Pair.new(ps, function() return clock end, function(nbytes)
    counter += 1
    return string.rep(string.format("%02x", counter % 256), nbytes)
end, sha)
check("pair off by default", not P.enabled() and has(errs(P.create, { did = "d1" }), "Turn on"))
P.set_enabled(true)
check("pair bad access", has(errs(P.create, { did = "d1", access = "admin" }), "access"))
check("pair bad minutes", has(errs(P.create, { did = "d1", minutes = 5000 }), "minutes"))
local read = P.create({ did = "d1", access = "read", minutes = 10 })
check("pair code format", string.match(read.code, "^dlp_%x+$") ~= nil)
check("pair stores hash only", not has(table.concat({ tostring(ps.raw["pair:list"][1].hash) }), read.code)
    and ps.raw["pair:list"][1].code == nil and ps.raw["pair:list"][1].hash == sha(read.code))
local p, scoped = P.authorize(read.code, "design_state", {})
check("pair read scoped", p ~= nil and scoped.did == "d1")
check("pair read cannot edit", P.authorize(read.code, "design_execute", { expectedVersion = 1 }) == nil)
check("pair read files list only", P.authorize(read.code, "design_files", { action = "list" }) ~= nil
    and P.authorize(read.code, "design_files", { action = "write" }) == nil)
local _, scope_why = P.authorize(read.code, "design_state", { did = "d2" })
check("pair other design refused", has(scope_why, "another design"))
local edit = P.create({ did = "d1", access = "edit", minutes = 1 })
local _, ver_why = P.authorize(edit.code, "design_execute", {})
check("pair execute needs expectedVersion", has(ver_why, "expectedVersion"))
check("pair execute retarget refused", P.authorize(edit.code, "design_execute", { expectedVersion = 1, name = "Other" }) == nil)
check("pair edit allowed", P.authorize(edit.code, "design_execute", { expectedVersion = 1 }) ~= nil)
local desc = P.webmcp(edit.code, { { name = "design_execute", input = { type = "object", properties = { did = {}, snippet = {} } } }, { name = "design_delete_everything" } })
check("pair webmcp filters and strips did", #desc.tools == 1 and desc.tools[1].inputSchema.properties.did == nil and has(desc.shim, "modelContext"))
clock += 120
local _, exp_why = P.authorize(edit.code, "design_execute", { expectedVersion = 1 })
check("pair expiry", has(exp_why, "expired"))
P.revoke(read.id)
local _, rev_why = P.authorize(read.code, "design_state", {})
check("pair revoked", has(rev_why, "revoked"))
check("pair unknown code", select(2, P.authorize("dlp_00", "design_state", {})) == "Unknown pairing code")
check("pair malformed code", select(2, P.authorize("x'; drop", "design_state", {})) == "Invalid pairing code")
for _ = 1, Pair.MAX_ACTIVE do P.create({ did = "d1" }) end
check("pair active cap", has(errs(P.create, { did = "d1" }), "At most"))
local fresh_pair = ps.raw["pair:list"][#ps.raw["pair:list"]]
P.set_enabled(false)
local after = P.list()
local all_revoked = true
for _, x in after.pairings do all_revoked = all_revoked and x.revoked ~= nil end
check("pair disabling revokes all", not after.enabled and all_revoked and fresh_pair ~= nil)
check("pair audit kept", #P.audit() > 5 and P.audit()[1].event == "disabled")

print(`{passed}/{passed + failed} passed`)
if failed > 0 then error(`{failed} failed`, 0) end
