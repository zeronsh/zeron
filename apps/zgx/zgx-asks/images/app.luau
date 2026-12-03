local which = ui.state("which", "checker")

return ui.column {
	p = 16,
	gap = 16,
	ui.show(function(): boolean
		return which:get() == "gif"
	end, ui.image { id = "gif", src = "blink.gif", w = 64, h = 64 }),
	ui.div {
		id = "checker",
		w = 64,
		h = 64,
		ui.image { src = "checker.png", w = 64, h = 64, image_rendering = "pixelated", fit = "fill" },
	},
}
