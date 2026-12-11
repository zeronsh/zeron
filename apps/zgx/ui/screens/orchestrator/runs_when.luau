--!strict
-- A bot's Routines, on its profile (screens/orchestrator/panel_tabs): what
-- starts it by itself, a row a trigger (what it does then, when, and its
-- last start as its host published it, or that it's off), each opening its
-- editor (screens/orchestrator/trigger_editor: its fields, on or off, its
-- last starts, Run now, Delete); Add at the heading's end. A start this
-- build doesn't know is shown, never opened to be made one of ours. With
-- none, what starts it now (you, writing to it). When its fuse has tripped
-- (the day's starts used up), it says so first.
--
--   Routines { of = fn -> bot id }
--   runs_when.tripped(id) / runs_when.starts_today(id)

local ds = require("@ds")
local locale = require("@ds/locale")
local status = require("@ds/status")
local PanelHome = require("@ds/panel_home")
local orchestration = require("@account/orchestration")
local words = require("@app/screens/orchestrator/bot_words")
local rows = require("@account/rows")
local editor = require("@app/screens/orchestrator/trigger_editor")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- What a trigger's row says at its end: off, not run by this build yet,
-- its last start skipped, or how long since its last start.
function M.last(t: any): string
	local st = orchestration.trigger_state(t.id)
	if t.enabled == false then
		return s("bots.runs.off")
	elseif words.second_wave(t) then
		return s("bots.runs.not_yet_badge")
	end
	local r = st and st.last_result
	if type(r) == "table" and r.kind == "skipped" then
		return s("bots.profile.skipped")
	elseif st and type(st.last_fired) == "number" then
		return locale.ago_short(status.since(st.last_fired))
	end
	return ""
end

-- How many times bot `id` started today by what counts toward its fuse (a
-- mention, a message, an event: never a schedule's own firings), and its
-- fuse (nil: the engine's, set high and not said).
function M.starts_today(id: string?): (number, number?)
	local n = 0
	for _, t in orchestration.triggers_of(id) do
		if (t.source or {}).kind ~= "schedule" then
			local st = orchestration.trigger_state(t.id)
			n += (st and st.fired_today) or 0
		end
	end
	local o = rows.orchestrator(id)
	local limit = o and o.limits and o.limits.starts_per_day
	return n, if type(limit) == "number" then limit else nil
end

function M.tripped(id: string?): boolean
	local n, limit = M.starts_today(id)
	return limit ~= nil and n >= limit
end

-- (A newer engine's source: shown, left as it is.)
local function known(t: any): boolean
	local kind = (t.source or {}).kind
	return kind ~= nil and kind ~= "other"
end

function M.Routines(props: { of: () -> string? }): Node
	local list = ui.computed(function(): { any }
		return orchestration.triggers_of(props.of())
	end)
	local function row(_t: any, _i: number, now: State<any>): Node
		local function cur(): any
			return now:get()
		end
		local function what(): string
			return words.then_(cur())
		end
		local function when(): string
			return words.source(cur())
		end
		return ui.presence(function(): string
			return if known(cur()) then "known" else "other"
		end, function(kind: string): Node
			return PanelHome.Row {
				class = "bot-routine",
				icon = "clock-circle",
				label = what,
				meta = when,
				name = function(): string
					return s("bots.profile.routine", { what = what(), when = when() })
				end,
				trail = ds.Text {
					function(): string
						return M.last(cur())
					end,
					style = "caption",
					tone = "tertiary",
					tabular = true,
					shrink = 0,
				},
				on_click = if kind == "known"
					then function()
						editor.edit(now:peek())
					end
					else nil,
			}
		end, { w_full = true })
	end
	return ui.column {
		id = "bot-routines",
		w_full = true,
		gap = "$zeron.list.gap",
		PanelHome.Heading {
			label = locale.t("bots.profile.routines"),
			trail = PanelHome.Action {
				id = "bot-runs-add",
				label = locale.t("bots.profile.add"),
				name = locale.t("bots.runs.add"),
				on_click = function()
					local id = props.of()
					if id then
						editor.add(id)
					end
				end,
			},
		},
		-- Its fuse, tripped: why it won't start again today.
		ui.show(
			function(): boolean
				return M.tripped(props.of())
			end,
			ui.div {
				id = "bot-runs-fuse",
				w_full = true,
				pb = "$space.1",
				ds.Callout {
					tone = "warning",
					title = function(): string
						local _, limit = M.starts_today(props.of())
						return s("bots.runs.fuse_title", { n = limit or 0 })
					end,
					-- (No way to its limit yet: its settings show it, not change it.)
					body = ui.t("bots.runs.fuse_body") :: any,
				},
			}
		),
		ui.each(list, row, {
			key = function(t: any): string
				return t.id
			end,
			w_full = true,
			gap = "$zeron.list.gap",
		}),
		ui.show(
			function(): boolean
				return #list:get() == 0
			end,
			ds.Text {
				ui.t("bots.runs.empty_title") :: any,
				id = "bot-routines-none",
				style = "body",
				tone = "tertiary",
				wrap = true,
				w_full = true,
				px = "$space.2",
			}
		),
	}
end

return M
