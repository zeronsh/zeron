--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Restricted font bytes never leave the Lab (audit 150/151, lanes 09 + 03):
-- lane 03's fixture, an installable "Synthetic Sans" and an OS/2 fsType 2
-- "Locked Serif", as a design project's own font files. On every save (project
-- ZIP and design file) and after reopening, the restricted bytes are absent from the
-- copy's files, its manifest and its text, also with forged `bundle = true`
-- metadata, with no metadata at all, and when a writer still adds them; the
-- installable font is still included, the copy and the design keep the
-- restricted font's local reference, and the reason is visible in the check.
-- Skipped without lane 09's embedding decision or without fontTools.
local okT, TypeFonts = pcall(function() return require("./engine/type_fonts") end)
local FX = require("./fixtures/font_synth")
if not okT or type(TypeFonts) ~= "table" or type(TypeFonts.embeddable) ~= "function" or FX == nil then
	print("font zip: skipped (" .. (if FX == nil then "no fontTools fixture" else "no lane 09 embedding decision") .. ")")
	return
end
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Check = require("./engine/design_file_check")
local Deps = require("./engine/design_file_deps")
local Text = require("./engine/text")
local J = require("./engine/json")
local okR, Rules = pcall(function() return require("./engine/file_rules") end)
local Fn = require("./file_check_fonts")
local FLAT = TypeFonts.FLAT_FONTS == true -- lane 09's writer mode (run.sh FILE_CHECK_FLAT_FONTS)
local z = { json = { encode = J.encode, decode = J.decode } }
Text.use(function(s: string, o: any)
	return #s * o.size * 0.55, o.line_height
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
local function bind(d: any)
	return Images.links(d.did)
end
local function shader(name: string)
	return "still:" .. name
end
local function dep(c: any, key: string): any
	for _, e in c.deps do
		if e.key == key then
			return e
		end
	end
	return nil
end
local function asset(r: any, name: string): any
	for _, a in r.assets or {} do
		if a.name == name then
			return a
		end
	end
	return nil
end

TypeFonts.init({ load_font = function() return true end, db = {
	exec = function(q: string, a: any)
		return { await = function()
			return Designs.sql.exec(q, a)
		end }
	end,
	query = function(q: string, a: any)
		return { await = function()
			return Designs.sql.query(q, a)
		end }
	end,
} }, { hash = Deps.sha256 })

local function scenario(form: string)
	local OK_URL, LOCK_URL = "fonts/Synth.ttf", "fonts/Locked.ttf"
	local grouped = {
		{ name = FX.family, styles = { { url = OK_URL, weight = 400 } } },
		{ name = FX.restricted_family, styles = { { url = LOCK_URL, weight = 400 } } },
	}
	local projdoc = {
		version = "2.6",
		fonts = if form == "flat" then Fn.flat(grouped) else grouped,
		children = { { type = "frame", id = "f", width = 300, height = 120, children = {
			{ type = "text", id = "a", content = "AAA", fontFamily = FX.family },
			{ type = "text", id = "b", y = 40, content = "AAA", fontFamily = FX.restricted_family },
		} } },
	}
	local ptext = J.encode(projdoc)
	local local_files = { { url = OK_URL, data = FX.ttf }, { url = LOCK_URL, data = FX.restricted_ttf } }
	local d = Designs.get(Project.import(z, { format = SavedNames.KEY, text = ptext, name = "Restricted fonts", assets = local_files },
		J.decode(ptext), shader, bind).did)
	local k_ok, k_lock = TypeFonts.links(d.did)[OK_URL], TypeFonts.links(d.did)[LOCK_URL]
	check(type(k_ok) == "string" and type(k_lock) == "string", "both project font files are linked on import (local references)")
	local why_lock, allowed_lock = TypeFonts.embeddable(k_lock)
	check(allowed_lock == false and type(why_lock) == "string", "lane 09 reads fsType 2 as not embeddable: " .. tostring(why_lock))
	check(select(2, TypeFonts.embeddable(k_ok)) == true, "and fsType 0 as embeddable")
	local LOCK_SHA = Deps.sha256(FX.restricted_ttf)

	-- Every place restricted bytes could ride along in a copy.
	local function leaks(r: any): { string }
		local out = {}
		if string.find(r.text, FX.restricted_ttf, 1, true) then
			table.insert(out, "document text")
		end
		for _, a in r.assets or {} do
			if a.name == LOCK_URL then
				table.insert(out, "file " .. a.name)
			end
			if a.font == k_lock then
				table.insert(out, "store key " .. tostring(a.name))
			end
			if a.base64 == FX.restricted_ttf then
				table.insert(out, "bytes " .. tostring(a.name))
			end
			if type(a.text) == "string" and string.find(a.text, FX.restricted_ttf, 1, true) then
				table.insert(out, "text of " .. tostring(a.name))
			end
		end
		local m = asset(r, "zeron-dependencies.json")
		if m then
			for _, f in J.decode(m.text).files or {} do
				if f.path == LOCK_URL or f.font == k_lock or f.sha256_base64 == LOCK_SHA then
					table.insert(out, "manifest " .. tostring(f.path))
				end
			end
		end
		return out
	end

	local version = 0
	local function save(label: string, design: any, archive: boolean, k_valid: string?): any
		version += 1
		design.doc.children[1].x = version -- an edit: the rebuild path
		design.version = version
		local r = Project.export(z, design, archive, nil)
		local kind = if archive then "ZIP" else SavedNames.EXT
		local tag = `{form} input, {label} {kind}`
		local l = leaks(r)
		check(#l == 0, `{tag}: no restricted bytes in the copy ({table.concat(l, ", ")})`)
		local out = J.decode(r.text)
		check(Fn.in_mode(out.fonts, FLAT), `{tag}: the copy's fonts are {if FLAT then "flat (version 2.0.2)" else "grouped"}: {Fn.form(out.fonts)}`)
		local ref = Fn.url(out.fonts, FX.restricted_family)
		check(ref == LOCK_URL, `{tag}: the copy keeps the restricted font's reference: {tostring(ref)}`)
		local e = dep(r.check, "font-file:" .. LOCK_URL)
		if k_valid then
			check(e and e.status == "restricted" and type(e.reason) == "string" and e.reason ~= "" and e.severity == "error",
				`{tag}: the check says why the font is left out: {e and e.status} {e and tostring(e.reason)}`)
			check(e and string.find(Deps.describe(e), e.reason or "\0", 1, true) ~= nil, `{tag}: the line shown names the reason`)
			local warned = false
			for _, w in r.warnings or {} do
				warned = warned or string.find(w, "restricts embedding", 1, true) ~= nil
			end
			check(warned, `{tag}: the export warns that a licence restricts embedding`)
		else
			check(e and e.status == "missing" and e.severity == "error", `{tag}: without its bytes the font is reported missing: {e and e.status}`)
		end
		check(r.check.blocking >= 1 and not Check.allows(r.check), `{tag}: the save waits for the person`)
		if okR then
			local g = Rules.check_gate(r.check)
			local named = false
			for _, i in (g and g.issues or {}) do
				named = named or string.find(i, LOCK_URL, 1, true) ~= nil
			end
			check(g ~= nil and named, `{tag}: lane 03's save gate names the font file`)
		end
		if archive then
			local a = asset(r, OK_URL)
			local bytes = a and (a.base64 or (TypeFonts.get(a.font or "") or {}).base64)
			check(bytes == FX.ttf, `{tag}: the installable font is still included`)
			check(dep(r.check, "font-file:" .. OK_URL).severity == "ok", `{tag}: and not reported`)
		end
		-- the design itself keeps its local reference
		check(TypeFonts.links(design.did)[LOCK_URL] == k_valid, `{tag}: the design's link to the local file is unchanged`)
		return r
	end

	local function styles(design: any, f: (any) -> ())
		for _, fam in design.doc.fonts do
			for _, st in fam.styles do
				f(st)
			end
		end
	end

	local zip1 = save("as imported", d, true, k_lock)
	local design_file1 = save("as imported", d, false, k_lock)

	-- a re-link with the same version and link count is not served from the cache
	do
		local before = Project.export(z, d, true, nil)
		TypeFonts.link(d.did, LOCK_URL, k_ok)
		local after = Project.export(z, d, true, nil) -- d.version unchanged
		local a = asset(after, LOCK_URL)
		check(asset(before, LOCK_URL) == nil and a ~= nil and (a.base64 == FX.ttf or a.font == k_ok),
			"re-linked to an installable face at the same version: the export sees the new link, not a cached one")
		TypeFonts.link(d.did, LOCK_URL, k_lock)
		local back = Project.export(z, d, true, nil)
		check(asset(back, LOCK_URL) == nil and #leaks(back) == 0, "linked back to the restricted face: left out again, no cached copy")
	end

	-- forged metadata: the document claims the restricted face may be bundled
	styles(d, function(st)
		st.bundle, st.embedding, st.license = true, "Installable", "OFL-1.1"
	end)
	save("forged bundle=true", d, true, k_lock)
	save("forged bundle=true", d, false, k_lock)

	-- no metadata at all
	styles(d, function(st)
		st.bundle, st.embedding, st.license, st.license_url, st.key = nil, nil, nil, nil, nil
	end)
	save("absent metadata", d, true, k_lock)

	-- a writer that still adds the restricted face: the check takes it out
	do
		local real = TypeFonts.export_design_file
		TypeFonts.export_design_file = function(dd, data, archive, files, seen, warnings)
			local changed = real(dd, data, archive, files, seen, warnings)
			if archive then
				table.insert(files, { name = LOCK_URL, font = k_lock, base64 = FX.restricted_ttf })
				table.insert(files, { name = "fonts/Other-name.ttf", font = k_lock })
			end
			return changed
		end
		local ok, r = pcall(save, "a writer adds it", d, true, k_lock)
		TypeFonts.export_design_file = real
		check(ok, "the forced writer case ran: " .. tostring(r))
		if ok then
			local said = false
			for _, w in r.warnings or {} do
				said = said or string.find(w, "restricted font files left out", 1, true) ~= nil
			end
			check(said, "a writer's restricted files are taken out, with a warning")
		end
	end

	-- reopen the ZIP from its own files: the restricted face never arrived
	do
		local back = {}
		for _, a in zip1.assets do
			local data = a.base64 or (a.font and (TypeFonts.get(a.font) or {}).base64)
			if type(data) == "string" and a.name:match("^fonts/") then
				table.insert(back, { url = a.name, data = data })
			end
		end
		local rz = Designs.get(Project.import(z, { format = SavedNames.KEY, text = zip1.text, name = "From the ZIP", assets = back },
			J.decode(zip1.text), shader, bind).did)
		check(TypeFonts.links(rz.did)[LOCK_URL] == nil and TypeFonts.links(rz.did)[OK_URL] == k_ok,
			"reopened from the ZIP: the installable font is linked, the restricted one has no bytes")
		save("reopened ZIP", rz, true, nil)
		save("reopened ZIP", rz, false, nil)
	end

	-- reopen the design file from its folder, where the local font files still are
	do
		local rp = Designs.get(Project.import(z, { format = SavedNames.KEY, text = design_file1.text, name = "From the folder", assets = local_files },
			J.decode(design_file1.text), shader, bind).did)
		check(TypeFonts.links(rp.did)[LOCK_URL] == k_lock, "reopened beside its files: the local reference links the same face")
		save("reopened design file", rp, true, k_lock)
		save("reopened design file", rp, false, k_lock)
	end
end
scenario("grouped") -- as earlier Lab builds wrote design file fonts
scenario("flat") -- as version 2.0.2 writes them

-- ── version 2.0.2's flat `fonts` (lanes 09 + 26) ─────────────────────────────
-- A file as version 2.0.2 writes it: one entry per face, exact urls, no weight
-- or style (400, upright), an italic 700, a variable face (weight pair and
-- two axes), a restricted face, a missing file, and a url with spaces and
-- brackets. Untouched it goes back byte for byte and its check reads the
-- flat entries; edited, the copy is in the writer's form with every url,
-- default, pair, axis and slant kept; the ZIP reopens to the same fonts; an
-- opt-out holds across a url change; a restricted variable face never
-- travels. (Lane 09's bundle() renames a face whose url has characters
-- outside [%w._-] in every edited copy, a plain design file too:
-- repro_09_url_rename.luau. Here that face is held to a ZIP that carries
-- its own bytes under the url it writes.)
do
	local Fid = require("./engine/design_file_fidelity")
	local U_SYN, U_IT, U_VAR, U_LOCK, U_GONE = "fonts/My_Synth-v2.0.ttf", "fonts/Synth_It.ttf", "fonts/Var.ttf", "fonts/Locked.ttf", "fonts/Gone.ttf"
	local U_ODD = "fonts/Odd Sans (v2).ttf"
	local AXES = { { tag = "wght", start = 100, ["end"] = 900 }, { tag = "wdth", start = 75, ["end"] = 125 } }
	local LOCK_SHA = Deps.sha256(FX.restricted_ttf)
	-- restricted bytes anywhere in a copy, by content (keys differ per design)
	local function leaks(r: any): { string }
		local out = {}
		if string.find(r.text, FX.restricted_ttf, 1, true) then
			table.insert(out, "document text")
		end
		for _, a in r.assets or {} do
			local data = a.base64 or (a.font and (TypeFonts.get(a.font) or {}).base64)
			if data == FX.restricted_ttf or a.name == U_LOCK then
				table.insert(out, "file " .. tostring(a.name))
			end
			if type(a.text) == "string" and string.find(a.text, FX.restricted_ttf, 1, true) then
				table.insert(out, "text of " .. tostring(a.name))
			end
		end
		local m = asset(r, "zeron-dependencies.json")
		for _, f in (m and J.decode(m.text).files) or {} do
			if f.path == U_LOCK or f.sha256_base64 == LOCK_SHA then
				table.insert(out, "manifest " .. tostring(f.path))
			end
		end
		return out
	end
	local flatdoc = {
		version = "2.6",
		fonts = {
			{ name = FX.family, url = U_SYN },
			{ name = FX.family, url = U_IT, style = "italic", weight = 700 },
			{ name = "Var Sans", url = U_VAR, weight = { 100, 900 }, axes = AXES },
			{ name = FX.restricted_family, url = U_LOCK },
			{ name = "Gone Sans", url = U_GONE },
			{ name = "Odd Sans", url = U_ODD },
		},
		children = { { type = "frame", id = "f", width = 300, height = 200, children = {
			{ type = "text", id = "a", content = "AAA", fontFamily = FX.family },
			{ type = "text", id = "b", y = 30, content = "AAA", fontFamily = FX.family, fontWeight = 700, fontStyle = "italic" },
			{ type = "text", id = "c", y = 60, content = "AAA", fontFamily = "Var Sans", fontWeight = 500 },
			{ type = "text", id = "d", y = 90, content = "AAA", fontFamily = FX.restricted_family },
			{ type = "text", id = "e", y = 120, content = "AAA", fontFamily = "Gone Sans" },
			{ type = "text", id = "g", y = 150, content = "AAA", fontFamily = "Odd Sans" },
		} } },
	}
	local ftext = J.encode(flatdoc)
	local ffiles = { { url = U_SYN, data = FX.ttf }, { url = U_IT, data = FX.ttf }, { url = U_VAR, data = FX.mixed_ttf }, { url = U_LOCK, data = FX.restricted_ttf },
		{ url = U_ODD, data = FX.optout_ttf } }
	local fd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = ftext, name = "Flat fonts", assets = ffiles }, J.decode(ftext), shader, bind).did)
	-- the Design's own fonts are grouped, as the format's editor holds them
	local function st_of(fam: string, n: number): any
		for _, f in fd.doc.fonts or {} do
			if f.name == fam then
				return f.styles and f.styles[n]
			end
		end
		return nil
	end
	local s1, s2, sv = st_of(FX.family, 1), st_of(FX.family, 2), st_of("Var Sans", 1)
	check(s1 and s1.url == U_SYN and s1.weight == 400 and s1.italic ~= true, "flat in: no weight or style reads as 400 upright, url exact")
	check(s2 and s2.url == U_IT and s2.weight == 700 and s2.italic == true, "flat in: style italic and weight 700")
	check(sv and sv.url == U_VAR and sv.weight == 100 and Fid.equal(sv.axes, AXES), "flat in: a weight pair gives its first value and the axes are kept")
	check(TypeFonts.links(fd.did)[U_SYN] ~= nil and TypeFonts.links(fd.did)[U_GONE] == nil, "flat in: files link by their exact urls; the missing one does not")

	-- untouched: the original bytes, and a check that reads the flat entries
	local up = Project.export(z, fd, false, nil)
	check(up.text == ftext, "untouched design file: the file goes back byte for byte")
	for _, u in { U_SYN, U_IT, U_VAR, U_LOCK, U_GONE, U_ODD } do
		check(dep(up.check, "font-file:" .. u) ~= nil, `untouched design file: the check names {u}`)
	end
	check((dep(up.check, "font-file:" .. U_GONE) or {}).status == "missing", "untouched design file: the missing file is reported")
	check((dep(up.check, "font-file:" .. U_LOCK) or {}).status == "restricted", "untouched design file: the restricted face says so")
	check((dep(up.check, "font-file:" .. U_SYN) or {}).severity ~= "error", "untouched design file: a linked face is not an error")
	local uz = Project.export(z, fd, true, nil)
	local uzout = J.decode(uz.text)
	check(#leaks(uz) == 0 and asset(uz, U_LOCK) == nil, "untouched ZIP: no restricted bytes")
	for _, u in { U_SYN, U_IT, U_VAR } do
		local a = asset(uz, u)
		local b = a and (a.base64 or (TypeFonts.get(a.font or "") or {}).base64)
		check(b ~= nil and Fn.url(uzout.fonts, (if u == U_VAR then "Var Sans" else FX.family), (if u == U_IT then 2 else 1)) == u,
			`untouched ZIP: {u} travels under its exact url`)
	end
	check((dep(uz.check, "font-file:" .. U_GONE) or {}).status == "missing", "untouched ZIP: the missing file is reported")

	-- the url with spaces and brackets: whatever url the ZIP writes for it,
	-- its own bytes travel under that url
	local function odd_travels(r: any, out: any): boolean
		local w = Fn.url(out.fonts, "Odd Sans")
		local a = w and asset(r, w)
		local b = a and (a.base64 or (TypeFonts.get(a.font or "") or {}).base64)
		return b == FX.optout_ttf
	end
	check(odd_travels(uz, uzout), "untouched ZIP: the face with spaces and brackets in its url carries its own bytes under the url written")
	check(TypeFonts.links(fd.did)[U_ODD] ~= nil, "flat in: a url with spaces and brackets links by its exact text")

	-- edited: the writer's form, every url, default, pair, axis and slant
	fd.doc.children[1].x = 7
	fd.version = 1
	for _, archive in { false, true } do
		local r = Project.export(z, fd, archive, nil)
		local kind = if archive then "ZIP" else SavedNames.EXT
		local out = J.decode(r.text)
		check(Fn.in_mode(out.fonts, FLAT), `edited {kind}: the copy's fonts are {if FLAT then "flat" else "grouped"}: {Fn.form(out.fonts)}`)
		local syn = Fn.family(out.fonts, FX.family)
		local var = Fn.family(out.fonts, "Var Sans")[1]
		check(#syn == 2 and syn[1].url == U_SYN and syn[2].url == U_IT, `edited {kind}: urls exact`)
		if FLAT then
			check(syn[1].raw.weight == nil and syn[1].raw.style == nil, `edited {kind}: 400 upright is left out, as the reference editor writes it`)
			check(syn[2].raw.style == "italic" and syn[2].raw.weight == 700, `edited {kind}: italic 700`)
			check(var and type(var.raw.weight) == "table" and var.raw.weight[1] == 100 and var.raw.weight[2] == 900 and Fid.equal(var.raw.axes, AXES),
				`edited {kind}: the variable face keeps [100, 900] and both axes`)
		else
			check(syn[1].weight == 400 and syn[1].italic == false and syn[2].weight == 700 and syn[2].italic == true, `edited {kind}: weights and slant`)
			check(var and var.weight == 100 and Fid.equal(var.axes, AXES), `edited {kind}: the variable face keeps its weight and axes`)
		end
		check(#leaks(r) == 0, `edited {kind}: no restricted bytes`)
		check((dep(r.check, "font-file:" .. U_GONE) or {}).status == "missing" and Fn.url(out.fonts, "Gone Sans") == U_GONE,
			`edited {kind}: the missing file keeps its reference and is reported`)
		check((dep(r.check, "font-file:" .. U_LOCK) or {}).status == "restricted", `edited {kind}: the restricted face says why it stays out`)
		if archive then
			check((dep(r.check, "font-file:" .. U_VAR) or {}).severity == "ok" and asset(r, U_VAR) ~= nil, "edited ZIP: the variable face goes with it")
			check(odd_travels(r, out), "edited ZIP: the face with spaces and brackets carries its own bytes under the url written")
			-- reopen from the ZIP's own files: the same fonts again
			local back = {}
			for _, a in r.assets do
				local data = a.base64 or (a.font and (TypeFonts.get(a.font) or {}).base64)
				if type(data) == "string" and a.name:match("^fonts/") then
					table.insert(back, { url = a.name, data = data })
				end
			end
			local rz = Designs.get(Project.import(z, { format = SavedNames.KEY, text = r.text, name = "Flat fonts again", assets = back }, J.decode(r.text), shader, bind).did)
			rz.doc.children[1].x = 8
			rz.version = 1
			local r2 = Project.export(z, rz, true, nil)
			check(Fid.equal(J.decode(r2.text).fonts, out.fonts), "reopened from the ZIP and saved again: the same fonts")
			check(#leaks(r2) == 0 and (dep(r2.check, "font-file:" .. U_LOCK) or {}).status == "missing",
				"reopened from the ZIP: the restricted face never arrived, and is reported missing")
		end
	end

	-- an opt-out across a url change: a store url (font:<key>) is written as
	-- fonts/<key>.ttf; reopened beside that file the style still opts out
	local k_syn = TypeFonts.links(fd.did)[U_SYN]
	table.insert(fd.doc.fonts, { name = "Store Opt", styles = { { url = "font:" .. k_syn, weight = 400, bundle = false } } })
	fd.version = 2
	local op = Project.export(z, fd, false, nil)
	local oout = J.decode(op.text)
	local mapped = Fn.url(oout.fonts, "Store Opt")
	local listed = false
	for _, e in (oout.zeron and oout.zeron.typeFontOptOut) or {} do
		listed = listed or e.url == mapped
	end
	check(type(mapped) == "string" and mapped ~= "font:" .. k_syn and listed, `opt-out: written under its new url {tostring(mapped)} and listed so`)
	local of = table.clone(ffiles)
	table.insert(of, { url = mapped, data = FX.ttf })
	local od = Designs.get(Project.import(z, { format = SavedNames.KEY, text = op.text, name = "Opt-out moved", assets = of }, J.decode(op.text), shader, bind).did)
	local ost = nil
	for _, f in od.doc.fonts or {} do
		if f.name == "Store Opt" then
			ost = f.styles[1]
		end
	end
	check(ost and ost.url == mapped and ost.bundle == false, "opt-out: reopened at the new url, the style still opts out")
	od.doc.children[1].x = 9
	od.version = 1
	local oz = Project.export(z, od, true, nil)
	local oe = dep(oz.check, "font-file:" .. mapped)
	check(asset(oz, mapped) == nil and oe and oe.status == "excluded", `opt-out: its ZIP leaves the face out by choice ({oe and oe.status})`)

	-- a restricted variable face: its pair and axes never widen what may travel
	local vdoc = {
		version = "2.6",
		fonts = { { name = FX.restricted_family, url = U_LOCK, weight = { 100, 900 }, axes = { AXES[1] } } },
		children = { { type = "frame", id = "f", width = 100, height = 50, children = {
			{ type = "text", id = "a", content = "AAA", fontFamily = FX.restricted_family, fontWeight = 650 } } } },
	}
	local vtext = J.encode(vdoc)
	local vfiles = { { url = U_LOCK, data = FX.restricted_ttf } }
	local vd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = vtext, name = "Restricted variable", assets = vfiles }, J.decode(vtext), shader, bind).did)
	for round = 1, 2 do
		vd.doc.children[1].x = round
		vd.version = round
		for _, archive in { true, false } do
			local r = Project.export(z, vd, archive, nil)
			local kind = if archive then "ZIP" else SavedNames.EXT
			local e = dep(r.check, "font-file:" .. U_LOCK)
			check(#leaks(r) == 0 and asset(r, U_LOCK) == nil and e and e.status == "restricted",
				`restricted variable face, round {round} {kind}: never travels ({e and e.status})`)
			if not archive then
				-- reopen the copy beside the file and go again
				vd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = r.text, name = "Restricted variable again", assets = vfiles },
					J.decode(r.text), shader, bind).did)
			end
		end
	end
