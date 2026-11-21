-- Notices' states: callouts and banners in every tone, with a title alone,
-- a body, actions and a ×, then toasts in every tone, going by themselves
-- or staying with an action.
local ds = require("@ds")
local toast = require("@ds/toast")
local specimen = require("@styleguide/doc/specimen")

type Words = { title: string, body: string, action: string }

local TONES: { string } = { "neutral", "info", "success", "warning", "danger" }
local WORDS: { [string]: Words } = {
	neutral = { title = "Settings sync", body = "Except keys and paths.", action = "Open settings" },
	info = { title = "Update ready", body = "Restart to update.", action = "Restart" },
	success = { title = "Pushed", body = "3 commits on origin.", action = "Open PR" },
	warning = { title = "12 behind main", body = "Update the branch first.", action = "Update" },
	danger = { title = "Tests failed", body = "2 of 318 on the branch.", action = "See why" },
}

local function none() end

return function(): { Child }
	-- Two columns to a grid: a banner or callout needs the room of a line.
	local callouts_a: { any }, callouts_b: { any } = {}, {}
	local banners_a: { any }, banners_b: { any } = {}, {}
	local toasts: { any } = {}
	for _, tone in TONES do
		local t = tone :: any
		local w = WORDS[tone]
		table.insert(callouts_a, {
			label = tone,
			h = 96,
			cells = {
				ds.Callout { tone = t, title = w.title },
				ds.Callout { tone = t, title = w.title, body = w.body },
			},
		})
		table.insert(callouts_b, {
			label = tone,
			h = 130,
			cells = {
				ds.Callout {
					tone = t,
					title = w.title,
					body = w.body,
					actions = { { label = w.action, primary = true }, { label = "Later" } },
				},
				ds.Callout { tone = t, title = w.title, action = { label = w.action }, on_dismiss = none },
			},
		})
		table.insert(banners_a, {
			label = tone,
			h = 56,
			cells = {
				ds.Banner { tone = t, title = w.title },
				ds.Banner { tone = t, title = w.title, body = w.body, action = { label = w.action } },
			},
		})
		table.insert(banners_b, {
			label = tone,
			h = 56,
			cells = {
				ds.Banner { tone = t, title = w.title, action = { label = w.action }, on_dismiss = none },
				ds.Banner { edge = true, tone = t, title = w.title, action = { label = w.action } },
			},
		})
		table.insert(toasts, {
			label = tone,
			h = 120,
			cells = {
				toast.Specimen { tone = t, title = w.title, body = w.body },
				toast.Specimen {
					tone = t,
					title = w.title,
					body = w.body,
					action = { label = w.action, run = none },
					duration = 0,
				},
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix { columns = { "callout, a title", "a body" }, rows = callouts_a, cell_w = 420 },
			specimen.Matrix { columns = { "actions", "dismissible" }, rows = callouts_b, cell_w = 420 },
		},
		specimen.Set {
			specimen.Matrix { columns = { "banner, a title", "a body, an action" }, rows = banners_a, cell_w = 420 },
			specimen.Matrix { columns = { "dismissible", "edge to edge" }, rows = banners_b, cell_w = 420 },
		},
		specimen.Set {
			specimen.Matrix { columns = { "goes by itself", "an action, stays" }, rows = toasts, cell_w = 360 },
		},
	}
end
