--!strict
-- What starts a bot, one trigger at a time: a dialog to add one or change
-- it, from its Runs when tab.
--
-- Its source first (a schedule, a mention, a message from another bot, a
-- GitHub event; a plugin's and a webhook's are named, not offered yet), then
-- that source's fields: a schedule's times, how often, weekdays only and its
-- time zone; the bot a message must come from; a GitHub repository and
-- event, and the rule an event must pass (a repeat skipped by one of its
-- fields; one field it must match). Then what it does: start a turn with
-- these words, or start one of the bot's workflows. On or off.
--
-- A trigger it has also shows its last starts (`triggerLog`, newest first,
-- repeats folded into one line with how many; older ones on asking), and
-- can be run now (`fireTrigger`) or deleted (`deleteTrigger`, asked once
-- in place), both under its source. Save sends the whole trigger
-- (`putTrigger`), checked first.
--
--   editor.add(bot, flow?)      the dialog, for a new trigger (one that
--                               starts workflow `flow`, from its entry)
--   editor.edit(trigger)        the dialog, for that one
--   editor.Dialog()             placed once (screens/orchestrator/dialogs)
--   editor.times(text)          "9:00, 14:30" as { "09:00", "14:30" }, or
--                               nil when one isn't a time
--   editor.parse_iso(text)      a wire date as Unix seconds, or nil

local ds = require("@ds")
local locale = require("@ds/locale")
local status = require("@ds/status")
local Menu = require("@ds/menu")
local orchestration = require("@account/orchestration")
local rows = require("@account/rows")
local words = require("@app/screens/orchestrator/bot_words")
local toast = require("@ds/toast")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

local function trim(t: string): string
	return string.match(t, "^%s*(.-)%s*$") or ""
end

-- A line in place of a list: what it has nothing of, or (`failed`) why it
-- couldn't be had. The bots' editors share it.
function M.note(words: any, failed: boolean?): Node
	return ui.row {
		w_full = true,
		min_h = 28,
		px = "$space.2",
		items = "center",
		ds.Text { words, style = "caption", tone = if failed then "danger" else "tertiary", wrap = true },
	}
end

-- A list on its way: its rows' bars where they will stand.
function M.loading(label: any): Node
	return ui.column {
		w_full = true,
		gap = "$zeron.list.gap",
		role = "status",
		label = label,
		ds.Skeleton { w_full = true, h = 28, rounded = Menu.row_radius() },
		ds.Skeleton { w_full = true, h = 28, rounded = Menu.row_radius() },
		ds.Skeleton { w_full = true, h = 28, rounded = Menu.row_radius() },
	}
end

M.open = ui.state("bot_trigger_open", false)
M.bot = ui.state("bot_trigger_bot", nil :: string?)
M.trigger = ui.state("bot_trigger_id", nil :: string?)

-- Its fields, as being edited.
local f = {
	kind = ui.state("bot_trigger_kind", "schedule"),
	at = ui.state("bot_trigger_at", ""),
	every = ui.state("bot_trigger_every", 0),
	weekdays = ui.state("bot_trigger_weekdays", false),
	tz = ui.state("bot_trigger_tz", ""),
	from = ui.state("bot_trigger_from", ""),
	repo = ui.state("bot_trigger_repo", ""),
	event = ui.state("bot_trigger_event", "issue.opened"),
	dedupe = ui.state("bot_trigger_dedupe", ""),
	match_field = ui.state("bot_trigger_match_field", ""),
	match_value = ui.state("bot_trigger_match_value", ""),
	then_kind = ui.state("bot_trigger_then", "wake"),
	prompt = ui.state("bot_trigger_prompt", ""),
	flow = ui.state("bot_trigger_flow", ""),
	enabled = ui.state("bot_trigger_enabled", true),
}
-- What Save found wrong (a locale key), the field it's about.
local problem = ui.state("bot_trigger_problem", nil :: { field: string, key: string }?)
local confirming = ui.state("bot_trigger_delete", false)

-- "9:00, 14:30" as times; nil where one doesn't read as one.
function M.times(text: string): { string }?
	local out: { string } = {}
	for part in string.gmatch(text, "[^,%s]+") do
		local h, m = string.match(part, "^(%d%d?):(%d%d)$")
		local hn, mn = tonumber(h), tonumber(m)
		if not hn or not mn or hn > 23 or mn > 59 then
			return nil
		end
		table.insert(out, string.format("%02d:%02d", hn, mn))
	end
	return out
