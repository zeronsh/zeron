--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Differential corpus test (audit 151) on the real design files: each document
-- and example is imported through engine/design_project with unknown metadata
-- injected at document, page and node level, exported untouched (original
-- bytes), then forced through the rebuild path with one known edit,
-- exported, reopened and exported again. Checks: the edit survives, nothing
-- unrelated changes, pages, parents, order and references hold, injected
-- metadata survives, the loss report agrees, a second rebuild is stable,
-- and ZIP companions match their sources by SHA-256.
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Fid = require("./engine/design_file_fidelity")
local Check = require("./engine/design_file_check")
local DesignFile = require("./engine/design_file")
-- Lane 02's page model, when applied: page edits through its API.
local has_pages, Pages = pcall(function()
	return require("./engine/doc_pages")
end)
-- Lane 03's save gate, when applied: it must read every real check as 26 does.
local has_rules, Rules = pcall(function()
	return require("./engine/file_rules")
end)
local Deps = require("./engine/design_file_deps")
local Text = require("./engine/text")
local J = require("./engine/json")
local fixtures = require("./fixtures/all")
local companions = require("./fixtures/companions")
local z = { json = { encode = J.encode, decode = J.decode } }

Text.use(function(s: string, o: any)
	local lines, widest = 0, 0
	for line in string.gmatch(s .. "\n", "([^\n]*)\n") do
		lines += 1
		widest = math.max(widest, #line)
	end
	local w = widest * o.size * 0.55
	if o.width and w > o.width then
		lines += math.floor(w / o.width)
		w = o.width
	end
	return w, lines * o.line_height
end)

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

local function packed(url: string): (string?, string?)
	local text = companions[url]
	if text then
		return text, (url:match("([^/]+)%.glsl$") or "shader"):gsub("[^%w%-]", "-")
	end
	return nil, nil
end
local function shader(name: string)
	return "still:" .. name
end
local function bind(d: any)
	return Images.links(d.did)
end

local function walk(nodes: any, visit: (any) -> boolean?)
	for _, n in (if type(nodes) == "table" then nodes else {}) do
		if type(n) == "table" then
			if visit(n) then
				return true
			end
			if walk(n.children, visit) then
				return true
			end
		end
	end
	return false
end

local names = {}
for k in fixtures do
	table.insert(names, k)
end
table.sort(names)

local count = {
	docs = 0, passthrough_bytes = 0, passthrough_expected = 0, clean_rebuild = 0, clean_expected = 0,
	edits_survived = 0, unrelated_clean = 0, report_agrees = 0, stable_rebuild = 0, second_passthrough = 0,
	structure_nodes = 0, structure_ok = 0, refs = 0, refs_ok = 0, pages_ok = 0,
	probes = 0, probes_ok = 0, companions = 0, companions_ok = 0, manifests_ok = 0, drift_free = 0,
	guard_clean = 0, guard_lossy = 0, page_docs = 0, page_ok = 0, page_reopen = 0, gate03 = 0,
}

for _, name in names do
	count.docs += 1
	local src = J.decode(fixtures[name])
	local is_doc = type(src) == "table" and src.children ~= nil
	-- unknown metadata at three levels
	local probes = {}
	if is_doc then
		src["x-check-doc"] = { keep = { 1, "two", true } }
		table.insert(probes, { at = "document", key = "x-check-doc" })
		for _, c in src.children do
			if type(c) == "table" and c.type == "page" then
				c["x-check-page"] = "kept"
				table.insert(probes, { at = c.id, key = "x-check-page", page = true })
				break
			end
		end
	end
	local nodes = if is_doc then src.children else src
	walk(nodes, function(n)
		if n.type ~= "page" and (n.type == "frame" or n.type == "rectangle" or n.type == "text") then
			n["x-check-node"] = { nested = { a = 1 } }
			table.insert(probes, { node = n, key = "x-check-node" })
			return true
		end
		return false
	end)
	do -- name node probes as the index does (id, or position in a node list)
		local isrc = Fid.index(src, not is_doc)
		for _, p in probes do
			if p.node then
				for _, id in isrc.order do
					if isrc.by[id].node == p.node then
						p.target = id
					end
				end
			end
		end
	end
	local text1 = J.encode(src)
	local hash1 = Deps.sha256(text1)
	local made = Project.import(z, { format = SavedNames.KEY, text = text1, name = name }, J.decode(text1), shader, bind)
	local d = Designs.get(made.did)

	-- 1. untouched: the original bytes, or a clean rebuild for node lists
	local r0 = Project.export(z, d, false, packed)
	if is_doc then
		count.passthrough_expected += 1
		local ok = r0.text == text1 and r0.check.report.status == "passthrough"
		check(ok, name .. ": untouched export keeps the original bytes")
		if ok then
			count.passthrough_bytes += 1
		end
	else
		count.clean_expected += 1
		local rep = r0.check.report
		local ok = rep.status == "clean" and #rep.losses == 0
		check(ok, name .. ": untouched node list rebuilds clean (" .. tostring(rep.status) .. " " .. table.concat(rep.lines, "; ") .. ")")
		if ok then
			count.clean_rebuild += 1
		end
	end

	-- 2. one known edit forces the rebuild path
	local edited, key, value = nil, nil, nil
	walk(d.doc.children, function(n)
		if n.type == "text" and type(n.content) == "string" and type(n.id) == "string" then
			edited, key = n, "content"
			n.content ..= " (edited)"
			value = n.content
			return true
		end
		return false
	end)
	if not edited then
		walk(d.doc.children, function(n)
			if type(n.id) == "string" and n.linked == nil then
				edited, key = n, "x"
				n.x = (tonumber(n.x) or 0) + 7
				value = n.x
				return true
			end
			return false
		end)
	end
	d.version = 1
	local r1 = Project.export(z, d, false, packed)
	local out = J.decode(r1.text)
	local base = J.decode(text1)
	local sem = Fid.semantic(base, out)
	local only = #sem.changed == 1 and #sem.changed[1].keys == 1 and sem.changed[1].keys[1] == key
	local quiet = #sem.added == 0 and #sem.removed == 0 and #sem.moved == 0 and #sem.reordered == 0
		and #sem.doc_changed == 0 and #sem.meta_lost == 0 and #sem.refs_broken == 0 and not sem.pages.changed
	check(only and quiet, name .. `: only the {key} edit differs ({#sem.changed} changed, +{#sem.added} -{#sem.removed} moved {#sem.moved} reordered {#sem.reordered} doc {table.concat(sem.doc_changed, ",")} lost {#sem.meta_lost} broken {#sem.refs_broken})`)
	if only and quiet then
		count.unrelated_clean += 1
	end
	local rep = r1.check.report
	local agrees = rep.status == "edited" and #rep.losses == 0 and rep.edits == 1
	check(agrees, name .. `: loss report says edited, no losses ({rep.status}, {rep.edits} edits, {#rep.losses} losses: {table.concat(rep.lines, "; ")})`)
	if agrees then
		count.report_agrees += 1
	end
	if rep.visual and not rep.visual.error and rep.visual.drift == 0 then
		count.drift_free += 1
	end
	check(rep.visual and not rep.visual.error and rep.visual.checked > 0, name .. ": layout comparison ran (" .. tostring(rep.visual and (rep.visual.error or rep.visual.checked)) .. ")")

	-- 3. pages, parents, order, references
	local by_path = not is_doc
	local ia, ib = Fid.index(base, by_path), Fid.index(if is_doc then out else Fid.nodes_of(out), by_path)
	local bad = 0
	for _, id in ia.order do
		local x, y = ia.by[id], ib.by[id]
		count.structure_nodes += 1
		if y and x.page == y.page and x.parent == y.parent and x.index == y.index then
			count.structure_ok += 1
		else
			bad += 1
		end
		if x.node.type == "ref" then
			count.refs += 1
			if y and y.node.ref == x.node.ref then
				count.refs_ok += 1
			end
		end
	end
	check(bad == 0, name .. `: {bad} nodes changed page, parent or position`)
	-- (a node list has no pages; its rebuild has the one page that holds it)
	local pages_same = #ia.pages == #ib.pages or (not is_doc and #ia.pages == 0)
	for i, p in ia.pages do
		pages_same = pages_same and ib.pages[i] and ib.pages[i].id == p.id and ib.pages[i].name == p.name
	end
	check(pages_same, name .. ": pages keep their order and names")
	if pages_same then
		count.pages_ok += 1
	end

	-- 4. injected metadata
	for _, p in probes do
		count.probes += 1
		local got
		if p.at == "document" then
			got = out[p.key]
		elseif p.page then
			for _, c in out.children do
				if c.id == p.at then
					got = c[p.key]
				end
			end
		else
			local target = p.target
			got = target and ib.by[target] and ib.by[target].node[p.key]
		end
		local want = if p.at == "document" then { keep = { 1, "two", true } } elseif p.page then "kept" else { nested = { a = 1 } }
		local ok = Fid.equal(got, want)
		check(ok, name .. `: unknown {p.key} survives the rebuild`)
		if ok then
			count.probes_ok += 1
		end
	end

	-- 5. reopen: the edit is there, and its own export is stable
	local made2 = Project.import(z, { format = SavedNames.KEY, text = r1.text, name = name .. " reopened" }, J.decode(r1.text), shader, bind)
	local d2 = Designs.get(made2.did)
	local found = nil
	walk(d2.doc.children, function(n)
		if n.id == edited.id then
			found = n
			return true
		end
		return false
	end)
	local survived = found ~= nil and Fid.equal(found[key], value)
	check(survived, name .. `: the edit survives reopening ({edited.id}.{key})`)
	if survived then
		count.edits_survived += 1
	end
	local r2 = Project.export(z, d2, false, packed)
	check(r2.text == r1.text, name .. ": reopened file exports its own bytes")
	if r2.text == r1.text then
		count.second_passthrough += 1
	end
	d2.version = 1
	local r3 = Project.export(z, d2, false, packed)
	local sem3 = Fid.semantic(J.decode(r1.text), J.decode(r3.text))
	local stable = Fid.edits(sem3) == 0 and #sem3.meta_lost == 0 and #sem3.refs_broken == 0
	check(stable, name .. `: a second rebuild changes nothing ({Fid.edits(sem3)} edits, {#sem3.meta_lost} lost)`)
	if stable then
		count.stable_rebuild += 1
	end

	-- 6. companions in the ZIP match their sources
	local ra = Project.export(z, d, true, packed)
	local want: { [string]: boolean } = {}
	walk(nodes, function(n)
		local fills = if type(n.fill) == "table" and n.fill[1] == nil then { n.fill } else n.fill
		for _, f in (if type(fills) == "table" then fills else {}) do
			if type(f) == "table" and f.type == "shader" and companions[f.url] then
				want[Deps.sha256(companions[f.url])] = true
			end
		end
		return false
	end)
	local manifest = nil
	local hashes: { [string]: string } = {}
	for _, a in ra.assets or {} do
		if a.name == "zeron-dependencies.json" then
			manifest = J.decode(a.text)
		elseif type(a.text) == "string" then
			hashes[a.name] = Deps.sha256(a.text)
		end
	end
	for h in want do
		count.companions += 1
		local hit = false
		for _, got in hashes do
			hit = hit or got == h
		end
		check(hit, name .. ": a companion shader reaches the ZIP byte for byte")
		if hit then
			count.companions_ok += 1
		end
	end
	local mok = manifest ~= nil and manifest.format == SavedNames.DEPS_FORMAT and manifest.document.sha256 == Deps.sha256(ra.text)
	for _, f in (manifest and manifest.files or {}) do
		if f.sha256 then
			mok = mok and hashes[f.path] == f.sha256
		end
	end
	check(mok, name .. ": the ZIP manifest hashes match its files")
	if mok then
		count.manifests_ok += 1
	end
	local arep = ra.check.report
	check(arep.status == "edited" and #arep.losses == 0, name .. `: ZIP renames are not counted as losses ({arep.status}: {table.concat(arep.lines, "; ")})`)

	-- 7. overwrite guard: the blocking signal on the edited document, then
	-- with a converter that drops the injected metadata (a lossy rebuild)
	local c1 = r1.check
	local gclean = type(c1.blocking) == "number" and c1.blocking == c1.summary.error and #c1.report.losses == 0
		and Check.allows(c1) == (c1.summary.error == 0)
	check(gclean, name .. `: an edit alone blocks only for dependencies ({c1.blocking} blocking, {c1.summary.error} missing)`)
	if gclean then
		count.guard_clean += 1
	end
	local real = DesignFile.toDesignFile
	DesignFile.toDesignFile = function(design: any, opts: any?)
		local data, warnings = real(design, opts)
		local function strip(t: any)
			if type(t) ~= "table" then
				return
			end
			for k in t do
				if type(k) == "string" and k:sub(1, 7) == "x-check" then
					t[k] = nil
				end
			end
			for _, v in t do
				strip(v)
			end
		end
		strip(data)
		return data, warnings
	end
	d.version = 50
	local okl, rl = pcall(Project.export, z, d, false, packed)
	d.version = 51
	local oka, rz = pcall(Project.export, z, d, true, packed)
	DesignFile.toDesignFile = real
	local function refused(ok: boolean, r: any): boolean
		if not ok then
			return true -- an export that throws writes nothing
		end
		local c = r.check
		local said = false
		for _, w in r.warnings or {} do
			said = said or (string.find(w, "since import", 1, true) ~= nil)
		end
		return c.report.status == "lossy" and c.blocking >= #c.report.losses and #c.report.losses > 0 and said
			and not Check.allows(c)
	end
	if has_rules then
		local g1 = Rules.check_gate(c1)
		local agree = (g1 == nil) == Check.allows(c1) and (g1 == nil or g1.blocking == c1.blocking)
		for _, pair in { { okl, rl }, { oka, rz } } do
			if pair[1] then
				local g = Rules.check_gate(pair[2].check)
				agree = agree and g ~= nil and g.blocking >= 1 and #g.losses > 0
			end
		end
		check(agree, name .. ": lane 03's save gate agrees with the check (edited and lossy)")
		if agree then
			count.gate03 += 1
		end
	end
	local glossy = #probes > 0 and refused(okl, rl) and refused(oka, rz)
	check(glossy or #probes == 0, name .. ": a lossy rebuild is blocked in design file and ZIP" .. (if okl then ` ({rl.check.report.status}, {rl.check.blocking} blocking)` else ""))
	if glossy then
		count.guard_lossy += 1
	end

	-- 8. page edits (lane 02): rename the first page, add one, move the last
	-- root onto it; the export follows, page metadata stays, a reopen agrees
	if has_pages and is_doc then
		local dp = Designs.get(Project.import(z, { format = SavedNames.KEY, text = text1, name = name .. " pages" }, J.decode(text1), shader, bind).did)
		if dp.doc.pages == nil then
			Pages.ensure(dp.doc) -- a one-page file gets its pages when a second one is added
		end
		do
			count.page_docs += 1
			local first = Pages.list(dp.doc)[1]
			local renamed = first.name .. " (renamed)"
			Pages.rename(dp.doc, first.id, renamed)
			local added = Pages.add(dp.doc, "Added by 26")
			local moved_id = nil
			for i = #dp.doc.children, 1, -1 do
				local r = dp.doc.children[i]
				if type(r) == "table" and type(r.id) == "string" and r.linked == nil and #Pages.roots_of(dp.doc, first.id) > 1 and Pages.page_of(dp.doc, r.id) == first.id then
					moved_id = r.id
					break
				end
			end
			if moved_id then
				Pages.assign(dp.doc, { moved_id }, added.id)
			end
			dp.version = 1
			local rp = Project.export(z, dp, false, packed)
			local po = J.decode(rp.text)
			local pages_out = {}
			for _, c in po.children do
				if type(c) == "table" and c.type == "page" then
					table.insert(pages_out, c)
				end
			end
			local p1 = pages_out[1]
			local plast = pages_out[#pages_out]
			local in_added = moved_id == nil
			for _, c in (plast and plast.children or {}) do
				in_added = in_added or c.id == moved_id
			end
			local probe_kept = true
			for _, pr in probes do
				if pr.page and p1 and pr.at == first.id then
					probe_kept = p1[pr.key] == "kept"
				end
			end
			local rep = rp.check.report
			local ok = p1 ~= nil and p1.name == renamed and plast.name == "Added by 26" and in_added and probe_kept
				and rep.status == "edited" and #rep.losses == 0 and rp.check.blocking == rp.check.summary.error
			check(ok, name .. `: page edits reach the design file ({#pages_out} pages, {rep.status}: {table.concat(rep.lines, "; ")})`)
			if ok then
				count.page_ok += 1
			end
			local back = Designs.get(Project.import(z, { format = SavedNames.KEY, text = rp.text, name = name .. " pages back" }, J.decode(rp.text), shader, bind).did)
			local names_a, names_b = {}, {}
			for _, pg in Pages.list(dp.doc) do
				table.insert(names_a, pg.name)
			end
			for _, pg in Pages.list(back.doc) do
				table.insert(names_b, pg.name)
			end
			local same = table.concat(names_a, "|") == table.concat(names_b, "|")
				and (moved_id == nil or Pages.page_of(back.doc, moved_id) == Pages.list(back.doc)[#names_b].id)
			check(same, name .. ": reopened, the pages and the moved root agree (" .. table.concat(names_b, "|") .. ")")
			if same then
				count.page_reopen += 1
			end
		end
	end
	check(Deps.sha256(text1) == hash1, name .. ": the imported text is untouched")
end

print(string.format("  documents %d (classic %d, node lists %d)", count.docs, count.passthrough_expected, count.clean_expected))
print(string.format("  byte passthrough (untouched)  %d/%d", count.passthrough_bytes, count.passthrough_expected))
print(string.format("  clean rebuild (node lists)    %d/%d", count.clean_rebuild, count.clean_expected))
print(string.format("  rebuild path: edit survives   %d/%d, unrelated unchanged %d/%d, report agrees %d/%d, no drift %d/%d",
	count.edits_survived, count.docs, count.unrelated_clean, count.docs, count.report_agrees, count.docs, count.drift_free, count.docs))
print(string.format("  reopened: own bytes %d/%d, second rebuild stable %d/%d", count.second_passthrough, count.docs, count.stable_rebuild, count.docs))
print(string.format("  structure: nodes %d/%d, refs %d/%d, pages %d/%d", count.structure_ok, count.structure_nodes, count.refs_ok, count.refs, count.pages_ok, count.docs))
print(string.format("  unknown metadata %d/%d, companions %d/%d, manifests %d/%d", count.probes_ok, count.probes, count.companions_ok, count.companions, count.manifests_ok, count.docs))
print(string.format("  overwrite guard: edit blocks only for dependencies %d/%d, lossy rebuild refused %d/%d",
	count.guard_clean, count.docs, count.guard_lossy, count.docs))
print(if has_rules then string.format("  lane 03 save gate agrees %d/%d", count.gate03, count.docs) else "  lane 03 save gate: not applied in this run")
if has_pages then
	print(string.format("  pages (lane 02): edits exported %d/%d, reopened %d/%d", count.page_ok, count.page_docs, count.page_reopen, count.page_docs))
else
	print("  pages (lane 02): not applied in this run")
end
print(`corpus_diff: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
