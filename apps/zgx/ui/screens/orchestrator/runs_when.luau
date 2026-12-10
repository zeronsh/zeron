--!strict
-- A bot's Runs when tab: what starts it by itself, one row a trigger (its
-- source in plain words, what it does then, its next or last start as its
-- host published it), each with its switch. With none, what starts it
-- now (you, writing to it) and how to add one.
--
--   RunsWhen { of = fn -> bot id }

local ds = require("@ds")
local locale = require("@ds/locale")
local status = require("@ds/status")
local orchestration = require("@account/orchestration")
local words = require("@app/screens/orchestrator/bot_words")
local toast = require("@ds/toast")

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
			control = ds.Switch {
				value = function(): boolean
					return cur().enabled ~= false
				end,
				label = function(): string
					return words.source(cur())
				end,
				on_change = function(on: boolean)
					set_enabled(now:peek(), on)
				end,
				size = "sm",
			},
		}
	end
	return ui.column {
		id = "bot-runs-when",
		w_full = true,
		gap = "$space.3",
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
		}),
	}
end

return M
