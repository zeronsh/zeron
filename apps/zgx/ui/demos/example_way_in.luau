local ds = require("@ds")
local Onboarding = ds.Onboarding

local PLATES = {
	{ src = "assets/art/plate-1-night.jpg", label = "Night" },
	{ src = "assets/art/plate-3-sunrise.jpg", label = "Sunrise" },
}

type Option = { label: string, size: "md" | "lg" }
local OPTIONS: { Option } = {
	{ label = "Window size", size = "md" },
	{ label = "Display size", size = "lg" },
}

local function still(src: string, w: number, h: number, ...: Node): Node
	return ui.overlay {
		w = w,
		h = h,
		rounded = "$radius.lg",
		overflow = "hidden",
		ui.image { src = src, absolute = true, left = 0, right = 0, top = 0, bottom = 0, fit = "cover" },
		ui.column {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			items = "center",
			justify = "center",
			gap = "$space.6",
			...,
		},
	}
end

local page = {
	id = "ex_way_in",
	title = "Intro: the way in",
	about = "Stills of the intro, not the intro itself (intro.luau is a scene the host drives): its Get started, setup's forward pill (the one sign-in's Create an account is) in frosted glass, a white tint over a blur of the sky, a hairline and light words, so it stands on the night and on the sunrise, and is the same object the intro hands over to sign-in.",
	demo = function()
		local rows: { Node } = {}
		for _, plate in PLATES do
			local cells: { Node } = {}
			for _, o in OPTIONS do
				table.insert(
					cells,
					ui.column {
						gap = "$space.2",
						still(plate.src, 260, 150, Onboarding.WayIn { label = ui.t("intro.get_started") :: any, size = o.size }),
						ds.Text { `{plate.label} · {o.label}`, style = "caption", tone = "tertiary" },
					}
				)
			end
			table.insert(rows, ui.row { gap = "$space.3", flex_wrap = true, table.unpack(cells) })
		end
		return ui.column {
			gap = "$space.6",
			ui.column { gap = "$space.4", table.unpack(rows) },
			ui.column {
				gap = "$space.2",
				still(
					"assets/art/plate-3-sunrise.jpg",
					820,
					360,
					ui.text {
						function(): string
							return `{ui.t("intro.headline.your"):get()} {ui.t("intro.headline.agents"):get()} {ui.t("intro.headline.anywhere"):get()}`
						end,
						-- (The intro's own words, art outside the ds, at this still's scale.)
						font = ui.raw("Instrument Serif", "the intro's own type, art outside the ds"),
						text_size = ui.raw(0.7 * (ui.theme.get("zeron.scene.word_size") :: number), "the intro's words, at this still's scale"),
						color = "$zeron.scene.words",
					},
					Onboarding.WayIn { id = "way_in", label = ui.t("intro.get_started") :: any, size = "lg" }
				),
				ds.Text { "In place, under the words", style = "caption", tone = "tertiary" },
			},
		}
	end,
}

-- Stills of the intro: said over them.
local specimen = page.demo
page.demo = function(): Node
	return ui.column {
		w_full = true,
		gap = "$space.5",
		items = "start",
		ds.Callout {
			tone = "info",
			title = "Stills of the intro",
			body = "These are stills, not the intro: the real intro (intro.luau) is a scene the host and the engine drive, and hands its Get started over to Sign in as it ends. What is real here is the pill, ds.Onboarding.WayIn, the component the intro draws. The words over it are the intro's art, outside the design system.",
		},
		specimen(),
	}
end

return page
