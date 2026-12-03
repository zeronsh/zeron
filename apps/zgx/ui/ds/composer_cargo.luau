local Icon = require("@self/icon")
local HoverCard = require("@self/hover_card")
local Mark = require("@self/mark")
local FileIcon = require("@self/file_icons")
local FadeText = require("@self/fade_text")
local control = require("@self/control")
local locale = require("@self/locale")

local M = {}

export type Kind = "image" | "file" | "text" | "annotation" | "comment" | "appshot"
export type Item = {
	id: string,
	kind: Kind,
	name: string,
	src: string?,
	meta: string?,
	progress: number?,
	failed: string?,
	element: string?,
	page: string?,
	box: { number }?,
	html: string?,
	quote: string?,
	icon: string?,
	appshot: any?,
	bytes: number?,
	index: number?,
	note: string?,
	code: boolean?,
}
export type Props = {
	items: State<{ Item }>,
	on_remove: ((id: string) -> ())?,
	on_retry: ((id: string) -> ())?,
	on_open: ((id: string) -> ())?,
	source: ((item: Item) -> { [string]: any }?)?,
	drag_item: ((item: Item) -> any?)?,
	drag_preview: ((payload: any) -> Node)?,
}

local FOLD_PAST, FOLD_TO = 8, 6
local SLOT, RING = 18, 18
local APPSHOT_W, APPSHOT_H = 36, 26
local CROSS, CROSS_OUT = 18, 5
local SWAP: TweenOptions = { duration = 140 }

M.hovered = ui.state("composer_cargo_hovered", nil :: string?)

local function over(item: Item, inside: boolean)
	if inside then
		M.hovered:set(item.id)
	elseif M.hovered:peek() == item.id then
		M.hovered:set(nil)
	end
end

local function n(token: string, fallback: number): number
	local v = ui.theme.get(token)
	return if type(v) == "number" then v else fallback
end

local HOLLOW = ui.layer_shader([[
fn layer(input:LayerInput)->vec4<f32> {
 let c=vec2(input.size.x-input.params[0].x,input.params[0].y);
 let d=distance(input.p,c);
 let cut=(1.-smoothstep(-.5,.5,d-input.params[0].z))*clamp(input.params[0].w,0.,1.);
 return vec4(input.color.rgb,input.color.a*(1.-cut));
}
]])

local function hollow(lit: () -> boolean): { [string]: any }
	local box = ui.ref()
	local width = n("zeron.composer.chip.hollow", 2)
	ui.effect(function()
		local on = lit()
		local el = box:peek()
		if el then
			anime.animate(el, { layerParam3 = if on then 1 else 0, duration = SWAP.duration })
		end
	end)
	return {
		ref = box,
		layer_shader = HOLLOW,
		layer_params = { { CROSS / 2 - CROSS_OUT, CROSS / 2 - CROSS_OUT, CROSS / 2 + width, 0 } },
	}
end

local function ring(f: () -> number, ink: string, faint: string): Node
	return ui.canvas {
		w = RING,
		h = RING,
		shrink = 0,
		draw = function(c, w, h)
			local r = w / 2 - 2
			c:stroke(ui.path():arc(w / 2, h / 2, r, 0, 360), faint, 2)
			local v = math.clamp(f(), 0, 1)
			if v > 0 then
				c:stroke(ui.path():arc(w / 2, h / 2, r, -90, 360 * v), ink, 2, { cap = "round" })
			end
		end,
	}
end

local function cross(item: Item, lit: () -> boolean, on_remove: (id: string) -> (), on_lit: (boolean) -> (), name: (() -> string)?): Node
	local function named(): string
		return locale.s("ds.composer_cargo.remove", { name = if name then name() else item.name })
	end
	return ui.button {
		absolute = true,
		top = -CROSS_OUT,
		right = -CROSS_OUT,
		w = CROSS,
		h = CROSS,
		p = 0,
		justify = "center",
		items = "center",
		rounded = "$radius.full",
		bg = "$zeron.composer.chip.cross",
		color = "$text.secondary",
		cursor = "pointer",
		hover = { bg = "$zeron.composer.chip.cross", color = "$text.primary" },
		active = { bg = "$zeron.composer.chip.cross", color = "$text.primary" },
		focus = control.ring,
		label = named,
		tooltip = named(),
		opacity = ui.tween(ui.computed(function(): number
			return if lit() then 1 else 0
		end), SWAP),
		on_focus = function()
			on_lit(true)
		end,
		on_blur = function()
			on_lit(false)
		end,
		on_click = function()
			on_remove(item.id)
		end,
		Icon { name = "close", size = 10 },
	}
