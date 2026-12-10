--!strict
-- A bot's facts in plain words, the same wherever they show (its page's
-- head, its Runs when and Can use tabs, the New bot proposal, the Control
-- room): what starts it, when it next does, what it may use and at which
-- level.
--
--   words.source(t)          what starts it: "Weekdays at 09:00", "When
--                            you mention it", "When an issue is opened on
--                            zeronsh/zeron"…
--   words.then_(t)           what it does then: its prompt, or "Starts
--                            Triage"
--   words.zone(tz)           "Paris time" ("": none)
--   words.icon(t)            its source's glyph
--   words.second_wave(t)     a source this build can show but not run yet
--   words.when(secs, now?)   "9:00 AM", "Mon 9:00 AM" (ds/locale's)
--   words.next_start(bot)    the soonest next start of its triggers on, as
--                            `when` says it, or nil (tracked)
--   words.LEVELS             { "off", "reads", "ask", "allowed" }
--   words.level(l)           "Off", "Reads", "Asks you", "Allowed"

local locale = require("@ds/locale")
local orchestration = require("@account/orchestration")

local M = {}

-- What a trigger is, for a transcript's line where a bot started
-- (ds/orch_injected), and another bot's name.
do
	local Injected = require("@ds/orch_injected")
	local rows = require("@account/rows")
	Injected.trigger_of = function(id: string): (string?, string?)
		for _, t in (orchestration.now:get() or {}).triggers or {} do
			if t.id == id then
				return M.icon(t), M.source(t)
			end
		end
		return nil, nil
	end
	Injected.name_of = function(chat: string): string?
		local o = rows.orchestrator(chat)
		return if o then o.name else rows.title(chat)
	end
end

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- "Europe/Paris" as people say it: "Paris time".
function M.zone(tz: string?): string
	if not tz or tz == "" then
		return ""
	end
	local city = string.match(tz, "([^/]+)$") or tz
	return s("bots.when.zone", { city = (string.gsub(city, "_", " ")) })
end

-- "09:00", "09:00 and 18:00", "09:00, 12:00 and 18:00".
local function times(list: { string }): string
	if #list <= 1 then
		return list[1] or ""
	end
	local head = table.concat(list, ", ", 1, #list - 1)
	return s("bots.when.and", { first = head, last = list[#list] })
end

local GITHUB: { [string]: string } = {
	["pull_request.opened"] = "bots.source.github.pr_opened",
	["issue.opened"] = "bots.source.github.issue_opened",
	["check.failed"] = "bots.source.github.check_failed",
	["issue_comment.created"] = "bots.source.github.comment",
	["release.published"] = "bots.source.github.release",
}

-- A bot's name, by id (another bot's, for a message trigger).
local function bot_name(id: string?): string?
	for _, o in (orchestration.now:get() or {}).orchestrators or {} do
		if o.id == id then
			return o.name
		end
	end
	return nil
end

function M.source(t: any): string
	local src = (t and t.source) or {}
	local kind = src.kind
	if kind == "schedule" then
		local at: { string } = src.at or {}
		local every = src.every_minutes
		local days = if src.weekdays_only then "weekdays" else "every_day"
		if every and every > 0 and #at > 0 then
			return s(`bots.source.schedule.every_and_at_{days}`, { n = every, times = times(at) })
		elseif every and every > 0 then
			return s(`bots.source.schedule.every_{days}`, { n = every })
		elseif #at > 0 then
			return s(`bots.source.schedule.at_{days}`, { times = times(at) })
		end
		return s("bots.source.schedule.unset")
	elseif kind == "mention" then
		return s("bots.source.mention")
	elseif kind == "message" then
		local from = src.from and bot_name(src.from)
		return if from then s("bots.source.message_from", { bot = from }) else s("bots.source.message")
	elseif kind == "github" then
		local key = GITHUB[src.event or ""]
		if key then
			return s(key, { repo = src.repo or "" })
		end
		return s("bots.source.github.other", { event = src.event or "", repo = src.repo or "" })
	elseif kind == "plugin" then
		return s("bots.source.plugin", { plugin = src.plugin or "", event = src.event or "" })
	elseif kind == "webhook" then
		return s("bots.source.webhook")
	end
	return s("bots.source.other")
end

function M.icon(t: any): string
	local kind = ((t and t.source) or {}).kind
	if kind == "schedule" then
		return "clock-circle"
	elseif kind == "mention" then
		return "chat-round-line"
	elseif kind == "message" then
		return "bot"
	elseif kind == "github" then
		return "pull-request"
	elseif kind == "plugin" then
		return "widget"
	elseif kind == "webhook" then
		return "global"
	end
	return "info-circle"
end

-- Sources the engine doesn't run yet (second wave), or doesn't know.
function M.second_wave(t: any): boolean
	local kind = ((t and t.source) or {}).kind
	return kind ~= "schedule" and kind ~= "mention" and kind ~= "message" and kind ~= "github"
end

function M.then_(t: any): string
	local th = (t and t["then"]) or {}
	if th.kind == "start_flow" then
		local f = orchestration.flow(th.flow_id)
		local name = f and f.workflow and f.workflow.name
		return if name and name ~= "" then s("bots.then.flow", { name = name }) else s("bots.then.flow_gone")
	end
	local p = th.prompt or ""
	return if p ~= "" then (string.gsub(p, "%s+", " ")) else s("bots.then.wake")
end

-- A time to come as people say it (ds/locale's: today its clock, within
-- a week its day, past that its date).
function M.when(secs: number, now: number?): string
	return locale.when(secs, now)
end

-- The soonest next start of bot `id`'s triggers that are on, from what its
-- host published.
function M.next_due(id: string?): number?
	local soonest: number? = nil
	for _, t in orchestration.triggers_of(id) do
		if t.enabled ~= false then
			local st = orchestration.trigger_state(t.id)
			local due = st and st.next_due
			if type(due) == "number" and (soonest == nil or due < soonest) then
				soonest = due
			end
		end
	end
	return soonest
end

function M.next_start(id: string?): string?
	local due = M.next_due(id)
	return if due then M.when(due) else nil
end

M.LEVELS = { "off", "reads", "ask", "allowed" }

local LEVEL_KEYS: { [string]: string } = {
	off = "bots.level.off",
	reads = "bots.level.reads",
	ask = "bots.level.ask",
	allowed = "bots.level.allowed",
}

function M.level(l: string?): string
	return s(LEVEL_KEYS[l or "off"] or "bots.level.off")
end

return M
