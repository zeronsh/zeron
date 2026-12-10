--!strict

local Changes = require("@ds/git_changes")
local git = require("@ds/git")
local material = require("@ds/material")
local toolbar = require("@ds/toolbar")
local Badge = require("@ds/badge")
local FadeText = require("@ds/fade_text")
local IconButton = require("@ds/icon_button").IconButton
local ToggleButton = require("@ds/toggle_button")
local SearchField = require("@ds/search_field")
local EmptyState = require("@ds/empty_state")
local Button = require("@ds/button")
local Rail = require("@ds/rail")
local Tooltip = require("@ds/tooltip")
local ContextMenu = require("@ds/context_menu")
local ListRow = require("@ds/list_row").ListRow
local motion = require("@ds/motion") :: any
local Dialog = require("@ds/dialog").Dialog
local TextField = require("@ds/text_field")
local Icon = require("@ds/icon")
local people = require("@ds/people")
local progress = require("@ds/progress")
local banner = require("@ds/banner")
local skeleton = require("@ds/skeleton")
local control = require("@ds/control")
local sizes = require("@ds/sizes")
local Divider = require("@ds/layout").Divider
local graph = require("./graph")
local Text = require("@ds/text") :: any

local ROW, LANE, DOT, STROKE, MAX_LANES = 30, 12, 3, 1.5, 8
local FOCUS_STROKE, NODE_GROW, DIM, ROW_DIM = 2.25, 0.75, 0.24, 0.6
local NODE_HIT, LINE_HIT = 8.5, 5.5
local GRAPH_SHARE, COMPACT_W, COMPACT_ENTER, COMPACT_EXIT = 0.34, 48, 160, 184

export type Geometry = { spacing: number, compact: boolean, rail: boolean }
export type Around = { above: number?, below: boolean }

