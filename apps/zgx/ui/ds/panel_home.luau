--!strict

local Icon = require("@self/icon")
local Kbd = require("@self/kbd")
local control = require("@self/control")
local status = require("@self/status")
local motion = require("@self/motion")
local locale = require("@self/locale")
local Tooltip = require("@self/tooltip")
local SessionRow = require("@self/session_row")
local Tile = require("@self/tile")
local ContextMenu = require("@self/context_menu")
local IconButton = require("@self/icon_button").IconButton
local Button = require("@self/button")

local M = {}

M.ROW_H = SessionRow.SLOT
M.ROW_RADIUS = "$radius.lg"
M.ICON = 18
local PAD = "$space.2"
local PAD_PT = 8
M.LANE_H = 32
M.LANE_FIRST = 5
local SLIDE = { duration = 260, ease = "out(3)" }

function M.inner(inset: number, outer: any?): any
	return ui.raw(control.nest(outer or M.ROW_RADIUS, inset), "nested in the panel home's row")
end

export type RowProps = {
	icon: (Icon.Name | Node)?,
	label: string | Message | () -> string,
	trail: Node?,
	on_click: (() -> ())?,
	id: string?,
	name: (string | Message | () -> string)?,
	tooltip: (string | () -> string)?,
	tone: ("normal" | "muted")?,
	lead: Node?,
	class: string?,
	h: number?,
	-- A second line under its label, quieter (what it is, when): the row a
	-- session row's tall height.
	meta: (string | Message | () -> string)?,
}

local function glyph(icon: (Icon.Name | Node)?, lead: Node?, muted: boolean): Node
	local inside: Node? = lead
	if not inside and icon ~= nil then
		inside = if type(icon) == "string" then Icon { name = icon :: Icon.Name, size = M.ICON } else icon :: Node
	end
	return ui.row {
		w = M.ICON,
		h = M.ICON,
		shrink = 0,
		items = "center",
		justify = "center",
		color = if muted then "$text.tertiary" else "$text.secondary",
		inside,
	}
end

function M.Row(props: RowProps): Node
	local muted = props.tone == "muted"
	local h = props.h or (if props.meta then SessionRow.TALL else M.ROW_H)
	local words: Node = ui.text { props.label, literal = true, grow = 1, min_w = 0, truncate = true, text_size = "$font.size.md" }
	if props.meta then
		words = ui.column {
			grow = 1,
			min_w = 0,
			ui.text { props.label, literal = true, w_full = true, truncate = true, text_size = "$font.size.md" },
			ui.text { props.meta, literal = true, w_full = true, truncate = true, text_size = "$font.size.sm", color = "$text.tertiary" },
		}
	end
	local box: { [any]: any } = {
		id = props.id,
		class = props.class,
		w_full = true,
		h = h,
		shrink = 0,
		px = PAD,
		gap = "$space.3",
		items = "center",
		rounded = M.ROW_RADIUS,
		color = if muted then "$text.secondary" else "$text.primary",
		theme = { radius = { sm = control.nest(M.ROW_RADIUS, (h - 20) / 2) } },
		glyph(props.icon, props.lead, muted),
		words,
		props.trail,
	}
	if props.on_click then
		box.role = "button"
		box.label = props.name or props.label
		box.focusable = true
		box.cursor = "pointer"
		box.hover = { bg = "$hover", color = "$text.primary" }
		box.focus = control.ring
		local click = props.on_click
		box.on_click = click
		box.on_key = function(e: any): boolean?
			if (e.key == "Enter" or e.key == " ") and not (e.cmd or e.ctrl or e.alt) then
				click()
				return true
			end
			return nil
		end
	else
		box.label = props.name or props.label
	end
	if props.tooltip then
		box.tooltip = Tooltip.of(props.tooltip)
		box.tooltip_placement = require("@self/icon_button").placement("left")
	end
	return ui.row(box)
end

export type ChoiceProps = { id: string, icon: Icon.Name, label: string | Message, key: string, on_click: () -> () }

