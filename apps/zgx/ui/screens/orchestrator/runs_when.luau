--!strict
-- A bot's Runs when tab: what starts it by itself, one row a trigger (its
-- source in plain words, what it does then, its next or last start as its
-- host published it), each with Edit (screens/orchestrator/trigger_editor:
-- its fields, its last starts, Run now, Delete) and its switch; then Add.
-- With none, what starts it now (you, writing to it) and how to add one.
-- When its fuse has tripped (the day's starts used up), it says so first,
-- with the way to change the limit.
--
--   RunsWhen { of = fn -> bot id }

local ds = require("@ds")
local locale = require("@ds/locale")
local status = require("@ds/status")
local orchestration = require("@account/orchestration")
local words = require("@app/screens/orchestrator/bot_words")
local toast = require("@ds/toast")
local rows = require("@account/rows")
local editor = require("@app/screens/orchestrator/trigger_editor")
local actions = require("@app/screens/orchestrator/actions")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- What a trigger's row says under its source: what it does, then when it
-- next starts (or last did), and why it last didn't.
function M.detail(t: any): string
	local parts: { string } = { words.then_(t) }
	local st = orchestration.trigger_state(t.id)
	if t.enabled == false then
		table.insert(parts, s("bots.runs.off"))
	elseif words.second_wave(t) then
		table.insert(parts, s("bots.runs.not_yet"))
	elseif st and type(st.next_due) == "number" then
		table.insert(parts, s("bots.runs.next", { when = words.when(st.next_due) }))
	elseif st and type(st.last_fired) == "number" then
		table.insert(parts, s("bots.runs.last", { ago = locale.ago(status.since(st.last_fired)) }))
	end
	local r = st and st.last_result
	if t.enabled ~= false and type(r) == "table" and r.kind == "skipped" then
		table.insert(parts, s("bots.runs.skipped", { reason = r.reason or "" }))
	end
	return table.concat(parts, " · ")
end

-- A trigger turned on or off: the row as it is, with `enabled` changed.
local function set_enabled(t: any, on: boolean)
	local copy = table.clone(t)
	copy.enabled = on
	copy.updated = os.time()
	orchestration.put_trigger(copy):after(function() end, function()
		toast.show { title = s("bots.runs.change_failed"), tone = "danger" }
	end)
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

function M.RunsWhen(props: { of: () -> string? }): Node
	local list = ui.computed(function(): { any }
		return orchestration.triggers_of(props.of())
	end)
	local function row(t: any, _i: number, now: State<any>): Node
		local function cur(): any
			return now:get()
		end
		return ds.Settings.Row {
			icon = words.icon(t) :: any,
			label = function(): string
				return words.source(cur())
			end,
			description = function(): string
				return M.detail(cur())
			end,
			truncate = true,
			badge = ui.show(function(): boolean
				return words.second_wave(cur())
			end, ds.Badge { ui.t("bots.runs.not_yet_badge") :: any, size = "sm" }),
			control = ui.row {
				gap = "$space.2",
				items = "center",
				ds.IconButton {
					icon = "pen",
					label = function(): string
						return s("bots.runs.edit", { what = words.source(cur()) })
					end,
					tooltip = locale.s("bots.runs.edit_short"),
					size = "sm",
					tone = "quiet",
					on_click = function()
						editor.edit(now:peek())
					end,
				},
				ds.Switch {
					value = function(): boolean
						return cur().enabled ~= false
					end,
					label = function(): string
						return words.source(cur())
					end,
					on_change = function(on: boolean)
						set_enabled(now:peek(), on)
					end,
					-- (A newer engine's source: left as it is.)
					disabled = function(): boolean
						local kind = (cur().source or {}).kind
						return kind == nil or kind == "other"
					end,
					size = "sm",
				},
			},
		}
	end
	local function add()
		local id = props.of()
		if id then
			editor.add(id)
		end
	end
	return ui.column {
		id = "bot-runs-when",
		w_full = true,
		gap = "$space.3",
		-- Its fuse, tripped: why it won't start again today.
		ui.show(function(): boolean
			return M.tripped(props.of())
		end, ui.div {
			id = "bot-runs-fuse",
			w_full = true,
			ds.Callout {
				tone = "warning",
				title = function(): string
					local _, limit = M.starts_today(props.of())
					return s("bots.runs.fuse_title", { n = limit or 0 })
				end,
				body = ui.t("bots.runs.fuse_body") :: any,
				action = {
					label = ui.t("bots.runs.fuse_change") :: any,
					on_click = function()
						local id = props.of()
						if id then
							actions.settings(id)
						end
					end,
				},
			},
		}),
		ds.Settings.Each(list, row, { key = function(t: any): string
			return t.id
		end }),
		ui.show(function(): boolean
			return #list:get() == 0
		end, ds.EmptyState {
			icon = "clock-circle",
			size = "sm",
			title = ui.t("bots.runs.empty_title") :: any,
			body = ui.t("bots.runs.empty_body") :: any,
			action = { label = ui.t("bots.runs.add") :: any, icon = "plus", on_click = add },
		}),
		ui.show(function(): boolean
			return #list:get() > 0
		end, ui.row {
			id = "bot-runs-add",
			ds.Button { ds.Icon { name = "plus", size = "sm" }, ui.t("bots.runs.add") :: any, tone = "secondary", size = "sm", on_click = add },
		}),
	}
end

return M
