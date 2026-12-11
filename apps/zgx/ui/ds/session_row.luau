--!strict
-- A session's row, wherever sessions are listed: the left sidebar's
-- (ds/sidebar) and the panel home's side chats and subagents
-- (ds/panel_home). One look, from one place: a theme, a template or a
-- plugin changing it changes both.
--
-- What a row is made of (ds/sidebar builds its own frame round them, for
-- its rail and its drag; any other list takes `Row`, `Header` and `Pager`
-- whole):
--
--   SessionRow.line(text, ...)            a compact row's line: its words and
--                                         what sits at its end
--   SessionRow.label(text, strong?)       a title, faded where it's cut
--   SessionRow.hint(text)                 a quiet note (a time, a count)
--   SessionRow.mark(cur, strong)          its harness's mark, faint at rest
--   SessionRow.state(kind)                its state's glyph, in its hue
--   SessionRow.standing(cur)              its corner: its state, else its time
--   SessionRow.Corner { cur, hovered, jump?, action? }
--                                         the corner as a row wears it: its
--                                         action under the pointer, ⌘N while
--                                         ⌘ is held, as wide as the wider
--   SessionRow.pr_badge(pr)               its pull request
--   SessionRow.subagents(n)               subagents running under it
--   SessionRow.on_tree(body, tree, lead)  under a group: a branch off the
--                                         group's trunk
--   SessionRow.pager_words(says)          and its words
--   SessionRow.header_words(name, count, folded, trail?)
--                                         a group header's name, and folded
--                                         how many it holds
--   SessionRow.tile(inside, badge?)       a group's tile, a badge for the most
--                                         pressing while its rows are hidden
--
--   SessionRow.Row { … }                  a whole row, for lists outside the
--   SessionRow.Header { … }               sidebar (the sidebar's frame, at a
--   SessionRow.Pager { … }                list's own width)
--   SessionRow.Fold { open, h, body }     a group's rows, opening and closing
--                                         as the sidebar's do
--
-- A row's session (`cur`) is read through a function, so what it shows
-- follows the session in place and the row keeps its node.

local Icon = require("@self/icon")
local Mark = require("@self/mark")
local AgentMark = require("@self/agent_mark")
local status = require("@self/status")
local FadeText = require("@self/fade_text")
local Surface = require("@self/surface")
local Tile = require("@self/tile")
local tree_line = require("@self/tree_line")
local icon_button = require("@self/icon_button")
local motion = require("@self/motion")
local ContextMenu = require("@self/context_menu")
local locale = require("@self/locale")
local Tooltip = require("@self/tooltip")
local Text = require("@self/text")
local Kbd = require("@self/kbd")
local Badge = require("@self/badge")
local control = require("@self/control")
local sizes = require("@self/sizes")

-- A row's corner, where its time, shortcut or action stands, and regular's
-- second line.
local CORNER = 16
local SUB_LINE = 14

local M = {}

M.SLOT, M.TALL, M.OPTICAL = 30, 46, -0.5

export type Session = {
	id: string,
	title: string,
	status: status.Kind?,
	time: (number | string)?,
	agent: Mark.Name?,
	harness: string?,
	agent_icon: string?,
	device: string?,
	branch: string?,
	subagents: number?,
	pr: { number: number, state: string?, title: string? }?,
	-- What its state's glyph says where the pointer rests, in place of its
	-- state's name: its facts apart ("Waiting for limit", "resets 14:05"),
	-- spaced, and as one phrase for its label.
	note: string?,
	note_parts: { string }?,
	-- A chat orchestrating: its hue, its crew threads, those at work.
	orch: { hue: number?, total: number, working: number }?,
}

function M.line(text: Node, ...: Node?): Node
	local parts: ContainerProps = {
		w_full = true,
		h = M.SLOT,
		pr = "$space.2",
		gap = "$space.2",
		items = "center",
		text,
	}
	for i = 1, select("#", ...) do
		local node = select(i, ...)
		if node then
			table.insert(parts, node)
		end
	end
	return ui.row(parts)
end

function M.label(text: string | () -> string, strong: (() -> boolean)?, weight: string?, class: string?, ink: string?): Node
	return FadeText {
		text,
		class = class,
		grow = 1,
		text_size = "$font.size.md",
		weight = function()
			if weight then
				return weight
			end
			return if strong and strong() then "$font.weight.medium" else "$font.weight.regular"
		end,
		color = function()
			return if strong == nil or strong() then "$text.primary" else ink or "$text.secondary"
		end,
	}
end

function M.hint(text: string | () -> string): Node
	return Text { text, style = "footnote", tone = "tertiary", shrink = 0, tabular = true }
end

function M.mark(cur: () -> Session, strong: () -> boolean): Node
	local function registry(): string
		local c = cur()
		local h = c.harness or ""
		if (c.agent or "") ~= "" or string.sub(h, 1, 4) ~= "acp." then
			return ""
		end
		return if c.agent_icon then `{h}\0icon` else h
	end
	return ui.div {
		opacity = function(): number
			return if strong() then 0.9 else 0.5
		end,
		ui.show(
			function(): boolean
				return registry() ~= ""
			end,
			ui.presence(registry, function(key: string): Node
				if key == "" then
					return ui.div {}
				end
				local harness = string.match(key, "^[^%z]+") or key
				return AgentMark { label = harness, seed = harness, icon = cur().agent_icon, size = 14, bare = true }
			end)
		),
		ui.show(
			function(): boolean
				return registry() == "" and (cur().agent or "") ~= ""
			end,
			Mark {
				name = function(): Mark.Name
					return (cur().agent or "claude") :: Mark.Name
				end :: any,
				size = 14,
				bare = true,
			},
			ui.show(function(): boolean
				return registry() == ""
			end, ui.div { w = control.DOT.sm, h = control.DOT.sm, rounded = "$radius.full", bg = "$text.disabled" })
		),
	}
end

function M.state(kind: status.Kind, note: (() -> string?)?, parts: (() -> { string }?)?): Node
	local k = status.KINDS[kind]
	local function said(): string
		local n = if note then note() else nil
		return if n and n ~= "" then n else k.long
	end
	local function facts(): { string }
		local p = if parts then parts() else nil
		return if p and #p > 0 then p else { said() }
	end
	return ui.div {
		shrink = 0,
		w = control.ICON.md,
		h = control.ICON.md,
		items = "center",
		justify = "center",
		color = `$zeron.status.{kind}`,
		tooltip = if note then Tooltip { said, parts = facts } else k.long,
		label = if note then said else k.long,
		if k.glyph then status.StatusIcon { kind = kind, size = 14 } else status.StatusDot { kind = kind, size = 6 },
	}
end

function M.when(s: Session): string
	local t = s.time
	if type(t) == "number" then
		return status.ago(status.since(t))
	end
	return t or ""
end

-- Its state's glyph, else when; a chat orchestrating says its crew's size
-- in when's place, and before its glyph.
function M.standing(cur: () -> Session): Node
	return ui.presence(function(): string
		return `{cur().status or "time"}|{if cur().orch then "crew" else ""}`
	end, function(key: string): Node
		local kind = string.match(key, "^[^|]*") or "time"
		local crew: Node? = if string.sub(key, -5) == "|crew"
			then ui.div {
				label = function(): string
					local o = cur().orch
					return locale.s("ds.sidebar.crew_threads", { n = if o then o.total else 0 })
				end,
				M.hint(function(): string
					local o = cur().orch
					return if o then tostring(o.total) else ""
				end),
			}
			else nil
		if kind == "time" then
			return crew or M.hint(function(): string
				return M.when(cur())
			end)
		end
		local glyph = M.state(kind :: status.Kind, if kind == "limited" then function(): string?
			return cur().note
		end else nil, function(): { string }?
			return cur().note_parts
		end)
		if not crew then
			return glyph
		end
		return ui.row { shrink = 0, gap = "$space.1", items = "center", crew, glyph }
	end)
end

function M.corner_button(key: string, icon: Icon.Name, on_click: (() -> ())?, args: { [string]: any }?): Node
	local button: icon_button.Props = {
		icon = icon,
		label = locale.t(key, args),
		tooltip = locale.s(key, args),
		size = "sm",
		tone = "quiet",
		on_click = on_click,
	}
	return icon_button.IconButton(button)
end

export type CornerProps = {
	cur: () -> Session,
	hovered: State<boolean>,
	jump: (() -> number?)?,
	action: Node?,
}

function M.Corner(props: CornerProps): Node
	local hovered = props.hovered
	local jump = props.jump or function(): number?
		return nil
	end
	local action = props.action
	return ui.overlay {
		shrink = 0,
		relative = true,
		min_w = CORNER,
		h = CORNER,
		items = "end",
		justify = "center",
		ui.div {
			opacity = function(): number
				return if (action ~= nil and hovered:get()) or jump() ~= nil then 0 else 1
			end,
			pointer_events = "none",
			M.standing(props.cur),
		},
		ui.show(
			function(): boolean
				return jump() ~= nil
			end,
			ui.div {
				class = "jump-hint",
				h = CORNER,
				justify = "center",
				pointer_events = "none",
				Kbd {
					keys = function(): string
						return `cmd+{jump() or ""}`
					end,
					tone = "quiet",
				},
			}
		),
		if action
			then ui.show(
				function(): boolean
					return hovered:get() and jump() == nil
				end,
				-- (The button 3 points past the corner's 16 either side.)
				ui.div { absolute = true, right = control.DOT_OUTSET, top = control.DOT_OUTSET, action }
			)
			else nil,
	}
end

function M.pr_badge(pr: { number: number, state: string?, title: string? }): Node
	return Badge.PullRequest { state = (pr.state or "open") :: any, number = pr.number, title = pr.title, size = "sm" }
end

function M.subagents(n: () -> number): Node
	return ui.show(
		function(): boolean
			return n() > 0
		end,
		ui.row {
			shrink = 0,
			relative = true,
			h = sizes.CHIP_SM,
			px = "$space.1",
			gap = "$space.1",
			items = "center",
			rounded = "$radius.full",
			label = function(): string
				return locale.s("ds.sidebar.subagents_running", { n = n() })
			end,
			ui.div { absolute = true, left = 0, right = 0, top = 0, bottom = 0, rounded = "$radius.full", bg = "$zeron.status.working", opacity = control.STATUS_WASH },
			status.StatusDot { kind = "working", size = 5 },
			Text {
				function(): string
					local c = n()
					return if c > 99 then "99+" else tostring(c)
				end,
				style = "label",
				color = "$zeron.status.working",
				tabular = true,
			},
		}
	)
end

export type Tree = { last: () -> boolean, trunk: () -> number, through: (() -> { number })? }
M.BEND, M.REACH, M.BREAK = 6, 0, 4
function M.gutter(t: Tree): number
	return t.trunk() + M.BEND + M.REACH
end
function M.on_tree(body: Node, now_tree: () -> Tree?, lead_at: () -> number, gap: number?): Node
	local none: Tree = { trunk = function(): number
		return 0
	end, last = function(): boolean
		return true
	end }
	local function current(): Tree
		return now_tree() or none
	end
	local t = {
		trunk = function(): number
			return current().trunk()
		end,
		last = function(): boolean
			return current().last()
		end,
		through = function(): { number }
			local th = current().through
			return if th then th() else {}
		end,
	} :: Tree
	return ui.div {
		relative = true,
		w_full = true,
		shrink = 0,
		body,
		ui.canvas {
			absolute = true,
			left = 0,
			hidden = function(): boolean
				return now_tree() == nil
			end,
			top = 0,
			bottom = -(gap or 0),
			w = function(): number
				return M.gutter(t) + lead_at()
			end,
			pointer_events = "none",
			draw = function(c, _, h)
				for _, tx in (t.through :: () -> { number })() do
					c:fill(tree_line.trunk(tx, h), "$zeron.tree")
				end
				local x = t.trunk()
				c:fill(tree_line.branch {
					x = x,
					mid = M.SLOT / 2 + M.OPTICAL,
					tip = M.gutter(t) + lead_at() - M.BREAK,
					h = h,
					bend = M.BEND,
					on = not t.last(),
				}, "$zeron.tree")
			end,
		},
	}
end

M.LEVELS = { project = true, device = true }
function M.levels(v: any): { string }
	local out: { string } = {}
	local seen: { [string]: boolean } = {}
	local list: { any } = if type(v) == "table" then v elseif type(v) == "string" then string.split(v, ">") else {}
	for _, l in list do
		if type(l) == "string" and M.LEVELS[l] and not seen[l] then
			seen[l] = true
			table.insert(out, l)
		end
	end
	return out
end
function M.organize_key(v: any): string
	local levels = M.levels(v)
	return if #levels == 0 then "none" else table.concat(levels, ">")
end
function M.groups_by(by: any, level: string): boolean
	return table.find(M.levels(by), level) ~= nil
end

function M.where(project: string?, device: string?, by: any): string?
	local p = if M.groups_by(by, "project") then nil else project
	local d = if M.groups_by(by, "device") then nil else device
	if p and d then
		return `{p} · {d}`
	end
	return p or d
end
function M.detail(project: string?, device: string?, branch: string?, by: any, location: boolean, branch_shown: boolean): string
	local parts: { string } = {}
	local where = M.where(project, device, by)
	if where and location then
		table.insert(parts, where)
	end
	if branch and branch_shown then
		table.insert(parts, branch)
	end
	return table.concat(parts, " · ")
end

M.PULL = -8
function M.second_line(
	text: () -> string,
	branch: () -> boolean,
	shown: () -> boolean,
	wrap: ((ContainerProps, () -> boolean) -> ContainerProps)?
): Node
	local props: ContainerProps = {
		w_full = true,
		h = SUB_LINE,
		pr = "$space.2",
		gap = "$space.1",
		items = "center",
		ui.show(branch, ui.div { color = "$text.tertiary", Icon { name = "git-branch", size = "xxs" } }),
		FadeText {
			text,
			style = "footnote",
			grow = 1,
			color = "$text.tertiary",
		},
	}
	if wrap then
		props = wrap(props, shown)
	else
		props.opacity = motion.tween(ui.computed(function(): number
			return if shown() then 1 else 0
		end), motion.step("base"))
	end
	return ui.row(props)
end

-- "Show N more" / "Show less": its words quiet, where a row's words stand.
function M.pager_words(says: () -> string): Node
	return M.line(FadeText {
		says,
		style = "caption",
		grow = 1,
		color = "$text.tertiary",
	})
end
function M.pager_says(whole: () -> boolean, more: () -> number): () -> string
	return function(): string
		if whole() then
			return locale.s("ds.sidebar.show_less")
		end
		return locale.s("ds.sidebar.show_more", { n = more() })
	end
end

function M.header_words(name: () -> string, count: () -> string, folded: () -> boolean, trail: Node?, trail_shown: (() -> boolean)?): Node
	return M.line(
		FadeText {
			name,
			style = "body_strong",
			grow = 1,
			color = "$text.primary",
		},
		ui.row {
			shrink = 0,
			items = "center",
			ui.show(function(): boolean
				return folded() and not (trail_shown ~= nil and trail_shown())
			end, M.hint(count)),
			if trail and trail_shown then ui.show(trail_shown, trail) else trail,
		}
	)
end

export type SectionProps = {
	title: string | Message | () -> string,
	open: (() -> boolean)?,
	count: (() -> number)?,
	on_toggle: (() -> ())?,
	id: string?,
	frame: { [string]: any }?,
	wrap: ((ContainerProps) -> ContainerProps)?,
	trail: Node?,
	trail_shown: (() -> boolean)?,
}

-- A head that folds and holds no control of its own (no `trail`): to the
-- keys and assistive technology a button named by its title that says
-- whether it's open, one Tab stop, Enter or Space folding it as a click
-- does (ListRow's keys), its ring inside its box. Its look at rest is
-- unchanged. (A head with a control in it would take that control's
-- Enter too: the keys reach every ancestor before a button's own press.)
local function fold_keys(name: any, open: () -> boolean, toggle: () -> ()): { [string]: any }
	return {
		role = "button",
		label = name,
		focusable = true,
		expanded = open,
		focus = control.ring_inset,
		on_key = function(e: any): boolean?
			if (e.key == "Enter" or e.key == " " or e.key == "Space") and not (e.cmd or e.ctrl or e.alt or e.editing) then
				toggle()
				return true
			end
			return nil
		end,
	}
end

M.TITLE = 24
function M.Section(props: SectionProps): Node
	local open = props.open
	local foldable = open ~= nil and props.on_toggle ~= nil
	local trail, trail_shown = props.trail, props.trail_shown
	local function trailing(): boolean
		return trail ~= nil and trail_shown ~= nil and trail_shown()
	end
	local row: { [any]: any } = {
		id = props.id,
		h = M.TITLE,
		pl = "$space.2",
		pr = if trail then "$space.1" else "$space.2",
		items = "center",
		color = "$text.tertiary",
		cursor = if foldable then "pointer" else nil,
		hover = if foldable then { color = "$text.secondary" } else nil,
		on_click = if foldable then props.on_toggle else nil,
		FadeText {
			props.title,
			style = "label",
			grow = 1,
		},
		if foldable and props.count
			then ui.show(function(): boolean
				return not (open :: () -> boolean)() and not trailing()
			end, ui.row {
				shrink = 0,
				pr = if trail then "$space.1" else nil,
				M.hint(function(): string
					return tostring((props.count :: () -> number)())
				end),
			})
			else nil,
	}
	if trail then
		table.insert(row, ui.show(trailing, trail))
	end
	if foldable and not trail then
		for k, v in fold_keys(props.title, open :: () -> boolean, props.on_toggle :: () -> ()) do
			row[k] = v
		end
	end
	for k, v in props.frame or { w_full = true } do
		row[k] = v
	end
	if props.wrap then
		row = props.wrap(row :: any) :: any
	end
	return ui.row(row)
end

function M.tile(inside: Node, badge: (() -> status.Kind?)?, hue: string?, src: string?, emoji: string?, project: string?): Node
	return ui.div {
		relative = true,
		w = "$zeron.menu.glyph.box",
		h = "$zeron.menu.glyph.box",
		Tile { hue = hue, inside = inside, size = 18, src = src, emoji = emoji, project = project },
		if badge
			then ui.presence(badge, function(kind: status.Kind): Node
				return ui.div { absolute = true, right = control.DOT_OUTSET, top = control.DOT_OUTSET, status.StatusDot { kind = kind, size = 8 } }
			end)
			else nil,
	}
end

M.URGENCY = {
	approval = 1,
	input = 2,
	failed = 3,
	limited = 4,
	working = 5,
	waiting = 6,
	connecting = 7,
	plan = 8,
	done = 9,
} :: { [string]: number }
function M.pressing(sessions: { { status: status.Kind? } }): status.Kind?
	local best: status.Kind? = nil
	for _, s in sessions do
		if s.status and (best == nil or M.URGENCY[s.status] < M.URGENCY[best :: string]) then
			best = s.status
		end
	end
	return best
end

export type FrameProps = {
	name: string | () -> string,
	lead: Node?,
	leads: (() -> boolean)?,
	words: Node,
	h: (number | () -> number)?,
	hovered: State<boolean>?,
	selected: (() -> boolean)?,
	on_click: (() -> ())?,
	indent: (() -> number)?,
	class: string?,
	id: string?,
	provide: { [string]: any }?,
}

local function words_inset(): number
	return (ui.theme.get("space.2") :: number)
end

function M.Frame(r: FrameProps): Node
	local hovered = r.hovered or ui.use_state(false)
	local leads = r.leads
	local function slot_w(): number
		return if leads and not leads() then words_inset() else M.SLOT
	end
	local content: { any } = {
		ui.div {
			w = if leads then motion.tween(ui.computed(slot_w), motion.step("slow", "enter")) else M.SLOT,
			h = M.SLOT,
			shrink = 0,
			items = "center",
			justify = "center",
			overflow = if leads then "hidden" else nil,
			color = "$text.secondary",
			ui.div {
				y = M.OPTICAL,
				opacity = if leads
					then function(): number
						return if leads() then 1 else 0
					end
					else nil,
				r.lead,
			},
		},
		ui.div { grow = 1, min_w = 0, h_full = true, r.words },
	}
	if r.indent then
		local indent = r.indent
		table.insert(content, 1, ui.div {
			w = function(): number
				return indent()
			end,
			hidden = function(): boolean
				return indent() <= 0
			end,
			shrink = 0,
		})
	end
	return Surface {
		id = r.id,
		class = r.class,
		provide = r.provide,
		depth = "flat",
		selected = function(): boolean
			return r.selected ~= nil and r.selected()
		end,
		on_click = r.on_click,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		label = r.name,
		w_full = true,
		h = if type(r.h) == "function"
			then motion.tween(ui.computed(r.h :: () -> number), motion.step("slow", "enter"))
			else (r.h :: number?) or M.SLOT,
		shrink = 0,
		border = 0,
		overflow = "hidden",
		ui.row { w_full = true, h_full = true, items = "start", table.unpack(content) },
	}
end

export type RowProps = {
	cur: () -> Session,
	name: (() -> string)?,
	on_click: (() -> ())?,
	selected: (() -> boolean)?,
	harness: (() -> boolean)?,
	tree: (() -> Tree?)?,
	jump: (() -> number?)?,
	class: string?,
	gap: number?,
	menu: (() -> { any }?)?,
	compact: (() -> boolean)?,
	detail: (() -> string)?,
	branch: (() -> boolean)?,
	title_lead: Node?,
	title_lead_shown: (() -> boolean)?,
	lead: Node?,
	action: Node?,
	primary: boolean?,
}

function M.row_h(compact: boolean, detail: string?): number
	if compact or detail == nil or detail == "" then
		return M.SLOT
	end
	return M.TALL
end

function M.Row(props: RowProps): Node
	local cur = props.cur
	local hovered = ui.use_state(false)
	local function strong(): boolean
		local s = cur()
		return s.status ~= nil or (props.selected ~= nil and props.selected())
	end
	local harness = props.harness or function(): boolean
		return true
	end
	local function lead_at(): number
		return if harness() then (M.SLOT - 14) / 2 else words_inset()
	end
	local tree = props.tree
	local compact = props.compact or function(): boolean
		return true
	end
	local detail = props.detail or function(): string
		return ""
	end
	local function second_shown(): boolean
		return not compact() and detail() ~= ""
	end
	local title: Node = M.label(function(): string
		return cur().title
	end, strong, nil, nil, if props.primary then "$text.primary" else nil)
	if props.title_lead then
		title = ui.row {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.tight",
			items = "center",
			ui.show(props.title_lead_shown or function(): boolean
				return true
			end, ui.div { shrink = 0, y = M.OPTICAL, props.title_lead }),
			title,
		}
	end
	local body = M.Frame {
		class = props.class,
		h = function(): number
			return M.row_h(compact(), detail())
		end,
		name = props.name or function(): string
			return cur().title
		end,
		hovered = hovered,
		selected = props.selected,
		on_click = props.on_click,
		leads = harness,
		lead = props.lead or M.mark(cur, strong),
		indent = if tree
			then function(): number
				local t = tree()
				return if t then M.gutter(t) else 0
			end
			else nil,
		words = ui.column {
			w_full = true,
			gap = "$zeron.space.hair",
			M.line(
				ui.row {
					class = "session-title",
					grow = 1,
					min_w = 0,
					items = "center",
					title,
				},
				M.subagents(function(): number
					return cur().subagents or 0
				end),
				M.Corner { cur = cur, hovered = hovered, jump = props.jump, action = props.action }
			),
			ui.div {
				mt = ui.raw(M.PULL, "up a row's inset, under the title"),
				M.second_line(detail, props.branch or function(): boolean
					return false
				end, second_shown),
			},
		},
	}
	local menu = props.menu
	if menu then
		body = ContextMenu {
			label = locale.t("ds.sidebar.session_actions"),
			ring = "$radius.md",
			w_full = true,
			shrink = 0,
			items = function(): any
				return menu()
			end,
			body,
		}
	end
	if tree then
		return M.on_tree(body, tree, lead_at, props.gap)
	end
	return body
end

export type HeaderProps = {
	id: string?,
	name: () -> string,
	icon: Icon.Name?,
	lead: ((badge: () -> status.Kind?) -> Node)?,
	count: () -> number,
	open: () -> boolean,
	on_toggle: () -> (),
	pressing: (() -> status.Kind?)?,
	leads: (() -> boolean)?,
	tree: (() -> Tree?)?,
	gap: number?,
	trail: Node?,
}

function M.Header(props: HeaderProps): Node
	local open = props.open
	local function folded(): boolean
		return not open()
	end
	local tree = props.tree
	local leads = props.leads
	local hovered = ui.use_state(false)
	local body = M.Frame {
		id = props.id,
		class = "section-header",
		hovered = hovered,
		indent = if tree
			then function(): number
				local t = tree()
				return if t then M.gutter(t) else 0
			end
			else nil,
		name = props.name,
		leads = props.leads,
		lead = (function(): Node
			local function badge(): status.Kind?
				return if folded() and props.pressing then props.pressing() else nil
			end
			if props.lead then
				return props.lead(badge)
			end
			return M.tile(Icon { name = props.icon or "folder", size = "xs" }, badge)
		end)(),
		words = M.header_words(
			props.name,
			function(): string
				return tostring(props.count())
			end,
			folded,
			props.trail,
			if props.trail
				then function(): boolean
					return hovered:get()
				end
				else nil
		),
		on_click = props.on_toggle,
	}
	if tree then
		return M.on_tree(body, tree, function(): number
			return if leads == nil or leads() then (M.SLOT - 18) / 2 else words_inset()
		end, props.gap)
	end
	return body
end

export type PagerProps = {
	id: string?,
	whole: () -> boolean,
	more: () -> number,
	on_click: () -> (),
	harness: (() -> boolean)?,
	tree: (() -> Tree?)?,
}

function M.Pager(props: PagerProps): Node
	local says = M.pager_says(props.whole, props.more)
	local tree = props.tree
	local body = M.Frame {
		id = props.id,
		class = "group-pager",
		name = says,
		leads = function(): boolean
			return false
		end,
		lead = ui.div {},
		indent = if tree
			then function(): number
				local t = tree()
				return if t then M.gutter(t) else 0
			end
			else nil,
		words = M.pager_words(says),
		on_click = props.on_click,
	}
	if tree then
		return M.on_tree(body, tree, function(): number
			return words_inset()
		end)
	end
	return body
end

M.FOLD = { open = 260, close = 240, ease = motion.EASE }

export type FoldProps = {
	open: () -> boolean,
	h: () -> number,
	body: Node,
}

function M.Fold(props: FoldProps): Node
	local was = props.open()
	local mounted = ui.use_state(was)
	local amount = ui.use_state(if was then 1 else 0)
	local going: any = nil
	local folds = 0
	ui.effect(function()
		local on = props.open()
		if on == was then
			return
		end
		was = on
		if going then
			going:cancel()
			going = nil
		end
		if on then
			mounted:set(true)
		end
		folds += 1
		local this = folds
		going = anime.animate(amount, motion.params({
			value = if on then 1 else 0,
			duration = if on then M.FOLD.open else M.FOLD.close,
			ease = M.FOLD.ease,
			onComplete = function()
				if folds == this then
					going = nil
				end
				if not props.open() then
					mounted:set(false)
				end
			end,
		}))
	end)
	return ui.show(
		function(): boolean
			return mounted:get()
		end,
		ui.div {
			w_full = true,
			overflow = "hidden",
			-- (A body placed out of the flow sits against it: its height
			-- given, it isn't squeezed as the box eases, nor counted as
			-- spilling out of the clip.)
			relative = true,
			-- (Whole points: a list inside lays its rows out again at every
			-- fraction, and zgx's layout never settles on some.)
			h = function(): number
				return math.floor(props.h() * amount:get() + 0.5)
			end,
			opacity = function(): number
				return amount:get()
			end,
			props.body,
		}
	)
end

return M
