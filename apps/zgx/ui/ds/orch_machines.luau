-- Machines: each device as it works. Its head (ds/orch_machine_head, as
-- the Map shows it: its mark, name, platform, "this one", its CPU as a
-- meter and a rolling figure); its CPU over the last
-- six minutes as a live line (the bridge keeps the samples, `history`),
-- marked where a thread on it started tests, a build, a merge or a push, or
-- failed; its memory as a slim meter; and the threads running there, a
-- compact row each: how it stands, what it's doing, how far through its
-- todo.
--
--   Machines {
--     devices = function() return sessions.now's devices end,
--     loads = function() return orchestration.loads:get() end,
--     chats = function() return chats by id end,   -- ds/orch_data.chats
--     here = function() return this device's id end,
--     hue_of = function(chat_id) return hue? end,
--     on_open_chat = function(id) end,
--     cap = 6,                                  -- threads a machine lists
--     on_more = function(device_id) end,        -- its "n more" (the Map's
--   }                                           -- Machines view)
--
-- Only the threads at work are listed (waiting on the person is Needs
-- you's), at most `cap` a machine; the rest are counted on a "n more" that
-- opens where every one of them shows (`on_more`). Without `cap`, all.

local Visibility = require("@self/orch_map_visibility")
local Icon = require("@self/icon")
local status = require("@self/status")
local locale = require("@self/locale")
local hue = require("@self/orch_hue")
local data = require("@self/orch_data")
local Spark = require("@self/orch_spark")
local Cells = require("@self/orch_cells")
local hold = require("@self/orch_hold")
local MachineHead = require("@self/orch_machine_head")
local control = require("@self/control")
local FadeText = require("@self/fade_text")
local Text = require("@self/text")

export type Props = {
	devices: () -> { any },
	loads: () -> { [string]: any },
	chats: () -> { [string]: any },
	here: () -> string?,
	hue_of: (chat_id: string) -> number?,
	on_open_chat: (id: string) -> (),
	-- A thread's name (ds/orch_name's, over the crew and its items); its
	-- chat's title when left out.
	name_of: ((chat_id: string) -> string)?,
	cap: number?,
	on_more: ((device_id: string) -> ())?,
}

-- The seconds the line shows.
local SPAN = 360

-- What a thread starting marks on its machine's line, and in what hue.
local MARKED: { [string]: string } = { testing = "working", building = "working", installing = "working", merging = "success", pushing = "success" }
-- The states a thread is listed under its machine in: at work.
local LISTED: { [string]: boolean } = { working = true, connecting = true }
-- The states whose activity marks its machine's line (waiting too).
local MARKING: { [string]: boolean } = { working = true, connecting = true, waiting = true, input = true, approval = true }

-- Each machine's running chats, worked out once a push for every machine
-- (each card filtered all the chats itself before): by device, each list
-- in its order (the longest at it first). Given back as it was for the
-- same chats, "Show chats" and minute.
local by_device_last: any = nil
local function running_by_device(chats: { [string]: any }, mode: any, t: number): { [string]: { any } }
	local l = by_device_last
	if l and rawequal(l.chats, chats) and l.mode == mode and l.t == t then
		return l.out
	end
	local ctx = Visibility.context(nil, mode)
	local out: { [string]: { any } } = {}
	for _, c in chats do
		if c.device and c.status and LISTED[c.status] and Visibility.visible(c, t, ctx) ~= "hide" then
			local list = out[c.device]
			if not list then
				list = {}
				out[c.device] = list
			end
			table.insert(list, c)
		end
	end
	for _, list in out do
		table.sort(list, function(a: any, b: any): boolean
			local sa = (a.activity and a.activity.since) or a.updated or 0
			local sb = (b.activity and b.activity.since) or b.updated or 0
			if sa ~= sb then
				return sa < sb
			end
			return a.id < b.id
		end)
	end
	by_device_last = { chats = chats, mode = mode, t = t, out = out }
	return out
end

-- Each device's marks so far, by what made them (a thread's activity
-- starting, a thread failing): kept for the window, so one stays on the
-- line after its thread moves on.
local marks: { [string]: { [string]: Spark.Event } } = {}

local function gb(bytes: number?): string
	if not bytes then
		return "–"
	end
	local g = bytes / 1e9
	return if g >= 10 then string.format("%.0f", g) else string.format("%.1f", g)
end

