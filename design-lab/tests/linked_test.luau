--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Linked libraries and token management (lane 14, parity 092-099) over
-- the patched engine: publish snapshots, link, conflicts, update, diff,
-- rollback, kept removed components, remove, detach, local substitute,
-- relink, missing the reference editor imports, paste with dependencies and conflicts, token
-- usage, cycles, moves, deletes, aliases in Resolve, ops through Ops.run.
-- Runs inside an assembled plugin with lane 14 applied (p14_apply_test.py
-- copies it to <plugin>/p14_tests/ and runs `luau`).

local Linked = require("../engine/linked")
local Resolve = require("../engine/resolve")
local Ops = require("../engine/ops")
local Edit = require("../engine/edit")
local U = require("../engine/util")

-- (no shaper outside the window: a monospace stand-in for layout)
require("../engine/text").use(function(s: string, o: any): (number, number)
	local size = o.size or 14
	local w = #s * size * 0.6
	if o.width and w > o.width then
		return o.width, math.ceil(w / o.width) * (o.line_height or size * 1.2)
	end
	return w, o.line_height or size * 1.2
end)

local failures, passed = 0, 0
local function test(name: string, f: () -> ())
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(if type(err) == "table" and err.draft_error then err.draft_error else err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v, what)
	if not v then
		error(`{what or "condition"} failed`, 2)
	end
end

-- A library source: a Button component (label inside), a Card holding a
-- Button instance, a variant set, tokens with an alias and a theme.
local function library_doc(fill: string?)
	return {
		version = "1.0",
		themes = { mode = { "light", "dark" } },
		tokens = {
			brand = { type = "color", value = { { value = fill or "#3366ffff", theme = { mode = "light" } }, { value = "#99bbffff", theme = { mode = "dark" } } } },
			accent = { type = "color", value = "$brand" },
			radius = { type = "number", value = 8 },
		},
		children = {
			{ id = "page", type = "frame", name = "Components", x = 0, y = 0, width = 800, height = 400, children = {
				{ id = "btn", type = "frame", name = "Button", reusable = true, width = 120, height = 40, fill = "$accent", cornerRadius = "$radius", children = {
					{ id = "lbl", type = "text", name = "Label", content = "Go", fill = "#ffffffff", fontSize = 14 },
				} },
				{ id = "card", type = "frame", name = "Card", reusable = true, width = 300, height = 200, fill = "#ffffffff", children = {
					{ id = "cbtn", type = "instance", ref = "btn", descendants = { lbl = { content = "Open" } } },
				} },
				{ id = "sm", type = "frame", name = "Chip/Small", reusable = true, width = 40, height = 20, variant = { set = "Chip", props = { size = "small" } } },
				{ id = "lg", type = "frame", name = "Chip/Large", reusable = true, width = 80, height = 30, variant = { set = "Chip", props = { size = "large" } } },
			} },
		},
	}
end

local function consumer_doc()
	return {
		version = "1.0",
		tokens = { brand = { type = "color", value = "#ff0000ff" }, local_only = { type = "number", value = 3 } },
		children = {
			{ id = "screen", type = "frame", name = "Screen", x = 0, y = 0, width = 600, height = 400, children = {} },
		},
	}
end

local function add_instance(doc, id, ref, extra)
	local n = { id = id, type = "instance", ref = ref }
	for k, v in (extra or {}) do
		n[k] = v
	end
	table.insert(doc.children[1].children, n)
	return n
end

local function find(doc, id)
	local hit
	Resolve.walk(doc.children, function(n)
		if n.id == id then
			hit = n
		end
		return true
	end)
	return hit
end

local function drawn(doc, id)
	local r = Resolve.new(doc)
	local roots = r:roots({ children = Linked.local_roots(doc) })
	local hit
	Resolve.walk(roots, function(n)
		if n.id == id then
			hit = n
		end
		return true
	end)
	return hit, r
end

local SNAP1 = Linked.snapshot(library_doc(), { lid = "Lab1", name = "Acme UI", rev = 1 })

-- ── 093 publish ──────────────────────────────────────────────────────────

test("snapshot keeps top-most components with stable ids", function()
	local ids = {}
	for _, c in SNAP1.components do
		table.insert(ids, c.id)
	end
	table.sort(ids)
	eq(table.concat(ids, ","), "btn,card,lg,sm", "components")
	ok(SNAP1.tokens.brand and SNAP1.tokens.accent and SNAP1.tokens.radius, "tokens")
	eq(SNAP1.themes.mode[1], "light", "themes")
	ok(Linked.check(SNAP1), "valid")
end)

