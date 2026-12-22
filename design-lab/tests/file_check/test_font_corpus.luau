--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Font corpus for editable copies (lanes 09 + 03 + 26): a project ZIP, a design file,
-- and the loose companions lane 03's "Save with assets" writes beside a copy
-- (the design file export's files plus TypeFonts.bundle, as file_link builds them).
-- One project holds an installable face, a restricted one (fsType 2), two
-- faces of one family of which one is restricted, an installable face the
-- style explicitly opts out of, the restricted face again under another name
-- and family, and a style whose file is gone. Scenarios: as imported; a
-- `font:<key>` store url to the restricted face; forged and stale `key`
-- metadata; files re-linked to other faces; a link to a face no longer
-- stored; and reopening from the ZIP, from the loose folder, and from the
-- original folder. Everywhere: restricted bytes never leave by any path
-- (file name, store key, inline bytes, text, manifest, loose companion),
-- nothing is written empty, every reference survives, installable faces are
-- included, and each face left out says why.
local okT, TF = pcall(function() return require("./engine/type_fonts") end)
local FX = require("./fixtures/font_synth")
if not okT or type(TF) ~= "table" or type(TF.embeddable) ~= "function" or type(TF.get) ~= "function" or FX == nil or FX.mixed_ttf == nil then
	print("font corpus: skipped (" .. (if FX == nil then "no fontTools fixture" else "no lane 09 stored faces") .. ")")
	return
end
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Deps = require("./engine/design_file_deps")
local Text = require("./engine/text")
local J = require("./engine/json")
local z = { json = { encode = J.encode, decode = J.decode } }
local Fn = require("./file_check_fonts")
local FLAT = TF.FLAT_FONTS == true -- lane 09's writer mode (run.sh FILE_CHECK_FLAT_FONTS)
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
TF.init({ load_font = function() return true end, db = {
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

-- family, weight, url, the file supplied beside the design file (nil: gone), opt-out
local STYLES = {
	{ fam = FX.family, w = 400, url = "fonts/Synth.ttf", data = FX.ttf },
	{ fam = FX.restricted_family, w = 400, url = "fonts/Locked.ttf", data = FX.restricted_ttf },
	{ fam = FX.mixed_family, w = 400, url = "fonts/Mixed-400.ttf", data = FX.mixed_ttf },
	{ fam = FX.mixed_family, w = 700, url = "fonts/Mixed-700.ttf", data = FX.mixed_restricted_ttf },
	{ fam = FX.optout_family, w = 400, url = "fonts/Opt.ttf", data = FX.optout_ttf, opt = true },
	{ fam = "Alias Serif", w = 400, url = "fonts/Alias.ttf", data = FX.restricted_ttf },
	{ fam = "Gone Sans", w = 400, url = "fonts/Gone.ttf" },
}
local RESTRICTED = { [FX.restricted_ttf] = "Locked Serif", [FX.mixed_restricted_ttf] = "Mixed Sans 700" }
local RESTRICTED_KEYS: { [string]: boolean } = {}
local RESTRICTED_SHA = {}
for b, what in RESTRICTED do
	RESTRICTED_SHA[Deps.sha256(b)] = what
end

-- The source design file in either file form: grouped, as earlier Lab builds wrote
-- it (an opt-out as `bundle = false` on the style), or flat, as version 2.0.2
-- writes it (the opt-out in the document's zeron block, as lane 09 writes it).
local function source_doc(form: string): any
	local fonts, by, kids, optout = {}, {}, {}, {}
	for i, s in STYLES do
		if not by[s.fam] then
			by[s.fam] = { name = s.fam, styles = {} }
			table.insert(fonts, by[s.fam])
			table.insert(kids, { type = "text", id = "t" .. i, y = i * 30, content = "AAA", fontFamily = s.fam, fontWeight = s.w })
		end
		table.insert(by[s.fam].styles, { url = s.url, weight = s.w, bundle = if s.opt then false else nil })
		if s.opt then
			table.insert(optout, { url = s.url, weight = s.w, italic = false })
		end
	end
	local doc = { version = "2.6", fonts = fonts, children = { { type = "frame", id = "f", width = 300, height = 300, children = kids } } }
	if form == "flat" then
		doc.fonts = Fn.flat(fonts)
		doc.zeron = { typeFontOptOut = optout }
	end
	return doc
end
local local_files = {}
for _, s in STYLES do
	if s.data then
		table.insert(local_files, { url = s.url, data = s.data })
	end
end

local function open(text: string, name: string, files: { any }): any
	return Designs.get(Project.import(z, { format = SavedNames.KEY, text = text, name = name, assets = files }, J.decode(text), shader, bind).did)
end
local FORM = "grouped" -- the source form of the scenario running
local function fresh(name: string): any
	local t = J.encode(source_doc(FORM))
	return open(t, name, local_files)
end
local function style(design_or_data: any, fam: string, w: number): any
	for _, f in design_or_data.fonts or {} do
		if f.name == fam then
			for _, st in f.styles or {} do
				if (st.weight or 400) == w then
					return st
				end
			end
		end
	end
	return nil
end
-- a face of a copy's `fonts`, either form
local function face(data: any, fam: string, w: number): any
	for _, f in Fn.family(data.fonts, fam) do
		if f.weight == w then
			return f
		end
	end
	return nil
end
local function key_of(d: any, url: string): string?
	return TF.links(d.did)[url]
end

-- restricted bytes in any form a copy could carry
local function leaks(text: string, assets: { any }, restricted_keys: { [string]: boolean }): { string }
	local out = {}
	for b, what in RESTRICTED do
		if string.find(text, b, 1, true) then
			table.insert(out, `text carries {what}`)
		end
	end
	for _, a in assets do
		local bytes = a.base64 or (type(a.font) == "string" and (TF.get(a.font) or {}).base64) or nil
		if a.base64 == "" or (a.base64 == nil and a.text == nil and a.font ~= nil and bytes == nil) then
			table.insert(out, `empty or unreadable file {a.name}`)
		end
		if type(bytes) == "string" and RESTRICTED[bytes] then
			table.insert(out, `{a.name} carries {RESTRICTED[bytes]}`)
		end
		if type(a.font) == "string" and restricted_keys[a.font] then
			table.insert(out, `{a.name} names a restricted store key`)
		end
		if type(a.text) == "string" then
			for b, what in RESTRICTED do
				if string.find(a.text, b, 1, true) then
					table.insert(out, `{a.name} text carries {what}`)
				end
			end
			if a.name == "zeron-dependencies.json" then
				for _, f in J.decode(a.text).files or {} do
					if RESTRICTED_SHA[f.sha256_base64 or ""] or restricted_keys[f.font or ""] then
						table.insert(out, `manifest lists {f.path}`)
					end
				end
			end
		end
	end
	return out
end

-- lane 03's loose companions (file_link file_prepare with assets = true)
local function loose(d: any, r: any): { any }
	local assets, have = {}, {}
	for _, a in r.assets or {} do
		if a.name ~= "zeron-dependencies.json" then
			if type(a.font) == "string" and a.base64 == nil and a.text == nil then
				local f = TF.get(a.font)
				if f and type(f.base64) == "string" and f.base64 ~= "" then
					table.insert(assets, { name = a.name, base64 = f.base64 })
					have[a.name] = true
				end
			else
				table.insert(assets, a)
				have[a.name] = true
			end
		end
	end
	local bundle = TF.bundle(d.did, d.doc)
	for _, f in bundle do
		if not have[f.path] and type(f.base64) == "string" and f.base64 ~= "" then
			have[f.path] = true
			table.insert(assets, { name = f.path, base64 = f.base64, url = f.url })
		end
	end
	return assets
end

local version = 0
-- exp: { [style index] = { "bundled", bytes } | { "withheld" } (licence) | { "excluded" } (opt-out) | { "missing" } }
local function verify(label0: string, d: any, exp: { [number]: any }, extra: any?)
	local label = `{FORM} source, {label0}`
	-- restricted store keys: by the bytes stored under them, wherever linked
	local restricted_keys = {}
	for _, k in TF.links(d.did) do
		local f = TF.get(k)
		if f and RESTRICTED[f.base64] then
			restricted_keys[k] = true
		end
	end
	for k in RESTRICTED_KEYS do
		restricted_keys[k] = true
	end
	for _, archive in { true, false } do
		version += 1
		d.doc.children[1].x = version
		d.version = version
		local r = Project.export(z, d, archive, nil)
		local kind = if archive then "ZIP" else SavedNames.EXT
		local out = J.decode(r.text)
		check(Fn.in_mode(out.fonts, FLAT), `{label} {kind}: the copy's fonts are {if FLAT then "flat (version 2.0.2)" else "grouped"}: {Fn.form(out.fonts)}`)
		local l = leaks(r.text, r.assets or {}, restricted_keys)
		check(#l == 0, `{label} {kind}: nothing restricted escapes ({table.concat(l, "; ")})`)
		local sets = { { kind, r.assets or {} } }
		if not archive then
			local la = loose(d, r)
			local ll = leaks(r.text, la, restricted_keys)
			check(#ll == 0, `{label} loose: nothing restricted escapes beside the copy ({table.concat(ll, "; ")})`)
			table.insert(sets, { "loose", la })
		end
		for i, s in STYLES do
			local e = exp[i]
			local st = face(out, s.fam, s.w)
			check(st ~= nil and type(st.url) == "string", `{label} {kind}: {s.fam} {s.w} keeps its style`)
			if st and e then
				local dep = nil
				for _, x in r.check.deps do
					if x.key == "font-file:" .. st.url then
						dep = x
					end
				end
				if e[1] == "bundled" then
					for _, set in sets do
						if set[1] ~= SavedNames.EXT then
							local got = nil
							for _, a in set[2] do
								if a.name == st.url then
									got = a.base64 or (type(a.font) == "string" and (TF.get(a.font) or {}).base64) or nil
								end
							end
							check(got == e[2], `{label} {set[1]}: {s.fam} {s.w} goes with the copy at {st.url}`)
						end
					end
				else
					check(st.url == (e[3] or s.url), `{label} {kind}: {s.fam} {s.w} keeps its reference {tostring(e[3] or s.url)}, got {st.url}`)
					for _, set in sets do
						for _, a in set[2] do
							check(a.name ~= st.url, `{label} {set[1]}: no file written for {s.fam} {s.w}`)
						end
					end
					if e[1] == "withheld" then
						check(dep and dep.status == "restricted" and type(dep.reason) == "string" and dep.reason ~= "",
							`{label} {kind}: {s.fam} {s.w} says its licence keeps it out ({dep and dep.status} {dep and tostring(dep.reason)})`)
					elseif e[1] == "excluded" then
						-- an explicit opt-out is the person's choice, not a licence
						check(dep and dep.status == "excluded" and dep.severity == "warn" and type(dep.reason) == "string",
							`{label} {kind}: {s.fam} {s.w} says it was left out by choice ({dep and dep.status} {dep and tostring(dep.reason)})`)
						for _, set in sets do
							for _, a in set[2] do
								local b = a.base64 or (type(a.font) == "string" and (TF.get(a.font) or {}).base64) or nil
								check(b ~= s.data, `{label} {set[1]}: the left-out face's bytes are not in {a.name}`)
							end
						end
					else
						check(dep and (dep.status == "missing" or dep.status == "restricted") and dep.severity == "error",
							`{label} {kind}: {s.fam} {s.w} is reported missing ({dep and dep.status})`)
					end
				end
			end
		end
		if extra then
			extra(kind, r, out, restricted_keys)
		end
	end
end

local B = function(bytes)
	return { "bundled", bytes }
end
local W, X, M = { "withheld" }, { "excluded" }, { "missing" }
local AS_IMPORTED = { B(FX.ttf), W, B(FX.mixed_ttf), W, X, W, M }

local function scenario()
	-- as imported
	local d0 = fresh("Corpus")
	check(key_of(d0, "fonts/Alias.ttf") == key_of(d0, "fonts/Locked.ttf"), "the same restricted bytes under another name are one stored face")
	check(key_of(d0, "fonts/Mixed-400.ttf") ~= key_of(d0, "fonts/Mixed-700.ttf"), "two faces of one family are two stored faces")
	check(key_of(d0, "fonts/Gone.ttf") == nil, "a file that is gone is not linked")
	for _, url in { "fonts/Locked.ttf", "fonts/Mixed-700.ttf" } do
		RESTRICTED_KEYS[key_of(d0, url)] = true
	end
	verify("as imported", d0, AS_IMPORTED)

	-- a store url naming the restricted face directly (an indirect path)
	do
		local d = fresh("Corpus store url")
		local k = key_of(d, "fonts/Locked.ttf")
		table.insert(d.doc.fonts, { name = "Store Serif", styles = { { url = "font:" .. k, weight = 400 } } })
		local mapped = TF.design_file_fonts({ { name = "Store Serif", styles = { { url = "font:" .. k, weight = 400 } } } })[1].styles[1].url
		verify("store url", d, AS_IMPORTED, function(kind, r, out)
			local st = face(out, "Store Serif", 400)
			check(st and st.url == mapped, `{FORM} source, store url {kind}: the copy names it as the reference editor does ({tostring(mapped)}), got {st and st.url}`)
			for _, a in r.assets or {} do
				check(a.name ~= mapped, `{FORM} source, store url {kind}: no file written for it`)
			end
		end)
	end

	-- forged and stale `key` metadata: a key wins over the link when it is stored
	do
		local d = fresh("Corpus forged keys")
		local k_ok, k_lock = key_of(d, "fonts/Synth.ttf"), key_of(d, "fonts/Locked.ttf")
		style(d.doc, FX.family, 400).key = k_lock -- the installable style now names the restricted face
		style(d.doc, FX.restricted_family, 400).key = k_ok -- and the restricted style an installable one
		style(d.doc, FX.optout_family, 400).key = "doc-" .. string.rep("0", 64) -- stale: falls back to the link
		verify("forged keys", d, { W, B(FX.ttf), B(FX.mixed_ttf), W, X, W, M })
	end

	-- files re-linked to other faces
	do
		local d = fresh("Corpus relinked")
		TF.link(d.did, "fonts/Synth.ttf", key_of(d, "fonts/Mixed-700.ttf")) -- to the restricted face of another family
		TF.link(d.did, "fonts/Locked.ttf", key_of(d, "fonts/Mixed-400.ttf")) -- to an installable face
		verify("re-linked", d, { W, B(FX.mixed_ttf), B(FX.mixed_ttf), W, X, W, M })
	end

	-- a stale link: the face it names is no longer stored
	do
		local d = fresh("Corpus stale link")
		TF.link(d.did, "fonts/Mixed-400.ttf", "doc-" .. string.rep("f", 64))
		verify("stale link", d, { B(FX.ttf), W, M, W, X, W, M })
	end

	-- reopen: from the ZIP's files, from the loose folder, from the original folder
	do
		version += 1
		d0.doc.children[1].x = version
		d0.version = version
		local zip = Project.export(z, d0, true, nil)
		local zfiles = {}
		for _, a in zip.assets do
			local b = a.base64 or (type(a.font) == "string" and (TF.get(a.font) or {}).base64)
			if type(b) == "string" and a.name:match("^fonts/") then
				table.insert(zfiles, { url = a.name, data = b })
			end
		end
		local dz = open(zip.text, "Corpus from ZIP", zfiles)
		verify("reopened ZIP", dz, { B(FX.ttf), M, B(FX.mixed_ttf), M, M, M, M })

		version += 1
		d0.version = version
		local file_fields = Project.export(z, d0, false, nil)
		local lfiles = {}
		for _, a in loose(d0, file_fields) do
			if type(a.base64) == "string" and a.name:match("^fonts/") then
				table.insert(lfiles, { url = a.name, data = a.base64 })
			end
		end
		local dl = open(file_fields.text, "Corpus from the loose folder", lfiles)
		verify("reopened loose", dl, { B(FX.ttf), M, B(FX.mixed_ttf), M, M, M, M })

		local dorig = open(file_fields.text, "Corpus from its folder", local_files)
		verify("reopened beside its files", dorig, AS_IMPORTED)
	end
end
for _, form in { "grouped", "flat" } do
	FORM = form
	scenario()
end

print(`font corpus: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
