local Text = require("@self/text")

export type Props = Merge<TextProps, { trail: Node?, [number]: string | Message | () -> string }>

return function(props: Props): Node
	local p = table.clone(props) :: any
	local trail = p.trail
	p.trail = nil
	p.style = "label"
	p.tone = "tertiary"
	if not trail then
		return Text(p)
	end
	-- The title keeps what makes it one (its words, a heading's level);
	-- the row round it takes the rest.
	local title = p[1]
	local heading = p.heading
	p[1], p.heading, p.style, p.tone = nil, nil, nil, nil
	p.w_full = if p.w == nil and p.grow == nil then true else p.w_full
	p.items = p.items or "center"
	p.gap = p.gap or "$space.2"
	table.insert(p, Text { title, style = "label", tone = "tertiary", heading = heading, grow = 1 })
	table.insert(p, trail)
	return ui.row(p)
end
