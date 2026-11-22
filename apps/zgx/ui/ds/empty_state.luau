local Button = require("@self/button")
local Icon = require("@self/icon")
local Text = require("@self/text")
local control = require("@self/control")
local sizes = require("@self/sizes")

export type Action = { label: string | Message | () -> string, on_click: (() -> ())?, icon: Icon.Name? }
export type Props = {
	icon: Icon.Name?,
	art: Node?,
	title: string | Message | () -> string,
	body: (string | Message | () -> string)?,
	action: Action?,
	secondary: Action?,
	size: ("sm" | "md")?,
	fill: boolean?,
}

return function(props: Props): Node
	local sm = props.size == "sm"
	local tile = props.art
	if not tile and props.icon then
		local box = if sm then 36 else 44
		tile = ui.row {
			w = box,
			h = box,
			shrink = 0,
			aria_hidden = true,
			items = "center",
			justify = "center",
			rounded = "$radius.xl",
			bg = "$zeron.secondary.bg",
			border = control.HAIRLINE,
			border_color = "$border.subtle",
			color = "$text.secondary",
			Icon { name = props.icon, size = if sm then "lg" else "xl" },
		}
	end
	local actions: { Node } = {}
	if props.action then
		local a = props.action
		table.insert(actions, Button {
			tone = "secondary",
			size = if sm then "sm" else "md",
			on_click = a.on_click,
			if a.icon then ui.div { y = control.NUDGE, Icon { name = a.icon, size = if sm then "sm" else "md" } } else nil,
			a.label,
		})
	end
	if props.secondary then
		local a = props.secondary
		table.insert(actions, Button { a.label, tone = "ghost", size = if sm then "sm" else "md", on_click = a.on_click })
	end
	return ui.column {
		items = "center",
		justify = "center",
		gap = if sm then "$space.3" else "$space.4",
		w_full = true,
		grow = if props.fill then 1 else nil,
		py = if sm then "$space.5" else "$space.7",
		tile,
		ui.column {
			items = "center",
			gap = "$space.1",
			max_w = sizes.EMPTY_WORDS,
			Text {
				props.title,
				literal = true,
				style = if sm then "body_strong" else "heading",
				align = "center",
				wrap = true,
			},
			if props.body
				then Text {
					props.body,
					literal = true,
					style = if sm then "caption" else "paragraph",
					tone = "secondary",
					align = "center",
					wrap = true,
				}
				else nil,
		},
		if #actions > 0 then ui.row { gap = "$space.2", items = "center", pt = "$space.1", table.unpack(actions) } else nil,
	}
end
