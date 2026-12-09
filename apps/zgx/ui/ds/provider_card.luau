local Settings = require("@self/settings")
local Button = require("@self/button")
local IconButton = require("@self/icon_button").IconButton
local Icon = require("@self/icon")
local Mark = require("@self/mark")
local AgentMark = require("@self/agent_mark")
local Avatar = require("@self/avatar")
local Badge = require("@self/badge").Badge
local Tooltip = require("@self/tooltip")
local Menu = require("@self/menu")
local Switch = require("@self/switch")
local Callout = require("@self/banner").Callout
local progress = require("@self/progress")
local skeleton = require("@self/skeleton")
local TextField = require("@self/text_field")
local Links = require("@self/links")
local Dialog = require("@self/dialog").Dialog
local Select = require("@self/select")
local RadioGroup = require("@self/radio")
local PrivateText = require("@self/private_text")
local locale = require("@self/locale")

local M = {}

export type Provider = { id: string, name: string, mark: string?, icon: string?, version: string?, latest: string? }
export type Reset = { id: string, title: string, scope: string?, expires: (string | number)? }
export type ResetWord = { state: string, why: string? }
export type Account = {
	id: string?,
	email: string,
	plan: string,
	session: number,
	week: number,
	resets_at: string?,
	banked: number?,
	resets: { Reset }?,
	reset: ResetWord?,
	session_resets: number?,
	week_resets: number?,
	invalid: boolean?,
	invalid_reason: string?,
	active: boolean?,
	switchable: boolean?,
	key: boolean?,
	credit_meter: boolean?,
	provider: string?,
}

export type AccountGroup = {
	id: string,
	name: string,
	accounts: { Account },
	login: string?,
	key: string?,
	hint: string?,
	read_only: boolean?,
}

function M.reset_words(at: number?, now: number?): string?
	local when = M.when_words(at, now)
	if not when then
		return nil
	end
	return locale.s("ds.provider_card.resets_at", { when = when })
end

function M.when_words(at: number?, now: number?): string?
	if not at then
		return nil
	end
	local left = at - (now or os.time())
	return if left < 22 * 3600 then locale.clock(at) elseif left < 7 * 86400 then locale.weekday(at) else locale.month_day(at)
end

local function level(fraction: number): string
	return if fraction >= 0.95 then "danger" elseif fraction >= 0.8 then "warning" else "accent"
end

local METER = { label = 52, bar = 88, percent = 34 }

local function meter(label: string, fraction: () -> number): Node
	local function tone(): string
		return level(fraction())
	end
	return ui.row {
		gap = "$space.2",
		items = "center",
		shrink = 0,
		ui.text { locale.t(label), w = METER.label, shrink = 0, text_size = "$font.size.xs", line_height = "$font.line.xs", color = "$text.tertiary" },
		ui.div {
			w = METER.bar,
			shrink = 0,
			progress.ProgressBar {
				value = fraction,
				tone = tone :: any,
				size = "thin",
				w_full = true,
				label = locale.s("ds.provider_card.usage", { label = locale.s(label) }),
			},
		},
		ui.text {
			function()
				return `{math.floor(fraction() * 100 + 0.5)}%`
			end,
			w = METER.percent,
			shrink = 0,
			align = "right",
			tabular = true,
			text_size = "$font.size.xs",
			line_height = "$font.line.xs",
			color = function()
				local t = tone()
				return if t == "accent" then "$text.tertiary" else `$zeron.tone.{t}.ink`
			end,
		},
	}
end

function M.disc(inside: Node, tone: string?): Node
	return ui.row {
		w = 32,
		h = 32,
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = "$radius.full",
		bg = if tone then `$zeron.tone.{tone}.wash` else "$zeron.secondary.bg",
		color = if tone then `$zeron.tone.{tone}.ink` else "$text.secondary",
		inside,
	}
end

local KEY_PROVIDERS: { [string]: { mark: string, shape: string } } = {
	anthropic = { mark = "provider-anthropic", shape = "sk-ant-…" },
	openai = { mark = "provider-openai", shape = "sk-…" },
	["openai-api"] = { mark = "provider-openai", shape = "sk-…" },
	openrouter = { mark = "provider-openrouter", shape = "sk-or-…" },
	google = { mark = "provider-gemini", shape = "AIza…" },
	gemini = { mark = "provider-gemini", shape = "AIza…" },
	xai = { mark = "provider-xai", shape = "xai-…" },
	deepseek = { mark = "provider-deepseek", shape = "sk-…" },
}

export type CardProps = {
	provider: Provider,
	version: (() -> string?)?,
	latest: (() -> string?)?,
	accounts: { Account } | () -> { Account },
	foot: (string | () -> string)?,
	enabled: State<boolean>,
	fixed: boolean?,
	active: () -> string?,
	settings: boolean?,
	on_settings: (() -> ())?,
	on_update: (() -> ())?,
	updating: (() -> boolean)?,
	on_add: (() -> ())?,
	on_code: ((code: string) -> ())?,
	settle: (next: string) -> (),
	on_switch: ((a: Account) -> ())?,
	on_reset: ((a: Account) -> ())?,
	on_dismiss_reset: ((a: Account) -> ())?,
	on_remove: ((a: Account) -> ())?,
	sign_in_only: boolean?,
	login_note: (() -> string?)?,
	terminal: (() -> boolean)?,
	on_terminal: (() -> ())?,
	login_page: (() -> boolean)?,
	on_open_page: (() -> ())?,
	login_code: (() -> string?)?,
	signed_in: (() -> boolean?)?,
	signed_in_as: (() -> string?)?,
	can_sign_out: (() -> boolean)?,
	signing_out: (() -> boolean)?,
	on_sign_out: (() -> ())?,
	login_methods: (() -> { LoginMethod })?,
	on_sign_in_with: ((method: string) -> ())?,
	on_key: ((var: string, value: string) -> ())?,
	groups: (() -> { AccountGroup })?,
	login_for: (() -> string?)?,
	on_add_to: ((provider: string) -> ())?,
	on_add_key: ((provider: string, key: string, name: string?, base_url: string?) -> any)?,
	on_rename: ((a: Account, name: string) -> any)?,
	keys_kept: (() -> string?)?,
	key_request: (() -> string?)?,
	key_request_seen: (() -> ())?,
	note: (() -> string?)?,
	can_add: (() -> boolean)?,
}

