local tree_line = require("@self/tree_line")
local control = require("@self/control")
local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local status = require("@self/status")
local ToolDetail = require("@self/tool_detail")
local Markdown = require("@self/markdown")
local locale = require("@self/locale")
local ReplyPicture = require("@self/reply_picture")
local FoldButton = require("@self/fold_button")
local Tooltip = require("@self/tooltip")
local motion = require("@self/motion")
-- (By the alias the shell mounts its host by, as ds/markdown's.)
local Links = require("@ds/links")

export type Kind = "exec" | "read" | "edit" | "write" | "search" | "glob" | "web" | "todo" | "agent" | "thought" | "cloud" | "git"
export type Tool = {
	id: string,
	kind: Kind,
	verb: string,
	subagent: { ref: string, title: string?, status: string? }?,
	target: string?,
	-- A file it read, wrote or edited, by its whole path: its line opens it
	-- (with the group's `open_path`).
	path: string?,
	call: string?,
	call_raw: string?,
	copy_command: string?,
	prose: boolean?,
	live: boolean?,
	added: number?,
	removed: number?,
	failed: boolean?,
	review: { status: string, risk: string?, reason: string? }?,
	output: string?,
	exit_code: number?,
	output_ref: string?,
	output_bytes: number?,
	diff_ref: string?,
	stats: { ToolDetail.Stat }?,
	diff: ToolDetail.Diff?,
	pictures: { { path: string, name: string? } }?,
}

export type Writing = { words: (id: string) -> string?, seeded: () -> boolean }

export type Props = {
	tools: () -> { Tool },
	live: (() -> boolean)?,
	worked: (() -> number?)?,
	summary: (() -> string?)?,
	key: string?,
	body: (() -> Node)?,
	open_subagent: ((sub: any) -> ())?,
	-- Where a file a tool read, wrote or edited opens (its `path`, as a
	-- link: ds/transcript's `open_link`, the chat's panel), and its line's
	-- menu (`link_menu`: Open, Reveal, Copy path). Without it, the line is
	-- only words. `path_tip`: what its tooltip says once the pointer is on it
	-- (the owner knows where the file is: its folder-relative path, that it
	-- is outside the chat's folder), as a string or a promise of one
	-- (`:after`); nothing, or without it, the line says its whole path.
	open_path: ((target: string, mods: Links.Mods?) -> ())?,
	path_menu: ((target: string) -> Links.Menu?)?,
	path_tip: ((target: string) -> any?)?,
	pictures: ReplyPicture.Pictures?,
	thought: Writing?,
	window: Window?,
}

export type Window = { key: string, view: Ref, offset: State<number>, at_end: State<boolean>?, row: Ref? }

local GLYPH: { [Kind]: Icon.Name } = {
	exec = "terminal",
	read = "document",
	edit = "pen",
	write = "document-add",
	search = "search",
	glob = "folder-with-files",
	web = "global",
	todo = "checklist",
	agent = "side-chat",
	thought = "chat-round-line",
	cloud = "cloud",
	git = "git-branch",
}

local TREE = tree_line.TREE
local LOADER = TREE.loader
local TRUNK, BEND, BRANCH_END = TREE.trunk, TREE.bend, TREE.tip
local GLYPH_LEFT, GLYPH_SIZE = TREE.glyph_left, TREE.glyph
local GUTTER = TREE.gutter
local ROW, HEADER = TREE.row, TREE.header
local FOLD = 200
local ENTER: any = { opacity = { 0, 1 }, y = { -6, 0 }, duration = 360, ease = "outExpo" }

local KEPT_MOST = 8192
local MEASURED: { [string]: number } = {}
local kept_count: { [any]: number } = {}
local function kept_set(t: { [string]: any }, k: string, value: any)
	if t[k] == nil then
		local n = (kept_count[t] or 0) + 1
		if n > KEPT_MOST then
			table.clear(t)
			n = 1
		end
		kept_count[t] = n
	end
	t[k] = value
end

local PHRASES: { { kind: Kind, key: string } } = {
	{ kind = "thought", key = "ds.activity.phrase.thought" },
	{ kind = "search", key = "ds.activity.phrase.search" },
	{ kind = "glob", key = "ds.activity.phrase.glob" },
	{ kind = "read", key = "ds.activity.phrase.read" },
	{ kind = "exec", key = "ds.activity.phrase.exec" },
	{ kind = "edit", key = "ds.activity.phrase.edit" },
	{ kind = "write", key = "ds.activity.phrase.write" },
	{ kind = "web", key = "ds.activity.phrase.web" },
	{ kind = "todo", key = "ds.activity.phrase.todo" },
	{ kind = "agent", key = "ds.activity.phrase.agent" },
}

local function summary(tools: { Tool }): string
	local counts: { [string]: number } = {}
	local failed = 0
	for _, t in tools do
		counts[t.kind] = (counts[t.kind] or 0) + 1
		if t.failed then
			failed += 1
		end
	end
	local parts: { string } = {}
	for _, p in PHRASES do
		local n = counts[p.kind]
		if n then
			table.insert(parts, locale.s(p.key, { n = n }))
		end
	end
	if failed > 0 then
		table.insert(parts, locale.s("ds.activity.failed", { n = tostring(failed) }))
	end
	local s = table.concat(parts, " · ")
	return string.upper(string.sub(s, 1, 1)) .. string.sub(s, 2)
end

local function line_of(t: Tool): string
	return (string.gsub(t.target or "", "%s+", " "))
end

local function tool_pictures(now: () -> Tool, shown: ReplyPicture.Pictures): Node
	local function entries(): { ReplyPicture.Entry }
		local out = {}
		for _, it in now().pictures or {} do
			table.insert(out, { src = it.path, alt = it.name or "" })
		end
		return out
	end
	local t = now()
	local group_id = (t :: any)._list_key or t.id or ""
	return ReplyPicture.Thumbs { pictures = shown, items = entries, group = `tool:{group_id}`, set = entries }
end

local Opened = ui.component(function(props: { now: () -> Tool, pictures: ReplyPicture.Pictures? }): Node
	local now = props.now
	local pictures = props.pictures
	return ui.column {
		w_full = true,
		min_w = 0,
		if pictures
			then ui.show(
				function(): boolean
					local list = now().pictures
					return list ~= nil and #list > 0
				end,
				function(): Node
					return ui.div {
						px = "$space.3",
						py = "$space.2",
						tool_pictures(now, pictures),
					}
				end
			)
			else nil,
		ui.show(
			function(): boolean
				return ToolDetail.has(now() :: any)
			end,
			function(): Node
				return ToolDetail.ToolDetail { tool = now :: any, embedded = true }
			end
		),
	}
end)

local function single_line_command(t: Tool): string
	local raw = if type(t.call_raw) == "string" and t.call_raw ~= ""
		then t.call_raw
		elseif type(t.call) == "string" and t.call ~= "" then t.call
		else (t.target or "")
	local nl = string.find(raw, "\n", 1, true)
	local first = if nl then string.sub(raw, 1, nl - 1) else raw
	return (string.gsub(first, "%s+$", ""))
end

local function copy_command_text(t: Tool): string
	if type(t.copy_command) == "string" and t.copy_command ~= "" then
		return t.copy_command
	end
	return ""
end

-- A file's path as a link the row's opener resolves (ds/transcript's
-- `open_link`: an absolute path as a `file://` one, as a reply's link).
local function path_link(path: string): string
	return if string.sub(path, 1, 1) == "/" then "file://" .. path else path
end

-- The tooltip `path_tip` gave for the line the pointer is on (by its tool's
-- id): one at a time, asked once the pointer has rested (as a link's tip is,
-- 250 ms) and cleared as the next comes, so a line never shows another's.
-- `tip_turn` counts the pointer's comings and goings: an answer that arrives
-- for an earlier one (a promise that took long) is let go.
local PATH_TIP = ui.state("activity_path_tip", { id = "", text = nil :: string? })
local TIP_DELAY = 250
local tip_turn = 0

local function ask_tip(id: string, target: string, path_tip: (target: string) -> any?)
	tip_turn += 1
	local mine = tip_turn
	PATH_TIP:set({ id = "", text = nil })
	local function said(text: any)
		if mine == tip_turn and type(text) == "string" and text ~= "" then
			PATH_TIP:set({ id = id, text = text })
		end
	end
	ui.after(TIP_DELAY, function()
		if mine ~= tip_turn then
			return
		end
		local ok, got = pcall(path_tip, target)
		if not ok then
			return
		end
		if type(got) == "table" and type((got :: any).after) == "function" then
			(got :: any):after(said, function() end)
		else
			said(got)
		end
	end)
end

-- The pointer left a line: what was asked for it is let go.
local function drop_tip()
	tip_turn += 1
end

local function target_line(
	now: () -> Tool,
	open_path: ((target: string, mods: Links.Mods?) -> ())?,
	path_menu: ((target: string) -> Links.Menu?)?,
	path_tip: ((target: string) -> any?)?
): Node
	local clip, text = ui.ref(), ui.ref()
	-- A file's line opens the file (the innermost click: the row's own,
	-- which opens its detail, is left to the rest of the row).
	local opens_file = open_path ~= nil and now().path ~= nil
	return ui.row {
		ref = clip,
		shrink = 1,
		min_w = 0,
		overflow = "hidden",
		items = "center",
		fade_x = function()
			local over = (text.width or 0) > (clip.width or 0) + 0.5
			return { 0, if over then 24 else 0 }
		end,
		ui.text {
			function(): string
				return line_of(now())
			end,
			ref = text,
			shrink = 0,
			literal = true,
			font = "$font.mono",
			text_size = "$font.size.sm",
			color = "$text.primary",
			cursor = if opens_file then "pointer" else nil,
			hover = if opens_file then { underline = true, color = "$accent" } else nil,
			underline_offset = if opens_file then 3 else nil,
			-- (Its whole path: the line says only its name; or what its owner
			-- says of it, once it has looked.)
			tooltip = if not opens_file
				then nil
				elseif path_tip then Tooltip {
					function(): string
						local said = PATH_TIP:get()
						local t = now()
						return if said.id == t.id and said.text then said.text else (t.path or "")
					end,
				}
				else now().path,
			on_hover = if opens_file and path_tip
				then function(inside: boolean)
					local t = now()
					if inside and t.path then
						ask_tip(t.id, path_link(t.path), path_tip)
					elseif not inside then
						drop_tip()
					end
				end
				else nil,
			on_click = if opens_file
				then function(e: ClickEvent)
					local path = now().path
					if path and open_path then
						-- (⌘ opens it in its default app, ⌥ shows it in Finder.)
						open_path(path_link(path), Links.mods(e))
					end
				end
				else nil,
			context_menu = if opens_file
				then function(e: PointerEvent): { Node }?
					local path = now().path
					if not path then
						return nil
					end
					local target = path_link(path)
					return Links.menu_for(target, function(): { Links.Entry }?
						local own = if path_menu then path_menu(target) else nil
						if own ~= nil and (Links.later(own) or #(own :: { Links.Entry }) > 0) then
							return own
						end
						return Links.file {
							open = function()
								if open_path then
									open_path(target)
								end
							end,
							path = path,
						}
					end)(e)
				end
				else nil,
		},
	}
end

local BRANCHES: { [string]: any } = {}
local function branch_of(h: number, on: boolean): any
	local k = `{h}:{on}`
	local path = BRANCHES[k]
	if path == nil then
		path = tree_line.branch { x = TRUNK, mid = ROW / 2, tip = BRANCH_END, h = h, bend = BEND, on = on }
		kept_set(BRANCHES, k, path)
	end
	return path
end

local CALLS_OPEN = ui.state("activity_calls_open", {} :: { [string]: boolean })
local GROUPS_CHOSEN = ui.state("activity_groups_chosen", {} :: { [string]: boolean })
local anon_gen = 0

local THOUGHT_LINES = 4
local THOUGHT_FADE = 1.5
local THOUGHT_BUTTON = FoldButton.HEIGHT
local THOUGHT_ROOM = THOUGHT_BUTTON + 6
local THOUGHT_GAP = 12

local GAP = "\n%s*\n"
local EDGE = 64
local function gap_counter(): (text: string) -> number
	local seen, seen_len = "", 0
	local settled, from = 0, 1
	local head, tail = "", ""
	local counted = 0
	return function(text: string): number
		if text == seen then
			return counted
		end
		if not (seen_len > 0
			and #text > seen_len
			and string.sub(text, 1, #head) == head
			and string.sub(text, seen_len - #tail + 1, seen_len) == tail)
		then
			settled, from = 0, 1
		end
		local n = settled
		local at = from
		while true do
			local s, e = string.find(text, GAP, at)
			if not s or not e then
				break
			end
			n += 1
			if e < #text then
				settled, from = n, e + 1
			end
			at = e + 1
		end
		local q = #text
		while q >= from do
			local b = string.byte(text, q)
			if b ~= 32 and b ~= 9 and b ~= 10 and b ~= 13 and b ~= 11 and b ~= 12 then
				break
			end
			q -= 1
		end
		from = math.max(from, q + 1)
		seen, seen_len, counted = text, #text, n
		head = string.sub(text, 1, EDGE)
		tail = string.sub(text, math.max(1, #text - EDGE + 1))
		return n
	end
end

local function fallback_identity(t: any): string?
	if type(t.execution_key) == "string" and t.execution_key ~= "" then
		return `exec:{#t.execution_key}:{t.execution_key}`
	end
	if type(t.output_ref) == "string" and t.output_ref ~= "" then
		return `out:{#t.output_ref}:{t.output_ref}`
	end
	if type(t.diff_ref) == "string" and t.diff_ref ~= "" then
		return `diff:{#t.diff_ref}:{t.diff_ref}`
	end
	if type(t.subagent) == "table" and type(t.subagent.ref) == "string" and t.subagent.ref ~= "" then
		return `sub:{#t.subagent.ref}:{t.subagent.ref}`
	end
	return nil
end

type DirtyEntry = {
	ref: any,
	id: any,
	kind: any,
	verb: any,
	target: any,
	call: any,
	out: any,
	diff: any,
	stats: any,
	pictures: any,
	key: string,
}

local function same_row_snapshot(e: DirtyEntry, t: any): boolean
	return e.id == t.id
		and e.kind == t.kind
		and e.verb == t.verb
		and e.target == t.target
		and e.call == t.call
		and e.out == t.output
		and e.diff == t.diff
		and e.stats == t.stats
		and e.pictures == t.pictures
end

local function key_of(t: any): string
	if type(t) ~= "table" then
		return ""
	end
	return (t._list_key or t.id or "") :: string
end

local function thought_row(
	now: () -> Tool,
	below: () -> boolean,
	writing: Writing?,
	group: string?,
	resized: ((size: { w: number, h: number }) -> ())?
): Node
	local id = key_of(now())
	local line = ui.theme.get("zeron.prose.small.line") :: number
	local folded_h = THOUGHT_LINES * line
	local body = ui.ref()
	local function is_open(): boolean
		return CALLS_OPEN:get()[id] == true
	end
	local function set_open(on: boolean)
		local all = table.clone(CALLS_OPEN:peek())
		all[id] = on
		CALLS_OPEN:set(all)
	end
	local function live(): boolean
		return now().live == true
	end
	local function words(): string
		local arriving = if writing then writing.words(id) else nil
		return arriving or now().call or now().verb
	end
	local long = ui.computed(function(): boolean
		return (body.height or 0) > folded_h + 0.5
	end)
	local function folded(): boolean
		return long:get() and not is_open()
	end
	local gaps = gap_counter()
	local function lines(): number
		return math.max(1, math.floor(((body.height or 0) - gaps(words()) * THOUGHT_GAP) / line + 0.5))
	end
	local function window(): number
		if (body.height or 0) <= 0 and not is_open() then
			return folded_h
		end
		return if folded() then folded_h else 1e6
	end
	local function rise(): number
		return 0
	end
	local function fade(): { number }
		if not folded() then
			return { 0, 0 }
		end
		local px = line * THOUGHT_FADE
		return { 0, px }
	end
	local function label(): string
		return if is_open() then locale.s("ds.activity.show_fewer_lines") else locale.s("ds.activity.show_all_lines", { n = tostring(lines()) })
	end
	return ui.column {
		w_full = true,
		relative = true,
		class = "thought",
		on_resize = resized,
		ui.canvas {
			absolute = true,
			left = 0,
			top = 0,
			bottom = 0,
			w = TRUNK + 1,
			pointer_events = "none",
			draw = function(c, _, h)
				if below() then
					c:rect(TRUNK - 0.5, 0, 1, h, "$zeron.tree")
				end
			end,
		},
		ui.div {
			w_full = true,
			min_w = 0,
			pl = ui.raw(GUTTER, "where a tool's words start, past the tree's gutter"),
			py = ui.raw((ROW - line) / 2, "the first line's middle on the branch, as a tool's line is"),
			ui.column {
				relative = true,
				w_full = true,
				min_w = 0,
				ui.column {
					class = "thought-words",
					w_full = true,
					min_w = 0,
					overflow = "hidden",
					max_h = window,
					layout = "height",
					layout_clip = true,
					layout_duration = 260,
					layout_ease = "outQuart",
					fade = fade,
					ui.column {
						ref = body,
						class = "thought-body",
						w_full = true,
						min_w = 0,
						shrink = 0,
						y = rise,
						Markdown {
							text = words,
							key = if now().live then `thought:{group or ""}:{id}` else nil,
							veil = now().live == true,
							veil_seed = if writing then writing.seeded() else nil,
							small = true,
							ink = "$text.secondary",
						},
					},
				},
				ui.div {
					w_full = true,
					shrink = 0,
					h = function(): number
						return if long:get() then THOUGHT_ROOM else 0
					end,
				},
				ui.show(
					long,
					FoldButton.FoldButton {
						label = label,
						open = is_open,
						on_click = function()
							set_open(not is_open())
						end,
						place = { absolute = true, left = 0, bottom = 0 },
					}
				),
			},
		},
	}
end

local OPENS: { [string]: boolean } = { exec = true, read = true, edit = true, write = true, search = true, glob = true, web = true }
local COUNTS: { [string]: boolean } = { edit = true, write = true }

local REVIEW_TONE: { [string]: string } = {
	reviewing = "$text.tertiary",
	approved = "$text.secondary",
	denied = "$danger",
	["timed-out"] = "$warning",
}
local function reviewed(now: () -> Tool): () -> boolean
	return function(): boolean
		return now().review ~= nil
	end
end
local function review_glyph(now: () -> Tool, size: number): Node
	local function review(): any
		return now().review
	end
	return ui.div {
		color = function(): string
			local r = review()
			return if r then REVIEW_TONE[r.status] or "$text.secondary" else "$text.secondary"
		end,
		tooltip = Tooltip {
			function(): string
				local r = review()
				if not r then
					return ""
				end
				local lines = { locale.s(`ds.activity.review.{r.status}`), locale.s(`ds.activity.review.{r.status}_hint`) }
				if r.risk then
					table.insert(lines, locale.s("ds.activity.review.risk", { risk = r.risk }))
				end
				if r.reason then
					table.insert(lines, r.reason)
				end
				return table.concat(lines, "\n")
			end,
		},
		Icon { name = "shield-check", size = size },
	}
end

local function row(
	now: () -> Tool,
	below: () -> boolean,
	running: () -> boolean,
	open_subagent: ((sub: any) -> ())?,
	writing: Writing?,
	group: string?,
	resized: ((size: { w: number, h: number }) -> ())?,
	settled: boolean?,
	pictures: ReplyPicture.Pictures?,
	open_path: ((target: string, mods: Links.Mods?) -> ())?,
	path_menu: ((target: string) -> Links.Menu?)?,
	path_tip: ((target: string) -> any?)?
): Node
	local t = now()
	if t.kind == "thought" then
		return thought_row(now, below, writing, group, resized)
	end
	local function tint(): string
		return if now().failed then "$danger" else "$text.secondary"
	end
	local id = key_of(t)
	local function has_call(): boolean
		return now().call ~= nil
	end
	local function has_detail(): boolean
		return ToolDetail.has(now() :: any)
	end
	local function has_pictures(): boolean
		local list = now().pictures
		return pictures ~= nil and list ~= nil and #list > 0
	end
	local function has_expandable(): boolean
		return has_call() or has_detail() or has_pictures()
	end
	local function showing(): boolean
		if not has_expandable() then
			return false
		end
		return CALLS_OPEN:get()[id] == true
	end
	local function lane(): any
		return if open_subagent then (now() :: any).subagent else nil
	end
	local opens = t.call ~= nil or lane() ~= nil or OPENS[t.kind] == true or has_pictures()
	local verb_text = t.verb or ""
	local label: string | () -> string = if t.target then `{verb_text} {line_of(t)}` else verb_text
	local verb: string | () -> string = verb_text
	if t.kind == "cloud" or t.kind == "git" then
		verb = function(): string
			return now().verb or ""
		end
		label = verb
	end
	if open_subagent and t.kind == "agent" then
		label = function(): string
			local sub = lane()
			if sub then
				return locale.s("ds.activity.open_subagent", { title = sub.title or locale.s("ds.activity.subagent") })
			end
			local n = now()
			local v = n.verb or ""
			return if n.target then `{v} {line_of(n)}` else v
		end
	end
	local function toggle()
		local sub = lane()
		if sub and open_subagent then
			open_subagent(sub)
			return
		end
		if has_expandable() then
			CALLS_OPEN:set_key(id, if showing() then nil else true)
		end
	end
	local function glyph_node(): Node
		return ui.div {
			w = GLYPH_SIZE,
			h = GLYPH_SIZE,
			shrink = 0,
			items = "center",
			justify = "center",
			ui.show(
				reviewed(now),
				function(): Node
					return review_glyph(now, GLYPH_SIZE)
				end,
				function(): Node
					return ui.div {
						color = tint,
						if settled
							then Icon { name = GLYPH[t.kind], size = GLYPH_SIZE }
							else ui.show(
								running,
								function(): Node
									return status.StatusIcon { kind = "working", size = GLYPH_SIZE }
								end,
								function(): Node
									return Icon {
										name = GLYPH[t.kind],
										size = GLYPH_SIZE,
									}
								end
							),
					}
				end
			),
		}
	end
	local function standard_header(): Node
		return ui.button {
			w_full = true,
			min_w = 0,
			h = ROW - 2,
			pl = "$zeron.space.snug",
			pr = "$space.2",
			gap = "$space.2",
			items = "center",
			overflow = "hidden",
			bg = function(): string
				return if showing() then "$surface.base" else "#00000000"
			end,
			hover = if opens then { bg = "$hover" } else { bg = "#00000000" },
			active = if opens then { bg = "$pressed" } else { bg = "#00000000" },
			focusable = opens,
			focus = if opens then control.ring else { border = 0 },
			selectable = false,
			label = label,
			expanded = if opens then showing else nil,
			cursor = if opens then "pointer" else nil,
			on_click = toggle,
			glyph_node(),
			ui.row {
				grow = 1,
				min_w = 0,
				gap = "$space.1",
				items = "center",
				ui.text {
					verb,
					literal = true,
					shrink = 0,
					text_size = "$font.size.sm",
					color = "$text.secondary",
				},
				if t.target
					then target_line(now, open_path, path_menu, path_tip)
					else ui.show(
					function(): boolean
						return now().target ~= nil
					end,
					function(): Node
						return FadeText {
							function(): string
								return line_of(now())
							end,
							literal = true,
							shrink = 1,
							font = "$font.mono",
							text_size = "$font.size.sm",
							color = "$text.primary",
						}
					end
				),
				if COUNTS[t.kind] or t.added ~= nil
					then ui.show(
					function(): boolean
						return now().added ~= nil
					end,
					function(): Node
						return ui.text {
							function(): string
								return `+{now().added or 0}`
							end,
							shrink = 0,
							tabular = true,
							font = "$font.mono",
							text_size = "$font.size.xs",
							color = "$success",
						}
					end
				)
					else nil,
				if COUNTS[t.kind] or t.removed ~= nil
					then ui.show(
					function(): boolean
						local r = now().removed
						return r ~= nil and r > 0
					end,
					function(): Node
						return ui.text {
							function(): string
								return `−{now().removed or 0}`
							end,
							shrink = 0,
							tabular = true,
							font = "$font.mono",
							text_size = "$font.size.xs",
							color = "$danger",
						}
					end
				)
					else nil,
			},
			ui.show(
				function(): boolean
					return lane() == nil and has_expandable()
				end,
				function(): Node
					return ui.div {
						w = 14,
						h = 14,
						shrink = 0,
						items = "center",
						justify = "center",
						color = function(): string
							return if showing() then "$text.secondary" else "$text.tertiary"
						end,
						Icon {
							name = function()
								return if showing() then "alt-arrow-down" else "alt-arrow-right"
							end,
							size = 12,
						},
					}
				end
			),
			ui.show(
				function(): boolean
					return lane() ~= nil
				end,
				function(): Node
					return ui.div {
						w = 14,
						h = 14,
						shrink = 0,
						items = "center",
						justify = "center",
						color = "$text.tertiary",
						Icon { name = "arrow-up-right", size = 12 },
					}
				end
			),
		}
	end
	local function expanded_exec_header(): Node
		return ui.row {
			w_full = true,
			min_w = 0,
			h = ROW - 2,
			pl = "$zeron.space.snug",
			pr = "$space.1",
			gap = "$space.2",
			items = "center",
			bg = "$surface.base",
			ui.row {
				grow = 1,
				min_w = 0,
				gap = "$space.1",
				items = "center",
				ui.button {
					h = 24,
					p = 0,
					gap = "$space.2",
					shrink = 0,
					items = "center",
					rounded = "$radius.sm",
					bg = "#00000000",
					color = "$text.secondary",
					hover = { bg = "#00000000", color = "$text.primary" },
					active = { bg = "#00000000", color = "$text.primary" },
					focus = control.ring,
					selectable = false,
					label = label,
					expanded = true,
					cursor = "pointer",
					on_click = toggle,
					glyph_node(),
					ui.text {
						verb,
						literal = true,
						shrink = 0,
						text_size = "$font.size.sm",
					},
				},
				ui.scroll_x {
					grow = 1,
					min_w = 0,
					fade_x = { 12, 24 },
					fade_overflow = true,
					class = "tool-command-scroll",
					ui.presence(function(): string
						return single_line_command(now())
					end, function(cmd: string): Node
						return ToolDetail.highlighted_node(cmd, "shell", {
							shrink = 0,
							pr = "$space.2",
							color = "$text.primary",
						})
					end),
				},
			},
			ui.row {
				shrink = 0,
				gap = ui.raw(2, "tight icon pair"),
				items = "center",
				selectable = false,
				ui.show(
					function(): boolean
						local c = now().copy_command
						return type(c) == "string" and c ~= ""
					end,
					function(): Node
						return ToolDetail.CopyButton {
							text = function(): string
								return copy_command_text(now())
							end,
							compact = true,
						}
					end
				),
				ui.button {
					label = locale.t("common.close"),
					w = 22,
					h = 22,
					p = 0,
					shrink = 0,
					items = "center",
					justify = "center",
					rounded = "$radius.sm",
					bg = "#00000000",
					color = "$text.tertiary",
					hover = { bg = "$hover", color = "$text.primary" },
					active = { bg = "$pressed" },
					focus = control.ring,
					cursor = "pointer",
					selectable = false,
					on_click = toggle,
					Icon { name = "alt-arrow-down", size = 12 },
				},
			},
		}
	end
	return ui.column {
		w_full = true,
		relative = true,
		on_resize = resized,
		ui.canvas {
			absolute = true,
			left = 0,
			top = 0,
			bottom = 0,
			w = BRANCH_END + 1,
			pointer_events = "none",
			draw = function(c, _, h)
				c:fill(branch_of(h, below()), "$zeron.tree")
			end,
		},
		ui.column {
			w_full = true,
			pl = ui.raw(BRANCH_END, "past the tree's branch"),
			pb = function(): string | number
				return if showing() then "$zeron.space.tight" else 0
			end,
			ui.column {
				w_full = true,
				min_w = 0,
				rounded = "$radius.lg",
				overflow = "hidden",
				border = 1,
				border_color = function(): string
					return if showing() then "$zeron.prose.code.edge" else "#00000000"
				end,
				bg = function(): string
					return if showing() then "$zeron.prose.code.bg" else "#00000000"
				end,
				if t.kind == "exec"
					then ui.show(showing, expanded_exec_header, standard_header)
					else standard_header(),
				ui.show(showing, function(): Node
					return Opened { now = now, pictures = pictures }
				end),
			},
		},
	}
end



return ui.component(function(props: Props): Node
	local live = props.live or function()
		return false
	end
	local own = ui.use_state(nil :: boolean?)
	local key = props.key
	local function choice(): boolean?
		return if key then GROUPS_CHOSEN:get()[key] else own:get()
	end
	local function choose(on: boolean)
		if key then
			local all = table.clone(GROUPS_CHOSEN:peek())
			all[key] = on
			GROUPS_CHOSEN:set(all)
		else
			own:set(on)
		end
	end
	local function open(): boolean
		local c = choice()
		if c ~= nil then
			return c
		end
		return live()
	end
	local opened = ui.computed(open)
	local group_key = key or tostring(own)
	local prev_dirty: { DirtyEntry }? = nil
	local tools = ui.computed(function(): { Tool }
		local raw = props.tools()
		if type(raw) ~= "table" then
			prev_dirty = nil
			return {}
		end
		local n_raw = #raw
		if n_raw == 0 then
			prev_dirty = nil
			return raw
		end
		if n_raw == 1 then
			local first = raw[1]
			if type(first) == "table" and type(first.id) == "string" and first.id ~= "" then
				prev_dirty = nil
				return raw
			end
		end
		local id_counts: { [string]: number } = {}
		local dirty = false
		for i = 1, n_raw do
			local t = raw[i]
			if type(t) ~= "table" or type(t.id) ~= "string" or t.id == "" or id_counts[t.id] ~= nil then
				dirty = true
				break
			end
			id_counts[t.id] = 1
		end
		if not dirty then
			prev_dirty = nil
			return raw
		end
		table.clear(id_counts)
		local fb_counts: { [string]: number } = {}
		local rows: { any } = {}
		for i = 1, n_raw do
			local t = raw[i]
			if type(t) == "table" then
				table.insert(rows, t)
				if type(t.id) == "string" and t.id ~= "" then
					id_counts[t.id] = (id_counts[t.id] or 0) + 1
				end
				local fb = fallback_identity(t)
				if fb then
					fb_counts[fb] = (fb_counts[fb] or 0) + 1
				end
			end
		end
		local used_keys: { [string]: boolean } = {}
		local assigned: { [number]: string } = {}
		local pending: { number } = {}
		for i = 1, #rows do
			local t = rows[i]
			if type(t.id) == "string" and t.id ~= "" and id_counts[t.id] == 1 then
				used_keys[t.id] = true
			end
		end
		for i = 1, #rows do
			local t = rows[i]
			if type(t.id) == "string" and t.id ~= "" and id_counts[t.id] == 1 then
				continue
			end
			local fb = fallback_identity(t)
			if fb and fb_counts[fb] == 1 then
				local k = `{group_key}\0fb\0{fb}`
				if not used_keys[k] then
					used_keys[k] = true
					assigned[i] = k
					continue
				end
			end
			table.insert(pending, i)
		end
		local next_dirty: { DirtyEntry } = {}
		if #pending > 0 then
			local prev = prev_dirty
			local prev_used: { [number]: boolean } = {}
			if prev and #prev > 0 then
				local by_ref: { [any]: { number } } = {}
				for pi = 1, #prev do
					local r = prev[pi].ref
					local list = by_ref[r]
					if not list then
						list = {}
						by_ref[r] = list
					end
					table.insert(list, pi)
				end
				local cur_ref_count: { [any]: number } = {}
				for _, idx in pending do
					local r = rows[idx]
					cur_ref_count[r] = (cur_ref_count[r] or 0) + 1
				end
				for _, idx in pending do
					local r = rows[idx]
					local list = by_ref[r]
					if list and #list == 1 and cur_ref_count[r] == 1 then
						local pi = list[1]
						local cand = prev[pi].key
						if not prev_used[pi] and not used_keys[cand] and same_row_snapshot(prev[pi], r) then
							prev_used[pi] = true
							used_keys[cand] = true
							assigned[idx] = cand
						end
					end
				end
			end
			for _, idx in pending do
				local r = rows[idx]
				local k = assigned[idx]
				if not k then
					repeat
						anon_gen += 1
						k = `{group_key}\0__anon:{anon_gen}`
					until not used_keys[k]
					used_keys[k] = true
					assigned[idx] = k
				end
				table.insert(next_dirty, {
					ref = r,
					id = r.id,
					kind = r.kind,
					verb = r.verb,
					target = r.target,
					call = r.call,
					out = r.output,
					diff = r.diff,
					stats = r.stats,
					pictures = r.pictures,
					key = k,
				})
			end
		end
		prev_dirty = if #next_dirty > 0 then next_dirty else nil
		local out: { Tool } = {}
		for i = 1, #rows do
			local t = rows[i]
			local k = assigned[i]
			if k then
				local copy: any = table.clone(t)
				copy._list_key = k
				table.insert(out, copy)
			else
				table.insert(out, t)
			end
		end
		return out
	end)
	local count = ui.computed(function(): number
		return #tools:get()
	end)
	local last_branch = ui.computed(function(): number
		local list = tools:get()
		for i = #list, 1, -1 do
			if list[i].kind ~= "thought" then
				return i
			end
		end
		return 0
	end)
	local title = ui.computed(function(): string
		local given = if props.summary then props.summary() else nil
		local s = given or summary(tools:get())
		local secs = if props.worked then props.worked() else nil
		if secs and not live() then
			return locale.s("ds.activity.worked_for", { secs = tostring(secs), summary = s })
		end
		return s
	end)
	local mounted = ui.use_state(opened:peek())
	local chevron_open = ui.use_state(opened:peek())
	local tree_made = ui.use_state(opened:peek())
	local unfolded = ui.use_state(opened:peek())
	local folding: (() -> ())? = nil
	ui.effect(function()
		local on = opened:get()
		chevron_open:set(on)
		if folding then
			folding()
			folding = nil
		end
		if on then
			ui.batch(function()
				tree_made:set(true)
				mounted:set(true)
			end)
		elseif mounted:peek() then
			folding = ui.after(FOLD, function()
				folding = nil
				mounted:set(false)
			end)
		end
	end)
	local Tree = ui.component(function(_: {}): Node
		local own_key = group_key
		local heights = ui.use_state({} :: { number })
		local listed: { string } = {}
		local arriving: { [string]: boolean } = {}
		local was_mounted = false
		local line = ui.theme.get("zeron.prose.small.line") :: number
		local first_folded = THOUGHT_LINES * line + (ROW - line)
		local function height_of(t: Tool): number
			local h = MEASURED[`{own_key}:{key_of(t)}`]
			local open = CALLS_OPEN:peek()[key_of(t)] == true
			if t.kind ~= "thought" then
				return if open and h then h else ROW
			end
			if h and (open or h <= first_folded) then
				return h
			end
			return first_folded
		end
		ui.effect(function()
			local list = tools:get()
			local m = mounted:get()
			local n = #list
			local same = #listed <= n
				and (#listed == 0 or (key_of(list[1]) == listed[1] and key_of(list[#listed]) == listed[#listed]))
			ui.batch(function()
				if not same then
					heights:set({})
					table.clear(listed)
				end
				for i = #listed + 1, n do
					local t = list[i]
					local tk = key_of(t)
					listed[i] = tk
					if m and was_mounted then
						arriving[tk] = true
					end
					heights:push(height_of(t))
				end
			end)
			was_mounted = m
		end)
		local function row_view(t: Tool?, index: State<number>, item: State<Tool>): Node
			if type(t) ~= "table" then
				return ui.div {}
			end
			local id = key_of(t)
			local function place(): number
				return index:get()
			end
			local function resized(size: { w: number, h: number })
				local k = `{own_key}:{id}`
				local prev = MEASURED[k]
				if prev == nil or math.abs(prev - size.h) >= 0.5 then
					kept_set(MEASURED, k, size.h)
				end
				local i = index:peek()
				local held = heights:peek()[i]
				if held ~= nil and math.abs(held - size.h) >= 0.5 then
					heights:set_key(i, size.h)
				end
			end
			local last: Tool = t
			local function made(): Node
				return row(function(): Tool
					local cur = item:get()
					if type(cur) == "table" then
						last = cur
					end
					return last
				end, function(): boolean
					return place() < last_branch:get()
				end, function(): boolean
					return live() and place() == count:get()
				end, props.open_subagent, props.thought, props.key, resized, place() < count:peek(), props.pictures, props.open_path, props.path_menu, props.path_tip)
			end
			if arriving[id] then
				arriving[id] = nil
				return ui.presence(function(): string
					return "row"
				end, made, { enter = ENTER, initial = true, w_full = true })
			end
			return made()
		end

		return ui.column {
			w_full = true,
			overflow = "hidden",
			layout = "height",
			layout_clip = true,
			layout_duration = FOLD,
			layout_ease = "outQuart",
			max_h = function(): number
				return if opened:get() and unfolded:get() then 1e6 else 0
			end,
			on_mount = function()
				if not unfolded:peek() then
					ui.after(0, function()
						unfolded:set(true)
					end)
				end
			end,
			if props.body
				then ui.presence(function(): string?
					return if mounted:get() then "body" else nil
				end, function(): Node
					return (props.body :: () -> Node)()
				end, { w_full = true })
				else ui.show(
				mounted,
				ui.list {
					w_full = true,
					virtualize = "ancestor",
					data = tools,
					key = key_of,
					heights = heights,
					row = row_view,
				}
			),
		}
	end)

	local working = live()
	return ui.column {
		w_full = true,
		ui.show(
			function()
				return count:get() > 0
			end,
			ui.button {
				label = title,
				expanded = opened,
				selectable = false,
				h = HEADER,
				p = 0,
				bg = "#00000000",
				active = { bg = "#00000000" },
				w_full = true,
				items = "center",
				gap = "$space.2",
				cursor = "pointer",
				color = "$text.secondary",
				hover = { color = "$text.primary", bg = "#00000000" },
				focus = { border = 0 },
				on_click = function()
					choose(not open())
				end,
				on_press = function() end,
				on_release = function() end,
				ui.div {
					w = LOADER,
					h = LOADER,
					shrink = 0,
					items = "center",
					justify = "center",
					if working
						then ui.show(
							live,
							status.StatusIcon { kind = "working", size = LOADER },
							ui.div {
								w = 12,
								h = 12,
								items = "center",
								justify = "center",
								color = "$text.tertiary",
								rotate = motion.spring(chevron_open, { from = 0, to = 90, stiffness = 380, damping = 30 }),
								Icon { name = "alt-arrow-right", size = 12 },
							}
						)
						else ui.div {
							w = 12,
							h = 12,
							items = "center",
							justify = "center",
							color = "$text.tertiary",
							rotate = motion.spring(chevron_open, { from = 0, to = 90, stiffness = 380, damping = 30 }),
							Icon { name = "alt-arrow-right", size = 12 },
						},
				},
				FadeText { title, roll = working, glide = false, grow = 1, text_size = "$font.size.sm" },
			}
		),
		ui.show(tree_made, Tree {}),
	}
end)
