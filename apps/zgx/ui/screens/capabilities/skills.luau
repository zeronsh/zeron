--!strict
-- Capabilities → Skills: the skills a project's agents can load, on the
-- machine the project is on. There's no account-wide list of skills yet: the
-- engine finds them per agent (harness) in a folder, as the composer's `$`
-- does (screens/chat/invocations → the host's chat.invocations → the engine's
-- ListSkills). So the tab asks it for one project at a time, once per agent
-- this app runs, and says which project and machine it covers.
--
-- Where a skill is: on disk, on that machine: the project's own (its
-- .agents/skills, .claude/skills… up to the repository's root), yours (your
-- home folder's, on that machine), a Claude Code plugin's, or built into an
-- agent.

local ds = require("@ds")
local sessions = require("@account/sessions")
local route = require("@app/screens/shell/route")
local store = require("@app/screens/chat/store")
local Invocations = require("@app/screens/chat/invocations")
local parts = require("@app/screens/capabilities/parts")
local machines = require("@app/screens/capabilities/machines")

local M = {}

-- A skill: every file of that name the project's agents load, as one (the
-- first file's description leads; others that differ are kept).
export type File = { path: string, source: string, from: string?, harnesses: { string }, description: string }
export type Skill = {
	key: string,
	name: string,
	label: string,
	description: string,
	others: { string },
	files: { File },
	harnesses: { string },
}
type Found = { key: string, state: string, skills: { Skill }, failed: { string } }

M.project = ui.persist("capabilities_skills_project", nil :: string?)
M.selected = ui.state("capabilities_skill", nil :: string?)
local found = ui.state("capabilities_skills_found", { key = "", state = "idle", skills = {}, failed = {} } :: Found)

local function t(key: string, args: { [string]: any }?): string
	return ui.t(key, args):get()
end

-- The projects the filter leaves: on the machine it names, or all.
local function projects(): { sessions.Project }
	local out: { sessions.Project } = {}
	for _, p in sessions.projects:get() or {} do
		if machines.passes { p.device } then
			table.insert(out, p)
		end
	end
	return out
end

-- The project shown: the one picked, else the one at hand, else the first.
local function project(): sessions.Project?
	local list = projects()
	for _, id in { M.project:get(), (route.project:get() or {} :: any).id } do
		for _, p in list do
			if p.id == id then
				return p
			end
		end
	end
	return list[1]
end

