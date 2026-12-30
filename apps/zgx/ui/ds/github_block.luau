local Settings = require("@self/settings")
local Button = require("@self/button")
local Icon = require("@self/icon")
local progress = require("@self/progress")
local control = require("@self/control")
local locale = require("@self/locale")
local ProgressRing = progress.ProgressRing

export type Phase = "idle" | "starting" | "waiting" | "failed" | "connected"
type Live<T> = T | () -> T
export type Props = {
	state: () -> Phase,
	code: Live<string?>?,
	account: Live<string?>?,
	repos: Live<{ string }?>?,
	failed: Live<string?>?,
	copied: State<boolean>,
	on_connect: () -> (),
	on_cancel: () -> (),
	on_disconnect: () -> (),
	on_copy: (() -> ())?,
	on_open: (() -> ())?,
	on_choose: (() -> ())?,
	hug: boolean?,
}


local ROW = 12 + 18 + 2 + 16 + 12
local CODE_ROW = 12 + 18 + 2 + 16 + 12 + 28 + 12
local BLOCK = ROW + CODE_ROW + 1 + 2 + 3
local MARK = 32

local function mark(): Node
	return ui.column {
		w = MARK,
		h = MARK,
		shrink = 0,
		rounded = ui.raw(MARK * 0.25, "a mark tile's radius scales with it"),
		items = "center",
		justify = "center",
		bg = "$zeron.mark.bg",
		border = 1,
		border_color = "$zeron.mark.border",
		shadow = "$shadow.sm",
		color = "$zeron.card.ink",
		ui.svg { src = "assets/icons/github-mark.svg", tint = "currentColor", w = MARK * 0.56, h = MARK * 0.56 },
	}
end

local function status(p: Props): Node
	local function busy(): boolean
		local s = p.state()
		return s == "starting" or s == "waiting"
	end
	return ui.row {
		gap = "$space.2",
		items = "center",
		min_w = 0,
		ui.show(busy, ProgressRing { size = 12, tone = "neutral", label = locale.s("ds.github_block.connecting") }),
		ui.text {
			function()
				local s = p.state()
				if s == "starting" then
					return locale.s("ds.github_block.contacting")
				elseif s == "waiting" then
					return locale.s("ds.github_block.waiting")
				elseif s == "failed" then
					return (control.value(p.failed) :: string?) or locale.s("ds.github_block.expired")
				elseif s == "connected" then
					return (control.value(p.account) :: string?) or ""
				end
				return locale.s("ds.github_block.not_connected")
			end,
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			color = function()
				return if p.state() == "failed" then "$zeron.tone.danger.ink" else "$text.tertiary"
			end,
		},
	}
end

local function action(p: Props): Node
	local function when(states: { string }, node: Node): Node
		return ui.show(function()
			return table.find(states, p.state()) ~= nil
		end, node)
	end
	return ui.row {
		items = "center",
		when({ "idle" }, Button {
			locale.t("ds.github_block.connect"),
			tone = "secondary",
			size = "sm",
			on_click = p.on_connect,
		}),
		when({ "failed" }, Button {
			locale.t("common.retry"),
			tone = "secondary",
			size = "sm",
			on_click = p.on_connect,
		}),
		when({ "waiting" }, Button {
			locale.t("common.cancel"),
			tone = "ghost",
			size = "sm",
			on_click = p.on_cancel,
		}),
		when({ "connected" }, Button {
			locale.t("ds.github_block.disconnect"),
			tone = "ghost",
			size = "sm",
			on_click = p.on_disconnect,
		}),
	}
end

