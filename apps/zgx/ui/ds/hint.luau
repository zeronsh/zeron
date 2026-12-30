local Text = require("@self/text")

export type Props = Merge<TextProps, { tone: ("tertiary" | "secondary" | "danger")?, [number]: string | Message | () -> string }>

return function(props: Props): Node
	local p = table.clone(props) :: any
	p.style = "caption"
	p.tone = p.tone or "tertiary"
	if p.wrap == nil then
		p.wrap = true
	end
	return Text(p)
end
