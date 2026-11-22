--!strict

local motion = require("@ds/motion")
local InlineError = require("@ds/inline_error")
local ds = require("@ds")
local words = require("@screens/plugins/words")
local Text = require("@ds/text")
local control = require("@ds/control")

local M = {}

M.ARM_MS = 800

local consent = ui.shared("consent", { busy = false } :: any)

local function item(): any
	return consent:get().item
end

local function busy(): boolean
	return consent:get().busy == true
end

local function version(it: any): string?
	local v = it.version
	if type(v) ~= "string" or #v == 0 or #v > 32 or not string.match(v, "^[%w%.%+%-]+$") then
		return nil
	end
	return v
end

local function literal(list: { string }?): Node?
	if not list or #list == 0 then
		return nil
	end
	local rows: { Node } = {}
	for _, v in list do
		table.insert(rows, Text {
			v,
			literal = true,
			style = "mono",
			tone = "secondary",
			wrap = true,
		})
	end
	return ui.column { w_full = true, gap = "$zeron.space.hair", table.unpack(rows) }
end

local function named(list: { words.Item }?): Node?
	if not list or #list == 0 then
		return nil
	end
	local rows: { Node } = {}
	for _, t in list do
		table.insert(rows, ui.column {
			w_full = true,
			gap = "$zeron.space.hair",
			Text { t.name, style = "mono", wrap = true },
			if t.description
				then Text { t.description, style = "caption", tone = "secondary", wrap = true }
				else nil,
		})
	end
	return ui.column { w_full = true, gap = "$space.2", table.unpack(rows) }
end

local function line(l: words.Line): Node
	return ui.row {
		w_full = true,
		gap = "$space.3",
		items = "start",
		ui.div {
			pt = "$zeron.space.hair",
			color = if l.risky then "$zeron.tone.danger.ink" else "$text.secondary",
			ds.Icon { name = l.icon :: any, size = "md" },
		},
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.hair",
			-- (Read as it's drawn: words.Line's words follow the locale.)
			Text {
				function(): string
					return l.title
				end,
				style = "body",
				color = if l.risky then "$zeron.tone.danger.ink" else "$text.primary",
				wrap = true,
			},
			if l.detail
				then Text {
					function(): string
						return l.detail or ""
					end,
					style = "caption",
					tone = "secondary",
					wrap = true,
				}
				else nil,
			literal(l.literal),
			named(l.items),
		},
	}
end

local function section(heading: string | Message, lines: { words.Line }): Node
	local list: { Node } = {}
	for _, l in lines do
		table.insert(list, line(l))
	end
	return ui.column {
		w_full = true,
		gap = "$space.3",
		ds.SectionTitle { heading },
		table.unpack(list),
	}
end

local function author(it: any): Node
	local kind = it.author and it.author.kind
	if kind == "you" then
		return ds.Badge { ui.t("plugins.consent.made_by_you"), tone = "success", icon = "shield-check" }
	elseif kind == "verified" and it.author.mine == true then
		return ds.Badge { ui.t("plugins.consent.made_on_your_device"), tone = "info", icon = "shield-check" }
	elseif kind == "verified" and type(it.author.username) == "string" and it.author.username ~= "" then
		return ds.Badge { ui.t("plugins.consent.made_by", { username = it.author.username }), tone = "info", icon = "shield-check" }
	end
	return ds.Badge { ui.t("plugins.words.unverified"), tone = "warning", icon = "danger-triangle" }
end

local function why_unknown(it: any): string | Message
	local reason = it.author and it.author.reason
	if it.status == "tampered" then
		return if type(it.source) == "table" then ui.t("plugins.consent.tampered_why") else ui.t("plugins.consent.tampered_why_no_source")
	end
	local where = words.where(it.source)
	return reason or (if where then ui.t("plugins.consent.unverified_why_from", { where = where }) else ui.t("plugins.consent.unverified_why"))
end

local function asked(it: any): { string }
	if it.ask and #it.ask > 0 then
		return it.ask
	end
	return it.permissions or {}