end

-- A wire date ("2026-12-10T08:00:00Z", or with an offset) as Unix seconds.
function M.parse_iso(text: any): number?
	if type(text) == "number" then
		return text
	end
	if type(text) ~= "string" then
		return nil
	end
	local y, mo, d, h, mi, se, rest = string.match(text, "^(%d+)-(%d+)-(%d+)T(%d+):(%d+):(%d+)%.?%d*(.*)$")
	if not y then
		return nil
	end
	-- Days from the civil date (Howard Hinnant's), so no local zone is read.
	local yn, mn, dn = tonumber(y) :: number, tonumber(mo) :: number, tonumber(d) :: number
	if mn <= 2 then
		yn -= 1
	end
	local era = (if yn >= 0 then yn else yn - 399) // 400
	local yoe = yn - era * 400
	local doy = (153 * (mn + (if mn > 2 then -3 else 9)) + 2) // 5 + dn - 1
	local doe = yoe * 365 + yoe // 4 - yoe // 100 + doy
	local days = era * 146097 + doe - 719468
	local secs = days * 86400 + (tonumber(h) :: number) * 3600 + (tonumber(mi) :: number) * 60 + (tonumber(se) :: number)
	local sign, oh, om = string.match(rest or "", "^([+-])(%d%d):?(%d%d)$")
	if sign then
		local off = (tonumber(oh) :: number) * 3600 + (tonumber(om) :: number) * 60
		secs = if sign == "+" then secs - off else secs + off
	end
	return secs
end

local function trigger_of(id: string?): any
	for _, t in (orchestration.now:peek() or {}).triggers or {} do
		if t.id == id then
			return t
		end
	end
	return nil
end

-- The fields from a trigger (nil: a new one's).
local function fill(t: any)
	local src = (t and t.source) or { kind = "schedule", at = { "09:00" }, weekdays_only = true, tz = "" }
	local th = (t and t["then"]) or { kind = "wake", prompt = "" }
	local gate = (t and t.gate) or {}
	local first = (gate.matches or {})[1] or {}
	ui.batch(function()
		f.kind:set(src.kind or "schedule")
		f.at:set(table.concat(src.at or {}, ", "))
		f.every:set(src.every_minutes or 0)
		f.weekdays:set(src.weekdays_only == true)
		f.tz:set(src.tz or "")
		f.from:set(src.from or "")
		f.repo:set(src.repo or "")
		f.event:set(src.event or "issue.opened")
		f.dedupe:set(gate.dedupe_key or "")
		f.match_field:set(first.field or "")
		f.match_value:set(first.value or "")
		f.then_kind:set(if th.kind == "start_flow" then "flow" else "wake")
		f.prompt:set(th.prompt or "")
		f.flow:set(th.flow_id or "")
		f.enabled:set(t == nil or t.enabled ~= false)
		problem:set(nil)
		confirming:set(false)
	end)
end

-- (`flow`: a new one that starts that workflow, from its Starts when.)
function M.add(bot: string, flow: string?)
	fill(nil)
	ui.batch(function()
		if flow then
			f.then_kind:set("flow")
			f.flow:set(flow)
		end
		M.bot:set(bot)
		M.trigger:set(nil)
		M.open:set(true)
	end)
end

function M.edit(t: any)
	fill(t)
	ui.batch(function()
		M.bot:set(t.bot_id)
		M.trigger:set(t.id)
		M.open:set(true)
	end)
end

local SOURCES = { "schedule", "mention", "message", "github", "plugin", "webhook" }

-- The trigger as the fields say it, or nil and what's wrong.
local function built(): (any, { field: string, key: string }?)
	local kind = f.kind:peek()
	-- (A newer engine's source: kept as it is, never made one of ours.)
	if not table.find(SOURCES, kind) then
		return nil, { field = "kind", key = "bots.trigger.error.unknown" }
	end
	local source: { [string]: any } = { kind = kind }
	if kind == "schedule" then
		local list = M.times(f.at:peek())
		if not list then
			return nil, { field = "at", key = "bots.trigger.error.times" }
		end
		local every = f.every:peek()
		if #list == 0 and every < 5 then
			return nil, { field = "at", key = "bots.trigger.error.when" }
		end
		source.at = list
		source.every_minutes = if every >= 5 then every else nil
		source.weekdays_only = f.weekdays:peek()
		source.tz = f.tz:peek()
	elseif kind == "message" then
		source.from = if f.from:peek() ~= "" then f.from:peek() else nil
	elseif kind == "github" then
		local repo = trim(f.repo:peek())
		if not string.match(repo, "^[%w%-_.]+/[%w%-_.]+$") then
			return nil, { field = "repo", key = "bots.trigger.error.repo" }
		end
		source.repo = repo
		source.event = f.event:peek()
	end
	local then_: { [string]: any }
	if f.then_kind:peek() == "flow" then
		if f.flow:peek() == "" then
			return nil, { field = "flow", key = "bots.trigger.error.flow" }
		end
		then_ = { kind = "start_flow", flow_id = f.flow:peek() }
	else
		then_ = { kind = "wake", prompt = trim(f.prompt:peek()) }
	end
	local was = trigger_of(M.trigger:peek())
	local now = os.time()
	local t: { [string]: any } = {
		id = if was then was.id else string.format("tr-%x%06x", now, math.random(0, 0xffffff)),
		bot_id = M.bot:peek(),
		enabled = f.enabled:peek(),
		source = source,
		["then"] = then_,
		created = if was then was.created else now,
		updated = now,
	}
	-- The rule: its first match from here, any others it had kept as they were.
	if kind == "github" then
		local matches: { any } = {}
		if trim(f.match_field:peek()) ~= "" then
			table.insert(matches, { field = trim(f.match_field:peek()), value = trim(f.match_value:peek()) })
		end
		local old = (was and was.gate and was.gate.matches) or {}
		for i = 2, #old do
			table.insert(matches, old[i])
		end
		t.gate = { dedupe_key = if trim(f.dedupe:peek()) ~= "" then trim(f.dedupe:peek()) else nil, matches = matches }
	end
	return t, nil
end

local function save()
	local t, wrong = built()
	if not t then
		problem:set(wrong)
		return
	end
	problem:set(nil)
	M.open:set(false)
	orchestration.put_trigger(t):after(function() end, function()
		toast.show { title = s("bots.runs.change_failed"), tone = "danger" }
	end)
end

local function source_options(): { any }
	local out = {}
	for _, k in SOURCES do
		local later = k == "plugin" or k == "webhook"
		table.insert(out, { value = k, label = s(`bots.trigger.kind.{k}`), disabled = later })
	end
	return out
end

M.EVENTS = { "issue.opened", "pull_request.opened", "check.failed", "issue_comment.created", "release.published" }
local function event_options(): { any }
	local out = {}
	for _, e in M.EVENTS do
		table.insert(out, { value = e, label = s(`bots.trigger.event.{(string.gsub(e, "%.", "_"))}`) })
	end
	local now = f.event:get()
	if not table.find(M.EVENTS, now) then
		table.insert(out, { value = now, label = now })
	end
	return out
end

M.ZONES = {
	"Europe/London", "Europe/Paris", "Europe/Berlin", "America/New_York", "America/Chicago", "America/Denver",
	"America/Los_Angeles", "America/Sao_Paulo", "Asia/Tokyo", "Asia/Shanghai", "Asia/Singapore", "Asia/Kolkata",
	"Australia/Sydney", "UTC",
}
local function zone_options(): { any }
	local out = { { value = "", label = s("bots.trigger.zone_machine") } }
	for _, z in M.ZONES do
		table.insert(out, { value = z, label = words.zone(z) })
	end
	local now = f.tz:get()
	if now ~= "" and not table.find(M.ZONES, now) then
		table.insert(out, { value = now, label = words.zone(now) })
	end
	return out
end

local function bot_options(): { any }
	local out = { { value = "", label = s("bots.trigger.any_bot") } }
	for _, o in (orchestration.now:get() or {}).orchestrators or {} do
		if o.kind == "standard" and not o.archived and orchestration.is_bot(o) and o.id ~= M.bot:get() then
			table.insert(out, { value = o.id, label = o.name })
		end
	end
	return out
end

local function flow_options(): { any }
	local out = {}
	for _, fl in orchestration.flows_of(M.bot:get()) do
		table.insert(out, { value = fl.id, label = (fl.workflow and fl.workflow.name) or fl.id })
	end
	return out
end

local function error_for(field: string): () -> string?
	return function(): string?
		local p = problem:get()
		return if p and p.field == field then s(p.key) else nil
	end
end

-- Its last starts: the log, newest first, older ones on asking.
local PAGE = 20
-- Lines shown at first, and how many more each Show older shows.
local FIRST, STEP = 5, 10
-- (Its prop is `trigger`: a component's `id` is its node's.)
local Log = ui.component(function(props: { trigger: string }): Node
	local log = ui.use_state({ state = "loading", entries = {} } :: any)
	local shown_n = ui.use_state(FIRST)
	local function load(before: number?)
		local ok, p = pcall(function(): any
			return orchestration.trigger_log(props.trigger, before)
		end)
		if not ok then
			log:set({ state = "failed", entries = log:peek().entries, error = tostring(p) })
			return
		end
		p:after(function(reply: any)
			local got = if type(reply) == "table" and type(reply.entries) == "table" then reply.entries else {}
			local entries = if before then table.clone(log:peek().entries) else {}
			for _, e in got do
				table.insert(entries, e)
			end
			log:set({ state = "ready", entries = entries, more = #got >= PAGE })
		end, function(err: any)
			local why = orchestration.reason(err)
			local later = string.find(string.lower(why), "not yet", 1, true) ~= nil or string.find(why, "unknown variant", 1, true) ~= nil
			log:set({ state = if later then "unavailable" else "failed", entries = {}, error = why })
		end)
	end
	-- (Asked as the dialog shows it, once a trigger.)
	ui.effect(function()
		load(nil)
	end)
	local entries = ui.computed(function(): { any }
		local all = log:get().entries or {}
		local n = shown_n:get()
		if #all <= n then
			return all
		end
		return table.move(all, 1, n, 1, {})
	end)
	local function row(e: any): Node
		local r = e.result or {}
		local skipped = r.kind == "skipped"
		local at = M.parse_iso(e.at)
		return ds.Settings.Row {
			icon = (if skipped then "close-circle" else "check-circle") :: any,
			label = if skipped then s("bots.trigger.log.skipped", { reason = r.reason or "" }) else (if (e.summary or "") ~= "" then e.summary else s("bots.trigger.log.fired")),
			description = function(): string
				local when = if at then locale.ago(status.since(at)) else ""
				local n = e.count or 1
				return if n > 1 then s("bots.trigger.log.times", { when = when, n = n }) else when
			end,
			truncate = true,
		}
	end
	return ui.column {
		id = "bot-trigger-log",
		w_full = true,
		gap = "$space.2",
		ds.SectionTitle { ui.t("bots.trigger.log.title") :: any },
		ui.presence(function(): string
			local st = log:get().state
			if st == "ready" and #(log:get().entries or {}) == 0 then
				return "empty"
			end
			return st
		end, function(kind: string): Node
			if kind == "loading" then
				return M.loading(ui.t("bots.trigger.log.loading") :: any)
			elseif kind == "unavailable" then
				return M.note(ui.t("bots.trigger.log.unavailable") :: any)
			elseif kind == "failed" then
				return ui.row {
					w_full = true,
					gap = "$space.2",
					items = "center",
					M.note(ui.t("bots.trigger.log.failed") :: any, true),
					ds.Button { ui.t("bots.trigger.log.retry") :: any, tone = "secondary", size = "sm", on_click = function()
						log:set({ state = "loading", entries = {} })
						load(nil)
					end },
				}
			elseif kind == "empty" then
				return M.note(ui.t("bots.trigger.log.empty") :: any)
			end
			return ui.column {
				w_full = true,
				gap = "$space.2",
				ds.Settings.Each(entries, function(e: any): Node
					return row(e)
				end, { key = function(e: any): string
					return `{e.at or ""}|{(e.result or {}).kind or ""}|{e.summary or ""}`
				end }),
				ui.show(
					function(): boolean
						return shown_n:get() < #(log:get().entries or {}) or log:get().more == true
					end,
					ui.row {
						w_full = true,
						justify = "center",
						ds.Button {
							ui.t("bots.trigger.log.older") :: any,
							tone = "ghost",
							size = "sm",
							on_click = function()
								local list = log:peek().entries or {}
								local n = shown_n:peek()
								shown_n:set(n + STEP)
								-- (All of this page shown: the engine's next.)
								if n >= #list and log:peek().more == true then
									local last = list[#list]
									local before = last and M.parse_iso(last.at)
									if before then
										load(before)
									end
								end
							end,
						},
					}
				),
			}
		end, { w_full = true }),
	}
end)

function M.Dialog(): Node
	local function editing(): any
		return trigger_of(M.trigger:get())
	end
	local function field(node: Node): Node
		return ui.column { w_full = true, node }
	end
	local schedule = ui.column {
		id = "bot-trigger-schedule",
		w_full = true,
		gap = "$space.3",
		ui.row {
			w_full = true,
			gap = "$space.3",
			items = "start",
			ui.column { grow = 1, min_w = 0, ds.TextField {
				value = f.at,
				label = ui.t("bots.trigger.at"),
				placeholder = function(): string
					return "09:00, 14:00"
				end,
				error = error_for("at"),
				w_full = true,
			} },
			ds.NumberStepper {
				value = f.every,
				min = 0,
				max = 1440,
				step = 5,
				unit = ui.t("bots.trigger.minutes") :: any,
				label = ui.t("bots.trigger.every") :: any,
				zero_label = function(): string
					return s("bots.trigger.every_off")
				end,
			},
		},
		ds.Checkbox { value = f.weekdays, label = ui.t("bots.trigger.weekdays") :: any },
		ds.Select { value = f.tz, label = ui.t("bots.trigger.zone") :: any, options = zone_options, w_full = true },
	}
	local mention = ds.Text {
		function(): string
			local o = rows.orchestrator(M.bot:get())
			return s("bots.trigger.mention_hint", { name = if o then o.name else "" })
		end,
		style = "caption",
		tone = "secondary",
		wrap = true,
	}
	local message = ds.Select { value = f.from, label = ui.t("bots.trigger.from") :: any, options = bot_options, w_full = true }
	local github = ui.column {
		id = "bot-trigger-github",
		w_full = true,
		gap = "$space.3",
		ui.row {
			w_full = true,
			gap = "$space.3",
			items = "start",
			ui.column { grow = 1, min_w = 0, ds.TextField {
				value = f.repo,
				label = ui.t("bots.trigger.repo"),
				placeholder = function(): string
					return "owner/name"
				end,
				error = error_for("repo"),
				w_full = true,
			} },
			ui.column { grow = 1, min_w = 0, ds.Select { value = f.event, label = ui.t("bots.trigger.event") :: any, options = event_options, w_full = true } },
		},
		ds.Text { ui.t("bots.trigger.rule") :: any, style = "label", tone = "secondary" },
		ui.row {
			w_full = true,
			gap = "$space.3",
			items = "start",
			ui.column { grow = 1, min_w = 0, ds.TextField {
				value = f.match_field,
				label = ui.t("bots.trigger.match_field"),
				placeholder = function(): string
					return "issue.user.login"
				end,
				w_full = true,
			} },
			ui.column { grow = 1, min_w = 0, ds.TextField {
				value = f.match_value,
				label = ui.t("bots.trigger.match_value"),
				placeholder = function(): string
					return "octocat"
				end,
				w_full = true,
			} },
		},
		ds.TextField {
			value = f.dedupe,
			label = ui.t("bots.trigger.dedupe"),
			placeholder = function(): string
				return "issue.number"
			end,
			hint = ui.t("bots.trigger.dedupe_hint") :: any,
			w_full = true,
		},
	}
	local then_ = ui.column {
		id = "bot-trigger-then",
		w_full = true,
		gap = "$space.3",
		ds.RadioGroup {
			value = f.then_kind,
			label = ui.t("bots.trigger.then") :: any,
			direction = "row",
			options = {
				{ value = "wake", label = ui.t("bots.trigger.then_wake") :: any },
				{ value = "flow", label = ui.t("bots.trigger.then_flow") :: any },
			},
		},
		ui.show(function(): boolean
			return f.then_kind:get() == "wake"
		end, ds.TextArea {
			value = f.prompt,
			label = ui.t("bots.trigger.prompt") :: any,
			placeholder = ui.t("bots.trigger.prompt_placeholder") :: any,
			rows = 2,
			max_rows = 6,
			w_full = true,
		}),
		ui.show(function(): boolean
			return f.then_kind:get() == "flow"
		end, ui.presence(function(): string
			return if #flow_options() == 0 then "none" else "some"
		end, function(kind: string): Node
			if kind == "none" then
				return M.note(ui.t("bots.trigger.no_flows") :: any)
			end
			return ds.Select {
				value = f.flow,
				label = ui.t("bots.trigger.flow") :: any,
				options = flow_options,
				placeholder = ui.t("bots.trigger.flow_pick") :: any,
				error = error_for("flow"),
				w_full = true,
			}
		end, { w_full = true })),
	}
	-- A trigger it has: Run now, and Delete (asked once, in place).
	local function actions_row(): Node
		local delete_ref, cancel_ref = ui.ref(), ui.ref()
		-- (The element behind a ref, focused once it's shown.)
		local function focus_soon(ref: any)
			ui.after(0, function()
				local el = ref:peek()
				if el then
					el:focus()
				end
			end)
		end
		return ui.row {
			id = "bot-trigger-actions",
			w_full = true,
			gap = "$space.2",
			items = "center",
			ui.show(function(): boolean
				return not confirming:get()
			end, ds.Button {
				ds.Icon { name = "action-play", size = 14 },
				ui.t("bots.trigger.run_now") :: any,
				tone = "secondary",
				size = "sm",
				disabled = function(): boolean
					local t = editing()
					return t == nil or words.second_wave(t)
				end,
				on_click = function()
					local id = M.trigger:peek()
					if id then
						orchestration.fire_trigger(id):after(function()
							toast.show { title = s("bots.trigger.fired"), tone = "success" }
						end, function()
							toast.show { title = s("bots.trigger.fire_failed"), tone = "danger" }
						end)
					end
				end,
			}),
			ui.show(function(): boolean
				return not confirming:get()
			end, ui.div { grow = 1 }),
			-- (One Delete: asked, it turns into the one that deletes, Cancel
			-- beside it taking the keys, as a destructive confirm starts on
			-- Cancel; Cancel gives them back to Delete.)
			ui.show(function(): boolean
				return confirming:get()
			end, ds.Text { ui.t("bots.trigger.delete_ask") :: any, style = "caption", tone = "secondary", wrap = true, grow = 1, min_w = 0 }),
			ui.show(function(): boolean
				return confirming:get()
			end, ds.Button {
				ui.t("common.cancel") :: any,
				id = "bot-trigger-delete-cancel",
				ref = cancel_ref,
				tone = "ghost",
				size = "sm",
				on_click = function()
					confirming:set(false)
					focus_soon(delete_ref)
				end,
			}),
			ds.Button {
				ui.t("bots.trigger.delete") :: any,
				id = "bot-trigger-delete",
				ref = delete_ref,
				tone = (function(): string
					return if confirming:get() then "danger" else "ghost"
				end) :: any,
				size = "sm",
				on_click = function()
					if not confirming:peek() then
						confirming:set(true)
						focus_soon(cancel_ref)
						return
					end
					local id = M.trigger:peek()
					M.open:set(false)
					if id then
						orchestration.delete_trigger(id):after(function() end, function()
							toast.show { title = s("bots.runs.change_failed"), tone = "danger" }
						end)
					end
				end,
			},
		}
	end
	return ds.Dialog {
		open = M.open,
		title = function(): string
			local t = editing()
			return if t then words.source(t) else s("bots.trigger.new_title")
		end,
		body = ui.t("bots.trigger.body") :: any,
		size = "md",
		confirm = {
			label = function(): string
				return if M.trigger:get() then s("bots.trigger.save") else s("bots.trigger.add")
			end,
			keep_open = true,
			on_click = save,
		},
		ui.column {
			id = "bot-trigger-editor",
			w_full = true,
			gap = "$space.4",
			ui.row {
				w_full = true,
				gap = "$space.3",
				items = "end",
				ui.column { grow = 1, min_w = 0, ds.Select {
					value = f.kind,
					label = ui.t("bots.trigger.kind_label") :: any,
					options = source_options,
					error = error_for("kind"),
					w_full = true,
				} },
				ui.row { h = "$control.height", items = "center", ds.Switch { value = f.enabled, label = ui.t("bots.trigger.on") :: any } },
			},
			ui.show(function(): boolean
				return M.trigger:get() ~= nil
			end, actions_row()),
			ui.show(function(): boolean
				return f.kind:get() == "schedule"
			end, field(schedule)),
			ui.show(function(): boolean
				return f.kind:get() == "mention"
			end, field(mention)),
			ui.show(function(): boolean
				return f.kind:get() == "message"
			end, field(message)),
			ui.show(function(): boolean
				return f.kind:get() == "github"
			end, field(github)),
			ds.Divider {},
			then_,
			ui.presence(function(): string
				return M.trigger:get() or ""
			end, function(id: string): Node
				if id == "" then
					return ui.div {}
				end
				return ui.column {
					w_full = true,
					gap = "$space.4",
					ds.Divider {},
					Log { trigger = id },
				}
			end, { w_full = true }),
		},
	}
end

return M
