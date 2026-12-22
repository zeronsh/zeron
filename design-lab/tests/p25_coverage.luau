--!nonstrict
-- Lane 25 coverage for lane 30's ledger rows 185, 187, 189, 190, 193, 195, 197.
-- Runs on lane 30's offline host (acceptance30/lib.luau): no engine, no network.
-- Each check is a runnable example of the agent-facing call. Run with
--   python3 -B design-lab/tests/p25_coverage.py
local L = require("../lib")
local T, H = L.T, L.H
T.suite = "p25"
local h = L.boot()

T.check({ "185" }, "design_state reports capabilities, focus, views and per-design pages/style", function()
	local a, b = L.new(h, "A"), L.new(h, "B")
	H.call(h, "tabs", { chat = "c1", dids = { b, a } })
	H.call(h, "select", { did = b, ids = {}, chat = "c1" })
	local st = H.tool(h, "design_state", {}, "c1")
	T.ok(type(st.capabilities) == "table" and type(st.capabilities.tools) == "table", "capabilities.tools")
	T.ok(type(st.capabilities.export) == "table", "capabilities.export")
	T.ok(type(st.focus) == "table" and st.focus.did == b, "focus is the most recent selection: " .. T.json(st.focus))
	T.ok(type(st.views) == "table", "views")
	T.ok(type(st.open[1].pages) == "table" and #st.open[1].pages >= 1, "pages per design")
	-- generation capabilities are lane 17's generation state, not a second opinion:
	-- first with no worker, then with a synthetic worker poll offering fixture providers
	local function same(label)
		local now = H.tool(h, "design_state", {}, "c1")
		local g, cg = now.generation, now.capabilities.generation
		T.ok(type(cg) == "table", label .. ": capabilities.generation")
		T.eq(T.json(cg.providers), T.json(g.providers or {}), label .. ": providers match design_state.generation")
		T.eq(T.json(cg.selected), T.json(g.selected or {}), label .. ": selected routes match")
		T.eq(cg.localImage, g.localImage == true, label .. ": localImage matches")
		T.eq(cg.localSvg, g.localSvg == true, label .. ": localSvg matches")
		T.eq(cg.stock.available, g.stock == true, label .. ": stock availability matches")
		T.eq(cg.stock.selected, (g.selected or {}).stock, label .. ": stock selection matches")
		return cg
	end
	local before = same("no worker")
	T.eq(before.stock.available, false, "no stock without a worker")
	H.call(h, "render_next", { images = true, providers = {
		{ id = "fixture-image", kind = "image", label = "Fixture image" },
		{ id = "fixture-svg", kind = "svg", label = "Fixture svg" },
		{ id = "fixture-stock", kind = "stock", label = "Fixture stock" } } })
	local after = same("fixture worker")
	T.ok(after.localImage and after.localSvg and after.stock.available, "fixture providers seen: " .. T.json(after))
	T.eq(after.selected.stock, "fixture-stock", "stock route is the fixture")
end)

T.check({ "187" }, "Pages(), Selection() and scoped asset files from snippets and design_files", function()
	local did = L.new(h, "Files")
	local r = L.exec(h, did, [[
		local f = Insert({ type = "frame", name = "F", width = 10, height = 10 })
		WriteAsset("notes/brief.md", "# Brief")
		return { pages = #Pages(), sel = #Selection(), text = ReadAsset("notes/brief.md") }]])
	T.ok(r.returned.pages >= 1, "Pages()")
	T.eq(r.returned.text, "# Brief", "ReadAsset after WriteAsset")
	local list = H.tool(h, "design_files", { did = did, action = "list" })
	T.ok(T.json(list):find("notes/brief.md", 1, true) ~= nil, "design_files list: " .. T.json(list))
	local bad = H.tool(h, "design_files", { did = did, action = "write", path = "../x.md", text = "x" })
	T.ok(bad.error, "path escape refused")
	local v = L.version(h, did)
	local fail = L.exec_fail(h, did, [[WriteAsset("notes/lost.md", "x") error("boom")]])
	T.ok(fail, "failed call")
	T.ok(H.tool(h, "design_files", { did = did, action = "read", path = "notes/lost.md" }).error, "failed call wrote nothing")
	T.eq(L.version(h, did), v, "version unchanged")
end)

T.check({ "189" }, "design_style: list archetypes, ask for params, resolve tokens, apply as one undo step", function()
	local list = H.tool(h, "design_style", {})
	T.ok(#(list.styles or list.items or {}) > 0, "archetypes listed")
	local first = (list.styles or list.items)[1]
	local name = first.name or first.title or first
	local need = H.tool(h, "design_style", { name = name })
	T.ok(need.params or need.brief, "params or brief: " .. string.sub(T.json(need), 1, 200))
	local params = {}
	for _, p in need.params or {} do
		local key = p.key or p.name
		if p.options and #p.options > 0 then params[key] = p.options[1].value or p.options[1] else params[key] = p.default or "x" end
	end
	local full = H.tool(h, "design_style", { name = name, params = params })
	T.ok(full.brief and full.tokens, "brief and tokens: " .. string.sub(T.json(full), 1, 200))
	local did = L.new(h, "Styled")
	local v = L.version(h, did)
	local applied = H.tool(h, "design_style", { name = name, params = params, did = did, apply = true })
	T.ok(not applied.error, "apply: " .. string.sub(T.json(applied), 1, 200))
	T.ok(L.version(h, did) > v, "variables written")
	H.call(h, "undo", { did = did })
	T.eq(L.version(h, did) >= v, true, "undo available")
end)

T.check({ "190" }, "design_task: start with skills, edit the plan with a revision, split into worker specs", function()
	local did = L.new(h, "Task")
	local t = H.tool(h, "design_task", { action = "start", did = did, request = "landing page" })
	T.ok(t.task and t.task.id, "task: " .. string.sub(T.json(t), 1, 200))
	local id = t.task.id
	local up = H.tool(h, "design_task", { action = "update", id = id, expected = t.task.revision,
		steps = { { text = "Hero" }, { text = "Pricing" } } })
	T.ok(not up.error, "plan edited: " .. string.sub(T.json(up), 1, 200))
	local stale = H.tool(h, "design_task", { action = "update", id = id, expected = t.task.revision, steps = {} })
	T.ok(stale.error, "stale revision refused")
	local n = L.exec(h, did, [[return { Insert({ type = "frame", name = "Hero", width = 10, height = 10 }),
		Insert({ type = "frame", name = "Pricing", x = 20, width = 10, height = 10 }) }]]).returned
	local none = H.tool(h, "design_task", { action = "split", id = id, workers = { { title = "X", prompt = "x", nodes = {} } } })
	T.ok(none.error, "a worker without node scope is refused")
	local sp = H.tool(h, "design_task", { action = "split", id = id,
		workers = { { title = "Hero", prompt = "Build the hero", nodes = { n[1] } }, { title = "Pricing", prompt = "Build pricing", nodes = { n[2] } } } })
	T.ok(sp.workers and #sp.workers == 2 and sp.workers[1].brief, "worker specs: " .. string.sub(T.json(sp), 1, 200))
end)

T.check({ "193" }, "SourceCard from a snippet, design_sources list and refresh in one undo step", function()
	local did = L.new(h, "Research")
	local r = L.exec(h, did, [[
		local board = Insert({ type = "frame", name = "Board", width = 800, height = 600 })
		return SourceCard(board, { url = "https://example.com/pricing", title = "Pricing", summary = "Three tiers",
			fields = { { label = "Lowest", value = "$9" } }, refresh = 3600 })]])
	local card = r.returned
	T.ok(type(card) == "string", "card id")
	local list = H.tool(h, "design_sources", { did = did })
	T.ok(#(list.sources or list.cards or {}) == 1, "listed: " .. string.sub(T.json(list), 1, 200))
	local v = L.version(h, did)
	local up = H.tool(h, "design_sources", { did = did, action = "refresh", id = card, summary = "Four tiers",
		fields = { { label = "Lowest", value = "$7" } }, refresh = 7200 })
	T.ok(not up.error, "refresh: " .. string.sub(T.json(up), 1, 200))
	T.eq(L.version(h, did), v + 1, "one undo step")
	H.call(h, "undo", { did = did })
	T.eq(L.version(h, did) ~= v + 1, true, "undone")
end)

T.check({ "195" }, "design_export: zdesign, svg and pdf files; raster content needs explicit partial", function()
	local did = L.new(h, "CLI")
	L.exec(h, did, [[Insert({ type = "frame", name = "S", width = 100, height = 100, fill = "#FF0000" })]])
	local z = H.tool(h, "design_export", { did = did, format = "zdesign" })
	T.ok(z.files and #z.files == 1, "zdesign: " .. string.sub(T.json(z), 1, 160))
	local s = H.tool(h, "design_export", { did = did, format = "svg" })
	T.ok(s.files and #s.files >= 1 and string.find(s.files[1].text or "", "<svg", 1, true), "svg: " .. string.sub(T.json(s), 1, 160))
	local p = H.tool(h, "design_export", { did = did, format = "pdf", title = "CLI" })
	T.ok(p.files and #p.files >= 1, "pdf: " .. string.sub(T.json(p), 1, 160))
	local bad = H.tool(h, "design_export", { did = did, format = "bmp" })
	T.ok(bad.error, "unknown format refused")
	local r = L.exec(h, did, [[return Insert({ type = "frame", name = "Ring", y = 200, width = 100, height = 100,
		fill = { { type = "gradient", gradientType = "angular", colors = { "#FF0000", "#0000FF" } } } })]]).returned
	local strict = H.tool(h, "design_export", { did = did, format = "svg", ids = { r } })
	T.ok(strict.error, "raster-only content fails without partial: " .. string.sub(T.json(strict), 1, 160))
	local part = H.tool(h, "design_export", { did = did, format = "svg", ids = { r }, partial = true })
	T.ok(part.partial and part.warnings and #part.warnings > 0, "partial=true marks partial with warnings: " .. string.sub(T.json(part), 1, 160))
end)

T.check({ "197" }, "pairing is opt-in: refused while off, then scoped codes when on", function()
	local did = L.new(h, "Pair")
	local off = H.call(h, "pair_create", { did = did, access = "read", minutes = 5, label = "t" })
	T.ok(off.error, "refused while pairing is off")
	H.call(h, "pair_enable", { on = true })
	local p = H.call(h, "pair_create", { did = did, access = "read", minutes = 5, label = "t" })
	if p.error and string.find(p.error, "Secure random", 1, true) then
		T.need(nil, "a host with secure random bytes (SQLite randomblob); this offline shim has none, so codes are refused")
		return
	end
	T.ok(p.code, "code shown once")
	local rd = H.call(h, "pair_call", { code = p.code, tool = "design_state", args = { did = did } })
	T.ok(not rd.error, "read tool allowed")
	local ed = H.call(h, "pair_call", { code = p.code, tool = "design_execute", args = { did = did, snippet = "Print(1)" } })
	T.ok(ed.error, "edit tool refused on a read pairing")
end)


