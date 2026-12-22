local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 13 case for lane 30's acceptance harness (design-lab/acceptance30):
-- copy to acceptance30/cases/lane13.luau, then
--   python3 design-lab/acceptance30/run.py --root ASSEMBLED/design-lab --label l13 --out res.json --only lane13
--!nonstrict
-- Lane 13 offline acceptance on lane 30's headless host and window host:
-- library main navigation, a deleted main, swap + undo/redo, selection
-- changes across all of them, slot/variant persistence across reload and a
-- the file format round trip, and the Components inspector at the properties width,
-- dark and light, on layers carrying null metadata. No engine, no GUI.
local L = require("../lib")
local T, H = L.T, L.H
local TH = require("../tabhost")
local F = require("../fixtures_gen")
local U = require("../plugin/engine/util")
T.suite = "lane13"
local DBG_DONE = false

local h = L.boot()
local function edit(did, ops, label)
	return H.call(h, "edit", { did = did, ops = ops, label = label or "test" })
end
local function info(did, id)
	return H.call(h, "components_info", { did = did, ids = { id } }).sel
end

-- ── fixture: a published Kit library, linked into App ────────────────────
local fx: any = nil
local function fixture(): any
	if fx then return fx end
	local kit = L.new(h, "Kit")
	L.exec(h, kit, [[G.b = Insert({ type = "frame", name = "Button", reusable = true, width = 120, height = 36, fill = "#0F766E", children = {
		{ type = "text", name = "Label", content = "Go", fill = "#FFFFFF" } } })]])
	-- (lane 30's fake SQLite can't serve lane 14's library store: no LIKE,
	-- DISTINCT, JOIN or GROUP BY. Take 14's own snapshot and the same
	-- linkLibrary op library_link issues, without the stored revision.)
	local Linked = require("../plugin/engine/linked")
	local snap = Linked.snapshot(L.doc(h, kit), { lid = "Lkit", name = "Kit", rev = 1 })
	local pub = { lid = "Lkit" }

	local app = L.new(h, "App")
	local r = L.exec(h, app, [[
		G.item = Insert({ type = "frame", name = "Item", reusable = true, x = 0, y = -300, width = 100, height = 20, fill = "#E7E5E4" })
		G.card = Insert({ type = "frame", name = "Card", reusable = true, x = 200, y = -300, layout = "vertical", fill = "#FFFFFF", children = {
			{ type = "text", name = "Title", content = "Card" },
			{ type = "frame", name = "Body", layout = "vertical", gap = 4, children = { { type = "text", name = "Placeholder", content = "Empty" } } } } })
		G.gone = Insert({ type = "frame", name = "Gone", reusable = true, x = 500, y = -300, width = 30, height = 30, fill = "#FF00FF" })
		G.on = Insert({ type = "frame", name = "Toggle On", reusable = true, x = 700, y = -300, width = 40, height = 20, fill = "#00AA00" })
		G.off = Insert({ type = "frame", name = "Toggle Off", reusable = true, x = 760, y = -300, width = 56, height = 24, fill = "#AAAAAA" })
		MakeVariants("Toggle", { { props = { On = "true" }, node = G.on }, { props = { On = "false" }, node = G.off } })
		G.dot = Insert({ type = "rectangle", name = "Dot", reusable = true, x = 900, y = -300, width = 8, height = 8, fill = "#FF00FF" })
		G.screen = Insert({ type = "frame", name = "Screen", x = 0, y = 0, width = 400, height = 600, layout = "vertical", gap = 8 })
		G.c1 = Copy(G.card, G.screen, { name = "CardUse" })
		G.orphan = Copy(G.gone, G.screen, { name = "Orphan" })
		G.tog = Copy(Variant("Toggle", { On = "true" }), G.screen, { name = "TogUse" })
		G.dotuse = Copy(G.dot, G.screen, { name = "DotUse", width = 16 })
		return { dot = G.dot, dotuse = G.dotuse, item = G.item, card = G.card, gone = G.gone, screen = G.screen, c1 = G.c1, orphan = G.orphan, tog = G.tog }
	]]).returned
	local body = L.by_name(L.by_id(L.doc(h, app), r.card), "Body")
	edit(app, { { op = "update", id = body.id, props = { slot = { r.item } } } }, "Make slot")

	local link = edit(app, { { op = "linkLibrary", snap = snap } }, "Import library")
	local doc = L.doc(h, app)
	local libroot = nil
	for _, n in doc.children do
		if type(n.id) == "string" and string.sub(n.id, 1, 4) == "lib~" then libroot = n end
	end
	T.ok(libroot ~= nil, "linked library root in App: " .. T.json(link))
	local lbtn = L.by_name(libroot, "Button")
	T.ok(lbtn and string.find(lbtn.id, ":", 1, true), "linked component id carries the library prefix: " .. tostring(lbtn and lbtn.id))
	local li = L.exec(h, app, `return Copy("{lbtn.id}", "{r.screen}", \{ name = "LibUse" })`).returned
	T.ok(type(li) == "string", "instance of the library Component")
	-- delete the main of Orphan
	local del = edit(app, { { op = "delete", ids = { r.gone } } }, "Delete main")
	fx = { app = app, kit = kit, lid = pub.lid, ids = r, lib_main = lbtn.id, lib_inst = li, body = body.id, del = del, snap = snap }
	return fx