local function code(p: Props): Node
	local copied = p.copied
	local function copy()
		copied:set(true)
		ui.after(1500, function()
			copied:set(false)
		end)
		if p.on_copy then
			p.on_copy()
		end
	end
	return ui.row {
		role = "button",
		label = function()
			return locale.s("ds.github_block.copy_code", { code = (control.value(p.code) :: string?) or "" })
		end,
		focusable = true,
		cursor = "pointer",
		h = control.H.sm,
		shrink = 0,
		px = "$space.3",
		gap = "$space.2",
		items = "center",
		rounded = control.RADIUS.sm,
		bg = "$zeron.secondary.bg",
		hover = { bg = "$pressed" },
		focus = control.ring,
		on_click = copy,
		ui.text { function()
			return (control.value(p.code) :: string?) or ""
		end, font = "$font.mono", text_size = "$font.size.md", line_height = "$font.line.md", weight = "$font.weight.medium", color = "$text.primary" },
		ui.div {
			color = function()
				return if copied:get() then "$text.primary" else "$text.tertiary"
			end,
			Icon {
				name = function()
					return if copied:get() then "check" else "copy"
				end,
				size = 14,
			},
		},
	}
end

local function second(p: Props): Node
	local spacer = ui.div { w = MARK, h = 1, shrink = 0 }
	local function repos(): { string }
		return (control.value(p.repos) :: { string }?) or {}
	end
	return ui.presence(function(): string
		local s = p.state()
		return if s == "waiting" or s == "connected" then s else "none"
	end, function(k: string): Node
		local row: Node
		if k == "waiting" then
			row = ui.row {
				w_full = true,
				px = "$space.4",
				py = "$space.3",
				gap = "$space.3",
				items = "start",
				spacer,
				ui.column {
					grow = 1,
					min_w = 0,
					gap = "$space.3",
					ui.column {
						gap = "$zeron.space.hair",
						ui.text { locale.t("ds.github_block.enter_code"), text_size = "$font.size.md", line_height = "$font.line.md", weight = "$font.weight.medium", color = "$text.primary" },
						ui.text { locale.t("ds.github_block.approve"), text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.tertiary" },
					},
					ui.row {
						gap = "$space.2",
						items = "center",
						code(p),
						Button {
							locale.t("ds.github_block.open_github"),
							tone = "secondary",
							size = "sm",
							on_click = function()
								p.copied:set(true)
								ui.after(1500, function()
									p.copied:set(false)
								end)
								if p.on_open then
									p.on_open()
								end
							end,
							Icon { name = "arrow-up-right", size = 14 },
						},
					},
				},
			}
		elseif k == "connected" then
			row = Settings.Row {
				label = function()
					return locale.s("ds.github_block.repositories", { n = #repos() })
				end,
				description = function()
					local list = repos()
					if #list == 0 then
						return locale.s("ds.github_block.no_repositories")
					end
					return if #list > 1 then locale.s("ds.github_block.and_more", { first = list[1], n = tostring(#list - 1) }) else list[1]
				end,
				truncate = true,
				lead = spacer,
				control = Button { locale.t("ds.github_block.choose"), tone = "ghost", size = "sm", on_click = p.on_choose, Icon { name = "arrow-up-right", size = 14 } },
			}
		else
			return ui.div {}
		end
		return ui.column {
			w_full = true,
			ui.div { h = 1, w_full = true, shrink = 0, bg = "$zeron.settings.rule", aria_hidden = true },
			row,
		}
	end, { w_full = true, enter = { opacity = { 0, 1 }, duration = 140 }, exit = { opacity = 0, duration = 80 }, mode = "wait" })
end

return function(p: Props): Node
	return ui.column {
		w_full = true,
		h = if p.hug then nil else BLOCK,
		shrink = 0,
		Settings.Group { ui.column {
			w_full = true,
			ui.row {
				w_full = true,
				px = "$space.4",
				py = "$space.3",
				gap = "$space.4",
				items = "center",
				ui.row {
					grow = 1,
					min_w = 0,
					gap = "$space.3",
					items = "center",
					mark(),
					ui.column {
						grow = 1,
						min_w = 0,
						gap = "$zeron.space.hair",
						ui.text { "GitHub", text_size = "$font.size.md", line_height = "$font.line.md", weight = "$font.weight.medium", color = "$text.primary" },
						status(p),
					},
				},
				action(p),
			},
			second(p),
		} },
	}
end
