local RollText = require("@self/roll_text")

local BOX = {
	grow = true,
	shrink = true,
	basis = true,
	w = true,
	w_full = true,
	min_w = true,
	max_w = true,
	mt = true,
	mb = true,
	ml = true,
	mr = true,
	self = true,
	opacity = true,
}

return ui.component(function(props: { [any]: any }): Node
	local clip, text = ui.ref(), ui.ref()
	local fade = props.fade or 24
	local box: { [any]: any } = {}
	local style: { [any]: any } = {}
	for k, v in props do
		if BOX[k] then
			box[k] = v
		elseif k ~= "fade" and k ~= "roll" and k ~= "children" and k ~= "truncate" then
			style[k] = v
		end
	end
	if not props.roll then
		style.glide = nil
	end
	style.ref = text
	style.shrink = 0
	style.wrap = nil
	if style.literal == nil then
		style.literal = true
	end
	local inner = if props.roll then RollText(style) else ui.text(style)
	box.ref = clip
	box.min_w = box.min_w or 0
	box.overflow = "hidden"
	box.items = "center"
	box.fade_x = function()
		local over = (text.width or 0) > (clip.width or 0) + 0.5
		return { 0, if over then fade else 0 }
	end
	box[1] = inner
	return ui.row(box)
end)