end

T.check({ "085", "091" }, "deleting a main Component leaves its Instance swappable; swap, undo and redo", function()
	local f = fixture()
	local doc = L.doc(h, f.app)
	local orphan = L.by_id(doc, f.ids.orphan)
	T.ok(orphan ~= nil, "Instance survives its main's deletion")
	T.eq(orphan.type, "instance", "still an Instance")
	T.ok(L.by_id(doc, f.ids.gone) == nil, "the main is gone")
	local s = info(f.app, f.ids.orphan)
	T.eq(s.kind, "instance", "inspector kind")
	T.ok(s.broken == true and s.main and s.main.missing == true, "main reported missing")
	T.eq(s.main.id, f.ids.gone, "missing ref named")
	local seen = {}
	for _, c in s.choices do seen[c.id] = true end
	T.ok(seen[f.ids.card] and seen[f.ids.item], "local Components offered")
	T.ok(seen[f.ids.gone] == nil, "the deleted one is not offered")
	edit(f.app, { { op = "swap", id = f.ids.orphan, ref = f.ids.item } }, "Swap component")
	local a = info(f.app, f.ids.orphan)
	T.eq(a.main.id, f.ids.item, "swapped to Item")
	T.ok(not a.broken, "no longer broken")
	H.call(h, "undo", { did = f.app })
	local u = info(f.app, f.ids.orphan)
	T.ok(u.broken == true and u.main.id == f.ids.gone, "undo: broken again, same missing ref")
	H.call(h, "redo", { did = f.app })
	T.eq(info(f.app, f.ids.orphan).main.id, f.ids.item, "redo: swapped again")
	H.call(h, "undo", { did = f.app }) -- leave it broken for the window checks
	H.call(h, "undo", { did = f.app })
	local back = L.doc(h, f.app)
	T.ok(L.by_id(back, f.ids.gone) ~= nil, "undo of the delete restores the main")
	T.ok(not info(f.app, f.ids.orphan).broken, "and the Instance is whole again")
	H.call(h, "redo", { did = f.app })
	T.ok(info(f.app, f.ids.orphan).broken == true, "redo of the delete: broken again")
	return "delete -> broken (kind instance, missing ref, swap choices) -> swap -> undo/redo -> undo delete -> redo"
end)

T.check({ "085", "093" }, "library Instance: main reported with its library, ids prefixed", function()
	local f = fixture()
	local s = info(f.app, f.lib_inst)
	T.eq(s.kind, "instance", "kind")
	T.eq(s.main.id, f.lib_main, "main is the linked id")
	T.ok(type(s.main.library) == "string" and s.main.library ~= "", "library named: " .. tostring(s.main.library))
	T.ok(not s.broken, "linked main is not missing")
	return `main {s.main.id} from {s.main.library}`
end)

-- ── window side ──────────────────────────────────────────────────────────

-- hook state kept per component across walks, as the real host keeps it
-- (per component, only while armed: anything else gets fresh state, as before)
local function hooked_window(): (any, (string?) -> ())
	local slots, idx, armed = {}, 0, nil
	local w: any
	w = TH.new(h, { ui = { on_cleanup = function(fn: any)
		-- (collected per mounted tab: closing the tab runs them)
		if w and w.cleanup_into then table.insert(w.cleanup_into, fn) end
	end, use_state = function(init: any)
		if armed == nil then return TH.state(init) end
		idx += 1
		local mine = slots[armed]
		mine[idx] = mine[idx] or TH.state(init)
		return mine[idx]
	end } })
	-- arm(name): that component's own slots, counted from the top; arm(nil): off
	return w, function(name: string?)
		idx = 0
		armed = name
		if name and not slots[name] then slots[name] = {} end
	end
end

local last_nodes = {}
local function texts(tree: any): string
	local out = {}
	last_nodes = {}
	TH.walk(tree, function(n)
		table.insert(last_nodes, n)
		local p = rawget(n, "props")
		if type(p) == "table" then
			for _, v in p do
				if type(v) == "string" and #v > 0 and #v < 80 then table.insert(out, v) end
			end
			if type(p.text) == "string" then table.insert(out, p.text) end
		end
	end)
	return table.concat(out, "\n")
end

