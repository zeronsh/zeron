local Button = require("@self/button")
local material = require("@self/material")
local control = require("@self/control")
local IconButton = require("@self/icon_button").IconButton
local Icon = require("@self/icon")
local toolbar = require("@self/toolbar")
local TextArea = require("@self/text_area")
local people = require("@self/people")
local SelectionMenu = require("@self/selection_menu")
local locale = require("@self/locale")
local Text = require("@self/text")
local Kbd = require("@self/kbd")
local motion = require("@self/motion")

-- The words either side of the key in "⌘↵ to send" (1 before, 2 after).
local function send_words(side: number): string
	local parts = string.split(locale.s("ds.comment.send_hint", { key = "\0" }), "\0")
	return (string.gsub(parts[side] or "", "^%s*(.-)%s*$", "%1"))
end

-- A location's chip.
local LOCATION_H = 22

local M = {}

export type Comment = {
	author: people.Who,
	at: number?,
	body: string,
	badge: Node?,
	mine: boolean?,
	edited: boolean?,
	actions: { Action | Node }?,
	content: Node?,
}

export type Action = {
	icon: Icon.Name,
	label: string | Message,
	on_click: (() -> ())?,
	danger: boolean?,
	role: string?,
	id: string?,
}

function M.Actions(list: { Action | Node }, focused: ((inside: boolean) -> ())?, box: { [string]: any }?): Node
	local buttons: { Node } = {}
	for _, a in list do
		if type(a) == "table" and rawget(a :: any, "icon") ~= nil then
			local act = a :: Action
			table.insert(buttons, IconButton {
				id = act.id,
				icon = act.icon,
				label = act.label :: any,
				role = act.role,
				size = "md",
				tone = if act.danger then "danger" else "quiet",
				tooltip_side = "bottom",
				on_click = act.on_click,
				on_focus = if focused then function()
					focused(true)
				end else nil,
				on_blur = if focused then function()
					focused(false)
				end else nil,
			})
		else
			table.insert(buttons, a :: Node)
		end
	end
	local place: { [any]: any } = {
		class = "comment-actions",
		rounded = "$zeron.icon_button.radius",
		bg = "$zeron.secondary.bg",
	}
	for k, v in box or {} do
		place[k] = v
	end
	return toolbar.Toolbar {
		label = locale.t("ds.comment.actions"),
		gap = 0,
		box = place,
		table.unpack(buttons),
	}
end

M.CommentCard = ui.component(function(props: Comment & { on_edit: (() -> ())?, on_delete: (() -> ())?, compact: boolean? }): Node
	local over = ui.use_state(false)
	local focus = ui.use_state(false)
	local size = if props.compact then 20 else 24
	local actions: { Action | Node } = {}
	if props.actions then
		actions = props.actions
	else
		if props.mine then
			table.insert(actions, { icon = "pen", label = locale.t("common.edit"), on_click = props.on_edit } :: Action)
			table.insert(actions, { icon = "trash-bin-minimalistic", label = locale.t("common.delete"), danger = true, on_click = props.on_delete } :: Action)
		end
		table.insert(actions, { icon = "more-horizontal", label = locale.t("common.more") } :: Action)
	end
	local function shown(): boolean
		return over:get() or focus:get()
	end
	return ui.row {
		role = "article",
		label = `{props.author.name}: {props.body}`,
		w_full = true,
		relative = true,
		gap = "$space.3",
		items = "start",
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		people.face(props.author, size),
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$space.1",
			ui.row {
				w_full = true,
				min_h = size,
				flex_wrap = true,
				gap = "$space.2",
				items = "center",
				people.name(props.author, "$font.size.md"),
				if props.at then people.Timestamp { at = props.at } else nil,
				if props.edited then Text { "· edited", style = "caption", tone = "tertiary", shrink = 0 } else nil,
				props.badge,
			},
			props.content or SelectionMenu { w_full = true, Text {
				props.body,
				literal = true,
				style = "paragraph",
				wrap = true,
			} },
		},
		if #actions > 0
			then M.Actions(actions, function(inside: boolean)
				focus:set(inside)
			end, {
				absolute = true,
				top = 0,
				right = 0,
				opacity = ui.tween(ui.computed(function(): number
					return if shown() then 1 else 0
				end), motion.step("fast")),
			})
			else nil,
	}
end)

export type ComposerProps = {
	value: State<string>,
	placeholder: string?,
	name: string?,
	me: people.Who?,
	submit: string?,
	on_submit: ((text: string) -> ())?,
	on_cancel: (() -> ())?,
	open: boolean?,
	secondary: { label: string, on_click: () -> () }?,
}