end

local function scrim(...: Node): Node
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		items = "center",
		justify = "center",
		bg = "$zeron.composer.chip.scrim",
		color = "$zeron.composer.chip.scrim_ink",
		pointer_events = "none",
		...,
	}
end

local function image_chip(item: Item, row: State<Item>, props: Props): Node
	local hovered = ui.use_state(false)
	local focused = ui.use_state(false)
	local removing = false
	local function lit(): boolean
		return hovered:get() or focused:get()
	end
	local h = n("zeron.composer.chip.h", 40)
	local w = n("zeron.composer.chip.thumb", 56)
	local function uploading(): boolean
		local p = row:get().progress
		return p ~= nil and p < 1 and row:get().failed == nil
	end
	local function failed(): boolean
		return row:get().failed ~= nil
	end
	local remove = props.on_remove
	local on_remove = if remove
		then function(id: string)
			removing = true
			over(item, false)
			remove(id)
		end
		else nil
	local cut = hollow(lit)
	local lifted = if props.source then props.source(item) else nil
	return ui.overlay {
		w = w,
		h = h,
		shrink = 0,
		relative = true,
		rounded = "$zeron.composer.chip.radius",
		label = item.name,
		focusable = props.on_open ~= nil,
		focus = control.ring,
		on_mount = if lifted then lifted.on_mount else nil,
		on_visible = if lifted then lifted.on_visible else nil,
		opacity = if lifted then lifted.opacity else nil,
		tooltip = if item.meta then `{item.name} · {item.meta}` else item.name,
		cursor = if props.on_open then "pointer" else nil,
		on_click = if props.on_open
			then function()
				(props.on_open :: (string) -> ())(item.id)
			end
			else nil,
		on_drag = if props.drag_item
			then function()
				return (props.drag_item :: (Item) -> any?)(row:peek())
			end
			else nil,
		drag_preview = props.drag_preview,
		drag_preview_anchor = if props.drag_preview then { 0.5, 0.5 } else nil,
		drag_preview_offset = if props.drag_preview then { 0, -4 } else nil,
		on_hover = function(inside: boolean)
			if removing then
				return
			end
			hovered:set(inside)
			over(item, inside)
		end,
		ui.overlay {
			ref = cut.ref,
			layer_shader = cut.layer_shader,
			layer_params = cut.layer_params,
			w_full = true,
			h_full = true,
			rounded = "$zeron.composer.chip.radius",
			overflow = "hidden",
			border = 1,
			border_color = "$zeron.composer.chip.edge",
			border_over = true,
			ui.image {
				src = item.src,
				fit = "cover",
				w_full = true,
				h_full = true,
				fallback = scrim(ui.div { color = "$text.tertiary", Icon { name = "gallery", size = 16 } }),
			},
			ui.show(uploading, scrim(ring(function(): number
				return row:get().progress or 0
			end, "$zeron.composer.chip.scrim_ink", "#ffffff4d"))),
			ui.show(failed, scrim(ui.div { color = "$zeron.tone.danger.ink", Icon { name = "danger-triangle", size = 16 } })),
		},
		if on_remove
			then cross(item, lit, on_remove, function(on: boolean)
				if removing then
					return
				end
				focused:set(on)
			end)
			else nil,
	}
end

local CARD_LINES = 4
local CARD_W = 360

