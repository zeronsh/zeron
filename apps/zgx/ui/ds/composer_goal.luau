-- The host owns the goal. Keep the live clock separate from its bounded verdict
-- history, so a tick updates just the visible elapsed label.
local Button = require("@self/button")
local Icon = require("@self/icon")
local IconButton = require("@self/icon_button").IconButton
local locale = require("@self/locale")
local motion = require("@self/motion")

local M = {}

export type Verdict = {
	iteration: number,
	outcome: string,
	reason: string?,
	nextAction: string?,
	at: number,
	verifierChatId: string?,
	verifierTokens: number?,
	verifierMs: number?,
}
export type Value = {
	id: string,
	objective: string,
	summaryTitle: string?,
	verifier: string?,
	status: string?,
	iteration: number?,
	maxRounds: number?,
	tokenBudget: number?,
	timeBudgetSeconds: number?,
	extensions: number?,
	tokensUsed: number?,
	verifierTokensUsed: number?,
	timeUsedSeconds: number?,
	reason: { kind: string, message: string? }?,
	verdicts: { Verdict }?,
	pending: { startedAt: number, kind: string, round: number }?,
}
export type Action = "pause" | "resume" | "clear"
export type Props = {
	value: State<Value?>,
	busy: () -> boolean,
	on_action: (action: Action) -> (),
	on_verifier: (id: string, round: number) -> (),
}

local COLORS: { [string]: string } = {
	active = "$accent",
	verifying = "$accent",
	paused = "$text.secondary",
	complete = "$success",
	budgetLimited = "$warning",
}
local function state(g: Value?): string
	local key = if g then g.status or "active" else "unknown"
	return if COLORS[key] then key else "unknown"
end

local function running(key: string): boolean
	return key == "active" or key == "verifying"
end

local function cap(g: Value, base: number): number
	return base * (1 + (g.extensions or 0))
end

function M.elapsed(g: Value, now: number): number
	local seconds = g.timeUsedSeconds or 0
	local pending = g.pending
	if pending and pending.startedAt > 0 and running(state(g)) then
		seconds += math.max(0, math.floor(now - pending.startedAt / 1000))
	end
	return seconds
end

local Clock = ui.component(function(props: { value: State<Value?>, compact: boolean }): Node
	local now = ui.use_state(os.time())
	local ticking = ui.computed(function(): boolean
		local g = props.value:get()
		return g ~= nil and g.pending ~= nil and running(state(g)) and not motion.reduced() and ui.window.active:get() ~= false
	end)
	ui.effect(function()
		if ticking:get() then
			now:set(os.time())
			ui.every(1000, function()
				now:set(os.time())
			end)
		end
	end)
	return ui.text {
		function(): string
			local g = props.value:get()
			if not g then
				return ""
			end
			local used = locale.elapsed(M.elapsed(g, if ticking:get() then now:get() else os.time()))
			if not props.compact and g.timeBudgetSeconds then
				return locale.s("ds.goal.time_limit", { used = used, limit = locale.elapsed(cap(g, g.timeBudgetSeconds)) })
			end
			return used
		end,
		tabular = true,
		shrink = 0,
		text_size = "$font.size.sm",
		color = "$text.secondary",
	}
end)

function M.glyph(props: Props, size: number): Node
	return ui.div {
		color = function(): string
			return COLORS[state(props.value:get())] or "$text.secondary"
		end,
		Icon { name = "flag", size = size },
	}
end

function M.count(g: Value?): string
	return if g then `{g.iteration or 0}/{cap(g, g.maxRounds or 25)}` else ""
end

local function status(props: Props): Node
	return ui.text {
		function(): string
			return locale.s(`ds.goal.{state(props.value:get())}`)
		end,
		color = function(): string
			return COLORS[state(props.value:get())] or "$text.secondary"
		end,
		text_size = "$font.size.sm",
		weight = "$font.weight.medium",
	}
end

function M.detail(props: Props): Node
	return ui.row {
		items = "center",
		gap = "$space.2",
		status(props),
		Clock { value = props.value, compact = true },
	}
end

local function token_count(n: number): string
	if n < 1000 then
		return tostring(n)
	end
	local millions = n >= 1000000
	local number = string.format("%.1f", n / (if millions then 1000000 else 1000))
	return string.gsub(number, "%.0$", "") .. (if millions then "M" else "k")
end

local function usage(g: Value): string
	local verifier = g.verifierTokensUsed or 0
	local used = token_count((g.tokensUsed or 0) + verifier)
	local text = if g.tokenBudget
		then locale.s("ds.goal.token_limit", { used = used, limit = token_count(cap(g, g.tokenBudget)) })
		else locale.s("ds.goal.tokens", { used = used })
	return if verifier > 0 then text .. " · " .. locale.s("ds.goal.verifier_tokens", { used = token_count(verifier) }) else text
end