end

local Sheet = ui.component(function(props: { it: any, elsewhere: string? }): Node
	local it, elsewhere = props.it, props.elsewhere
	local armed = ui.use_state(false)
	local claiming = ui.use_state(false)
	local detailed = ui.use_state(false)
	local details = words.details(it)
	ui.on_mount(function()
		ui.after(M.ARM_MS, function()
			armed:set(true)
		end)
	end)
	local shown = if elsewhere then words.on_device(it, elsewhere) else it
	local lines = words.lines(shown, asked(it))
	local grew = words.diff(shown)
	local again = it.allowed and #it.allowed > 0 and it.status == "pending"
	local unknown = not (it.author and (it.author.kind == "you" or it.author.kind == "verified"))
	local claimable = unknown and it.status ~= "tampered" and not elsewhere
	local v = version(it)

	local asks: Node
	if #lines == 0 and #grew == 0 then
		asks = Text { ui.t("plugins.consent.asks_nothing"), style = "body", tone = "secondary", wrap = true }
	elseif #lines == 0 then
		asks = ui.div {}
	else
		asks = section(if again then ui.t("plugins.consent.asks_again") else ui.t("plugins.consent.asks"), lines)
	end

	local tampered = it.status == "tampered" and not elsewhere
	local answers = if tampered
		then ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			justify = "end",
			ds.Button {
				id = "consent-remove",
				tone = "secondary",
				size = "md",
				disabled = busy,
				on_click = function()
					ui.invoke("plugins.remove_tampered", { id = it.id, hash = it.hash })
				end,
				ui.t("plugins.consent.remove"),
			},
			if type(it.source) == "table"
				then ds.Button {
					id = "consent-reinstall",
					tone = "primary",
					size = "md",
					disabled = busy,
					on_click = function()
						ui.invoke("plugins.reinstall", { id = it.id, hash = it.hash })
					end,
					ui.t("plugins.consent.reinstall"),
				}
				else nil,
		}
		else ui.row {
		w_full = true,
		gap = "$space.2",
		items = "center",
		justify = "end",
		ds.Button {
			id = "consent-decline",
			tone = "secondary",
			size = "md",
			disabled = busy,
			on_click = function()
				ui.invoke("plugins.decide", { id = it.id, allow = false, hash = it.hash })
			end,
			ui.t("plugins.consent.not_now"),
		},
		if it.status == "tampered" then nil else ds.Button {
			id = "consent-allow",
			tone = "primary",
			size = "md",
			disabled = function(): boolean
				return busy() or not armed:get()
			end,
			on_click = function()
				if not armed:peek() then
					return
				end
				ui.invoke("plugins.decide", { id = it.id, allow = true, hash = it.hash })
			end,
			if elsewhere then ui.t("plugins.consent.allow_on", { device = elsewhere }) else ui.t("plugins.consent.allow"),
		},
	}

	local confirm_claim = ui.column {
		w_full = true,
		gap = "$space.3",
		Text {
			ui.t("plugins.consent.mine_confirm", { name = it.name }),
			style = "caption",
			wrap = true,
		},
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			justify = "end",
			ds.Button {
				id = "consent-mine-cancel",
				tone = "secondary",
				size = "md",
				on_click = function()
					claiming:set(false)
				end,
				ui.t("plugins.consent.mine_cancel"),
			},
			ds.Button {
				id = "consent-mine-sign",
				tone = "secondary",
				size = "md",
				disabled = busy,
				on_click = function()
					claiming:set(false)
					ui.invoke("plugins.sign", { id = it.id })
				end,
				ui.t("plugins.consent.mine_sign"),
			},
		},
	}

	return ui.column {
		w_full = true,
		h_full = true,
		ui.scroll {
			id = "consent-scroll",
			grow = 1,
			min_h = 0,
			w_full = true,
			fade = { 12, 12 },
			fade_overflow = true,
			ui.column {
				w_full = true,
				gap = "$space.5",
				pb = "$space.4",
				ui.row {
					w_full = true,
					gap = "$space.3",
					items = "center",
					words.tile(it, 40),
					ui.column {
						grow = 1,
						min_w = 0,
						gap = "$space.1",
						Text {
							ui.t("plugins.consent.allow_title", { name = it.name }),
							style = "heading",
							heading = 1,
							wrap = true,
						},
						ui.row {
							gap = "$space.2",
							items = "center",
							flex_wrap = true,
							author(it),
							if v then Text { v, style = "mono", tone = "secondary" } else nil,
							if elsewhere then ds.Badge { ui.t("plugins.consent.on_device", { device = elsewhere }), icon = "laptop" } else nil,
						},
					},
				},
				if unknown
					then ds.Callout {
						tone = "warning",
						title = if it.status == "tampered" then ui.t("plugins.consent.tampered") else ui.t("plugins.words.unverified"),
						body = why_unknown(it),
					}
					else nil,
				if #grew > 0 then section(ui.t("plugins.consent.grew"), grew) else nil,
				asks,
				if #details > 0
					then ui.column {
						w_full = true,
						gap = "$space.2",
						ui.row {
							-- (Its word starts on the column's edge.)
							ms = control.PULL.small_button_on_text,
							ds.Button {
								id = "consent-details",
								tone = "ghost",
								size = "sm",
								on_click = function()
									detailed:toggle()
								end,
								function(): string
									return if detailed:get() then ui.t("plugins.consent.details_hide"):get() else ui.t("plugins.consent.details"):get()
								end,
							},
						},
						ui.show(
							function(): boolean
								return detailed:get()
							end,
							ui.column {
								id = "consent-details-list",
								w_full = true,
								gap = "$space.3",
								table.unpack((function(): { Node }
									local out: { Node } = {}
									for _, d in details do
										table.insert(out, ui.column {
											w_full = true,
											gap = "$zeron.space.hair",
											Text { d.title, style = "caption", tone = "secondary" },
											literal(d.list),
										})
									end
									return out
								end)()),
							}
						),
					}
					else nil,
				if elsewhere
					then Text {
						ui.t("plugins.consent.allow_there", { device = elsewhere }),
						style = "caption",
						tone = "secondary",
						wrap = true,
					}
					else nil,
				if claimable
					then ui.row {
						ui.show(function(): boolean
							return not claiming:get()
						end, ds.Button {
							id = "consent-mine",
							tone = "ghost",
							size = "sm",
							disabled = busy,
							on_click = function()
								claiming:set(true)
							end,
							ui.t("plugins.consent.mine"),
						}),
					}
					else nil,
			},
		},
		ui.column {
			w_full = true,
			shrink = 0,
			gap = "$space.2",
			pt = "$space.3",
			ui.show(function(): boolean
				return consent:get().error ~= nil
			end, InlineError {
				function(): string
					local error = consent:get().error
					return if type(error) == "string" then words.failure(error) else ""
				end,
			}),
			ui.switch(function(): string
				return if claiming:get() then "claim" else "answer"
			end, { claim = confirm_claim, answer = answers }),
		},
	}
end)

local function body(key: string): Node
	if key == "none" then
		return ds.EmptyState { icon = "check-circle", title = ui.t("plugins.consent.nothing"), size = "sm" }
	end
	local elsewhere = consent:peek().device_name
	if type(elsewhere) ~= "string" or elsewhere == "" then
		elsewhere = nil
	end
	return Sheet { it = item(), elsewhere = elsewhere }
end

function M.View(): Node
	return ui.column {
		id = "consent",
		w_full = true,
		h_full = true,
		p = "$space.6",
		pt = "$space.7",
		ui.presence(function(): string
			local it = item()
			if not it then
				return "none"
			end
			return `{consent:get().device_name or ""}/{it.id}@{it.hash}:{it.author and it.author.kind or ""}`
		end, body, motion.swap({ w_full = true, h_full = true })),
	}
end

return M
