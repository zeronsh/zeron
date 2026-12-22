--!nonstrict
-- Lane 06 (audit 002): the gallery's views. Drafts, files, shared review
-- copies and library copies apart (engine/p06_designs.luau classifies),
-- sorted by recent edits, name or creation, as cards or as a list with
-- creation and edit times. The choices are kept in the plugin's prefs.

local M = {}

M.KINDS = {
	{ value = "all", label = "All" },
	{ value = "draft", label = "Drafts" },
	{ value = "file", label = "Files" },
	{ value = "shared", label = "Shared" },
	{ value = "library", label = "Library" },
}
M.SORTS = {
	{ value = "recent", label = "Recent" },
	{ value = "name", label = "Name" },
	{ value = "created", label = "Created" },
}
M.VIEWS = {
	{ value = "grid", label = "Grid", icon = "widget" },
	{ value = "list", label = "List", icon = "list" },
}
M.KIND_LABEL = { draft = "Draft", file = "File", shared = "Shared", library = "Library" }
-- List rows per virtual row of the gallery's list (its rows are ROW_H high).
M.PER_ROW = 4

local function allowed(list: { any }, v: any): boolean
	for _, o in list do
		if o.value == v then
			return true
		end
	end
	return false
end

-- A kept choice, or `default` when missing or unknown.
function M.pref(prefs: any, key: string, list: { any }, default: string): string
	local v = if prefs and prefs.get then prefs.get(key) else nil
	return if allowed(list, v) then v else default
end

function M.kind_of(d: any): string
	local k = if type(d) == "table" then d.kind else nil
	return if type(k) == "string" and M.KIND_LABEL[k] then k else "draft"
end

function M.filter(list: { any }, kind: string): { any }
	if kind == "all" or not M.KIND_LABEL[kind] then
		return list
	end
	local out = {}
	for _, d in list do
		if M.kind_of(d) == kind then
			table.insert(out, d)
		end
	end
	return out
end

local function last(d: any): number
	return math.max(tonumber(d.updated) or 0, tonumber(d.opened) or 0)
end

-- In place. "recent" keeps the service's order (most recent first) but is
-- applied again so a filtered list stays stable.
function M.sort(list: { any }, how: string)
	local function name(d: any): string
		return string.lower(tostring(d.name or ""))
	end
	if how == "name" then
		table.sort(list, function(a, b)
			if name(a) == name(b) then
				return tostring(a.did) < tostring(b.did)
			end
			return name(a) < name(b)
		end)
	elseif how == "created" then
		table.sort(list, function(a, b)
			local ca, cb = tonumber(a.created) or 0, tonumber(b.created) or 0
			if ca == cb then
				return tostring(a.did) < tostring(b.did)
			end
			return ca > cb
		end)
	else
		table.sort(list, function(a, b)
			local la, lb = last(a), last(b)
			if la == lb then
				return tostring(a.did) < tostring(b.did)
			end
			return la > lb
		end)
	end
end

