--!nonstrict
local SavedNames = require("../../engine/saved_names")
-- Lane 26: the file format export check. Before a design file or project ZIP is written the
-- Lab asks the service for the dependency graph and the loss report; when a
-- dependency is missing or something was lost since import, a panel under
-- the export buttons lists it with repairs (relink, accept, undo) and lets
-- the person export anyway. Also a palette entry and a selection inspector.
local ui = require("../pointer").ui
local Kit = require("../kit")
local Look = require("../look")
local zeron = require("../../zeron")("design-lab")

local M = {}

local KIND_ICON = {
	image = "image", shader = "sparkles", script = "code", ["font-file"] = "text", font = "text",
	["icon-library"] = "icon", library = "component", component = "instance", texture = "external",
}
local NOUN = {
	image = "Image", shader = "Shader", script = "Script", ["font-file"] = "Font file", font = "Font",
	["icon-library"] = "Icons", library = "Library", component = "Component", texture = "Remote",
}
local STATUS = {
	bundled = "Bundled", linked = "Linked", library = "From library", zip = "Zip only", available = "Available", remote = "Remote",
	substitute = "Substitute", missing = "Missing", unloaded = "Not loaded", broken = "Broken", restricted = "Restricted", excluded = "Left out", ["local"] = "Not in ZIP", omitted = "Not saved", unreadable = "Unreadable",
}
local REPORT = {
	passthrough = "Original bytes", clean = "No changes", edited = "Edited", lossy = "Losses", new = "New document", unknown = "Unchecked",
}

local opens: { [string]: any } = {}
local results: { [string]: any } = {}
local formats: { [string]: any } = {}
local busy = ui.state(("lab" .. SavedNames.EXT .. "_check.busy"), false)
local show_all = ui.state(("lab" .. SavedNames.EXT .. "_check.all"), false)
local pending: { [string]: any } = {}
local listening = false

local function per(did: string, store: { [string]: any }, prefix: string, default: any): any
	local s = store[did]
	if not s then
		s = ui.state(prefix .. did, default)
		store[did] = s
	end
	return s
end
local function open_of(did: string): any
	return per(did, opens, ("lab" .. SavedNames.EXT .. "_check.open."), false)
end
local function result_of(did: string): any
	return per(did, results, ("lab" .. SavedNames.EXT .. "_check.result."), nil)
end
local function format_of(did: string): any
	return per(did, formats, ("lab" .. SavedNames.EXT .. "_check.format."), (SavedNames.KEY .. "-project"))
end
local failures: { [string]: any } = {}
local function failure_of(did: string): any
	return per(did, failures, ("lab" .. SavedNames.EXT .. "_check.failure."), nil)
end

local function toast(title: string, body: string?, tone: string?)
	local ok, Toast = pcall(function()
		return require("../toast")
	end)
	if ok and type(Toast) == "table" and Toast.show then
		Toast.show({ title = title, body = body, tone = tone :: any })
	else
		zeron.toast(if body then title .. ": " .. body else title)
	end
end

local function listen()
	if listening then
		return
	end
	listening = true
	local service = zeron.service()
	service:on("design_file_check", function(e: any)
		if type(e) == "table" and type(e.did) == "string" and results[e.did] and results[e.did]:peek() then
			M.refresh(e.did)
		end
	end)
end

-- Fetch the check for `did` in `format` (file or project).
-- `done(check)` gets nil when the check failed; the panel shows why.
function M.refresh(did: string, format: string?, done: ((any?) -> ())?)
	listen()
	local fmt = format or format_of(did):peek()
	format_of(did):set(fmt)
	busy:set(true)
	zeron.service():call("design_file_check", { did = did, format = fmt }, { timeout = 120 }):after(function(check: any)
		busy:set(false)
		failure_of(did):set(nil)
		result_of(did):set(check)
		if done then
			done(check)
		end
	end, function(err: any)
		busy:set(false)
		local why = (tostring(err):gsub("^bad_params: ", ""))
		failure_of(did):set(why)
		toast("the file format check failed", why, "danger")
		if done then
			done(nil)
		end
	end)
