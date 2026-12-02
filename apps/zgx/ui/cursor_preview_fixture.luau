-- Headless probe of Settings → MCP → Computer use's agent cursor preview.
local cursor = require("./screens/settings/cursor_preview")
local theme = ui.state("fx_theme", "sh.zeron.cursor.aurora")
local overlay = ui.state("fx_overlay", true)
local motion = ui.state("fx_motion", "signature_arc")
local timing = ui.state("fx_timing", "snappy")
local badges = ui.state("fx_badges", "verbose")
local rotate = ui.state("fx_rotate", "heading")
local halo = ui.state("fx_halo", true)
local float = ui.state("fx_float", true)
return ui.column {
	w = 520,
	cursor.Preview {
		theme = theme,
		overlay = overlay,
		motion = motion,
		timing = timing,
		badges = badges,
		rotate = rotate,
		halo = halo,
		float = float,
	},
	ui.row {
		id = "themes",
		cursor.ThemeCard { value = "sh.zeron.cursor.aurora", label = "Zeron Aurora", chosen = theme, on_pick = function(v: string) theme:set(v) end },
		cursor.ThemeCard { value = "default", label = "Stock Cua", chosen = theme, on_pick = function(v: string) theme:set(v) end },
	},
}
