local HoverCard = require("@self/hover_card")

export type Props = { [number]: string | Message | () -> string, parts: (() -> { string })? }

return function(props: Props): Node
	local parts = props.parts
	if parts then
		return HoverCard.Tip {
			px = "$space.2",
			py = "$space.1",
			max_w = 320,
			ui.row {
				flex_wrap = true,
				gap = "$space.2",
				ui.each(ui.computed(parts), function(t: string): Node
					return ui.text { t, text_size = "$font.size.xs", color = "$text.primary", wrap = true }
				end),
			},
		}
	end
	return HoverCard.Tip {
		px = "$space.2",
		py = "$space.1",
		max_w = 320,
		ui.text { props[1], text_size = "$font.size.xs", color = "$text.primary", wrap = true },
	}
end