-- Counts per kind (for the filter's labels).
function M.counts(list: { any }): { [string]: number }
	local c = { all = #list, draft = 0, file = 0, shared = 0, library = 0 }
	for _, d in list do
		local k = M.kind_of(d)
		c[k] += 1
	end
	return c
end

function M.nomatch(query: string, kind: string): string
	local label = "designs"
	for _, o in M.KINDS do
		if o.value == kind and kind ~= "all" then
			label = string.lower(o.label)
		end
	end
	if query ~= "" then
		return `No {label} match “{query}”`
	end
	return `No {label} yet`
end

-- "3d ago" style text for a time, via the design system's clock (`ago`,
-- `since`: ds/status), or "" when unknown.
function M.when(t: any, ago: any, since: any, prefix: string): string
	local n = tonumber(t) or 0
	if n <= 0 or not ago or not since then
		return ""
	end
	local a = ago(since(n))
	if a == "now" or a == "" then
		return `{prefix} just now`
	end
	return `{prefix} {a} ago`
end

-- ── UI (only built inside the gallery, where `ui` exists) ────────────────

-- The search row's extra controls: what to show, and grid or list.
function M.controls(Tabs: any, kind: any, view: any, prefs: any, counts: any): { any }
	local opts = {}
	for _, o in M.KINDS do
		table.insert(opts, {
			value = o.value,
			label = o.label,
			count = function(): number
				local c = counts:get()
				return c[o.value] or 0
			end,
		})
	end
	return {
		Tabs {
			id = "dp-gallery-kind",
			value = kind,
			size = "sm",
			label = "Show",
			options = opts,
			on_change = function(v: any)
				if prefs then
					prefs.set("gallery_kind", v)
				end
			end,
		},
		ui.div { grow = 1 },
		Tabs {
			id = "dp-gallery-view",
			value = view,
			size = "sm",
			label = "View",
			options = M.VIEWS,
			on_change = function(v: any)
				if prefs then
					prefs.set("gallery_view", v)
				end
			end,
		},
	}
end

-- One list row: a small picture, the name, its kind, the file it came
-- from, when made and last edited; click opens, right click the menu.
function M.list_row(o: any, d: any): Node
	local ctx, panel, renaming = o.ctx, o.panel, o.renaming
	local row = { id = d.did, title = if type(d.name) == "string" and d.name ~= "" then d.name else "Design" }
	local kind = M.kind_of(d)
	local body = ui.row {
		class = "dp-gallery-row",
		id = `dp-gallery-row-{d.did}`,
		role = "button",
		label = `Open design {row.title}`,
		focusable = true,
		cursor = "pointer",
		w_full = true,
		h = 44,
		px = "$space.2",
		gap = "$space.3",
		items = "center",
		rounded = "$radius.md",
		hover = { bg = "$zeron.secondary.bg" },
		on_click = function()
			ctx.open(row.id, row.title, panel)
		end,
		on_key = function(e: any): boolean?
			if (e.key == "Enter" or e.key == " ") and not (e.cmd or e.ctrl or e.alt) then
				ctx.open(row.id, row.title, panel)
				return true
			end
			return nil
		end,
		o.mini(d),
		ui.presence(function(): string
			return if renaming:get() == row.id then "rename" else "name"
		end, function(which: string): Node
			if which == "rename" then
				return ui.div { grow = 1, min_w = 0, h = 22, ctx.RenameField(row, renaming, false) }
			end
			return ui.column {
				grow = 1,
				min_w = 0,
				gap = 0,
				o.FadeText { row.title, w_full = true, min_w = 0, text_size = "$font.size.md", weight = "$font.weight.medium", color = "$text.primary" },
				ui.text {
					if type(d.file) == "string" and d.file ~= "" then d.file else M.KIND_LABEL[kind],
					text_size = "$font.size.sm",
					color = "$text.tertiary",
					truncate = true,
					w_full = true,
				},
			}
		end, { grow = 1, min_w = 0 }),
		ui.div {
			shrink = 0,
			px = "$space.2",
			h = 20,
			rounded = "$radius.sm",
			bg = "$zeron.secondary.bg",
			items = "center",
			justify = "center",
			ui.text { M.KIND_LABEL[kind], text_size = "$font.size.sm", color = "$text.secondary" },
		},
		ui.text { M.when(d.created, o.ago, o.since, "Created"), w = 128, shrink = 0, text_size = "$font.size.sm", color = "$text.tertiary", truncate = true },
		ui.text { M.when(last(d), o.ago, o.since, "Edited"), w = 128, shrink = 0, text_size = "$font.size.sm", color = "$text.tertiary", truncate = true },
	}
	return o.ContextMenu {
		label = "Design actions",
		w_full = true,
		items = function(): { any }?
			return ctx.design_menu(row, panel, renaming)
		end,
		body,
	}
end

-- Up to PER_ROW list rows stacked in one of the gallery's virtual rows.
function M.list_block(o: any, items: { any }, h: number): Node
	local col: any = { w_full = true, h = h, gap = 4 }
	for _, d in items do
		table.insert(col, M.list_row(o, d))
	end
	return ui.column(col)
end

return M
