--!nonstrict
-- Lane 14: the left panel's Libraries tab (Pen parity 092-099) and its
-- dialogs. Two views: Libraries (this file as a library, imported
-- libraries with update / review changes / revisions / pin / watch /
-- remove / detach / local copy / locate, libraries to add, built-in kits,
-- library files) and Variables (usage counts, alias cycles, groups, move,
-- duplicate, make local, delete with references repaired).
-- Dialogs: variable conflicts side by side (link, update, relink, paste),
-- the revision diff with before/after drawings, remove, locate a missing
-- library, publish. Everything goes through the service
-- (engine/ext/p14_libraries.luau); each change is one undo step.
--
--   Libraries.Tab { L, source, api }       Libraries.Dialogs { L, source, open_tab }
--   Libraries.paste(source, into, fallback)  Libraries.open(source, kind)

local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Draw = require("./draw")
local Toast = require("./toast")
local LibFiles = require("./library_files")

local M = {}

local CLEAR = "#00000000"

-- Dialogs and the view are kept per tab (tab/library_nav.luau); a state
-- holds plain data, callbacks live here by dialog id.
local LNav = require("./library_nav")
local callbacks: { [number]: any } = {}
local made = 0

local function toast(title: string, body: string?, tone: string?)
	Toast.show({ title = title, body = body, tone = tone :: any })
end

local function err_text(e: any): string
	local s = tostring(e)
	s = string.gsub(s, "^[%w_]+: ", "")
	return s
end

local function open_dialog(source: any, kind: string, data: any, on_done: any?)
	made += 1
	local old = LNav.dialog_peek(source)
	if old then
		callbacks[old.n] = nil
	end
	callbacks[made] = on_done
	data.kind = kind
	data.n = made
	LNav.dialog_set(source, data)
end

local function close_n(n: number)
	callbacks[n] = nil
	LNav.dialog_close_n(n)
end

local function finish(n: number, ...: any)
	local f = callbacks[n]
	close_n(n)
	if f then
		f(...)
	end
end

-- ── small parts ──────────────────────────────────────────────────────────

local function text(L: any, s: any, o: any?): Node
	local p = o or {}
	return ui.text {
		s,
		text_size = p.size or 12,
		weight = p.weight or 400,
		color = p.color or L.fg,
		font = Look.UI,
		truncate = p.truncate ~= false,
		wrap = if p.truncate == false then true else nil,
		w_full = if p.truncate == false then true else nil,
		min_w = 0,
		grow = p.grow,
		shrink = p.shrink,
	}
end

local function chip(L: any, label: string, tone: string?, tip: string?): Node
	local bg = if tone == "accent" then L.accent_soft elseif tone == "danger" then L.field else L.field
	local fg = if tone == "accent" then L.accent elseif tone == "danger" then L.danger elseif tone == "muted" then L.muted else L.fg
	return ui.div {
		h = 20,
		px = 6,
		rounded = 6,
		bg = bg,
		items = "center",
		shrink = 0,
		tooltip = if tip then Kit.tip(L, tip) else nil,
		ui.text { label, text_size = 11, weight = 500, color = fg, font = Look.UI },
	}
end

local function swatch(L: any, hex: string): Node
	return ui.div { w = 14, h = 14, rounded = 4, bg = hex, border = 1, border_color = L.rim, shrink = 0 }
end

local function value_line(L: any, kind: string?, v: any): Node
	if kind == "color" and type(v) == "string" and string.sub(v, 1, 1) == "#" then
		return ui.row { gap = 6, items = "center", min_w = 0, swatch(L, v), text(L, v, { color = L.muted }) }
	end
	return text(L, if type(v) == "string" then v else tostring(v), { color = L.muted })
end

-- A token's values per mode: { { value, theme, sig } } as rows.
local function values_view(L: any, kind: string?, values: any?): Node
	local col: any = { gap = 4, min_w = 0, grow = 1, basis = 0 }
	if not values or #values == 0 then
		table.insert(col, text(L, "None", { color = L.faint }))
		return ui.column(col)
	end
	for _, c in values do
		table.insert(col, ui.row {
			gap = 6,
			items = "center",
			min_w = 0,
			text(L, if c.sig == "" then "Default" else c.sig, { color = L.faint, size = 11, shrink = 0 }),
			value_line(L, kind, c.value),
		})
	end
	return ui.column(col)
end

local function menu(L: any, open: any, label: string, items: { Node }, w: number?): Node
	local mp: any = {
		open = open,
		label = label,
		placement = { side = "bottom", align = "end", offset = 4 },
		anchor = Kit.icon_btn(L, {
			icon = "dots",
			label = label,
			size = 24,
			icon_size = 14,
			color = L.faint,
			on = function(): boolean
				return open:get()
			end,
			on_click = function()
				open:set(not open:peek())
			end,
		}),
	}
	for _, it in items do
		table.insert(mp, it)
	end
	for k, v in Kit.pop_style(L) do
		mp[k] = v
	end
	mp.w = w or 200
	mp.gap = 2
	return ui.menu(mp)
end

local function item(L: any, open: any, label: string, run: () -> (), danger: boolean?, disabled: boolean?): Node
	return Kit.menu_item(L, {
		label = label,
		danger = danger,
		disabled = disabled,
		on_click = function()
			open:set(false)
			if not disabled then
				run()
			end
		end,
	})
end

local function head(L: any, title: string, right: Node?): Node
	return ui.row {
		w_full = true,
		h = 28,
		items = "center",
		gap = 6,
		text(L, title, { weight = 600, grow = 1 }),
		right or ui.div {},
	}
end