end

local function repair(did: string, args: any)
	args.did = did
	args.format = format_of(did):peek()
	busy:set(true)
	zeron.service():call("design_file_repair", args, { timeout = 120 }):after(function(out: any)
		busy:set(false)
		if out.check then
			result_of(did):set(out.check)
		end
		if out.done then
			toast(out.done)
		end
	end, function(err: any)
		busy:set(false)
		toast("Repair failed", (tostring(err):gsub("^bad_params: ", "")), "danger")
	end)
end

-- Pick a replacement file for a missing image, shader or script. Only its
-- bytes go to the Lab database; the original file is left as it is.
function M.relink(did: string, dep: any)
	local kind = dep.kind
	ui.open_files({ title = "Relink " .. dep.ref }):after(function(files: any)
		local f = files and files[1]
		if not f then
			return
		end
		local name = string.lower(if type(f) == "table" then (f.name or "") else tostring(f))
		if kind == "image" then
			if not (name:match("%.png$") or name:match("%.jpe?g$") or name:match("%.webp$") or name:match("%.gif$")) then
				toast("Relink failed", "Choose a PNG, JPEG, WebP or GIF image", "danger")
				return
			end
			require("../assets").read_base64(f, function(b64: string?)
				if not b64 then
					toast("Relink failed", "The image could not be read", "danger")
					return
				end
				zeron.service():call("image_put", { base64 = b64 }, { timeout = 60 }):after(function(img: any)
					repair(did, { action = "relink", url = dep.ref, kind = "image", key = img.key })
				end, function(err: any)
					toast("Relink failed", tostring(err), "danger")
				end)
			end)
		else
			local want = if kind == "shader" then "%.glsl$" else "%.js$"
			if not name:match(want) and not (kind == "shader" and name:match("%.frag$")) then
				toast("Relink failed", if kind == "shader" then "Choose a GLSL file" else "Choose a JavaScript file", "danger")
				return
			end
			ui.read_file(f):after(function(text: string)
				repair(did, { action = "relink", url = dep.ref, kind = kind, text = text })
			end, function(err: any)
				toast("Relink failed", tostring(err), "danger")
			end)
		end
	end, function(err: any)
		toast("Relink failed", tostring(err), "danger")
	end)
end

local function chip(L: any, dep: any): Node
	local bad = dep.severity == "error"
	local warn = dep.severity == "warn"
	local label = if dep.accepted then "Accepted" else (STATUS[dep.status] or dep.status)
	return ui.div {
		shrink = 0, h = 20, px = 6, rounded = 5, items = "center",
		bg = if bad then L.field elseif warn then L.agent_soft else L.accent_soft,
		ui.text { label, text_size = 11, weight = 500, font = Look.UI,
			color = if bad then L.danger elseif warn then L.agent_fg else L.accent_fg },
	}
end

