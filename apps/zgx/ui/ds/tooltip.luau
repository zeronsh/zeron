local HoverCard = require("@self/hover_card")

export type Props = { [number]: string | Message | () -> string }

return function(props: Props): Node
	return HoverCard.Tip {
		px = "$space.2",
		py = "$space.1",
		max_w = 320,
		ui.text { props[1], text_size = "$font.size.xs", color = "$text.primary", wrap = true },
	}
end