-- A thread's row under its machine.
local function thread_row(props: Props, _c: any, _j: number, crow: State<any>): Node
	local kind = hold.value(function(): status.Kind
		local st = crow:get().status
		return if st and status.KINDS[st] then st else "working"
	end)
	local activity = hold.value(function(): any
		return crow:get().activity
	end)
	local function todo(): any
		local t = crow:get().todo
		return if data.todo_fraction(t) ~= nil then t else nil
	end
	local function title(): string
		local c = crow:get()
		return if props.name_of then props.name_of(c.id) else (c.title or "")
	end
	return ui.button {
		class = "orch-machine-job",
		label = title,
		w_full = true,
		direction = "column",
		items = "stretch",
		px = "$space.2",
		py = "$zeron.space.tight",
		gap = "$zeron.space.hair",
		bg = "transparent",
		rounded = "$radius.md",
		hover = control.wash(),
		focus = control.ring,
		on_click = function()
			props.on_open_chat(crow:peek().id)
		end,
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			status.StatusIcon { kind = kind, size = 14 },
			FadeText {
				title,
				grow = 1,
				min_w = 0,
				style = "caption",
				color = "$text.primary",
			},
			hue.Dot { hue = function(): number?
				return props.hue_of(crow:get().id)
			end, size = 6 },
			ui.show(function(): boolean
				return todo() ~= nil
			end, Cells {
				done = function(): number
					local t = todo()
					return if t then t.done or 0 else 0
				end,
				total = function(): number
					local t = todo()
					return if t then t.total or 0 else 0
				end,
				current = function(): boolean
					return kind() == "working"
				end,
				cell = 4,
				h = 10,
			}),
		},
		ui.show(function(): boolean
			return activity() ~= nil
		end, ui.row {
			w_full = true,
			pl = ui.raw(22, "under the title, past the status"),
			gap = "$space.1",
			items = "center",
			ui.div {
				color = "$text.tertiary",
				shrink = 0,
				Icon {
					name = function(): Icon.Name
						local a = activity()
						return (a and (data.ACTIVITY :: any)[a.kind]) or "terminal"
					end,
					size = "xs",
				},
			},
			FadeText {
				function(): string
					local a = activity()
					if not a then
						return ""
					end
					return if a.label and a.label ~= "" then a.label else locale.s(`ds.orch.activity.{a.kind}`)
				end,
				class = "orch-machine-activity",
				grow = 1,
				min_w = 0,
				style = "mono_small",
				color = "$text.secondary",
			},
			Text {
				function(): string
					local a = activity()
					return if a and a.since then status.elapsed(status.since(a.since)) else ""
				end,
				tabular = true,
				shrink = 0,
				style = "footnote",
				color = "$text.tertiary",
			},
		}),
	}
end

