local Button = require("@self/button")
local IconButton = require("@self/icon_button").IconButton
local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")

local M = {}

export type Tone = "neutral" | "info" | "success" | "warning" | "danger"
export type Action = { label: string | Message, on_click: (() -> ())?, primary: boolean? }
export type Props = {
	tone: Tone?,
	title: string | Message | () -> string,
	body: (string | Message | () -> string)?,
	icon: Icon.Name?,
	action: Action?,
	actions: { Action }?,
	on_dismiss: (() -> ())?,
	edge: boolean?,
}

local GLYPH: { [Tone]: Icon.Name } = {
	neutral = "info-circle",
	info = "info-circle",
	success = "check-circle",
	warning = "danger-triangle",
	danger = "danger-triangle",
}

local function actions(props: Props, size: "sm" | "md"): { Node }
	local list = props.actions or (if props.action then { props.action } else {})
	local out: { Node } = {}
	for i, a in list do
		local lead = a.primary or (i == 1 and not list[2])
		table.insert(out, Button {
			a.label,
			size = "sm",
			tone = if lead then "secondary" else "ghost",
			on_click = a.on_click,
		})
	end
	if props.on_dismiss then
		table.insert(out, IconButton { icon = "close", label = locale.t("common.dismiss"), size = if size == "sm" then "sm" else "md", tone = "quiet", on_click = props.on_dismiss })
	end
	return out
end

local function glyph(props: Props, size: number): Node
	local tone: Tone = props.tone or "info"
	return ui.div {
		shrink = 0,
		color = if tone == "neutral" then "$text.secondary" else `$zeron.tone.{tone}.ink`,
		Icon { name = props.icon or GLYPH[tone], size = size },
	}
end

local function frame(row: { [any]: any }, tone: Tone, edge: boolean): Node
	row.role = if tone == "danger" or tone == "warning" then "alert" else "status"
	row.w_full = true
	row.bg = `$zeron.tone.{tone}.wash`
	row.border_color = `$zeron.tone.{tone}.edge`
	if edge then
		row.border_sides = { 0, 0, 1, 0 }
	else
		row.rounded = "$radius.xl"
		row.border = 1
	end
	return ui.row(row)
end

function M.Callout(props: Props): Node
	local tone: Tone = props.tone or "info"
	local acts = actions(props, "md")
	local has_body = props.body ~= nil
	local text = ui.column {
		grow = 1,
		min_w = 0,
		gap = "$zeron.space.hair",
		Text {
			props.title,
			literal = true,
			style = "body_strong",
			wrap = true,
		},
		if props.body
			then Text {
				props.body,
				literal = true,
				style = "body",
				tone = "secondary",
				wrap = true,
			}
			else nil,
	}
	local dismiss = nil
	if props.on_dismiss then
		dismiss = table.remove(acts)
	end
	return frame({
		gap = "$space.3",
		items = if has_body then "start" else "center",
		pl = "$space.4",
		pr = if dismiss then "$space.2" else "$space.4",
		py = "$space.3",
		-- The glyph on the title's first line (18 high: centred on it).
		ui.div { pt = if has_body then control.GLYPH_DROP else 0, glyph(props, 16) },
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$space.3",
			if has_body
				then text
				else ui.row { gap = "$space.3", items = "center", text, table.unpack(acts) },
			if has_body and #acts > 0 then ui.row { gap = "$space.2", items = "center", ml = control.PULL.button_on_text, table.unpack(acts) } else nil,
		},
		if dismiss
			then ui.div {
				-- In the corner: as far from the top as from the end, concentric.
				mt = control.PULL.close_to_top,
				theme = { zeron = { icon_button = { radius = control.nest("$radius.xl", 1, "$space.2") } } },
				dismiss,
			}
			else nil,
	}, tone, props.edge == true)
end

function M.Banner(props: Props): Node
	local tone: Tone = props.tone or "info"
	return frame({
		min_h = control.SCALE.lg,
		px = "$space.4",
		-- Its buttons as far from the end as from its top and foot.
		pr = "$zeron.space.tight",
		py = "$space.1",
		gap = "$space.2",
		items = "center",
		ui.div { y = control.NUDGE, glyph(props, 16) },
		ui.row {
			grow = 1,
			min_w = 0,
			gap = "$space.2",
			items = "center",
			-- (A long title gives way, fading where the line runs out, rather
			-- than pushing the actions past the window's edge.)
			FadeText { props.title, style = "body_strong", shrink = 1, min_w = 0, color = "$text.primary" },
			if props.body
				then FadeText { props.body, style = "body", grow = 1, color = "$text.secondary" }
				else nil,
		},
		table.unpack(actions(props, "sm")),
	}, tone, props.edge == true)
end

return M