-- The agents this app runs (the composer's catalogue).
local function harnesses(): { { id: string, label: string } }
	local out = {}
	for _, h in (store.catalog:get() :: any).harnesses or {} do
		if type(h.id) == "string" and h.id ~= "" and h.id ~= "mock" then
			table.insert(out, { id = h.id, label = h.label or h.id })
		end
	end
	return out
end

local function label_of(harness: string): string
	for _, h in harnesses() do
		if h.id == harness then
			return h.label
		end
	end
	return harness
end

-- A row's file, from its link (`[$name](zeron-invoke:<hex of its JSON>)`).
local function path_of(link: string): string?
	local hex = string.match(link, "zeron%-invoke:(%x+)")
	if not hex then
		return nil
	end
	local text = string.gsub(hex, "%x%x", function(h: string): string
		return string.char(tonumber(h, 16) :: number)
	end)
	local ok, v = pcall(ui.json.decode, text)
	return if ok and type(v) == "table" and type(v.path) == "string" then v.path else nil
end

local function home_of(path: string): string?
	return string.match(path, "^(/Users/[^/]+)/")
		or string.match(path, "^(/home/[^/]+)/")
		or string.match(path, "^(/root)/")
end

-- Shown with your home folder as ~.
function M.short(path: string): string
	local home = home_of(path)
	return if home then "~" .. string.sub(path, #home + 1) else path
end

-- Where it comes from: the project's, yours, a plugin's, or an agent's own.
local function source_of(path: string, name: string, root: string?): (string, string?)
	if string.match(path, "^[%w%-]+%-skill:") then
		return "builtin", nil
	end
	if string.find(path, "/.claude/plugins/", 1, true) then
		return "plugin", string.match(name, "^([^:]+):")
	end
	if root and string.sub(path, 1, #root + 1) == root .. "/" then
		return "project", nil
	end
	local home = home_of(path)
	if home and string.sub(path, #home + 1, #home + 2) == "/." then
		return "yours", nil
	end
	return "project", nil
end

local function source_words(f: File): string
	if f.source == "builtin" then
		return t("capabilities.skills.source.builtin", { agent = label_of(f.harnesses[1] or "") })
	elseif f.source == "plugin" then
		return if f.from
			then t("capabilities.skills.source.plugin_named", { plugin = f.from })
			else t("capabilities.skills.source.plugin")
	elseif f.source == "yours" then
		return t("capabilities.skills.source.yours")
	end
	return t("capabilities.skills.source.project")
end

-- Where its files come from, each source once ("Yours, This project").
local function sources(s: Skill): string
	local seen: { string } = {}
	for _, f in s.files do
		local w = source_words(f)
		if not table.find(seen, w) then
			table.insert(seen, w)
		end
	end
	return parts.listed(seen)
end

local function names_of(harness_ids: { string }): string
	local names: { string } = {}
	for _, h in harness_ids do
		table.insert(names, label_of(h))
	end
	return parts.listed(names)
end

local function loaded_by(s: Skill): string
	return names_of(s.harnesses)
end

-- Ask each agent for the project's skills, and keep them by name: a skill two
-- agents load, or two files of one name, is one row.
local function load(p: sessions.Project, list: { { id: string, label: string } }, key: string)
	local by: { [string]: Skill } = {}
	local order: { string } = {}
	local failed: { string } = {}
	local left = #list
	found:set { key = key, state = "loading", skills = found:peek().skills, failed = {} }
	local function settle()
		left -= 1
		if left > 0 or found:peek().key ~= key then
			return
		end
		local skills: { Skill } = {}
		for _, k in order do
			table.insert(skills, by[k])
		end
		table.sort(skills, function(a: Skill, b: Skill): boolean
			return string.lower(a.label) < string.lower(b.label)
		end)
		found:set {
			key = key,
			state = if #failed == #list and #list > 0 then "failed" else "ready",
			skills = skills,
			failed = failed,
		}
	end
	if left == 0 then
		found:set { key = key, state = "ready", skills = {}, failed = {} }
		return
	end
	for _, h in list do
		local ok, asked = pcall(Invocations.read, h.id, { space = p.id, device = p.device } :: Invocations.Target)
		if not ok or not asked then
			table.insert(failed, h.id)
			settle()
			continue
		end
		asked:after(function(got: any)
			for _, r in (if type(got) == "table" and type(got.rows) == "table" then got.rows else {}) :: { any } do
				if r.kind ~= "skill" or type(r.name) ~= "string" then
					continue
				end
				local path = path_of(r.link or "") or ""
				local source, from = source_of(path, r.name, p.path)
				local description = r.detail or ""
				local tail = " — " .. path
				if path ~= "" and string.sub(description, -#tail) == tail then
					description = string.sub(description, 1, #description - #tail)
				elseif description == path then
					description = ""
				end
				local k = string.lower(r.name)
				local s = by[k]
				if not s then
					s = {
						key = k,
						name = r.name,
						label = r.label or r.name,
						description = description,
						others = {},
						files = {},
						harnesses = {},
					}
					by[k] = s
					table.insert(order, k)
				end
				local sk = s :: Skill
				if not table.find(sk.harnesses, h.id) then
					table.insert(sk.harnesses, h.id)
				end
				local file: File? = nil
				for _, f in sk.files do
					if f.path == path and (source ~= "builtin" or f.harnesses[1] == h.id) then
						file = f
					end
				end
				if file then
					if not table.find(file.harnesses, h.id) then
						table.insert(file.harnesses, h.id)
					end
				else
					table.insert(
						sk.files,
						{ path = path, source = source, from = from, harnesses = { h.id }, description = description }
					)
				end
				if sk.description == "" then
					sk.description = description
				elseif
					description ~= ""
					and description ~= sk.description
					and not table.find(sk.others, description)
				then
					table.insert(sk.others, description)
				end
			end
			settle()
		end, function(_: any)
			table.insert(failed, h.id)
			settle()
		end)
	end
end

local function key_now(): string?
	local p = project()
	local list = harnesses()
	if not p or #list == 0 then
		return nil
	end
	local ids: { string } = {}
	for _, h in list do
		table.insert(ids, h.id)
	end
	return `{p.id}|{p.device}|{table.concat(ids, ",")}`
end

local function refresh()
	local p = project()
	local key = key_now()
	if p and key then
		load(p, harnesses(), key)
	end
end

local function all(): { Skill }
	local f = found:get()
	return if f.key == key_now() then f.skills else {}
end

local function skills(): { Skill }
	local out: { Skill } = {}
	for _, s in all() do
		if parts.matches(s.label, s.description) then
			table.insert(out, s)
		end
	end
	return out
end

local function skill(key: string?): Skill?
	for _, s in all() do
		if s.key == key then
			return s
		end
	end
	return nil
end

-- Its page: kept as the row to come back to.
local function open(key: string)
	M.selected:set(key)
	parts.restore:set(`skills|{key}`)
	route.capability("skills", key)
end

local function Mark(size: number): Node
	return ui.row {
		w = size,
		h = size,
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = "$radius.lg",
		bg = "$zeron.secondary.bg",
		color = "$text.secondary",
		aria_hidden = true,
		ds.Icon { name = "magic-stick", size = 16 },
	}
end

-- Where its files are, said short: one file's folder, or how many.
local function files_line(s: Skill): string
	if #s.files == 1 then
		local f = s.files[1]
		return if f.source == "builtin" then source_words(f) else `{source_words(f)} · {M.short(f.path)}`
	end
	return t("capabilities.skills.files_line", { sources = sources(s), n = #s.files })
end

local function SkillRow(now: State<Skill>): Node
	local key = now:peek().key
	return parts.Row {
		key = `skills|{key}`,
		class = "capability-row skill-row",
		selected = function(): boolean
			return M.selected:get() == key
		end,
		on_focus = function()
			M.selected:set(key)
		end,
		on_open = function()
			open(key)
		end,
		lead = Mark(28),
		name = function(): string
			return now:get().label
		end,
		line = function(): string
			local s = now:get()
			return if s.description ~= "" then s.description else files_line(s)
		end,
		where = function(): string
			local p = project()
			return if p then machines.name(p.device) else ""
		end,
		state = ui.text {
			function(): string
				return loaded_by(now:get())
			end,
			class = "skill-harnesses",
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			color = "$text.secondary",
		},
	}
end

-- What it covers, said plainly: which project, on which machine.
local function covers(): string
	local p = project()
	if not p then
		return ""
	end
	return t("capabilities.skills.covers", { project = p.name, machine = machines.name(p.device) })
end

local function picker(): Node
	local chosen = ui.state("capabilities_skills_pick", "")
	ui.effect(function()
		local p = project()
		local id = if p then p.id else ""
		if chosen:peek() ~= id then
			chosen:set(id)
		end
	end)
	return ui.row {
		gap = "$space.2",
		items = "center",
		shrink = 0,
		ds.Select {
			value = chosen,
			name = ui.t("capabilities.skills.project"),
			size = "sm",
			options = function(): { any }
				local out = {}
				for _, p in projects() do
					table.insert(out, { value = p.id, label = p.name, description = machines.name(p.device) })
				end
				return out
			end,
			on_change = function(id: any)
				M.project:set(id)
				M.selected:set(nil)
			end,
		},
		ds.IconButton {
			icon = "refresh",
			label = ui.t("capabilities.skills.look_again"),
			size = "sm",
			tone = "quiet",
			on_click = refresh,
		},
	}
end

-- The list: one project's skills on its machine, said plainly.
function M.List(): Node
	local list = ui.computed(skills)
	return ui.show(function(): boolean
		return #projects() > 0
	end, function(): Node
		return parts.List {
			tab = "skills",
			label = ui.t("capabilities.tabs.skills"),
			search = ui.t("capabilities.skills.search"),
			tools = picker(),
			parts.Group {
				title = covers,
				count = function(): number
					return #list:get()
				end,
				ui.show(
					function(): boolean
						return #list:get() == 0
					end,
					parts.Hint(function(): string
						local f = found:get()
						if f.key ~= key_now() or f.state == "loading" then
							return t("capabilities.skills.looking")
						elseif f.state == "failed" then
							return t("capabilities.skills.failed")
						end
						if parts.query:get() ~= "" then
							return t("capabilities.no_match", { query = parts.query:get() })
						end
						return t("capabilities.skills.none")
					end)
				),
				parts.Each(list, function(s: Skill): string
					return s.key
				end, SkillRow),
			},
			ds.Hint {
				px = "$space.1",
				function(): string
					local f = found:get()
					local missed: { string } = {}
					for _, h in (if f.key == key_now() then f.failed else {}) :: { string } do
						table.insert(missed, label_of(h))
					end
					if #missed > 0 and f.state ~= "failed" then
						return t("capabilities.skills.scope_missed", { agents = parts.listed(missed) })
					end
					return t("capabilities.skills.scope")
				end,
			},
		}
	end, function(): Node
		return parts.Nothing {
			icon = "folder",
			title = ui.t("capabilities.skills.no_projects"),
			body = ui.t("capabilities.skills.no_projects_body"),
		}
	end)
end

-- One file behind a skill: its path, where it comes from, which agents load it.
local function FileRow(now: State<File>): Node
	return ui.column {
		w_full = true,
		px = "$space.4",
		py = "$space.3",
		gap = "$zeron.space.hair",
		class = "skill-file",
		ui.text {
			function(): string
				local f = now:get()
				return if f.source == "builtin" then source_words(f) else M.short(f.path)
			end,
			font = "$font.mono",
			text_size = "$font.size.sm",
			line_height = "$font.line.md",
			color = "$text.primary",
			wrap = true,
			selectable = true,
		},
		ui.text {
			function(): string
				local f = now:get()
				return t("capabilities.skills.file_line", { source = source_words(f), agents = names_of(f.harnesses) })
			end,
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			color = "$text.secondary",
			wrap = true,
		},
	}
end

local function SkillDetail(props: { key: string }): Node
	local function get(): Skill?
		return skill(props.key)
	end
	local function field(f: (s: Skill) -> string): () -> string
		return function(): string
			local s = get()
			return if s then f(s) else ""
		end
	end
	local files = ui.computed(function(): { File }
		local s = get()
		return if s then s.files else {}
	end)
	local others = ui.computed(function(): { string }
		local s = get()
		return if s then s.others else {}
	end)
	return ui.column {
		id = "skill-detail",
		w_full = true,
		gap = "$space.6",
		parts.Head {
			lead = Mark(48),
			name = field(function(s: Skill): string
				return s.label
			end),
			line = field(function(s: Skill): string
				return if s.description ~= "" then s.description else t("capabilities.skills.no_description")
			end),
		},
		parts.Section {
			title = ui.t("capabilities.skills.about"),
			parts.Fact {
				label = ui.t("capabilities.skills.in_chat"),
				mono = true,
				value = field(function(s: Skill): string
					return "$" .. s.name
				end),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.skills.from"),
				value = field(sources),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.skills.loaded_by"),
				value = field(loaded_by),
			},
		},
		parts.Section {
			title = function(): string
				return t("capabilities.skills.files", { n = #files:get() })
			end,
			parts.Each(files, function(f: File): string
				return `{f.path}|{f.harnesses[1] or ""}`
			end, FileRow),
		},
		parts.Section {
			title = ui.t("capabilities.skills.others"),
			description = ui.t("capabilities.skills.others_body"),
			shown = function(): boolean
				return #others:get() > 0
			end,
			parts.Each(others, function(d: string): string
				return d
			end, function(now: State<string>): Node
				return ui.column {
					w_full = true,
					px = "$space.4",
					py = "$space.3",
					ui.text {
						now,
						text_size = "$font.size.md",
						line_height = "$font.line.md",
						color = "$text.primary",
						wrap = true,
						selectable = true,
					},
				}
			end),
		},
		parts.Section {
			title = ui.t("capabilities.where.title"),
			parts.Fact {
				label = ui.t("capabilities.where.available"),
				value = function(): string
					local p = project()
					return if p then machines.name(p.device) else ""
				end,
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.skills.for"),
				value = field(function(s: Skill): string
					local p = project()
					local reach: { string } = {}
					for _, f in s.files do
						local w
						if f.source == "project" then
							w = t("capabilities.skills.for_project", { project = if p then p.name else "" })
						elseif f.source == "yours" then
							w = t(
								"capabilities.skills.for_yours",
								{ machine = if p then machines.name(p.device) else "" }
							)
						elseif f.source == "plugin" then
							w = t("capabilities.skills.for_plugin")
						else
							w = t("capabilities.skills.for_builtin")
						end
						if not table.find(reach, w) then
							table.insert(reach, w)
						end
					end
					return parts.listed(reach)
				end),
			},
		},
	}
end

function M.Exists(key: string): boolean
	return skill(key) ~= nil
end

-- A skill's page; nil when it's gone (or not loaded yet for this project).
function M.Detail(key: string): Node?
	return if skill(key) then SkillDetail { key = key } else nil
end

-- (Asked again as the project, its machine or the agents change, never while
-- they don't.)
function M.Mount(): { Node }
	if (store.catalog:peek() :: any).state == "looking" then
		store.load_catalog()
	end
	ui.effect(function()
		local key = key_now()
		if key and found:peek().key ~= key then
			ui.after(0, refresh)
		end
	end)
	return {}
end

-- (For the page's head: how many this project's agents can load.)
function M.count(): number
	return #all()
end

return M
