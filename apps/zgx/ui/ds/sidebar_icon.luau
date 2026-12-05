export type Props = { open: State<boolean>, size: number?, side: ("left" | "right")?, ink: string? }

return function(props: Props): Node
	local size = props.size or 16
	local s = size / 24
	local stroke = 1.75
	local right = props.side == "right"
	local ink = props.ink or "$text.secondary"
	local function raw(v: number): any
		return ui.raw(v, "the glyph's own geometry, scaled from its 24-unit source")
	end
	return ui.div {
		w = size,
		h = size,
		shrink = 0,
		ui.div {
			absolute = true,
			left = (3 - stroke / 2) * s,
			top = (4 - stroke / 2) * s,
			w = (18 + stroke) * s,
			h = (16 + stroke) * s,
			rounded = raw((4 + stroke / 2) * s),
			border = "$zeron.glyph.stroke",
			border_color = ink,
		},
		ui.row {
			absolute = true,
			left = if right then nil else 6.5 * s,
			right = if right then 6.5 * s else nil,
			top = 7.5 * s,
			h = 9 * s,
			rounded = raw(0.875 * s),
			bg = ink,
			ui.div { w = "$zeron.glyph.stroke", shrink = 0 },
			ui.div { w = ui.tween(props.open, { from = 0, to = (5.5 - 1.75) * s, duration = 200 }), shrink = 0 },
		},
	}
end