end

-- ── The face limit (design_file_deps.font_faces, FONTS_MAX = lane 09's FILE_FONTS) ──
-- Faces count across both forms and every family's styles. Exactly the
-- limit is complete; anything left after it (an entry or a style) makes the
-- scan incomplete: the check then holds the copy back with a "not checked"
-- dependency, and the fallback bundler rewrites no path and adds no file.
do
	local MAX = Deps.FONTS_MAX
	check(MAX == 4096 and (TypeFonts.FILE_FONTS == nil or TypeFonts.FILE_FONTS == MAX),
		`limit: 4096 faces, as lane 09 reads a {SavedNames.EXT} (design_file_deps {MAX}, lane 09 {tostring(TypeFonts.FILE_FONTS)})`)
	local function flat(n: number, tag: string): { any }
		local t = {}
		for i = 1, n do
			t[i] = { name = "F", url = `fonts/{tag}{i}.ttf` }
		end
		return t
	end
	local function family(n: number, tag: string): any
		local st = {}
		for i = 1, n do
			st[i] = { url = `fonts/{tag}{i}.ttf`, weight = 400 }
		end
		return { name = "G" .. tag, styles = st }
	end
	local function join(...): { any }
		local out = {}
		for _, part in { ... } do
			for _, e in part do
				table.insert(out, e)
			end
		end
		return out
	end
	-- slots that are not faces: malformed entries or styles, empty urls
	local JUNK = { "x", 7, {}, { name = 1 }, { name = "E", url = "" }, { name = "E", url = 3 } }
	local function malformed(n: number): { any }
		local t = {}
		for i = 1, n do
			t[i] = JUNK[(i - 1) % #JUNK + 1]
		end
		return t
	end
	local function empty_families(n: number): { any }
		local t = {}
		for i = 1, n do
			t[i] = { name = `Empty{i}`, styles = {} }
		end
		return t
	end
	local SJUNK = { "y", 8, {}, { url = "" }, { url = 5 }, { weight = 400 } }
	local function bad_styles(n: number, valid_last: boolean?): any
		local st = {}
		for i = 1, n do
			st[i] = SJUNK[(i - 1) % #SJUNK + 1]
		end
		if valid_last then
			st[n] = { url = "fonts/valid-style.ttf", weight = 400 }
		end
		return { name = "Bad", styles = st }
	end
	local VALID = { name = "V", url = "fonts/valid.ttf" }
	local holes = {}
	holes[1] = { name = "H", url = "fonts/h1.ttf" }
	holes[3] = { name = "H", url = "fonts/h3.ttf" }
	local cases = {
		-- faces
		{ "flat, exactly the limit", flat(MAX, "a"), MAX, true, nil },
		{ "flat, one over", flat(MAX + 1, "a"), MAX, false, "entries" },
		{ "grouped, one family of exactly the limit", { family(MAX, "b") }, MAX, true, nil },
		{ "grouped, one family one over", { family(MAX + 1, "b") }, MAX, false, "styles" },
		{ "grouped, one family of 100000 styles", { family(100000, "b") }, MAX, false, "styles" },
		{ "grouped, two families meeting the limit", { family(2048, "c"), family(2048, "d") }, MAX, true, nil },
		{ "mixed, exactly the limit", join(flat(2000, "e"), { family(MAX - 2000, "f") }), MAX, true, nil },
		{ "mixed, a family one face over", join(flat(2000, "e"), { family(MAX - 1999, "f") }), MAX, false, "faces" },
		{ "mixed, a flat face after a full family", join({ family(MAX, "g") }, flat(1, "h")), MAX, false, "faces" },
		{ "mixed, an empty family after a full family", join({ family(MAX, "g") }, empty_families(1)), MAX, false, "faces" },
		-- entry slots, malformed and empty included
		{ "exactly the limit of malformed entries", malformed(MAX), 0, true, nil },
		{ "malformed entries one over", malformed(MAX + 1), 0, false, "entries" },
		{ "100000 malformed entries", malformed(100000), 0, false, "entries" },
		{ "malformed entries, a valid face in the last slot", join(malformed(MAX - 1), { VALID }), 1, true, nil },
		{ "malformed entries to the limit, then a valid face", join(malformed(MAX), { VALID }), 0, false, "entries" },
		{ "exactly the limit of families with empty styles", empty_families(MAX), 0, true, nil },
		{ "families with empty styles one over", empty_families(MAX + 1), 0, false, "entries" },
		{ "empty families, a valid face in the last slot", join(empty_families(MAX - 1), { VALID }), 1, true, nil },
		{ "empty families to the limit, then a valid face", join(empty_families(MAX), { VALID }), 0, false, "entries" },
		{ "flat faces to the limit, then a malformed entry", join(flat(MAX, "j"), { {} }), MAX, false, "entries" },
		-- style slots across families, malformed and empty included
		{ "exactly the limit of malformed styles", { bad_styles(MAX) }, 0, true, nil },
		{ "malformed styles one over", { bad_styles(MAX + 1) }, 0, false, "styles" },
		{ "100000 malformed styles", { bad_styles(100000) }, 0, false, "styles" },
		{ "malformed styles, a valid style in the last slot", { bad_styles(MAX, true) }, 1, true, nil },
		{ "malformed styles to the limit, then a valid style", { bad_styles(MAX + 1, true) }, 0, false, "styles" },
		{ "malformed styles to the limit, then a family with a valid style", { bad_styles(MAX), family(1, "p") }, 0, false, "styles" },
		{ "malformed styles to the limit, then a valid flat face", { bad_styles(MAX), VALID }, 1, true, nil },
		{ "two families' malformed styles meeting the limit", { bad_styles(2048), bad_styles(2048) }, 0, true, nil },
		{ "two families' malformed styles one over", { bad_styles(2048), bad_styles(2049) }, 0, false, "styles" },
		-- shape
		{ "an empty list", {}, 0, true, nil },
		{ "a hole left by a null", holes, 2, true, nil },
		{ "fonts that are not a list", { a = { name = "N", url = "fonts/n.ttf" } }, 0, false, "shape" },
		{ "styles that are not a list", { { name = "S", styles = { a = { url = "fonts/s.ttf" } } } }, 0, false, "shape" },
	}
	for _, c in cases do
		local faces, complete, why = Deps.font_faces(c[2])
		check(#faces == c[3] and complete == c[4] and why == c[5],
			`limit, {c[1]}: {#faces} faces, complete {tostring(complete)}, {tostring(why)} (wanted {c[3]}, {tostring(c[4])}, {tostring(c[5])})`)
	end

	-- the check: every face up to the limit, then one "not checked" error
	local function font_deps(list: any, all_files: boolean): (any, any, number)
		local items = Deps.scan({ version = "2.6", fonts = list, children = {} })
		local files = {}
		for _, f in Deps.font_faces(list) do
			files[f.url] = all_files
		end
		Deps.classify(items, { font_files = files, archive = true })
		local cut, n = nil, 0
		for _, e in items do
			if e.kind == "font-file" then
				if e.ref == Deps.FONTS_CUT then
					cut = e
				else
					n += 1
				end
			end
		end
		return cut, Deps.summary(items), n
	end
	for _, c in {
		{ "flat", flat(MAX, "k"), flat(MAX + 1, "k"), MAX, "entries" },
		{ "grouped", { family(MAX, "l") }, { family(MAX + 1, "l") }, MAX, "styles" },
		{ "mixed", join(flat(96, "m"), { family(4000, "n") }), join(flat(96, "m"), { family(4001, "n") }), MAX, "faces" },
		{ "malformed entries", join(malformed(MAX - 1), { VALID }), join(malformed(MAX), { VALID }), 1, "entries" },
		{ "malformed styles", { bad_styles(MAX, true) }, { bad_styles(MAX + 1, true) }, 1, "styles" },
	} do
		local cut, s, n = font_deps(c[2], true)
		check(cut == nil and n == c[4] and s.error == 0, `limit, check of {c[1]} at exactly the limit: {n} font files, all bundled, nothing held back ({s.error} errors)`)
		cut, s, n = font_deps(c[3], true)
		local read = if c[4] == MAX then MAX else 0
		check(cut ~= nil and n == read and cut.status == "incomplete" and cut.severity == "error" and table.find(s.blocking, cut.key) ~= nil,
			`limit, check of {c[1]} one over: {n} faces read, then "not checked" holds the copy back ({cut and cut.status})`)
		local line = cut and Deps.describe(cut) or ""
		check(cut ~= nil and cut.incomplete == c[5] and string.find(line, "not checked", 1, true) ~= nil
			and string.find(line, Deps.FONTS_CUT_WHY[c[5]], 1, true) ~= nil,
			`limit, check of {c[1]} one over: the line names the {c[5]} limit: {line}`)
	end
	local cut = font_deps({ family(100000, "o") }, true)
	check(cut ~= nil and cut.incomplete == "styles", `limit, 100000 styles in one family: "not checked" for the style limit ({cut and cut.incomplete})`)
	cut = font_deps(join(malformed(100000), { VALID }), true)
	check(cut ~= nil and cut.incomplete == "entries", `limit, 100000 malformed entries and a valid face: "not checked" for the entry limit ({cut and cut.incomplete})`)

	-- after 4096 faces some slots remain unread, but they need not name any more faces: a full
	-- family followed only by an empty one still stops the scan and holds the copy back, and the
	-- line says the rest was not read without claiming it names more faces
	local trailing = join({ family(MAX, "t") }, empty_families(1))
	local tf, tcomplete, twhy = Deps.font_faces(trailing)
	check(#tf == MAX and tcomplete == false and twhy == "faces",
		`limit, a trailing empty family after 4096 faces: incomplete ({#tf} faces, complete {tostring(tcomplete)}, {tostring(twhy)})`)
	local tcut = font_deps(trailing, true)
	local tline = tcut and Deps.describe(tcut) or ""
	check(tcut ~= nil and tcut.status == "incomplete" and tcut.severity == "error" and string.find(tline, "not checked", 1, true) ~= nil,
		`limit, a trailing empty family after 4096 faces: "not checked" still holds the copy back ({tcut and tcut.status})`)
	check(string.find(tline, "was not read", 1, true) ~= nil and string.find(tline, "names more", 1, true) == nil
		and string.find(Deps.FONTS_CUT_WHY.faces, "names more", 1, true) == nil,
		`limit, a trailing empty family after 4096 faces: the line says the rest was not read, not that it names more faces: {tline}`)
	-- (control: a real face after the full family gets the same, still true, line)
	local fcut = font_deps(join({ family(MAX, "t") }, flat(1, "u")), true)
	check(fcut ~= nil and fcut.incomplete == "faces" and Deps.describe(fcut) == tline,
		`limit, one more face after 4096 faces: the same "faces" line ({fcut and fcut.incomplete})`)

	-- the fallback bundler (no lane 09 export_design_file): one stored file for the
	-- first face, whose url a copy can't keep (../); the rest have none
	local saved_export, saved_bundle = TypeFonts.export_design_file, TypeFonts.bundle
	local BIG = "fonts/big-sans-400.ttf"
	TypeFonts.export_design_file = nil
	TypeFonts.bundle = function()
		return { { path = BIG, key = "big", base64 = FX.ttf, family = "Big Sans", weight = 400, italic = false } }, {}
	end
	local function big(n: number): any
		local ltext = J.encode({ version = "2.6", children = { { type = "frame", id = "f", width = 50, height = 50, children = {
			{ type = "text", id = "t", content = "AAA", fontFamily = "Big Sans" } } } } })
		local bd = Designs.get(Project.import(z, { format = SavedNames.KEY, text = ltext, name = `Big {n}`, assets = {} }, J.decode(ltext), shader, bind).did)
		local st = { { url = "../up/Big.ttf", weight = 400 } }
		for i = 2, n do
			st[i] = { url = `fonts/none{i}.ttf`, weight = 500 }
		end
		bd.doc.fonts = { { name = "Big Sans", styles = st } }
		bd.doc.children[1].x = 1
		bd.version = 1
		local r = Project.export(z, bd, true, nil)
		local out = J.decode(r.text)
		local first = Fn.faces(out.fonts)[1]
		local cutdep = dep(r.check, "font-file:" .. tostring(Deps.FONTS_CUT))
		return #Fn.faces(out.fonts), first and first.url, asset(r, BIG) ~= nil, cutdep
	end
	local okb, n1, url1, has1, cut1 = pcall(big, MAX)
	check(okb and n1 == MAX and url1 == BIG and has1 and cut1 == nil,
		`limit, fallback bundler at exactly the limit: the face's url is rewritten to its file and the file added ({tostring(n1)} faces, {tostring(url1)}, file {tostring(has1)})`)
	local okc, n2, url2, has2, cut2 = pcall(big, MAX + 1)
	check(okc and n2 == MAX + 1 and url2 == "../up/Big.ttf" and not has2 and cut2 ~= nil and cut2.severity == "error",
		`limit, fallback bundler one over: no url rewritten, no file added, the copy held back ({tostring(n2)} faces, {tostring(url2)}, file {tostring(has2)}, {cut2 and cut2.status})`)
	TypeFonts.export_design_file, TypeFonts.bundle = saved_export, saved_bundle
end

print(`font zip: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