export type LoginMethod = {
	id: string,
	name: string,
	description: string?,
	kind: string,
	var: string?,
	link: string?,
}

local function key(a: Account): string
	return a.id or a.email
end

local function banks(c: CardProps, a: Account): boolean
	return c.on_reset ~= nil and (a.banked ~= nil or a.resets ~= nil)
end
local function count(a: Account): number
	return a.banked or #(a.resets or {})
end
local function word(a: Account): string?
	return if a.reset then a.reset.state else nil
end

local Actions = ui.component(function(p: { card: CardProps, account: State<Account>, rename: ((a: Account) -> ())? }): Node
	local c, account = p.card, p.account
	local open = ui.use_state(false)
	local trigger = IconButton {
		icon = "more-horizontal",
		label = locale.t("ds.provider_card.account_actions"),
		tooltip = locale.s("ds.provider_card.account_actions"),
		size = "md",
		tone = "quiet",
		on_click = function()
			open:set(not open:peek())
		end,
	}
	return ui.row {
		shrink = 0,
		ui.menu(Menu.panel {
			open = open,
			anchor = trigger,
			placement = { side = "bottom", align = "end", offset = 4 },
			w = 232,
			ui.column {
				w_full = true,
				p = "$space.1",
				gap = "$zeron.list.gap",
				ui.show(function(): boolean
					return p.rename ~= nil and account:get().key == true
				end, Menu.Row {
					icon = "pen",
					label = locale.s("ds.provider_card.rename"),
					on_click = function()
						open:set(false)
						if p.rename then
							p.rename(account:peek())
						end
					end,
				}),
				ui.show(function(): boolean
					local a = account:get()
					return a.invalid ~= true and a.switchable ~= false and a.active ~= true
				end, Menu.Row {
					icon = "check-circle",
					label = locale.s("ds.provider_card.switch"),
					on_click = function()
						open:set(false)
						if c.on_switch then
							c.on_switch(account:peek())
						end
					end,
				}),
				ui.show(function()
					local a = account:get()
					return banks(c, a) and count(a) > 0 and word(a) ~= "using"
				end, Menu.Row {
					icon = "refresh",
					label = locale.s("ds.provider_card.use_banked"),
					on_click = function()
						open:set(false)
						if c.on_reset then
							c.on_reset(account:peek())
						end
					end,
				}),
				Menu.Row {
					icon = "trash-bin-minimalistic",
					label = locale.s("ds.provider_card.remove"),
					danger = true,
					on_click = function()
						open:set(false)
						if c.on_remove then
							c.on_remove(account:peek())
						end
					end,
				},
			},
		}),
	}
end)

local function account(c: CardProps, row: State<Account>, group: { read_only: boolean?, rename: ((a: Account) -> ())? }?): Node
	local function reset(): boolean
		local a = row:get()
		return banks(c, a) and word(a) == "reset"
	end
	local function session(): number
		return row:get().session
	end
	local function week(): number
		return row:get().week
	end
	local function invalid(): boolean
		return row:get().invalid == true
	end
	local function detail(): string
		local a = row:get()
		if a.invalid == true then
			return a.invalid_reason or locale.s("ds.provider_card.key_rejected")
		elseif reset() then
			return locale.s("ds.provider_card.reset_just_now", { plan = a.plan })
		elseif a.resets_at then
			return locale.s("ds.provider_card.limit_reached_at", { plan = a.plan, at = a.resets_at })
		end
		local at: number? = nil
		if a.week >= 1 and a.week_resets then
			at = a.week_resets
		elseif a.session >= 1 and a.session_resets then
			at = a.session_resets
		end
		local words = M.reset_words(at)
		if words then
			return if a.plan ~= ""
				then locale.s("ds.provider_card.limit_reached_plan", { plan = a.plan, words = words })
				else locale.s("ds.provider_card.limit_reached", { words = words })
		end
		return a.plan
	end
	local function resets(): string?
		local a = row:get()
		local parts: { string } = {}
		for _, w in { { "ds.provider_card.session", a.session_resets }, { "ds.provider_card.week", a.week_resets } } do
			local words = M.reset_words(w[2] :: number?)
			if words then
				table.insert(parts, locale.s("ds.provider_card.window_resets", { window = locale.s(w[1] :: string), words = words }))
			end
		end
		return if #parts > 0 then table.concat(parts, " · ") else nil
	end
	local function email(): string
		return row:get().email
	end
	return Settings.Row {
		label = email,
		private_label = row:peek().key ~= true,
		description = detail,
		lead = if row:peek().key == true
			then M.disc(
				if KEY_PROVIDERS[row:peek().provider or ""]
					then Mark { name = KEY_PROVIDERS[row:peek().provider or ""].mark :: any, size = 16, bare = true }
					else Icon { name = "keyboard", size = 16 }
			)
			else ui.presence(email, function(e: string): Node
				return Avatar { seed = e, size = 32, label = locale.t("ds.provider_card.account") }
			end),
		badge = ui.show(function()
			if group then
				return row:get().active == true
			end
			return c.active() == email()
		end, Badge { locale.t("ds.provider_card.in_use"), tone = "accent" }),
		control = ui.row {
			gap = "$space.3",
			items = "center",
			ui.show(invalid, Button {
				locale.t("ds.provider_card.remove_rejected"),
				tone = "secondary",
				size = "sm",
				on_click = function()
					if c.on_remove then
						c.on_remove(row:peek())
					end
				end,
			}),
			ui.show(function(): boolean
				local a = row:get()
				return a.invalid ~= true and a.key ~= true
			end, ui.column {
				gap = "$zeron.space.hair",
				tooltip = Tooltip {
					function(): string
						return resets() or locale.s("ds.provider_card.windows")
					end,
				},
				meter("ds.provider_card.session", session),
				meter("ds.provider_card.week", week),
			}),
			ui.show(function(): boolean
				return row:get().credit_meter == true
			end, meter("ds.provider_card.credit", session)),
			if group and group.read_only
				then ui.div { w = ui.raw(24, "the actions button's width"), shrink = 0, aria_hidden = true }
				else Actions { card = c, account = row, rename = if group then group.rename else nil },
		},
	}
