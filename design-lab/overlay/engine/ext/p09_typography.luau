--!nonstrict
-- Lane 09 Typography, service calls (reports/09-contract.md):
--   type_fonts {did}                 families, document fonts, missing fonts
--   type_font_import {files}         font files into the store (no doc change)
--   type_fonts_save {did, fonts}     doc.fonts, one undo step "Custom fonts"
--   type_font_locate {did, url, name, base64}  a missing style's file
--   type_font_replace {did, from, to} one undo step "Replace font"
--   type_font_usage {did}            each text layer's font
-- and the agent tool design_fonts.
local TypeFonts = require("../type_fonts")
local Designs = require("../designs")
local Resolve = require("../resolve")
local Webfonts = require("../webfonts")
local Images = require("../images")

local function fail(code: string, words: string)
	error(code .. ": " .. words, 0)
end

return {
	id = "09-typography",
	install = function(env)
		local zeron, serve, emit, held = env.zeron, env.serve, env.emit, env.held
		local okc, catalog = pcall(function() return require("../font_catalog") end)
		local okm, meta = pcall(function() return require("../type_font_meta") end)
		TypeFonts.init(zeron, {
			hash = Images.key,
			webfonts = Webfonts,
			catalog = if okc then catalog else nil,
			meta = if okm then meta else nil,
		})

		-- Font scope: each Design's custom families draw in its own faces.
		TypeFonts.install(require("../text"), Resolve)
		-- (the store leaves the shared table before webfonts loads that table)
		local start = Webfonts.start
		Webfonts.start = function(...)
			local ok, e = pcall(TypeFonts.schema)
			if not ok then
				print("custom fonts: " .. tostring(e))
			end
			return start(...)
		end
		local get = Webfonts.get
		Webfonts.get = function(key: string): any?
			return get(key) or TypeFonts.get(key)
		end
		-- Which Design a doc table is (relative font urls are located per Design).
		local dget = Designs.get
		Designs.get = function(did: string): any
			local d = dget(did)
			TypeFonts.bind(d)
			return d
		end
		local ddel = Designs.delete
		if type(ddel) == "function" then
			Designs.delete = function(did: string, ...)
				local r = ddel(did, ...)
				pcall(TypeFonts.forget, did)
				return r
			end
		end
		for _, name in { "create", "undo", "redo", "rollback", "commit" } do
			local f = Designs[name]
			if type(f) == "function" then
				Designs[name] = function(a: any, ...)
					local r = f(a, ...)
					TypeFonts.bind(if name == "create" then r else a)
					return r
				end
			end
		end

		local function did_of(args: any): string
			if type(args) ~= "table" or type(args.did) ~= "string" then
				fail("bad_params", "needs a did")
			end
			return args.did
		end
		local function roots(d: any): { any }
			local r = Resolve.new(d.doc, d.view_theme)
			return r:roots(d.doc)
		end
		local function ready(d: any)
			Webfonts.start()
			local fresh = TypeFonts.ensure(d)
			if #fresh > 0 then
				emit("fonts", { families = fresh })
			end
		end
		-- One change to the doc, one undo step; rolled back on error.
		local function change(d: any, label: string, fn: () -> any): any
			local ok, res = pcall(fn)
			if not ok then
				Designs.rollback(d)
				error(res, 0)
			end
			local c = Designs.commit(d, label, "person")
			env.tell_changed(d, c, "person", label)
			return res
		end

		local function overview(d: any): any
			ready(d)
			local rs = roots(d)
			local usage = TypeFonts.usage(d.doc, rs)
			local counts = {}
			for _, u in usage do
				local l = string.lower(u.family)
				counts[l] = (counts[l] or 0) + 1
			end
			local fams = TypeFonts.families(d.doc)
			for _, f in fams do
				f.layers = counts[string.lower(f.family)]
			end
			return {
				did = d.did,
				version = d.version,
				families = fams,
				document = TypeFonts.document(d),
				missing = TypeFonts.missing(d.doc, rs),
				layers = #usage,
			}
		end

		serve("type_fonts", function(args)
			return overview(held(did_of(args)))
		end, true)

		serve("type_font_usage", function(args)
			local d = held(did_of(args))
			ready(d)
			return { usage = TypeFonts.usage(d.doc, roots(d)) }
		end, true)

		serve("type_font_import", function(args)
			Webfonts.start()
			local r = TypeFonts.import(if type(args) == "table" then args.files else nil)
			if #r.entries > 0 then
				local fams = {}
				for _, e in r.entries do
					table.insert(fams, e.family)
				end
				emit("fonts", { families = fams })
			end
			return r
		end)

		serve("type_font_locate", function(args)
			local d = held(did_of(args))
			if type(args.url) ~= "string" or type(args.base64) ~= "string" then
				fail("bad_params", "needs url and base64")
			end
			Webfonts.start()
			local r = TypeFonts.import({ { name = args.name or args.url, base64 = args.base64 } })
			local e = r.entries[1]
			if not e then
				fail("bad_font", (r.errors[1] and r.errors[1].message) or "File is not a valid font")
			end
			TypeFonts.link(d.did, args.url, e.style.key)
			-- A located file whose own family differs from the document's name for
			-- it draws under the document's name (renamed bytes).
			local renamed = false
			for _, fam in (if type(d.doc.fonts) == "table" then d.doc.fonts else {}) do
				for _, st in (if type(fam.styles) == "table" then fam.styles else {}) do
					if st.url == args.url and string.lower(e.family) ~= string.lower(fam.name) then
						renamed = true
					end
				end
			end
			if renamed then
				change(d, "Locate font", function()
					local copy = table.clone(d.doc.fonts)
					for i, fam in copy do
						local f2 = table.clone(fam)
						f2.styles = table.clone(fam.styles or {})
						for j, st in f2.styles do
							if st.url == args.url then
								local c = table.clone(st)
								c.key, c.face = e.style.key, e.family
								c.axes = c.axes or e.style.axes
								f2.styles[j] = c
							end
						end
						copy[i] = f2
					end
					d.doc.fonts = TypeFonts.normalise(d.did, copy)
				end)
			else
				ready(d)
			end
			emit("fonts", { families = { e.family } })
			return overview(d)
		end)

		serve("type_fonts_save", function(args)
			local d = held(did_of(args))
			Webfonts.start()
			local warnings = {}
			change(d, "Custom fonts", function()
				local fonts, w = TypeFonts.normalise(d.did, args.fonts)
				warnings = w
				d.doc.fonts = fonts
			end)
			ready(d)
			emit("fonts", { families = {} })
			local o = overview(d)
			o.warnings = if #warnings > 0 then warnings else nil
			return o
		end)

		serve("type_font_replace", function(args)
			local d = held(did_of(args))
			if type(args.from) ~= "string" or type(args.to) ~= "string" or args.to == "" then
				fail("bad_params", "needs from and to")
			end
			local n = 0
			change(d, "Replace font", function()
				n = TypeFonts.replace(d.doc, args.from, args.to)
			end)
			local o = overview(d)
			o.replaced = n
			return o
		end)

		-- design_fonts: agents list families and missing fonts, or replace one.
		if type(zeron.tool) == "function" then
			zeron.tool({
				name = "design_fonts",
				run = function(args)
					args = if type(args) == "table" then args else {}
					local action = args.action or "list"
					if action == "families" then
						local d = if type(args.did) == "string" then held(args.did) else { did = "", doc = { children = {} } }
						local out = {}
						for _, f in TypeFonts.families(d.doc) do
							if not args.query or string.find(string.lower(f.family), string.lower(tostring(args.query)), 1, true) then
								table.insert(out, { family = f.family, source = f.label, weights = f.weights, variable = f.variable or nil, axes = f.axes, license = f.license })
							end
						end
						return { families = out }
					end
					local d = held(did_of(args))
					if action == "replace" then
						if type(args.from) ~= "string" or type(args.to) ~= "string" then
							fail("bad_params", "replace needs from and to")
						end
						local n = 0
						change(d, "Replace font", function()
							n = TypeFonts.replace(d.doc, args.from, args.to)
						end)
						return { replaced = n, version = d.version }
					end
					local o = overview(d)
					return { version = o.version, document = o.document, missing = o.missing, layers = o.layers }
				end,
			})
		end
	end,
}