local function dep_row(L: any, did: string, dep: any, compact: boolean?): Node
	local actions = {}
	for _, fix in dep.fixes or {} do
		if fix == "relink" and not dep.accepted then
			table.insert(actions, Kit.icon_btn(L, { id = `file-check-relink-{dep.key}`, icon = "link", label = "Relink " .. dep.ref,
				on_click = function()
					M.relink(did, dep)
				end }))
		elseif fix == "locate" and not dep.accepted then
			table.insert(actions, Kit.icon_btn(L, { id = `file-check-locate-{dep.key}`, icon = "folder", label = "Locate library " .. dep.ref,
				on_click = function()
					toast("Locate " .. dep.ref, dep.uri and ("Relink " .. dep.uri .. " in Libraries") or "Relink it in Libraries")
				end }))
		elseif fix == "accept" then
			table.insert(actions, Kit.icon_btn(L, {
				id = `file-check-accept-{dep.key}`,
				icon = if dep.accepted then "undo" else "check",
				label = if dep.accepted then "Restore warning for " .. dep.ref else "Accept " .. dep.ref,
				on_click = function()
					repair(did, { action = if dep.accepted then "unaccept" else "accept", dep = dep.key })
				end,
			}))
		end
	end
	local uses = if dep.count and dep.count > 0 then `{dep.count} use{if dep.count == 1 then "" else "s"}` else ""
	local r: any = {
		id = `file-check-dep-{dep.key}`, w_full = true, h = 32, gap = 8, items = "center",
		ui.div { w = 16, shrink = 0, color = L.muted, Kit.icon(KIND_ICON[dep.kind] or "info", 14) },
		ui.column {
			grow = 1, min_w = 0, gap = 0,
			Kit.text(L, dep.ref, { size = 12, truncate = true }),
			Kit.text(L, if type(dep.reason) == "string" then dep.reason
				else (NOUN[dep.kind] or dep.kind) .. (if uses ~= "" and not compact then "  " .. uses else ""), { size = 11, color = L.faint, truncate = true }),
		},
		chip(L, dep),
	}
	for _, a in actions do
		table.insert(r, a)
	end
	return ui.row(r)
end

local function title_case(s: string): string
	return s:sub(1, 1):upper() .. s:sub(2)
end

-- The panel body: format, dependencies, changes, export.
local SEVERITY = { error = 1, warn = 2, ok = 3 }

