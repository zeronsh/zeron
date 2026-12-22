--!nonstrict
-- Web delivery (lane 23, audit 148-149, 167): a page of the selection, the
-- current page or the document as HTML with CSS or Tailwind, its pictures
-- embedded, beside it (ZIP or folder) or by absolute path, centred or not,
-- with layer names and ids, fonts, and the Design's motion as CSS.
--
--   WebExport.Section(ctx, ids)     the inspector section ("HTML delivery")
--   WebExport.run(ctx, o)           export with the saved options (palette)
--   WebExport.copy(ctx, ids)        copy the page's HTML
-- The page is built by the service (`deliver`, engine/ext/p23_slides.luau);
-- files are written here (Save dialog, ZIP) or by the service (folder:
-- Documents/Design Lab/<folder>, or a chat's or project's folder).
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")

local M = {}

M.DEFAULTS = { css = "css", assets = "embed", center = true, names = false, ids = false, target = "file", motion = true, trigger = "load", stagger = 0, responsive = false, fonts = true }

local zeron_lib: any = nil
function M.service(): any
	if M._service then
		return M._service
	end
	if not zeron_lib then
		zeron_lib = require("../zeron")("design-lab")
	end
	return zeron_lib.service()
end

local prefs_cache: { [string]: any } = {}

function M.prefs(did: string): any
	local p = prefs_cache[did]
	if p then
		return p
	end
	p = ui.state(`design.{did}.web.prefs`, table.clone(M.DEFAULTS))
	prefs_cache[did] = p
	M.service():call("deliver_prefs", { did = did }):after(function(r: any)
		if type(r) == "table" and type(r.prefs) == "table" then
			local merged = table.clone(M.DEFAULTS)
			for k, v in r.prefs do
				merged[k] = v
			end
			p:set(merged)
		end
	end, function() end)
	return p
end

function M.set(did: string, key: string, value: any)
	local p = M.prefs(did)
	local now = table.clone(p:peek())
	now[key] = value
	-- (a single file embeds; absolute paths need a folder)
	if now.target == "file" and (now.assets == "relative" or now.assets == "absolute") then
		now.assets = "embed"
	elseif now.target == "zip" and now.assets == "absolute" then
		now.assets = "relative"
	end
	p:set(now)
	M.service():call("deliver_prefs", { did = did, prefs = now }):after(function() end, function() end)
end

local function safe_name(n: string?): string
	local base = string.gsub(n or "design", "[\\/:%*%?\"<>|%c]", "_")
	base = string.gsub(base, "^%s+", "")
	return if base == "" then "design" else base
end

local function preflight_text(list: any): (string?, string?)
	if type(list) ~= "table" then
		return nil, nil
	end
	local warn = nil
	for _, p in list do
		if p.level == "warn" or p.level == "error" then
			warn = p.text
			break
		end
	end
	return warn, nil
end

-- o = { ids?, scope?, page?, name?, copy? }; done(ok, result)
function M.run(ctx: any, o: any, done: ((boolean, any) -> ())?)
	local source = ctx.source
	local did = source.did
	if not did then
		return
	end
	local p = table.clone(M.prefs(did):peek())
	local args = table.clone(p)
	args.did = did
	args.ids = o.ids
	args.scope = o.scope
	args.page = o.page
	args.name = o.name
	args.ids_attr = p.ids
	if o.copy then
		args.target = "file"
		args.assets = if p.assets == "keep" then "keep" else "embed"
	end
	local function finish(ok: boolean, r: any)
		if done then
			done(ok, r)
		end
	end
	M.service():call("deliver", args, { timeout = 120 }):after(function(r: any)
		if type(r) ~= "table" then
			finish(false, "no page came back")
			return
		end
		local warn = preflight_text(r.preflight)
		if o.copy then
			if r.html and pcall(ui.clipboard.write, r.html) then
				ctx.toast("HTML copied", warn)
				finish(true, r)
			else
				ctx.toast("Copying needs the clipboard", nil, "danger")
				finish(false, r)
			end
			return
		end
		if args.target == "folder" then
			ctx.toast("Exported", r.path or r.folder, if warn then "info" else "success")
			finish(true, r)
			return
		end
		ui.task(function()
			local ok, err = pcall(function()
				local name = safe_name(o.name or r.name)
				if args.target == "zip" then
					if not ui.zip then
						error("this Zeron can't write ZIP files")
					end
					local file = ui.save_file({ title = "Export HTML", name = `{name}.zip`, filters = { { "ZIP", { "zip" } } } } :: any):await()
					if not file then
						return
					end
					local z: any = ui.zip(file)
					z:add("index.html", r.html)
					for _, f in r.files or {} do
						z:add(f.path, { base64 = f.base64 })
					end
					z:close():await()
				else
					local file = ui.save_file({ title = "Export HTML", name = `{name}.html`, filters = { { "HTML", { "html" } } } } :: any):await()
					if not file then
						return
					end
					ui.write_file(file, r.html):await()
				end
				ctx.toast("Exported", warn, if warn then "info" else "success")
			end)
			if not ok then
				ctx.toast("HTML export failed", tostring(err), "danger")
			end
			finish(ok, r)
		end)
	end, function(err: any)
		ctx.toast("HTML export failed", (string.gsub(tostring(err), "^bad_params: ", "")), "danger")
		finish(false, err)
	end)
end

