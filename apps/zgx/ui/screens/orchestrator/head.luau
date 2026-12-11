-- What a bot's chat has over its conversation. A bot's page is its chat,
-- the session page any chat has (screens/chat/session): the same transcript
-- and composer, no band over them; who it is and its things are its panel's
-- profile (screens/orchestrator/panel_tabs). Here, only what can't wait for
-- the panel: the overlay its asks open in, whole (as on the Control room),
-- its composer given the keys once it's just been made, and an empty bot's
-- first line. Any chat's: its agent's proposals, under the reply that made
-- each (screens/orchestrator/proposals).
--
--   head.Overlay { of = fn -> chat id }   the asks' overlay, for a bot's or
--                                         an orchestrating chat
--   head.Hint { of = fn -> chat id }      an empty bot's first line, over
--                                         its transcript
--   head.Beneath { message }              a reply's open proposals

local ds = require("@ds")
local locale = require("@ds/locale")
local data = require("@ds/orch_data")
local Links = require("@ds/links")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local store = require("@app/screens/chat/store")
local shared = require("@app/screens/chat/shared")
local actions = require("@app/screens/orchestrator/actions")
local NeedsYou = require("@app/screens/control/needs")
local tabs = require("@app/screens/orchestrator/panel_tabs")
local proposals = require("@app/screens/orchestrator/proposals")

local M = {}

local Overlay = ui.component(function(props: { bot: string }): Node
	local id = props.bot
	local chats = ui.computed(function(): { [string]: any }
		return data.chats(sessions.now:get())
	end)
	-- Just made here (screens/orchestrator/actions): its composer takes the
	-- keys once the dialog has gone.
	ui.effect(function()
		if actions.just_made:get() == id then
			ui.after(260, function()
				shared.focus:add(1)
				actions.just_made:set(nil)
			end)
		end
	end)
	return NeedsYou.Decision {
		name_of = function(who: string?): string?
			return data.name_of(orchestration.now:get(), chats:get(), who)
		end,
		hue_of = function(who: string?): number?
			return data.hue_of(orchestration.now:get(), chats:get(), who)
		end,
		-- A link of an ask's: a chat opened here, a web one outside.
		on_link = function(link: any)
			if link.kind == "chat" then
				NeedsYou.open_chat(link.target)
			elseif string.match(link.target or "", "^https?://") then
				Links.open(link.target)
			end
		end,
	}
end)

-- (Made again for each bot: its effects its own.)
function M.Overlay(props: { of: () -> string? }): Node
	return ui.presence(function(): string
		local id = props.of()
		return if id and tabs.has_row(id) then id else ""
	end, function(id: string): Node
		if id == "" then
			return ui.div {}
		end
		return Overlay { bot = id }
	end)
end

M.Beneath = proposals.Beneath

-- An empty bot's first line: what to type, over its transcript.
function M.Hint(props: { of: () -> string? }): Node
	return ui.show(function(): boolean
		local id = props.of()
		if not id or not tabs.is_bot(id) then
			return false
		end
		local s = store.session:get()
		return s ~= nil and s.id == id and s.state ~= "loading" and #(store.messages:get() or {}) == 0
	end, function(): Node
		return ui.row {
			id = "orch-first-hint",
			absolute = true,
			left = 0,
			right = 0,
			top = "40%",
			justify = "center",
			pointer_events = "none",
			px = "$space.6",
			ds.Text {
				function(): string
					local id = props.of()
					return locale.s(if id and tabs.crewed(id) then "orch.page.first_hint" else "bots.page.first_hint")
				end,
				style = "body",
				tone = "tertiary",
				wrap = true,
				align = "center",
			},
		}
	end)
end

return M
