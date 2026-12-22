--!strict
local SavedNames = require("./saved_names")
-- Files (lane 03): pure rules shared by the window and the service. No I/O,
-- no `zeron`: error diagnosis, recent lists, dependency plans and a node-id
-- comparison of two design files.
local M = {}

M.RECENT_MAX = 30
M.FOLDERS_MAX = 10
M.SNAPSHOTS_MAX = 4
-- Lane 26's dependency manifest: a ZIP entry, never a loose companion beside a design file.
M.ZIP_MANIFEST = "zeron-dependencies.json"
M.SNAPSHOT_BYTES = 16 * 1024 * 1024

export type Diagnostic = { code: string, title: string, detail: string, actions: { string } }

-- Error text as the host reports it ("path: Permission denied (os error 13)"),
-- our own guard words, or a Lua error with its location. Ordered: the first
-- rule that matches names the problem.
local RULES: { { code: string, pats: { string }, title: string, detail: string, actions: { string } } } = {
	{ code = "changed", pats = { "changed on disk", "file changed" },
	  title = "The file changed on disk",
	  detail = "Another app saved it after you opened it.",
	  actions = { "compare", "overwrite", "reload", "save_as" } },
	{ code = "readonly", pats = { "read%-only", "os error 30", "erofs" },
	  title = "The file is read-only",
	  detail = "Save a copy elsewhere or change its permissions.",
	  actions = { "save_as", "retry" } },
	{ code = "diskfull", pats = { "no space left", "os error 28", "quota", "os error 122", "enospc" },
	  title = "The disk is full",
	  detail = "Free some space, then retry. Your changes are kept in Design Lab.",
	  actions = { "retry", "save_as" } },
	{ code = "permission", pats = { "permission denied", "os error 13", "os error 1%f[%D]", "operation not permitted", "eacces" },
	  title = "No permission to write here",
	  detail = "Choose another folder or change the file's permissions.",
	  actions = { "save_as", "retry" } },
	{ code = "locked", pats = { "resource busy", "os error 16", "text file busy", "os error 26", "would block", "os error 11", "locked" },
	  title = "The file is locked by another app",
	  detail = "Close it there, then retry.",
	  actions = { "retry", "save_as" } },
	{ code = "missing", pats = { "no such file", "os error 2%f[%D]", "not found", "enoent" },
	  title = "The file or its folder is missing",
	  detail = "It was moved, renamed or deleted. Save it again to a location you choose.",
	  actions = { "save_as", "unlink" } },
	{ code = "toolarge", pats = { "too large", "os error 27", "file size" },
	  title = "The file is too large",
	  detail = "Remove large embedded assets or save as a project ZIP.",
	  actions = { "save_as" } },
	{ code = "name", pats = { "name too long", "os error 36", "invalid argument", "os error 22", "invalid name" },
	  title = "The file name is not valid here",
	  detail = "Choose a shorter name without special characters.",
	  actions = { "save_as" } },
	{ code = "folder", pats = { "is a directory", "os error 21", "not a directory", "os error 20" },
	  title = "That location is a folder",
	  detail = "Choose a file name inside it.",
	  actions = { "save_as" } },
	{ code = "link", pats = { "symbolic link" },
	  title = "The file is a link",
	  detail = "Save to the file it points to or to a new file.",
	  actions = { "save_as" } },
	{ code = "grant", pats = { "only files the user picked", "user picked", "not granted" },
	  title = "Confirm where to save",
	  detail = "Design Lab writes only to files you choose in this session.",
	  actions = { "confirm" } },
	{ code = "exists", pats = { "already exists", "os error 17", "file exists" },
	  title = "A file with that name already exists",
	  detail = "Existing assets are kept unchanged.",
	  actions = {} },
}

function M.diagnose(err: any): Diagnostic
	local text = string.lower(tostring(if type(err) == "table" then (err.message or err.error or err[1]) else err))
	for _, r in RULES do
		for _, p in r.pats do
			if string.find(text, p) then
				return { code = r.code, title = r.title, detail = r.detail, actions = table.clone(r.actions) }
			end
		end
	end
	local short = string.gsub(tostring(if type(err) == "table" then (err.message or err.error or "") else err), "^[^:]*:%d+: ", "")
	if #short > 160 then
		short = string.sub(short, 1, 157) .. "..."
	end
	return { code = "unknown", title = "Could not save the file", detail = short, actions = { "retry", "save_as" } }