export type Focus = {
	path: State<number?>,
	active: State<boolean>,
	graph: (owner: string, color: number?) -> (),
	row: (owner: string, color: number?) -> (),
}
local SHA_WIDTH = 520
local HUES = {
	"$accent",
	"$zeron.visual.series.teal",
	"$zeron.visual.series.violet",
	"$zeron.visual.series.amber",
	"$zeron.visual.series.rose",
	"$zeron.visual.series.sky",
}
local function hue(n: number): string
	return HUES[(n % #HUES) + 1]
end

local function when_short(at: number): string
	local s = math.max(0, os.time() - at)
	if s < 60 then
		return "now"
	elseif s < 3600 then
		return `{s // 60}m`
	elseif s < 86400 then
		return `{s // 3600}h`
	elseif s < 7 * 86400 then
		return `{s // 86400}d`
	end
	local same_year = os.date("%Y", at) == os.date("%Y")
	local day = (string.gsub(os.date("%d", at) :: string, "^0", ""))
	return if same_year then `{os.date("%b", at)} {day}` else `{os.date("%b", at)} {day}, {os.date("%Y", at)}`
end
local function when_whole(at: number): string
	local day = (string.gsub(os.date("%d", at) :: string, "^0", ""))
	return `{os.date("%a", at)}, {os.date("%b", at)} {day}, {os.date("%Y %H:%M", at)}`
end

type Ref = { kind: string, name: string }
local function refs_of(raw: { string }?, remotes: { string }?): { Ref }
	local out: { Ref } = {}
	local remote: { [string]: boolean }? = nil
	if remotes then
		remote = {}
		for _, r in remotes do
			(remote :: { [string]: boolean })[r] = true
		end
	end
	local function is_remote(r: string): boolean
		return if remote then remote[r] == true else string.find(r, "/", 1, true) ~= nil
	end
	local locals: { [string]: boolean } = {}
	for _, r in raw or {} do
		local head = string.match(r, "^HEAD %-> (.+)$")
		if head then
			locals[head] = true
		elseif r ~= "HEAD" and not string.match(r, "^tag: ") and not is_remote(r) then
			locals[r] = true
		end
	end
	for _, r in raw or {} do
		local head = string.match(r, "^HEAD %-> (.+)$")
		local tag = string.match(r, "^tag: (.+)$")
		if head then
			table.insert(out, 1, { kind = "head", name = head })
		elseif tag then
			table.insert(out, { kind = "tag", name = tag })
		elseif r == "HEAD" then
			continue
		else
			local remote_of = if is_remote(r) then string.match(r, "^[^/]+/(.+)$") else nil
			if remote_of and locals[remote_of] then
				continue
			end
			table.insert(out, { kind = if is_remote(r) then "remote" else "branch", name = r })
		end
	end
	return out
end

local function is_head(raw: { string }?): boolean
	for _, r in raw or {} do
		if r == "HEAD" or string.match(r, "^HEAD %-> ") then
			return true
		end
	end
	return false
end

return function(zeron: any, Repo: any, words: any)
	local function chip(r: Ref, max_w: number?): Node
		if r.kind == "head" then
			return Badge.Badge { r.name, icon = "git-branch", tone = "accent", max_w = max_w, tooltip = zeron.s("history.ref_head", { name = r.name }), tooltip_delay = 350 }
		elseif r.kind == "tag" then
			return Badge.Badge { r.name, icon = "tag", tone = "warning", max_w = max_w, tooltip = zeron.s("history.ref_tag", { name = r.name }), tooltip_delay = 350 }
		elseif r.kind == "remote" then
			return Badge.Badge { r.name, icon = "cloud", tone = "info", max_w = max_w, tooltip = zeron.s("history.ref_remote", { name = r.name }), tooltip_delay = 350 }
		end
		return Badge.Badge { r.name, icon = "git-branch", max_w = max_w, tooltip = zeron.s("history.ref_branch", { name = r.name }), tooltip_delay = 350 }
	end
	local function more_badge(refs: { Ref }, hidden: number): Node
		local lines: { string } = {}
		for i = #refs - hidden + 1, #refs do
			local r = refs[i]
			local kind = if r.kind == "tag" then "tag" elseif r.kind == "remote" then "remote" else "branch"
			table.insert(lines, zeron.s(`history.ref_line.{kind}`, { name = r.name }))
		end
		return Badge.Badge {
			`+{hidden}`,
			class = "git-ref-more",
			tooltip = table.concat(lines, "\n"),
			tooltip_delay = 350,
			label = zeron.s("history.ref_more", { n = hidden }),
		}
	end

	local function chips(raw: { string }?, most: number?, remotes: { string }?): { Node }
		local refs = refs_of(raw, remotes)
		local keep = most or 2
		local out: { Node } = {}
		for i, r in refs do
			if i > keep then
				table.insert(out, more_badge(refs, #refs - keep))
				break
			end
			table.insert(out, chip(r))
		end
		return out
	end

	local function lane_x(lane: number, g: Geometry): number
		local spacing = if g.compact then LANE else g.spacing
		local at = if g.compact then 1 else lane
		return 3 + (at - 0.5) * spacing
	end
	local function graph_w(lanes: number, g: Geometry): number
		return if g.compact then LANE + 6 else lanes * g.spacing + 6
	end

	local function draw_row(c: any, h: number, row: graph.Row, lanes: number, head: boolean, only: number?, stroke: number, dot: number, g: Geometry, around: Around)
		-- The head's ring stands clear of its lines: they stop at its edge,
		-- so whatever is under the row (the card's glass, a hover) shows
		-- between. One radius lit or not, the lit ring on the one under it.
		local ringed = head and (g.compact or row.col <= lanes)
		if ringed then
			local cx, cy, r = lane_x(row.col, g), h / 2, DOT + 2.5
			c:clip(
				ui.path():rect(-1, -1, graph_w(lanes, g) + 2, h + 2):move(cx + r, cy):arc(cx, cy, r, 0, -360):close()
			)
		end
		if g.compact then
			local x = lane_x(1, g)
			if g.rail and around.above ~= nil and (only == nil or around.above == only) then
				c:line(x, 0, x, h / 2, hue(around.above :: number), stroke)
			end
			if g.rail and around.below and (only == nil or row.color == only) then
				c:line(x, h / 2, x, h, hue(row.color), stroke)
			end
		else
			for _, l in row.lines do
				if l.a > lanes or l.b > lanes or (only ~= nil and l.color ~= only) then
					continue
				end
				local x1, y1, x2, y2 = lane_x(l.a, g), l.from * h, lane_x(l.b, g), l.to * h
				local ink = hue(l.color)
				if x1 == x2 then
					c:line(x1, y1, x2, y2, ink, stroke)
				else
					local mid = (y1 + y2) / 2
					c:stroke(ui.path():move(x1, y1):cubic(x1, mid, x2, mid, x2, y2), ink, stroke, { cap = "round" })
				end
			end
		end
		if ringed then
			c:restore()
		end
		if (g.compact or row.col <= lanes) and (only == nil or row.color == only) then
			local cx, cy = lane_x(row.col, g), h / 2
			local ink = hue(row.color)
			if head then
				c:stroke(ui.path():arc(cx, cy, DOT + 2, 0, 360), ink, 1)
			end
			c:circle(cx, cy, dot, ink)
		end
	end

	local function from_segment(px: number, py: number, x1: number, y1: number, x2: number, y2: number): number
		local dx, dy = x2 - x1, y2 - y1
		local len = dx * dx + dy * dy
		local t = if len > 0 then math.clamp(((px - x1) * dx + (py - y1) * dy) / len, 0, 1) else 0
		local qx, qy = x1 + t * dx - px, y1 + t * dy - py
		return math.sqrt(qx * qx + qy * qy)
	end

	local function hit(row: graph.Row, lanes: number, x: number, y: number, h: number, g: Geometry): number?
		if g.compact then
			return if math.abs(x - lane_x(1, g)) <= LINE_HIT then row.color else nil
		end
		if row.col <= lanes then
			local dx, dy = x - lane_x(row.col, g), y - h / 2
			if dx * dx + dy * dy <= NODE_HIT * NODE_HIT then
				return row.color
			end
		end
		local best, best_d = nil :: number?, LINE_HIT
		for _, l in row.lines do
			if l.a > lanes or l.b > lanes then
				continue
			end
			local x1, y1, x2, y2 = lane_x(l.a, g), l.from * h, lane_x(l.b, g), l.to * h
			local d = math.huge
			if x1 == x2 then
				d = from_segment(x, y, x1, y1, x2, y2)
			else
				local mid = (y1 + y2) / 2
				local px, py = x1, y1
				for k = 1, 10 do
					local t = k / 10
					local u = 1 - t
					local qx = u * u * u * x1 + 3 * u * u * t * x1 + 3 * u * t * t * x2 + t * t * t * x2
					local qy = u * u * u * y1 + 3 * u * u * t * mid + 3 * u * t * t * mid + t * t * t * y2
					d = math.min(d, from_segment(x, y, px, py, qx, qy))
					px, py = qx, qy
				end
			end
			if d <= best_d then
				best, best_d = l.color, d
			end
		end
		return best
	end

	local function cell(row: graph.Row, lanes: number, head: boolean, focus: Focus, owner: string, geom: State<Geometry>, around: Around): Node
		local function w(): number
			return graph_w(lanes, geom:get())
		end
		return ui.div {
			class = "git-graph",
			w = w,
			h = ROW,
			shrink = 0,
			relative = true,
			aria_hidden = true,
			on_pointer_move = function(e: any)
				focus.graph(owner, hit(row, lanes, e.local_x, e.local_y, ROW, geom:peek()))
			end,
			on_hover = function(inside: boolean)
				if not inside then
					focus.graph(owner, nil)
				end
			end,
			ui.canvas {
				w = w,
				h = ROW,
				opacity = ui.tween(ui.computed(function(): number
					return if focus.active:get() then DIM else 1
				end), motion.hover()),
				draw = function(c, _w, h)
					draw_row(c, h, row, lanes, head, nil, STROKE, DOT, geom:get(), around)
				end,
			},
			ui.canvas {
				class = "git-graph-lit",
				absolute = true,
				left = 0,
				top = 0,
				w = w,
				h = ROW,
				opacity = ui.tween(ui.computed(function(): number
					return if focus.active:get() then 1 else 0
				end), motion.hover()),
				draw = function(c, _w, h)
					local p = focus.path:get()
					if p ~= nil then
						draw_row(c, h, row, lanes, head, p, FOCUS_STROKE, DOT + NODE_GROW, geom:get(), around)
					end
				end,
			},
		}
	end

	local function given(c: any, model: any): any
		local s = model.status:peek()
		return {
			sha = c.sha,
			subject = c.subject,
			author = c.author,
			email = c.email,
			at = c.at,
			parents = c.parents,
			refs = c.refs,
			remote_url = s and s.remote_url,
			session = model.id,
		}
	end

	local function face(c: any, size: number): Node
		return ui.div {
			class = "git-commit-face",
			provide = { git_face = size },
			relative = true,
			shrink = 0,
			w = size,
			h = size,
			tooltip = Tooltip { if c.email and c.email ~= "" then `{c.author} <{c.email}>` else c.author },
			people.face({ id = c.email or c.author, name = c.author }, size),
			ui.div { absolute = true, left = 0, top = 0, w = size, h = size, zeron.slot("commit.face", { w = size, h = size }) },
		}
	end

	local REF_RATIO, SUBJECT_MIN, REF_MAX, REF_GAP = 0.45, 80, 112, 5
	local ref_widths: { [string]: number } = {}
	local ref_widths_seen = ui.state("git.ref_widths_seen", 0)
	local function ref_key(r: Ref): string
		return `{r.kind}|{r.name}`
	end
	local function ref_width(r: Ref): number
		return ref_widths[ref_key(r)] or math.min(22 + utf8.len(r.name) :: number * 5.7, REF_MAX)
	end
	local RefChips = ui.component(function(props: { refs: { Ref }, room: () -> number }): Node
		local refs = props.refs
		local function shown(): number
			ref_widths_seen:get()
			local room = props.room()
			local n = 0
			for count = 1, #refs do
				local hidden = #refs - count
				local sum = 0
				for i = 1, count do
					sum += ref_width(refs[i])
				end
				if hidden > 0 then
					sum += 14 + #tostring(hidden) * 6
				end
				sum += (count + (if hidden > 0 then 1 else 0) - 1) * REF_GAP
				if sum <= room then
					n = count
				end
			end
			return n
		end
		local items: { Node } = {}
		for i, r in refs do
			table.insert(items, ui.show(function(): boolean
				return i <= shown()
			end, chip(r, REF_MAX)))
		end
		table.insert(items, ui.presence(function(): string
			local hidden = #refs - shown()
			return if hidden > 0 then tostring(hidden) else ""
		end, function(key: string): Node
			if key == "" then
				return ui.div {}
			end
			return more_badge(refs, tonumber(key) :: number)
		end))
		local measure: Node? = nil
		local unknown: { Node } = {}
		for _, r in refs do
			local k = ref_key(r)
			if not ref_widths[k] then
				table.insert(unknown, ui.div {
					shrink = 0,
					on_resize = function(size)
						if size.w > 0 and ref_widths[k] ~= size.w then
							ref_widths[k] = size.w
							ui.after(0, function()
								ref_widths_seen:set(ref_widths_seen:peek() + 1)
							end)
						end
					end,
					chip(r, REF_MAX),
				})
			end
		end
		if #unknown > 0 then
			measure = ui.row { absolute = true, left = 0, top = 0, opacity = 0, pointer_events = false, aria_hidden = true, gap = REF_GAP, table.unpack(unknown) }
		end
		if measure then
			table.insert(items, measure)
		end
		return ui.row { class = "git-commit-refs", shrink = 0, relative = true, gap = REF_GAP, items = "center", table.unpack(items) }
	end)

	local CommitRow = ui.component(function(props: {
		c: any,
		row: graph.Row?,
		lanes: number,
		model: any,
		wide: () -> boolean,
		on_open: () -> (),
		menu: () -> { any },
		focus: Focus,
		geom: State<Geometry>,
		around: Around,
	}): Node
		local c = props.c
		local focus = props.focus
		local main_w = ui.use_state(0)
		local end_w = ui.use_state(0)
		local function room(): number
			local inner = main_w:get()
			local area = math.min(inner * REF_RATIO, math.max(inner - SUBJECT_MIN - REF_GAP, 0))
			local taken = end_w:get()
			if taken > 0 then
				area -= taken + REF_GAP
			end
			return math.max(area, 0)
		end
		local function on_path(): boolean
			local p = focus.path:get()
			return props.row ~= nil and p ~= nil and props.row.color == p
		end
		local subject = if c.subject ~= "" then c.subject else zeron.s("history.no_subject")
		local line = ui.row {
			w_full = true,
			h = ROW,
			relative = true,
			pl = if props.row then 0 else "$space.3",
			pr = "$space.3",
			gap = "$space.2",
			items = "center",
			ui.div {
				absolute = true,
				left = 0,
				top = 0,
				right = 0,
				bottom = 0,
				bg = "$hover",
				pointer_events = false,
				aria_hidden = true,
				opacity = ui.tween(ui.computed(function(): number
					return if on_path() and focus.active:get() then 0.7 else 0
				end), motion.hover()),
			},
			if props.row then cell(props.row, props.lanes, is_head(c.refs), focus, c.sha, props.geom, props.around) else nil,
			ui.row {
				class = "git-commit-words",
				grow = 1,
				min_w = 0,
				h = ROW,
				gap = "$space.2",
				items = "center",
				opacity = ui.tween(ui.computed(function(): number
					if not focus.active:get() or props.row == nil or on_path() then
						return 1
					end
					return ROW_DIM
				end), motion.hover()),
			ui.row {
				class = "git-commit-main",
				grow = 1,
				min_w = 0,
				gap = "$space.2",
				items = "center",
				on_resize = function(size)
					if math.abs(main_w:peek() - size.w) > 0.5 then
						main_w:set(size.w)
					end
				end,
				FadeText {
					subject,
					style = "body",
					grow = 1,
					min_w = SUBJECT_MIN,
					color = if c.subject ~= "" then "$text.primary" else "$text.tertiary",
				},
				RefChips { refs = refs_of(c.refs, c.remotes), room = room },
				ui.row {
					class = "git-commit-end",
					shrink = 0,
					max_w = REF_MAX,
					overflow = "hidden",
					items = "center",
					on_resize = function(size)
						if math.abs(end_w:peek() - size.w) > 0.5 then
							end_w:set(size.w)
						end
					end,
					zeron.slot("commit", { direction = "row", gap = "$space.1", items = "center" }),
				},
			},
			face(c, 18),
			Text {
				when_short(c.at),
				style = "footnote",
				tone = "tertiary",
				shrink = 0,
				min_w = sizes.SHORT_DATE,
				align = "right",
				tabular = true,
				tooltip = Tooltip { when_whole(c.at) },
			},
			ui.show(props.wide, Text { string.sub(c.sha, 1, 7), style = "mono_small", tone = "tertiary", shrink = 0 }),
			},
		}
		local body = ListRow {
			class = "git-commit-row",
			provide = { git_commit = given(c, props.model) },
			h = ROW,
			label = subject,
			on_click = props.on_open,
			on_hover = function(inside: boolean)
				focus.row(c.sha, if inside and props.row then props.row.color else nil)
			end,
			line,
		}
		return ContextMenu {
			label = subject,
			ring = "$radius.sm",
			w_full = true,
			items = function()
				return props.menu()
			end,
			body,
		}
	end)

	local function sha_chip(sha: string): Node
		local copied = ui.use_state(false)
		return Badge.Tag {
			id = "git-commit-sha",
			size = "sm",
			label = zeron.s("history.copy_sha"),
			tooltip = Tooltip { zeron.t("history.copy_sha") },
			on_click = function()
				ui.clipboard.write(sha)
				copied:set(true)
				ui.after(1200, function()
					copied:set(false)
				end)
			end,
			parts = {
				Text {
					function(): string
						-- (Seven, as its parents and its row say it.)
						return if copied:get() then zeron.s("history.copied") else string.sub(sha, 1, 7)
					end,
					style = "mono_small",
					color = function(): string
						return if copied:get() then "$accent" else "$text.secondary"
					end,
				},
			},
		}
	end

	local CommitDetail = ui.component(function(props: { model: any, c: any, narrow: boolean, on_back: (() -> ())?, open_sha: (sha: string) -> () }): Node
		local model, c = props.model, props.c
		model.commit_info(c.sha)
		local answer = ui.state(`git.commit.{c.sha}`, nil :: any)
		local failed = ui.state(`git.commit.{c.sha}.failed`, nil :: any)
		if not answer:peek() then
			model.commit_changes(c.sha, function(a: any)
				answer:set(a)
			end, function(p: any)
				failed:set(p)
			end)
		end
		local filter = ui.state(`git.commit.{c.sha}.filter`, "")
		local open = ui.state(`git.commit.{c.sha}.open`, {} :: { [string]: boolean })
		local folded = ui.state(`git.commit.{c.sha}.folded`, {} :: { [string]: boolean })
		local whole = ui.state(`git.commit.{c.sha}.whole`, false)
		local function info(): any
			local i = model.infos:get()[c.sha]
			return if type(i) == "table" then i else nil
		end
		local function lines_of(f: Changes.File): { any }?
			local d = model.diff_of(f, answer:get())
			return if d then d.lines else nil
		end
		local parents: { Node } = {}
		for _, p in c.parents or {} do
			table.insert(parents, Badge.Tag {
				string.sub(p, 1, 7),
				size = "sm",
				mono = true,
				role = "link",
				label = zeron.s("history.open_parent", { sha = string.sub(p, 1, 7) }),
				on_click = function()
					props.open_sha(p)
				end,
			})
		end
		local refs_clip, refs_room = ui.ref(), ui.ref()
		local head = ui.column {
			id = "git-commit-head",
			w_full = true,
			shrink = 0,
			px = ui.raw(git.text_inset(), "the card's text inset: its edge and padding"),
			gap = "$space.2",
			provide = { git_commit = given(c, model) },
			ui.row {
				w_full = true,
				gap = "$space.2",
				items = "start",
				if props.on_back
					then IconButton { icon = "alt-arrow-left", label = zeron.s("history.back"), tone = "quiet", tooltip_side = "bottom", on_click = props.on_back }
					else nil,
				Text {
					if c.subject ~= "" then c.subject else zeron.s("history.no_subject"),
					style = "heading",
					grow = 1,
					min_w = 0,
					wrap = true,
					selectable = true,
				},
			},
			ui.show(function(): boolean
				local i = info()
				return i ~= nil and i.body ~= ""
			end, ui.column {
				w_full = true,
				gap = "$space.1",
				ui.presence(function(): string
					return if whole:get() then "whole" else "cut"
				end, function(key: string): Node
					return Text {
						function(): string
							local i = info()
							return if i then i.body else ""
						end,
						style = "body",
						tone = "secondary",
						w_full = true,
						wrap = true,
						lines = if key == "whole" then nil else 8,
						selectable = true,

						-- (Prose, in the interface's face, as a message is.)
					}
				end, { w_full = true }),
				ui.show(function(): boolean
					local i = info()
					local _, n = string.gsub(if i then i.body else "", "\n", "")
					return n >= 8
				end, Button {
					function(): string
						return zeron.s(if whole:get() then "history.body_less" else "history.body_more")
					end,
					tone = "ghost",
					size = "xs",
					on_click = function()
						whole:set(not whole:peek())
					end,
				}),
			}),
			ui.row {
				w_full = true,
				gap = "$space.2",
				items = "center",
				flex_wrap = true,
				face(c, 20),
				Text { c.author, style = "caption_strong", shrink = 0 },
				Text { when_whole(c.at), style = "caption", tone = "tertiary", shrink = 0 },
				ui.show(function(): boolean
					local i = info()
					return i ~= nil and i.committer ~= "" and i.committer ~= c.author
				end, Text {
					function(): string
						local i = info()
						return if i then zeron.s("history.committed_by", { name = i.committer }) else ""
					end,
					style = "caption",
					tone = "tertiary",
					shrink = 0,
				}),
			},
			ui.row {
				id = "git-commit-facts",
				w_full = true,
				-- (The id is a chip: its words, not its box, on the text edge.)
				ml = control.past_padding((ui.theme.get("zeron.space.tight") :: number) + control.HAIRLINE),
				gap = "$space.2",
				items = "center",
				sha_chip(c.sha),
				if #parents > 0
					then ui.row {
						shrink = 0,
						gap = "$space.1",
						items = "center",
						Text {
							if props.narrow then zeron.t("history.parents_n", { n = #parents }) else zeron.t("history.parents", { n = #parents }),
							style = "footnote",
							tone = "tertiary",
						},
						if props.narrow then nil else ui.row { gap = "$space.1", items = "center", table.unpack(parents) },
					}
					else nil,
				ui.row {
					ref = refs_clip,
					shrink = 1,
					min_w = 0,
					overflow = "hidden",
					fade_x = function(): { number }
						return { 0, if (refs_room.width or 0) > (refs_clip.width or 0) + 0.5 then 16 else 0 }
					end,
					items = "center",
					ui.row { ref = refs_room, shrink = 0, gap = "$space.1", items = "center", table.unpack(chips(c.refs, if props.narrow then 1 else 2, c.remotes)) },
				},
				ui.div { grow = 1 },
				ui.show(function(): boolean
					return info() ~= nil
				end, ui.row {
					shrink = 0,
					gap = "$space.2",
					items = "center",
					Text {
						function(): string
							local i = info()
							return if i then zeron.s("history.files", { n = i.files }) else ""
						end,
						style = "footnote",
						tone = "tertiary",
					},
					ui.presence(function(): string
						local i = info()
						return if i then `{i.adds}/{i.dels}` else ""
					end, function(): Node
						local i = info()
						return Badge.DiffStat { added = if i then i.adds else 0, removed = if i then i.dels else 0 }
					end),
				}),
				ui.row { class = "git-commit-head-end", shrink = 0, items = "center", zeron.slot("commit.head", { direction = "row", gap = "$space.1", items = "center" }) },
			},
		}
		return ui.column {
			id = "git-commit",
			w_full = true,
			grow = 1,
			min_h = 0,
			gap = "$space.3",
			head,
			ui.presence(function(): string
				return if failed:get() then "failed" elseif answer:get() then "files" else "loading"
			end, function(key: string): Node
				if key == "failed" then
					local said = words(failed:peek(), model.status:peek())
					return banner.Callout { tone = "danger", title = said.title, body = said.body }
				elseif key == "loading" then
					return ui.column { w_full = true, gap = "$space.2", p = "$space.2", skeleton.Bar { w_full = true, h = sizes.PLACEHOLDER.line }, skeleton.Bar { w = sizes.PLACEHOLDER.medium, h = sizes.PLACEHOLDER.line }, skeleton.Bar { w = sizes.PLACEHOLDER.long, h = sizes.PLACEHOLDER.line } }
				end
				local files = Repo.to_files(answer:peek().files)
				if #files == 0 then
					return EmptyState { icon = "git-commit", title = zeron.s("history.no_files_title"), body = zeron.s("history.no_files_body"), size = "sm", fill = true }
				end
				return Changes.panel {
					id = "git-commit-files",
					files = files,
					filter = filter,
					narrow = true,
					columns = if props.narrow then 1 else 2,
					folded = folded,
					open = open,
					lines = lines_of,
				}
			end, { w_full = true, grow = 1, min_h = 0, enter = motion.timed({ opacity = { 0, 1 } }, "fast") }),
		}
	end)

	local HistoryView = ui.component(function(props: { model: any, wide: boolean, panel: any? }): Node
		local model = props.model
		local wide = props.wide
		local offset = ui.state(`git.{model.id}.history_scroll`, 0)
		local query = ui.state(`git.{model.id}.history_typed`, model.history_query:peek())
		local all = model.history_all
		local seen = ui.use_state(0)
		local width = ui.use_state(0)
		local geom = ui.use_state({ spacing = LANE, compact = false, rail = false } :: Geometry)
		local branching = ui.use_state(false)
		local branch_from = ui.use_state("")
		local branch_name = ui.use_state("")
		local lit = ui.use_state(nil :: number?)
		local active = ui.use_state(false)
		local on_graph: { owner: string?, color: number? } = { owner = nil, color = nil }
		local on_row: { owner: string?, color: number? } = { owner = nil, color = nil }
		local clear: (() -> ())? = nil
		local function settle()
			local p = if on_graph.color ~= nil then on_graph.color else on_row.color
			if p ~= nil then
				if clear then
					clear()
					clear = nil
				end
				if lit:peek() ~= p then
					lit:set(p)
				end
				if not active:peek() then
					active:set(true)
				end
				return
			end
			if active:peek() then
				active:set(false)
			end
			local was = lit:peek()
			if clear then
				clear()
			end
			clear = ui.after(motion.ms(motion.HOVER_MS), function()
				clear = nil
				if not active:peek() and lit:peek() == was then
					lit:set(nil)
				end
			end)
		end
		local function said(where: { owner: string?, color: number? }, owner: string, color: number?)
			if color == nil and where.owner ~= owner then
				return
			end
			if where.owner == owner and where.color == color then
				return
			end
			where.owner, where.color = if color ~= nil then owner else nil, color
			settle()
		end
		local focus: Focus = {
			path = lit,
			active = active,
			graph = function(owner: string, color: number?)
				said(on_graph, owner, color)
			end,
			row = function(owner: string, color: number?)
				said(on_row, owner, color)
			end,
		}
		if not model.history:peek() then
			model.load_history(false)
		end
		local typed_at = 0
		ui.effect(function()
			local q = query:get()
			if q == model.history_query:peek() then
				return
			end
			typed_at += 1
			local mine = typed_at
			ui.after(250, function()
				if mine == typed_at and query:peek() ~= model.history_query:peek() then
					model.history_query:set(query:peek())
					offset:set(0)
					model.load_history(false)
				end
			end)
		end)
		local searching = function(): boolean
			return model.history_query:get() ~= ""
		end
		local laid = ui.computed(function(): { rows: { graph.Row }, lanes: number, commits: { any } }
			local h = model.history:get()
			local commits = if h then h.commits else {}
			if searching() then
				return { rows = {}, lanes = 0, commits = commits }
			end
			local rows, widest = graph.layout(commits)
			return { rows = rows, lanes = math.min(widest, MAX_LANES), commits = commits }
		end)
		ui.effect(function()
			local w = width:get()
			local lanes = laid:get().lanes
			local rail = all:get()
			if w <= 0 then
				return
			end
			local columns = 18 + 30 + (if w >= SHA_WIDTH then 52 else 0) + 3 * 8 + 12
			local natural = lanes * LANE + 6
			local target = natural
			if lanes > 1 and natural > COMPACT_W then
				local content = math.max(w - columns - SUBJECT_MIN, COMPACT_W)
				local share = math.max(w * GRAPH_SHARE, COMPACT_W)
				target = math.min(natural, content, share)
				target = if target >= natural then natural else math.floor(target / 2) * 2
			end
			local spacing = if lanes > 0 then math.max(target - 6, 0) / math.max(lanes, 1) else LANE
			local was = geom:peek()
			local subject = w - columns - target
			local compact = lanes > 1
				and (if was.compact then subject < COMPACT_EXIT or spacing < 5 else subject < COMPACT_ENTER or spacing < 4)
			local now = { spacing = math.min(spacing, LANE), compact = compact, rail = rail }
			if now.spacing ~= was.spacing or now.compact ~= was.compact or now.rail ~= was.rail then
				geom:set(now)
			end
		end)
		local keys = ui.computed(function(): { string }
			local l = laid:get()
			local out: { string } = {}
			for i, c in l.commits do
				local r = l.rows[i]
				local sig: { string } = { tostring(l.lanes) }
				if r then
					table.insert(sig, tostring(r.col))
					for _, line in r.lines do
						table.insert(sig, `{line.a}{line.b}{line.from}{line.to}{line.color}`)
					end
				end
				out[i] = `{c.sha}:{table.concat(sig, ",")}`
			end
			local h = model.history:get()
			if h and h.more then
				table.insert(out, "more")
			end
			return out
		end)
		local index = ui.computed(function(): { [string]: number }
			local map: { [string]: number } = {}
			for i, k in keys:get() do
				map[k] = i
			end
			return map
		end)
		local function find(sha: string): any?
			for _, x in laid:peek().commits do
				if x.sha == sha then
					return x
				end
			end
			return nil
		end
		local panel = props.panel
		local function open_commit(sha: string)
			local c = find(sha)
			if c and panel then
				Repo.open_commit(panel, model.id, c)
			end
		end
		local function menu_of(c: any): { any }
			local entries: { any } = {
				{
					label = zeron.s("history.menu.copy_sha"),
					icon = "copy",
					on_select = function()
						ui.clipboard.write(c.sha)
					end,
				},
				{
					label = zeron.s("history.menu.copy_subject"),
					icon = "copy",
					on_select = function()
						ui.clipboard.write(c.subject)
					end,
				},
				{ separator = true },
				{
					label = zeron.s("history.menu.branch_here"),
					icon = "git-branch",
					on_select = function()
						branch_from:set(c.sha)
						branch_name:set("")
						branching:set(true)
					end,
				},
			}
			local extra = zeron.menu_entries("commit", given(c, model))
			if #extra > 0 then
				table.insert(entries, { separator = true })
				for _, e in extra do
					table.insert(entries, e)
				end
			end
			return entries
		end
		local function list(): Node
			return ui.div {
				id = "git-history",
				w_full = true,
				grow = 1,
				min_h = 0,
				relative = true,
				on_resize = function(size)
					seen:set(size.h)
					width:set(size.w)
				end,
				ui.list {
					w_full = true,
					h_full = true,
					offset = offset,
					fade = control.edge_fades(offset, function(): number
						return #keys:get() * ROW - seen:get()
					end),
					overscan = 8,
					heights = function(): { number }
						local hs: { number } = {}
						for i = 1, #keys:get() do
							hs[i] = ROW
						end
						return hs
					end,
					key = function(i: number): string
						return keys:peek()[i] or `none:{i}`
					end,
					row = function(key: string): Node
						if key == "more" then
							return ui.row {
								w_full = true,
								h = ROW,
								justify = "center",
								items = "center",
								Button {
									function(): string
										return zeron.s(if model.history_loading_state:get() then "loading" else "history.older")
									end,
									tone = "ghost",
									size = "xs",
									on_click = function()
										model.load_history(true)
									end,
								},
							}
						end
						local i = index:peek()[key]
						local l = laid:peek()
						local c = if i then l.commits[i] else nil
						if not c then
							return ui.div { h = ROW }
						end
						return ui.div {
							w_full = true,
							CommitRow {
								c = c,
								row = l.rows[i],
								lanes = l.lanes,
								geom = geom,
								around = { above = if i > 1 and l.rows[i - 1] then l.rows[i - 1].color else nil, below = l.rows[i + 1] ~= nil },
								model = model,
								wide = function(): boolean
									return width:get() >= SHA_WIDTH
								end,
								on_open = function()
									open_commit(c.sha)
								end,
								menu = function(): { any }
									return menu_of(c)
								end,
								focus = focus,
							},
						}
					end,
					row_text = function(i: number): string
						local c = laid:peek().commits[i]
						return if c then c.subject else ""
					end,
				},
				Rail {
					id = "git-history-rail",
					offset = offset,
					extent = function(): number
						return #keys:get() * ROW
					end,
					view = seen,
				},
			}
		end
		local function base_pill(): Node
			return ui.show(function(): boolean
				local s = model.status:get()
				return s ~= nil and s.base ~= nil and ((s.base_ahead or 0) > 0 or (s.base_behind or 0) > 0)
			end, Badge.Tag {
				id = "git-history-base",
				tooltip = Tooltip {
					function(): string
						local s = model.status:get()
						return zeron.s("history.base_tip", { base = (s and s.base) or "", ahead = (s and s.base_ahead) or 0, behind = (s and s.base_behind) or 0 })
					end,
				},
				parts = {
					Text {
						function(): string
							local s = model.status:get()
							return `↑{(s and s.base_ahead) or 0}`
						end,
						style = "caption",
						tone = "accent",
						tabular = true,
					},
					Text {
						function(): string
							local s = model.status:get()
							return `↓{(s and s.base_behind) or 0}`
						end,
						style = "caption",
						tabular = true,
						color = "$warning",
					},
				},
			})
		end
		local function card(): Node
			return ui.column {
				w_full = true,
				grow = 1,
				min_h = 0,
				rounded = git.RADIUS,
				bg = material.card(),
				border = git.EDGE,
				border_color = "$zeron.settings.edge",
				overflow = "hidden",
				toolbar.Toolbar {
					look = "bar",
					roving = false,
					rule = false,
					h = Changes.HEAD,
					inset_start = "$space.3",
					inset_end = git.HEAD_END,
					box = { id = "git-history-head" },
					FadeText {
						function(): string
							local h = model.history:get()
							local n = if h then #h.commits else 0
							if searching() then
								return zeron.s("history.found", { n = n, more = if h and h.more then "yes" else "no" })
							end
							local s = model.status:get()
							local branch = (s and s.branch) or ""
							if model.history_all:get() then
								return zeron.s(if h and h.more then "history.head_all_more" else "history.head_all", { n = n })
							end
							return zeron.s(if h and h.more then "history.head_more" else "history.head", { n = n, branch = branch })
						end,
						style = "caption_strong",
						grow = 1,
						min_w = 0,
						color = "$text.secondary",
					},
					-- Its trailing controls, one gap apart, the band's size.
					toolbar.Group {
						label = zeron.t("history.tools"),
						gap = git.HEAD_GAP,
						box = { id = "git-history-tools" },
					base_pill(),
					ToggleButton {
						on = all,
						icon = "git-merge",
						label = zeron.s("history.all_branches"),
						size = "md",
						on_change = function()
							offset:set(0)
							model.load_history(false)
						end,
					},
					ui.presence(function(): string
						return if model.acting:get() == "fetch" then "fetching" else "idle"
					end, function(key: string): Node
						if key == "fetching" then
							return ui.row { w = control.SCALE.xs, h = control.SCALE.xs, items = "center", justify = "center", progress.ProgressRing { size = control.ICON.sm, tone = "neutral", label = zeron.s("history.fetching") } }
						end
						return IconButton {
							icon = "refresh",
							label = zeron.s("history.fetch"),
							size = "md",
							tone = "quiet",
							on_click = function()
								model.act("fetch", "fetch", nil, function()
									model.load_history(false)
								end)
							end,
						}
					end, { shrink = 0 }),
					},
				},
				Divider { ink = "$zeron.settings.rule" },
				ui.div {
					w_full = true,
					shrink = 0,
					p = "$space.1",
					theme = { radius = { md = control.nest(git.RADIUS, git.EDGE, "$space.1") } },
					SearchField { value = query, placeholder = zeron.t("history.search"), size = "sm", quiet = true, w_full = true },
				},
				Divider { ink = "$zeron.settings.rule" },
				-- A fetch that failed, said over the list until put away.
				ui.presence(function(): string
					local a = model.act_problem:get()
					return if a and a.what == "fetch" then `{a.problem.reason}:{a.problem.words}` else ""
				end, function(key: string): Node
					if key == "" then
						return ui.div {}
					end
					local a = model.act_problem:peek()
					local said = words(a.problem, model.status:peek())
					return ui.column {
						w_full = true,
						p = "$space.2",
						banner.Callout {
							tone = "danger",
							title = zeron.s("history.fetch_failed"),
							body = said.body,
							on_dismiss = function()
								model.act_problem:set(nil)
							end,
						},
					}
				end, { w_full = true, shrink = 0 }),
				ui.presence(function(): string
					local h = model.history:get()
					if model.history_problem:get() and not h then
						return "failed"
					end
					if not h then
						return "loading"
					end
					if #h.commits == 0 then
						return if searching() then "none_found" else "empty"
					end
					return "list"
				end, function(key: string): Node
					if key == "failed" then
						local said = words(model.history_problem:peek(), model.status:peek())
						return ui.column {
							w_full = true,
							p = "$space.3",
							banner.Callout {
								tone = "danger",
								title = said.title,
								body = said.body,
								action = {
									label = zeron.s("try_again"),
									on_click = function()
										model.load_history(false)
									end,
								},
							},
						}
					elseif key == "loading" then
						local rows: { Node } = {}
						for n = 1, 8 do
							table.insert(rows, ui.row {
								w_full = true,
								h = ROW,
								px = "$space.3",
								gap = "$space.3",
								items = "center",
								skeleton.Bar { w = control.DOT.lg, h = control.DOT.lg, rounded = "$radius.full" },
								skeleton.Bar { w = sizes.PLACEHOLDER.short + (n * 37) % 140 },
								ui.div { grow = 1 },
								skeleton.Bar { w = sizes.PLACEHOLDER.face, h = sizes.PLACEHOLDER.face, rounded = "$radius.full" },
							})
						end
						return ui.column { id = "git-history-loading", w_full = true, pt = "$space.1", table.unpack(rows) }
					elseif key == "none_found" then
						return EmptyState {
							icon = "search",
							title = zeron.s("history.none_found_title"),
							body = function(): string
								return zeron.s("history.none_found_body", { query = model.history_query:get() })
							end,
							size = "sm",
							fill = true,
						}
					elseif key == "empty" then
						return EmptyState { icon = "git-commit", title = zeron.s("history.empty_title"), body = zeron.s("history.empty_body"), size = "sm", fill = true }
					end
					return list()
				end, { w_full = true, grow = 1, min_h = 0 }),
			}
		end
		local new_branch = Dialog {
			open = branching,
			title = zeron.t("branches.new_title"),
			body = function(): string
				return zeron.s("history.branch_from", { sha = string.sub(branch_from:get(), 1, 7) })
			end,
			confirm = {
				label = zeron.s("branches.create"),
				on_click = function()
					local name = string.gsub(string.gsub(branch_name:peek(), "^%s+", ""), "%s+$", "")
					if name == "" then
						return
					end
					branching:set(false)
					model.act("switch", "switch", { branch = name, create = true, start = branch_from:peek() }, function()
						model.branches:set(nil)
						model.load_history(false)
					end)
				end,
			},
			TextField {
				value = branch_name,
				name = zeron.s("branches.name"),
				placeholder = zeron.t("branches.name_placeholder"),
				autofocus = true,
			},
		}
		return ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			card(),
			new_branch,
		}
	end)

	local CommitView = ui.component(function(props: { model: any, c: any, wide: boolean, panel: any? }): Node
		local model = props.model
		local panel = props.panel
		return CommitDetail {
			model = model,
			c = props.c,
			narrow = not props.wide,
			open_sha = function(p: string)
				if not panel then
					return
				end
				local h = model.history:peek()
				for _, x in (h and h.commits) or {} do
					if x.sha == p then
						Repo.open_commit(panel, model.id, x)
						return
					end
				end
				Repo.open_commit(panel, model.id, { sha = p, subject = "", parents = {}, refs = {} })
			end,
		}
	end)

	return HistoryView, CommitView
end
