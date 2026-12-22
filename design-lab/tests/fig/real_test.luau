--!nocheck
-- Real files saved by Figma (fig2sketch's test data, see SOURCES.md), through
-- the import path a new design takes: zip, canvas, Kiwi, conversion with linked
-- instances, then Design Lab's own the file format import.
--   luau real_test.luau -a ENGINE PLUGIN_ENGINE REAL_FIXTURES
local engine, plugin, fx = ...
local Codec = require(engine .. "/fig_codec")
local Kiwi = require(engine .. "/fig_kiwi")
local Convert = require(engine .. "/fig_convert")
local DesignFile = require(plugin .. "/zdesign")
local Resolve = require(plugin .. "/resolve")
local Layout = require(plugin .. "/layout")
local Fidelity = require("./fidelity")
-- lane 26's loss report when it is in the assembly or beside the fixtures
local okPF, PF = pcall(function()
	return require(plugin .. "/design_file_fidelity")
end)
if not okPF then
	okPF, PF = pcall(function()
		return require(fx .. "/design_file_fidelity")
	end)
end
-- zgx's shaper isn't here: a fixed-advance measure (0.6 em, one line per \n)
require(plugin .. "/text").use(function(s, o)
	local lines, widest = 0, 0
	for line in (s .. "\n"):gmatch("([^\n]*)\n") do
		lines += 1
		widest = math.max(widest, utf8.len(line) or #line)
	end
	local size = o.size or 14
	local w = widest * size * 0.6
	if o.width and w > o.width then
		lines += math.ceil(w / o.width) - 1
		w = o.width
	end
	return w, lines * (o.line_height or size * 1.2)
end)

local passed, failed = 0, 0
local function check(name, cond, detail)
	if cond then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(detail))
	end
end

local function named(n, name)
	if n.name == name then
		return n
	end
	for _, c in n.children or {} do
		local f = named(c, name)
		if f then
			return f
		end
	end
	return nil
end

local function load(name)
	local bytes = Codec.decode64(require(fx .. "/" .. name))
	local entries = Codec.zip_entries(bytes)
	local r = Kiwi.read(Codec.zip_read(bytes, entries["canvas.fig"], nil, 160 * 1048576), Convert.WANT, nil, 160 * 1048576)
	local ctx = Convert.prepare(r.message)
	local images = {}
	for p in entries do
		local h = p:match("^images/(%x+)$")
		if h then
			images[h:lower()] = p
		end
	end
	local doc, report = Convert.convert(ctx, nil, { images = images, link = true })
	local copies = Convert.convert(ctx, nil, { images = images })
	-- the whole document through Design Lab's the file format import, as a new design does
	local all = {}
	for _, pg in doc.children do
		for _, c in pg.children do
			table.insert(all, c)
		end
	end
	local vu, warnings = DesignFile.fromDesignFile({ version = doc.version, variables = doc.variables, children = all }, {})
	return { version = r.version, doc = doc, report = report, vu = vu, warnings = warnings or {}, entries = entries,
		page = doc.children[1], ctx = ctx, copies = copies }
end

local function noted(report, code)
	for _, n in report.notes do
		if n.code == code then
			return n.count
		end
	end
	return 0
end

for _, name in { "structure", "corners", "stacks_wrap", "sections", "broken_images", "vector", "noise_and_grain",
	"prototyping", "prototyping_components", "prototyping_swaps_and_instances" } do
	local ok, f = pcall(load, name)
	check(name .. " imports", ok, f)
	if ok then
		check(name .. " the file format import without warnings", f.vu and #f.warnings == 0, #f.warnings)
	end
end

-- ── every file: layers against their Figma nodes, instances as drawn, the file format round trip ──
local function enc(v)
	if type(v) ~= "table" then
		return tostring(v)
	end
	local ks = {}
	for k in v do
		if type(k) ~= "string" or k:sub(1, 2) ~= "__" then
			table.insert(ks, k)
		end
	end
	table.sort(ks, function(a, b)
		return tostring(a) < tostring(b)
	end)
	local parts = {}
	for _, k in ks do
		table.insert(parts, tostring(k) .. "=" .. enc(v[k]))
	end
	return "{" .. table.concat(parts, ",") .. "}"
end
local function laid(file_fields)
	local all = {}
	for _, pg in file_fields.children do
		for _, c in pg.children do
			table.insert(all, c)
		end
	end
	local vu = assert(DesignFile.fromDesignFile({ version = file_fields.version, variables = file_fields.variables, children = all }, {}))
	local roots = Resolve.new(vu, nil):roots(vu)
	Layout.run(roots)
	local by = {}
	local function walk(n)
		by[n.id] = n
		for _, c in n.children or {} do
			walk(c)
		end
	end
	for _, n in roots do
		walk(n)
	end
	return by
end
local function r1(v)
	return v and math.floor(v * 10 + 0.5) / 10
end
-- a linked instance as drawn against the expanded copy of the same instance
local function drawnDiffs(f)
	local L, C = laid(f.doc), laid(f.copies)
	local diffs, compared = {}, 0
	local function cmp(a, b, path)
		compared += 1
		local ba, bb = a.__box or {}, b.__box or {}
		for _, k in { "x", "y", "w", "h" } do
			if r1(ba[k]) ~= r1(bb[k]) then
				table.insert(diffs, `{path} box.{k} {r1(ba[k])} vs {r1(bb[k])}`)
			end
		end
		for _, k in { "content", "fill", "stroke", "fontSize", "fontWeight", "fontFamily", "enabled", "opacity", "cornerRadius" } do
			if enc(a[k]) ~= enc(b[k]) then
				table.insert(diffs, `{path} {k} {enc(a[k])} vs {enc(b[k])}`)
			end
		end
		local ac, bc = a.children or {}, b.children or {}
		if #ac ~= #bc then
			table.insert(diffs, `{path} children {#ac} vs {#bc}`)
			return
		end
		for i, c in ac do
			cmp(c, bc[i], path .. "/" .. i)
		end
	end
	local function refs(n, out)
		if n.type == "ref" then
			table.insert(out, n.id)
		end
		for _, c in n.children or {} do
			refs(c, out)
		end
		return out
	end
	for _, id in refs(f.doc, {}) do
		if L[id] and C[id] then
			cmp(L[id], C[id], id)
		else
			table.insert(diffs, id .. " not drawn")
		end
	end
	return diffs, compared
end

local FILES = { "structure", "corners", "stacks_wrap", "sections", "broken_images", "vector", "noise_and_grain",
	"prototyping", "prototyping_components", "prototyping_swaps_and_instances" }
local totalProps, totalDrawn = 0, 0
local realKeys, realAxes, realOrigin, realPaste, realIdentified, origins = 0, 0, 0, 0, 0, {}
for _, name in FILES do
	local f = load(name)
	local fid = Fidelity.compare(Convert, f.ctx, f.doc)
	totalProps += fid.props
	check(name .. " matches Figma (" .. fid.checked .. " layers, " .. fid.props .. " values)", #fid.issues == 0,
		table.concat(fid.issues, "; "))
	local diffs, compared = drawnDiffs(f)
	totalDrawn += compared
	check(name .. " linked instances draw as their copies", #diffs == 0, table.concat(diffs, "; "))
	-- saved as design file and opened again: nothing lost, every value and link kept
	local vu = assert(DesignFile.fromDesignFile(f.doc, {}))
	local after = assert(DesignFile.toDesignFile(vu, {}))
	if okPF then
		local sem = PF.semantic(f.doc, after)
		check(name .. " the file format round trip (lane 26 loss report)", PF.edits(sem) == 0 and #sem.meta_lost == 0
			and #sem.refs_broken == 0 and #sem.refs_unresolved == 0,
			`edits {PF.edits(sem)} lost {#sem.meta_lost} broken {#sem.refs_broken}`)
	end
	local again = assert(DesignFile.fromDesignFile(after, {}))
	local a1, a2 = laid(f.doc), laid(after)
	local drift = {}
	for id, n in a1 do
		local m = a2[id]
		if not m then
			table.insert(drift, id .. " gone")
		elseif enc(n.__box) ~= enc(m.__box) or enc(n.fill) ~= enc(m.fill) or n.content ~= m.content then
			table.insert(drift, id)
		end
	end
	check(name .. " reopened draws the same", #drift == 0 and again ~= nil, table.concat(drift, " "))
	-- component identities as the file allows them: a component key, else the
	-- file's own originFileKey with the layer id, never a paste key left in it
	local keyed, axed, bad, identified = 0, 0, {}, 0
	for _, n in f.ctx.nodes do
		local p = n.props
		keyed += if p.type == "SYMBOL" and type(p.componentKey) == "string" and p.componentKey ~= "" then 1 else 0
		axed += if type(p.fontVariations) == "table" and #p.fontVariations > 0 then 1 else 0
	end
	local function count(list)
		for _, n in list or {} do
			local m = type(n.metadata) == "table" and n.metadata
			if n.reusable and m then
				local k = f.ctx.nodes[m.figma] and f.ctx.nodes[m.figma].props.componentKey
				local want = if k and k ~= "" then "key:" .. k elseif f.ctx.originKey then `file:{f.ctx.originKey}:{m.figma}` else nil
				identified += if m.figmaKey then 1 else 0
				if m.figmaKey ~= want then
					table.insert(bad, `{m.figma} {tostring(m.figmaKey)}`)
				end
			end
			count(n.children)
		end
	end
	count(f.doc.children)
	realKeys += keyed
	realAxes += axed
	realOrigin += if f.ctx.originKey then 1 else 0
	realPaste += if f.ctx.pasteKey then 1 else 0
	realIdentified += identified
	origins[name] = f.ctx.originKey
	check(name .. " identities from its own keys only", #bad == 0, table.concat(bad, "; "))
end
print(`real files: {totalProps} values compared with Figma, {totalDrawn} instance layers compared as drawn, `
	.. (if okPF then "lane 26 loss report used" else "lane 26 loss report not available"))
-- two exports of one Figma file ("Prototype tests") name one source
check("two exports of one file share its key", origins.prototyping_components ~= nil
	and origins.prototyping_components == origins.prototyping_swaps_and_instances)
print(`real files: {realKeys} component keys, {realAxes} layers with font axes, {realOrigin} files with their own key `
	.. `({realIdentified} components identified), {realPaste} paste keys ignored; component keys, axes, clipboard keys `
	.. `and links to earlier imports are covered by fixtures only`)

-- ── structure (Figma file version 48) ──
do
	local f = load("structure")
	check("structure version", f.version == 48, f.version)
	local page = f.page
	check("structure page", page.name == "Page 1" and #page.children == 2 and page.children[1].name == "Groups"
		and page.children[2].name == "Symbols and images", #page.children)
	-- groups nest as in Figma: Groups > Group 2 > (…, Group 1 > (rectangle, …))
	local groups = page.children[1]
	local g2 = groups.children and groups.children[1]
	local g1 = g2 and g2.children and g2.children[2]
	check("structure groups nest", g2 and g2.type == "group" and #g2.children == 2 and g1 and g1.type == "group"
		and #g1.children == 2 and g1.children[1].type == "rectangle" and g1.children[1].children == nil,
		g2 and g2.type)
	local syms = page.children[2]
	local main = named(syms, "Component 1")
	check("structure component", main and main.reusable == true and #main.children == 2)
	local refs = {}
	for _, c in syms.children do
		if c.type == "ref" then
			table.insert(refs, c)
		end
	end
	check("structure instances linked", #refs == 2 and refs[1].ref == main.id and refs[2].ref == main.id
		and f.report.linked == 2, #refs)
	local function only(ref)
		local k, v = next(ref.descendants or {})
		return k, v, next(ref.descendants or {}, k) == nil
	end
	if #refs == 2 then
		local _, a, one = only(refs[1])
		check("structure text override", one and a and a.content == "XYZ", a and a.content)
		local _, b, one2 = only(refs[2])
		check("structure color override", one2 and b and b.fill == "#ff0000ff", b and b.fill)
	end
	-- image fills point at pictures the file holds
	local fills = 0
	local function walk(n)
		if type(n.fill) == "table" and n.fill.type == "image" then
			fills += 1
			check("structure image in file " .. n.fill.url, f.entries[n.fill.url] ~= nil, n.fill.url)
		end
		for _, c in n.children or {} do
			walk(c)
		end
	end
	walk(page)
	check("structure image fills", fills == 2 and #f.report.images == 2, fills)
end

-- ── corners (version 106) ──
do
	local f = load("corners")
	-- Figma's corners go clockwise from top left; the format's too
	check("frame corner order", named(f.page, "frame radius=4:8:12:16").cornerRadius[3] == 16
		and named(f.page, "frame radius=4:8:12:16").cornerRadius[4] == 12)
	check("rectangle radius", named(f.page, "rect radius=12, smoothing=none").cornerRadius == 12)
	check("smoothing noted", noted(f.report, "smoothing") == 3, noted(f.report, "smoothing"))
	-- per-corner radii on a vector network, rounded where Figma rounds them
	check("vector corner radii", named(f.page, "rect radius=0:12:0:0").geometry
		== "M0 0L88 0C94.627 0 100 5.373 100 12L100 100L0 100L0 0Z", named(f.page, "rect radius=0:12:0:0").geometry)
	check("vector mixed radii", named(f.page, "rect radius=4:8:12:16").geometry:match("^M4 0L92 0C96.418 0 100 3.582 100 8L100 88C"))
end

-- ── stacks_wrap (version 106) ──
do
	local f = load("stacks_wrap")
	check("wrap rows keep Figma's places", named(f.page, "Horizontal wrap top left").layout == "none"
		and noted(f.report, "wrap") == 3)
	check("vertical stack stays", named(f.page, "Vertical middle center").layout == "vertical")
end

-- ── sections, pictures, effects ──
do
	local f = load("sections")
	check("section becomes a frame", named(f.page, "Section").type == "frame" and noted(f.report, "section") == 1)
	f = load("broken_images")
	local missing = 0
	for _, i in f.report.images do
		if i.missing then
			missing += 1
		end
	end
	check("missing picture reported", missing == 1 and noted(f.report, "images-missing") == 1, missing)
	f = load("noise_and_grain")
	check("noise and grain noted", noted(f.report, "effect-NOISE") == 1 and noted(f.report, "effect-GRAIN") == 1)
end

-- ── instances on another page than their component (version 106) ──
do
	local f = load("prototyping_swaps_and_instances")
	local card = named(f.doc, "Card")
	local refs = 0
	local function walk(n)
		if n.type == "ref" and n.ref == card.id then
			refs += 1
		end
		for _, c in n.children or {} do
			walk(c)
		end
	end
	walk(f.doc)
	check("card instances linked", card.reusable and refs == 3 and f.report.linked == 3, refs)
end

print(`real_test: {passed} passed, {failed} failed`)
if failed > 0 then
	error("real_test failed")
end
