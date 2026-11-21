-- Foundations · Motion: ds/motion's durations and curves, each replayed on
-- a live track (Play), read from the module itself, and the theme's own
-- motion tokens beside them.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")
local motion = require("@ds/motion")

-- What moves in Zeron, and on what: each a duration and a curve of
-- ds/motion's, by the name the module gives it.
type Move = { name: string, about: string, ms: number, ease: string }
local MOVES: { Move } = {
	{
		name = "HOVER_MS · HOVER_EASE",
		about = "What the pointer lights, fading in and out",
		ms = motion.HOVER_MS,
		ease = motion.HOVER_EASE,
	},
	{ name = "FADE", about = "A crossfade, the longest with motion reduced", ms = motion.FADE, ease = motion.EASE },
	{
		name = "BASE · EASE",
		about = "The sidebar folding; a column's shortest move",
		ms = motion.BASE,
		ease = motion.EASE,
	},
	{ name = "LONGEST · EASE", about = "A column's longest move", ms = motion.LONGEST, ease = motion.EASE },
	{
		name = "PANEL_MS · PANEL_EASE",
		about = "A session's panel opening and closing",
		ms = motion.PANEL_MS,
		ease = motion.PANEL_EASE,
	},
	{ name = "SNAPPY.open", about = "A popup opening", ms = motion.SNAPPY.open, ease = motion.SNAPPY.ease },
	{ name = "SNAPPY.close", about = "A popup closing", ms = motion.SNAPPY.close, ease = motion.SNAPPY.ease },
	{ name = "BOUNCE_MS · SMOOTHSTEP", about = "A nudge at an edge", ms = motion.BOUNCE_MS, ease = motion.SMOOTHSTEP },
}
local TRACK = 240
local DOT = 12

return {
	id = "motion",
	title = "Motion",
	about = "How long things take to move, and on which curve.",
	board = true,
	demo = function(): Node
		local dots: { any } = {}
		local function play()
			for i, m in MOVES do
				local el = dots[i]
				if el then
					anime.animate(el :: Element, { x = { 0, TRACK - DOT }, duration = motion.ms(m.ms), ease = m.ease })
				end
			end
		end
		local function track_row(i: number, m: Move): Node
			return ui.row {
				self = "stretch",
				gap = "$space.6",
				items = "center",
				ui.column {
					w = 240,
					shrink = 0,
					gap = "$zeron.space.hair",
					ds.Text { m.name, style = "mono" },
					ds.Text { `{m.ms} ms · {m.about}`, style = "caption", tone = "tertiary", wrap = true },
				},
				ui.div {
					w = TRACK,
					h = DOT,
					shrink = 0,
					rounded = "$radius.full",
					bg = "$surface.sunken",
					ui.div {
						w = DOT,
						h = DOT,
						rounded = "$radius.full",
						bg = "$accent",
						on_mount = function(el)
							dots[i] = el
						end,
					},
				},
				ds.FadeText { m.ease, font = "$font.mono", text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.tertiary", grow = 1, min_w = 0 },
			}
		end
		local rows: { Child } = {}
		for i, m in MOVES do
			table.insert(rows, track_row(i, m))
		end
		local springs = {
			{ name = "TAB_SPRING", s = motion.TAB_SPRING },
			{ name = "TAB_SLIDE_SPRING", s = motion.TAB_SLIDE_SPRING },
		}
		local spring_rows: { Child } = {}
		for _, sp in springs do
			table.insert(
				spring_rows,
				specimen.Spec {
					name = sp.name,
					detail = `stiffness {sp.s.stiffness} · damping {sp.s.damping}`,
					ui.div {},
				}
			)
		end
		local tokens: { Child } = {}
		for _, t in
			{
				"motion.duration.fast",
				"motion.duration.normal",
				"motion.duration.slow",
				"motion.ease.standard",
				"motion.ease.enter",
				"motion.ease.exit",
			}
		do
			table.insert(
				tokens,
				specimen.Spec {
					name = t,
					detail = function()
						return tostring(ui.theme.get(t))
					end,
					ui.div {},
				}
			)
		end
		return board.Board {
			title = "Motion",
			lede = "Things move to say where they went: quick for what the pointer touches, longer for what changes the window's layout. With Reduce motion on, nothing travels; a fade is a short crossfade.",
			source = "ds/motion.luau · motion.* in the theme files",
			board.Section {
				title = "Durations and curves",
				description = "Each row replays its move. motion.ms(ms) is the duration as motion allows: nothing with Reduce motion on.",
				specimen.Set {
					gap = "$space.4",
					ui.row { ds.Button { "Play", tone = "secondary", size = "sm", on_click = play } },
					table.unpack(rows),
				},
			},
			board.Section {
				title = "Springs",
				description = "For what follows a hand: a tab's wash gliding to the one picked, a tab let go settling.",
				specimen.Set { direction = "row", gap = "$space.7", table.unpack(spring_rows) },
			},
			board.Section {
				title = "The theme's motion tokens",
				description = "zgx's standard motion tokens, which every theme defines.",
				specimen.Set { direction = "row", gap = "$space.7", table.unpack(tokens) },
			},
		}
	end,
}
