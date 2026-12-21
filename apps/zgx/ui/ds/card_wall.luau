local motion = require("@self/motion")
local MemberCard = require("@self/member_card")
local prefers = require("@self/prefers")

export type Member = {
	number: number,
	name: string,
	since: string,
	layers: { MemberCard.Layer },
	holo: MemberCard.Holo,
	badges: { MemberCard.Badge }?,
}

export type Column = { members: { Member }, cycle: number, start: number }

export type Props = {
	columns: { Column },
	z: number,
	over: number,
	still: boolean?,
	veiled: boolean?,
	epoch: (() -> number?)?,
	glint: (() -> boolean)?,
}

local W, H = 300, 420
local GAP = 12

local function reduced(): boolean
	return motion.reduced()
end

local ART_FADE = 260
local LIFT, SETTLE = 160, 360
type CardProps = {
	m: Member,
	z: number,
	still: boolean,
	veiled: boolean?,
	anims: { any },
	standing: () -> boolean,
	glint: (() -> boolean)?,
}
local Card = ui.component(function(p: CardProps): Node
	local lift = ui.use_state(1)
	local settle = ui.use_state(1)
	local turn = 0
	local function hover(inside: boolean)
		turn += 1
		local mine = turn
		if inside then
			lift:set(0)
			ui.after(LIFT, function()
				if turn == mine then
					settle:set(0)
				end
			end)
			ui.after(LIFT + SETTLE, function()
				if turn == mine then
					lift:set(1)
				end
			end)
		else
			lift:set(1)
			settle:set(1)
		end
		for _, a in p.anims do
			if inside then
				a:pause()
			elseif not p.standing() then
				a:play()
			end
		end
	end
	return ui.div {
		zoom = p.z,
		relative = true,
		shrink = 0,
		MemberCard {
			number = p.m.number,
			name = p.m.name,
			since = p.m.since,
			layers = p.m.layers,
			holo = p.m.holo,
			badges = p.m.badges,
			still = p.still,
			shadow = "$zeron.wall.shadow",
			on_hover = hover,
			glint = p.glint,
		},
		ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			rounded = "$zeron.card.radius",
			overflow = "hidden",
			fade = if p.veiled then nil else { 0, ART_FADE },
			pointer_events = "none",
			opacity = ui.tween(settle, { duration = SETTLE, ease = "outQuad" }),
			ui.div {
				w_full = true,
				h_full = true,
				bg = if p.veiled then "$zeron.wall.veil" else "$zeron.wall.scrim",
				opacity = ui.tween(lift, { duration = LIFT, ease = "outQuad" }),
			},
		},
	}
end)

type ColumnProps = {
	c: Column,
	z: number,
	still: boolean,
	veiled: boolean?,
	anims: { any },
	epoch: (() -> number?)?,
	standing: () -> boolean,
	glint: (() -> boolean)?,
}
local ColumnOf = ui.component(function(p: ColumnProps): Node
	local start = p.c.start
	local step = H * p.z + GAP
	local loop = #p.c.members * step
	local kids: { Node } = {}
	for _ = 1, 2 do
		for i, m in p.c.members do
			table.insert(kids, Card {
				m = m,
				z = p.z,
				still = p.still,
				veiled = p.veiled,
				anims = p.anims,
				standing = p.standing,
				glint = if i == 1 and #kids == 0 then p.glint else nil,
			})
		end
	end
	local drift: any = nil
	local function reckon(epoch: number?)
		if epoch and drift then
			drift.currentTime = (ui.now() - epoch) % p.c.cycle
			drift:play()
		end
	end
	ui.effect(function()
		reckon(if p.epoch then p.epoch() else nil)
	end)
	return ui.column {
		gap = "$space.3",
		items = "center",
		shrink = 0,
		w = W * p.z,
		mt = ui.raw(start, "where the column starts: its drift's origin"),
		on_mount = function(el)
			if reduced() then
				return
			end
			drift = anime.animate(el, {
				y = { 0, -loop },
				duration = p.c.cycle,
				ease = "linear",
				loop = true,
				autoplay = p.epoch == nil,
			})
			table.insert(p.anims, drift)
			reckon(if p.epoch then p.epoch() else nil)
		end,
		table.unpack(kids),
	}
end)

local BREATH, FALL = 44, 130
local BUTTONS = 56

local M = {}

function M.width(z: number, columns: number): number
	return W * z * columns + GAP * (columns - 1)
end

function M.Wall(props: Props): Node
	local anims: { any } = {}
	ui.on_cleanup(function()
		for _, a in anims do
			a:cancel()
		end
	end)
	local epoch = props.epoch
	local function standing(): boolean
		return epoch ~= nil and epoch() == nil
	end
	local still = props.still == true
	local columns: { Node } = {}
	for i, c in props.columns do
		table.insert(columns, ColumnOf {
			c = c,
			z = props.z,
			still = still,
			veiled = props.veiled,
			anims = anims,
			epoch = epoch,
			standing = standing,
			glint = if i == 1 then props.glint else nil,
		})
	end
	local rises = not reduced() and epoch == nil
	return ui.div {
		id = "wall",
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		opacity = if rises then 0 else 1,
		on_mount = function(el)
			if rises then
				anime.animate(el, { opacity = { 0, 1 }, y = { 28, 0 }, duration = 900, ease = "out(3)" })
			end
		end,
		ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = BUTTONS,
			overflow = "hidden",
			fade = { BREATH, FALL },
			ui.row {
				absolute = true,
				top = 0,
				right = -props.over,
				gap = "$space.3",
				items = "start",
				table.unpack(columns),
			},
		},
	}
end

return M