test("snapshot hash is stable and moves with content", function()
	local again = Linked.snapshot(library_doc(), { lid = "Lab1", name = "Acme UI", rev = 1 })
	eq(again.hash, SNAP1.hash, "same content")
	local changed = Linked.snapshot(library_doc("#000000ff"), { lid = "Lab1", name = "Acme UI", rev = 2 })
	ok(changed.hash ~= SNAP1.hash, "changed content")
	eq(changed.hashes.comps.btn, SNAP1.hashes.comps.btn, "component untouched by a token change")
	ok(changed.hashes.tokens.brand ~= SNAP1.hashes.tokens.brand, "token hash moved")
end)

test("snapshot leaves library tokens and linked roots out", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	table.insert(doc.children[1].children, { id = "mine", type = "frame", name = "Mine", reusable = true, width = 10, height = 10 })
	local s = Linked.snapshot(doc, { lid = "Lab2", name = "Mine", rev = 1 })
	eq(#s.components, 1, "only own components")
	eq(s.components[1].id, "mine", "own component")
	ok(s.tokens.local_only ~= nil, "own token")
	ok(s.tokens.radius == nil, "library token not republished unless used")
end)

test("check rejects malformed snapshots", function()
	ok(not Linked.check(nil), "nil")
	ok(not Linked.check({ lid = "x", name = "n", rev = 1, components = { { id = "a" } }, tokens = {} }), "non-reusable component")
	ok(not Linked.check({ lid = "x", name = "n", rev = 1, components = {}, tokens = { t = { type = "nope", value = 1 } } }), "bad token")
end)

-- ── 094 link, update, diff, rollback, pin ────────────────────────────────

test("link materialises a hidden locked root with prefixed ids", function()
	local doc = consumer_doc()
	local r = Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	eq(r.prefix, "acme-ui", "prefix from name")
	local _, root = Linked.root_index(doc, "Lab1")
	ok(root, "root")
	eq(root.enabled, false, "hidden")
	eq(root.locked, true, "locked")
	ok(find(doc, "acme-ui:btn") and find(doc, "acme-ui:lbl"), "prefixed ids")
	eq(find(doc, "acme-ui:cbtn").ref, "acme-ui:btn", "nested ref prefixed")
	ok(find(doc, "acme-ui:cbtn").descendants["acme-ui:lbl"] ~= nil, "descendant key prefixed")
	eq(find(doc, "acme-ui:sm").variant.set, "acme-ui:Chip", "variant set namespaced")
	eq(doc.libraries.Lab1.rev, 1, "entry rev")
	eq(doc.libraries.Lab1.watch, true, "watch by default")
	eq(doc.libraries.Lab1.pin, false, "not pinned")
	eq(#Linked.local_roots(doc), 1, "local roots exclude the library")
end)

test("instances of linked components draw with library tokens", function()
	local doc = consumer_doc()
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1)
	add_instance(doc, "i1", "acme-ui:btn")
	local n = drawn(doc, "i1")
	ok(n, "drawn")
	eq(n.fill, "#3366ffff", "alias followed through library tokens")
	eq(n.cornerRadius, 8, "number token")
	eq(doc.tokens.brand.lib, "Lab1", "token tagged")
end)

test("conflicting variables are reported side by side with dependencies", function()
	local doc = consumer_doc()
	local c = Linked.token_conflicts(doc, SNAP1.tokens, "Lab1")
	eq(#c, 1, "one conflict")
	eq(c[1].name, "brand", "name")
	eq(c[1].suggestion, "brand-2", "suggested rename")
	eq(c[1].existing[1].value, "#ff0000ff", "existing value")
	eq(#c[1].incoming, 2, "incoming per mode")
end)

test("link with Add renamed rewrites the library's references", function()
	local doc = consumer_doc()
	local r = Linked.link(doc, SNAP1, { decisions = { brand = { rename = "acme-brand" } } })
	eq(r.tokens.renamed[1].to, "acme-brand", "renamed")
	eq(doc.tokens.brand.value, "#ff0000ff", "own value untouched")
	eq(doc.tokens.accent.value, "$acme-brand", "alias follows rename")
	add_instance(doc, "i1", "acme-ui:btn")
	eq(drawn(doc, "i1").fill, "#3366ffff", "draws with the library's colour")
	eq(doc.libraries.Lab1.tokmap.brand, "acme-brand", "decision remembered")
end)

test("link with Use existing keeps the Design's value", function()
	local doc = consumer_doc()
	local r = Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	eq(r.tokens.kept[1], "brand", "kept")
	add_instance(doc, "i1", "acme-ui:btn")
	eq(drawn(doc, "i1").fill, "#ff0000ff", "draws with the Design's colour")
end)

test("themes merge without reordering the Design's defaults", function()
	local doc = consumer_doc()
	doc.themes = { mode = { "dark" } }
	local r = Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	eq(table.concat(doc.themes.mode, ","), "dark,light", "merged")
	eq(r.themes[1].values[1], "light", "change reported")
end)

local function rev2()
	local src = library_doc()
	src.children[1].children[1].fill = "#00aa00ff" -- Button changed
	src.children[1].children[1].children[1].content = "Go now"
	table.remove(src.children[1].children, 2) -- Card removed
	src.tokens.radius = { type = "number", value = 12 }
	src.tokens.space = { type = "number", value = 4 }
	src.themes.density = { "compact" }
	return Linked.snapshot(src, { lid = "Lab1", name = "Acme UI", rev = 2 })
end

test("diff lists changed components, impacted instances and token values", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	add_instance(doc, "i1", "acme-ui:btn")
	add_instance(doc, "i2", "acme-ui:btn")
	add_instance(doc, "i3", "acme-ui:card")
	doc.children[1].children[1].cornerRadius = "$radius"
	local d = Linked.diff(doc, SNAP1, rev2())
	local st = {}
	for _, c in d.components do
		st[c.id] = c.status .. ":" .. c.instances
	end
	eq(st.btn, "changed:2", "button")
	eq(st.card, "removed:1", "card")
	eq(st.sm, "same:0", "chip")
	eq(d.impacted, 3, "impacted instances")
	local tk = {}
	for _, t in d.tokens do
		tk[t.name] = t
	end
	eq(tk.radius.status, "changed", "radius")
	eq(tk.radius.before[1].value, 8, "before")
	eq(tk.radius.after[1].value, 12, "after")
	eq(tk.radius.layers, 1, "layers using it")
	eq(tk.space.status, "added", "added token")
	eq(d.themes[1].axis, "density", "new axis")
	ok(d.changes >= 5, "change count")
end)

test("update keeps overrides and removed components in use", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	add_instance(doc, "i1", "acme-ui:btn", { descendants = { ["acme-ui:lbl"] = { content = "Mine" } } })
	add_instance(doc, "i3", "acme-ui:card")
	local r = Linked.link(doc, rev2())
	eq(doc.libraries.Lab1.rev, 2, "rev")
	eq(r.kept_removed[1], "acme-ui:card", "card kept while used")
	eq(find(doc, "acme-ui:card").removedIn, 2, "marked")
	local n = drawn(doc, "i1")
	eq(n.fill, "#00aa00ff", "new component look")
	eq(n.children[1].content, "Mine", "override kept")
	ok(drawn(doc, "i3"), "removed component still draws")
	eq(doc.tokens.radius.value, 12, "token updated")
	eq(doc.tokens.space.lib, "Lab1", "token added")
	eq(doc.tokens.brand.value, "#ff0000ff", "kept decision survives update")
end)

test("rollback returns to the earlier revision", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	add_instance(doc, "i1", "acme-ui:btn")
	Linked.link(doc, rev2())
	Linked.link(doc, SNAP1)
	eq(doc.libraries.Lab1.rev, 1, "rev")
	eq(drawn(doc, "i1").fill, "#ff0000ff", "old look (existing brand)")
	eq(doc.tokens.space, nil, "token added by r2 dropped when unused")
	eq(doc.tokens.radius.value, 8, "value back")
end)

test("pin and watch survive updates unless changed", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" }, pin = true, watch = false })
	Linked.link(doc, rev2())
	eq(doc.libraries.Lab1.pin, true, "pin kept")
	eq(doc.libraries.Lab1.watch, false, "watch kept")
end)

test("a removed library token still used becomes local", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	doc.children[1].cornerRadius = "$radius"
	local src = library_doc()
	src.tokens.radius = nil
	src.children[1].children[1].cornerRadius = 4
	local r = Linked.link(doc, Linked.snapshot(src, { lid = "Lab1", name = "Acme UI", rev = 3 }))
	eq(r.tokens.localised[1], "radius", "localised")
	eq(doc.tokens.radius.lib, nil, "now local")
end)

test("prefix collisions between libraries are avoided", function()
	local doc = consumer_doc()
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	local other = Linked.snapshot(library_doc(), { lid = "Lab9", name = "Acme UI", rev = 1 })
	local r = Linked.link(doc, other, { decisions = { brand = "existing", accent = "existing", radius = "existing" } })
	ok(r.prefix ~= "acme-ui", "different prefix")
	ok(find(doc, r.prefix .. ":btn"), "second library materialised")
end)

-- ── 095 missing libraries, remove, detach, substitute, relink ───────────

test("remove drops root and unused tokens, keeps used ones local", function()
	local doc = consumer_doc()
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1)
	add_instance(doc, "i1", "acme-ui:btn")
	doc.children[1].children[1].fill = "$brand"
	local r = Linked.unlink(doc, "Lab1")
	eq(r.broken[1], "i1", "broken instance listed")
	eq(r.kept_tokens[1], "brand", "used token kept")
	eq(doc.tokens.brand.lib, nil, "local")
	eq(doc.tokens.radius, nil, "unused dropped")
	eq(doc.libraries, nil, "entry gone")
	local _, res = drawn(doc, "i1")
	ok(#res.problems > 0, "instance reports its missing component")
end)

test("detach turns instances into frames through ops, one draft", function()
	local doc = consumer_doc()
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1)
	add_instance(doc, "i1", "acme-ui:card")
	local d = { did = "d1", doc = doc, version = 1, rootv = {}, json = {}, view_theme = {} }
	local draft = Edit.draft(d)
	Ops.run(draft, { { op = "detachLibrary", lid = "Lab1" } })
	draft:finish()
	local n = find(doc, "i1")
	eq(n.type, "frame", "frame")
	eq(n.ref, nil, "no ref")
	eq(doc.libraries, nil, "library gone")
	eq(Linked.root_index(doc, "Lab1"), nil, "root gone")
	-- the nested Button instance inside the Card was detached too
	local nested = 0
	Resolve.walk({ n }, function(x)
		if x.type == "instance" then
			nested += 1
		end
		return true
	end)
	eq(nested, 0, "no library instances left")
	eq(doc.tokens.brand.lib, nil, "tokens local")
	local shown = drawn(doc, "i1")
	eq(shown.fill, "#ffffffff", "looks the same")
end)

test("local substitute keeps every instance resolving", function()
	local doc = consumer_doc()
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1)
	add_instance(doc, "i1", "acme-ui:btn", { descendants = { ["acme-ui:lbl"] = { content = "Hi" } } })
	local r = Linked.substitute(doc, "Lab1", { x = 0, y = 900 })
	eq(r.components, 4, "components moved")
	eq(doc.libraries, nil, "link gone")
	local n = drawn(doc, "i1")
	eq(n.fill, "#3366ffff", "still draws")
	eq(n.children[1].content, "Hi", "override kept")
	eq(#Linked.local_roots(doc), 2, "visible components root")
end)

test("relink moves instances to another library by id and name", function()
	local doc = consumer_doc()
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1)
	add_instance(doc, "i1", "acme-ui:btn", { descendants = { ["acme-ui:lbl"] = { content = "Keep" } } })
	add_instance(doc, "i2", "acme-ui:card")
	-- another library: Button under a new id (match by name), no Card
	local other = library_doc("#123456ff")
	local page = other.children[1]
	page.children[1].id = "button2"
	page.children[1].children[1].id = "label2"
	table.remove(page.children, 2)
	local snap = Linked.snapshot(other, { lid = "Lab7", name = "Other", rev = 1 })
	local r = Linked.relink(doc, "Lab1", snap, { decisions = {} })
	eq(r.matched, 1, "matched by name")
	eq(r.unmatched[1], "i2", "card unmatched")
	eq(find(doc, "i1").ref, "other:button2", "ref moved")
	ok(drawn(doc, "i2"), "unmatched still draws from the local copy")
	eq(doc.libraries.Lab1, nil, "old link gone")
	ok(doc.libraries.Lab7, "new link")
end)

test("missing libraries are marked and recoverable", function()
	local doc = consumer_doc()
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1)
	add_instance(doc, "i1", "acme-ui:btn")
	local miss = Linked.mark_missing(doc, function()
		return false
	end)
	eq(miss[1], "Lab1", "missing")
	eq(drawn(doc, "i1").fill, "#3366ffff", "still draws from its snapshot")
	Linked.link(doc, SNAP1)
	eq(doc.libraries.Lab1.missing, nil, "found again")
end)