local function pick_card(a: any): Node?
	if type(a) ~= "table" or type(a.element) ~= "string" then
		return nil
	end
	local cut = string.find(a.element, "[#.]")
	local tag = if cut then string.sub(a.element, 1, cut - 1) else a.element
	local rest = if cut then string.sub(a.element, cut) else ""
	local rect = if type(a.rect) == "table" then a.rect else {}
	local w, hgt = math.floor((rect[3] or 0) + 0.5), math.floor((rect[4] or 0) + 0.5)
	local lines: { string } = {}
	local more = false
	for line in string.gmatch(if type(a.html) == "string" then a.html else "", "[^\n]+") do
		if string.find(line, "%S") then
			if #lines >= CARD_LINES then
				more = true
				break
			end
			table.insert(lines, line)
		end
	end
	if more then
		table.insert(lines, "…")
	end
	local code: { any } = {}
	for _, line in lines do
		table.insert(code, FadeText { line, literal = true, w_full = true, font = "$font.mono", text_size = "$font.size.xs", line_height = "$font.line.xs", color = "$text.secondary" })
	end
	return HoverCard.Card {
		w = CARD_W,
		p = 0,
		gap = 0,
		ui.row {
			w_full = true,
			h = 30,
			px = "$space.3",
			gap = "$space.2",
			items = "center",
			ui.row {
				grow = 1,
				min_w = 0,
				items = "center",
				ui.text { tag, literal = true, shrink = 0, text_size = "$font.size.sm", weight = "$font.weight.semibold", color = "$text.primary" },
				FadeText { rest, literal = true, grow = 1, text_size = "$font.size.sm", color = "$text.tertiary" },
			},
			if w > 0 or hgt > 0
				then ui.text { `{w} × {hgt}`, literal = true, shrink = 0, tabular = true, text_size = "$font.size.sm", color = "$text.tertiary" }
				else nil,
		},
		if #code > 0
			then ui.column {
				w_full = true,
				px = "$space.3",
				py = "$space.2",
				border_sides = { 1, 0, 0, 0 },
				border_color = "$border.subtle",
				table.unpack(code),
			}
			else nil,
	}
end

local function comment_card(c: any): Node?
	if type(c) ~= "table" or (type(c.snippet) ~= "string" and type(c.plugin) ~= "string") then
		return nil
	end
	local code: { any } = {}
	for line in string.gmatch(if type(c.snippet) == "string" then c.snippet .. "\n" else "", "([^\n]*)\n") do
		table.insert(code, FadeText { line, literal = true, w_full = true, font = "$font.mono", text_size = "$font.size.xs", line_height = "$font.line.xs", color = "$text.secondary" })
	end
	return HoverCard.Card {
		w = CARD_W,
		p = 0,
		gap = 0,
		ui.column {
			w_full = true,
			px = "$space.3",
			py = "$space.2",
			gap = "$zeron.space.hair",
			if type(c.plugin) == "string"
				then ui.text { locale.t("ds.composer_cargo.comment_from", { plugin = c.plugin }), text_size = "$font.size.xs", color = "$text.tertiary" }
				else nil,
			ui.text { c.name or "", literal = true, text_size = "$font.size.sm", weight = "$font.weight.semibold", color = "$text.primary" },
			if type(c.body) == "string" and c.body ~= ""
				then ui.text { c.body, literal = true, wrap = true, text_size = "$font.size.sm", color = "$text.primary" }
				else nil,
		},
		if #code > 0
			then ui.column {
				w_full = true,
				px = "$space.3",
				py = "$space.2",
				border_sides = { 1, 0, 0, 0 },
				border_color = "$border.subtle",
				table.unpack(code),
			}
			else nil,
	}
end

local function page_of(url: any): string?
	if type(url) ~= "string" or url == "" then
		return nil
	end
	local s = string.gsub(url, "^%a[%w+.-]*://", "")
	s = string.gsub(s, "^www%.", "")
	if string.sub(s, -1) == "/" and not string.find(string.sub(s, 1, -2), "/", 1, true) then
		s = string.sub(s, 1, -2)
	end
	return s
end