end

local WHY: { [string]: string } = {
	mismatch = "ds.provider_card.reset_why.mismatch",
	signed_out = "ds.provider_card.reset_why.signed_out",
	missing = "ds.provider_card.reset_why.missing",
	offline = "ds.provider_card.reset_why.offline",
	failed = "ds.provider_card.reset_why.failed",
}

local function banked(c: CardProps, row: State<Account>): Node
	local function state(): string?
		return word(row:get())
	end
	local function at_limit(): boolean
		local a = row:get()
		local s = word(a)
		return s ~= "using" and s ~= "reset" and s ~= "failed" and count(a) > 0 and math.max(a.session, a.week) >= 1
	end
	local function until_when(): string?
		local a = row:get()
		if a.resets_at then
			return a.resets_at
		end
		local at = if a.week >= 1 and a.week_resets then a.week_resets elseif a.session >= 1 and a.session_resets then a.session_resets else nil
		return M.when_words(at)
	end
	local function lead(): string
		local s = state()
		if s == "using" then
			return "using"
		elseif s == "failed" then
			return "danger"
		end
		return if at_limit() then "warning" else "plain"
	end
	local function use()
		if c.on_reset then
			c.on_reset(row:peek())
		end
	end
	return Settings.Row {
		label = function()
			if state() == "failed" then
				return locale.s("ds.provider_card.reset_failed")
			end
			return locale.s("ds.provider_card.banked", { n = count(row:get()) })
		end,
		description = function()
			local a = row:get()
			local s = word(a)
			if s == "using" then
				return locale.s("ds.provider_card.reset_using")
			elseif s == "failed" then
				local why = if a.reset then a.reset.why else nil
				return locale.s(WHY[why or "failed"] or WHY.failed)
			elseif s == "nothing" then
				return locale.s("ds.provider_card.reset_nothing")
			elseif s == "gone" then
				return locale.s("ds.provider_card.reset_gone")
			elseif s == "reset" and count(a) == 0 then
				return locale.s("ds.provider_card.reset_last")
			elseif at_limit() then
				local when = until_when()
				return if when then locale.s("ds.provider_card.banked_now", { at = when }) else locale.s("ds.provider_card.banked_now_soon")
			end
			return locale.s("ds.provider_card.banked_kept")
		end,
		lead = ui.presence(lead, function(kind: string): Node
			if kind == "using" then
				return M.disc(progress.ProgressRing { size = 16, tone = "neutral", label = locale.s("ds.provider_card.reset_using") })
			elseif kind == "danger" then
				return M.disc(Icon { name = "danger-triangle", size = 16 }, "danger")
			end
			return M.disc(Icon { name = "refresh", size = 16 }, if kind == "warning" then "warning" else nil)
		end),
		control = ui.row {
			gap = "$space.2",
			items = "center",
			ui.show(function()
				local s = state()
				return s == "nothing" or s == "gone" or s == "failed"
			end, Button {
				locale.t("ds.provider_card.dismiss"),
				tone = "ghost",
				size = "sm",
				on_click = function()
					if c.on_dismiss_reset then
						c.on_dismiss_reset(row:peek())
					end
				end,
			}),
			ui.show(function()
				return state() == "failed"
			end, Button { locale.t("ds.provider_card.try_again"), tone = "secondary", size = "sm", on_click = use }),
			ui.show(at_limit, Button { locale.t("ds.provider_card.use_reset"), tone = "secondary", size = "sm", on_click = use }),
		},
	}
end

local function rule(): Node
	return ui.div { h = 1, w_full = true, shrink = 0, bg = "$zeron.settings.rule", aria_hidden = true }
end