local CONTENT_W = 272 - 15 - 14 -- Look.RIGHT_W less the inspector's padding
local function too_wide(): { string } -- over the nodes of the last texts() walk
	local bad = {}
	for _, n in last_nodes do
		local p = rawget(n, "props")
		if type(p) ~= "table" then continue end
		for _, k in { "w", "min_w", "width" } do
			local v = p[k]
			if type(v) == "number" and v > CONTENT_W then table.insert(bad, `{n.kind}#{p.id or "?"} {k}={v}`) end
		end
		if n.kind == "row" then
			local fixed = 0
			for _, c in p do
				local cp = type(c) == "table" and rawget(c, "props")
				if type(cp) == "table" and type(cp.w) == "number" and not cp.grow then fixed += cp.w end
			end
			if fixed > CONTENT_W then table.insert(bad, `row#{p.id or "?"} fixed children {fixed}`) end
		end
	end
	return bad
end

-- the board's index as lane 07 reads it (api.index.by[id].it), from the scene
local function board_api(did: string): any
	local sc = L.scene(h, did)
	local by = {}
	for _, root in sc.roots or {} do
		for _, n in root.nodes or {} do
			by[n.id] = { it = n } -- (a flat list per root, as the board indexes it)
		end
	end
	return { index = TH.state({ by = by }) }
end

local function window_ctx(w: any, source: any, dark: boolean, missing: { string }): any
	local Kit, Look = w.require("tab/kit"), w.require("tab/look")
	local real = Look.of(dark)
	local Lp = setmetatable({}, { __index = function(_, k)
		local v = real[k]
		if v == nil then table.insert(missing, tostring(k)) return "#808080" end
		return v
	end })
	return {
		source = source, edit = function(ops, label, o) return source.edit(ops, label, o) end,
		L = Lp, Kit = Kit, Look = Look, tool = TH.state("select"), dark = dark,
		selection = function() return source.selection:get() end, api = function() return board_api(source.did) end,
		toast = function(t: string, sub: string?) table.insert(w.toasts, t .. (if sub then " / " .. sub else "")) end,
	}
end

T.check({ "087", "088", "093" }, "Go to main on a library Instance opens the Libraries tab, whichever mounts first", function()
	local f = fixture()
	local notes = {}
	for _, order in { "dialogs-first", "inspector-first" } do
		local w, reset = hooked_window()
		local source = w.require("tab/service_source")(w.sdk, f.app, {})
		TH.pump(w, 500)
		local Lib = w.require("tab/libraries")
		local Nav = w.require("tab/comp_nav")
		local P13 = w.require("tab/ext/p13_components")
		local ctx = window_ctx(w, source, true, {})
		local opened = 0
		Lib.open_tab = function() opened += 1 end
		local function mount_inspector()
			source.selection:set({ f.lib_inst })
			reset("p13")
			local tree = P13.inspector(ctx, { f.lib_inst })
			TH.walk(tree, function() end)
			reset(nil)
			TH.pump(w, 300)
		end
		if order == "dialogs-first" then
			Lib.claim_nav(source)
			mount_inspector()
		else
			mount_inspector()
			Lib.claim_nav(source)
		end
		local moved = Nav.go(source, f.lib_inst, f.lib_main, function() error("must not select a hidden library root") end)
		T.eq(moved, false, `{order}: no jump into the hidden root`)
		T.eq(opened, 1, `{order}: Libraries tab opened (toasts: {table.concat(w.toasts, "; ")})`)
		T.eq(Nav.size(f.app), 0, `{order}: nothing pushed on the back stack`)
		T.eq(table.concat(w.errors, " | "), "", `{order}: no window errors`)
		table.insert(notes, order)
	end
	return "Libraries tab opened in both mount orders: " .. table.concat(notes, ", ")
end)

