local Icon = require("@self/icon")
local control = require("@self/control")
local locale = require("@self/locale")
local FadeText = require("@self/fade_text")
local Tooltip = require("@self/tooltip")
local Text = require("@self/text")

local M = {}

export type Tone = "neutral" | "accent" | "info" | "success" | "warning" | "danger"
export type Look = "soft" | "solid" | "outline"
export type Size = "sm" | "md"

export type Props = {
	[number]: (string | Message | () -> string)?,
	tone: Tone?,
	color: string?,
	look: Look?,
	size: Size?,
	shape: ("rounded" | "pill")?,
	icon: (Icon.Name | () -> Icon.Name)?,
	dot: boolean?,
	tabular: boolean?,
	mono: boolean?,
	tooltip: (string | Message | Node | (() -> string) | false)?,
	class: string?,
	tooltip_delay: number?,
	max_w: number?,
	label: Label?,
	lit: (() -> boolean)?,
}

M.INK = "$zeron.badge.ink"

local SIZE = {
	sm = { h = 16, px = "$space.1", gap = ui.raw(3, "the sidebar badge's glyph gap"), text = "$font.size.xs", icon = 11, radius = "$radius.sm" },
	md = { h = 20, px = "$zeron.space.tight", gap = "$space.1", text = "$font.size.sm", icon = 12, radius = "$radius.md" },
}

-- A solid badge's fill, by tone (the tone's `solid`, a theme's to move).
local SOLID = {
	neutral = "$text.tertiary",
	accent = "$accent",
	info = "$zeron.tone.info.solid",
	success = "$zeron.tone.success.solid",
	warning = "$zeron.tone.warning.solid",
	danger = "$zeron.tone.danger.solid",
}

local function ink_of(props: Props): string
	if props.color then
		return props.color
	end
	return `$zeron.tone.{props.tone or "neutral"}.ink`
end

function M.Badge(props: Props): Node
	local size = SIZE[props.size or "sm"]
	local look: Look = props.look or "soft"
	local ink = ink_of(props)
	local radius = if props.shape == "pill" then "$radius.full" else size.radius
	local text = props[1]
	local children: { any } = {}
	if look == "soft" then
		if props.color or props.tone == nil or props.tone == "neutral" then
			table.insert(children, ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				rounded = radius,
				bg = if props.color then props.color else "$text.primary",
				opacity = if props.color and props.lit
					then function(): string
						return if (props.lit :: () -> boolean)() then "$zeron.badge.lit.wash" else "$zeron.badge.wash"
					end
					elseif props.color then "$zeron.badge.wash"
					else 0.07,
				pointer_events = "none",
			})
		else
			table.insert(children, ui.div {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				rounded = radius,
				bg = `$zeron.tone.{props.tone}.wash`,
				pointer_events = "none",
			})
		end
	end
	local fg = if look == "solid" then "$zeron.check.mark" else ink
	if props.dot then
		table.insert(children, ui.div { w = control.DOT.md, h = control.DOT.md, shrink = 0, rounded = "$radius.full", bg = fg })
	end
	if props.icon then
		table.insert(children, ui.div { shrink = 0, y = control.NUDGE, Icon { name = props.icon, size = size.icon } })
	end
	if text then
		if props.max_w then
			table.insert(children, FadeText {
				text,
				shrink = 1,
				min_w = 0,
				text_size = size.text,
				weight = "$font.weight.medium",
				tabular = props.tabular,
				font = if props.mono then "$font.mono" else nil,
			})
		else
			table.insert(children, ui.text {
				text,
				literal = true,
				text_size = size.text,
				weight = "$font.weight.medium",
				tabular = props.tabular,
				font = if props.mono then "$font.mono" else nil,
			})
		end
	end
	return ui.row {
		shrink = 0,
		relative = true,
		h = size.h,
		min_w = size.h,
		px = if text then size.px else 0,
		justify = "center",
		gap = size.gap,
		items = "center",
		rounded = radius,
		color = fg,
		opacity = if look == "soft" and props.color and props.lit
			then function(): string
				return if (props.lit :: () -> boolean)() then "$zeron.badge.lit.ink" else "$zeron.badge.ink"
			end
			elseif look == "soft" and props.color then "$zeron.badge.ink"
			else nil,
		bg = if look == "solid" then (props.color or SOLID[props.tone or "neutral"]) else nil,
		border = if look == "outline" then 1 else nil,
		border_color = if look == "outline" then ink else nil,
		class = props.class,
		max_w = props.max_w,
		tooltip = Tooltip.of(props.tooltip),
		tooltip_delay = props.tooltip_delay,
		label = props.label,
		table.unpack(children),
	}