local function key_row(provider: Provider, method: LoginMethod, c: CardProps): Node
	return ui.component(function(): Node
		local open = ui.use_state(false)
		local key = ui.use_state("")
		local var = method.var or ""
		local function save()
			local value = string.gsub(key:peek(), "^%s*(.-)%s*$", "%1")
			if value ~= "" and c.on_key then
				c.on_key(var, value)
				key:set("")
				open:set(false)
			end
		end
		return ui.presence(function(): boolean
			return open:get()
		end, function(shown: boolean): Node
			if not shown then
				return Settings.Row {
					label = locale.t("ds.provider_card.use_key", { method = method.name }),
					description = locale.t("ds.provider_card.use_key_hint", { name = provider.name, var = var }),
					lead = M.disc(Icon { name = "keyboard", size = 16 }),
					on_click = function()
						open:set(true)
					end,
				}
			end
			return Settings.Row {
				label = locale.t("ds.provider_card.paste_key", { method = method.name }),
				description = locale.t("ds.provider_card.paste_key_hint", { name = provider.name, var = var }),
				lead = M.disc(Icon { name = "keyboard", size = 16 }),
				stacked = true,
				control = ui.row {
					w_full = true,
					gap = "$space.2",
					items = "center",
					ui.div {
						grow = 1,
						min_w = 0,
						TextField {
							value = key,
							name = locale.t("ds.provider_card.key_name", { var = var }),
							placeholder = var,
							password = true,
							size = "sm",
							autofocus = true,
							on_commit = function()
								save()
							end,
						},
					},
					if method.link
						then Button {
							locale.t("ds.provider_card.get_key"),
							tone = "ghost",
							size = "sm",
							on_click = function()
								Links.open(method.link :: string)
							end,
						}
						else nil,
					Button {
						locale.t("ds.provider_card.cancel"),
						tone = "ghost",
						size = "sm",
						on_click = function()
							key:set("")
							open:set(false)
						end,
					},
					Button {
						locale.t("ds.provider_card.save_key"),
						tone = "secondary",
						size = "sm",
						disabled = function(): boolean
							return string.match(key:get(), "%S") == nil
						end,
						on_click = save,
					},
				},
			}
		end)
	end)()
end

local function method_rows(provider: Provider, c: CardProps, first: Node): Node
	local function methods(): { LoginMethod }
		return if c.login_methods then c.login_methods() else {}
	end
	return ui.presence(function(): string
		local ids = {}
		for _, m in methods() do
			table.insert(ids, `{m.kind}:{m.id}`)
		end
		return table.concat(ids, "\0")
	end, function(_key: string): Node
		local list = methods()
		local rows: { Node } = {}
		local first_used = false
		local signs_in = false
		for _, m in list do
			if m.kind ~= "env_var" then
				signs_in = true
			end
		end
		if signs_in or #list == 0 then
			table.insert(rows, first)
		end
		for _, m in list do
			if m.kind == "env_var" then
				if m.var then
					table.insert(rows, rule())
					table.insert(rows, key_row(provider, m, c))
				end
			elseif not first_used then
				first_used = true
			else
				table.insert(rows, rule())
				table.insert(rows, Settings.Row {
					label = m.name,
					description = m.description,
					lead = M.disc(Icon { name = "lock-keyhole-unlocked", size = 16 }),
					on_click = function()
						if c.on_sign_in_with then
							c.on_sign_in_with(m.id)
						end
					end,
				})
			end
		end
		return ui.column { w_full = true, table.unpack(rows) }
	end)
end

local function add(provider: Provider, empty: () -> boolean, on_add: (() -> ())?, sign_in_only: boolean?, c: CardProps?): Node
	if sign_in_only then
		local function sign_in(): Node
			local row = Settings.Row {
				label = locale.t("ds.provider_card.sign_in", { name = provider.name }),
				description = locale.t("ds.provider_card.sign_in_hint"),
				lead = M.disc(Icon { name = "lock-keyhole-unlocked", size = 16 }),
				on_click = on_add or function() end,
			}
			if not (c and c.login_methods) then
				return row
			end
			return method_rows(provider, c :: CardProps, row)
		end
		if not (c and c.signed_in) then
			return sign_in()
		end
		local card = c :: CardProps
		return ui.presence(function(): string
			return if (card.signed_in :: any)() == true then "in" else "out"
		end, function(state: string): Node
			if state ~= "in" then
				return sign_in()
			end
			return Settings.Row {
				label = locale.t("ds.provider_card.signed_in", { name = provider.name }),
				description = function(): string
					local who = if card.signed_in_as then card.signed_in_as() else nil
					return if who
						then locale.s("ds.provider_card.signed_in_as", { who = who })
						else locale.s("ds.provider_card.signed_in_hint")
				end,
				lead = M.disc(Icon { name = "check", size = 16 }),
				control = ui.show(function(): boolean
					return card.can_sign_out ~= nil and card.can_sign_out()
				end, Button {
					locale.t("ds.provider_card.sign_out"),
					tone = "secondary",
					size = "sm",
					busy = function(): boolean
						return card.signing_out ~= nil and card.signing_out()
					end,
					on_click = function()
						if card.on_sign_out then
							card.on_sign_out()
						end
					end,
				}),
			}
		end)
	end
	return Settings.Row {
		label = function()
			return if empty() then locale.s("ds.provider_card.connect", { name = provider.name }) else locale.s("ds.provider_card.add_account")
		end,
		lead = M.disc(Icon { name = "plus", size = 16 }),
		on_click = on_add or function() end,
	}
end

