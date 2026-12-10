local Icon = require("@self/icon")
local IconButton = require("@self/icon_button").IconButton
local Badge = require("@self/badge").Badge
local control = require("@self/control")
local SelectionMenu = require("@self/selection_menu")
local locale = require("@self/locale")
local Text = require("@self/text")

local M = {}

export type Option = { value: string, label: string, detail: string? }
export type Question = {
	header: string?,
	text: string,
	options: { Option },
	multi: boolean?,
	page: number?,
	pages: number?,
}
export type QuestionProps = {
	question: Question,
	chosen: State<{ [string]: boolean }>,
	on_pick: ((value: string) -> ())?,
	on_close: (() -> ())?,
	closes_on_escape: (() -> boolean)?,
}

export type Approval = {
	title: string,
	command: string?,
	cwd: string?,
	detail: string?,
}
export type ApprovalProps = { approval: Approval }

-- A panel's head: its kind, small (the words alone: no glyph
-- stands for a question or an approval, as Zeron's panel has none), with
-- its page among its pages and the × at the end.
-- (`kind` the agent's header, or a function of the locale's word.)
local function head(kind: string | () -> string, page: string?, on_close: (() -> ())?, close_hint: (() -> string)?): Node
	return ui.row {
		h = control.SCALE.sm,
		items = "center",
		gap = "$space.2",
		Text {
			function(): string
				return if type(kind) == "function" then kind() else kind
			end,
			style = "label",
			tone = "tertiary",
		},
		if page then Badge { page, size = "sm", tabular = true } else nil,
		ui.div { grow = 1 },
		if on_close
			then IconButton {
				icon = "close",
				label = locale.t("ds.composer_ask.close"),
				tooltip = if close_hint then close_hint() else locale.s("ds.composer_ask.close"),
				size = "sm",
				tone = "quiet",
				-- Its ink on the right text edge: the box hangs past it by the
				-- glyph's inset.
				mr = control.PULL.close_on_edge,
				on_click = on_close,
			}
			else nil,
	}
end

local function key(n: number): Node
	return ui.div {
		w = "$zeron.composer.option.key",
		h = "$zeron.composer.option.key",
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = "$zeron.composer.option.key_radius",
		bg = "$zeron.secondary.bg",
		Text {
			tostring(n),
			style = "label",
			tone = "secondary",
			tabular = true,
		},
	}
end

M.Question = ui.component(function(props: QuestionProps): Node
	local q = props.question
	local chosen = props.chosen
	local function picked(v: string): boolean
		return chosen:get()[v] == true
	end
	local rows: { Node } = {}
	for i, o in q.options do
		local function on(): boolean
			return picked(o.value)
		end
		table.insert(
			rows,
			ui.row {
				-- Its wash and ring hang past the text's edge: the number cap
				-- sits on the edge the title and the answer share.
				mx = control.PULL.wash_past_text,
				pl = "$space.2",
				pr = "$space.2",
				py = "$zeron.space.tight",
				gap = "$zeron.space.snug",
				items = "center",
				rounded = "$zeron.composer.option.radius",
				role = if q.multi then "checkbox" else "radio",
				checked = on,
				label = o.label,
				focusable = true,
				cursor = "pointer",
				bg = "transparent",
				-- Chosen: the accent's ring over the row's edge; never a fill.
				border = control.HAIRLINE,
				border_over = true,
				border_color = function()
					return if on() then "$zeron.composer.option.ring" else "transparent"
				end,
				hover = control.wash(),
				active = { bg = "$pressed" },
				focus = control.ring,
				on_click = function()
					if props.on_pick then
						props.on_pick(o.value)
					end
				end,
				on_key = function(e)
					if e.key == " " or e.key == "Enter" then
						if props.on_pick then
							props.on_pick(o.value)
						end
						return true
					end
					return false
				end,
				if i <= 9 then key(i) else ui.div { w = "$zeron.composer.option.key", shrink = 0 },
				ui.column {
					grow = 1,
					min_w = 0,
					gap = 0,
					Text {
						o.label,
						literal = true,
						style = "body_strong",
						wrap = true,
					},
					if o.detail
						then Text {
							o.detail,
							literal = true,
							style = "caption",
							tone = "tertiary",
							wrap = true,
						}
						else nil,
				},
				ui.div {
					w = control.ICON.sm,
					shrink = 0,
					items = "center",
					color = "$accent",
					ui.show(on, Icon { name = "check", size = "sm" }),
				},
			}
		)
	end
	local page = if q.pages and q.pages > 1 then `{q.page or 1}/{q.pages}` else nil
	return ui.column {
		hook = false,
		w_full = true,
		px = "$space.4",
		pt = "$space.2",
		gap = "$space.1",
		head(q.header or function(): string
			return locale.s("ds.composer_ask.question")
		end, page, props.on_close, if props.closes_on_escape
			then function()
				return locale.s(if (props.closes_on_escape :: () -> boolean)() then "ds.composer_ask.close_esc" else "ds.composer_ask.close")
			end
			else nil),
		ui.column {
			pb = "$space.2",
			gap = "$zeron.space.hair",
			Text {
				q.text,
				literal = true,
				style = "heading",
				wrap = true,
			},
			if q.multi
				then Text { locale.t("ds.composer_ask.multi"), style = "caption", tone = "tertiary" }
				else nil,
		},
		ui.column { w_full = true, gap = "$zeron.space.hair", role = if q.multi then "group" else "radiogroup", label = q.text, table.unpack(rows) },
	}
end)

M.Approval = ui.component(function(props: ApprovalProps): Node
	local a = props.approval
	return ui.column {
		hook = false,
		w_full = true,
		px = "$space.4",
		pt = "$space.2",
		gap = "$space.1",
		head(function(): string
			return locale.s("ds.composer_ask.approval")
		end, nil, nil, nil),
		ui.column {
			pb = "$space.2",
			gap = "$space.2",
			Text {
				a.title,
				literal = true,
				style = "heading",
				wrap = true,
			},
			if a.command
				then ui.column {
					w_full = true,
					px = "$space.3",
					py = "$space.2",
					rounded = "$zeron.composer.chip.radius",
					bg = "$zeron.code.wash",
					border = control.HAIRLINE,
					border_color = "$zeron.prose.code.edge",
					SelectionMenu { w_full = true, ui.text {
						a.command,
						literal = true,
						wrap = true,
						font = "$font.mono",
						text_size = "$zeron.prose.code.size",
						line_height = "$zeron.prose.code.line",
						color = "$text.primary",
					} },
				}
				else nil,
			ui.row {
				gap = "$space.2",
				items = "center",
				if a.cwd
					then Text { a.cwd, style = "mono_small", tone = "tertiary", literal = true, truncate = true, shrink = 1, min_w = 0 }
					else nil,
				if a.detail
					then Text { a.detail, style = "caption", tone = "secondary", wrap = true, grow = 1, min_w = 0 }
					else nil,
			},
		},
	}
end)

return M
