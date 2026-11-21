local ds = require("@ds")
local state = require("./state")
local Text = require("@ds/text")
local motion = require("@ds/motion")
local Onboarding = ds.Onboarding

local M = {}

local function scene(slug: string, back: string, ...: string): { ds.CardLayer }
	local layers: { ds.CardLayer } = { { src = `assets/cards/{slug}/{back}.webp`, depth = 0 } }
	for i, name in { ... } do
		table.insert(layers, { src = `assets/cards/{slug}/{name}.webp`, depth = i })
	end
	return layers
end

local CLOUD_TESTER: ds.CardBadge = { label = "Cloud Tester", style = "outline" }
M.MEMBERS = {
	noor = { number = 8, name = "Noor", since = "Sep 14, 2023", layers = scene("kelp", "back", "mid", "near", "detail"), holo = "starlight" },
	graham = { number = 51, name = "Graham", since = "Oct 4, 2023", layers = scene("violet-dusk", "sky", "far", "near"), holo = "aurora" },
	lin = { number = 117, name = "Lin", since = "Jan 12, 2024", layers = scene("dunes", "sky", "detail", "far", "near"), holo = "starlight" },
	ada = { number = 182, name = "Ada", since = "Mar 3, 2024", layers = scene("aurora", "sky", "far", "near"), holo = "secret", badges = { CLOUD_TESTER } },
	mateo = { number = 233, name = "Mateo", since = "Apr 21, 2024", layers = scene("forest", "back", "mid", "near", "detail"), holo = "reverse" },
	theo = { number = 306, name = "Theo", since = "Jun 18, 2024", layers = scene("blossom", "sky", "far", "near", "detail"), holo = "reverse" },
	priya = { number = 418, name = "Priya", since = "Aug 2, 2024", layers = scene("lighthouse", "sky", "far", "near"), holo = "glyph", badges = { CLOUD_TESTER } },
	yuki = { number = 589, name = "Yuki", since = "Oct 7, 2024", layers = scene("bamboo", "back", "mid", "near", "detail"), holo = "aurora" },
	elif = { number = 744, name = "Elif", since = "Dec 1, 2024", layers = scene("ravine", "back", "mid", "near", "detail"), holo = "glyph" },
	kofi = { number = 965, name = "Kofi", since = "Mar 9, 2025", layers = scene("violet-dusk", "sky", "far", "near"), holo = "secret" },
	jonas = { number = 1290, name = "Jonas", since = "Sep 9, 2025", layers = scene("canyon", "back", "mid", "near", "detail"), holo = "aurora" },
	sasha = { number = 1361, name = "Sasha", since = "Jan 20, 2026", layers = scene("aurora", "sky", "far", "near"), holo = "reverse" },
} :: { [string]: ds.CardMember }
local MEMBERS = M.MEMBERS

local TITLE = ui.t("onboarding.signin.title")
local LINES = {
	ui.t("onboarding.signin.lines.phone"),
	ui.t("onboarding.signin.lines.machines"),
	ui.t("onboarding.signin.lines.cloud"),
}

local WORD, MEASURE = 184, 300

M.WALL = {
	z = 0.78,
	over = 36,
	column = {
		members = { MEMBERS.graham, MEMBERS.ada, MEMBERS.priya, MEMBERS.jonas },
		cycle = 104000,
		start = Onboarding.TITLEBAR,
	},
}

function M.card(w: number): { x: number, y: number, w: number, h: number }
	local cw, ch = ds.CardSize.W * M.WALL.z, ds.CardSize.H * M.WALL.z
	return { x = w + M.WALL.over - cw, y = M.WALL.column.start, w = cw, h = ch }
end

local arrived = ui.shared("onboarding.arrived", true)
local epoch = ui.shared("onboarding.epoch", 0)
local born = ui.state("wall_born", 0)

export type Wall = {
	build: () -> Node,
	intrudes: number,
}

export type Props = {
	status: State<string>?,
	walls: { [string]: () -> Wall }?,
	direction: State<string>?,
	on_create: (() -> ())?,
	on_existing: (() -> ())?,
	on_cancel: (() -> ())?,
	on_skip: (() -> ())?,
	says: (() -> string?)?,
}