function M.Choice(props: ChoiceProps): Node
	return M.Row {
		id = props.id,
		class = "panel-home-choice",
		icon = props.icon,
		label = props.label,
		on_click = props.on_click,
		trail = Kbd { text = props.key, size = "md", tone = "quiet" },
	}
end

function M.Heading(props: { label: string | Message | () -> string, trail: Node? }): Node
	return ui.row {
		w_full = true,
		h = 28,
		px = PAD,
		items = "center",
		gap = "$space.2",
		ui.text { props.label, literal = true, grow = 1, min_w = 0, truncate = true, text_size = "$font.size.xs", weight = "$font.weight.medium", color = "$text.tertiary" },
		props.trail,
	}
end

-- A heading's one action, at its end: a word, quiet ("Add", "See all",
-- "Edit"), its name saying more where the word alone wouldn't.
function M.Action(
	props: {
		label: string | Message,
		on_click: () -> (),
		id: string?,
		name: (string | Message | () -> string)?,
	}
): Node
	return Button {
		props.label :: any,
		id = props.id,
		label = props.name,
		tone = "ghost",
		size = "xs",
		shrink = 0,
		on_click = props.on_click,
	}
end

-- A face that edits what it's the face of: the face as a button, a pen on
-- its corner under the pointer or the keys, its name and tooltip saying so.
local PEN = "$zeron.icon_button.sm"
function M.Face(props: {
	face: Node,
	label: string | Message | () -> string,
	on_click: () -> (),
	id: string?,
}): Node
	local hovered = ui.use_state(false)
	local focused = ui.use_state(false)
	return ui.button {
		id = props.id,
		label = props.label :: any,
		tooltip = Tooltip { props.label :: any },
		relative = true,
		shrink = 0,
		p = 0,
		rounded = "$radius.lg",
		focus = control.ring,
		cursor = "pointer",
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_focus = function()
			focused:set(true)
		end,
		on_blur = function()
			focused:set(false)
		end,
		on_click = props.on_click,
		props.face,
		ui.row {
			absolute = true,
			bottom = 0,
			inset_end = 0,
			w = PEN,
			h = PEN,
			items = "center",
			justify = "center",
			rounded = "$radius.full",
			bg = "$surface.raised",
			border = 1,
			border_color = "$border.subtle",
			color = "$text.secondary",
			aria_hidden = true,
			pointer_events = "none",
			opacity = ui.tween(
				ui.computed(function(): number
					return if hovered:get() or focused:get() then 1 else 0
				end),
				motion.hover()
			),
			Icon { name = "pen", size = 14 },
		},
	}
end

export type LaneGroup = { key: string, name: string, kind: "project" | "device", hue: string?, src: string?, emoji: string?, here: boolean?, cloud: boolean? }
export type Lane = {
	id: string,
	title: string,
	status: string?,
	agent: string?,
	at: number?,
	created: number?,
	corner: string?,
	project: { id: string, name: string, hue: string?, src: string?, emoji: string? }?,
	device: { id: string, name: string, here: boolean?, cloud: boolean? }?,
	branch: string?,
	detail: string?,
	faded: boolean?,
	group: LaneGroup?,
}
export type View = { compact: boolean?, organize: string?, sort: string?, details: { [string]: any }? }
export type LanesProps = {
	id: string,
	list: string,
	label: string | Message,
	open: () -> boolean,
	on_toggle: () -> (),
	items: () -> { Lane },
	name: (lane: Lane) -> string,
	on_open: (lane: Lane) -> (),
	group_open: (key: string) -> boolean,
	on_group_toggle: (key: string) -> (),
	expanded: (key: string) -> boolean,
	on_expand: (key: string, whole: boolean) -> (),
	view: (() -> View)?,
	flat: boolean?,
	on_archive: ((lane: Lane) -> ())?,
	menu: ((lane: Lane) -> { any }?)?,
	icon: ((lane: Lane) -> Icon.Name?)?,
	tooltip: ((lane: Lane) -> string)?,
	working_first: (() -> boolean)?,
	options: (() -> { ContextMenu.Entry }?)?,
	on_new: ((groups: { LaneGroup }) -> ())?,
	new_label: ((group: LaneGroup) -> string)?,
}

