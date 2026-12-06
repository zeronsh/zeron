-- Foundations · Motion: ds/motion's durations and curves, each replayed on
-- a live track (Play), read from the module itself.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")
local motion = require("@ds/motion")

-- What moves in Zeron, and on what: each a duration and a curve of
-- ds/motion's, by the name the module gives it.
type Move = { name: string, about: string, ms: number, ease: string }
local STEP_ABOUT: { [string]: string } = {
	instant = "A press answered, a value ticking",
	fast = "A fade, a crossfade, something leaving",
	base = "A popup or a row arriving, a toggle",
	slow = "A sheet, a dialog's panel, a list making room",
	page = "A page or a step changing",
}
local CURVE_ABOUT: { [string]: string } = {
	standard = "What moves within the window",
	enter = "What arrives or answers, decelerating",
	exit = "What leaves, accelerating away",
	hover = "The pointer's fade",
}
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
local STEPS: { Move } = {}
for _, step in motion.STEP_ORDER do
	table.insert(STEPS, { name = `STEPS.{step}`, about = STEP_ABOUT[step], ms = motion.STEPS[step], ease = motion.EASE })
end
local CURVES: { Move } = {}
for _, curve in motion.CURVE_ORDER do
	table.insert(CURVES, { name = `CURVES.{curve}`, about = CURVE_ABOUT[curve], ms = motion.STEPS.page, ease = motion.CURVES[curve] })
end
local TRACK = 240
local DOT = 12

return {
	id = "motion",
	title = "Motion",
	about = "How long things take to move, and on which curve.",
	board = true,
	demo = function(): Node
		local dots: { any } = {}
		local all: { Move } = {}
		local function play()
			for i, m in all do
				local el = dots[i]
				if el then
					anime.animate(el :: Element, { x = { 0, TRACK - DOT }, duration = motion.ms(m.ms), ease = m.ease })
				end
			end
		end
		local function track_row(m: Move): Node
			table.insert(all, m)
			local i = #all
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
				ds.FadeText { m.ease, style = "mono", tone = "tertiary", grow = 1, min_w = 0 },
			}
		end
		local function tracks(moves: { Move }): { Child }
			local out: { Child } = {}
			for _, m in moves do
				table.insert(out, track_row(m))
			end
			return out
		end
		local step_rows = tracks(STEPS)
		local curve_rows = tracks(CURVES)
		local rows = tracks(MOVES)
		local springs = {
			{ name = "SPRINGS.control", s = motion.SPRINGS.control },
			{ name = "SPRINGS.mark", s = motion.SPRINGS.mark },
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
		return board.Board {
			title = "Motion",
			lede = "Things move to say where they went: quick for what the pointer touches, longer for what changes the window's layout. With Reduce motion on, nothing travels; a fade is a short crossfade.",
			source = "ds/motion.luau",
			board.Section {
				title = "Steps",
				description = "Every duration is one of these. motion.timed(spec, step, curve) puts a move on a step, as motion allows: with Reduce motion on, a move lands at once and a fade is a short crossfade.",
				specimen.Set {
					gap = "$space.4",
					ui.row { ds.Button { "Play", tone = "secondary", size = "sm", on_click = play } },
					table.unpack(step_rows),
				},
			},
			board.Section {
				title = "Curves",
				description = "Each replayed at the page step, so the shape shows.",
				specimen.Set { gap = "$space.4", table.unpack(curve_rows) },
			},
			board.Section {
				title = "Named moves",
				description = "The moves ds/motion names for one job.",
				specimen.Set { gap = "$space.4", table.unpack(rows) },
			},
			board.Section {
				title = "Springs",
				description = "For what follows a value or a hand: a control's part riding to its value, a mark popping in, a tab's wash gliding to the one picked, a tab let go settling.",
				specimen.Set { direction = "row", gap = "$space.7", table.unpack(spring_rows) },
			},
		}
	end,
}
