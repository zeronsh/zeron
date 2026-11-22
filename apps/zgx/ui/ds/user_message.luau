-- What a person sent, as Zeron's transcript shows it (transcript.rs,
-- `render_user_body`): a bubble of the soft wash at the right, no wider than
-- four fifths of the column, its text the reply's size.
--
-- A long message folds to five lines. Its foot fades out over the last line
-- and a half rather than cutting a line in two (Zeron's #1089), and "Show
-- more" under it opens it: the bubble's height eases to the whole text,
-- which is laid out all along behind the clip, so nothing rewraps as it
-- opens. Whether it folds is measured, not guessed from its length: a
-- message folds when its text, at the bubble's width, runs past five lines.
-- Until it is measured it stands folded (a short one is shorter than the
-- fold, so that changes nothing for it), so a long message never shows its
-- whole height first and then closes: the fold's height is there from the
-- first frame, and only a person's own Show more and Show less ease.
-- Opened, it stays open by its `id` (kept apart from the view): a row
-- scrolled away and back, a reload, the chat opened again.
--
-- `UserMessage { id = "…", text = "…" }`.

local control = require("@self/control")
local motion = require("@self/motion")
local Icon = require("@self/icon")
local Mark = require("@self/mark")
local Lightbox = require("@self/lightbox")
local ReplyPicture = require("@self/reply_picture")
local Markdown = require("@self/markdown")
local FadeText = require("@self/fade_text")
local locale = require("@self/locale")
local Text = require("@self/text")
local sizes = require("@self/sizes")

export type Attachment = { kind: "image" | "file" | "chat", name: string, src: string?, meta: string?, icon: string?, chat: string?, mark: string?, appshot: { app: string, title: string?, bundle: string? }? }
export type Now = { attachments: { Attachment }?, here: boolean? }
export type Props = {
	text: string,
	attachments: { Attachment }?,
	now: (() -> Now?)?,
	id: string?,
	open: ((target: string) -> ())?,
	link_menu: ((target: string) -> { Markdown.LinkEntry }?)?,
	pictures: ReplyPicture.Pictures?,
	find: any?,
}

local function attached_by_name(list: { Attachment }?): { [string]: { kind: string, icon: string? } }?
	if not list or #list == 0 then
		return nil
	end
	local out: { [string]: { kind: string, icon: string? } } = {}
	for _, a in list do
		out[a.name] = { kind = a.kind, icon = a.icon }
		if a.icon == "chat-round-line" and a.meta then
			for place in string.gmatch(a.meta, "[^,]+") do
				local p = string.match(place, "^%s*(.-)%s*$")
				if p and p ~= "" then
					out[p] = { kind = "comment", icon = a.icon }
				end
			end
		end
	end
	return out
end

local OPENED = ui.state("user_message_opened", {} :: { [string]: boolean })

local function thumb(a: Attachment, source: () -> (string, boolean), group: string, images: () -> { Lightbox.Item }, index: number, pictures: ReplyPicture.Pictures?): Node
	local broken = ui.use_state("")
	local function picture(): ReplyPicture.Picture
		local src, own = source()
		local p = if pictures and not own then pictures.resolve(src) or { state = "failed" } else { state = "ready", src = src }
		if p.state == "ready" and broken:get() == p.src then
			return { state = "failed" }
		end
		return p
	end
	if pictures then
		ui.effect(function()
			local src, own = source()
			if not own then
				pictures.fetch(src)
			end
		end)
	end
	return Lightbox.Thumb {
		group = group,
		index = index,
		items = images,
		radius = ui.theme.get("zeron.prose.thumb.radius") :: number,
		label = locale.t("ds.user_message.open_named", { name = a.name }),
		tooltip = a.name,
		w = "$zeron.prose.thumb.w",
		h = "$zeron.prose.thumb.h",
		shrink = 0,
		rounded = "$zeron.prose.thumb.radius",
		ui.overlay {
			w_full = true,
			h_full = true,
			rounded = "$zeron.prose.thumb.radius",
			overflow = "hidden",
			border = control.HAIRLINE,
			border_color = "$zeron.image_edge",
			border_over = true,
			bg = "$hover",
			ui.image {
				src = function(): string
					local p = picture()
					return if p.state == "ready" then p.src or "" else ""
				end,
				fit = "cover",
				w_full = true,
				h_full = true,
				on_error = function()
					local p = picture()
					if p.state == "ready" and p.src then
						broken:set(p.src)
					end
				end,
			},
			ui.show(
				function(): boolean
					return picture().state == "failed"
				end,
				ui.column {
					w_full = true,
					h_full = true,
					items = "center",
					justify = "center",
					color = "$text.tertiary",
					Icon { name = "gallery", size = "lg" },
				}
			),
		},
	}
end

local unnamed = 0

local function chip(a: Attachment, open: ((target: string) -> ())?): Node
	local chat = a.kind == "chat" and a.chat or nil
	local glyph = if a.kind == "chat"
		then (if a.mark then Mark { name = a.mark, size = 18, bare = true } else Icon { name = "side-chat", size = "lg" })
		else Icon { name = (a.icon or "document") :: any, size = "lg" }
	return ui.row {
		role = if chat and open then "button" else nil,
		cursor = if chat and open then "pointer" else nil,
		on_press = if chat and open
			then function()
				(open :: (string) -> ())(`zeron-chat:{chat}`)
			end
			else nil,
		h = sizes.ATTACHMENT.h,
		max_w = sizes.ATTACHMENT.max_w,
		pl = "$space.3",
		pr = "$space.4",
		gap = "$space.3",
		items = "center",
		rounded = "$zeron.prose.thumb.radius",
		bg = "$zeron.prose.bubble.bg",
		label = a.name,
		ui.row {
			w = sizes.ATTACHMENT.thumb,
			h = sizes.ATTACHMENT.thumb,
			shrink = 0,
			items = "center",
			justify = "center",
			rounded = "$radius.lg",
			bg = "$hover",
			color = "$text.secondary",
			glyph,
		},
		ui.column {
			min_w = 0,
			grow = 1,
			gap = "$zeron.space.hair",
			FadeText { a.name, style = "body_strong", literal = true, color = "$text.primary" },
			if a.meta
				then Text { a.meta, style = "footnote", tone = "tertiary", literal = true }
				else nil,
		},
	}
end

local LINES = 5
local FADE_LINES = 1.5

return ui.component(function(props: Props): Node
	local own = ui.use_state(false)
	local id = props.id
	local function is_open(): boolean
		return if id then OPENED:get()[id] == true else own:get()
	end
	local function set_open(on: boolean)
		if id then
			local now = table.clone(OPENED:peek())
			now[id] = if on then true else nil
			OPENED:set(now)
		else
			own:set(on)
		end
	end
	local body = ui.ref()
	local line = ui.theme.get("zeron.prose.line") :: number
	local folded_h = LINES * line
	local long = ui.computed(function(): boolean
		return (body.height or 0) > folded_h + 0.5
	end)
	local function folded(): boolean
		if is_open() then
			return false
		end
		return (body.height or 0) <= 0 or long:get()
	end
	local attachments: { Node } = {}
	local pictures = props.pictures
	local function source(n: number, a: Attachment): (string, boolean)
		local m = if props.now then props.now() else nil
		if not m then
			return a.src or "", false
		end
		local own = m.here == true
		local k = 0
		for _, b in m.attachments or {} do
			if b.kind == "image" and b.src and b.src ~= "" then
				k += 1
				if k == n then
					return b.src, own
				end
			end
		end
		return a.src or "", own
	end
	local function images(): { Lightbox.Item }
		local out: { Lightbox.Item } = {}
		local n = 0
		for _, a in props.attachments or {} do
			if a.kind == "image" and a.src and a.src ~= "" then
				n += 1
				local at, own = source(n, a)
				local p = if pictures and not own then pictures.resolve(at) else nil
				local src = if p and p.state == "ready" and p.src then p.src else at
				local whole = string.sub(src, 1, 1) == "/" or string.match(src, "^%a:[\\/]") ~= nil
				table.insert(out, { src = src, name = a.name, path = if whole then src else nil })
			end
		end
		return out
	end
	if not id then
		unnamed += 1
	end
	local group = `message:{id or `unnamed{unnamed}`}`
	local shown = 0
	for _, a in props.attachments or {} do
		if a.kind == "image" and a.src and a.src ~= "" then
			shown += 1
			local n = shown
			local function from(): (string, boolean)
				return source(n, a)
			end
			local shot = a.appshot
			if shot then
				table.insert(attachments, ui.column {
					w = "$zeron.prose.thumb.w",
					gap = "$zeron.space.hair",
					shrink = 0,
					label = locale.t("ds.user_message.appshot_label", { app = shot.app, title = shot.title or shot.app }),
					thumb(a, from, group, images, shown, pictures),
					Text { locale.t("ds.user_message.appshot", { app = shot.app }), style = "footnote", tone = "tertiary", literal = true, truncate = true },
					Text { shot.title or shot.app, style = "caption", tone = "secondary", literal = true, truncate = true },
				})
			else
				table.insert(attachments, thumb(a, from, group, images, shown, pictures))
			end
		else
			table.insert(attachments, chip(a, props.open))
		end
	end
	return ui.column {
		w_full = true,
		items = "end",
		gap = "$space.2",
		role = "article",
		label = locale.t("ds.user_message.you"),
		if #attachments > 0
			then ui.row { selectable = false, max_w = "80%", flex_wrap = true, justify = "end", gap = "$space.2", attachments }
			else nil,
		if props.text == "" then nil else ui.column {
			min_w = 0,
			max_w = "80%",
			px = "$space.4",
			py = "$zeron.space.snug",
			rounded = "$zeron.prose.bubble.radius",
			bg = "$zeron.prose.bubble.bg",
			ui.column {
				w_full = true,
				overflow = "hidden",
				max_h = function(): number
					return if folded() then folded_h else 1e6
				end,
				layout = "height",
				layout_clip = true,
				layout_duration = motion.d("slow"),
				layout_ease = "outQuart",
				fade = function()
					return { 0, if folded() and long:get() then line * FADE_LINES else 0 }
				end,
				ui.column {
					ref = body,
					w_full = true,
					shrink = 0,
					Markdown { text = props.text, breaks = true, open = props.open, link_menu = props.link_menu, find = props.find, attached = attached_by_name(props.attachments) },
				},
			},
			ui.show(
				long,
				ui.button {
					label = function()
						return if is_open() then locale.s("ds.user_message.collapse") else locale.s("ds.user_message.expand")
					end,
					expanded = is_open,
					self = "start",
					p = 0,
					bg = "transparent",
					active = { bg = "transparent" },
					mt = "$space.2",
					gap = "$space.1",
					items = "center",
					cursor = "pointer",
					selectable = false,
					text_size = "$font.size.md",
					line_height = "$font.line.md",
					color = "$text.secondary",
					hover = { color = "$text.primary", bg = "transparent" },
					rounded = "$radius.sm",
					focus = control.ring_clear,
					on_click = function()
						set_open(not is_open())
					end,
					ui.text(function()
						return if is_open() then locale.s("ds.user_message.show_less") else locale.s("ds.user_message.show_more")
					end),
					Icon {
						name = function()
							return if is_open() then "alt-arrow-up" else "alt-arrow-down"
						end,
						size = "xs",
					},
				}
			),
		},
	}
end)
