local Button = require("@self/button")
local control = require("@self/control")
local IconButton = require("@self/icon_button").IconButton
local Markdown = require("@self/markdown")
local comment = require("@self/comment")
local locale = require("@self/locale")
local Text = require("@self/text")

local M = {}

export type Inset = number | () -> number
export type Frame = { y: number?, height: number? }
export type Reveal = { offset: State<number>, frame: (() -> (Frame | Element)?) | Element }
export type Props = {
	inset: Inset?,
	joined: boolean?,
	reveal: Reveal?,
	[number]: Child,
}

local ROOM = 16

function M.reveal(el: Element, where: Reveal)
	local f = where.frame
	local frame = if type(f) == "function" then f() else f
	if not frame then
		return
	end
	local by, bh, sy, sh = el.y, el.height, frame.y, frame.height
	if not (by and bh and sy and sh) then
		return
	end
	local below = (by + bh + ROOM) - (sy + sh)
	local above = sy - (by - ROOM)
	local was = where.offset:peek()
	if below > 0 then
		where.offset:set(was + below)
	elseif above > 0 then
		where.offset:set(math.max(0, was - above))
	end
end

M.SLOT = 24

function M.Add(props: { on_click: () -> (), label: string?, [any]: any }): Node
	local p = table.clone(props) :: any
	p.icon = "plus"
	p.label = props.label or locale.s("ds.inline_block.add_comment")
	p.size = "sm"
	p.tone = "quiet"
	return IconButton(p)
end

function M.InlineBlock(props: Props): Node
	local inset = props.inset
	local inner: ContainerProps = {
		w_full = true,
		gap = "$space.2",
		pt = "$space.3",
		pb = "$space.3",
		pr = "$space.4",
		pl = if type(inset) == "function"
			then function(): any
				return ui.raw(inset(), "where the code's text starts, past its gutter")
			end
			else ui.raw(inset or 16, "where the code's text starts, past its gutter"),
		min_w = 0,
	}
	for _, child in ipairs(props) do
		table.insert(inner, child)
	end
	local reveal = props.reveal
	return ui.column {
		w_full = true,
		border_sides = { if props.joined then 0 else 1, 0, 1, 0 },
		border_color = "$border.subtle",
		on_resize = if reveal
			then function(_size, el)
				for _, wait in { 120, 360 } do
					ui.after(wait, function()
						M.reveal(el, reveal)
					end)
				end
			end
			else nil,
		ui.column(inner),
	}
end

export type ComposerProps = Merge<Props, {
	location: string?,
	value: State<string>,
	placeholder: string?,
	submit: string?,
	on_submit: ((text: string) -> ())?,
	on_cancel: (() -> ())?,
}>

function M.Composer(props: ComposerProps): Node
	return M.InlineBlock {
		inset = props.inset,
		joined = props.joined,
		reveal = props.reveal,
		if props.location then ui.row { w_full = true, min_w = 0, comment.Location(props.location) } else nil,
		comment.ReplyComposer {
			value = props.value,
			open = true,
			name = locale.t("ds.inline_block.comment"),
			placeholder = props.placeholder or locale.t("ds.inline_block.placeholder"),
			submit = props.submit,
			on_submit = props.on_submit,
			on_cancel = props.on_cancel,
		},
	}
end

export type ThreadProps = Merge<Props, comment.ThreadProps>

function M.Thread(props: ThreadProps): Node
	return M.InlineBlock {
		inset = props.inset,
		joined = props.joined,
		comment.Thread {
			comments = props.comments,
			location = props.location,
			resolved = props.resolved,
			draft = props.draft,
			me = props.me,
			on_reply = props.on_reply,
			on_resolve = props.on_resolve,
		},
	}
end

export type Action = { label: string, on_click: () -> (), primary: boolean? }
export type NoteProps = Merge<Props, {
	from: string,
	body: string,
	actions: { Action }?,
}>

function M.Note(props: NoteProps): Node
	local first = (props.actions or {})[1]
	local actions: ContainerProps = {
		gap = "$space.2",
		items = "center",
		mt = "$space.1",
		ml = if first and not first.primary then control.PULL.small_button_on_text else nil,
	}
	for _, a in props.actions or {} do
		table.insert(actions, Button {
			a.label,
			size = "sm",
			tone = if a.primary then "primary" else "ghost",
			on_click = a.on_click,
		})
	end
	return M.InlineBlock {
		inset = props.inset,
		joined = props.joined,
		-- A comment's name and words, its size and ink.
		Text { props.from, style = "body_strong", literal = true },
		ui.column {
			w_full = true,
			theme = { zeron = { prose = { size = "{zeron.prose.small.size}", line = "{zeron.prose.small.line}" } } },
			Markdown { text = props.body },
		},
		if props.actions and #props.actions > 0 then ui.row(actions) else nil,
	}
end

return M
