local HoverCard = require("@self/hover_card")
local Text = require("@self/text")

export type Props = { [number]: string | Message | () -> string }

return function(props: Props): Node
	return HoverCard.Tip {
		px = "$space.2",
		py = "$space.1",
		max_w = 320,
		Text { props[1], style = "footnote", wrap = true },
	}
end