end

-- ── names and paths ─────────────────────────────────────────────────────

function M.basename(path: string): string
	return string.match(path, "([^/\\]+)[/\\]*$") or path
end

function M.dirname(path: string): string?
	local dir = string.match(path, "^(.*)[/\\][^/\\]+[/\\]*$")
	if dir == "" then
		return "/"
	end
	return dir
end

-- A file name for a design: no folder separators or control characters,
-- trimmed, at most 120 bytes before the extension, ending in `design file`.
function M.design_file_name(name: string?): string
	local n = string.gsub(tostring(name or ""), "[/\\:%*%?\"<>|%c]", "-")
	n = string.gsub(n, "^%s+", "")
	n = string.gsub(n, "[%s%.]+$", "")
	n = string.gsub(n, "%design file$", "")
	if n == "" then
		n = "Untitled design"
	end
	if #n > 120 then
		n = string.sub(n, 1, 120)
		-- never cut a UTF-8 sequence in half
		while #n > 0 and not utf8.len(n) do
			n = string.sub(n, 1, -2)
		end
	end
	return n .. SavedNames.EXT
end

function M.is_design_file(name: string?): boolean
	local n = string.lower(tostring(name or ""))
	return string.sub(n, -4) == SavedNames.EXT or string.sub(n, -9) == (SavedNames.EXT .. ".json")
end

-- A companion beside a design file: one of the folders the file format resolves, one plain name.
local FOLDERS = { images = true, shaders = true, scripts = true, fonts = true }
function M.companion_ok(rel: any): boolean
	if type(rel) ~= "string" or #rel > 255 then
		return false
	end
	rel = string.gsub(rel, "^%./", "")
	local dir, file = string.match(rel, "^([%w_]+)/([^/]+)$")
	if not dir or not file or not FOLDERS[dir] then
		return false
	end
	if string.sub(file, 1, 1) == "." or string.find(file, "[\\:%c]") then
		return false
	end
	return true
end

-- ── what kind of file a drop or a recent entry is ───────────────────────

local KINDS = {
	[SavedNames.KEY] = "design", [(SavedNames.EXT_WORD .. ".json")] = "design", zdesign = "design", zreview = "design",
	svg = "design", html = "design", htm = "design", zip = "design",
	png = "image", jpg = "image", jpeg = "image", webp = "image", gif = "image",
	ttf = "font", otf = "font", woff = "font", woff2 = "font",
	glsl = "shader", frag = "shader",
}
function M.kind_of(name: string?): string?
	local n = string.lower(tostring(name or ""))
	if string.sub(n, -9) == (SavedNames.EXT .. ".json") then
		return "design"
	end
	if string.sub(n, -14) == ".zcapture.json" then
		return "capture" -- lane 20's web capture: data for its import, never a JSON document
	end
	local ext = string.match(n, "%.([%w]+)$")
	if not ext then
		return nil
	end
	return (KINDS :: any)[ext]
end

-- ── recent files and folders ────────────────────────────────────────────

export type Recent = { path: string, name: string, did: string?, at: number, kind: string? }

function M.recent_touch(list: { Recent }?, entry: Recent): { Recent }
	local out: { Recent } = { entry }
	for _, r in list or {} do
		if type(r) == "table" and r.path ~= entry.path and #out < M.RECENT_MAX then
			table.insert(out, r)
		end
	end
	return out
end

function M.recent_remove(list: { Recent }?, path: string): { Recent }
	local out: { Recent } = {}
	for _, r in list or {} do
		if type(r) == "table" and r.path ~= path then
			table.insert(out, r)
		end
	end
	return out
end

-- The folders of recent files, most recent first, plus any extra roots.
function M.recent_folders(list: { Recent }?, extra: { string }?): { string }
	local seen: { [string]: boolean } = {}
	local out: { string } = {}
	local function add(dir: string?)
		if dir and dir ~= "" and not seen[dir] and #out < M.FOLDERS_MAX then
			seen[dir] = true
			table.insert(out, dir)
		end
	end
	for _, r in list or {} do
		if type(r) == "table" and type(r.path) == "string" then
			add(M.dirname(r.path))
		end
	end
	for _, d in extra or {} do
		add(d)
	end
	return out