local function row_chip(item: Item, row: State<Item>, props: Props): Node
	local hovered = ui.use_state(false)
	local focused = ui.use_state(false)
	local removing = false
	local function lit(): boolean
		return hovered:get() or focused:get()
	end
	local h = n("zeron.composer.chip.h", 40)
	local glyph_size = n("zeron.composer.chip.glyph", 18)
	local function uploading(): boolean
		local p = row:get().progress
		return p ~= nil and p < 1 and row:get().failed == nil
	end
	local function failed(): boolean
		return row:get().failed ~= nil
	end
	local glyph: Node
	if item.kind == "file" then
		glyph = FileIcon { name = item.name, size = glyph_size }
	elseif item.kind == "annotation" then
		glyph = Icon { name = "cursor", size = glyph_size - 2 }
	elseif item.kind == "comment" then
		glyph = Icon { name = "chat-round-line", size = glyph_size - 2 }
	elseif item.kind == "appshot" then
		glyph = ui.overlay {
			w = APPSHOT_W,
			h = APPSHOT_H,
			relative = true,
			ui.overlay {
				w_full = true,
				h_full = true,
				rounded = ui.raw(control.nest("$zeron.composer.chip.radius", (n("zeron.composer.chip.h", 40) - APPSHOT_H) / 2), "concentric with the chip: its corner less the picture's inset"),
				overflow = "hidden",
				border = 1,
				border_color = "$zeron.composer.chip.edge",
				border_over = true,
				bg = "$hover",
				ui.image { src = item.src, fit = "cover", w_full = true, h_full = true },
			},
			if item.icon
				then ui.image { src = item.icon, absolute = true, right = -4, bottom = -4, w = 14, h = 14, fit = "contain", aria_hidden = true }
				else nil,
		}
	elseif item.kind == "chat" then
		glyph = if item.mark then Mark { name = item.mark, size = glyph_size - 2, bare = true } else Icon { name = "side-chat", size = glyph_size - 2 }
	elseif item.kind == "ref" then
		-- Something in the Control room referenced: its kind's glyph, as
		-- the chip carries it (screens/chat/shared `mention_ref`).
		glyph = Icon { name = (item :: any).icon or "tag", size = glyph_size - 2 }
	else
		glyph = Icon { name = "wrap-text", size = glyph_size - 2 }
	end
	local remove = props.on_remove
	local on_remove = if remove
		then function(id: string)
			removing = true
			over(item, false)
			remove(id)
		end
		else nil
	local pick = item.kind == "annotation" and item.element ~= nil
	local opens = props.on_open ~= nil and not pick
	local slot = ui.div {
		w = if item.kind == "appshot" then APPSHOT_W else SLOT,
		h = if item.kind == "appshot" then APPSHOT_H else SLOT,
		shrink = 0,
		items = "center",
		justify = "center",
		color = "$text.secondary",
		ui.show(uploading, ring(function(): number
			return row:get().progress or 0
		end, "$text.primary", "$border.strong"), ui.show(failed, ui.div { color = "$zeron.tone.danger.ink", Icon { name = "danger-triangle", size = 16 } }, glyph)),
	}
	local function meta(): string
		local now = row:get()
		if pick then
			return if now.note and now.note ~= "" then now.note else (now.name or "")
		end
		if now.failed then
			return now.failed
		end
		if now.progress and now.progress < 1 then
			return locale.s("ds.composer_cargo.uploading", { n = math.floor(now.progress * 100 + 0.5) })
		end
		return now.meta or ""
	end
	local card: Node? = if pick then pick_card(item.annotation) elseif item.kind == "comment" then comment_card(item) else nil
	local function title(): string
		local now = row:get()
		if pick then
			return page_of(now.annotation and now.annotation.url) or now.page or now.name or ""
		end
		return now.name
	end
	local cut = hollow(lit)
	return ui.row {
		max_w = n("zeron.composer.chip.max", 214),
		shrink = 0,
		relative = true,
		label = function(): string
			if pick then
				return locale.s("ds.composer_cargo.annotation", { n = row:get().index or 0, note = `{title()}: {meta()}` })
			end
			return row:get().name
		end,
		on_hover = function(inside: boolean)
			if removing then
				return
			end
			hovered:set(inside)
			over(item, inside)
		end,
		ui.row {
			ref = cut.ref,
			layer_shader = cut.layer_shader,
			layer_params = cut.layer_params,
			h = h,
			min_w = 0,
			max_w = n("zeron.composer.chip.max", 214),
			pl = "$zeron.space.snug",
			pr = "$space.2",
			gap = "$space.2",
			items = "center",
			rounded = "$zeron.composer.chip.radius",
			bg = "$zeron.composer.chip.bg",
			tooltip = card,
			tooltip_placement = if card then { side = "top", align = "start", offset = 8 } else nil,
			cursor = if opens then "pointer" else nil,
			on_click = if opens
				then function()
					(props.on_open :: (string) -> ())(item.id)
				end
				else nil,
			on_drag = if props.drag_item
				then function()
					return (props.drag_item :: (Item) -> any?)(row:peek())
				end
				else nil,
			drag_preview = props.drag_preview,
			drag_preview_anchor = if props.drag_preview then { 0.5, 0.5 } else nil,
			drag_preview_offset = if props.drag_preview then { 0, -4 } else nil,
			slot,
			ui.column {
				min_w = 0,
				grow = 1,
				gap = 0,
				ui.row {
					w_full = true,
					min_w = 0,
					gap = "$space.1",
					items = "center",
					if pick
						then ui.text {
							function(): string
								return tostring(row:get().index or 0)
							end,
							literal = true,
							shrink = 0,
							tabular = true,
							text_size = "$font.size.md",
							line_height = "$font.line.md",
							weight = "$font.weight.semibold",
							color = "$zeron.tone.accent.ink",
						}
						else nil,
					FadeText {
						title,
						grow = 1,
						literal = true,
						text_size = "$font.size.md",
						line_height = "$font.line.md",
						weight = "$font.weight.medium",
						color = "$text.primary",
					},
				},
				ui.show(
					function(): boolean
						return meta() ~= ""
					end,
					FadeText {
						meta,
						literal = true,
						text_size = "$font.size.xs",
						line_height = "$font.line.xs",
						color = function()
							return if failed() then "$zeron.tone.danger.ink" else "$text.tertiary"
						end,
					}
				),
			},
			ui.show(
				failed,
				ui.button {
					label = locale.t("ds.composer_cargo.retry_named", { name = item.name }),
					h = 24,
					px = "$space.2",
					shrink = 0,
					rounded = ui.raw(control.nest("$zeron.composer.chip.radius", "$space.2"), "concentric with the chip: its corner less the button's inset"),
					bg = "#00000000",
					color = "$text.primary",
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
					cursor = "pointer",
					hover = { bg = "$hover" },
					active = { bg = "$pressed" },
					focus = control.ring,
					on_click = function()
						if props.on_retry then
							props.on_retry(item.id)
						end
					end,
					locale.t("ds.composer_cargo.retry"),
				}
			),
		},
		if on_remove
			then cross(item, lit, on_remove, function(on: boolean)
				if removing then
					return
				end
				focused:set(on)
			end, function(): string
				return row:get().name
			end)
			else nil,
	}
