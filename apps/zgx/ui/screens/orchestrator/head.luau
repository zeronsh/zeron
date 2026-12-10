-- A bot's head, over its conversation. A bot's page is its chat, the
-- session page any chat has (screens/chat/session): the same transcript and
-- composer, the same panel beside it (screens/panel), where the bot's
-- things open as tabs (screens/orchestrator/panel_tabs). What makes it a
-- bot's is this band: its face, name and what it's for; paused, said; how
-- many of its crew work; when it next starts and what it can use, each
-- opening its tab; pause and settings.
--
--   head.Head { of = fn -> chat id }   the band, drawn only for a bot's chat
--   head.Hint { of = fn -> chat id }   an empty bot's first line, over its
--                                      transcript

local ds = require("@ds")
local locale = require("@ds/locale")
local control = require("@ds/control")
local material = require("@ds/material")
local hue = require("@ds/orch_hue")
local data = require("@ds/orch_data")
local decide = require("@ds/orch_decide")
local MapModel = require("@ds/orch_map_model")
local Links = require("@ds/links")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local rows = require("@account/rows")
local store = require("@app/screens/chat/store")
local shared = require("@app/screens/chat/shared")
local actions = require("@app/screens/orchestrator/actions")
local NeedsYou = require("@app/screens/control/needs")
local tabs = require("@app/screens/orchestrator/panel_tabs")
local words = require("@app/screens/orchestrator/bot_words")
local CanUse = require("@app/screens/orchestrator/can_use")

local M = {}

-- The band's least width for its chips.
local CHIPS = 640
-- Under way: the crew counts these as working.
local WORKING: { [string]: boolean } = { working = true, connecting = true, waiting = true }