function M.wall(): Wall
	local inset = ui.theme.get("space.6") :: number
	return {
		build = function()
			local handed = (epoch:peek() :: number) > 0
			local again = state.wall_again:peek()
			local first = arrived:peek() and (again or (not handed and born:peek() == 0))
			if first then
				born:set(ui.now())
				state.wall_again:set(false)
			end
			return ds.CardWall.Wall {
				z = M.WALL.z,
				over = M.WALL.over,
				columns = { M.WALL.column },
				epoch = if first
					then nil
					elseif arrived:peek() and (not handed or born:peek() > 0) then function(): number?
						return born:get()
					end
					else function(): number?
						local at = epoch:get() :: number
						return if at > 0 then at else nil
					end,
				glint = function()
					return arrived:get() :: boolean
				end,
			}
		end,
		intrudes = ds.CardWall.width(M.WALL.z, 1) - M.WALL.over - inset,
	}
end

function M.screen(props: Props?): Node
	local p: Props = props or {}
	local status = p.status or ui.state("signin_status", "ready")
	local walls = p.walls or { one = M.wall }
	local direction = p.direction or ui.state("signin_wall", "one")
	local function said(): string
		local s = status:get()
		if s == "waiting" then
			return ui.t("onboarding.signin.waiting"):get()
		elseif s == "failed" then
			return (if p.says then p.says() else nil) or ui.t("onboarding.signin.failed"):get()
		end
		return ""
	end
	local lines: { Node } = {}
	for _, l in LINES do
		table.insert(lines, Text { l, style = "reading", tone = "secondary", wrap = true })
	end
	local gap = ui.theme.get("space.5") :: number
	local line_h = ui.theme.get("font.line.md") :: number
	local words = ui.column {
		id = "copy",
		relative = true,
		grow = 1,
		min_w = WORD,
		max_w = MEASURE,
		ml = "$space.4",
		gap = "$space.5",
		ds.Text { TITLE, style = "display", heading = 1, wrap = true },
		ui.column { w_full = true, gap = "$space.2", table.unpack(lines) },
		Text {
			said,
			style = "body",
			absolute = true,
			left = 0,
			bottom = -(gap + line_h),
			h = line_h,
			color = function()
				return if status:get() == "failed" then "$zeron.tone.danger.ink" else "$text.secondary"
			end,
		},
	}
	local inset = ui.theme.get("space.6") :: number
	local pad = ui.theme.get("space.4") :: number
	local room = ui.ref()
	local function row_w(): number
		local kept = walls[direction:get()]().intrudes + pad
		return math.max(WORD, math.min(MEASURE + pad, (room.width or 680 - 2 * inset) - kept))
	end
	return Onboarding.Step {
		center = true,
		lead = Onboarding.Quiet {
			label = function()
				return if status:get() == "waiting" then ui.t("common.cancel"):get() else ui.t("onboarding.signin.have_account"):get()
			end,
			on_click = function()
				local go = if status:peek() == "waiting" then p.on_cancel else p.on_existing
				if go then
					go()
				end
			end,
		},
		aside = Onboarding.Quiet { label = ui.t("onboarding.skip_for_now") :: any, on_click = p.on_skip },
		continue = {
			label = function()
				local s = status:get()
				return if s == "waiting"
					then ui.t("onboarding.signin.waiting_browser"):get()
					elseif s == "failed" then ui.t("onboarding.try_again"):get()
					else ui.t("onboarding.signin.create"):get()
			end,
			disabled = function()
				return status:get() == "waiting"
			end,
			on_click = p.on_create,
		},
		ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			ui.presence(direction, function(d: string): Node
				return walls[d]().build()
			end, { enter = motion.timed({ opacity = { 0, 1 } }, "page"), exit = motion.timed({ opacity = 0 }, "base", "exit") }),
		},
		ui.column {
			ref = room,
			w_full = true,
			grow = 1,
			min_h = 0,
			items = "start",
			justify = "center",
			pointer_events = "none",
			ui.row {
				id = "words",
				w = row_w,
				items = "center",
				words,
			},
		},
	}
end

return M