test("the reference editor imports become missing libraries and export back", function()
	local doc = consumer_doc()
	local added = Linked.from_design_file_imports(doc, { ui = ("../shared/ui.lib" .. SavedNames.EXT), ["bad:alias"] = ("x" .. SavedNames.EXT) })
	eq(#added, 1, "valid alias only")
	local e = doc.libraries[(SavedNames.KEY .. "-ui")]
	eq(e.prefix, "ui", "alias is the prefix")
	eq(e.name, "ui", "name from file")
	eq(e.missing, true, "missing")
	eq(Linked.design_file_imports(doc).ui, ("../shared/ui.lib" .. SavedNames.EXT), "export")
	-- located: alias:id refs resolve
	add_instance(doc, "i1", "ui:btn")
	Linked.unlink(doc, (SavedNames.KEY .. "-ui"))
	doc.tokens.brand = nil
	Linked.link(doc, SNAP1, { prefix = "ui", src = SavedNames.KEY, uri = ("../shared/ui.lib" .. SavedNames.EXT) })
	eq(drawn(doc, "i1").fill, "#3366ffff", "alias ref resolves")
end)

-- ── 099 / 095 paste ──────────────────────────────────────────────────────

local function source_with_library()
	local doc = consumer_doc()
	doc.tokens = { brand = { type = "color", value = "#00ff00ff" }, ink = { type = "color", value = "$base" }, base = { type = "color", value = "#111111ff" } }
	Linked.link(doc, SNAP1, { decisions = { brand = "existing" } })
	add_instance(doc, "i1", "acme-ui:btn")
	table.insert(doc.children[1].children, { id = "t1", type = "text", content = "x", fill = "$ink" })
	table.insert(doc.children[1].children, { id = "r1", type = "rectangle", width = 10, height = 10, fill = "$brand" })
	return doc
end

local function clip_of(doc, ids)
	local d = { did = "src", doc = doc, version = 1, rootv = {}, json = {}, view_theme = {} }
	local draft = Edit.draft(d)
	return Ops.clip(draft, ids)
end

test("clips carry alias dependencies, themes and library instances", function()
	local src = source_with_library()
	local clip = clip_of(src, { "t1", "i1" })
	ok(clip.tokens.ink and clip.tokens.base, "alias closure")
	ok(clip.libraries.Lab1, "library listed")
	eq(clip.lnodes[2].type, "instance", "library instance kept in lnodes")
	ok(clip.detached[2].type ~= "instance", "detached expands it")
end)

test("paste plan compares conflicting values and lists libraries", function()
	local src = source_with_library()
	local clip = clip_of(src, { "r1", "i1" })
	local dst = consumer_doc()
	local plan = Linked.paste_plan(dst, clip, function(lid)
		return if lid == "Lab1" then 1 else nil
	end)
	eq(#plan.conflicts, 1, "brand conflicts")
	eq(plan.conflicts[1].existing[1].value, "#ff0000ff", "existing")
	eq(plan.conflicts[1].incoming[1].value, "#00ff00ff", "incoming")
	eq(plan.libraries[1].available, true, "library available")
	eq(plan.libraries[1].linked, false, "not linked yet")
end)

test("paste with Add renamed and verbatim copies", function()
	local src = source_with_library()
	local clip = clip_of(src, { "r1", "i1" })
	local dst = consumer_doc()
	local out, rep = Linked.paste_prepare(dst, clip, { tokens = { brand = { rename = "green" } } })
	eq(rep.renamed[1].to, "green", "renamed")
	eq(out.tokens.green.value, "#00ff00ff", "renamed copy")
	eq(out.tokens.brand, nil, "original name not pasted")
	eq(out.detached[1].fill, "$green", "references rewritten")
	eq(rep.verbatim[1], "Lab1", "library not linked: verbatim")
	ok(out.detached[2].type ~= "instance", "plain copy")
end)

test("paste keeps library instances when the library is linked here", function()
	local src = source_with_library()
	local clip = clip_of(src, { "i1" })
	local dst = consumer_doc()
	dst.tokens.brand = nil
	Linked.link(dst, SNAP1, { prefix = "acme" })
	local out, rep = Linked.paste_prepare(dst, clip, { tokens = {} })
	eq(rep.linked[1], "Lab1", "linked")
	eq(out.detached[1].type, "instance", "instance kept")
	eq(out.detached[1].ref, "acme:btn", "prefix mapped to this Design's")
end)

test("pasteResolved through ops: Use existing and renamed copies land", function()
	local src = source_with_library()
	local clip = clip_of(src, { "r1", "t1" })
	local dst = consumer_doc()
	local d = { did = "dst", doc = dst, version = 1, rootv = {}, json = {}, view_theme = {} }
	local draft = Edit.draft(d)
	local made = Ops.run(draft, { { op = "pasteResolved", clip = clip, decisions = { tokens = { brand = "existing" } } } })
	draft:finish()
	eq(#made, 2, "two pasted")
	eq(dst.tokens.brand.value, "#ff0000ff", "existing kept")
	eq(dst.tokens.ink.value, "$base", "alias pasted")
	eq(dst.tokens.base.value, "#111111ff", "dependency pasted")
	local t = find(dst, made[2])
	eq(t.fill, "$ink", "text keeps its reference")
end)

-- ── 098 token management ─────────────────────────────────────────────────

local function token_doc()
	return {
		version = "1.0",
		themes = { mode = { "light", "dark" } },
		tokens = {
			["color/brand"] = { type = "color", value = "#3366ffff" },
			["color/accent"] = { type = "color", value = "$color/brand" },
			gap = { type = "number", value = 8 },
			loop_a = { type = "number", value = "$loop_b" },
			loop_b = { type = "number", value = "$loop_a" },
			flag = { type = "boolean", value = true },
		},
		children = {
			{ id = "s", type = "frame", name = "S", width = 100, height = 100, fill = "$color/accent", gap = "$gap", children = {
				{ id = "a", type = "rectangle", width = 10, height = 10, fill = "$color/brand",
					interactions = { { trigger = "click", actions = { { action = "set", var = "gap", to = "{$gap + 1}" } } } } },
				{ id = "b", type = "text", content = "x", fill = "$color/brand", enabled = "$flag" },
			} },
		},
	}
end

test("usage counts layers and aliases", function()
	local u = Linked.usage(token_doc())
	eq(u["color/brand"].layers, 2, "brand layers")
	eq(u["color/brand"].tokens, 1, "brand aliased once")
	eq(u["color/accent"].layers, 1, "accent")
	eq(u.gap.layers, 2, "gap: a layer and an action")
	eq(u.flag.layers, 1, "boolean binding")
end)

test("cycles are found with their path", function()
	local c = Linked.cycles(token_doc().tokens)
	ok(c.loop_a and c.loop_b, "both members")
	eq(c["color/brand"], nil, "no false positive")
	eq(#c.loop_a, 3, "path a b a")
end)

test("alias cycles report a problem in Resolve", function()
	local doc = token_doc()
	doc.children[1].gap = "$loop_a"
	local r = Resolve.new(doc)
	r:roots(doc)
	local found = false
	for _, p in r.problems do
		if string.find(p.message, "alias cycle", 1, true) then
			found = true
		end
	end
	ok(found, "cycle problem")
end)

test("move to group repairs every reference", function()
	local doc = token_doc()
	local map = Linked.move_tokens(doc, { "color/brand", "gap" }, "brand")
	eq(map["color/brand"], "brand/brand", "moved")
	eq(map.gap, "brand/gap", "moved")
	eq(doc.tokens["color/accent"].value, "$brand/brand", "alias repaired")
	eq(find(doc, "a").fill, "$brand/brand", "layer repaired")
	eq(find(doc, "s").gap, "$brand/gap", "number binding repaired")
	local act = find(doc, "a").interactions[1].actions[1]
	eq(act.var, "brand/gap", "action variable repaired")
	ok(string.find(act.to, "brand/gap", 1, true) ~= nil, "expression repaired")
	eq(Resolve.new(doc):roots(doc)[1].fill, "#3366ffff", "still resolves")
end)

test("move to top level and name clashes", function()
	local doc = token_doc()
	doc.tokens.brand = { type = "color", value = "#000000ff" }
	local map = Linked.move_tokens(doc, { "color/brand" }, "")
	eq(map["color/brand"], "brand-2", "clash gets a free name")
end)

test("duplicate makes a local copy under a free name", function()
	local doc = token_doc()
	doc.tokens.gap.lib = "LabX"
	local new = Linked.duplicate_token(doc, "gap")
	eq(new, "gap-2", "name")
	eq(doc.tokens[new].lib, nil, "local")
	eq(doc.tokens[new].value, 8, "value")
end)

test("delete with Keep values bakes current values", function()
	local doc = token_doc()
	Linked.delete_tokens(doc, { "color/brand" }, "bake")
	eq(doc.tokens["color/brand"], nil, "gone")
	eq(find(doc, "a").fill, "#3366ffff", "layer baked")
	eq(doc.tokens["color/accent"].value, "#3366ffff", "alias baked")
end)

test("delete with Use another variable re-points references", function()
	local doc = token_doc()
	doc.tokens.other = { type = "color", value = "#000000ff" }
	Linked.delete_tokens(doc, { "color/brand" }, { replace = "other" })
	eq(find(doc, "b").fill, "$other", "re-pointed")
	eq(doc.tokens["color/accent"].value, "$other", "alias re-pointed")
end)

test("token ops run through Ops.run as one draft", function()
	local doc = token_doc()
	local d = { did = "t", doc = doc, version = 1, rootv = {}, json = {}, view_theme = {} }
	local draft = Edit.draft(d)
	Ops.run(draft, {
		{ op = "moveTokens", names = { "gap" }, group = "space" },
		{ op = "duplicateToken", name = "flag" },
		{ op = "deleteTokens", names = { "loop_a", "loop_b" }, how = "bake" },
	})
	draft:finish()
	ok(doc.tokens["space/gap"], "moved")
	ok(doc.tokens["flag-2"], "duplicated")
	eq(doc.tokens.loop_a, nil, "deleted")
	eq(next(Linked.cycles(doc.tokens)), nil, "no cycles left")
end)

test("op fields: the UI's shapes run, `from` is accepted for duplicateToken, missing fields fail by name", function()
	local LO = require("../engine/linked_ops")
	local function fresh()
		local doc = token_doc()
		return doc, Edit.draft({ did = "t", doc = doc, version = 1, rootv = {}, json = {}, view_theme = {} })
	end
	-- exactly what tab/libraries.luau sends (p14_apply_test.py scans the sources for these shapes)
	local doc, draft = fresh()
	Ops.run(draft, {
		{ op = "duplicateToken", name = "flag" },
		{ op = "localizeTokens", names = { "gap" } },
		{ op = "moveTokens", names = { "gap" }, group = "space" },
		{ op = "deleteTokens", names = { "loop_a", "loop_b" }, how = "bake" },
	})
	draft:finish()
	ok(doc.tokens["flag-2"] and doc.tokens["space/gap"] and doc.tokens.loop_a == nil, "UI shapes")
	-- lane 30's shape
	local doc2, draft2 = fresh()
	Ops.run(draft2, { { op = "duplicateToken", from = "flag", to = "flag-copy" } })
	draft2:finish()
	ok(doc2.tokens["flag-copy"], "from + to")
	for name, op in {
		duplicateToken = { op = "duplicateToken" },
		moveTokens = { op = "moveTokens", names = { "gap" } },
		deleteTokens = { op = "deleteTokens" },
		renameTokens = { op = "renameTokens" },
		localizeTokens = { op = "localizeTokens" },
		setLibrary = { op = "setLibrary", pin = true },
		relinkLibrary = { op = "relinkLibrary", lid = "x" },
	} do
		local _, d3 = fresh()
		local okr, err = pcall(Ops.run, d3, { op })
		ok(not okr and string.find(tostring(if type(err) == "table" then err.draft_error else err), name .. " needs", 1, true), name .. ": " .. tostring(if type(err) == "table" then err.draft_error else err))
	end
	local n, why = LO.normalize("duplicateToken", { from = "a" })
	eq(n.name, "a", "alias resolved")
	eq(why, nil, "no error")
end)

test("bad inputs fail with a message and leave no partial state", function()
	local doc = token_doc()
	local okm = pcall(Linked.move_tokens, doc, { "gap" }, "bad group!")
	ok(not okm, "bad group refused")
	ok(doc.tokens.gap, "unchanged")
	local okr = pcall(Linked.rename_tokens, doc, { gap = "color/brand" })
	ok(not okr, "clash refused")
	local d = { did = "t", doc = consumer_doc(), version = 1, rootv = {}, json = {}, view_theme = {} }
	local draft = Edit.draft(d)
	local oko, e = pcall(Ops.run, draft, { { op = "unlinkLibrary", lid = "nope" } })
	ok(not oko and type(e) == "table" and string.find(e.draft_error, "isn't linked", 1, true), "unknown library")
	local okl = pcall(Ops.run, Edit.draft(d), { { op = "linkLibrary", snap = { lid = "x" } } })
	ok(not okl, "malformed snapshot refused")
end)

test("canonical hashing ignores key order", function()
	eq(Linked.hash({ a = 1, b = { 2, 3 } }), Linked.hash({ b = { 2, 3 }, a = 1 }), "order")
	ok(Linked.hash({ a = 1 }) ~= Linked.hash({ a = 2 }), "content")
end)

test("library file rules: stat, classify, revision, plan", function()
	local Files = require("../engine/library_files")
	local link = { lid = "L1", size = 10, modified = 100, hash = "h2", rev = 2, state = "ok" }
	eq(Files.stat_changed(link, { exists = true, size = 10, modified = 100.4 }), false, "same stat")
	eq(Files.stat_changed(link, { exists = true, size = 11, modified = 100 }), true, "size")
	eq(Files.stat_changed(link, { exists = true, size = 10, modified = 102 }), true, "time")
	eq(Files.stat_changed(link, { exists = false }), true, "gone")
	eq(Files.stat_changed({ state = "missing" }, { exists = false }), false, "still gone")
	eq(Files.stat_changed({ state = "missing", size = 10 }, { exists = true, size = 10 }), true, "back")
	local revs = { { rev = 3, hash = "h3" }, { rev = 2, hash = "h2" }, { rev = 1, hash = "h1" } }
	eq(Files.classify(link, { lid = "L2", hash = "x" }, revs), "other", "other library")
	eq(Files.classify(link, { lid = "L1", hash = "h2" }, revs), "same", "same content")
	eq(Files.classify(link, { lid = "L1", hash = "h3" }, revs), "known", "stored by a publish")
	local k, r = Files.classify(link, { lid = "L1", hash = "h1" }, revs)
	eq(k, "stale", "older")
	eq(r, 1, "names it")
	eq(Files.classify(link, { lid = "L1", hash = "h9" }, revs), "new", "new")
	eq(Files.classify({ lid = "L1", hash = "h1", state = "stale" }, { lid = "L1", hash = "h1" }, revs), "stale", "stale stays stale")
	eq(Files.next_rev({ rev = 1 }, revs), 4, "past stored")
	eq(Files.next_rev({ rev = 9 }, revs), 9, "file's own number")
	eq(Files.next_rev({}, {}), 1, "first")
	eq(Files.plan({ rev = 3 }, 3, 0), "current", "current")
	eq(Files.plan({ rev = 2, pin = true }, 3, 0), "pinned", "pinned")
	eq(Files.plan({ rev = 2, watch = false }, 3, 0), "off", "off")
	eq(Files.plan({ rev = 2 }, 3, 1), "review", "review")
	eq(Files.plan({ rev = 2 }, 3, 0), "apply", "apply")
	eq(Files.title_of("/a/b/Kit r2.zlib.json"), "Kit r2", "title")
	eq(Files.is_library_file(("x.lib" .. SavedNames.EXT)), true, ("lib" .. SavedNames.EXT))
	eq(Files.is_library_file(("x" .. SavedNames.EXT)), false, SavedNames.KEY)
end)

test("a file's hashes come from its content", function()
	local doc = { tokens = { brand = { type = "color", value = "#112233ff" } }, children = {
		{ id = "b", type = "frame", name = "B", reusable = true, width = 10, height = 10, fill = "$brand" },
	} }
	local snap = Linked.snapshot(doc, { lid = "L", name = "N", rev = 1 })
	local want = snap.hash
	local copy = U.deep_copy(snap)
	copy.hash = "lie"
	eq(Linked.rehash(copy).hash, want, "recomputed")
	copy.components[1].width = 20
	ok(Linked.rehash(copy).hash ~= want, "an edit changes it")
end)

print(`linked_test: {passed} passed, {failures} failed`)
if failures > 0 then
	error(`{failures} failed`)
end