end

export type TagProps = {
	[number]: (string | Message | () -> string)?,
	-- Its words in runs of their own inks (a branch's ↑2 ↓1), in their place.
	parts: { Node }?,
	-- Its words in the mono face (a commit's id).
	mono: boolean?,
	id: string?,
	-- What it says to assistive technology, past its words.
	label: Label?,
	tooltip: any?,
	-- A click that goes somewhere is a "link"; else a "button".
	role: ("button" | "link")?,
	icon: Icon.Name?,
	hue: string?,
	selected: (boolean | () -> boolean)?,
	invalid: boolean?,
	on_click: (() -> ())?,
	on_remove: (() -> ())?,
	size: Size?,
	-- Out of reach (a value, a state or a function): dimmed, no click.
	disabled: (boolean | State<boolean> | () -> boolean)?,
}

function M.Tag(props: TagProps): Node
	local sm = props.size == "sm"
	local h = if sm then 20 else 24
	local selected = props.selected
	local function on(): boolean
		return if type(selected) == "function" then selected() else selected == true
	end
	local remove: Node? = nil
	if props.on_remove then
		remove = ui.button {
			label = locale.t("ds.badge.remove", { name = control.text(props[1]) or "" }),
			w = h - 6,
			h = h - 6,
			px = 0,
			py = 0,
			-- As far from the chip's end as from its top: past its own padding.
			mr = if sm then control.PULL.close_in_chip.sm else control.PULL.close_in_chip.md,
			justify = "center",
			rounded = "$zeron.tag.remove_radius",
			bg = "transparent",
			color = "$text.tertiary",
			cursor = "pointer",
			hover = control.wash("$text.primary"),
			active = { bg = "$pressed", color = "$text.primary" },
			focus = control.ring,
			on_click = props.on_remove,
			Icon { name = "close", size = if sm then "micro" else "xs" },
		}
	end
	local on_click = props.on_click
	local inside: { Node } = table.clone(props.parts or {
		Text { props[1] :: any, style = if props.mono then "mono_small" elseif sm then "label" else "caption_strong", tone = "inherit" },
	})
	if remove then
		table.insert(inside, remove)
	end
	return ui.row {
		id = props.id,
		label = props.label,
		tooltip = props.tooltip,
		shrink = 0,
		h = h,
		px = if sm then "$zeron.space.tight" else "$space.2",
		gap = "$space.1",
		items = "center",
		rounded = "$radius.md",
		border = control.HAIRLINE,
		role = if on_click then (props.role or "button") else nil,
		on_key = if on_click
			then function(e: any): boolean
				if (e.key == "Enter" or e.key == " ") and control.value(props.disabled) ~= true then
					on_click()
					return true
				end
				return false
			end
			else nil,
		focusable = if props.on_click
			then (function(): boolean
				return control.value(props.disabled) ~= true
			end) :: any
			else false,
		cursor = if props.on_click
			then (function(): string
				return if control.value(props.disabled) == true then "default" else "pointer"
			end) :: any
			else nil,
		disabled = props.disabled :: any,
		opacity = control.faded(props.disabled),
		on_click = props.on_click,
		focus = if props.on_click then control.ring else nil,
		bg = function()
			if props.invalid then
				return "$zeron.tone.danger.wash"
			end
			return if on() then "$zeron.selected.flat.bg" else "$zeron.secondary.bg"
		end,
		border_color = function()
			if props.invalid then
				return "$zeron.tone.danger.edge"
			end
			return if on() then "$zeron.selected.ring" else "transparent"
		end,
		hover = if props.on_click then { bg = "$zeron.secondary.hover" } else nil,
		color = function()
			if props.invalid then
				return "$zeron.tone.danger.ink"
			end
			return if on() then "$text.primary" else "$text.secondary"
		end,
		if props.hue then ui.div { w = control.DOT.lg, h = control.DOT.lg, rounded = "$radius.full", shrink = 0, bg = `$palette.{props.hue}.500` } else nil,
		if props.icon then ui.div { shrink = 0, y = control.NUDGE, Icon { name = props.icon, size = if sm then "xs" else "sm" } } else nil,
		table.unpack(inside),
	}
end

-- A count in a pill: quiet by default (a tab's, a section's), a tone's
-- solid fill to be seen (unread, failing). Past `max` it says `max+`.
export type CountProps = { n: number | () -> number, tone: Tone?, color: string?, solid: boolean?, max: number? }

function M.Count(props: CountProps): Node
	local n = props.n
	local max = props.max or 99
	return M.Badge {
		function()
			local v = if type(n) == "function" then n() else n
			return if v > max then `{max}+` else tostring(v)
		end,
		tone = props.tone,
		color = props.color,
		look = if props.solid then "solid" else "soft",
		shape = "pill",
		tabular = true,
	}
end

-- A state's dot: a tone's ink (or a colour); while `pulse` says it is
-- live, it dims and comes back as a working agent's dot does (ds/status
-- `pulsing`: out of sight or with motion reduced, still).
export type DotProps = { tone: Tone?, color: string?, size: number?, pulse: boolean?, label: string? }

function M.Dot(props: DotProps): Node
	local size = props.size or 8
	local ink = if props.color then props.color else `$zeron.tone.{props.tone or "neutral"}.ink`
	local dot: ContainerProps = {
		w = size,
		h = size,
		shrink = 0,
		rounded = "$radius.full",
		bg = ink,
		label = props.label,
		role = if props.label then "img" else nil,
	}
	if props.pulse then
		return require("@self/status").pulsing(dot)
	end
	return ui.div(dot)
end

export type PrState = "open" | "merged" | "closed" | "draft"
local PR: { [PrState]: { icon: Icon.Name, label: string } } = {
	open = { icon = "pull-request", label = "ds.badge.pr.open" },
	merged = { icon = "git-merge", label = "ds.badge.pr.merged" },
	closed = { icon = "pull-request-closed", label = "ds.badge.pr.closed" },
	draft = { icon = "pull-request-draft", label = "ds.badge.pr.draft" },
}

function M.PullRequest(props: { state: PrState, number: number?, size: Size?, title: string?, lit: (() -> boolean)? }): Node
	local s = PR[props.state] or PR.open
	local state = if PR[props.state] then props.state else "open"
	return M.Badge {
		if props.number then tostring(props.number) else locale.t(s.label),
		color = `$zeron.pr.{state}`,
		icon = s.icon,
		size = props.size,
		tabular = props.number ~= nil,
		tooltip = if props.title then locale.s("ds.badge.pr.tooltip", { state = locale.s(s.label), title = props.title }) else locale.s(s.label),
		label = if props.number
			then locale.t("ds.badge.pr.label", { n = tostring(props.number), state = state })
			else locale.t(s.label),
		lit = props.lit,
	}
end

export type ReviewState = "approved" | "changes" | "commented" | "pending"
local REVIEW: { [ReviewState]: { icon: Icon.Name, label: string } } = {
	approved = { icon = "check-circle", label = "ds.badge.review.approved" },
	changes = { icon = "danger-triangle", label = "ds.badge.review.changes" },
	commented = { icon = "chat-round-line", label = "ds.badge.review.commented" },
	pending = { icon = "clock-circle", label = "ds.badge.review.pending" },
}

function M.Review(props: { state: ReviewState, size: Size? }): Node
	local s = REVIEW[props.state] or REVIEW.pending
	return M.Badge { locale.t(s.label), color = `$zeron.review.{props.state}`, icon = s.icon, size = props.size or "md" }
end

export type ChecksState = "passing" | "failing" | "running"
local CHECKS: { [ChecksState]: { icon: Icon.Name, label: string } } = {
	passing = { icon = "check-circle", label = "ds.badge.checks.passing" },
	failing = { icon = "close-circle", label = "ds.badge.checks.failing" },
	running = { icon = "clock-circle", label = "ds.badge.checks.running" },
}

function M.Checks(props: { state: ChecksState, passed: number?, total: number?, size: Size? }): Node
	local s = CHECKS[props.state] or CHECKS.running
	local text: string | Message = if props.total then `{props.passed or 0}/{props.total}` else locale.t(s.label)
	return M.Badge {
		text,
		color = `$zeron.checks.{props.state}`,
		icon = s.icon,
		size = props.size or "md",
		tabular = props.total ~= nil,
		tooltip = if props.total then locale.s(s.label) else nil,
		label = locale.t(s.label),
	}
end

export type FileState = "added" | "modified" | "deleted" | "renamed" | "untracked" | "conflict"
local FILE: { [FileState]: { letter: string, label: string } } = {
	added = { letter = "A", label = "ds.badge.file.added" },
	modified = { letter = "M", label = "ds.badge.file.modified" },
	deleted = { letter = "D", label = "ds.badge.file.deleted" },
	renamed = { letter = "R", label = "ds.badge.file.renamed" },
	untracked = { letter = "U", label = "ds.badge.file.untracked" },
	conflict = { letter = "!", label = "ds.badge.file.conflict" },
}

function M.FileStatus(props: { status: FileState, look: ("letter" | "badge")? }): Node
	local s = FILE[props.status] or FILE.modified
	if props.look == "badge" then
		return M.Badge { locale.t(s.label), color = `$zeron.git.{props.status}` }
	end
	return ui.text {
		s.letter,
		shrink = 0,
		w = control.ICON.sm,
		align = "center",
		font = "$font.mono",
		text_size = "$font.size.sm",
		weight = "$font.weight.medium",
		color = `$zeron.git.{props.status}`,
		tooltip = locale.s(s.label),
	}
end

local function short(n: number): string
	if n >= 10000 then
		return `{math.floor(n / 1000)}k`
	elseif n >= 1000 then
		return string.format("%.1fk", n / 1000)
	end
	return tostring(n)
end

function M.DiffStat(props: { added: number, removed: number, bar: boolean?, size: Size? }): Node
	local sm = (props.size or "sm") == "sm"
	local text = if sm then "$font.size.xs" else "$font.size.sm"
	local bar: Node? = nil
	if props.bar then
		local total = props.added + props.removed
		local adds = if total == 0 then 0 else math.floor(props.added / total * 5 + 0.5)
		local dels = if total == 0 then 0 else math.min(5 - adds, math.floor(props.removed / total * 5 + 0.5))
		local blocks: { Node } = {}
		for i = 1, 5 do
			table.insert(blocks, ui.div {
				w = 6,
				h = 6,
				rounded = ui.raw(1.5, "a 6-point block's corner"),
				bg = if i <= adds then "$zeron.diff.added" elseif i <= adds + dels then "$zeron.diff.removed" else "$border.strong",
			})
		end
		bar = ui.row { gap = ui.raw(1.5, "between a diff bar's blocks"), items = "center", aria_hidden = true, table.unpack(blocks) }
	end
	return ui.row {
		shrink = 0,
		gap = "$zeron.space.tight",
		items = "center",
		label = locale.t("ds.badge.diff", { added = tostring(props.added), removed = tostring(props.removed) }),
		-- (A side with nothing in it steps back: the real change reads first.)
		ui.text { `+{short(props.added)}`, font = "$font.mono", text_size = text, tabular = true, color = if props.added == 0 then "$text.tertiary" else "$zeron.diff.added" },
		ui.text { `−{short(props.removed)}`, font = "$font.mono", text_size = text, tabular = true, color = if props.removed == 0 then "$text.tertiary" else "$zeron.diff.removed" },
		bar,
	}
end

return M