end

function M.Chip(item: Item, row: State<Item>, props: Props): Node
	if item.kind == "image" then
		return image_chip(item, row, props)
	end
	return row_chip(item, row, props)
end

M.Strip = ui.component(function(props: Props): Node
	local all = props.items
	local opened = ui.use_state(false)
	local FOLD = "\0fold"
	local function folds(): boolean
		return #all:get() > FOLD_PAST
	end
	local shown = ui.computed(function(): { Item }
		local list = all:get()
		if not folds() then
			return list
		end
		local out: { Item } = {}
		for i, it in list do
			if opened:get() or i <= FOLD_TO then
				table.insert(out, it)
			end
		end
		local fold: Item = { id = FOLD, kind = "text", name = FOLD }
		table.insert(out, fold)
		return out
	end)
	local function hidden(): number
		return math.max(0, #all:get() - FOLD_TO)
	end
	ui.effect(function()
		if not folds() then
			opened:set(false)
		end
	end)
	local h = n("zeron.composer.chip.h", 40)
	local function follow(item: Item): State<Item>
		return ui.computed(function(): Item
			for _, it in all:get() do
				if it.id == item.id then
					return it
				end
			end
			return item
		end)
	end
	return ui.row {
		w_full = true,
		flex_wrap = true,
		items = "center",
		gap = "$zeron.composer.chip.gap",
		px = "$zeron.composer.chip.inset",
		pt = "$zeron.composer.chip.top",
		ui.each(shown, function(item: Item): Node
			if item.id == FOLD then
				return ui.button {
					label = function()
						return if opened:get()
							then locale.s("ds.composer_cargo.show_fewer")
							else locale.s("ds.composer_cargo.show_more", { n = hidden() })
					end,
					expanded = opened,
					h = h,
					px = "$space.2",
					shrink = 0,
					rounded = "$zeron.composer.chip.radius",
					bg = "#00000000",
					color = "$text.tertiary",
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
					cursor = "pointer",
					hover = { bg = "$hover", color = "$text.primary" },
					active = { bg = "$pressed", color = "$text.primary" },
					focus = control.ring,
					on_click = function()
						opened:set(not opened:peek())
					end,
					ui.text {
						function()
							return if opened:get() then locale.s("ds.composer_cargo.show_less") else locale.s("ds.composer_cargo.more", { n = hidden() })
						end,
						tabular = true,
					},
				}
			end
			return M.Chip(item, follow(item), props)
		end, {
			key = function(item: Item): string
				return item.id
			end,
			direction = "row",
			flex_wrap = true,
			items = "center",
			gap = "$zeron.composer.chip.gap",
			animate = { duration = 220, ease = "outCubic" },
			enter = { opacity = { 0, 1 }, scale = { 0.9, 1 }, duration = 220, ease = "outCubic" },
			exit = { opacity = 0, duration = 120, ease = "outCubic" },
		}),
	}
end)

return M
