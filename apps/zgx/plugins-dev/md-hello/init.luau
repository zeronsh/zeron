local zeron = require("./zeron")("md-hello")

zeron.place {
	at = ".md-code.lang-hello",
	replace = function(): Node
		local code = zeron.need("code")
		return ui.column {
			class = "md-hello",
			w_full = true,
			gap = "$space.1",
			p = "$space.4",
			rounded = "$radius.xl",
			bg = "$zeron.secondary.bg",
			border = 1,
			border_color = "$accent",
			ui.text { "Hello", text_size = "$font.size.xs", color = "$accent" },
			ui.text { code.source, literal = true, wrap = true, color = "$text.primary" },
		}
	end,
}