local function active(l: Lane): boolean
	local k = l.status
	return k == "working" or k == "running" or k == "input" or k == "approval" or k == "done" or k == "failed"
end

local function at_work(l: Lane): boolean
	return l.status == "working" or l.status == "running"
end

local function as_session(l: Lane): SessionRow.Session
	local k = if l.status == "running" then "working" else l.status
	return {
		id = l.id,
		title = l.title,
		status = if k and status.KINDS[k :: any] then k :: any else nil,
		agent = l.agent :: any,
		time = l.corner or l.at,
	}
end

type Item = {
	kind: "group" | "lane" | "pager",
	key: string,
	gkey: string,
	group: LaneGroup?,
	lane: Lane?,
	n: number?,
	pressing: string?,
	whole: boolean?,
	last: boolean?,
	groups: number?,
	path: { LaneGroup }?,
	through: boolean?,
}

function M.Lanes(props: LanesProps): Node
	local function view(): View
		return if props.view then props.view() else {}
	end
	local function on(option: string): boolean
		local d = view().details
		return not (d and d[option] == false)
	end
	local function harness(): boolean
		return props.icon ~= nil or on("harness")
	end
	local function keep(): boolean
		return on("keep_active")
	end
	local function compact(): boolean
		return view().compact ~= false
	end
	local function levels(): { string }
		return if props.flat then {} else SessionRow.levels(view().organize)
	end
	local function organize(): string
		return SessionRow.organize_key(levels())
	end
	local function group_at(l: Lane, level: string, prefix: string): LaneGroup?
		if not (l.project or l.device) then
			return nil
		end
		if level == "project" then
			local p = l.project
			if p then
				return { key = `{prefix}project:{p.id}`, name = p.name, kind = "project", hue = p.hue or "gray", src = p.src, emoji = p.emoji, project = p.id }
			end
			return { key = `{prefix}project:none`, name = locale.s("shell.sidebar.chats"), kind = "project", hue = "gray" }
		end
		local d = l.device
		return {
			key = `{prefix}device:{if d then d.id else "none"}`,
			name = if d then d.name else locale.s("ds.sidebar.unknown_device"),
			kind = "device",
			here = d ~= nil and d.here == true,
			cloud = d ~= nil and d.cloud == true,
		}
	end
	local function detail_of(l: Lane): string
		if l.detail then
			return l.detail
		end
		return SessionRow.detail(
			if l.project then l.project.name else nil,
			if l.device then l.device.name else nil,
			l.branch,
			organize(),
			on("location"),
			on("branch")
		)
	end
	local function sort_key(l: Lane): number
		if view().sort == "created" then
			return l.created or l.at or -math.huge
		end
		return l.at or -math.huge
	end
	local all = ui.computed(props.items)
	local solo: Item? = nil
	local solo_state = ui.use_state(nil :: Item?)
	local items = ui.computed(function(): { Item }
		solo = nil
		local list = table.clone(all:get())
		local came: { [Lane]: number } = {}
		for i, l in list do
			came[l] = i
		end
		local first = props.working_first ~= nil and props.working_first()
		table.sort(list, function(a: Lane, b: Lane): boolean
			if first then
				local wa, wb = at_work(a), at_work(b)
				if wa ~= wb then
					return wa
				end
			end
			local x, y = sort_key(a), sort_key(b)
			if x ~= y then
				return x > y
			end
			return came[a] < came[b]
		end)
		type Node_ = { group: LaneGroup?, lanes: { Lane }, children: { Node_ }? }
		local function grouped(lanes: { Lane }, level: string?, prefix: string): { Node_ }
			local order: { string } = {}
			local by: { [string]: Node_ } = {}
			for _, l in lanes do
				local group = if level then group_at(l, level, prefix) else nil
				local key = if group then group.key else `{prefix}all`
				local g = by[key]
				if not g then
					g = { group = group, lanes = {} }
					by[key] = g
					table.insert(order, key)
				end
				table.insert(g.lanes, l)
			end
			local newest: { [string]: number } = {}
			local rank: { [string]: number } = {}
			for i, k in order do
				rank[k] = i
				local best = -math.huge
				for _, l in by[k].lanes do
					best = math.max(best, sort_key(l))
				end
				newest[k] = best
			end
			table.sort(order, function(a: string, b: string): boolean
				if newest[a] ~= newest[b] then
					return newest[a] > newest[b]
				end
				return rank[a] < rank[b]
			end)
			local out: { Node_ } = {}
			for _, k in order do
				table.insert(out, by[k])
			end
			return out
		end
		local lv = levels()
		local tops = grouped(list, lv[1], "")
		if lv[2] then
			for _, g in tops do
				if g.group then
					g.children = grouped(g.lanes, lv[2], `{g.group.key}/`)
				end
			end
		end
		local out: { Item } = {}
		local function pressing_of(lanes: { Lane }): string?
			local ss = {}
			for _, l in lanes do
				table.insert(ss, as_session(l))
			end
			return SessionRow.pressing(ss)
		end
		local function any_active(lanes: { Lane }): boolean
			for _, l in lanes do
				if active(l) then
					return true
				end
			end
			return false
		end
		local function emit(g: Node_, path: { LaneGroup }, only_active: boolean)
			local gkey = if g.group then g.group.key else "all"
			local here = table.clone(path)
			if g.group then
				table.insert(here, g.group)
				table.insert(out, { kind = "group", key = `g:{gkey}`, gkey = gkey, group = g.group, path = path, n = #g.lanes, pressing = pressing_of(g.lanes) })
			end
			local open = (g.group == nil or props.group_open(gkey)) and not only_active
			if g.children then
				local pkey = `{gkey}/groups`
				local whole = props.expanded(pkey)
				local spans: { { from: number, to: number } } = {}
				local hidden = 0
				for i, c in g.children do
					local active_here = keep() and any_active(c.lanes)
					if open then
						if whole or i <= M.LANE_FIRST or active_here then
							local from = #out + 1
							emit(c, here, false)
							table.insert(spans, { from = from, to = #out })
						else
							hidden += 1
						end
					elseif active_here then
						local from = #out + 1
						emit(c, here, true)
						table.insert(spans, { from = from, to = #out })
					end
				end
				local paged = open and ((whole and #g.children > M.LANE_FIRST) or hidden > 0)
				if paged then
					table.insert(out, { kind = "pager", key = `p:{pkey}`, gkey = pkey, group = g.group, path = here, n = hidden, whole = whole, last = true, groups = #tops })
				end
				for i, span in spans do
					local final = i == #spans and not paged
					out[span.from].last = final
					if not final then
						for j = span.from + 1, span.to do
							out[j].through = true
						end
					end
				end
				return
			end
			local lanes = g.lanes
			local shown: { Lane } = {}
			local hidden = 0
			local whole = props.expanded(gkey)
			if open then
				for i, l in lanes do
					if whole or #lanes <= M.LANE_FIRST or i <= M.LANE_FIRST or active(l) then
						table.insert(shown, l)
					else
						hidden += 1
					end
				end
			elseif keep() then
				for _, l in lanes do
					if active(l) then
						table.insert(shown, l)
					end
				end
			end
			local paged = open and ((whole and #lanes > M.LANE_FIRST) or hidden > 0)
			for i, l in shown do
				table.insert(out, { kind = "lane", key = `l:{l.id}`, gkey = gkey, group = g.group, path = here, lane = l, last = i == #shown and not paged })
			end
			if paged then
				local pager: Item = { kind = "pager", key = `p:{gkey}`, gkey = gkey, group = g.group, path = here, n = hidden, whole = whole, last = true, groups = #tops }
				if #tops == 1 and not g.children and #path == 0 then
					solo = pager
				else
					table.insert(out, pager)
				end
			end
		end
		for _, g in tops do
			emit(g, {}, false)
		end
		return out
	end)
	ui.effect(function()
		items:get()
		local was = solo_state:peek()
		local now = solo
		if was == nil and now == nil then
			return
		end
		if was and now and was.gkey == now.gkey and was.n == now.n and was.whole == now.whole then
			return
		end
		solo_state:set(if now then table.clone(now) else nil)
	end)
	local GAP = M.LANE_H - SessionRow.SLOT
	local function item_h(it: Item): number
		if it.kind == "lane" then
			return SessionRow.row_h(compact(), detail_of(it.lane :: Lane)) + GAP
		end
		return M.LANE_H
	end
	local function total_h(rows: { Item }): number
		local h = 0
		for _, it in rows do
			h += item_h(it)
		end
		return h
	end
	local height = ui.computed(function(): number
		return total_h(items:get())
	end)
	local was = items:peek()
	local was_whole = solo ~= nil and solo.whole == true
	local away: { Item }? = nil
	local settles = ui.use_state(0)
	local drawn = ui.computed(function(): { Item }
		settles:get()
		local now_raw = items:get()
		local whole = solo ~= nil and solo.whole == true
		local here: { [string]: boolean } = {}
		local dirty = false
		for i = 1, #now_raw do
			local it = now_raw[i]
			if type(it) ~= "table" or it.key == nil or here[it.key] then
				dirty = true
			else
				here[it.key] = true
			end
		end
		local now = now_raw
		if dirty then
			table.clear(here)
			local deduped: { Item } = {}
			for i = 1, #now_raw do
				local it = now_raw[i]
				if type(it) == "table" and it.key ~= nil and not here[it.key] then
					here[it.key] = true
					table.insert(deduped, it)
				end
			end
			now = deduped
		end
		if whole or solo == nil then
			away = nil
		elseif was_whole then
			away = was
		end
		was, was_whole = now, whole
		if not away then
			return now
		end
		local out = table.clone(now)
		for _, it in away do
			if type(it) == "table" and it.key ~= nil and not here[it.key] then
				here[it.key] = true
				table.insert(out, it)
			end
		end
		return out
	end)
	local heights = ui.computed(function(): { number }
		local out = {}
		for i, it in drawn:get() do
			out[i] = item_h(it)
		end
		return out
	end)
	local drawn_h = ui.computed(function(): number
		return total_h(drawn:get())
	end)
	local shown = ui.use_state(height:peek())
	local target = shown:peek()
	local going: any = nil
	local slide = 0
	ui.effect(function()
		local to = height:get()
		if to == target then
			return
		end
		target = to
		drawn:peek()
		if going then
			going:cancel()
		end
		slide += 1
		local this = slide
		going = anime.animate(shown, motion.params({
			value = to,
			duration = SLIDE.duration,
			ease = SLIDE.ease,
			onComplete = function()
				if slide == this then
					going = nil
				end
				if away then
					away = nil
					settles:set(settles:peek() + 1)
				end
			end,
		}))
	end)
	local function list_h(): number
		return math.floor(math.min(shown:get(), drawn_h:get()) + 0.5)
	end
	local function trunk_of(g: LaneGroup?): number
		if g and g.kind == "project" and not on("project_icon") then
			return 12.5
		end
		return SessionRow.SLOT / 2
	end
	local function trunk_at(path: { LaneGroup }, depth: number): number
		local x = 0
		for i = 1, depth do
			x = (if i > 1 then x + SessionRow.BEND + SessionRow.REACH else 0) + trunk_of(path[i])
		end
		return x
	end
	local function tree_of(now: State<any>): () -> SessionRow.Tree?
		return function(): SessionRow.Tree?
			local it = now:get() :: Item?
			if it == nil then
				return nil
			end
			local path = it.path or {}
			local depth = if it.kind == "group" then #path else #path
			if depth == 0 then
				return nil
			end
			return {
				trunk = function(): number
					local cur = now:get() :: Item?
					return if cur then trunk_at(cur.path or {}, #(cur.path or {})) else 0
				end,
				last = function(): boolean
					local cur = now:get() :: Item?
					return cur == nil or cur.last == true
				end,
				through = function(): { number }
					local cur = now:get() :: Item?
					if cur and cur.through and cur.path and #cur.path >= 1 then
						return { trunk_at(cur.path, 1) }
					end
					return {}
				end,
			}
		end
	end
	local function pager(now: State<any>, id: string): Node
		local function whole(): boolean
			local it = now:get() :: Item?
			return it ~= nil and it.whole == true
		end
		return SessionRow.Pager {
			id = id,
			whole = whole,
			more = function(): number
				local it = now:get() :: Item?
				return if it then it.n or 0 else 0
			end,
			on_click = function()
				local it = now:peek() :: Item?
				if it then
					props.on_expand(it.gkey, not whole())
				end
			end,
			harness = harness,
			tree = tree_of(now),
		}
	end
	local function row(first: Item?, _index: State<number>, now: State<any>): Node
		if type(first) ~= "table" then
			return ui.div {}
		end
		local gkey = first.gkey
		if first.kind == "group" then
			local g = first.group :: LaneGroup
			local on_new = props.on_new
			local plus: Node? = nil
			if on_new and not g.cloud then
				local label = if props.new_label then props.new_label(g) else g.name
				plus = IconButton {
					id = `{props.list}-new-{gkey}`,
					icon = "plus",
					label = label,
					tooltip = label,
					size = "sm",
					tone = "quiet",
					on_click = function()
						local it = now:peek() :: Item?
						if not (it and it.group) then
							return
						end
						local groups = table.clone(it.path or {})
						table.insert(groups, it.group :: LaneGroup)
						on_new(groups)
					end,
				}
			end
			return ui.div {
				w_full = true,
				h = M.LANE_H,
				SessionRow.Header {
					trail = plus,
					tree = tree_of(now),
					gap = M.LANE_H - SessionRow.SLOT,
					leads = if g.kind == "project" then function(): boolean
						return on("project_icon")
					end else nil,
					name = function(): string
						local it = now:get() :: Item
						return if it.group then it.group.name else ""
					end,
					lead = function(badge: () -> any): Node
						if g.kind == "project" then
							return SessionRow.tile(ui.text {
								string.upper(string.sub(g.name, 1, 1)),
								text_size = "$font.size.xs",
								weight = "$font.weight.semibold",
							}, badge, g.hue or "gray", g.src, g.emoji, g.project)
						end
						return SessionRow.tile(Icon { name = if g.here then "laptop" elseif g.cloud then "cloud" else "remote-server", size = 12 }, badge)
					end,
					count = function(): number
						return (now:get() :: Item).n or 0
					end,
					open = function(): boolean
						return props.group_open(gkey)
					end,
					on_toggle = function()
						props.on_group_toggle(gkey)
					end,
					pressing = function(): any
						return (now:get() :: Item).pressing
					end,
				},
			}
		elseif first.kind == "pager" then
			return ui.div { w_full = true, h = M.LANE_H, pager(now, `{props.list}-pager-{gkey}`) }
		end
		local function lane(): Lane
			return (now:get() :: Item).lane :: Lane
		end
		local tip = props.tooltip
		return ui.div {
			w_full = true,
			h = function(): number
				return item_h(now:get() :: Item)
			end,
			opacity = function(): number
				return if lane().faded then 0.5 else 1
			end,
			tooltip = if tip
				then Tooltip {
					function(): string
						return tip(lane())
					end,
				}
				else nil,
			tooltip_placement = if tip then require("@self/icon_button").placement("left") else nil,
			SessionRow.Row {
				compact = compact,
				detail = function(): string
					return detail_of(lane())
				end,
				branch = function(): boolean
					return on("branch") and lane().branch ~= nil
				end,
				title_lead = ui.presence(function(): string
					local p = lane().project
					return if p then `{p.name}\0{p.hue or ""}\0{p.src or ""}\0{p.emoji or ""}` else ""
				end, function(_key: string): Node
					local p = lane().project
					if not p then
						return ui.div {}
					end
					return Tile { label = p.name, hue = p.hue, src = p.src, emoji = p.emoji, size = 16, project = p.id }
				end),
				title_lead_shown = function(): boolean
					return on("project_icon") and lane().project ~= nil and not SessionRow.groups_by(organize(), "project")
				end,
				class = "panel-home-lane",
				lead = if props.icon
					then ui.div {
						color = "$text.tertiary",
						Icon {
							name = function(): Icon.Name
								return (props.icon :: (Lane) -> Icon.Name?)(lane()) or "global"
							end :: any,
							size = 14,
						},
					}
					else nil,
				cur = function(): SessionRow.Session
					return as_session(lane())
				end,
				name = function(): string
					return props.name(lane())
				end,
				on_click = function()
					props.on_open((now:peek() :: Item).lane :: Lane)
				end,
				harness = harness,
				tree = tree_of(now),
				gap = M.LANE_H - SessionRow.SLOT,
				menu = if props.menu
					then function(): { any }?
						return (props.menu :: (Lane) -> { any }?)(lane())
					end
					else nil,
				action = if props.on_archive
					then SessionRow.corner_button("ds.sidebar.archive", "archive-minimalistic", function()
						(props.on_archive :: (Lane) -> ())(lane())
					end)
					else nil,
			},
		}
	end
	local options = props.options
	local menu_open = ui.use_state(false)
	local hovered = ui.use_state(false)
	local open_at: ((x: number, y: number) -> boolean)? = nil
	local dots_ref = ui.ref()
	local dots: Node? = nil
	if options then
		dots = IconButton {
			id = `{props.id}-options`,
			ref = dots_ref,
			icon = "more-horizontal",
			label = locale.t("ds.sidebar.section_options"),
			tooltip = locale.s("ds.sidebar.section_options"),
			size = "sm",
			tone = "quiet",
			lit = menu_open,
			on_click = function()
				local el, at = dots_ref:peek(), open_at
				if not (el and at) then
					return
				end
				local menu_w = (ui.theme.get("zeron.menu.width") :: number?) or 232
				local x, y, w, h = el.x or 0, el.y or 0, el.width or 0, el.height or 0
				at(x + w - menu_w, y + h + 4)
			end,
		}
	end
	local part = ui.column {
		id = props.id,
		class = "panel-home-fold",
		w_full = true,
		gap = "$zeron.list.gap",
		SessionRow.Section {
			title = props.label :: any,
			open = props.open,
			on_toggle = props.on_toggle,
			count = function(): number
				return #all:get()
			end,
			trail = dots,
			trail_shown = if dots
				then function(): boolean
					return hovered:get() or menu_open:get()
				end
				else nil,
			frame = {
				id = `{props.id}-head`,
				w_full = true,
				role = "button",
				label = props.label,
				expanded = props.open,
				focusable = true,
				focus = control.ring,
				rounded = M.inner(4),
				on_hover = if options
					then function(inside: boolean)
						hovered:set(inside)
					end
					else nil,
				on_key = function(e: any): boolean?
					if (e.key == "Enter" or e.key == " ") and not (e.cmd or e.ctrl or e.alt) then
						props.on_toggle()
						return true
					end
					return nil
				end,
			},
		},
		SessionRow.Fold {
			open = props.open,
			h = function(): number
				return list_h() + (if solo_state:get() then M.LANE_H else 0)
			end,
			body = ui.column {
				w_full = true,
				gap = 0,
				ui.div {
					w_full = true,
					overflow = "hidden",
					h = list_h,
					ui.list {
						id = props.list,
						data = drawn,
						key = function(it: Item): string
							return it.key
						end,
						row = row,
						height = M.LANE_H,
						heights = function(): { number }
							return heights:get()
						end,
						w_full = true,
						virtualize = "ancestor",
					},
				},
				ui.show(function(): boolean
					return solo_state:get() ~= nil
				end, pager(solo_state, `{props.list}-pager`)),
			},
		},
	}
	if not options then
		return part
	end
	return ContextMenu {
		label = locale.t("ds.sidebar.section_options"),
		open = menu_open,
		w_full = true,
		hook = function(at: (x: number, y: number) -> boolean)
			open_at = at
		end,
		items = function(): { ContextMenu.Entry }?
			return options()
		end,
		part,
	}
end

M.PAD_PT = PAD_PT

return M