M.ReplyComposer = ui.component(function(props: ComposerProps): Node
	local open = ui.use_state(props.open == true or props.value:peek() ~= "")
	local value = props.value
	local function send()
		local text = value:peek()
		if string.match(text, "%S") == nil then
			return
		end
		if props.on_submit then
			props.on_submit(text)
		end
		value:set("")
		open:set(false)
	end
	local function cancel()
		value:set("")
		open:set(false)
		if props.on_cancel then
			props.on_cancel()
		end
	end
	return ui.row {
		w_full = true,
		gap = "$space.3",
		items = "start",
		if props.me then ui.div { pt = "$space.1", people.face(props.me, 24) } else nil,
		ui.show(
			function()
				return open:get()
			end,
			ui.column {
				grow = 1,
				min_w = 0,
				gap = "$space.2",
				TextArea {
					value = value,
					placeholder = props.placeholder or locale.t("ds.comment.reply_placeholder"),
					name = props.name or locale.t("ds.comment.reply"),
					rows = 3,
					max_rows = 12,
					w_full = true,
					autofocus = true,
					on_submit = function()
						send()
					end,
					on_key = function(e)
						if e.key == "Escape" then
							cancel()
							return true
						end
						return false
					end,
				},
				ui.row {
					gap = "$space.2",
					items = "center",
					-- ("⌘↵ to send", the key where the locale's sentence has it.)
					ui.row {
						grow = 1,
						min_w = 0,
						gap = "$space.1",
						items = "center",
						ui.show(function(): boolean
							return send_words(1) ~= ""
						end, Text { function(): string
							return send_words(1)
						end, style = "footnote", tone = "tertiary" }),
						Kbd { keys = "cmd+enter", tone = "quiet" },
						ui.show(function(): boolean
							return send_words(2) ~= ""
						end, Text { function(): string
							return send_words(2)
						end, style = "footnote", tone = "tertiary" }),
					},
					Button { locale.t("common.cancel"), tone = "ghost", size = "sm", on_click = cancel },
					if props.secondary then Button { props.secondary.label, tone = "secondary", size = "sm", on_click = props.secondary.on_click } else nil,
					Button {
						props.submit or locale.t("ds.comment.comment"),
						size = "sm",
						disabled = function()
							return string.match(value:get(), "%S") == nil
						end,
						on_click = send,
					},
				},
			},
			ui.row {
				grow = 1,
				h = control.SCALE.md,
				px = "$zeron.space.snug",
				gap = "$space.2",
				items = "center",
				rounded = "$radius.lg",
				border = control.HAIRLINE,
				bg = material.pick("$zeron.field.glass", "$zeron.field.bg"),
				border_color = "$zeron.field.edge",
				role = "button",
				label = props.placeholder or locale.t("ds.comment.reply"),
				focusable = true,
				cursor = "text",
				hover = { border_color = "$zeron.field.edge_hover" },
				focus = control.ring_over,
				on_click = function()
					open:set(true)
				end,
				Text { props.placeholder or locale.t("ds.comment.reply_placeholder"), style = "body", color = "$zeron.field.placeholder" },
			}
		),
	}
end)

function M.Location(text: string): Node
	local clip, words = ui.ref(), ui.ref()
	local function over(): boolean
		return (words.width or 0) > (clip.width or 0) + 0.5
	end
	return ui.row {
		h = LOCATION_H,
		px = "$space.2",
		gap = "$space.1",
		min_w = 0,
		items = "center",
		rounded = "$radius.md",
		bg = "$zeron.secondary.bg",
		color = "$text.secondary",
		ui.div { y = control.NUDGE, shrink = 0, Icon { name = "document", size = "xs" } },
		ui.row {
			ref = clip,
			min_w = 0,
			overflow = "hidden",
			items = "center",
			justify = function(): Justify
				return if over() then "end" else "start"
			end,
			fade_x = function()
				return { if over() then 16 else 0, 0 }
			end,
			Text { text, style = "mono_small", tone = "inherit", ref = words, literal = true, shrink = 0 },
		},
	}
end

export type ThreadProps = {
	comments: { Comment },
	location: string?,
	resolved: (State<boolean>)?,
	draft: State<string>,
	me: people.Who?,
	on_reply: ((text: string) -> ())?,
	on_resolve: ((resolve: boolean) -> ())?,
	card: boolean?,
}

function M.Thread(props: ThreadProps): Node
	local items: { Node } = {}
	for _, c in props.comments do
		table.insert(items, M.CommentCard(c :: any))
	end
	local head: Node? = nil
	if props.location or props.resolved then
		local resolved = props.resolved
		head = ui.row {
			gap = "$space.2",
			items = "center",
			if props.location then M.Location(props.location) else nil,
			ui.div { grow = 1 },
			if resolved
				then Button {
					tone = "ghost",
					size = "sm",
					-- Its label on the thread's edge, its wash past it.
					mr = control.PULL.small_button_on_text,
					on_click = function()
						if props.on_resolve then
							props.on_resolve(not resolved:peek())
						else
							resolved:toggle()
						end
					end,
					ui.div {
						y = control.NUDGE,
						Icon {
							name = function()
								return if resolved:get() then "check-circle" else "check"
							end,
							size = "sm",
						},
					},
					function()
						return if resolved:get() then locale.s("ds.comment.resolved") else locale.s("ds.comment.resolve")
					end,
				}
				else nil,
		}
	end
	return ui.column {
		w_full = true,
		gap = "$space.4",
		p = if props.card then "$space.4" else nil,
		rounded = if props.card then "$radius.xl" else nil,
		bg = if props.card then material.pick("$zeron.settings.comment", "$zeron.settings.card") else nil,
		border = if props.card then 1 else nil,
		border_color = if props.card then "$zeron.settings.edge" else nil,
		head,
		ui.column { gap = "$space.4", table.unpack(items) },
		M.ReplyComposer { value = props.draft, me = props.me, on_submit = props.on_reply },
	}
end

return M
