--!strict
-- An orchestrator's crew as its side panel's Crew tab lists it: a thread a
-- row of two lines (how it stands as an icon, its name, how long it has
-- stood so; then its machine, its model and what it is doing now, each
-- after its own icon), in three groups: Working, Waiting on you (an ask
-- open, input or approval wanted, failed) and Idle. Each group folds (Idle
-- folded unless opened, its head saying how many and the latest of them)
-- and shows a few rows, then "n more". Working shows at least ten and,
-- past that, as many as the panel has room for (`room`, ds/orch_crew_fit);
-- only what doesn't fit folds. A row opens the thread's detail.
--
--   CrewList {
--     members = function() return { { member = CrewRow, chat = ChatRow? } } end,
--     asks = function() return { Ask } end,     -- open asks: who waits on you
--     device_name = function(device_id) return "desk" end,
--     now = function() return os.time() end,
--     open = function(group) return true end,   -- "working" | "waiting" | "idle"
--     on_toggle = function(group, open) end,
--     on_open = function(chat_id) end,
--     room = function() return 120 end,         -- height left free under the
--   }                                           -- list in its scroll (or < 0)

local Icon = require("@self/icon")
local Mark = require("@self/mark")
local status = require("@self/status")
local locale = require("@self/locale")
local Name = require("@ds/orch_name")
local Fold = require("@ds/orch_fold")
local data = require("@self/orch_data")
local Fit = require("@self/orch_crew_fit")
-- (Each thread wears a face of its own in its orchestrator's colour.)
local orch_hue = require("@self/orch_hue")
local control = require("@self/control")
local FadeText = require("@self/fade_text")
local Text = require("@self/text")

export type Member = { member: { [string]: any }, chat: { [string]: any }? }
export type Props = {
	members: () -> { Member },
	asks: (() -> { any })?,
	device_name: ((device_id: string) -> string?)?,
	now: (() -> number)?,
	open: (group: string) -> boolean,
	on_toggle: (group: string, open: boolean) -> (),
	on_open: (chat_id: string) -> (),
	room: (() -> number)?,
	-- Its orchestrator's hue, the colour its crew's faces wear.
	hue: (() -> number?)?,
}

local M = {}

-- Rows Waiting on you and Idle show before "n more".
M.CAP = 5
local UNDER_WAY: { [string]: boolean } = { working = true, connecting = true, waiting = true }
local WANTS: { [string]: boolean } = { input = true, approval = true, plan = true, failed = true, limited = true }

-- The agent's mark ("codex" is OpenAI's).
local MARKS: { [string]: string } = {
	claude = "claude",
	openai = "openai",
	codex = "openai",
	cursor = "cursor",
	grok = "grok",
	devin = "devin",
	opencode = "opencode",
	antigravity = "antigravity",
	pi = "pi",
	hermes = "hermes",
	muse = "muse",
}

-- "claude-opus-5-5" as people say it: "Opus 5.5".
function M.model_name(m: string?): string?
	if not m or m == "" then
		return nil
	end
	local s = string.gsub(m, "^[%w%-]+/", "")
	if string.match(s, "^gpt") then
		return (string.gsub(s, "^gpt", "GPT"))
	end
	s = string.gsub(s, "^claude%-", "")
	s = string.gsub(s, "%-(%d+)%-(%d+)$", " %1.%2")
	s = string.gsub(s, "%-", " ")
	return (string.gsub(s, "^%l", string.upper))
end

-- Which group a thread stands in, given the open asks by thread.
function M.group_of(m: Member, asked: { [string]: any }): string
	local st = m.chat and m.chat.status
	if asked[m.member.chat_id] or (st and WANTS[st]) then
		return "waiting"
	elseif st and UNDER_WAY[st] then
		return "working"
	end
	return "idle"
end

-- The open asks by the thread that asked.
function M.asked_by(asks: { any }?): { [string]: any }
	local out: { [string]: any } = {}
	for _, a in asks or {} do
		if a.from_chat and (a.state == nil or a.state == "open") then
			out[a.from_chat] = out[a.from_chat] or a
		end
	end
	return out
end