local function waiting(provider: Provider, settle: (next: string) -> (), note: (() -> string?)?, c: CardProps?): Node
	local function page(): boolean
		return c ~= nil and c.login_page ~= nil and c.login_page()
	end
	local function code(): string?
		return if c and c.login_code then c.login_code() else nil
	end
	return Settings.Row {
		label = locale.t("ds.provider_card.signing_in_to", { name = provider.name }),
		description = if note
			then function(): string
				if code() then
					return locale.s("ds.provider_card.code_check")
				end
				return note() or locale.s("ds.provider_card.signing_in_hint")
			end
			else locale.t("ds.provider_card.signing_in_hint"),
		lead = M.disc(progress.ProgressRing { size = 16, tone = "neutral", label = locale.s("ds.provider_card.signing_in") }),
		control = ui.row {
			gap = "$space.2",
			items = "center",
			ui.show(function(): boolean
				return code() ~= nil
			end, ui.text {
				function(): string
					return code() or ""
				end,
				id = "pairing-code",
				font = "$font.mono",
				text_size = "$font.size.lg",
				weight = "$font.weight.semibold",
				color = "$text.primary",
				selectable = true,
			}),
			Button {
				locale.t("ds.provider_card.cancel"),
				tone = "ghost",
				size = "sm",
				on_click = function()
					settle("idle")
				end,
			},
			ui.show(page, Button {
				locale.t("ds.provider_card.open_page"),
				tone = "secondary",
				size = "sm",
				on_click = function()
					if c and c.on_open_page then
						c.on_open_page()
					end
				end,
			}),
		},
	}
end

local function code_row(
	provider: Provider,
	settle: (next: string) -> (),
	on_code: ((code: string) -> ())?,
	note: (() -> string?)?
): Node
	return ui.component(function(): Node
		local code = ui.use_state("")
		local function finish()
			local c = string.gsub(code:peek(), "^%s*(.-)%s*$", "%1")
			if c ~= "" and on_code then
				on_code(c)
			end
		end
		return Settings.Row {
			label = locale.t("ds.provider_card.paste_code"),
			description = function(): string
				local msg = if note then note() else nil
				if msg and msg ~= "" then
					return msg
				end
				return locale.s("ds.provider_card.paste_code_hint", { name = provider.name })
			end,
			lead = M.disc(Icon { name = "keyboard", size = 16 }),
			stacked = true,
			control = ui.row {
				w_full = true,
				gap = "$space.2",
				items = "center",
				ui.div {
					grow = 1,
					min_w = 0,
					TextField {
						value = code,
						name = locale.t("ds.provider_card.code_name"),
						placeholder = locale.t("ds.provider_card.code"),
						size = "sm",
						autofocus = true,
						on_commit = function()
							finish()
						end,
					},
				},
				Button {
					locale.t("ds.provider_card.cancel"),
					tone = "ghost",
					size = "sm",
					on_click = function()
						settle("idle")
					end,
				},
				Button {
					locale.t("ds.provider_card.finish"),
					tone = "secondary",
					size = "sm",
					disabled = function(): boolean
						return string.match(code:get(), "%S") == nil
					end,
					on_click = finish,
				},
			},
		}
	end)()
end

local function failed(provider: Provider, settle: (next: string) -> (), note: (() -> string?)?, c: CardProps?): Node
	local function terminal(): boolean
		return c ~= nil and c.terminal ~= nil and c.terminal()
	end
	return Settings.Row {
		label = locale.t("ds.provider_card.failed", { name = provider.name }),
		description = if note
			then function(): string
				return note() or locale.s("ds.provider_card.failed_hint")
			end
			else locale.t("ds.provider_card.failed_hint"),
		danger = true,
		lead = M.disc(Icon { name = "danger-triangle", size = 16 }, "danger"),
		control = ui.row {
			gap = "$space.2",
			items = "center",
			Button {
				locale.t("ds.provider_card.dismiss"),
				tone = "ghost",
				size = "sm",
				on_click = function()
					settle("idle")
				end,
			},
			ui.show(function()
				return not terminal()
			end, Button {
				locale.t("ds.provider_card.try_again"),
				tone = "secondary",
				size = "sm",
				on_click = function()
					settle("waiting")
				end,
			}),
			ui.show(terminal, Button {
				locale.t("ds.provider_card.open_terminal"),
				tone = "secondary",
				size = "sm",
				on_click = function()
					if c and c.on_terminal then
						c.on_terminal()
					end
				end,
			}),
		},
	}
end

local function login_row(c: CardProps, group: State<AccountGroup>, kind: () -> string): Node
	local first = group:peek()
	local id = first.id
	local named: Provider = { id = id, name = first.login or first.name }
	local function mine(): string
		local k = kind()
		return if k ~= "idle" and c.login_for and c.login_for() == id then k else "add"
	end
	return ui.column {
		w_full = true,
		id = `account-add-{c.provider.id}-{id}`,
		rule(),
		ui.presence(mine, function(k: string): Node
			if k == "waiting" then
				return waiting(named, c.settle, c.login_note, c)
			elseif k == "code" then
				return code_row(named, c.settle, c.on_code, c.login_note)
			elseif k == "failed" then
				return failed(named, c.settle, c.login_note, c)
			end
			return Settings.Row {
				label = function(): string
					return locale.s("ds.provider_card.add_named_account", { name = group:get().login or group:get().name })
				end,
				lead = M.disc(Icon { name = "plus", size = 16 }),
				on_click = function()
					if c.on_add_to then
						c.on_add_to(id)
					end
				end,
			}
		end, { w_full = true }),
	}
end


