local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local control = require("@self/control")
local SelectionMenu = require("@self/selection_menu")
local locale = require("@self/locale")
local Text = require("@self/text")
local motion = require("@self/motion")
-- (By the alias the shell mounts the menus' host by: one instance per path.)
local Links = require("@ds/links")
local sizes = require("@self/sizes")

local M = {}

-- A page in the page's card (Settings' pages, a catalog, a plugin's page, a
-- pull request), one rule for all of them: `gutter(w)` each side, `$space.6`,
-- and `$space.4` once the page is under `NARROW` wide (`w` its own width as
-- laid out, 0 not yet: wide; or whether it's narrow); its first words `TOP`
-- under the card's top; and `WIDE`, its column when it must be wider than
-- one that reads (`zeron.settings.measure`): ds/page's `width = "wide"`.
M.NARROW = 640
M.WIDE = sizes.PAGE_COLUMN
M.TOP = "$space.6"

function M.narrow(w: number): boolean
	return w > 0 and w < M.NARROW
end

function M.gutter(at: number | boolean): string
	local narrow = if type(at) == "boolean" then at else M.narrow(at)
	return if narrow then "$space.4" else "$space.6"
end

-- Where a row's words start, from a card's outer edge: its 16 inset, past
-- the card's 1 edge. A page's title, a section's, and whatever else stands
-- over or under a card (a page's tabs, a hint) start their words here, so
-- the words line up down one edge and the cards hang past it.
M.TEXT_INSET = 17

-- That inset as a padding, less `pad` (points of the node's own between its
-- edge and its words: a tab's label pad), so its ink lands on the edge.
function M.inset(pad: number?): any
	return ui.raw(M.TEXT_INSET - (pad or 0), "a row's 16 inset, past the card's 1 edge")
end

-- A hairline: across, or down (a bar's groups apart). `strong` for the
-- one rule that divides a whole page. With a label, the word sits in a
-- gap in it.
-- (Each piece's words may be messages, `ui.t`, drawn as they are; a
-- KeyValue's value stays a string or a node: it is copied as text.)
export type DividerProps = {
	vertical: boolean?,
	label: (string | Message)?,
	strong: boolean?,
	-- Its ink, for a surface with a hairline of its own (a card's).
	ink: string?,
	class: string?,
	opacity: any,
}

function M.Divider(props: DividerProps?): Node
	local p: DividerProps = props or {}
	local ink = p.ink or if p.strong then "$border" else "$border.subtle"
	if p.vertical then
		return ui.div { w = control.HAIRLINE, h = 16, shrink = 0, self = "center", bg = ink, aria_hidden = true }
	end
	if p.label then
		return ui.row {
			w_full = true,
			gap = "$space.3",
			items = "center",
			ui.div { h = control.HAIRLINE, grow = 1, bg = ink },
			Text { p.label, style = "label", tone = "tertiary", shrink = 0 },
			ui.div { h = control.HAIRLINE, grow = 1, bg = ink },
		}
	end
	return ui.div {
		class = p.class,
		h = control.HAIRLINE,
		w_full = true,
		shrink = 0,
		bg = ink,
		opacity = p.opacity,
		aria_hidden = true,
	}
end

export type LinkProps = {
	[number]: string | Message,
	on_click: (() -> ())?,
	external: boolean?,
	href: string?,
	tone: ("accent" | "quiet")?,
	size: ("sm" | "md")?,
	-- A glyph before its words (a way back's chevron).
	icon: Icon.Name?,
	-- What assistive technology calls it, when not its words.
	name: any?,
}

function M.Link(props: LinkProps): Node
	local quiet = props.tone == "quiet"
	local href = props.href
	return ui.row {
		role = "link",
		label = props.name or props[1],
		focusable = true,
		cursor = "pointer",
		gap = "$zeron.space.hair",
		items = "center",
		shrink = 0,
		rounded = "$radius.sm",
		color = if quiet then "$text.secondary" else "$zeron.tone.accent.ink",
		hover = { underline = true, color = if quiet then "$text.primary" else "$zeron.tone.accent.ink" },
		underline_offset = 3,
		focus = control.ring,
		on_click = props.on_click,
		context_menu = if href
			then Links.outside_menu(function(): string?
				return href
			end, props.on_click)
			else nil,
		if props.icon then Icon { name = props.icon, size = "sm" } else nil,
		Text { props[1], style = if props.size == "sm" then "caption" else "body", tone = "inherit" },
		if props.external then ui.div { y = control.NUDGE, Icon { name = "arrow-up-right", size = "xs" } } else nil,
	}
end

export type Crumb = { label: string | Message, icon: Icon.Name?, on_click: (() -> ())? }
export type BreadcrumbsProps = { items: { Crumb }, size: ("sm" | "md")? }

function M.Breadcrumbs(props: BreadcrumbsProps): Node
	local size = if props.size == "sm" then "$font.size.sm" else "$font.size.md"
	local out: { Node } = {}
	for i, c in props.items do
		local last = i == #props.items
		if i > 1 then
			table.insert(out, ui.div { shrink = 0, color = "$text.tertiary", aria_hidden = true, Icon { name = "alt-arrow-right", size = "xs" } })
		end
		local crumb = ui.row {
			role = if last then nil else "link",
			label = c.label,
			focusable = not last and c.on_click ~= nil,
			cursor = if last or not c.on_click then nil else "pointer",
			gap = "$space.1",
			items = "center",
			min_w = 0,
			shrink = if last then 0 else 1,
			px = "$space.1",
			h = sizes.CRUMB,
			rounded = "$radius.sm",
			color = if last then "$text.primary" else "$text.secondary",
			hover = if last then nil else { bg = "$hover", color = "$text.primary" },
			focus = if last then nil else control.ring,
			on_click = c.on_click,
			if c.icon then ui.div { shrink = 0, y = control.NUDGE, Icon { name = c.icon, size = "sm" } } else nil,
			FadeText { c.label, text_size = size, weight = if last then "$font.weight.medium" else nil },
		}
		table.insert(out, crumb)
	end
	return ui.row { role = "group", label = locale.t("ds.layout.breadcrumbs"), gap = "$zeron.space.hair", items = "center", min_w = 0, table.unpack(out) }
end

export type Pair = { key: string | Message, value: string | Node, mono: boolean?, copy: boolean? }
export type KeyValueProps = { items: { Pair }, key_width: number?, dense: boolean? }

local Pair = ui.component(function(props: { pair: Pair, key_width: number, dense: boolean? }): Node
	local pair = props.pair
	local over = ui.use_state(false)
	local copied = ui.use_state(false)
	local value: Node
	if type(pair.value) == "string" then
		value = SelectionMenu { grow = 1, min_w = 0, FadeText {
			pair.value,
			w_full = true,
			text_size = if pair.mono then "$font.size.sm" else "$font.size.md",
			font = if pair.mono then "$font.mono" else nil,
			color = "$text.primary",
		} }
	else
		value = ui.row { grow = 1, min_w = 0, items = "center", pair.value :: Node }
	end
	return ui.row {
		w_full = true,
		min_h = if props.dense then 28 else 32,
		gap = "$space.3",
		items = "center",
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		Text { pair.key, style = "body", tone = "tertiary", w = props.key_width, shrink = 0 },
		value,
		if pair.copy and type(pair.value) == "string"
			then ui.div {
				shrink = 0,
				opacity = ui.tween(over, motion.step("fast")),
				ui.button {
					label = locale.t("common.copy"),
					w = sizes.CRUMB,
					h = sizes.CRUMB,
					px = 0,
					py = 0,
					justify = "center",
					rounded = "$radius.md",
					bg = "transparent",
					color = "$text.tertiary",
					cursor = "pointer",
					hover = control.wash("$text.primary"),
					focus = control.ring,
					on_click = function()
						ui.clipboard.write(pair.value :: string)
						copied:set(true)
						ui.after(1600, function()
							copied:set(false)
						end)
					end,
					Icon {
						name = function()
							return if copied:get() then "check" else "copy"
						end,
						size = "sm",
					},
				},
			}
			else nil,
	}
end)

function M.KeyValue(props: KeyValueProps): Node
	local rows: { Node } = {}
	for _, pair in props.items do
		table.insert(rows, Pair { pair = pair, key_width = props.key_width or 96, dense = props.dense })
	end
	return ui.column { w_full = true, role = "list", table.unpack(rows) }
end

return M