-- Since when it has stood as it does: since it asked, while an ask of its
-- is open (`asked`: the open asks by thread); its activity's start while
-- under way; else its last change.
local function since_of(m: Member, now: number, asked: { [string]: any }?): number
	local ask = asked and asked[m.member.chat_id]
	if ask and type(ask.created) == "number" then
		return ask.created
	end
	local c: { [string]: any } = m.chat or {}
	local a = c.activity
	if UNDER_WAY[c.status or ""] and type(a) == "table" and type(a.since) == "number" then
		return a.since
	end
	return c.updated or m.member.joined or now
end
M.since_of = since_of

-- Its status drawn: the kind a status icon takes.
function M.kind_of(m: Member, asked: { [string]: any }): string
	local st = (m.chat and m.chat.status) or ""
	local ask = asked[m.member.chat_id]
	if ask then
		return if ask.kind == "approval" then "approval" else "input"
	elseif UNDER_WAY[st] then
		return "working"
	elseif status.KINDS[st :: any] then
		return st
	end
	return "idle"
end

-- What it's doing now, in a few plain words: its activity, the question
-- it asked, how it stands.
function M.doing(m: Member, asked: { [string]: any }): string
	local c: { [string]: any } = m.chat or {}
	local a = c.activity
	if UNDER_WAY[c.status or ""] and type(a) == "table" then
		if a.label and a.label ~= "" then
			return a.label
		end
		return locale.s(`ds.orch.activity.{a.kind}`)
	end
	local ask = asked[m.member.chat_id]
	if ask and type(ask.question) == "string" then
		return (string.gsub(ask.question, "%*%*", ""))
	end
	local todo = c.todo
	if type(todo) == "table" and todo.current and todo.current ~= "" and UNDER_WAY[c.status or ""] then
		return todo.current
	end
	local r = m.member.last_report
	if type(r) == "table" and r.summary and r.summary ~= "" then
		return r.summary
	end
	local info = status.KINDS[(c.status or "") :: any]
	return if info then info.long else locale.s("ds.orch.crew_list.idle_word")
end

local function sorted(list: { Member }, now: number, asked: { [string]: any }): { Member }
	table.sort(list, function(a: Member, b: Member): boolean
		local sa, sb = since_of(a, now, asked), since_of(b, now, asked)
		if sa ~= sb then
			return sa > sb
		end
		return a.member.chat_id < b.member.chat_id
	end)
	return list
end

-- A part of the second line: its icon, then its words.
local function part(icon: Node, text: () -> string, props: { [string]: any }?): Node
	local p: { [any]: any } = {
		gap = "$space.1",
		items = "center",
		min_w = 0,
		shrink = 0,
		hidden = function(): boolean
			return text() == ""
		end,
		ui.div { color = "$text.tertiary", shrink = 0, icon },
		FadeText {
			text,
			min_w = 0,
			style = "footnote",
			color = "$text.secondary",
		},
	}
	for k, v in props or {} do
		p[k] = v
	end
	return ui.row(p :: any)
end