local function body(L: any, source: any, save: any): Node
	local did = source.did
	do
		local check = result_of(did):peek()
		local fmt = format_of(did):peek()
		local working = busy:peek()
		local all = show_all:peek()
		local col: any = { id = "file-check-panel", w_full = true, gap = 10, p = 14, font = Look.UI }
		local head: any = { w_full = true, items = "center", gap = 8, Kit.text(L, "the file format export", { size = 13, weight = 600, grow = 1 }) }
		if check and check.report then
			local lossy = check.report.status == "lossy"
			table.insert(head, ui.div {
				shrink = 0, h = 20, px = 6, rounded = 5, items = "center",
				bg = if lossy then L.field else L.accent_soft,
				ui.text { REPORT[check.report.status] or check.report.status, text_size = 11, weight = 500, font = Look.UI,
					color = if lossy then L.danger else L.accent_fg },
			})
		end
		table.insert(head, Kit.icon_btn(L, { id = "file-check-refresh", icon = "refresh", label = "Check again", on_click = function()
			M.refresh(did)
		end }))
		table.insert(head, Kit.icon_btn(L, { id = "file-check-close", icon = "x", label = "Close", on_click = function()
			open_of(did):set(false)
		end }))
		head = ui.row(head)
		table.insert(col, head)
		table.insert(col, Kit.seg(L, {
			value = function()
				return format_of(did):get()
			end,
			options = { { value = SavedNames.KEY, label = SavedNames.EXT, tip = "design file" }, { value = (SavedNames.KEY .. "-project"), label = ".zip", tip = "design project with assets" } },
			commit = function(v: any)
				if v ~= format_of(did):peek() then
					M.refresh(did, v)
				end
			end,
		}))
		local failure = failure_of(did):peek()
		if failure then
			table.insert(col, Kit.text(L, "Check failed: " .. failure, { color = L.danger }))
		end
		if not check then
			if not failure then
				table.insert(col, Kit.text(L, if working then "Checking" else "Not checked", { color = L.muted }))
			end
			table.insert(col, ui.row { w_full = true, items = "center", ui.div { grow = 1 },
				Kit.button(L, { id = "file-check-export", label = "Export anyway", icon = "download", disabled = working,
					on_click = function()
						open_of(did):set(false)
						save(source, fmt, true)
					end }) })
			return ui.column(col)
		end
		if check.error then
			table.insert(col, Kit.text(L, "Check failed: " .. tostring(check.error), { color = L.danger }))
		end
		-- dependencies
		local s = check.summary or { total = 0, error = 0, warn = 0 }
		local rows, shown = {}, {}
		for _, dep in check.deps or {} do
			if all or dep.severity ~= "ok" or dep.accepted then
				table.insert(shown, dep)
			end
		end
		table.sort(shown, function(a: any, b: any): boolean
			local x, y = SEVERITY[a.severity] or 3, SEVERITY[b.severity] or 3
			if x ~= y then
				return x < y
			end
			return a.key < b.key
		end)
		for _, dep in shown do
			table.insert(rows, dep_row(L, did, dep))
		end
		local count_line = `{s.total} {if s.total == 1 then "dependency" else "dependencies"}`
		if s.error > 0 then
			count_line ..= `, {s.error} to repair`
		end
		if s.warn > 0 then
			count_line ..= `, {s.warn} {if s.warn == 1 then "warning" else "warnings"}`
		end
		table.insert(col, ui.row {
			w_full = true, items = "center", gap = 8,
			Kit.text(L, count_line, { size = 12, weight = 600, grow = 1, truncate = true }),
			Kit.check(L, { id = "file-check-all", label = "All", get = function()
				return show_all:get()
			end, set = function(on: boolean)
				show_all:set(on)
			end }),
		})
		if #rows > 0 then
			table.insert(col, ui.scroll { id = "file-check-deps", w_full = true, h = math.min(#rows * 32, 224),
				ui.column { w_full = true, gap = 0, table.unpack(rows) } })
		end
		-- changes since import
		local rep = check.report or { lines = {}, losses = {} }
		if rep.status ~= "passthrough" and rep.status ~= "new" then
			table.insert(col, Kit.text(L, "Changes since import", { size = 12, weight = 600 }))
			if #rep.lines == 0 then
				table.insert(col, Kit.text(L, "None", { color = L.muted }))
			end
			local lines = {}
			for i, line in rep.lines do
				local loss = rep.tones and rep.tones[i] == "loss"
				table.insert(lines, Kit.text(L, line, { size = 12, color = if loss then L.danger else L.fg, truncate = true }))
			end
			if #lines > 0 then
				table.insert(col, ui.scroll { id = "file-check-losses", w_full = true, h = math.min(#lines * 18, 144),
					ui.column { w_full = true, gap = 2, table.unpack(lines) } })
			end
			if rep.visual then
				table.insert(col, Kit.text(L, if rep.visual.error then "Layout comparison unavailable"
					else `{rep.visual.checked} layers compared, {rep.visual.drift} moved without an edit`, { size = 11, color = L.faint, truncate = true }))
			end
		end
		-- actions
		local blocking = (check.blocking or 0) > 0
		table.insert(col, ui.row {
			w_full = true, items = "center", gap = 6,
			Kit.button(L, { id = "file-check-undo", label = "Undo repair", icon = "undo", kind = "ghost", disabled = (check.undo or 0) == 0,
				on_click = function()
					repair(did, { action = "undo" })
				end }),
			ui.div { grow = 1 },
			Kit.button(L, { id = "file-check-export", label = if blocking then "Export anyway" else "Export", icon = "download",
				kind = if blocking then "secondary" else "primary", disabled = working,
				on_click = function()
					open_of(did):set(false)
					save(source, fmt, true)
				end }),
		})
		return ui.column(col)
	end
end

-- Rebuilt whenever the check, the format, the filter or the busy flag change.
local function panel(L: any, source: any, save: any): Node
	local did = source.did
	return ui.presence(function(): string
		return `{tostring(result_of(did):get())}|{format_of(did):get()}|{show_all:get()}|{busy:get()}|{failure_of(did):get()}`
	end, function(): Node
		return body(L, source, save)
	end, { w_full = true })
end

-- Wraps the title bar's export buttons in the panel's popover.
function M.around(source: any, _Kit: any, L: any, _Look: any, row: Node, save: any): Node
	if type(source) ~= "table" or type(source.did) ~= "string" or type(save) ~= "function" then
		return row
	end
	return ui.popover {
		open = open_of(source.did),
		autofocus = false,
		focus_home = true,
		label = "the file format export check",
		placement = { side = "bottom", align = "end", offset = 8 },
		anchor = ui.div { id = "file-check-anchor", shrink = 0, row },
		w = 340,
		p = 0,
		rounded = 12,
		bg = L.pop,
		border = 1,
		border_color = L.border,
		shadow = L.pop_shadow,
		build = function(): Node
			return panel(L, source, save)
		end,
	}
end

function M.open(source: any, format: string?)
	local did = source.did
	M.refresh(did, format)
	open_of(did):set(true)
end

-- Called by lab.save before a file export: proceeds straight away when
-- nothing is missing and nothing was lost, otherwise opens the panel.
-- Returns true when it took over the save.
function M.gate(source: any, format: string, save: any): boolean
	if format ~= SavedNames.KEY and format ~= (SavedNames.KEY .. "-project") then
		return false
	end
	if type(source) ~= "table" or type(source.did) ~= "string" then
		return false
	end
	local did = source.did
	if pending[did] then
		return true
	end
	pending[did] = true
	-- Open at once: "Checking" until the service answers.
	result_of(did):set(nil)
	open_of(did):set(true)
	M.refresh(did, format, function(check: any?)
		pending[did] = nil
		if not check then
			-- The panel says what failed and still offers the export.
			return
		elseif check.error == nil and type(check.blocking) == "number" and check.blocking == 0 then
			open_of(did):set(false)
			save(source, format, true)
		elseif check.error ~= nil then
			toast("Export check failed", tostring(check.error), "danger")
		else
			local s = check.summary or { error = 0 }
			local losses = check.report and #check.report.losses or 0
			toast("Review before export", if s.error > 0 and losses > 0 then `{s.error} missing, {losses} lost`
				elseif s.error > 0 then `{s.error} missing` else `{losses} lost since import`)
		end
	end)
	return true
end

-- ── extension points ────────────────────────────────────────────────────

M.id = "26-file-fidelity"

function M.actions(ctx: any, add: any)
	add({ section = "Export", label = "Check the file format export", icon = "alert", run = function()
		M.open(ctx.source, (SavedNames.KEY .. "-project"))
	end })
	add({ section = "Export", label = "Undo last the file format repair", icon = "undo",
		why = function()
			local r = results[ctx.source.did] and results[ctx.source.did]:peek()
			return if r and (r.undo or 0) > 0 then nil else "No repair to undo"
		end,
		run = function()
			repair(ctx.source.did, { action = "undo" })
		end })
end

-- The selection's dependencies, from the last check.
local function selection_rows(L: any, did: string, check: any, ids: { string }): { Node }
	local want = {}
	for _, id in ids do
		want[id] = true
	end
	local rows = {}
	for _, dep in (check and check.deps) or {} do
		for _, use in dep.uses or {} do
			if want[use] then
				table.insert(rows, dep_row(L, did, dep, true))
				break
			end
		end
		if #rows >= 6 then
			break
		end
	end
	return rows
end

function M.inspector(ctx: any, ids: { string }): Node?
	if #ids == 0 or type(ctx.source.did) ~= "string" then
		return nil
	end
	local did = ctx.source.did
	if #selection_rows(ctx.L, did, result_of(did):peek(), ids) == 0 then
		return nil
	end
	local chosen = table.clone(ids)
	return Kit.section(ctx.L, "the file format dependencies", {
		Kit.icon_btn(ctx.L, { id = "file-check-inspect-open", icon = "alert", label = "Check the file format export", on_click = function()
			M.open(ctx.source)
		end }),
	}, {
		ui.presence(function(): string
			return tostring(result_of(did):get())
		end, function(): Node
			local rows = selection_rows(ctx.L, did, result_of(did):peek(), chosen)
			return ui.column { id = "file-check-inspector", w_full = true, gap = 0, table.unpack(rows) }
		end, { w_full = true }),
	})
end

M.title_case = title_case

return M
