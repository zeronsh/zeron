local node = require("./hit_fixture")

local cover = ui.state("hit_cover", "none")
for _, kind in { "cover", "cover_through", "uncover" } do
	ui.command {
		id = `hit.{kind}`,
		title = `Hit sweep: {kind}`,
		run = function()
			cover:set(if kind == "uncover" then "none" else kind)
		end,
	}
end

local function layer(id: string, props: { [string]: any }): Node
	local node: { [any]: any } = {
		id = id,
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		opacity = 0.02,
		bg = "$text.primary",
	}
	for k, v in props do
		node[k] = v
	end
	return ui.div(node)
end

return ui.div {
	w_full = true,
	h_full = true,
	relative = true,
	node,
	ui.show(function(): boolean
		return cover:get() == "cover"
	end, layer("hit-cover", { on_click = function() end })),
	ui.show(function(): boolean
		return cover:get() == "cover_through"
	end, layer("hit-cover-through", { pointer_events = "none" })),
}