function M.CrewList(props: Props): Node
	local function now_s(): number
		return if props.now then props.now() else os.time()
	end
	local asked = ui.computed(function(): { [string]: any }
		return M.asked_by(if props.asks then props.asks() else nil)
	end)
	local groups = ui.computed(function(): { [string]: { Member } }
		local out: { [string]: { Member } } = { working = {}, waiting = {}, idle = {} }
		local by = asked:get()
		local now = os.time()
		for _, m in props.members() do
			if not m.member.released then
				table.insert(out[M.group_of(m, by)], m)
			end
		end
		for _, list in out do
			sorted(list, now, by)
		end
		return out
	end)

	-- (`sized`: told the row's height as it's laid out.)
	local function row(first: Member, _i: number, cur: State<Member>, sized: ((h: number) -> ())?): Node
		local id = first.member.chat_id
		local function m(): Member
			return cur:get()
		end
		local function chat(): { [string]: any }
			return m().chat or {}
		end
		local function title(): string
			return Name.crew(m().chat, Name.fallback(m().member, nil), id)
		end
		local line1 = ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			ui.div {
				w = 24,
				shrink = 0,
				items = "center",
				justify = "center",
				-- (Its kind as a class, what tests read, on a mark of no size: a class is a string,
				-- and the face beside it isn't built again as the kind changes.)
				ui.presence(function(): string
					return M.kind_of(m(), asked:get())
				end, function(kind: string): Node
					return ui.div { class = `orch-status-{kind}`, absolute = true, w = 0, h = 0 }
				end),
				orch_hue.Face {
					hue = function(): number?
						return if props.hue then props.hue() else nil
					end,
					seed = orch_hue.seed_of(id),
					w = 24,
					state = function(): string
						local k = M.kind_of(m(), asked:get())
						return if k == "input" or k == "approval" then "waits" else orch_hue.chat_face(m().chat)
					end,
					label = id,
				},
			},
			Text {
				title,
				class = "orch-crew-row-name",
				grow = 1,
				min_w = 0,
				truncate = true,
				style = "caption_strong",
				color = "$text.primary",
			},
			Text {
				function(): string
					return status.ago(math.max(0, now_s() - since_of(m(), now_s(), asked:get())))
				end,
				class = "orch-crew-row-time",
				shrink = 0,
				tabular = true,
				style = "footnote",
				color = "$text.tertiary",
			},
		}
		local line2 = ui.row {
			w_full = true,
			pl = ui.raw(32, "under the name, past its face"),
			gap = "$space.3",
			items = "center",
			class = "orch-crew-row-line",
			part(Icon { name = "monitor", size = "xs" }, function(): string
				local dev = chat().device
				return (dev and props.device_name and props.device_name(dev)) or ""
			end, { class = "orch-crew-row-machine" }),
			ui.row {
				gap = "$space.1",
				items = "center",
				shrink = 0,
				class = "orch-crew-row-model",
				hidden = function(): boolean
					return M.model_name(chat().model) == nil
				end,
				ui.presence(function(): string
					return MARKS[chat().agent or ""] or ""
				end, function(name: string): Node
					if name == "" then
						return ui.div { color = "$text.tertiary", Icon { name = "cpu", size = "xs" } }
					end
					return Mark { name = name, size = 12, bare = true }
				end),
				Text {
					function(): string
						return M.model_name(chat().model) or ""
					end,
					style = "footnote",
					color = "$text.secondary",
				},
			},
			part(
				Icon {
					name = function(): Icon.Name
						local c = chat()
						local a = c.activity
						if UNDER_WAY[c.status or ""] and type(a) == "table" then
							return ((data.ACTIVITY :: { [string]: string })[a.kind] or "terminal") :: any
						end
						return "chat-round-line"
					end,
					size = "xs",
				},
				function(): string
					return M.doing(m(), asked:get())
				end,
				{ shrink = 1, grow = 1, class = "orch-crew-row-doing" }
			),
		}
		return ui.button {
			class = "orch-crew-row",
			provide = { session = id },
			label = function(): string
				return locale.s("ds.orch.crew.open", { title = title() })
			end,
			w_full = true,
			direction = "column",
			px = "$space.2",
			py = "$space.2",
			gap = "$space.1",
			items = "stretch",
			rounded = "$radius.md",
			bg = "transparent",
			hover = control.wash(),
			focus = control.ring,
			active = { bg = "$pressed" },
			on_resize = if sized
				then function(size: any, _el: any)
					sized(size.h)
				end
				else nil,
			on_click = function()
				props.on_open(id)
			end,
			line1,
			line2,
		}
	end

	-- "n more" (or "Fewer", opened): a row of its own, the chevron where
	-- the rows' status icons stand and the words where their names do.
	local function more_button(more: State<boolean>, hidden_n: () -> number): Node
		local function words(): string
			return if more:get() then locale.s("ds.orch.less") else locale.s("ds.orch.more", { n = hidden_n() })
		end
		return ui.button {
			class = "orch-crew-more",
			w_full = true,
			h = control.SCALE.md,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			rounded = "$radius.md",
			bg = "transparent",
			hover = control.wash(),
			focus = control.ring,
			active = { bg = "$pressed" },
			expanded = function(): boolean
				return more:get()
			end,
			label = words,
			on_click = function()
				more:set(not more:peek())
			end,
			ui.div {
				w = 16,
				shrink = 0,
				items = "center",
				justify = "center",
				color = "$text.secondary",
				Icon {
					name = function(): Icon.Name
						return if more:get() then "alt-arrow-up" else "alt-arrow-down"
					end,
					size = "sm",
				},
			},
			FadeText {
				words,
				class = "orch-crew-more-words",
				min_w = 0,
				style = "caption",
				color = "$text.primary",
			},
		}
	end

	local function group(key: string, title: any, icon: Node?): Node
		local all = ui.computed(function(): { Member }
			return groups:get()[key] or {}
		end)
		local more = ui.use_state(false)
		-- Working's cap follows the room it has; the others' stays CAP.
		local fit = ui.use_state(Fit.MIN)
		local row_h = ui.use_state(0)
		local function cap(): number
			return if key == "working" then fit:get() else M.CAP
		end
		local shown = ui.computed(function(): { Member }
			local list = all:get()
			local c = cap()
			if more:get() or #list <= c then
				return list
			end
			return table.move(list, 1, c, 1, {})
		end)
		-- (A working row's height, as laid out: how many more fit. The rows
		-- are alike, two lines each.)
		local sized = if key == "working"
			then function(h: number)
				if math.abs(h - row_h:peek()) >= 0.5 then
					row_h:set(h)
				end
			end
			else nil
		local function hidden_n(): number
			return #all:get() - #shown:get()
		end
		if key == "working" and props.room then
			local room = props.room
			ui.effect(function()
				local r, h, n = room(), row_h:get(), #all:get()
				if more:get() or not props.open(key) then
					return
				end
				local next = Fit.next(fit:peek(), n, r, h)
				if next ~= fit:peek() then
					fit:set(next)
				end
			end)
		end
		-- Folded Idle's head: the latest of it, and when.
		local aside = if key == "idle"
			then ui.row {
				gap = "$space.2",
				items = "center",
				min_w = 0,
				class = "orch-crew-latest",
				hidden = function(): boolean
					return props.open(key) or #all:get() == 0
				end,
				FadeText {
					function(): string
						local top = all:get()[1]
						return if top then Name.crew(top.chat, Name.fallback(top.member, nil), top.member.chat_id) else ""
					end,
					min_w = 0,
					style = "footnote",
					color = "$text.secondary",
				},
				Text {
					function(): string
						local top = all:get()[1]
						return if top then status.ago(math.max(0, now_s() - since_of(top, now_s(), asked:get()))) else ""
					end,
					shrink = 0,
					tabular = true,
					style = "footnote",
					color = "$text.tertiary",
				},
			}
			else nil
		return ui.div {
			w_full = true,
			hidden = function(): boolean
				return #all:get() == 0
			end,
			Fold {
				id = `orch-crew-{key}`,
				title = title,
				icon = icon,
				count = function(): number
					return #all:get()
				end,
				aside = aside,
				open = function(): boolean
					return props.open(key)
				end,
				on_toggle = function(open: boolean)
					props.on_toggle(key, open)
				end,
				ui.column {
					w_full = true,
					ui.each(shown, function(m: Member, i: number, cur: State<Member>): Node
						return row(m, i, cur, sized)
					end, {
						key = function(m: Member): string
							return m.member.chat_id
						end,
						w_full = true,
					}),
					ui.show(function(): boolean
						return #all:get() > cap()
					end, more_button(more, hidden_n)),
				},
			},
		}
	end

	return ui.column {
		id = "orch-crew-list",
		w_full = true,
		gap = "$space.3",
		ui.show(function(): boolean
			local g = groups:get()
			return #g.working + #g.waiting + #g.idle == 0
		end, ui.row {
			class = "orch-crew-empty",
			w_full = true,
			h = control.SCALE.sm,
			px = "$space.2",
			gap = "$space.2",
			items = "center",
			ui.div { color = "$text.tertiary", Icon { name = "users-group-rounded", size = "sm" } },
			Text { locale.t("ds.orch.crew.empty"), style = "caption", color = "$text.tertiary" },
		}),
		group("working", locale.t("ds.orch.crew_list.working"), nil),
		group("waiting", locale.t("ds.orch.crew_list.waiting"), nil),
		group("idle", locale.t("ds.orch.crew_list.idle"), nil),
	}
end

return M
