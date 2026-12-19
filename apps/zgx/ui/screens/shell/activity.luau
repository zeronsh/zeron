-- The Activity sidebar: one list of the chats that need you, the one that came back last at the top.

local sessions = require("@account/sessions")
local locale = require("@ds/locale")
local toast = require("@ds/toast")
local route = require("@app/screens/shell/route")

local M = {}

M.on = ui.persist("shell_sidebar_activity", true)
M.working_shelf = ui.persist("activity_working_shelf", true)
M.archive_after = ui.persist("activity_archive_after", 0)

local UNDER_WAY: { [string]: boolean } = { working = true, connecting = true, waiting = true }
local NEEDS_YOU: { [string]: boolean } = { input = true, approval = true, failed = true, limited = true, woke = true }

local minute = ui.state("activity_minute", 0)

function M.shelf(c: sessions.Chat, status: string?): string?
	if not M.on:get() then
		return nil
	end
	if c.sleep_until then
		return "asleep"
	end
	if M.working_shelf:get() and status and UNDER_WAY[status] then
		return "working"
	end
	return nil
end

function M.waiting_on(c: sessions.Chat, names: { [string]: string }): string
	local parts: { string } = {}
	if c.waiting_since then
		local waited = os.time() - c.waiting_since
		table.insert(
			parts,
			if waited < 3600
				then locale.s("time.short.minutes", { n = math.max(1, math.floor(waited / 60)) })
				else locale.s("time.short.hours", { n = math.floor(waited / 3600) })
		)
	end
	local first = (c.waiting or {})[1]
	if not first then
		table.insert(parts, locale.s("shell.activity.waiting_on_chat"))
		return table.concat(parts, " · ")
	end
	if first.kind == "chat" then
		if first.harness_name then
			table.insert(parts, first.harness_name)
		end
		if first.device and first.device ~= c.device and names[first.device] then
			table.insert(parts, names[first.device])
		end
	end
	table.insert(parts, first.label)
	local line = table.concat(parts, " · ")
	local more = #(c.waiting :: { any }) - 1
	return if more > 0 then locale.s("shell.activity.waiting_more", { first = line, n = more }) else line
end

function M.rank(c: sessions.Chat, shelf: string?): number
	if shelf == "asleep" then
		return -(c.sleep_until or 0)
	end
	return math.max(c.updated or 0, c.woke or 0)
end

local function said(waking: boolean): (any) -> ()
	return function(err: any)
		local outdated = err == "outdated"
		toast.show {
			title = locale.s(if waking then "shell.activity.wake_failed" else "shell.activity.sleep.failed"),
			body = if outdated then locale.s("shell.activity.sleep.needs_update") else nil,
			tone = "danger",
		}
	end
end

function M.sleep(id: string, until_at: number)
	sessions.sleep(id, until_at):after(function() end, said(false))
end

function M.wake(id: string)
	sessions.sleep(id, nil):after(function() end, said(true))
end

function M.wakes_in(until_at: number): string
	minute:get()
	local left = math.max(0, until_at - os.time())
	if left < 3600 then
		return locale.s("time.short.minutes", { n = math.max(1, math.ceil(left / 60)) })
	elseif left < 86400 then
		return locale.s("time.short.hours", { n = math.ceil(left / 3600) })
	end
	return locale.s("time.short.days", { n = math.ceil(left / 86400) })
end

local function local_time(fields: { [string]: number }): number
	local as_utc = os.time(fields :: any)
	local function offset(t: number): number
		return os.time(os.date("*t", t) :: any) - t
	end
	local guess = as_utc - offset(as_utc)
	return as_utc - offset(guess)
end
M.local_time = local_time

export type Preset = { id: string, label: string, detail: string, until_at: number }
function M.presets(): { Preset }
	local t = os.time()
	local today = os.date("*t", t) :: any
	local function at(days: number, hour: number): number
		return local_time({ year = today.year, month = today.month, day = today.day + days, hour = hour, min = 0, sec = 0 })
	end
	local out: { Preset } = {}
	local function add(id: string, key: string, until_at: number, names_day: boolean)
		if until_at <= t then
			return
		end
		local same_day = os.date("%Y-%m-%d", until_at) == os.date("%Y-%m-%d", t)
		local detail = if names_day or same_day then locale.clock(until_at) else `{locale.weekday(until_at)} {locale.clock(until_at)}`
		table.insert(out, { id = id, label = locale.s(key), detail = detail, until_at = until_at })
	end
	add("hour", "shell.activity.sleep.in_hour", t + 3600, false)
	add("hours", "shell.activity.sleep.in_hours", t + 3 * 3600, false)
	add("evening", "shell.activity.sleep.evening", at(0, 18), true)
	add("tomorrow", "shell.activity.sleep.tomorrow", at(1, 9), true)
	local to_monday = (9 - today.wday) % 7
	add("week", "shell.activity.sleep.next_week", at(if to_monday == 0 then 7 else to_monday, 9), false)
	table.sort(out, function(a: Preset, b: Preset): boolean
		return a.until_at < b.until_at
	end)
	local seen: { [number]: boolean } = {}
	local kept: { Preset } = {}
	for _, p in out do
		local m = math.floor(p.until_at / 60)
		if not seen[m] then
			seen[m] = true
			table.insert(kept, p)
		end
	end
	return kept
end

M.ARCHIVE_AFTER = { 0, 1, 3, 7, 14, 30 }

local back = ui.persist("activity_unarchived", {} :: { [string]: number })
local seen_archived: { [string]: boolean }? = nil

local function sweep()
	local days = M.archive_after:peek()
	local now_state = sessions.now:peek()
	if now_state.state ~= "ready" or not now_state.places_ready then
		return
	end
	local t = os.time()
	local archived: { [string]: boolean } = {}
	for _, c in now_state.archived or {} do
		archived[c.id] = true
	end
	local was = seen_archived
	seen_archived = archived
	local came_back: { [string]: number } = table.clone(back:peek())
	local changed = false
	local here: { [string]: boolean } = {}
	for _, c in now_state.chats do
		here[c.id] = true
		if was and was[c.id] then
			came_back[c.id] = t
			changed = true
		end
	end
	for id in came_back do
		if not here[id] then
			came_back[id] = nil
			changed = true
		end
	end
	if changed then
		back:set(came_back)
	end
	if not was or not M.on:peek() or type(days) ~= "number" or days <= 0 then
		return
	end
	local pinned: { [string]: boolean } = {}
	for _, id in now_state.places.pinned do
		pinned[id] = true
	end
	local open = route.chat:peek().session
	local cutoff = t - days * 86400
	for _, c in now_state.chats do
		local st = c.status
		local idle_since = math.max(c.updated or 0, came_back[c.id] or 0)
		if
			not pinned[c.id]
			and c.id ~= open
			and not c.sleep_until
			and not c.woke
			and not (st and (UNDER_WAY[st] or NEEDS_YOU[st]))
			and idle_since > 0
			and idle_since < cutoff
		then
			sessions.archive(c.id)
		end
	end
end

local beat_gen = ui.state("activity_beat_gen", 0)
beat_gen:set(beat_gen:peek() + 1)
local my_beat = beat_gen:peek()
local function beat()
	ui.after(60 * 1000, function()
		if beat_gen:peek() ~= my_beat then
			return
		end
		if M.on:peek() then
			for _, c in sessions.now:peek().chats do
				if c.sleep_until then
					minute:set(minute:peek() + 1)
					break
				end
			end
			sweep()
		end
		beat()
	end)
end
beat()
ui.effect(function()
	M.on:get()
	M.archive_after:get()
	ui.after(0, sweep)
end)

return M