local function key_dialog(c: CardProps, open: State<boolean>, choice: State<string>, keyed: () -> { AccountGroup }): Node
	return ui.component(function(): Node
		local key = ui.use_state("")
		local base_url = ui.use_state("")
		local name = ui.use_state("")
		local busy = ui.use_state(false)
		local why = ui.use_state("")
		local input = ui.ref()
		ui.effect(function()
			if not open:get() then
				key:set("")
				base_url:set("")
				name:set("")
				why:set("")
				busy:set(false)
			end
		end)
		local function chosen(): AccountGroup?
			for _, g in keyed() do
				if g.id == choice:get() then
					return g
				end
			end
			return nil
		end
		local function named(): string
			local g = chosen()
			return if g then (g.key or g.name) else ""
		end
		local function about(): { mark: string, shape: string }?
			return KEY_PROVIDERS[choice:get()]
		end
		local function focus_key()
			ui.after(0, function()
				local el = input.current
				if el then
					el:focus()
				end
			end)
		end
		local function save()
			local value = string.gsub(key:peek(), "^%s*(.-)%s*$", "%1")
			local provider = choice:peek()
			if value == "" or provider == "" or busy:peek() or not c.on_add_key then
				return
			end
			busy:set(true)
			why:set("")
			local called = string.gsub(name:peek(), "^%s*(.-)%s*$", "%1")
			c.on_add_key(provider, value, if called == "" then nil else called, base_url:peek()):after(function()
				key:set("")
				busy:set(false)
				open:set(false)
			end, function(err: any)
				busy:set(false)
				local message = if type(err) == "table" then err.message else tostring(err)
				why:set(if message == "offline"
					then locale.s("ds.provider_card.key_offline")
					else message or locale.s("ds.provider_card.key_failed"))
				focus_key()
			end)
		end
		local function options(): { any }
			local out = {}
			for _, g in keyed() do
				local known = KEY_PROVIDERS[g.id]
				table.insert(out, { value = g.id, label = g.key or g.name, mark = if known then known.mark else nil })
			end
			return out
		end
		return Dialog {
			open = open,
			title = locale.t("ds.provider_card.key_title"),
			hold = function(): boolean
				return busy:get()
			end,
			body = function(): string
				return locale.s("ds.provider_card.key_body", { agent = c.provider.name, name = named() })
			end,
			size = "md",
			confirm = {
				label = locale.t("ds.provider_card.save_key"),
				keep_open = true,
				busy = function(): boolean
					return busy:get()
				end,
				disabled = function(): boolean
					return string.match(key:get(), "%S") == nil
				end,
				on_click = save,
			},
			build = function(): Node
				return ui.column {
					w_full = true,
					id = `key-dialog-{c.provider.id}`,
					gap = "$space.4",
					Select {
						value = choice,
						label = locale.t("ds.provider_card.key_provider"),
						options = options,
						w_full = true,
						disabled = function(): boolean
							return busy:get()
						end,
						on_change = function()
							why:set("")
							focus_key()
						end,
					},
					TextField {
						value = key,
						label = locale.t("ds.provider_card.key_field"),
						placeholder = function(): string
							local a = about()
							return if a then a.shape else ""
						end,
						password = true,
						size = "md",
						w_full = true,
						autofocus = true,
						input_ref = input,
						hint = function(): string
							return (if c.keys_kept then c.keys_kept() else nil)
								or locale.s("ds.provider_card.key_kept", { agent = c.provider.name })
						end,
						error = function(): string?
							local w = why:get()
							return if w == "" then nil else w
						end,
						disabled = function(): boolean
							return busy:get()
						end,
						on_key = function(e: any): boolean?
							if e.key == "Enter" and not (e.shift or e.cmd or e.alt or e.ctrl) then
								save()
								return true
							end
							return nil
						end,
					},
					if c.provider.id == "claude-code" then TextField {
						value = base_url,
						label = locale.t("ds.provider_card.key_base_url"),
						placeholder = "https://api.anthropic.com",
						size = "md",
						w_full = true,
						disabled = function(): boolean
							return busy:get()
						end,
					} else nil,
					TextField {
						value = name,
						label = locale.t("ds.provider_card.key_name_optional"),
						placeholder = locale.t("ds.provider_card.key_name_placeholder"),
						size = "md",
						w_full = true,
						disabled = function(): boolean
							return busy:get()
						end,
						on_key = function(e: any): boolean?
							if e.key == "Enter" and not (e.shift or e.cmd or e.alt or e.ctrl) then
								save()
								return true
							end
							return nil
						end,
					},
				}
			end,
		}
	end)()
end

local function rename_dialog(c: CardProps, open: State<boolean>, target: State<Account?>): Node
	return ui.component(function(): Node
		local name = ui.use_state("")
		local busy = ui.use_state(false)
		local why = ui.use_state("")
		ui.effect(function()
			if open:get() then
				local a = target:peek() :: any
				name:set(if a and a.named then a.email else "")
				why:set("")
			else
				busy:set(false)
			end
		end)
		local function save()
			local a = target:peek()
			if not a or not a.id or busy:peek() or not c.on_rename then
				return
			end
			busy:set(true)
			why:set("")
			c.on_rename(a, string.gsub(name:peek(), "^%s*(.-)%s*$", "%1")):after(function()
				busy:set(false)
				open:set(false)
			end, function(err: any)
				busy:set(false)
				local message = if type(err) == "table" then err.message else tostring(err)
				why:set(if message == "offline" then locale.s("ds.provider_card.key_offline") else message or locale.s("ds.provider_card.key_failed"))
			end)
		end
		return Dialog {
			open = open,
			title = locale.t("ds.provider_card.rename_title"),
			body = function(): string
				local a = target:get() :: any
				if not a then
					return ""
				end
				return if a.named then a.plan else `{a.plan} · {a.email}`
			end,
			size = "sm",
			confirm = {
				label = locale.t("ds.provider_card.save_key"),
				keep_open = true,
				busy = function(): boolean
					return busy:get()
				end,
				on_click = save,
			},
			build = function(): Node
				return ui.column {
					w_full = true,
					id = `rename-dialog-{c.provider.id}`,
					TextField {
						value = name,
						label = locale.t("ds.provider_card.key_name_label"),
						placeholder = locale.t("ds.provider_card.key_name_placeholder"),
						hint = locale.t("ds.provider_card.rename_hint"),
						size = "md",
						w_full = true,
						autofocus = true,
						select_on_focus = true,
						error = function(): string?
							local w = why:get()
							return if w == "" then nil else w
						end,
						disabled = function(): boolean
							return busy:get()
						end,
						on_key = function(e: any): boolean?
							if e.key == "Enter" and not (e.shift or e.cmd or e.alt or e.ctrl) then
								save()
								return true
							end
							return nil
						end,
					},
				}
			end,
		}
	end)()
