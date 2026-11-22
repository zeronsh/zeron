-- Where a member's card will be, before there is one: the card's shape at
-- `zoom`, a dashed edge and the mark.
--
--   CardOutline { zoom = 0.6 }

local card_size = require("@self/card_size")
local Text = require("@self/text")
local control = require("@self/control")

return function(props: { zoom: number }): Node
	return ui.div {
		w = card_size.W * props.zoom,
		h = card_size.H * props.zoom,
		shrink = 0,
		p = "$space.3",
		rounded = "$zeron.card.radius",
		border = control.HAIRLINE,
		border_dash = { 4, 4 },
		border_color = "$border.strong",
		Text { "zeron", style = "label", color = "$text.disabled" },
	}
end
