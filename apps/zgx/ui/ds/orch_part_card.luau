-- A part of a dump, as its hover card says it: where it went (its hue,
-- name and kind of place), what it is and how it stands (Zeron's status
-- glyph), the message the Brain dump sent, the answer if one came, and the
-- way in. The receipt (ds/orch_receipt) shows it over a part's words and
-- its reply line.
--
--   PartCard {
--     route = function() return route end,       -- a dump's route, as it stands
--     target = function() return target end,     -- ds/orch_data.target of it
--     on_open = function(target) end,            -- { kind, id }
--     bare = false,                              -- ds/hover_card Anchored's `c.bare`
--     on_close = function() end,                 -- its `c.close`: Open closes the card
--   }

local Icon = require("@self/icon")
local locale = require("@self/locale")
local hue = require("@self/orch_hue")
local data = require("@self/orch_data")
local HoverCard = require("@self/hover_card")
local RouteMark = require("@self/orch_route_mark")
local Markdown = require("@self/markdown")
local control = require("@self/control")
local FadeText = require("@self/fade_text")
local Text = require("@self/text")

export type Props = {
	route: () -> any,
	target: () -> data.Target,
	on_open: (target: { kind: string, id: string? }) -> (),
	bare: boolean?,
	on_close: (() -> ())?,
}

-- Each kind of place's glyph.
local TARGET_ICON: { [string]: Icon.Name } = {
	orchestrator = "users-group-rounded",
	new_orchestrator = "users-group-rounded",
	chat = "chat-round-line",
	new_thread = "chat-round-line",
	item = "inbox",
	inbox = "inbox",
	note = "document",
	unsure = "status-input",
}

local INTENT_ICON: { [string]: Icon.Name } = {
	task = "checklist",
	info = "info-circle",
	question = "chat-round-line",
	priority = "flag",
	cancel = "close-circle",
	note = "document",
}

-- The card's width, and the most its reply shows before it scrolls.
local WIDTH = 480
local REPLY_MAX = 280


return ui.component(function(props: Props): Node
	local r = props.route
	local t = props.target
	local function state(): string
		local rr = r()
		if rr.target and rr.target.kind == "unsure" then
			return "unsure"
		end
		return rr.state or "pending"
	end
	-- The reply's height as drawn: its scroll stands that tall, up to its
	-- room, so the card (and the popup round it) is exactly as tall as what
	-- it holds. (A scroll told only a most-height is measured at its whole
	-- content's: the popup was sized to that, its panel and shadow running
	-- on past the card's end.)
	local reply_h = ui.use_state(0)
	return HoverCard.Card {
		class = "orch-part-card",
		bare = props.bare,
		w = WIDTH,
		p = "$space.3",
		gap = "$space.2",
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			hue.Dot { hue = function(): number?
				return t().hue
			end, size = 7 },
			FadeText {
				function(): string
					return t().label
				end,
				grow = 1,
				min_w = 0,
				style = "caption_strong",
				color = "$text.primary",
			},
			ui.div {
				color = "$text.tertiary",
				shrink = 0,
				Icon {
					name = function(): Icon.Name
						return TARGET_ICON[t().kind] or "map-arrow-right"
					end,
					size = 13,
				},
			},
		},
		-- What it is and how it stands, quiet.
		ui.row {
			class = "orch-part-meta",
			gap = "$space.3",
			items = "center",
			ui.row {
				gap = "$space.1",
				items = "center",
				ui.div {
					color = "$text.tertiary",
					Icon {
						name = function(): Icon.Name
							return INTENT_ICON[r().intent or "task"] or "checklist"
						end,
						size = "xs",
					},
				},
				Text {
					function(): string
						return locale.s(`ds.orch.intent.{r().intent or "task"}`)
					end,
					style = "footnote",
					color = "$text.secondary",
				},
			},
			ui.row {
				gap = "$space.1",
				items = "center",
				RouteMark.Mark { state = state, size = 12 },
				Text {
					function(): string
						return locale.s(`ds.orch.route_state.{state()}`)
					end,
					style = "footnote",
					color = "$text.secondary",
				},
			},
		},
		ui.show(function(): boolean
			local m = r().message
			return type(m) == "string" and m ~= ""
		end, Text {
			function(): string
				return r().message or ""
			end,
			class = "orch-part-message",
			literal = true,
			wrap = true,
			-- (Two lines, cut short: the whole of it is in the thread.)
			lines = 2,
			truncate = true,
			w_full = true,
			style = "caption",
			color = "$text.secondary",
		}),
		-- What came of it, in a line (the engine's, kept up as it goes),
		-- over the whole reply where there's more of it.
		ui.show(function(): boolean
			local rr = r()
			return type(rr.answer) == "string" and rr.answer ~= "" and type(rr.answer_full) == "string" and rr.answer_full ~= ""
		end, ui.column {
			class = "orch-part-outcome",
			w_full = true,
			Markdown {
				text = function(): string
					return r().answer or ""
				end,
				inline = true,
				small = true,
			},
		}),
		-- The reply, whole, as the thread has it (rendered), scrolling past
		-- its room.
		ui.show(function(): boolean
			local a = r().answer_full or r().answer
			return type(a) == "string" and a ~= ""
		end, ui.column {
			w_full = true,
			gap = "$space.2",
			ui.div { w_full = true, h = control.HAIRLINE, bg = "$border.subtle" },
			ui.scroll {
				class = "orch-part-answer",
				w_full = true,
				h = function(): number
					return math.min(reply_h:get(), REPLY_MAX)
				end,
				fade = { 8, 8 },
				fade_overflow = true,
				ui.column {
					w_full = true,
					on_resize = function(size: { w: number, h: number })
						if math.abs(size.h - reply_h:peek()) >= 0.5 then
							reply_h:set(size.h)
						end
					end,
					-- (A reply's own markdown, as the transcript sets it.)
					Markdown {
						text = function(): string
							local rr = r()
							return rr.answer_full or rr.answer or ""
						end,
					},
				},
			},
		}),
		ui.show(function(): boolean
			local tg = t()
			return tg.id ~= nil and tg.kind ~= "unsure"
		end, ui.row {
			w_full = true,
			ui.div { grow = 1 },
			ui.button {
				class = "orch-part-open",
				label = function(): string
					return locale.s("ds.orch.receipt.open", { name = t().label })
				end,
				h = 22,
				px = "$space.2",
				gap = "$zeron.space.hair",
				items = "center",
				rounded = "$radius.md",
				bg = "transparent",
				hover = control.wash(),
				focus = control.ring,
				on_click = function()
					local tg = t()
					if props.on_close then
						props.on_close()
					end
					props.on_open({ kind = tg.kind, id = tg.id })
				end,
				Text { locale.t("ds.orch.receipt.open_short"), style = "footnote", color = "$text.secondary" },
				ui.div { color = "$text.tertiary", Icon { name = "arrow-up-right", size = "xxs" } },
			},
		}),
	}
end)