local function device_row(props: Props, _d: any, _i: number, row: State<any>): Node
	local function id(): string
		return row:get().id
	end
	local function load(): any
		return (props.loads() or {})[id()]
	end
	local function online(): boolean
		local l = load()
		return row:get().online ~= false and (l == nil or l.online ~= false)
	end
	local all_running = ui.computed(function(): { any }
		-- (Running chats only, and those the Map's "Show chats" shows: the
		-- one rule every view of the fleet keeps, ds/orch_map_visibility.)
		local all = running_by_device(props.chats() or {}, Visibility.mode:get(), Visibility.now())
		return all[id()] or {}
	end)
	-- At most `cap` of them; the rest counted on "n more".
	local running = ui.computed(function(): { any }
		local list = all_running:get()
		local cap = props.cap
		if not cap or #list <= cap then
			return list
		end
		return table.move(list, 1, cap, 1, {})
	end)
	local function more(): number
		return #all_running:get() - #running:get()
	end
	-- Its marks: each loud activity's start, each failure, as they're seen.
	local events = ui.computed(function(): { Spark.Event }
		local dev = id()
		local mine = marks[dev] or {}
		marks[dev] = mine
		for _, c in props.chats() or {} do
			if c.device == dev then
				local a = c.activity
				if type(a) == "table" and MARKED[a.kind] and type(a.since) == "number" and MARKING[c.status or ""] then
					mine[`{c.id}:{a.kind}:{a.since}`] = { at = a.since, tone = MARKED[a.kind] }
				end
				if c.status == "failed" and type(c.updated) == "number" then
					mine[`{c.id}:failed:{c.updated}`] = { at = c.updated, tone = "danger" }
				end
			end
		end
		local l = load()
		local now = (l and l.at) or os.time()
		local out: { Spark.Event } = {}
		for key, e in mine do
			if now - e.at > SPAN then
				mine[key] = nil
			else
				table.insert(out, e)
			end
		end
		table.sort(out, function(a: Spark.Event, b: Spark.Event): boolean
			return a.at < b.at
		end)
		return out
	end)
	local samples = ui.computed(function(): { Spark.Sample }
		local out: { Spark.Sample } = {}
		local l = load()
		for _, s in (l and l.history) or {} do
			if type(s.cpu) == "number" and type(s.at) == "number" then
				table.insert(out, { at = s.at, v = s.cpu })
			end
		end
		-- (No line kept yet: where it stands now.)
		if #out == 0 and l and l.cpu and l.at then
			table.insert(out, { at = l.at, v = l.cpu })
		end
		return out
	end)
	local function cpu(): number?
		local l = load()
		return if l and l.cpu then l.cpu * 100 else nil
	end

	-- Its head, as the Map's views have it (ds/orch_machine_head).
	local head = MachineHead.MachineHead {
		device = function(): any
			return row:get()
		end,
		here = function(): boolean
			return id() == props.here()
		end,
		load = load,
		load_at_end = true,
	}

	local line = Spark.Spark {
		class = "orch-machine-line",
		samples = function(): { Spark.Sample }
			return samples:get()
		end,
		now = function(): number
			local l = load()
			local s = samples:get()
			return (l and l.at) or (if #s > 0 then s[#s].at else os.time())
		end,
		span = SPAN,
		events = function(): { Spark.Event }
			return events:get()
		end,
		height = 40,
		describe = function(): string
			local v = cpu()
			return if v then locale.s("ds.orch.map.cpu", { percent = math.floor(v + 0.5) }) else ""
		end,
	}

	local memory = ui.row {
		class = "orch-machine-memory",
		w_full = true,
		gap = "$space.2",
		items = "center",
		Text { locale.t("ds.orch.machines.memory_label"), shrink = 0, style = "footnote", color = "$text.tertiary" },
		-- (Drawn, not laid out: a new reading repaints it, nothing moves.)
		ui.canvas {
			grow = 1,
			h = 3,
			draw = function(c: Canvas, w: number, h: number)
				local l = load()
				local f = if l and l.mem_total and l.mem_used and l.mem_total > 0 then math.clamp(l.mem_used / l.mem_total, 0, 1) else 0
				c:rect(0, 0, w, h, "$zeron.slider.track", h / 2)
				if f > 0 then
					c:rect(0, 0, math.max(h, w * f), h, "$text.secondary", h / 2)
				end
			end,
		},
		Text {
			function(): string
				local l = load()
				return if l and l.mem_total then locale.s("ds.orch.machines.memory", { used = gb(l.mem_used), total = gb(l.mem_total) }) else "–"
			end,
			tabular = true,
			shrink = 0,
			style = "footnote",
			color = "$text.tertiary",
		},
	}

	return ui.column {
		class = "orch-machine",
		w_full = true,
		gap = "$space.3",
		head,
		ui.show(online, ui.column {
			w_full = true,
			gap = "$space.2",
			line,
			ui.show(function(): boolean
				local l = load()
				return l ~= nil and l.mem_total ~= nil
			end, memory),
		}),
		ui.show(function(): boolean
			return #running:get() > 0
		end, ui.column {
			w_full = true,
			ui.each(running, function(c: any, j: number, crow: State<any>): Node
				return thread_row(props, c, j, crow)
			end, { key = function(c: any): string
				return c.id
			end, w_full = true }),
			ui.show(function(): boolean
				return more() > 0
			end, ui.button {
				class = "orch-machine-more",
				label = function(): string
					return locale.s("ds.orch.more", { n = more() })
				end,
				h = control.SCALE.sm,
				px = "$space.2",
				gap = "$space.2",
				items = "center",
				self = "start",
				rounded = "$radius.md",
				bg = "transparent",
				hover = control.wash(),
				focus = control.ring,
				on_click = function()
					if props.on_more then
						props.on_more(id())
					end
				end,
				ui.div { color = "$text.tertiary", Icon { name = "map-arrow-right", size = "xs" } },
				Text {
					function(): string
						return locale.s("ds.orch.more", { n = more() })
					end,
					style = "caption",
					color = "$text.secondary",
				},
			}),
		}),
	}
end

return ui.component(function(props: Props): Node
	local devices = ui.computed(function(): { any }
		local here = props.here()
		local out = {}
		for _, d in props.devices() or {} do
			if d.online ~= false or d.id == here then
				table.insert(out, d)
			end
		end
		table.sort(out, function(a: any, b: any): boolean
			if (a.id == here) ~= (b.id == here) then
				return a.id == here
			end
			return (a.name or "") < (b.name or "")
		end)
		return out
	end)

	return ui.column {
		class = "orch-machines",
		w_full = true,
		ui.each(devices, function(d: any, i: number, row: State<any>): Node
			return ui.column {
				w_full = true,
				ui.show(function(): boolean
					local first = devices:get()[1]
					return first ~= nil and first.id ~= row:get().id
				end, ui.div { w_full = true, h = control.HAIRLINE, my = "$space.4", bg = "$border.subtle" }),
				device_row(props, d, i, row),
			}
		end, { key = function(d: any): string
			return d.id
		end, w_full = true }),
	}
end)