end

-- ── link state ──────────────────────────────────────────────────────────

-- "local" (no file), "saved", "unsaved", "conflict" (disk changed), "error".
function M.state(link: any, version: number?): string
	if type(link) ~= "table" then
		return "local"
	end
	if link.conflict then
		return "conflict"
	end
	if link.error then
		return "error"
	end
	if version ~= nil and link.synced ~= nil and version ~= link.synced then
		-- autosave held back by the export check: the file keeps its last saved bytes
		return if type(link.paused) == "table" then "paused" else "unsaved"
	end
	return "saved"
end

-- Whether a stat from disk differs from what was last written or read.
-- A missing stat (old host) never claims a change.
function M.stat_changed(link: any, info: any): boolean
	if type(link) ~= "table" or type(info) ~= "table" then
		return false
	end
	if info.exists == false then
		return true
	end
	if link.size ~= nil and info.size ~= nil and link.size ~= info.size then
		return true
	end
	if link.modified ~= nil and info.modified ~= nil and math.abs(link.modified - info.modified) >= 1 then
		return true
	end
	return false
end

-- ── Save As with dependencies ───────────────────────────────────────────

-- assets: { {name, key?|text?} } that the export can supply; missing: urls the
-- document names but nothing supplies; existing: { [name] = true } already
-- present beside the target. A plan never overwrites an existing companion.
function M.deps_plan(assets: { any }?, missing: { string }?, existing: { [string]: boolean }?): any
	local plan = { write = {}, keep = {}, refused = {}, missing = {}, bytes = 0 }
	for _, a in assets or {} do
		local name = if type(a) == "table" then a.name else nil
		if not M.companion_ok(name) then
			table.insert(plan.refused, tostring(name))
		elseif existing and existing[name] then
			table.insert(plan.keep, name)
		else
			table.insert(plan.write, a)
			plan.bytes += if type(a.text) == "string" then #a.text elseif type(a.size) == "number" then a.size else 0
		end
	end
	for _, m in missing or {} do
		table.insert(plan.missing, m)
	end
	table.sort(plan.missing)
	return plan
end

-- ── comparing two design files ─────────────────────────────────────────

local function index(doc: any): ({ [string]: string }, { [string]: string }, { string }, { [string]: string })
	local nodes, names, tops, pages = {}, {}, {}, {}
	local enc = function(v: any): string
		-- order-insensitive enough for a change check: sorted keys, children excluded
		local parts = {}
		local function walk(x: any, depth: number)
			if depth > 6 then
				table.insert(parts, "~")
				return
			end
			if type(x) ~= "table" then
				table.insert(parts, tostring(x))
				return
			end
			local keys = {}
			for k in x do
				if k ~= "children" then
					table.insert(keys, tostring(k))
				end
			end
			table.sort(keys)
			table.insert(parts, "{")
			for _, k in keys do
				table.insert(parts, k .. "=")
				local val = x[k]
				if val == nil then
					val = x[tonumber(k) :: any]
				end
				walk(val, depth + 1)
				table.insert(parts, ";")
			end
			table.insert(parts, "}")
		end
		walk(v, 0)
		return table.concat(parts)
	end
	local function visit(n: any, top: boolean)
		if type(n) ~= "table" then
			return
		end
		if type(n.id) == "string" then
			nodes[n.id] = enc(n)
			names[n.id] = tostring(n.name or n.type or n.id)
			if top then
				table.insert(tops, n.id)
			end
		end
		if type(n.children) == "table" then
			for _, c in n.children do
				visit(c, false)
			end
		end
	end
	local roots = if type(doc) == "table" then (if type(doc.children) == "table" then doc.children else doc) else {}
	for _, c in roots do
		visit(c, true)
	end
	for _, p in (if type(doc) == "table" and type(doc.pages) == "table" then doc.pages else {}) do
		if type(p) == "table" and type(p.id) == "string" then
			pages[p.id] = tostring(p.name or p.id)
		end
	end
	return nodes, names, tops, pages
