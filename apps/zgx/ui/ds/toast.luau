local motion = require("@self/motion")
local Icon = require("@self/icon")
local IconButton = require("@self/icon_button").IconButton
local Button = require("@self/button")
local glass = require("@self/glass")
local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")

local M = {}

export type Tone = "neutral" | "info" | "success" | "warning" | "danger"
export type Toast = {
	title: string | Message,
	body: (string | Message)?,
	tone: Tone?,
	action: { label: string | Message, run: string | (any) -> (), value: any?, keep: boolean? }?,
	duration: number?,
	key: string?,
}

local MAX = 4
local DURATION: { [Tone]: number } = { neutral = 4000, info = 4000, success = 4000, warning = 7000, danger = 0 }
local GLYPH: { [Tone]: Icon.Name } = {
	neutral = "info-circle",
	info = "info-circle",
	success = "check-circle",
	warning = "danger-triangle",
	danger = "danger-triangle",
}

local toasts = ui.state("ds_toasts", {} :: { any })
local hovered = ui.state("ds_toasts_hovered", false)
local next_id = ui.state("ds_toasts_next", 0)
local fronts = ui.state("ds_toasts_fronts", 0)
local floor_ok, floor = pcall(ui.shared, "toast_floor", 16)
-- What a page floats in the same corner (the Control room's Needs you),
-- in points up from the window's foot to its top: the stack stands over
-- it. 0 with none.
M.lift = ui.state("ds_toasts_lift", 0)
local function foot(): number
	local at = if floor_ok and floor then floor:get() else nil
	local host = if type(at) == "number" then at else 16
	local lift = M.lift:get()
	return if lift > 0 then math.max(host, lift + 12) else host
end
M.foot = foot
local actions: { [string]: (any) -> () } = {}
local declared = ui.state("ds_toasts_declared", 0)
local FN = "fn:"

M.put_away = ui.state("ds_toasts_put_away", {} :: { [string]: boolean })

M.height = ui.state("ds_toasts_height", 0)
M.RIGHT = 16

do
	local kept = {}
	for _, t in toasts:peek() do
		if not (t.action and string.sub(t.action.run, 1, #FN) == FN) then
			table.insert(kept, t)
		end
	end
	if #kept ~= #toasts:peek() then
		toasts:set(kept)
	end
end

function M.action(name: string, run: (any) -> ())
	actions[name] = run
	declared:set(declared:peek() + 1)
end

function M.dismiss(id: number)
	local i = toasts:index_of("id", id)
	if i then
		toasts:remove(i)
		actions[`{FN}{id}`] = nil
	end
end

local function kept_action(given: any, id: number): any
	if not given then
		return nil
	end
	local run = given.run
	if type(run) == "function" then
		local name = `{FN}{id}`
		actions[name] = run
		run = name
	end
	return { label = control.text(given.label) or "", run = run, value = given.value, keep = given.keep }
end

function M.show(given: Toast): number
	local t = table.clone(given) :: any
	t.title = control.text(given.title) or ""
	t.body = control.text(given.body)
	local tone: Tone = t.tone or "neutral"
	for _, existing in toasts:peek() do
		local same = if t.key
			then existing.key == t.key
			else existing.key == nil and existing.title == t.title and existing.body == t.body and existing.tone == tone
		if same then
			local i = toasts:index_of("id", existing.id)
			if i then
				toasts:set_key({ i, "shown" }, ui.now())
			end
			return existing.id
		end
	end
	local id = next_id:peek() + 1
	next_id:set(id)
	toasts:push({
		id = id,
		key = t.key,
		group = t.group,
		title = t.title,
		body = t.body,
		tone = tone,
		action = kept_action(given.action, id),
		duration = t.duration or DURATION[tone],
		shown = ui.now(),
	})
	return id
end

function M.sync(group: string, wanted: { Toast })
	local want: { [string]: Toast } = {}
	for _, w in wanted do
		want[w.key :: string] = w
	end
	for _, t in table.clone(toasts:peek()) do
		if t.group == group then
			local w = want[t.key]
			if w and control.text(w.title) == t.title and control.text(w.body) == t.body then
				want[t.key] = nil
			else
				M.dismiss(t.id)
			end
		end
	end
	for _, w in wanted do
		if want[w.key :: string] then
			local t = table.clone(w) :: any
			t.group = group
			M.show(t)
		end
	end
end

local Card = ui.component(function(props: { toast: any }): Node
	local t = props.toast
	local over = ui.use_state(false)
	-- The × holding keyboard focus: shown then too, not only under the
	-- pointer (Tab would land on something drawn at 0).
	local focused = ui.use_state(false)
	local tone: Tone = t.tone
	if t.duration > 0 then
		local timer: any = nil
		ui.effect(function()
			local i = toasts:index_of("id", t.id)
			local now = if i then toasts:get()[i] else nil
			if not now then
				return
			end
			if timer then
				timer:cancel()
			end
			timer = anime.createTimer {
				duration = math.max(1, t.duration - (ui.now() - now.shown)),
				onComplete = function()
					M.dismiss(t.id)
				end,
			}
			timer.paused = hovered:peek()
		end)
		ui.effect(function()
			local paused = hovered:get()
			if timer then
				timer.paused = paused
			end
		end)
		ui.on_cleanup(function()
			if timer then
				timer:cancel()
			end
		end)
	end
	local card: ContainerProps = {
		w = "$zeron.toast.width",
		pl = "$space.4",
		pr = "$space.2",
		py = "$space.3",
		gap = "$space.3",
		items = "start",
		rounded = "$radius.xl",
		role = if tone == "danger" then "alert" else "status",
		live = if tone == "danger" then "assertive" else "polite",
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		ui.div {
			pt = control.GLYPH_DROP,
			shrink = 0,
			color = if tone == "neutral" then "$text.secondary" else `$zeron.tone.{tone}.ink`,
			Icon { name = GLYPH[tone], size = "md" },
		},
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.hair",
			Text { t.title, style = "body_strong", wrap = true },
			if t.body
				then Text { t.body, style = "caption", tone = "secondary", wrap = true }
				else nil,
			if t.action
				then ui.row {
					pt = "$space.2",
					Button {
						t.action.label,
						size = "sm",
						tone = "secondary",
						on_click = function()
							local run = actions[t.action.run]
							if not t.action.keep then
								M.dismiss(t.id)
							end
							if run then
								run(t.action.value)
							end
						end,
					},
				}
				else nil,
		},
		ui.div {
			-- In the corner: as far from the top as from the end, concentric.
			mt = control.PULL.close_to_top,
			theme = { zeron = { icon_button = { radius = control.nest("$radius.xl", 1, "$space.2") } } },
			shrink = 0,
			opacity = if t.duration == 0
				then 1
				else ui.tween(ui.computed(function(): boolean
					return over:get() or focused:get()
				end), motion.step("fast")),
			IconButton {
				icon = "close",
				label = locale.t("common.dismiss"),
				size = "sm",
				tone = "quiet",
				tooltip = false,
				on_focus = function()
					focused:set(true)
				end,
				on_blur = function()
					focused:set(false)
				end,
				on_click = function()
					if t.key then
						M.put_away:set_key(t.key, true)
					end
					M.dismiss(t.id)
				end,
			},
		},
	}
	glass.style(card, "menu")
	return ui.row(card)
end)

-- One card as the stack draws it, standing in the page and out of the stack:
-- for the styleguide's grids. No timer puts it away, and its buttons do
-- nothing. (Each its own id, below zero, never a shown toast's.)
local specimens = 0
function M.Specimen(given: Toast): Node
	specimens += 1
	local tone: Tone = given.tone or "neutral"
	return Card {
		toast = {
			id = -specimens,
			title = control.text(given.title) or "",
			body = control.text(given.body),
			tone = tone,
			action = if given.action then { label = control.text(given.action.label) or "", run = "" } else nil,
			duration = given.duration or DURATION[tone],
			shown = 0,
		},
	}
end

-- The stack, in the bottom corner of what holds it: put one in the
-- window's root (an overlay), over the page; `show` fills it. (It is
-- not a zgx layer, which would raise it over dialogs too: zgx draws the
-- modal dim behind a layer for now.) A modal over the whole window (the
-- lightbox) puts one in itself, `front` saying whether it's up (a closed
-- modal keeps what it built): while it is, the stack shows there, and the
-- root's stands aside.
local function Stack(up: () -> boolean): Node
	local visible = ui.computed(function(): { any }
		if not up() then
			return {}
		end
		declared:get()
		local list = {}
		for _, t in toasts:get() do
			if not t.action or actions[t.action.run] then
				table.insert(list, t)
			end
		end
		local out = {}
		for i = math.max(1, #list - MAX + 1), #list do
			table.insert(out, list[i])
		end
		return out
	end)
	return ui.each(visible, function(t: any): Node
		return Card { toast = t }
	end, {
		key = function(t: any)
			return t.id
		end,
		animate = motion.layout(motion.step("slow", "enter")),
		enter = motion.transition(motion.timed({ opacity = { 0, 1 }, y = { 16, 0 } }, "slow", "enter")),
		exit = motion.transition(motion.timed({ opacity = { 1, 0 }, scale = { 1, 0.96 } }, "base", "exit")),
		absolute = true,
		right = M.RIGHT,
		bottom = foot,
		gap = "$space.2",
		items = "end",
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_resize = function(size: { w: number, h: number })
			local h = if #visible:peek() > 0 then size.h else 0
			if math.abs(M.height:peek() - h) >= 0.5 then
				M.height:set(h)
			end
		end,
	})
end

local Front = ui.component(function(props: { up: () -> boolean }): Node
	local up = ui.computed(props.up)
	ui.effect(function()
		if up:get() then
			fronts:set(fronts:peek() + 1)
			ui.on_cleanup(function()
				fronts:set(math.max(0, fronts:peek() - 1))
			end)
		end
	end)
	return Stack(function(): boolean
		return up:get()
	end)
end)

function M.Host(props: { front: (() -> boolean)?, [any]: any }?): Node
	local front = if props then props.front else nil
	if front then
		return Front { up = front }
	end
	return Stack(function(): boolean
		return fronts:get() == 0
	end)
end

return M
