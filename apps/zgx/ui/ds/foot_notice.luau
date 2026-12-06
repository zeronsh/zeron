-- A notice in the sidebar's foot: a row's height and corner, a small glyph
-- and a few words on a tone's wash. Pressed from the pointer or the keys
-- when it does something; `trail` holds what ends it (a dismiss).
--
--   FootNotice { tone = "accent", icon = "star-bold", text = ui.t("…"), on_click = open }

local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local control = require("@self/control")

export type Props = Merge<ContainerProps, {
	tone: "neutral" | "accent",
	icon: Icon.Name,
	text: Label,
	trail: Node?,
}>

return function(props: Props): Node
	local p = table.clone(props) :: any
	local tone, trail = props.tone, props.trail
	local click = (props.on_click :: any) :: (() -> ())?
	p.tone, p.icon, p.text, p.trail = nil, nil, nil, nil
	p.w_full = true
	p.h = "$zeron.sidebar.row"
	p.shrink = 0
	p.pl = "$space.2"
	-- (A dismiss at its end stands as far in as from the top.)
	p.pr = if trail then "$space.1" else "$space.2"
	p.gap = "$zeron.space.tight"
	p.items = "center"
	p.rounded = "$radius.lg"
	p.bg = `$zeron.tone.{tone}.wash`
	p.color = `$zeron.tone.{tone}.ink`
	if click then
		p.hover = { bg = `$zeron.tone.{tone}.edge` }
		p.cursor = "pointer"
		p.focusable = true
		p.focus = control.ring
		p.on_key = function(e: any): boolean?
			if (e.key == "Enter" or e.key == " " or e.key == "Space") and not (e.cmd or e.ctrl or e.alt) then
				click()
				return true
			end
			return nil
		end
	end
	table.insert(p, ui.div { shrink = 0, y = 0.5, Icon { name = props.icon, size = "xs" } })
	table.insert(p, FadeText { props.text, style = "label", grow = 1, min_w = 0 })
	if trail then
		table.insert(p, trail)
	end
	return ui.row(p)
end