-- A component drawn to fit a box (preview items from the service).
local function drawing(L: any, pv: any?, w: number, h: number): Node
	if not pv or not pv.nodes or not pv.box then
		return ui.div { w = w, h = h, rounded = 8, bg = L.field, items = "center", justify = "center", text(L, "No preview", { color = L.faint, size = 11 }) }
	end
	local b = pv.box
	local zoom = math.min((w - 12) / math.max(b.w, 1), (h - 12) / math.max(b.h, 1), 2)
	return ui.div {
		w = w,
		h = h,
		rounded = 8,
		bg = L.field,
		overflow = "hidden",
		shrink = 0,
		ui.canvas {
			w = w,
			h = h,
			view = function(): any
				return { x = w / 2 - (b.x + b.w / 2) * zoom, y = h / 2 - (b.y + b.h / 2) * zoom, zoom = zoom }
			end,
			draw = function(cv: Canvas)
				Draw.draw_root(cv, { nodes = table.move(pv.nodes, 1, #pv.nodes, 1, {}) })
			end,
		},
	}
end

-- ── actions over the service ─────────────────────────────────────────────

local function call(source: any, name: string, args: any, done: ((any) -> ())?, what: string?)
	if not source.lib_call then
		toast("Libraries need a newer Design Lab service", nil, "danger")
		return
	end
	source.lib_call(name, args, function(r)
		if done then
			done(r)
		end
	end, function(e)
		toast(what or "Library action failed", err_text(e), "danger")
	end)
end

-- A call that may come back with variable conflicts: the dialog decides,
-- then the same call runs again with `decisions`.
local function decided(source: any, name: string, args: any, title: string, confirm: string, done: ((any) -> ())?)
	call(source, name, args, function(r)
		if type(r) == "table" and r.needs == "decisions" then
			open_dialog(source, "conflicts", { title = title, confirm = confirm, conflicts = r.conflicts, lib = r.name }, function(decisions)
				local again = table.clone(args)
				again.decisions = decisions
				call(source, name, again, done)
			end)
		elseif done then
			done(r)
		end
	end)
end
M.decided = decided

function M.link(source: any, lib: any)
	decided(source, "library_link", { lid = lib.lid }, `Import {lib.name}`, `Import {lib.name}`, function(r)
		toast(`Imported {lib.name}`, if r and r.rev then `Revision {r.rev}` else nil, "success")
	end)
end

function M.update(source: any, lib: any, rev: number?)
	decided(source, "library_update", { lid = lib.lid, rev = rev }, `Update {lib.name}`, "Update", function(r)
		toast(if rev and lib.rev and rev < lib.rev then `Rolled back {lib.name}` else `Updated {lib.name}`, if r and r.rev then `Revision {r.rev}` else nil, "success")
	end)
end

function M.review(source: any, lib: any, rev: number?)
	call(source, "library_diff", { lid = lib.lid, rev = rev }, function(diff)
		open_dialog(source, "diff", { diff = diff, lib = { lid = lib.lid, name = lib.name, rev = lib.rev, pin = lib.pin } }, function(action, extra)
			if action == "apply" then
				local args = { lid = lib.lid, rev = diff.to }
				if extra and extra.pin ~= nil then
					args.pin = extra.pin
				end
				decided(source, "library_update", args, `Update {lib.name}`, "Update", function()
					toast(if diff.from and diff.to < diff.from then `Rolled back {lib.name}` else `Updated {lib.name}`, `Revision {diff.to}`, "success")
				end)
			end
		end)
	end, "Couldn't compare revisions")
end

function M.export(source: any, lib: any, rev: number?)
	call(source, "library_export", { lid = lib.lid, rev = rev }, function(r)
		local name = string.gsub(r.name or "library.zlib.json", "[/\\:%c]", "-")
		ui.save_file({ title = "Save library file", name = name }):after(function(file)
			if not file then
				return
			end
			ui.write_file(file, r.text):after(function()
				toast(`Saved {file.name or name}`, nil, "success")
			end, function(e)
				toast("Couldn't save the library file", err_text(e), "danger")
			end)
		end)
	end)
end

-- A library file from disk: into the registry, or (with `locate`) locating
-- a missing library of this Design. The registry follows the file from
-- then on (tab/library_files.luau).
function M.import_file(source: any, locate: string?)
	ui.open_files({ title = if locate then "Locate the missing library" else "Import library file" }):after(function(files)
		local f = files and files[1]
		if f then
			M.import_picked(source, f, locate)
		end
	end)
end

-- A picked (or dropped) file: lane 03's claim of .zlib.json lands here too.
function M.import_picked(source: any, f: any, locate: string?)
	if not source or not source.lib_call then
		toast("Open a design to import a library file", nil, "danger")
		return
	end
	LibFiles.grant(f)
	local filename = if type(f) == "table" then f.name or "" else ""
	local name = LibFiles.title_of(filename)
	LibFiles.info_of(f, function(info)
		ui.read_file(f):after(function(content)
			local file = if type(f) == "table" and type(f.path) == "string" then {
				path = f.path, name = f.name,
				size = if info and info.size then info.size else #content,
				modified = if info then info.modified else nil,
			} else nil
			local args = { text = content, name = if name ~= "" then name else nil, locate = locate, file = file }
			local function run(a)
				call(source, "library_import_file", a, function(r)
					if r.relinked and r.relinked.needs == "decisions" then
						open_dialog(source, "conflicts", { title = `Locate {r.name}`, confirm = "Relink", conflicts = r.relinked.conflicts, lib = r.name }, function(decisions)
							local again = table.clone(a)
							again.decisions = decisions
							run(again)
						end)
						return
					end
					if locate then
						toast(`Located {r.name}`, nil, "success")
					else
						toast(`Added {r.name}`, `Revision {r.rev}`, "success")
					end
				end, if locate then "Couldn't locate the library" else "Not a library")
			end
			run(args)
		end, function(e)
			toast("Couldn't read the file", err_text(e), "danger")
		end)
	end)
end

function M.publish(source: any, own: any?)
	open_dialog(source, "publish", { name = own and own.name or source.name or "Library", again = own ~= nil }, function(name, note)
		call(source, "library_publish", { name = name, note = note }, function(r)
			if r.unchanged then
				toast("Nothing new to publish", `Revision {r.rev} is current`)
			else
				local n = if r.updated then #r.updated else 0
				toast(if r.rev == 1 then "Published as a library" else `Published revision {r.rev}`, if n > 0 then `Updated {n} watching design{if n == 1 then "" else "s"}` else nil, "success")
			end
		end, "Couldn't publish")
	end)
end

function M.remove(source: any, lib: any)
	open_dialog(source, "remove", { lib = lib }, function(how)
		if how == "remove" then
			call(source, "library_unlink", { lid = lib.lid }, function(r)
				local n = r and r.reports and r.reports[1] and r.reports[1].report.broken
				toast(`Removed {lib.name}`, if n and #n > 0 then `{#n} instance{if #n == 1 then "" else "s"} lost their component` else nil)
			end)
		elseif how == "detach" then
			call(source, "library_detach", { lid = lib.lid }, function()
				toast(`Detached {lib.name}`, "Instances are now plain layers", "success")
			end)
		elseif how == "substitute" then
			call(source, "library_substitute", { lid = lib.lid }, function()
				toast(`{lib.name} components are now local`, nil, "success")
			end)
		end
	end)
end

function M.locate(source: any, lib: any, status: any)
	open_dialog(source, "locate", { lib = lib, available = status.available or {}, kits = status.kits or {} }, function(how, to)
		if how == "relink" then
			decided(source, "library_relink", { lid = lib.lid, to = to.lid }, `Relink {lib.name}`, "Relink", function(r)
				local rep = r and r.reports
				local last = rep and rep[#rep] and rep[#rep].report
				local miss = last and last.unmatched and #last.unmatched or 0
				toast(`Relinked to {to.name}`, if miss > 0 then `{miss} instance{if miss == 1 then "" else "s"} kept a local copy` else nil, "success")
			end)
		elseif how == "file" then
			M.import_file(source, lib.lid)
		elseif how == "detach" or how == "substitute" then
			call(source, if how == "detach" then "library_detach" else "library_substitute", { lid = lib.lid }, function()
				toast(if how == "detach" then `Detached {lib.name}` else `{lib.name} components are now local`, nil, "success")
			end)
		end
	end)
end

-- Paste with dependencies (095) and conflicting variables (099). Pastes
-- from this Design take the ordinary path (`fallback`).
function M.paste(source: any, into: string?, fallback: () -> ())
	if not source or not source.lib_call then
		return fallback()
	end
	source.lib_call("paste_plan", {}, function(plan)
		if type(plan) ~= "table" or plan.empty or plan.same then
			return fallback()
		end
		local function go(decisions)
			call(source, "library_paste", { into = into, decisions = decisions, page = if type(source.page) == "table" then source.page:peek() else nil }, function(r)
				if r and r.ids and #r.ids > 0 then
					source.selection:set(r.ids)
				end
			end, "Couldn't paste")
		end
		if #(plan.conflicts or {}) == 0 and #(plan.libraries or {}) == 0 then
			return go({})
		end
		open_dialog(source, "paste", { plan = plan }, go)
	end, function()
		fallback()
	end)
end

function M.open(source: any, kind: string)
	LNav.view_set(source, if kind == "variables" then "variables" else "libraries")
end

-- ── the Libraries view ───────────────────────────────────────────────────

local function lib_row(L: any, source: any, lib: any, status: any, api: () -> any): Node
	return ui.component(function(): Node
		local open = ui.use_state(false)
		local expanded = ui.use_state(false)
		local chips: any = { gap = 4, items = "center", shrink = 0 }
		local f = lib.file
		local access = f ~= nil and LibFiles.local_state(source.lib_did or status.did, lib.lid) ~= nil
		if lib.missing then
			table.insert(chips, chip(L, "Missing", "danger", `{lib.name} is missing`))
		elseif lib.review then
			table.insert(chips, chip(L, `Review r{lib.latest}`, "accent", "Its variables differ from this file's: choose how they merge"))
		elseif lib.update and not lib.pin then
			table.insert(chips, chip(L, `Update r{lib.latest}`, "accent", `Revision {lib.latest} is available`))
		end
		if lib.pin then
			table.insert(chips, chip(L, `Pinned r{lib.rev}`, "muted", "Updates wait until you choose them"))
		else
			table.insert(chips, chip(L, `r{lib.rev}`, "muted"))
		end
		if f then
			if access then
				table.insert(chips, chip(L, "Reconnect", "muted", `Pick {f.name or "the file"} again to keep following it`))
			elseif f.state == "missing" then
				table.insert(chips, chip(L, "File missing", "danger", f.name))
			elseif f.state == "other" then
				table.insert(chips, chip(L, "Other library", "danger", `The file now holds {f.note or "another library"}`))
			elseif f.state == "error" then
				table.insert(chips, chip(L, "Unreadable", "danger", f.note))
			elseif f.state == "stale" then
				table.insert(chips, chip(L, `File r{f.rev}`, "muted", `The file went back to revision {f.rev}`))
			else
				table.insert(chips, chip(L, "File", "muted", f.name))
			end
		end
		local rows: { Node } = {}
		if lib.missing then
			table.insert(rows, item(L, open, "Locate", function()
				M.locate(source, lib, status)
			end))
		else
			table.insert(rows, item(L, open, if lib.update then `Review update to r{lib.latest}` else "Review changes", function()
				M.review(source, lib, nil)
			end, false, not lib.update))
			table.insert(rows, item(L, open, "Update now", function()
				M.update(source, lib, nil)
			end, false, not lib.update))
			table.insert(rows, item(L, open, "Revisions", function()
				call(source, "library_revisions", { lid = lib.lid }, function(r)
					open_dialog(source, "revisions", { lib = lib, revisions = r.revisions or {} }, function(rev)
						M.review(source, lib, rev)
					end)
				end)
			end))
		end
		table.insert(rows, Kit.menu_sep(L))
		table.insert(rows, item(L, open, if lib.pin then "Unpin revision" else "Pin this revision", function()
			call(source, "library_set", { lid = lib.lid, pin = not lib.pin })
		end))
		table.insert(rows, item(L, open, if lib.watch then "Stop watching" else "Watch for changes", function()
			call(source, "library_set", { lid = lib.lid, watch = not lib.watch })
		end))
		if f then
			table.insert(rows, Kit.menu_sep(L))
			if f.state == "stale" and f.rev and f.rev ~= lib.rev then
				table.insert(rows, item(L, open, `Use the file's revision r{f.rev}`, function()
					M.review(source, lib, f.rev)
				end))
			end
			table.insert(rows, item(L, open, if f.state == "missing" then "Locate file" else "Reconnect file", function()
				LibFiles.reconnect(source, lib)
			end))
			table.insert(rows, item(L, open, "Stop following file", function()
				LibFiles.unfollow(source, lib)
			end))
		end
		if not lib.missing then
			table.insert(rows, item(L, open, "Save library file", function()
				M.export(source, lib, lib.rev)
			end))
		end
		table.insert(rows, Kit.menu_sep(L))
		table.insert(rows, item(L, open, "Relink to another library", function()
			M.locate(source, lib, status)
		end))
		table.insert(rows, item(L, open, "Use local copy", function()
			call(source, "library_substitute", { lid = lib.lid }, function()
				toast(`{lib.name} components are now local`, nil, "success")
			end)
		end))
		table.insert(rows, item(L, open, "Detach instances", function()
			call(source, "library_detach", { lid = lib.lid }, function()
				toast(`Detached {lib.name}`, "Instances are now plain layers", "success")
			end)
		end))
		table.insert(rows, item(L, open, `Remove {lib.name}`, function()
			M.remove(source, lib)
		end, true))
		return ui.column {
			id = `library-{lib.prefix}`,
			w_full = true,
			gap = 4,
			ui.row {
				w_full = true,
				min_h = 32,
				py = 4,
				gap = 6,
				items = "center",
				rounded = 8,
				px = 4,
				hover = { bg = L.hover },
				Kit.icon_btn(L, {
					icon = "chev",
					label = if expanded:get() then `Hide {lib.name} components` else `Show {lib.name} components`,
					size = 24,
					icon_size = 12,
					color = L.faint,
					on_click = function()
						expanded:set(not expanded:peek())
					end,
				}),
				ui.div { color = if lib.missing then L.danger else L.muted, shrink = 0, Kit.icon(if lib.missing then "alert" else "folder", 14) },
				ui.column {
					grow = 1,
					min_w = 0,
					gap = 2,
					text(L, lib.name, { weight = 500 }),
					ui.row {
						w_full = true,
						min_w = 0,
						gap = 6,
						items = "center",
						ui.row(chips),
						text(L, `{lib.components} components`, { size = 11, color = L.faint }),
					},
				},
				menu(L, open, `{lib.name} actions`, rows, 220),
			},
			ui.show(function(): boolean
				return expanded:get()
			end, ui.component(function(): Node
				return M.components_of(L, source, lib, api)
			end)({})),
		}
	end)({})
end

-- A linked library's components as cards; a click inserts an Instance.
function M.components_of(L: any, source: any, lib: any, api: () -> any): Node
	local cards = ui.computed(function(): { any }
		local out = {}
		for _, r in source.roots:get() do
			if r.id == "lib~" .. lib.prefix then
				for _, it in r.nodes do
					if it.comp then
						table.insert(out, { id = it.id, name = it.name, root = r, it = it })
					end
				end
			end
		end
		return out
	end)
	local function insert(c: any)
		local at = { x = 0, y = 0 }
		local a = api()
		local v = a and a.view and a.view:peek()
		if v and v.zoom and v.zoom > 0 then
			at = { x = math.floor((-v.x + 480) / v.zoom), y = math.floor((-v.y + 320) / v.zoom) }
		end
		local sel = source.selection:peek() or {}
		source.edit({ { op = "insert", node = { type = "instance", ref = c.id, name = c.name }, at = at } }, `Insert {c.name or "instance"}`)
		local _ = sel
	end
	return ui.presence(function(): string
		return tostring(#cards:get())
	end, function(): Node
		local list = cards:peek()
		if #list == 0 then
			-- (the hidden root isn't drawn: names from the service instead)
			return ui.component(function(): Node
				local names = ui.use_state(nil :: any)
				source.lib_call("library_components", { lid = lib.lid }, function(r)
					names:set(r.components or {})
				end, function() end)
				return ui.presence(function(): string
					local n = names:get()
					return if n then tostring(#n) else "wait"
				end, function(): Node
					local n = names:peek()
					if not n then
						return text(L, "Loading", { color = L.faint })
					end
					if #n == 0 then
						return text(L, "No components", { color = L.faint })
					end
					local col: any = { w_full = true, gap = 2, pl = 30 }
					for _, c in n do
						table.insert(col, ui.button {
							id = `library-comp-{c.id}`,
							label = `Insert {c.name}`,
							w_full = true,
							h = 28,
							px = 8,
							gap = 6,
							rounded = 6,
							border = 0,
							items = "center",
							bg = CLEAR,
							hover = { bg = L.hover },
							focus = { outline = 0 },
							on_click = function()
								insert(c)
							end,
							ui.div { color = L.accent, shrink = 0, Kit.icon("component", 12) },
							text(L, c.name or c.id, { grow = 1 }),
							if c.instances and c.instances > 0 then chip(L, tostring(c.instances), "muted", `{c.instances} in use`) else ui.div {},
						})
					end
					return ui.column(col)
				end, { w_full = true })
			end)({})
		end
		local col: any = { w_full = true, gap = 2, pl = 30 }
		for _, c in list do
			table.insert(col, ui.button {
				label = `Insert {c.name}`,
				w_full = true,
				h = 28,
				px = 8,
				gap = 6,
				rounded = 6,
				border = 0,
				items = "center",
				bg = CLEAR,
				hover = { bg = L.hover },
				focus = { outline = 0 },
				on_click = function()
					insert(c)
				end,
				ui.div { color = L.accent, shrink = 0, Kit.icon("component", 12) },
				text(L, c.name or c.id, { grow = 1 }),
			})
		end
		return ui.column(col)
	end, { w_full = true })
end

local function libraries_view(L: any, source: any, api: () -> any): Node
	return ui.component(function(): Node
		local status = ui.use_state(nil :: any)
		local failed = ui.use_state(nil :: any)
		local pending = false
		local function load()
			if pending then
				return
			end
			pending = true
			ui.after(150, function()
				pending = false
				if not source.lib_call then
					failed:set("This Design Lab service has no libraries yet")
					return
				end
				source.lib_call("libraries", {}, function(r)
					failed:set(nil)
					status:set(r)
				end, function(e)
					failed:set(err_text(e))
				end)
			end)
		end
		load()
		if source.lib_tick then
			ui.effect(function()
				source.lib_tick:get()
				load()
			end)
		end
		return ui.presence(function(): string
			local s = status:get()
			local f = failed:get()
			if f then
				return "failed"
			end
			if not s then
				return "wait"
			end
			-- (rebuilt when anything shown changes)
			local key = { tostring(s.own and (s.own.rev or 0) .. tostring(s.own.dirty) or "-"), tostring(s.publishable) }
			for _, l in s.linked do
				local f = l.file
				local fkey = if f then `{f.state}:{f.rev}:{LibFiles.local_state(s.did, l.lid) ~= nil}` else "-"
				table.insert(key, `{l.lid}:{l.rev}:{l.latest}:{l.pin}:{l.watch}:{l.missing}:{l.instances}:{l.tokens}:{l.review}:{fkey}`)
			end
			for _, l in s.available do
				table.insert(key, `{l.lid}:{l.latest}:{l.linked}`)
			end
			for _, k in s.kits do
				table.insert(key, `{k.lid}:{k.linked}`)
			end
			return table.concat(key, "|")
		end, function(which: string): Node
			if which == "failed" then
				return Kit.empty(L, { icon = "alert", title = "Libraries unavailable", body = failed:peek() })
			end
			local s = status:peek()
			if not s then
				return text(L, "Loading", { color = L.faint })
			end
			local col: any = { w_full = true, gap = 8 }
			-- this file
			local own = s.own
			if own then
				local open = ui.use_state(false)
				table.insert(col, head(L, "This file is a library", menu(L, open, "Library actions", {
					item(L, open, "Publish changes", function()
						M.publish(source, own)
					end, false, not own.dirty),
					item(L, open, "Revisions", function()
						open_dialog(source, "revisions", { lib = { lid = own.lid, name = own.name, rev = own.latest }, revisions = own.revisions or {}, own = true }, function() end)
					end),
					item(L, open, "Save library file", function()
						M.export(source, { lid = own.lid, name = own.name }, own.latest)
					end),
					Kit.menu_sep(L),
					item(L, open, "Stop publishing", function()
						call(source, "library_unpublish", {}, function()
							toast("This file is no longer a library")
						end)
					end, true),
				}, 200)))
				table.insert(col, ui.row {
					id = "library-own",
					w_full = true,
					gap = 6,
					items = "center",
					ui.div { color = L.accent, shrink = 0, Kit.icon("folder", 14) },
					text(L, own.name, { weight = 500, grow = 1 }),
					chip(L, `r{own.latest or own.rev}`, "muted"),
					if own.dirty then chip(L, "Changed", "accent", "Unpublished changes") else ui.div {},
				})
				if own.dirty then
					table.insert(col, Kit.button(L, { id = "library-publish", label = "Publish changes", icon = "refresh", kind = "primary", w = "100%", on_click = function()
						M.publish(source, own)
					end }))
				end
			else
				table.insert(col, Kit.button(L, {
					id = "library-publish",
					label = "Publish as library",
					icon = "folder",
					kind = if s.publishable > 0 then "primary" else "secondary",
					w = "100%",
					on_click = function()
						if s.publishable == 0 and #s.linked == 0 then
							toast("Nothing to publish yet", "Create a component or a variable first", "danger")
							return
						end
						M.publish(source, nil)
					end,
				}))
			end
			table.insert(col, ui.div { w_full = true, h = 1, bg = L.border })
			-- imported
			table.insert(col, head(L, "Imported libraries", Kit.icon_btn(L, {
				id = "library-import-file",
				icon = "download",
				label = "Import library file",
				size = 24,
				icon_size = 14,
				color = L.faint,
				on_click = function()
					M.import_file(source, nil)
				end,
			})))
			if #s.linked == 0 then
				table.insert(col, text(L, "No imported libraries", { color = L.faint }))
			else
				for _, lib in s.linked do
					table.insert(col, lib_row(L, source, lib, s, api))
				end
			end
			-- to add
			local mine = {}
			for _, a in s.available do
				if not a.linked then
					table.insert(mine, a)
				end
			end
			local kits = {}
			for _, k in s.kits do
				if not k.linked then
					table.insert(kits, k)
				end
			end
			local function add_row(a: any, kind: string): Node
				return ui.row {
					id = `library-add-{a.lid}`,
					w_full = true,
					h = 32,
					gap = 6,
					px = 4,
					rounded = 8,
					items = "center",
					hover = { bg = L.hover },
					ui.div { color = L.muted, shrink = 0, Kit.icon(if kind == "kit" then "component" else "folder", 14) },
					text(L, a.name, { grow = 1 }),
					if a.latest then chip(L, `r{a.latest}`, "muted") else ui.div {},
					Kit.icon_btn(L, {
						icon = "plus",
						label = `Add {a.name}`,
						size = 24,
						icon_size = 14,
						color = L.accent,
						on_click = function()
							M.link(source, a)
						end,
					}),
				}
			end
			if #mine > 0 then
				table.insert(col, ui.div { w_full = true, h = 1, bg = L.border })
				table.insert(col, head(L, "Your libraries"))
				for _, a in mine do
					table.insert(col, add_row(a, "lab"))
				end
			end
			if #kits > 0 then
				table.insert(col, ui.div { w_full = true, h = 1, bg = L.border })
				table.insert(col, head(L, "Built-in kits"))
				for _, k in kits do
					table.insert(col, add_row(k, "kit"))
				end
			end
			return ui.column(col)
		end, { w_full = true })
	end)({})
end

-- ── the Variables view (098) ─────────────────────────────────────────────

local function variables_view(L: any, source: any): Node
	return ui.component(function(): Node
		local data = ui.use_state(nil :: any)
		local q = ui.use_state("")
		local picked = ui.use_state({} :: { [string]: boolean })
		local pending = false
		local function load()
			if pending or not source.lib_call then
				return
			end
			pending = true
			ui.after(150, function()
				pending = false
				source.tokens(function(t)
					source.lib_call("token_tools", {}, function(tools)
						data:set({ tokens = t, tools = tools })
					end, function(e)
						toast("Couldn't read variable usage", err_text(e), "danger")
					end)
				end)
			end)
		end
		load()
		if source.lib_tick then
			ui.effect(function()
				source.lib_tick:get()
				load()
			end)
		end
		local function selected(): { string }
			local out = {}
			for n, on in picked:peek() do
				if on then
					table.insert(out, n)
				end
			end
			table.sort(out)
			return out
		end
		local function move(names: { string })
			local d = data:peek()
			open_dialog(source, "move", { names = names, groups = d and d.tools.groups or {} }, function(group)
				source.edit({ { op = "moveTokens", names = names, group = group } }, if #names == 1 then "Move variable" else "Move variables")
				picked:set({})
			end)
		end
		local function delete(names: { string })
			local d = data:peek()
			local used = 0
			for _, n in names do
				local u = d and d.tools.usage[n]
				used += if u then u.layers + u.tokens else 0
			end
			local others = {}
			for _, r in (d and d.tokens.rows or {}) do
				if not table.find(names, r.name) then
					table.insert(others, r.name)
				end
			end
			open_dialog(source, "delete", { names = names, used = used, others = others }, function(how)
				source.edit({ { op = "deleteTokens", names = names, how = how } }, if #names == 1 then "Delete variable" else "Delete variables")
				picked:set({})
			end)
		end
		local search = Kit.field(L, {
			id = "library-vars-search",
			icon = "search",
			tip = "Search variables",
			placeholder = "Search variables",
			value = function(): string
				return q:get()
			end,
			commit = function(t: string)
				q:set(t)
			end,
		})
		local bulk = ui.show(function(): boolean
			for _, on in picked:get() do
				if on then
					return true
				end
			end
			return false
		end, ui.row {
			id = "library-vars-bulk",
			w_full = true,
			gap = 6,
			Kit.button(L, { label = "Move to group", icon = "folder", grow = 1, on_click = function()
				move(selected())
			end }),
			Kit.button(L, { label = "Delete", icon = "trash", kind = "danger", on_click = function()
				delete(selected())
			end }),
		})
		local body = ui.presence(function(): string
			local d = data:get()
			if not d then
				return "wait"
			end
			local parts = { q:get() }
			for _, r in d.tokens.rows do
				local u = d.tools.usage[r.name]
				table.insert(parts, `{r.name}:{u and u.layers or 0}:{u and u.tokens or 0}:{u and tostring(u.lib) or ""}:{d.tools.cycles[r.name] and 1 or 0}`)
			end
			for n, on in picked:get() do
				if on then
					table.insert(parts, "+" .. n)
				end
			end
			return table.concat(parts, "|")
		end, function(): Node
			local d = data:peek()
			if not d then
				return text(L, "Loading", { color = L.faint })
			end
			local s = string.lower(q:peek())
			local groups, order = {}, {}
			for _, r in d.tokens.rows do
				if s == "" or string.find(string.lower(r.name), s, 1, true) then
					local g = string.match(r.name, "^(.*)/[^/]+$") or ""
					if not groups[g] then
						groups[g] = {}
						table.insert(order, g)
					end
					table.insert(groups[g], r)
				end
			end
			table.sort(order)
			if #order == 0 then
				return Kit.empty(L, { icon = "braces", title = if #d.tokens.rows == 0 then "No variables" else "No matches" })
			end
			local col: any = { w_full = true, gap = 2 }
			for _, g in order do
				table.insert(col, ui.row {
					w_full = true,
					h = 24,
					items = "center",
					gap = 6,
					pt = 4,
					ui.div { color = L.faint, shrink = 0, Kit.icon("folder", 12) },
					text(L, if g == "" then "Top level" else g, { size = 11, weight = 600, color = L.muted, grow = 1 }),
				})
				for _, r in groups[g] do
					local name = r.name
					local u = d.tools.usage[name] or { layers = 0, tokens = 0, ids = {} }
					local cycle = d.tools.cycles[name]
					local leaf = string.match(name, "([^/]+)$") or name
					table.insert(col, ui.component(function(): Node
						local open = ui.use_state(false)
						local rows: { Node } = {
							item(L, open, "Select layers using it", function()
								if #u.ids > 0 then
									source.selection:set(u.ids)
								else
									toast(`No layers use {name}`)
								end
							end, false, u.layers == 0),
							item(L, open, "Duplicate", function()
								source.edit({ { op = "duplicateToken", name = name } }, "Duplicate variable")
							end),
							item(L, open, "Move to group", function()
								move({ name })
							end),
						}
						if u.lib then
							table.insert(rows, item(L, open, "Make local", function()
								source.edit({ { op = "localizeTokens", names = { name } } }, "Make variable local")
							end))
						end
						table.insert(rows, Kit.menu_sep(L))
						table.insert(rows, item(L, open, "Delete", function()
							delete({ name })
						end, true))
						local on = picked:peek()[name] == true
						return ui.row {
							id = `library-var-{name}`,
							w_full = true,
							h = 30,
							gap = 6,
							px = 4,
							rounded = 6,
							items = "center",
							bg = if on then L.accent_soft else CLEAR,
							hover = { bg = if on then L.accent_soft else L.hover },
							Kit.icon_btn(L, {
								icon = if on then "check" else "plus",
								label = if on then `Deselect {name}` else `Select {name}`,
								size = 24,
								icon_size = 12,
								color = if on then L.accent else L.faint,
								on_click = function()
									local p = table.clone(picked:peek())
									p[name] = not on or nil
									picked:set(p)
								end,
							}),
							text(L, leaf, { grow = 1, weight = 500 }),
							if cycle then chip(L, "Cycle", "danger", table.concat(cycle, " to ")) else ui.div {},
							if u.lib then chip(L, "Library", "muted", "From an imported library") else ui.div {},
							chip(L, tostring(u.layers), if u.layers > 0 then nil else "muted", `{u.layers} layer{if u.layers == 1 then "" else "s"}{if u.tokens > 0 then `, {u.tokens} alias{if u.tokens == 1 then "" else "es"}` else ""}`),
							menu(L, open, `{name} actions`, rows, 200),
						}
					end)({}))
				end
			end
			return ui.column(col)
		end, { w_full = true })
		return ui.column { w_full = true, gap = 6, search, bulk, body }
	end)({})
end

function M.Tab(props: { L: any, source: any, api: () -> any, editor: any?, ext: any? }): Node
	local L, api = props.L, props.api
	-- this editor's view of the (shared, per Design) source
	local source = LNav.for_ctx(props.editor or props.ext, props.source)
	return ui.scroll {
		id = "libraries-panel",
		w_full = true,
		grow = 1,
		min_h = 0,
		px = 8,
		pt = 8,
		pb = 8,
		ui.column {
			w_full = true,
			gap = 8,
			Kit.seg(L, {
				value = function(): any
					return LNav.view_get(source)
				end,
				options = {
					{ value = "libraries", label = "Libraries", icon = "folder", tip = "Libraries" },
					{ value = "variables", label = "Variables", icon = "braces", tip = "Variable usage and groups" },
				},
				commit = function(v: any)
					LNav.view_set(source, v)
				end,
			}),
			ui.presence(function(): string
				return LNav.view_get(source)
			end, function(which: string): Node
				if which == "variables" then
					return variables_view(L, source)
				end
				return libraries_view(L, source, api)
			end, { w_full = true }),
		},
	}
end

-- ── dialogs ──────────────────────────────────────────────────────────────

local function sheet(close_dialog: () -> (), L: any, id: string, title: string, w: number, body: { Node }, foot: { Node }): Node
	local col: any = {
		id = id,
		role = "dialog",
		label = title,
		absolute = true,
		left = 0,
		right = 0,
		top = 72,
		items = "center",
	}
	local card: any = {
		w = w,
		rounded = 14,
		bg = L.panel_solid,
		border = 1,
		border_color = L.border,
		shadow = L.pop_shadow,
		overflow = "hidden",
		ui.row {
			w_full = true,
			pt = 14,
			pr = 16,
			pl = 20,
			pb = 8,
			gap = 6,
			items = "center",
			ui.text { title, text_size = 15, weight = 600, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
			Kit.icon_btn(L, { id = id .. "-close", icon = "x", label = "Close", size = 24, icon_size = 15, color = L.faint, on_click = close_dialog }),
		},
	}
	local scroll: any = { w_full = true, max_h = 460, px = 20, pb = 12 }
	local inner: any = { w_full = true, gap = 10 }
	for _, b in body do
		table.insert(inner, b)
	end
	table.insert(scroll, ui.column(inner))
	table.insert(card, ui.scroll(scroll))
	local f: any = { w_full = true, px = 20, py = 12, gap = 8, justify = "end", items = "center" }
	for _, b in foot do
		table.insert(f, b)
	end
	table.insert(card, ui.div { w_full = true, h = 1, bg = L.border })
	table.insert(card, ui.row(f))
	table.insert(col, ui.column(card))
	return ui.column(col)
end

-- The conflicts table: one block per variable, existing and incoming side
-- by side, its dependencies under it, Use existing / Add renamed.
local function conflicts_body(L: any, conflicts: { any }, choices: any): { Node }
	local out: { Node } = {}
	table.insert(out, ui.row {
		w_full = true,
		gap = 10,
		text(L, "Variable", { size = 11, weight = 600, color = L.muted, grow = 1 }),
		ui.div { w = 150, text(L, "In this file", { size = 11, weight = 600, color = L.muted }) },
		ui.div { w = 150, text(L, "Pasted", { size = 11, weight = 600, color = L.muted }) },
	})
	for _, c in conflicts do
		table.insert(out, ui.component(function(): Node
			local function mode(): string
				local ch = choices:get()[c.name]
				return if ch == "existing" then "existing" else "rename"
			end
			local deps: any = { w_full = true, gap = 4, pl = 12 }
			for _, dep in (c.deps or {}) do
				table.insert(deps, ui.row {
					w_full = true,
					gap = 10,
					items = "start",
					ui.row { grow = 1, min_w = 0, gap = 4, items = "center", ui.div { color = L.faint, shrink = 0, Kit.icon("link", 11) }, text(L, dep.name, { size = 11, color = L.muted }) },
					ui.div { w = 150, values_view(L, c.kind, dep.existing) },
					ui.div { w = 150, values_view(L, c.kind, dep.incoming) },
				})
			end
			return ui.column {
				id = `conflict-{c.name}`,
				w_full = true,
				gap = 6,
				p = 10,
				rounded = 10,
				bg = L.field,
				ui.row {
					w_full = true,
					gap = 10,
					items = "start",
					ui.column {
						grow = 1,
						min_w = 0,
						gap = 2,
						text(L, c.name, { weight = 600 }),
						text(L, c.kind .. (if c.existing_kind and c.existing_kind ~= c.kind then ` (here {c.existing_kind})` else ""), { size = 11, color = L.faint }),
					},
					ui.div { w = 150, values_view(L, c.existing_kind or c.kind, c.existing) },
					ui.div { w = 150, values_view(L, c.kind, c.incoming) },
				},
				if #(c.deps or {}) > 0 then ui.column(deps) else ui.div {},
				ui.row {
					w_full = true,
					gap = 8,
					items = "center",
					Kit.seg(L, {
						value = mode,
						options = {
							{ value = "existing", label = "Use existing", tip = "Keep this file's value" },
							{ value = "rename", label = "Add renamed", tip = "Add the pasted value under a new name" },
						},
						commit = function(v: any)
							local ch = table.clone(choices:peek())
							if v == "existing" then
								ch[c.name] = "existing"
							else
								ch[c.name] = { rename = if type(ch[c.name]) == "table" then ch[c.name].rename else c.suggestion }
							end
							choices:set(ch)
						end,
					}),
					ui.show(function(): boolean
						return mode() == "rename"
					end, ui.div {
						grow = 1,
						min_w = 0,
						Kit.field(L, {
							id = `conflict-{c.name}-name`,
							tip = "New name",
							value = function(): string
								local ch = choices:get()[c.name]
								return if type(ch) == "table" and ch.rename then ch.rename else c.suggestion
							end,
							commit = function(t: string)
								t = string.gsub(t, "^%s*(.-)%s*$", "%1")
								if t ~= "" and string.match(t, "^[%w%-_%./]+$") then
									local ch = table.clone(choices:peek())
									ch[c.name] = { rename = t }
									choices:set(ch)
								else
									toast("That name can't hold a variable", "Use letters, digits, - _ . and /", "danger")
								end
							end,
						}),
					}),
				},
			}
		end)({}))
	end
	return out
end

local function default_choices(conflicts: { any }): any
	local ch = {}
	for _, c in conflicts do
		ch[c.name] = { rename = c.suggestion }
	end
	return ch
end

local function diff_status_chip(L: any, status: string): Node
	if status == "added" then
		return chip(L, "Added", "accent")
	elseif status == "removed" then
		return chip(L, "Removed", "danger")
	elseif status == "changed" then
		return chip(L, "Changed", nil)
	end
	return chip(L, "Same", "muted")
end

local function dialog_node(L: any, source: any, d: any, open_tab: (() -> ())?): Node
	local n = d.n
	local function close_dialog()
		close_n(n)
	end
	if d.kind == "conflicts" or d.kind == "paste" then
		return ui.component(function(): Node
			local conflicts = if d.kind == "paste" then d.plan.conflicts or {} else d.conflicts or {}
			local choices = ui.use_state(default_choices(conflicts))
			local libs = ui.use_state((function()
				local out = {}
				for _, l in (d.plan and d.plan.libraries or {}) do
					out[l.lid] = if l.linked or l.available then "import" else "verbatim"
				end
				return out
			end)())
			local body: { Node } = {}
			if d.kind == "paste" then
				for _, l in d.plan.libraries or {} do
					table.insert(body, ui.component(function(): Node
						return ui.column {
							id = `paste-library-{l.lid}`,
							w_full = true,
							gap = 6,
							p = 10,
							rounded = 10,
							bg = L.field,
							ui.row {
								w_full = true,
								gap = 6,
								items = "center",
								ui.div { color = if l.available or l.linked then L.accent else L.danger, shrink = 0, Kit.icon(if l.available or l.linked then "folder" else "alert", 14) },
								text(L, l.name or l.lid, { weight = 600, grow = 1 }),
								if l.linked then chip(L, "Imported", "muted") elseif l.available then chip(L, `r{l.latest}`, "muted") else chip(L, "Missing", "danger"),
							},
							if l.linked then text(L, "Pasted instances stay linked", { color = L.muted })
							elseif l.available then Kit.seg(L, {
								value = function(): any
									return libs:get()[l.lid]
								end,
								options = {
									{ value = "import", label = `Import {l.name}`, tip = "Keep instances of its components" },
									{ value = "verbatim", label = "Paste copies", tip = "Paste plain copies" },
								},
								commit = function(v: any)
									local x = table.clone(libs:peek())
									x[l.lid] = v
									libs:set(x)
								end,
							})
							else text(L, "Not available here: plain copies are pasted", { color = L.muted }),
						}
					end)({}))
				end
			end
			if #conflicts > 0 then
				if d.kind == "paste" then
					table.insert(body, text(L, "Variable conflicts", { weight = 600 }))
				end
				for _, b in conflicts_body(L, conflicts, choices) do
					table.insert(body, b)
				end
			end
			local title = if d.kind == "paste" then "Paste" else d.title or "Variable conflicts"
			return sheet(close_dialog, L, "library-conflicts", title, 600, body, {
				Kit.button(L, { id = "library-conflicts-cancel", label = "Cancel", on_click = close_dialog }),
				Kit.button(L, { id = "library-conflicts-confirm", label = if d.kind == "paste" then "Paste" else d.confirm or "Continue", kind = "primary", on_click = function()
					local ch = choices:peek()
					local tokens = {}
					for name, v in ch do
						tokens[name] = v
					end
					if d.kind == "paste" then
						finish(n, { tokens = tokens, libraries = libs:peek() })
					else
						finish(n, tokens)
					end
				end }),
			})
		end)({})
	elseif d.kind == "diff" then
		return ui.component(function(): Node
			local diff = d.diff
			local pin = ui.use_state(d.lib.pin == true)
			local body: { Node } = {}
			local back = diff.from and diff.to < diff.from
			local summary: any = {
				w_full = true,
				gap = 6,
				items = "center",
				chip(L, `{diff.changes} change{if diff.changes == 1 then "" else "s"}`, "accent"),
				chip(L, `{diff.impacted} instance{if diff.impacted == 1 then "" else "s"} affected`, nil),
			}
			if (diff.layers or 0) > 0 then
				table.insert(summary, chip(L, `{diff.layers} layer{if diff.layers == 1 then "" else "s"} use changed variables`, nil))
			end
			table.insert(body, ui.row(summary))
			local comps = {}
			for _, c in diff.components do
				if c.status ~= "same" then
					table.insert(comps, c)
				end
			end
			if #comps > 0 then
				table.insert(body, text(L, "Components", { weight = 600 }))
				for _, c in comps do
					table.insert(body, ui.column {
						id = `diff-comp-{c.id}`,
						w_full = true,
						gap = 6,
						p = 10,
						rounded = 10,
						bg = L.field,
						ui.row {
							w_full = true,
							gap = 6,
							items = "center",
							text(L, c.name or c.id, { weight = 600, grow = 1 }),
							if c.instances > 0 then chip(L, `{c.instances} in use`, nil) else ui.div {},
							diff_status_chip(L, c.status),
						},
						ui.row {
							w_full = true,
							gap = 10,
							ui.column { gap = 4, text(L, `Revision {diff.from or "?"}`, { size = 11, color = L.faint }), drawing(L, diff.before and diff.before[c.id], 260, 140) },
							ui.column { gap = 4, text(L, `Revision {diff.to}`, { size = 11, color = L.faint }), drawing(L, diff.after and diff.after[c.id], 260, 140) },
						},
					})
				end
			end
			local toks = {}
			for _, t in diff.tokens do
				if t.status ~= "same" then
					table.insert(toks, t)
				end
			end
			if #toks > 0 then
				table.insert(body, text(L, "Variables", { weight = 600 }))
				for _, t in toks do
					table.insert(body, ui.row {
						id = `diff-var-{t.name}`,
						w_full = true,
						gap = 10,
						p = 8,
						rounded = 8,
						bg = L.field,
						items = "start",
						ui.column {
							grow = 1,
							min_w = 0,
							gap = 2,
							text(L, t.local_name or t.name, { weight = 500 }),
							ui.row { gap = 4, diff_status_chip(L, t.status), if t.layers > 0 then chip(L, `{t.layers} layers`, "muted") else ui.div {}, if t.kept_local then chip(L, "Kept local", "muted", "This file keeps its own value") else ui.div {} },
						},
						ui.div { w = 160, values_view(L, t.kind, t.before) },
						ui.div { w = 160, values_view(L, t.kind, t.after) },
					})
				end
			end
			if #(diff.themes or {}) > 0 then
				table.insert(body, text(L, "Themes", { weight = 600 }))
				for _, th in diff.themes do
					table.insert(body, ui.row { gap = 6, items = "center", text(L, th.axis, { weight = 500 }), chip(L, if th.new then "New axis" else "New modes", "accent"), text(L, table.concat(th.values, ", "), { color = L.muted }) })
				end
			end
			if #(diff.conflicts or {}) > 0 then
				table.insert(body, ui.row { gap = 6, items = "center", ui.div { color = L.danger, Kit.icon("alert", 14) }, text(L, `{#diff.conflicts} variable conflict{if #diff.conflicts == 1 then "" else "s"} to decide next`, { color = L.danger }) })
			end
			if diff.changes == 0 then
				table.insert(body, Kit.empty(L, { icon = "check", title = "No changes" }))
			end
			return sheet(close_dialog, L, "library-diff", `{d.lib.name}: revision {diff.from or "?"} to {diff.to}`, 640, body, {
				ui.div { grow = 1, Kit.check(L, { id = "library-diff-pin", label = `Pin to revision {diff.to}`, get = function(): boolean?
					return pin:get()
				end, set = function(on: boolean)
					pin:set(on)
				end }) },
				Kit.button(L, { id = "library-diff-cancel", label = "Cancel", on_click = close_dialog }),
				Kit.button(L, { id = "library-diff-apply", label = if back then `Roll back to r{diff.to}` elseif diff.from == diff.to then "Reload" else `Update to r{diff.to}`, kind = "primary", on_click = function()
					finish(n, "apply", { pin = pin:peek() })
				end }),
			})
		end)({})
	elseif d.kind == "revisions" then
		local body: { Node } = {}
		for _, r in d.revisions do
			local current = r.rev == d.lib.rev
			table.insert(body, ui.row {
				id = `library-rev-{r.rev}`,
				w_full = true,
				h = 36,
				gap = 8,
				px = 8,
				rounded = 8,
				items = "center",
				bg = L.field,
				text(L, `Revision {r.rev}`, { weight = 600, shrink = 0 }),
				text(L, r.note or os.date("%Y-%m-%d %H:%M", r.at or 0), { color = L.muted, grow = 1 }),
				if current then chip(L, "Current", "accent") else ui.div {},
				if not d.own and not current then Kit.button(L, { label = if r.rev < (d.lib.rev or 0) then "Roll back" else "Review", on_click = function()
					finish(n, r.rev)
				end }) else ui.div {},
				Kit.icon_btn(L, { icon = "download", label = `Save revision {r.rev} as a file`, size = 24, icon_size = 13, color = L.faint, on_click = function()
					close_dialog()
					M.export(source, d.lib, r.rev)
				end }),
			})
		end
		if #d.revisions == 0 then
			table.insert(body, text(L, "No stored revisions", { color = L.faint }))
		end
		return sheet(close_dialog, L, "library-revisions", `{d.lib.name} revisions`, 520, body, {
			Kit.button(L, { label = "Close", on_click = close_dialog }),
		})
	elseif d.kind == "remove" then
		local lib = d.lib
		return sheet(close_dialog, L, "library-remove", "Remove imported library?", 480, {
			text(L, `{lib.instances} instance{if lib.instances == 1 then "" else "s"} and {lib.tokens} variable{if lib.tokens == 1 then "" else "s"} come from {lib.name}`, { truncate = false }),
			text(L, "Detach keeps the layers as they look now. Local copy keeps the components in this file.", { color = L.muted, truncate = false }),
		}, {
			Kit.button(L, { label = "Cancel", on_click = close_dialog }),
			Kit.button(L, { id = "library-remove-substitute", label = "Use local copy", on_click = function()
				finish(n, "substitute")
			end }),
			Kit.button(L, { id = "library-remove-detach", label = "Detach", on_click = function()
				finish(n, "detach")
			end }),
			Kit.button(L, { id = "library-remove-confirm", label = `Remove {lib.name}`, kind = "danger", on_click = function()
				finish(n, "remove")
			end }),
		})
	elseif d.kind == "locate" then
		local lib = d.lib
		local body: { Node } = {
			text(L, if lib.missing then `{lib.name} is missing` else `Relink {lib.name}`, { weight = 600 }),
		}
		local any = false
		for _, group in { d.available, d.kits } do
			for _, a in group do
				if a.lid ~= lib.lid or lib.missing then
					any = true
					table.insert(body, ui.row {
						id = `library-locate-{a.lid}`,
						w_full = true,
						h = 34,
						gap = 8,
						px = 8,
						rounded = 8,
						items = "center",
						bg = L.field,
						ui.div { color = L.muted, shrink = 0, Kit.icon("folder", 14) },
						text(L, a.name, { grow = 1 }),
						if a.lid == lib.lid then chip(L, "Same library", "accent") else ui.div {},
						Kit.button(L, { label = "Use", on_click = function()
							finish(n, "relink", a)
						end }),
					})
				end
			end
		end
		if not any then
			table.insert(body, text(L, "No other libraries here yet", { color = L.faint }))
		end
		return sheet(close_dialog, L, "library-locate", "Locate the missing library?", 520, body, {
			Kit.button(L, { label = "Cancel", on_click = close_dialog }),
			Kit.button(L, { id = "library-locate-substitute", label = "Use local copy", on_click = function()
				finish(n, "substitute")
			end }),
			Kit.button(L, { id = "library-locate-detach", label = "Detach", on_click = function()
				finish(n, "detach")
			end }),
			Kit.button(L, { id = "library-locate-file", label = "Choose file", icon = "folder", kind = "primary", on_click = function()
				finish(n, "file")
			end }),
		})
	elseif d.kind == "publish" then
		return ui.component(function(): Node
			local name = ui.use_state(d.name or "Library")
			local note = ui.use_state("")
			return sheet(close_dialog, L, "library-publish", if d.again then "Publish changes" else "Publish as library", 440, {
				Kit.field(L, { id = "library-publish-name", label = "Name", tip = "Library name", value = function(): string
					return name:get()
				end, commit = function(t: string)
					t = string.gsub(t, "^%s*(.-)%s*$", "%1")
					if t ~= "" then
						name:set(t)
					end
				end }),
				Kit.field(L, { id = "library-publish-note", label = "Note", tip = "What changed", placeholder = "What changed", value = function(): string
					return note:get()
				end, commit = function(t: string)
					note:set(t)
				end }),
			}, {
				Kit.button(L, { label = "Cancel", on_click = close_dialog }),
				Kit.button(L, { id = "library-publish-confirm", label = "Publish", kind = "primary", on_click = function()
					finish(n, name:peek(), if note:peek() ~= "" then note:peek() else nil)
				end }),
			})
		end)({})
	elseif d.kind == "move" then
		return ui.component(function(): Node
			local group = ui.use_state("")
			local body: { Node } = {
				Kit.field(L, { id = "library-move-group", label = "Group", tip = "Group path, for example color/brand", placeholder = "Top level", value = function(): string
					return group:get()
				end, commit = function(t: string)
					group:set((string.gsub(t, "^%s*(.-)%s*$", "%1")))
				end }),
			}
			local row: any = { w_full = true, gap = 4, wrap = true }
			table.insert(row, Kit.button(L, { label = "Top level", h = 24, on_click = function()
				group:set("")
			end }))
			for _, g in d.groups or {} do
				table.insert(row, Kit.button(L, { label = g, h = 24, on_click = function()
					group:set(g)
				end }))
			end
			table.insert(body, ui.row(row))
			return sheet(close_dialog, L, "library-move", if #d.names == 1 then `Move {d.names[1]}` else `Move {#d.names} variables`, 440, body, {
				Kit.button(L, { label = "Cancel", on_click = close_dialog }),
				Kit.button(L, { id = "library-move-confirm", label = "Move", kind = "primary", on_click = function()
					local g = group:peek()
					if g ~= "" and not string.match(g, "^[%w%-_%./]+$") then
						toast("That group can't hold variables", "Use letters, digits, - _ . and /", "danger")
						return
					end
					finish(n, g)
				end }),
			})
		end)({})
	elseif d.kind == "delete" then
		return ui.component(function(): Node
			local how = ui.use_state("bake")
			local repl = ui.use_state(d.others[1])
			local body: { Node } = {
				text(L, if d.used > 0 then `Used {d.used} time{if d.used == 1 then "" else "s"} in this file` else "Not used in this file", { truncate = false }),
			}
			if d.used > 0 then
				table.insert(body, Kit.seg(L, {
					value = function(): any
						return how:get()
					end,
					options = {
						{ value = "bake", label = "Keep values", tip = "Layers keep the current value" },
						{ value = "replace", label = "Use another variable", tip = "Layers point to another variable" },
					},
					commit = function(v: any)
						how:set(v)
					end,
				}))
				if #d.others > 0 then
					table.insert(body, ui.show(function(): boolean
						return how:get() == "replace"
					end, Kit.field(L, { id = "library-delete-replace", label = "With", tip = "Variable to use instead", value = function(): string
						return repl:get() or ""
					end, commit = function(t: string)
						if table.find(d.others, t) then
							repl:set(t)
						else
							toast(`No variable named {t}`, nil, "danger")
						end
					end })))
				end
			end
			return sheet(close_dialog, L, "library-delete", if #d.names == 1 then `Delete {d.names[1]}?` else `Delete {#d.names} variables?`, 440, body, {
				Kit.button(L, { label = "Cancel", on_click = close_dialog }),
				Kit.button(L, { id = "library-delete-confirm", label = "Delete", kind = "danger", on_click = function()
					if how:peek() == "replace" and repl:peek() then
						finish(n, { replace = repl:peek() })
					else
						finish(n, "bake")
					end
				end }),
			})
		end)({})
	end
	return ui.div {}
end

-- The dialogs' layer, mounted once per editor (Shell) over it. It
-- registers the editor (library_nav.luau: two tabs on one Design share
-- one source) so dialogs, the view and "Go to component" stay in it.
-- (lane 13) "Go to component" on a library Instance: its main Component is
-- in a hidden library root, so this tab's Libraries tab opens instead.
-- (M.open_tab: a window-wide target of before, for an older shell that
-- mounts no editor; library_nav uses it only while none is mounted.)
M.open_tab = nil :: (() -> ())?
local legacy_source: any = nil
LNav.legacy = function(_main: string, origin: any): boolean
	local f = M.open_tab
	if not f then
		return false
	end
	local s = if type(origin) == "table" and origin.source then origin.source else legacy_source
	if s then
		M.open(s, "libraries")
	end
	f()
	return true
end

function M.claim_nav(source: any?)
	if source ~= nil and LNav.count() == 0 then
		legacy_source = source
	end
	local ok, Nav = pcall(function()
		return require("./comp_nav")
	end)
	if ok and type(Nav) == "table" then
		LNav.claim(Nav)
	end
end

-- Open the Libraries tab of this editor (an editor view, ctx or source).
function M.show(source: any, view: string?)
	LNav.show(source, view or "libraries")
end

-- The editor view for an extension ctx (palette, menu, inspector, paste).
M.for_ctx = LNav.for_ctx

-- props.editor: the shell's ext_ctx, one per mounted editor (13's
-- reports/13-contract.md "Several Design tabs").
function M.Dialogs(props: { L: any, source: any, open_tab: (() -> ())?, editor: any?, ext: any? }): Node
	local L = props.L
	local key, stop = LNav.mount(props.source, props.open_tab, props.editor or props.ext)
	local source = LNav.editor(key)
	pcall(ui.on_cleanup, function()
		-- (this editor's open dialog goes with it, and its callback)
		local d = LNav.dialog_peek(source)
		if d then
			callbacks[d.n] = nil
		end
		stop()
	end)
	M.claim_nav(source)
	return ui.presence(function(): string
		local d = LNav.dialog_get(source)
		return if d then `{d.kind}{d.n}` else "none"
	end, function(which: string): Node
		if which == "none" then
			return ui.div {}
		end
		local d = LNav.dialog_peek(source)
		if not d then
			return ui.div {}
		end
		return dialog_node(L, source, d, props.open_tab)
	end, { absolute = true, left = 0, top = 0, right = 0 })
end

function M.close(source: any)
	local d = LNav.dialog_peek(source)
	if d then
		close_n(d.n)
	end
end
M.nav = LNav
return M