end

-- disk vs here: what the disk copy adds, removes and changes, by node id.
-- Lane 26 export check (`Library.export(...).check`) reduced to what a save needs:
-- nil when there is no check or nothing blocks, else
-- { blocking, status, issues = {text}, losses = {text}, key }. `key` changes when the problems do.
function M.check_issues(check: any): any
	if type(check) ~= "table" then
		return nil
	end
	local issues, losses, keys = {}, {}, {}
	if check.error ~= nil then
		-- lane 26: a check that failed inside is a blocking finding of its own
		table.insert(issues, `Export check failed: {tostring(check.error)}`)
		table.insert(keys, "error")
	end
	for _, dep in (type(check.deps) == "table" and check.deps or {}) :: { any } do
		if type(dep) == "table" and dep.severity == "error" and not dep.accepted then
			local what = `{tostring(dep.kind or "file")} {tostring(dep.ref or dep.key or "")}`
			table.insert(issues, `{what}, {tostring(dep.status or "missing")}`)
			table.insert(keys, tostring(dep.key or what))
		end
	end
	local report = type(check.report) == "table" and check.report or {}
	for _, loss in (type(report.losses) == "table" and report.losses or {}) :: { any } do
		if type(loss) == "table" and type(loss.text) == "string" then
			table.insert(losses, loss.text)
			table.insert(keys, `{tostring(loss.kind)}:{tostring(loss.id)}`)
		end
	end
	local blocking = tonumber(check.blocking) or (#issues + #losses)
	if blocking <= 0 and #issues == 0 and #losses == 0 then
		return nil
	end
	table.sort(keys)
	local function cap(list: { string }): { string }
		if #list <= 20 then
			return list
		end
		local out = table.move(list, 1, 19, 1, {})
		table.insert(out, `{#list - 19} more`)
		return out
	end
	return {
		blocking = math.max(blocking, #issues + #losses),
		status = type(report.status) == "string" and report.status or nil,
		issues = cap(issues),
		losses = cap(losses),
		key = table.concat(keys, "|"),
	}
end

-- What a write needs to hear before it may replace a file: `check_issues`, or, when the export
-- carried no check at all, a blocking "unavailable" record (never treated as clean).
function M.check_gate(check: any): any
	if type(check) ~= "table" then
		return { blocking = 1, unavailable = true, issues = { "Dependency check unavailable" }, losses = {}, key = "unavailable" }
	end
	return M.check_issues(check)
end

function M.compare(disk: any, here: any): any
	local dn, dnames, _, dpages = index(disk)
	local hn, hnames, _, hpages = index(here)
	local added, removed, changed = {}, {}, {}
	for id, enc in dn do
		if hn[id] == nil then
			table.insert(added, dnames[id])
		elseif hn[id] ~= enc then
			table.insert(changed, dnames[id])
		end
	end
	for id in hn do
		if dn[id] == nil then
			table.insert(removed, hnames[id])
		end
	end
	local pages = { added = {}, removed = {}, renamed = {} }
	for id, name in dpages do
		if hpages[id] == nil then
			table.insert(pages.added, name)
		elseif hpages[id] ~= name then
			table.insert(pages.renamed, name)
		end
	end
	for id, name in hpages do
		if dpages[id] == nil then
			table.insert(pages.removed, name)
		end
	end
	for _, l in { added, removed, changed, pages.added, pages.removed, pages.renamed } do
		table.sort(l)
	end
	local same = #added + #removed + #changed + #pages.added + #pages.removed + #pages.renamed == 0
	local summary = {}
	local function say(n: number, word: string)
		if n > 0 then
			table.insert(summary, `{n} {word}`)
		end
	end
	say(#changed, if #changed == 1 then "layer changed" else "layers changed")
	say(#added, if #added == 1 then "layer only on disk" else "layers only on disk")
	say(#removed, if #removed == 1 then "layer only here" else "layers only here")
	say(#pages.added + #pages.removed + #pages.renamed, "page differences")
	return {
		same = same, added = added, removed = removed, changed = changed, pages = pages,
		summary = if same then "No differences" else table.concat(summary, ", "),
	}
end

return M