local function verdict(v: Verdict, props: Props): Node
	local outcome = v.outcome
	local key = if outcome == "pass" or outcome == "notSatisfied" or outcome == "failed" then outcome else "unknown"
	local child = v.verifierChatId
	local function result(): string
		return locale.s("ds.goal.round", { n = v.iteration }) .. " · " .. locale.s(`ds.goal.{key}`)
	end
	return ui.column {
		w_full = true,
		shrink = 0,
		gap = "$space.1",
		role = "listitem",
		label = result,
		ui.row {
			w_full = true,
			items = "center",
			wrap = true,
			gap = "$space.1",
			Icon {
				name = if key == "pass" then "check-circle" elseif key == "failed" then "danger-triangle" else "restart",
				color = if key == "pass" then "$success" elseif key == "failed" then "$danger" else "$text.secondary",
				size = 14,
			},
			ui.text { result, weight = "$font.weight.medium", text_size = "$font.size.sm", color = "$text.primary" },
			ui.div { grow = 1 },
			if child and child ~= "" then Button {
				size = "xs",
				tone = "ghost",
				gap = "$space.1",
				label = locale.t("ds.goal.open_verifier"),
				on_click = function()
					props.on_verifier(child, v.iteration)
				end,
				locale.t("ds.goal.open_verifier"),
				Icon { name = "arrow-up-right", size = 12 },
			} else nil,
		},
		if v.reason and v.reason ~= "" then ui.text {
			v.reason, literal = true, wrap = true, text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.secondary",
		} else nil,
		if v.nextAction and v.nextAction ~= "" then ui.text {
			locale.t("ds.goal.next", { text = v.nextAction }),
			wrap = true, text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.primary",
		} else nil,
	}
end

-- Built only while the goal tab is open. The dock provides capped scrolling.
function M.body(props: Props, narrow: () -> boolean): Node
	local initial = props.value:peek() :: Value
	local function current(): Value
		return props.value:get() or initial
	end
	local function reason(): string
		local why = current().reason
		return if why then why.message or "" else ""
	end
	local function progress(): Node
		return ui.row {
			gap = "$space.2",
			wrap = true,
			items = "center",
			ui.text {
				function(): string
					local g = current()
					local round = g.iteration or 0
					return if round == 0 then locale.s("ds.goal.waiting")
						else locale.s("ds.goal.rounds", { n = round, limit = cap(g, g.maxRounds or 25) })
				end,
				shrink = 0,
				tabular = true,
				text_size = "$font.size.sm",
				color = "$text.secondary",
			},
			Clock { value = props.value, compact = false },
			ui.show(function(): boolean
				return current().verifier ~= nil
			end, ui.text {
				function(): string
					return locale.s("ds.goal.verifier_provider", { name = current().verifier or "" })
				end,
				text_size = "$font.size.sm",
				color = "$text.secondary",
			}),
		}
	end
	local newest = ui.computed(function(): { Verdict }
		local history: { Verdict } = current().verdicts or {}
		local rows: { Verdict } = {}
		for i = #history, 1, -1 do
			table.insert(rows, history[i])
		end
		return rows
	end)
	return ui.column {
		w_full = true,
		shrink = 0,
		px = "$space.2",
		pb = "$space.1",
		gap = "$space.1",
		ui.row {
			w_full = true,
			gap = "$space.1",
			items = "center",
			ui.row {
				grow = 1,
				min_w = 0,
				gap = "$space.2",
				wrap = true,
				items = "center",
				status(props),
				ui.show(function(): boolean
					return not narrow()
				end, progress),
			},
			ui.presence(function(): string?
				local s = state(current())
				return if running(s) then "pause" elseif s == "paused" then "resume" elseif s == "budgetLimited" then "extend" else nil
			end, function(control: string): Node
				return Button {
					tone = "secondary",
					size = "sm",
					shrink = 0,
					disabled = props.busy,
					label = locale.t(`ds.goal.{control}_goal`),
					on_click = function()
						props.on_action(if control == "pause" then "pause" else "resume")
					end,
					locale.t(`ds.goal.{control}`),
				}
			end),
			IconButton {
				icon = "trash-bin-minimalistic",
				label = locale.t("ds.goal.clear"),
				tone = "danger",
				disabled = props.busy,
				on_click = function()
					props.on_action("clear")
				end,
			},
		},
		ui.show(narrow, progress),
		ui.text {
			function(): string
				return current().objective
			end,
			literal = true,
			wrap = true,
			color = "$text.primary",
			text_size = "$font.size.md",
			line_height = "$font.line.md",
		},
		ui.text {
			function(): string
				return usage(current())
			end,
			wrap = true,
			tabular = true,
			text_size = "$font.size.sm",
			color = "$text.secondary",
		},
		ui.show(function(): boolean
			return reason() ~= ""
		end, ui.text {
			reason,
			literal = true,
			wrap = true,
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			color = "$text.primary",
		}),
		ui.show(function(): boolean
			return #newest:get() > 0
		end, ui.column {
			w_full = true,
			gap = "$space.2",
			pt = "$space.2",
			role = "list",
			label = locale.t("ds.goal.verdicts"),
			ui.div { w_full = true, h = 1, bg = "$border.subtle", aria_hidden = true },
			ui.each(newest, function(v: Verdict): Node
				return verdict(v, props)
			end, {
				w_full = true,
				gap = "$space.3",
				key = function(v: Verdict): string
					return `{v.iteration}-{v.at}`
				end,
			}),
		}),
	}
end

return M