-- The inspector section for the selection.
function M.Section(ctx: any, ids: { string }): Node
	local L = ctx.L
	local did = ctx.source.did
	local prefs = M.prefs(did)
	local last = ui.state(`design.{did}.web.last`, nil :: any)
	local function get(k: string): () -> any
		return function(): any
			return prefs:get()[k]
		end
	end
	local function setter(k: string): (any) -> ()
		return function(v: any)
			M.set(did, k, v)
		end
	end
	local function check(id: string, label: string, k: string): Node
		return Kit.check(L, { id = id, label = label, get = get(k), set = setter(k) })
	end
	local function label(t: string): Node
		return ui.text { t, text_size = 12, color = L.muted, font = Look.UI, w = 64, shrink = 0, truncate = true }
	end
	local function line(t: string, node: Node): Node
		return ui.row { w_full = true, gap = 6, items = "center", label(t), ui.div { grow = 1, min_w = 0, node } }
	end
	local busy = ui.state(`design.{did}.web.busy`, false)
	local function export(copy: boolean)
		if busy:peek() then
			return
		end
		busy:set(true)
		-- (the live selection: a retained button can outlive this call's `ids`)
		local sel = ctx.source.selection and ctx.source.selection:peek()
		local now = if type(sel) == "table" and #sel > 0 then sel else ids
		M.run(ctx, { ids = now, copy = copy }, function(ok: boolean, r: any)
			busy:set(false)
			if ok and type(r) == "table" then
				last:set(r.preflight)
			end
		end)
	end
	local body = {
		-- (actions first: the inspector's last rows can sit under the board's agent bar)
		ui.row {
			w_full = true,
			gap = 6,
			Kit.button(L, { id = "web-export", label = "Export", icon = "download", kind = "primary", grow = 1, on_click = function()
				export(false)
			end }),
			Kit.button(L, { id = "web-copy", label = "Copy HTML", icon = "copy", grow = 1, on_click = function()
				export(true)
			end }),
		},
		ui.presence(function(): string
			local l = last:get()
			if type(l) ~= "table" then
				return ""
			end
			local parts = {}
			for _, p in l do
				table.insert(parts, `{p.level}:{p.text}`)
			end
			return table.concat(parts, "\n")
		end, function(key: string): Node
			if key == "" then
				return ui.div {}
			end
			local col: any = { id = "web-preflight", w_full = true, gap = 4 }
			for _, p in last:peek() do
				local warn = p.level == "warn" or p.level == "error"
				table.insert(col, ui.row {
					w_full = true,
					gap = 6,
					items = "start",
					ui.div { color = if warn then L.danger or L.fg else L.muted, shrink = 0, mt = 1, Kit.icon(if warn then "alert" else "check", 12) },
					ui.text { p.text, text_size = 11, color = if warn then L.fg else L.muted, font = Look.UI, wrap = true, grow = 1, min_w = 0 },
				})
			end
			return ui.column(col)
		end, { w_full = true }),
		line("Code", Kit.seg(L, {
			value = get("css"),
			options = { { value = "css", label = "CSS" }, { value = "tailwind", label = "Tailwind" } },
			commit = setter("css"),
		})),
		line("Deliver", Kit.seg(L, {
			value = get("target"),
			options = { { value = "file", label = "File" }, { value = "zip", label = "ZIP" }, { value = "folder", label = "Folder" } },
			commit = setter("target"),
		})),
		ui.presence(function(): string
			return prefs:get().target
		end, function(target: string): Node
			local opts = { { value = "embed", label = "Embed" } }
			if target ~= "file" then
				table.insert(opts, { value = "relative", label = "Relative" })
			end
			if target == "folder" then
				table.insert(opts, { value = "absolute", label = "Absolute" })
			end
			table.insert(opts, { value = "keep", label = "Keep" })
			local rows = { line("Pictures", Kit.seg(L, { value = get("assets"), options = opts, commit = setter("assets") })) }
			if target == "folder" then
				table.insert(rows, line("Folder", ui.row {
					w_full = true,
					h = 28,
					px = 8,
					rounded = 8,
					bg = L.field,
					items = "center",
					ui.input {
						id = "web-folder",
						label = "Folder",
						value = function(): string
							return prefs:get().folder or ""
						end,
						on_change = function(t: string)
							M.set(did, "folder", t)
						end,
						placeholder = "Documents/Design Lab/…",
						placeholder_color = L.faint,
						grow = 1,
						min_w = 0,
						h = 26,
						px = 0,
						border = 0,
						bg = "#00000000",
						focus = { outline = 0 },
						text_size = 12,
						font = Look.UI,
						color = L.fg,
					},
				}))
			end
			return ui.column { w_full = true, gap = 6, table.unpack(rows) }
		end, { w_full = true }),
		ui.row {
			w_full = true,
			gap = 10,
			wrap = true,
			check("web-center", "Center", "center"),
			check("web-names", "Names", "names"),
			check("web-ids", "IDs", "ids"),
			check("web-fonts", "Fonts", "fonts"),
		},
		ui.row {
			w_full = true,
			gap = 10,
			wrap = true,
			check("web-motion", "Motion", "motion"),
			check("web-responsive", "Responsive", "responsive"),
		},
		ui.show(function(): boolean
			return prefs:get().motion == true
		end, ui.column {
			w_full = true,
			gap = 6,
			line("Start", Kit.seg(L, {
				value = get("trigger"),
				options = { { value = "load", label = "On load" }, { value = "view", label = "In view" } },
				commit = setter("trigger"),
			})),
			line("Stagger", Kit.num(L, {
				id = "web-stagger",
				tip = "Delay added per animated layer",
				unit = "ms",
				min = 0,
				max = 2000,
				step = 10,
				get = function(): number?
					return prefs:get().stagger or 0
				end,
				set = function(v: number)
					M.set(did, "stagger", math.clamp(math.floor(v), 0, 2000))
				end,
			})),
		}),
	}
	return ui.column {
		id = "web-delivery",
		w_full = true,
		Kit.section(L, "HTML delivery", nil, body),
	}
end

return M