end

local function key_row_foot(c: CardProps, keyed: () -> { AccountGroup }, open_keys: (provider: string?) -> ()): Node
	return ui.show(function(): boolean
		return #keyed() > 0
	end, ui.column {
		w_full = true,
		id = `account-add-key-{c.provider.id}`,
		rule(),
		Settings.Row {
			label = locale.t("ds.provider_card.add_api_key"),
			lead = M.disc(Icon { name = "plus", size = 16 }),
			on_click = function()
				open_keys(nil)
			end,
		},
	})
end

local function grouped(c: CardProps, kind: () -> string): Node
	return ui.component(function(): Node
		local keys_open = ui.use_state(false)
		local key_choice = ui.use_state("")
		local renaming = ui.use_state(false)
		local renamed = ui.use_state(nil :: Account?)
		local function rename(a: Account)
			renamed:set(a)
			renaming:set(true)
		end
		local function groups(): { AccountGroup }
			return if c.groups then c.groups() or {} else {}
		end
		local function keyed(): { AccountGroup }
			local out = {}
			for _, g in groups() do
				if g.key then
					table.insert(out, g)
				end
			end
			return out
		end
		local function open_keys(provider: string?)
			local list = keyed()
			local want: string? = provider
			if not want then
				for _, g in list do
					local has_key = false
					for _, a in g.accounts do
						if a.key then
							has_key = true
						end
					end
					if not has_key then
						want = g.id
						break
					end
				end
			end
			local found = false
			for _, g in list do
				if g.id == want then
					found = true
				end
			end
			key_choice:set(if found then want :: string elseif list[1] then list[1].id else "")
			keys_open:set(true)
		end
		local placed = ui.computed(function(): { Account }
			local out = {}
			for _, g in groups() do
				for _, a in g.accounts do
					local one = table.clone(a) :: any
					one.read_only = g.read_only == true
					table.insert(out, one)
				end
			end
			return out
		end)
		local logins = ui.computed(function(): { AccountGroup }
			local out = {}
			for _, g in groups() do
				if g.login then
					table.insert(out, g)
				end
			end
			return out
		end)
		ui.effect(function()
			local want = if c.key_request then c.key_request() else nil
			if want and want ~= "" then
				open_keys(want)
				if c.key_request_seen then
					c.key_request_seen()
				end
			end
		end)
		local function by_id(g: AccountGroup): string
			return g.id
		end
		return ui.column {
			w_full = true,
			ui.each(placed, function(a: Account, _i: number, row: State<Account>): Node
				return ui.column {
					w_full = true,
					id = `account-row-{a.id or key(a)}`,
					rule(),
					account(c, row, { read_only = (a :: any).read_only == true, rename = if c.on_rename then rename else nil }),
				}
			end, { key = key }),
			ui.each(logins, function(_g: AccountGroup, _i: number, row: State<AccountGroup>): Node
				return login_row(c, row, kind)
			end, { key = by_id }),
			key_row_foot(c, keyed, open_keys),
			key_dialog(c, keys_open, key_choice, keyed),
			rename_dialog(c, renaming, renamed),
		}
	end)()
end

function M.Card(c: CardProps): Node
	local provider = c.provider
	local function accounts(): { Account }
		local given = c.accounts
		return if type(given) == "function" then given() else given
	end
	local function version(): string?
		return if c.version then c.version() else provider.version
	end
	local function latest(): string?
		return if c.latest then c.latest() else provider.latest
	end
	local head = Settings.Row {
		label = provider.name,
		description = function()
			local v, l = version(), latest()
			if not v then
				return ""
			end
			return if l then locale.s("ds.provider_card.version_available", { v = v, latest = l }) else `v{v}`
		end,
		lead = AgentMark { label = provider.name, seed = provider.id, mark = provider.mark, icon = provider.icon, size = 32 },
		control = ui.row {
			gap = "$space.3",
			items = "center",
			ui.show(function()
				return not c.fixed and (latest() ~= nil or (c.updating ~= nil and c.updating()))
			end, Button {
				locale.t("ds.provider_card.update"),
				tone = "secondary",
				size = "sm",
				busy = function(): boolean
					return c.updating ~= nil and c.updating()
				end,
				on_click = c.on_update,
			}),
			if c.settings ~= false
				then IconButton {
					icon = "settings-minimalistic",
					label = locale.t("ds.provider_card.settings", { name = provider.name }),
					tooltip = locale.s("ds.provider_card.settings", { name = provider.name }),
					size = "md",
					tone = "quiet",
					on_click = c.on_settings,
				}
				else nil,
			if c.fixed then nil else Switch { value = c.enabled, label = locale.t("ds.provider_card.enabled", { name = provider.name }) :: any },
		},
	}
	local list = ui.each(ui.computed(accounts), function(_a: Account, _i: number, row: State<Account>): Node
		return ui.column {
			w_full = true,
			rule(),
			account(c, row),
			ui.show(function()
				local a = row:get()
				return banks(c, a) and (count(a) > 0 or word(a) ~= nil)
			end, ui.column { w_full = true, rule(), banked(c, row) }),
		}
	end, { key = key })
	local function foot(kind: string?): Node
		if kind == "waiting" then
			return waiting(provider, c.settle, c.login_note, c)
		elseif kind == "code" then
			return code_row(provider, c.settle, c.on_code, c.login_note)
		elseif kind == "failed" then
			return failed(provider, c.settle, c.login_note, c)
		end
		return add(provider, function()
			return #accounts() == 0
		end, c.on_add, c.sign_in_only, c)
	end
	local given = c.foot
	local kind: () -> string = if type(given) == "function"
		then given
		else function()
			return (given :: string?) or "idle"
		end
	local note = if c.note
		then ui.show(function(): boolean
			return (c.note :: any)() ~= nil
		end, ui.column {
			w_full = true,
			rule(),
			Settings.Row {
				label = locale.t("ds.provider_card.how_it_signs_in"),
				description = function(): string
					return (c.note :: any)() or ""
				end,
				lead = M.disc(Icon { name = "cloud", size = 16 }),
			},
		})
		else nil
	if c.groups then
		return Settings.Group {
			ui.column { w_full = true, head, note, grouped(c, kind) },
		}
	end
	local function adds(): boolean
		return c.can_add == nil or c.can_add()
	end
	return Settings.Group {
		ui.column { w_full = true, head, note, list },
		ui.show(adds, ui.presence(kind, foot, { w_full = true })),
	}
