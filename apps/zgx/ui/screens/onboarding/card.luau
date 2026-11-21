local ds = require("@ds")
local sizes = require("@ds/sizes")
local Onboarding = ds.Onboarding
local CardActions = require("@ds/card_actions")
local card_scenes = require("@ds/card_scenes")
local api = require("@account/api")
local state = require("./state")
local motion = require("@ds/motion")
local Text = require("@ds/text")

export type Props = {
	step: number?,
	count: number?,
	on_back: () -> (),
	on_continue: () -> (),
	-- What sharing does with the card's draft and link: the app opens the
	-- draft on X and writes the link to the clipboard; a page that shows
	-- the step (the styleguide) answers them itself.
	open_url: ((url: string) -> ())?,
	copy: ((text: string) -> ())?,
}

local WIN_W, WIN_H = 680, 500
local Z = 0.66

local GLOW_BLUR = 36
local function glow(sky: string): Node
	local box = { left = 40, right = 40, top = -40, bottom = 40 }
	local w = WIN_W - box.left - box.right
	local h = WIN_H - box.top - box.bottom
	return ui.div {
		absolute = true,
		left = box.left,
		right = box.right,
		top = box.top,
		bottom = box.bottom,
		overflow = "hidden",
		fade_sides = { h / 2, w / 2, h / 2, w / 2 },
		pointer_events = "none",
		ui.div {
			w_full = true,
			h_full = true,
			blur = GLOW_BLUR,
			opacity = "$zeron.card.glow",
			ui.image { src = sky, w_full = true, h_full = true, fit = "cover" },
		},
	}
end

local function headline(text: Label): Node
	return ds.Text { text, style = "title", align = "center", wrap = true, heading = 1 }
end

local function quiet(text: string | () -> string, tone: string?): Node
	return Text {
		text,
		style = "caption",
		align = "center",
		wrap = true,
		color = tone or "$text.tertiary",
	}
end

local function escape(s: string): string
	return (string.gsub(s, "[^%w%-%._~]", function(ch: string): string
		return string.format("%%%02X", string.byte(ch))
	end))
end

local function draft(card: api.Card): string
	local line = ui.t("onboarding.card.draft"):get()
	return `https://x.com/intent/post?text={escape(line)}&url={escape(api.link(card.username))}`
end

local function stage(card: api.Card, shared: State<string>): Node
	local face = api.member(card)
	face.arrive = not state.card_dealt:peek()
	state.card_dealt:set(true)
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		glow(card_scenes.layers(card.scene)[1].src),
		ui.column {
			absolute = true,
			left = 0,
			right = 0,
			top = Onboarding.TITLE_TOP,
			items = "center",
			gap = "$space.3",
			ui.div { zoom = Z, shrink = 0, ds.MemberCard(face :: any) },
			quiet(api.address(card.username)),
		},
	}
end

return function(props: Props): Node
	local card = state.card
	local failed = ui.use_state(nil :: string?)
	local shared = ui.use_state("ready")
	local have = ui.computed(function(): boolean
		return card:get() ~= nil
	end)

	local asked = 0
	ui.on_cleanup(function()
		asked += 1
	end)
	local function load()
		asked += 1
		local this = asked
		failed:set(nil)
		local function fail(why: string?)
			if this == asked then
				failed:set(why or "failed")
			end
		end
		api.username():after(function(name: string?)
			if this ~= asked then
				return
			end
			if not name then
				fail("failed")
				return
			end
			api.card(name):after(function(c: api.Card?)
				if this ~= asked then
					return
				end
				if c then
					card:set(c)
				else
					fail("failed")
				end
			end, function(err: any)
				fail(err.message)
			end)
		end, function(err: any)
			fail(err.message)
		end)
	end
	if not card:peek() then
		load()
	end

		-- The ways to share it, in the footer's middle (the card takes the
	-- room): its glyphs, each its words as a tooltip. Share on X opens a
	-- post's draft on X in the browser, the card's link in it (X draws the
	-- card from it); Copy link puts the link on the clipboard. (No Save
	-- image: the app can't write the card's picture yet, and CardActions
	-- draws it only for a page that can.)
	local share = ui.show(have, CardActions {
		state = shared,
		form = "glyphs",
		w = sizes.CARD_SHARE,
		-- As tall as Back and Continue beside it.
		h = ui.theme.get("control.height") :: number?,
		on_share = function()
			local c = card:peek()
			if c then
				if props.open_url then
					props.open_url(draft(c))
				else
					ui.invoke("open_url", draft(c))
				end
			end
		end,
		on_copy = function()
			local c = card:peek()
			if c then
				if props.copy then
					props.copy(api.link(c.username))
				else
					ui.clipboard.write(api.link(c.username))
				end
			end
		end,
	})

	return Onboarding.Step {
		step = props.step,
		count = props.count,
		back = if state.welcome then nil else Onboarding.Back { on_click = props.on_back },
		middle = share,
		continue = {
			label = function()
				return if failed:get() then ui.t("onboarding.try_again"):get() else ui.t("common.continue"):get()
			end,
			on_click = function()
				if failed:peek() then
					load()
				else
					props.on_continue()
				end
			end,
		},
		ui.presence(have, function(there: boolean): Node
			local c = card:peek()
			if there and c then
				return stage(c, shared)
			end
			return ui.column {
				absolute = true,
				left = 0,
				right = 0,
				top = Onboarding.TITLE_TOP,
				bottom = 0,
				items = "center",
				justify = "start",
				gap = "$space.2",
				ui.show(function()
					return failed:get() ~= nil
				end, ui.column {
					items = "center",
					gap = "$space.2",
					headline(ui.t("onboarding.card.failed_title")),
					quiet(function()
						return ui.t("onboarding.card.failed_body", { says = api.says(failed:get()) }):get()
					end, "$text.secondary"),
				}),
			}
		end, { enter = motion.timed({ opacity = { 0, 1 } }, "slow"), exit = motion.timed({ opacity = 0 }, "base", "exit") }),
	}
end