T.check({ "085", "088", "091", "094" }, "inspector across selection changes: library, deleted main, swap, undo, variant, slot; narrow, dark and light, null metadata", function()
	local f = fixture()
	-- null metadata and an unset fill on the layers involved (as a page or a linked layer carries them)
	local summary = {}
	for _, dark in { true, false } do
		-- (again each round: an undo rebuilds the held document)
		local doc = L.doc(h, f.app)
		for _, id in { f.ids.orphan, f.ids.c1, f.ids.tog, f.lib_inst, f.ids.screen } do
			local n = L.by_id(doc, id)
			if n then n.metadata = U.NULL end
		end
		L.by_id(doc, f.ids.screen).fill = U.NULL
		TH.nulls = 0
		table.clear(TH.withdrawn)
		local w, reset = hooked_window()
		local source = w.require("tab/service_source")(w.sdk, f.app, {})
		TH.pump(w, 500)
		T.eq(source.status:get(), "ready", "design opens")
		local missing = {}
		local ctx = window_ctx(w, source, dark, missing)
		local mods = {}
		local names = {}
		for name in F.tab_ext or {} do table.insert(names, name) end
		table.sort(names)
		for _, name in names do
			local okm, m = pcall(w.require, "tab/ext/" .. name)
			if okm and type(m) == "table" and m.inspector then mods[name] = m end
		end
		T.ok(mods.p13_components ~= nil, "lane 13 inspector present")
		local function show(ids: { string }): (string, any, { string })
			source.selection:set(ids)
			-- every inspector, in a stable order, as the hub builds them; twice:
			-- the first build asks the service, the second shows the answers
			local function build(pass: number): any
				local got = {}
				for _, name in names do
					local m = mods[name]
					if m then
						reset(name)
						local ok, tree = pcall(m.inspector, ctx, ids)
						if not ok then
							table.insert(w.errors, `{name}({table.concat(ids, ",")}) pass {pass}: {tree}`)
						elseif tree ~= nil then
							if pass == 2 and (name == "p13_components" or name == "p07_vector") then
								got[name] = texts(tree)
								if name == "p13_components" then got.p13_nodes = last_nodes end
							else
								TH.walk(tree, function() end)
							end
						end
						reset(nil)
					end
				end
				return got
			end
			build(1)
			TH.pump(w, 300)
			local got = build(2)
			last_nodes = got.p13_nodes or {}
			local txt = got.p13_components or ""
			return txt, nil, { got.p07_vector or "" }
		end
		local wide = {}
		local function check(ids, what, want, unwanted)
			local txt, _tree, vec = show(ids)
			local wide_now = too_wide()
			for _, s in want do T.has(txt, s, `{what}: shows {s}`) end
			for _, s in unwanted or {} do T.hasnt(txt, s, `{what}: no {s}`) end
			for _, b in wide_now do table.insert(wide, `{what}: {b}`) end
			local vtxt = table.concat(vec, " ")
			if string.find(what, "Instance", 1, true) then
				T.hasnt(vtxt, "Edit points", `{what}: no vector point editing on an Instance (lane 07)`)
				T.hasnt(vtxt, "Convert to path", `{what}: no Convert to path on an Instance (lane 07)`)
			elseif what == "rectangle Component" then
				T.has(vtxt, "Edit points", "the rectangle Component itself keeps Edit points (control)")
			end
		end
		check({ f.lib_inst }, "library Instance", { "Button", "Kit" }, { "Missing" })
		check({ f.ids.orphan }, "deleted-main Instance", { "Missing", "Swap component" }, { "Go to main component" })
		edit(f.app, { { op = "swap", id = f.ids.orphan, ref = f.ids.item } }, "Swap component")
		TH.pump(w, 300)
		check({ f.ids.orphan }, "swapped Instance", { "Item", "Go to main component" }, { "Missing" })
		H.call(h, "undo", { did = f.app })
		TH.pump(w, 300)
		check({ f.ids.orphan }, "undone swap Instance", { "Missing" }, nil)
		check({ f.ids.tog }, "variant Instance", { "Toggle", "On", "true", "false" }, nil)
		check({ f.ids.c1 }, "slot Instance", { "Card", "Body" }, nil)
		check({ f.ids.card }, "main Component", { "1 instance" }, nil)
		check({ f.ids.dotuse }, "rectangle Instance", { "Dot", "Go to main component" }, { "Missing" })
		check({ f.ids.dot }, "rectangle Component", { "1 instance" }, nil)
		check({ f.ids.orphan, f.ids.c1 }, "two Instances", {}, nil)
		check({}, "nothing selected", {}, { "Missing" })
		check({ f.lib_inst }, "library Instance again", { "Kit" }, { "Missing", "Toggle" })
		T.eq(#TH.withdrawn, 0, "no state took userdata: " .. tostring(TH.withdrawn[1]))
		T.eq(table.concat(w.errors, " | "), "", "no window errors")
		T.eq(table.concat(wide, " | "), "", "nothing wider than the properties panel's content")
		T.eq(table.concat(missing, ","), "", "every colour the inspector asks for exists in the " .. (if dark then "dark" else "light") .. " look")
		table.insert(summary, `{if dark then "dark" else "light"}: {TH.nulls} nulls as userdata`)
	end
	return "12 selections each in dark and light; " .. table.concat(summary, "; ")
end)

T.check({ "089", "091", "151" }, "slot content, a switched variant and a swap persist across reload and a file round trip", function()
	local f = fixture()
	local made = edit(f.app, { { op = "slot", id = f.ids.c1 .. "/" .. string.match(f.body, "[^/]+$"), action = "insert", nodes = { { type = "instance", ref = f.ids.item, name = "Row" } } } }, "Fill slot")
	T.ok(type(made) == "table", "slot filled")
	edit(f.app, { { op = "update", id = f.ids.tog, props = { props = { On = "false" } } } }, "Change variant")
	local function state(did, c1, tog)
		local s = info(did, c1)
		local t = info(did, tog)
		local slot = s.slots and s.slots[1]
		return { main = s.main and s.main.name, slot_n = slot and slot.count, tog = t.props and t.props.On, tog_main = t.main and t.main.name }
	end
	local before = state(f.app, f.ids.c1, f.ids.tog)
	T.eq(before.slot_n, 2, "slot: default content plus Row")
	T.eq(before.tog, "false", "variant switched")
	-- reload: drop every held design; the next read comes from the database
	L.forget_all()
	local after = state(f.app, f.ids.c1, f.ids.tog)
	T.eq(T.json(after), T.json(before), "same after reload")
	-- serialization: the file format export and import
	local file_fields = H.call(h, "export", { did = f.app, format = SavedNames.KEY })
	T.ok(type(file_fields) == "table" and type(file_fields.text) == "string", "file export")
	local r = H.tool(h, "design_import_file", { text = file_fields.text, name = "App back" })
	local did2 = r.did or (r.design and r.design.did)
	local doc2 = L.doc(h, did2)
	local c2, t2 = L.by_name(doc2, "CardUse"), L.by_name(doc2, "TogUse")
	T.ok(c2 and t2, "instances back by name")
	local back = state(did2, c2.id, t2.id)
	T.eq(back.slot_n, 2, "slot content kept through the file format")
	T.eq(back.tog, "false", "variant choice kept through the file format")
	T.eq(back.main, "Card", "main kept")
	return `reload and the file format: slot {back.slot_n} children, variant On={back.tog}`
end)

-- ── two Design tabs in the window's one plugin VM ────────────────────────

local fx2: any = nil
local function second(): any
	if fx2 then return fx2 end
	local f = fixture()
	local app2 = L.new(h, "App 2")
	local r = L.exec(h, app2, [[
		G.loc = Insert({ type = "frame", name = "Local", reusable = true, x = 0, y = -200, width = 60, height = 30, fill = "#334155" })
		G.screen = Insert({ type = "frame", name = "Screen 2", x = 0, y = 0, width = 300, height = 300, layout = "vertical" })
		G.use = Copy(G.loc, G.screen, { name = "LocalUse" })
		return { loc = G.loc, use = G.use, screen = G.screen }
	]]).returned
	edit(app2, { { op = "linkLibrary", snap = f.snap } }, "Import library")
	local li2 = L.exec(h, app2, `return Copy("{f.lib_main}", "{r.screen}", \{ name = "LibUse2" })`).returned
	fx2 = { app = app2, ids = r, lib_inst = li2 }
	return fx2
end

local function find_node(id: string): any?
	for _, n in last_nodes do
		local p = rawget(n, "props")
		if type(p) == "table" and p.id == id then return p end
	end
	return nil
end

T.check({ "087", "088", "093" }, "two Design tabs in one plugin VM: Go to main from each, before and after the other closes", function()
	local f, g = fixture(), second()
	local w, reset = hooked_window()
	local Lib = w.require("tab/libraries")
	local Nav = w.require("tab/comp_nav")
	local P13 = w.require("tab/ext/p13_components")
	local touched = {}
	local function canvas(tab: string)
		local api = setmetatable({}, { __index = function(_, k)
			table.insert(touched, tab)
			return function() return nil end
		end })
		return function() return api end
	end
	local tabs = {}
	local function mount(name: string, did: string, sel: string): any
		local source = w.require("tab/service_source")(w.sdk, did, {})
		TH.pump(w, 500)
		local ctx = window_ctx(w, source, true, {})
		ctx.api = canvas(name)
		local t = { name = name, source = source, ctx = ctx, opened = 0, cleanups = {}, sel = sel }
		w.cleanup_into = t.cleanups
		local okd, e = pcall(function()
			TH.walk(Lib.Dialogs({ L = ctx.L, source = source, open_tab = function() t.opened += 1 end }), function() end)
		end)
		T.ok(okd, `{name}: Libraries dialogs mount: {e}`)
		w.cleanup_into = nil
		tabs[name] = t
		return t
	end
	-- the tab's Components inspector, built twice (asks, then shows), on `sel`
	local function inspect(t: any, sel: string): string
		t.source.selection:set({ sel })
		for pass = 1, 2 do
			w.cleanup_into = t.cleanups
			reset("p13" .. t.name)
			local tree = P13.inspector(t.ctx, { sel })
			local txt = if pass == 2 then texts(tree) else (function() TH.walk(tree, function() end) return "" end)()
			reset(nil)
			w.cleanup_into = nil
			if pass == 1 then TH.pump(w, 300) else return txt end
		end
		return ""
	end
	local function close(t: any)
		for _, fn in t.cleanups do pcall(fn) end
		t.cleanups = {}
	end
	-- Go to main through the inspector's own button (the person's click)
	local function click_go(t: any, sel: string): (number, number)
		inspect(t, sel)
		local btn = find_node("comp-go-main")
		T.ok(btn and type(btn.on_click) == "function", `{t.name}: Go to main button on {sel}`)
		local a0, b0 = tabs.A.opened, tabs.B.opened
		btn.on_click()
		TH.pump(w, 300)
		return tabs.A.opened - a0, tabs.B.opened - b0
	end
	local A = mount("A", f.app, f.lib_inst)
	local B = mount("B", g.app, g.lib_inst) -- mounted after the first
	local out = {}
	local a, b = click_go(A, f.lib_inst)
	T.eq(`{a}/{b}`, "1/0", "A, with B mounted after it: A's Libraries tab opens, not B's")
	a, b = click_go(B, g.lib_inst)
	T.eq(`{a}/{b}`, "0/1", "B: B's Libraries tab")
	-- the props header's Go to component (no api of its own)
	local a0, b0 = A.opened, B.opened
	Nav.go(A.source, f.lib_inst, f.lib_main, function() error("no select") end)
	T.eq(`{A.opened - a0}/{B.opened - b0}`, "1/0", "A's props header: A's Libraries tab")
	table.insert(out, "linked: each tab's own")
	-- a main in the Design itself: the tab's own canvas
	table.clear(touched)
	inspect(A, f.ids.c1)
	local go = find_node("comp-go-main")
	go.on_click()
	TH.pump(w, 300)
	local seen = {}
	for _, x in touched do seen[x] = true end
	T.ok(seen.A and not seen.B, "A's Go to main moves A's canvas only: " .. table.concat(touched, ","))
	table.clear(touched)
	Nav.go(B.source, g.ids.use, g.ids.loc, function(ids) B.source.selection:set(ids) end) -- B's props header
	seen = {}
	for _, x in touched do seen[x] = true end
	T.ok(seen.B and not seen.A, "B's props header moves B's canvas only: " .. table.concat(touched, ","))
	table.clear(touched)
	Nav.back(A.source, function(ids) A.source.selection:set(ids) end, A.ctx) -- (the inspector's Back passes its editor)
	seen = {}
	for _, x in touched do seen[x] = true end
	T.ok(seen.A and not seen.B, "Back to instance in A stays in A")
	table.insert(out, "local: each tab's canvas")
	-- B closes: A keeps working
	close(B)
	a, b = click_go(A, f.lib_inst)
	T.eq(`{a}/{b}`, "1/0", "after B closed: A's Libraries tab")
	-- B again, then A closes
	B = mount("B", g.app, g.lib_inst)
	close(A)
	a, b = click_go(B, g.lib_inst)
	T.eq(`{a}/{b}`, "0/1", "after A closed: B's Libraries tab")
	T.eq(table.concat(w.errors, " | "), "", "no window errors")
	table.insert(out, "close either: the other keeps its own")
	return table.concat(out, "; ")
end)

T.check({ "085", "091", "093" }, "stale (removed from the library) and unlinked library mains, with undo", function()
	local f = fixture()
	local w, reset = hooked_window()
	local source = w.require("tab/service_source")(w.sdk, f.app, {})
	TH.pump(w, 500)
	local ctx = window_ctx(w, source, false, {})
	local P13 = w.require("tab/ext/p13_components")
	local function shown(sel: string): string
		source.selection:set({ sel })
		reset("p13")
		TH.walk(P13.inspector(ctx, { sel }), function() end)
		reset(nil)
		TH.pump(w, 300)
		reset("p13")
		local txt = texts(P13.inspector(ctx, { sel }))
		reset(nil)
		return txt
	end
	-- revision 2 of Kit drops Button (and adds Chip): Button stays, marked, while LibUse uses it
	L.exec(h, f.kit, [[Delete(FindByName("Button")) Insert({ type = "frame", name = "Chip", reusable = true, width = 40, height = 20 })]])
	local Linked = require("../plugin/engine/linked")
	local snap2 = Linked.snapshot(L.doc(h, f.kit), { lid = "Lkit", name = "Kit", rev = 2 })
	edit(f.app, { { op = "updateLibrary", snap = snap2 } }, "Update Kit")
	local s = info(f.app, f.lib_inst)
	T.eq(s.kind, "instance", "stale: still an Instance")
	T.eq(s.main.id, f.lib_main, "stale: same main")
	T.eq(s.main.removed, 2, "stale: removed in revision 2")
	local txt = shown(f.lib_inst)
	T.has(txt, "Removed", "stale: the inspector says so")
	T.has(txt, "Go to main component", "stale: Go to main still offered (the Libraries tab)")
	H.call(h, "undo", { did = f.app })
	T.ok(info(f.app, f.lib_inst).main.removed == nil, "undo the update: not removed")
	T.hasnt(shown(f.lib_inst), "Removed", "undo: chip gone")
	-- unlink Kit: the Instance's main is gone
	edit(f.app, { { op = "unlinkLibrary", lid = "Lkit" } }, "Remove Kit")
	local u = info(f.app, f.lib_inst)
	T.ok(u.kind == "instance" and u.broken == true and u.main.missing == true, "unlinked: an Instance whose main is missing")
	T.eq(u.main.id, f.lib_main, "unlinked: the library id named")
	txt = shown(f.lib_inst)
	T.has(txt, "Missing", "unlinked: Missing shown")
	T.hasnt(txt, "Go to main component", "unlinked: no Go to main")
	T.has(txt, "Swap component", "unlinked: swap offered")
	H.call(h, "undo", { did = f.app })
	local back = info(f.app, f.lib_inst)
	T.ok(not back.broken and back.main.library == "Kit", "undo the unlink: linked again, from Kit")
	T.hasnt(shown(f.lib_inst), "Missing", "undo: not missing")
	H.call(h, "redo", { did = f.app })
	T.ok(info(f.app, f.lib_inst).broken == true, "redo the unlink: missing again")
	H.call(h, "undo", { did = f.app })
	T.eq(table.concat(w.errors, " | "), "", "no window errors")
	return "update dropping the main -> Removed chip -> undo; unlink -> Missing + swap, no Go to main -> undo/redo/undo"
end)

-- ── one Design in two tabs: the same source object, two mounted editors ──

local function one_design_two_tabs(linked: boolean): string
	local f = fixture()
	local notes = {}
	local function scenario(first: string, close_first: string)
		local w, reset = hooked_window() -- a fresh plugin VM
		local Lib = w.require("tab/libraries")
		local Nav = w.require("tab/comp_nav")
		local P13 = w.require("tab/ext/p13_components")
		local source = w.require("tab/service_source")(w.sdk, f.app, {}) -- init.luau's one source for the Design
		TH.pump(w, 500)
		local by = board_api(f.app).index:peek().by
		local touched = {}
		local tabs = {}
		local function mount(name: string): any
			local api = setmetatable({ index = TH.state({ by = table.clone(by) }) }, { __index = function(_, k)
				table.insert(touched, name .. "." .. tostring(k))
				return function() return nil end
			end })
			local ctx = window_ctx(w, source, true, {})
			ctx.api = function() return api end
			local t = { name = name, ctx = ctx, api = api, opened = 0, cleanups = {} }
			-- (as the shell: its ext_ctx is forgotten when it goes, lane 13's hunk)
			table.insert(t.cleanups, function() Nav.forget(ctx) end)
			w.cleanup_into = t.cleanups
			local okd, e = pcall(function()
				TH.walk(Lib.Dialogs({ L = ctx.L, source = source, editor = ctx, open_tab = function() t.opened += 1 end }), function() end)
			end)
			T.ok(okd, `{name}: dialogs mount: {e}`)
			w.cleanup_into = nil
			tabs[name] = t
			return t
		end
		local function inspect(t: any, sel: string?): string
			if sel then source.selection:set({ sel }) end
			local cur = source.selection:peek() or {}
			reset("p13" .. t.name)
			TH.walk(P13.inspector(t.ctx, cur), function() end)
			reset(nil)
			TH.pump(w, 300)
			reset("p13" .. t.name)
			local txt = texts(P13.inspector(t.ctx, cur))
			reset(nil)
			return txt
		end
		local function close(t: any)
			for _, fn in t.cleanups do pcall(fn) end
			t.cleanups = {}
			t.closed = true
		end
		local function opened(): string
			return `{tabs.A.opened}/{tabs.B.opened}`
		end
		local function only(name: string, what: string)
			for _, x in touched do
				T.ok(string.sub(x, 1, #name + 1) == name .. ".", `{what}: only {name}'s canvas moves (touched {table.concat(touched, ",")})`)
			end
			T.ok(#touched > 0, `{what}: {name}'s canvas moved`)
			table.clear(touched)
		end
		local tag = `{first} first, {close_first} closes first`
		local second = if first == "A" then "B" else "A"
		mount(first)
		inspect(tabs[first], f.lib_inst)
		mount(second)
		inspect(tabs[second], f.lib_inst)
		-- linked main from each tab's inspector button, then each props header
		for _, name in (if linked then { "A", "B" } else {}) do
			local t = tabs[name]
			local before = opened()
			inspect(t, f.lib_inst)
			find_node("comp-go-main").on_click()
			TH.pump(w, 300)
			local a0, b0 = string.match(before, "(%d+)/(%d+)")
			local want = if name == "A" then `{tonumber(a0) + 1}/{b0}` else `{a0}/{tonumber(b0) + 1}`
			T.eq(opened(), want, `{tag}: {name}'s inspector opens {name}'s Libraries tab`)
			before = opened()
			Nav.go(source, f.lib_inst, f.lib_main, function() error("no select") end, t.ctx) -- the props header (comp_editor)
			a0, b0 = string.match(before, "(%d+)/(%d+)")
			want = if name == "A" then `{tonumber(a0) + 1}/{b0}` else `{a0}/{tonumber(b0) + 1}`
			T.eq(opened(), want, `{tag}: {name}'s props header opens {name}'s Libraries tab`)
		end
		-- a main in the Design: Go and Back on each tab's own canvas, its own Back bar
		table.clear(touched)
		inspect(tabs.A, f.ids.c1)
		find_node("comp-go-main").on_click()
		TH.pump(w, 400)
		only("A", `{tag}: A's Go to main`)
		T.has(inspect(tabs.A), "Back to instance", `{tag}: A has a way back`)
		T.hasnt(inspect(tabs.B), "Back to instance", `{tag}: B has none (A's jump)`)
		table.clear(touched)
		inspect(tabs.A)
		find_node("comp-back").on_click()
		TH.pump(w, 400)
		only("A", `{tag}: A's Back`)
		Nav.go(source, f.ids.tog, (L.by_id(L.doc(h, f.app), f.ids.tog) or {}).ref or f.ids.card, function(ids) source.selection:set(ids) end, tabs.B.ctx)
		TH.pump(w, 400)
		only("B", `{tag}: B's props header Go`)
		-- late callbacks for the tab that closes: a reveal still waiting for its layer, an unanswered inspector ask
		local c, keep = tabs[close_first], tabs[if close_first == "A" then "B" else "A"]
		local target = f.ids.item
		c.api.index:set({ by = {} }) -- its board hasn't shown the layer yet
		table.clear(touched)
		source.selection:set({ f.ids.c1 })
		Nav.go(source, f.ids.c1, target, function(ids) source.selection:set(ids) end, c.ctx)
		source.selection:set({ f.ids.c1 })
		reset("p13" .. c.name)
		TH.walk(P13.inspector(c.ctx, { f.ids.c1 }), function() end) -- asks, not yet answered
		reset(nil)
		close(c)
		c.api.index:set({ by = table.clone(by) }) -- the layer shows only after the tab went
		TH.pump(w, 4000)
		local after = source.selection:peek() or {}
		T.eq(after[1], f.ids.c1, `{tag}: the closed tab's late reveal doesn't select (the selection is shared)`)
		for _, x in touched do
			T.ok(string.sub(x, 1, 6) ~= "camera" and not string.find(x, "zoom", 1, true), `{tag}: nothing zooms after {c.name} closed: {x}`)
		end
		table.clear(touched)
		T.ok(not Nav.go(source, f.ids.c1, f.ids.card, function() error("closed tab must not select") end, c.ctx), `{tag}: Go from the closed tab does nothing`)
		-- the tab that stays keeps working
		if linked then
			local before = opened()
			inspect(keep, f.lib_inst)
			find_node("comp-go-main").on_click()
			TH.pump(w, 300)
			local a0, b0 = string.match(before, "(%d+)/(%d+)")
			local want = if keep.name == "A" then `{tonumber(a0) + 1}/{b0}` else `{a0}/{tonumber(b0) + 1}`
			T.eq(opened(), want, `{tag}: after {c.name} closed, {keep.name}'s Libraries tab`)
		end
		table.clear(touched)
		inspect(keep, f.ids.c1)
		find_node("comp-go-main").on_click()
		TH.pump(w, 400)
		only(keep.name, `{tag}: after {c.name} closed, {keep.name}'s Go`)
		close(keep)
		-- no editor left: an old caller (no editor) still gets an answer, no error
		local okg = pcall(Nav.go, source, f.lib_inst, f.lib_main, function() end)
		T.ok(okg, `{tag}: no tab left: no error`)
		T.eq(table.concat(w.errors, " | "), "", `{tag}: no window errors`)
		table.insert(notes, tag)
	end
	scenario("A", "A")
	scenario("A", "B")
	scenario("B", "A")
	scenario("B", "B")
	return "same source, per editor: " .. table.concat(notes, "; ")
end

T.check({ "087", "088" }, "one Design in two tabs (one source, two editors): canvas Go/Back, Back bar, late callbacks, both mount and close orders (lane 13 alone)", function()
	return one_design_two_tabs(false)
end)

T.check({ "087", "088", "093" }, "one Design in two tabs: library mains from inspector and header too (needs 14's per-editor claim)", function()
	return one_design_two_tabs(true)
end)