end

function M.InstallRow(p: { id: string?, name: string, mark: string?, icon: string?, manual: boolean? }, installing: (() -> boolean)?, on_install: (() -> ())?): Node
	local function busy(): boolean
		return installing ~= nil and installing()
	end
	local control: Node? = nil
	if not p.manual then
		control = ui.row {
			items = "center",
			ui.show(busy, ui.row {
				gap = "$space.2",
				items = "center",
				color = "$text.tertiary",
				progress.ProgressRing { size = 12, tone = "neutral", label = locale.s("ds.provider_card.installing_named", { name = p.name }) },
				ui.text { locale.t("ds.provider_card.installing"), text_size = "$font.size.sm", line_height = "$font.line.sm" },
			}),
			ui.show(function()
				return not busy()
			end, Button { locale.t("ds.provider_card.install"), tone = "secondary", size = "sm", on_click = on_install }),
		}
	end
	return Settings.Row {
		label = p.name,
		description = if p.manual then locale.t("ds.provider_card.manual", { name = p.name }) else nil,
		lead = AgentMark { label = p.name, seed = p.id, mark = p.mark, icon = p.icon, size = 32 },
		control = control,
	}
end

function M.Loading(): Node
	return Settings.Group {
		skeleton.Row { trail = 40 },
		skeleton.Row { title = 150, line = 60, trail = 220 },
		skeleton.Row { title = 170, line = 30, trail = 220 },
		skeleton.Row { title = 110, line = 0, trail = 14 },
	}
end

function M.Unavailable(where: () -> string, retry: () -> ()): Node
	return Callout {
		tone = "danger",
		title = function()
			return locale.s("ds.provider_card.unavailable", { where = where() })
		end,
		body = function(): string
			return locale.s("ds.provider_card.unavailable_hint")
		end,
		action = { label = locale.s("ds.provider_card.try_again"), on_click = retry },
	}
end

export type ResetsDialogProps = {
	open: State<boolean>,
	account: () -> Account?,
	choice: State<string>,
	on_use: (a: Account, reset: string) -> (),
}

local function expiry(r: Reset): string?
	local e = r.expires
	if type(e) == "number" then
		return locale.month_day(e)
	end
	return e
end

function M.ResetsDialog(p: ResetsDialogProps): Node
	local function resets(): { Reset }
		local a = p.account()
		return if a then a.resets or {} else {}
	end
	local was_open = p.open:peek()
	ui.effect(function()
		local open, list = p.open:get(), resets()
		local opening = open and not was_open
		was_open = open
		if not open then
			return
		end
		local chosen = p.choice:peek()
		if not opening then
			for _, r in list do
				if r.id == chosen then
					return
				end
			end
		end
		local first = list[1]
		local next = if first then first.id else ""
		if next ~= chosen then
			p.choice:set(next)
		end
	end)
	local function choices(): Node
		local list = resets()
		if #list == 0 then
			return ui.text {
				locale.t("ds.provider_card.resets_unlisted"),
				text_size = "$font.size.sm",
				line_height = "$font.line.sm",
				color = "$text.tertiary",
				wrap = true,
			}
		end
		local options: { any } = {}
		for i, r in list do
			local when = expiry(r)
			local label: any = r.title
			if when then
				label = locale.t(if i == 1 and #list > 1 then "ds.provider_card.reset_option_soonest" else "ds.provider_card.reset_option", { title = r.title, expires = when })
			end
			table.insert(options, { value = r.id, label = label, description = r.scope })
		end
		return RadioGroup { value = p.choice, label = locale.t("ds.provider_card.resets_label"), options = options }
	end
	return Dialog {
		open = p.open,
		title = locale.t("ds.provider_card.resets_title"),
		body = function(): string
			local a = p.account()
			if not a or PrivateText.hidden:get() then
				return locale.s("ds.provider_card.resets_body_hidden")
			end
			return locale.s("ds.provider_card.resets_body", { email = a.email })
		end,
		size = "md",
		confirm = {
			label = locale.t("ds.provider_card.use_reset_confirm"),
			on_click = function()
				local a, chosen = p.account(), p.choice:peek()
				if a and chosen ~= "" then
					p.on_use(a, chosen)
				end
			end,
		},
		build = choices,
	}
end

return M