local Band = ui.component(function(props: { bot: string }): Node
	local id = props.bot
	local function of(): string?
		return id
	end
	local function bot(): any
		return rows.orchestrator(id)
	end
	local chats = ui.computed(function(): { [string]: any }
		return data.chats(sessions.now:get())
	end)
	local function name_of(who: string?): string?
		return data.name_of(orchestration.now:get(), chats:get(), who)
	end
	local function hue_of(who: string?): number?
		return data.hue_of(orchestration.now:get(), chats:get(), who)
	end
	-- A link of an ask's: a chat opened here, a web one outside.
	local function open_link(link: any)
		if link.kind == "chat" then
			NeedsYou.open_chat(link.target)
		elseif string.match(link.target or "", "^https?://") then
			Links.open(link.target)
		end
	end
	-- Its crew, and those of it at work: working, waiting on their own
	-- work, or parked on a usage limit their host resumes them from.
	local crew = ui.computed(function(): { total: number, working: number }
		local all = chats:get()
		local total, working = 0, 0
		for _, m in (orchestration.now:get() or {}).crew or {} do
			if m.orchestrator_id == id and not m.released then
				total += 1
				local c = all[m.chat_id]
				if c and (WORKING[c.status or ""] or MapModel.status_of(c) == "limited") then
					working += 1
				end
			end
		end
		return { total = total, working = working }
	end)
	-- (Not an ask answered and on its way: ds/orch_decide.)
	local needs = ui.computed(function(): number
		local n = 0
		for _, need in NeedsYou.of(orchestration.now:get(), sessions.now:get(), id) do
			if data.counted_need(need, decide.counted) then
				n += 1
			end
		end
		return n
	end)
	local function paused(): boolean
		local o = bot()
		return o ~= nil and o.paused == true
	end
	local function is_plain(): boolean
		return not tabs.crewed(id)
	end
	local width = ui.use_state(1200)

	-- An orchestrator's first showing: its panel open on its Tasks.
	ui.effect(function()
		if bot() then
			ui.after(0, function()
				tabs.seed(id)
			end)
		end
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

	-- A chip: its glyph and words, a click opening its tab.
	local function chip(cid: string, icon: string, text: () -> string, label: () -> string, kind: string): Node
		return ds.Tag {
			text,
			id = cid,
			icon = icon :: any,
			size = "sm",
			label = label :: any,
			tooltip = ui.text { label },
			on_click = function()
				tabs.open(id, kind)
			end,
		}
	end
	local function next_start(): string?
		return words.next_start(id)
	end
	local function can_use(): string
		local names = CanUse.names(id)
		if #names == 0 then
			return locale.s("bots.page.can_use_none")
		elseif #names <= 2 then
			return table.concat(names, ", ")
		end
		return locale.s("bots.page.can_use_more", { names = `{names[1]}, {names[2]}`, n = #names - 2 })
	end
	local chips = ui.row {
		id = "bot-chips",
		shrink = 0,
		gap = "$space.2",
		items = "center",
		hidden = function(): boolean
			return width:get() < CHIPS
		end,
		ui.div {
			shrink = 0,
			hidden = function(): boolean
				return next_start() == nil
			end,
			chip("bot-chip-next", "clock-circle", function(): string
				return locale.s("bots.page.next", { when = next_start() or "" })
			end, function(): string
				return locale.s("bots.page.next_label", { when = next_start() or "" })
			end, "runs"),
		},
		chip("bot-chip-can-use", "plug-circle", can_use, function(): string
			return locale.s("bots.page.can_use_label", { what = can_use() })
		end, "can_use"),
	}

	local function toggle_paused()
		local o = bot()
		if o then
			actions.set_paused(o.id, not o.paused)
		end
	end
	local band = ui.row {
		id = "orch-head",
		w_full = true,
		shrink = 0,
		items = "center",
		gap = "$space.3",
		px = "$space.5",
		py = "$space.3",
		on_resize = function(size: { w: number, h: number })
			if math.abs(size.w - width:peek()) >= 1 then
				width:set(size.w)
			end
		end,
		hue.Dot {
			hue = function(): number?
				local o = bot()
				return o and o.hue
			end,
			size = 10,
			pulse = function(): boolean
				return crew:get().working > 0 and not paused()
			end,
			-- (Zimmer's faces show what it's doing.)
			state = function(): string
				return hue.orchestrator_face(chats:get()[id], needs:get(), crew:get().working)
			end,
		},
		ui.column {
			grow = 1,
			min_w = 0,
			ui.row {
				w_full = true,
				gap = "$space.2",
				items = "center",
				ds.FadeText {
					function(): string
						local o = bot()
						return if o then o.name else ""
					end,
					id = "orch-name",
					style = "heading",
					tone = "primary",
					shrink = 1,
				},
				ui.show(
					paused,
					ui.div {
						id = "orch-paused",
						shrink = 0,
						ds.Badge {
							ui.t("orch.page.paused") :: any,
							size = "sm",
							icon = "action-pause",
							tone = "warning",
						},
					}
				),
			},
			ds.FadeText {
				function(): string
					local o = bot()
					return if o then o.goal or "" else ""
				end,
				id = "orch-goal",
				style = "caption",
				tone = "secondary",
				w_full = true,
			},
		},
		-- How many of its crew work now, of all of it: its Crew tab.
		ui.div {
			shrink = 0,
			hidden = function(): boolean
				return crew:get().total == 0 or width:get() < CHIPS
			end,
			ds.Tag {
				function(): string
					local c = crew:get()
					return locale.s("orch.page.working_of", { working = c.working, total = c.total })
				end,
				id = "orch-crew-count",
				icon = "users-group-rounded",
				size = "sm",
				label = ui.t("orch.panel.crew") :: any,
				on_click = function()
					tabs.open(id, "crew")
				end,
			},
		},
		-- When it next starts and what it can use: each opens its tab.
		chips,
		-- Paused: a word to resume it by; else its pause, a glyph.
		ui.presence(function(): string
			return if paused() then "paused" else "running"
		end, function(kind: string): Node
			if kind == "paused" then
				return ds.Button {
					ds.Icon { name = "action-play", size = "sm" },
					ui.t("orch.page.resume") :: any,
					id = "orch-pause",
					tone = "secondary",
					size = "xs",
					tooltip = locale.s("orch.page.resume_tip"),
					on_click = toggle_paused,
				}
			end
			return ds.IconButton {
				id = "orch-pause",
				icon = "action-pause",
				label = ui.t("orch.page.pause") :: any,
				tooltip = locale.s("orch.page.pause_tip"),
				tooltip_side = "bottom",
				size = "sm",
				tone = "quiet",
				on_click = toggle_paused,
			}
		end, { shrink = 0 }),
		ds.IconButton {
			id = "orch-settings",
			icon = "settings",
			label = ui.t("orch.page.settings") :: any,
			tooltip = locale.s("orch.page.settings_tip"),
			tooltip_side = "bottom",
			size = "sm",
			tone = "quiet",
			on_click = function()
				actions.settings(id)
			end,
		},
	}

	return ui.column {
		id = "bot-head",
		w_full = true,
		shrink = 0,
		band,
		-- A bot's (no Tasks tab to hold them): what it needs from you, over
		-- its conversation, Needs you's own rows (an Approval opening whole
		-- in the shipped overlay).
		ui.column {
			id = "bot-needs",
			w_full = true,
			shrink = 0,
			px = "$space.5",
			pb = "$space.2",
			hidden = function(): boolean
				return not is_plain() or needs:get() == 0
			end,
			ui.column {
				w_full = true,
				px = "$space.3",
				rounded = "$radius.xl",
				bg = material.card(),
				border = control.HAIRLINE,
				border_color = "$border.subtle",
				NeedsYou.Asks {
					now = function(): any
						return orchestration.now:get()
					end,
					sessions = function(): any
						return sessions.now:get()
					end,
					orchestrator = of,
					name_of = name_of,
					recent = false,
					limit = 2,
				},
			},
		},
		-- An ask expanded from Needs you, whole (as on the Control room).
		NeedsYou.Decision { name_of = name_of, hue_of = hue_of, on_link = open_link },
	}
end)

-- (Made again for each bot: its measures and effects its own.)
function M.Head(props: { of: () -> string? }): Node
	return ui.presence(function(): string
		local id = props.of()
		return if id and tabs.is_bot(id) then id else ""
	end, function(id: string): Node
		if id == "" then
			return ui.div {}
		end
		return Band { bot = id }
	end, { w_full = true, shrink = 0 })
end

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
